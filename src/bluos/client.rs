use std::time::Duration;
use std::{collections::HashMap, net::IpAddr};

use itertools::Itertools;
use reqwest::{Client, RequestBuilder, Url};
use scraper::{Html, Selector};
use serde::Serialize;

use super::protocol::*;
use crate::bluos::{VOLUME_LEVEL_MAX, VOLUME_LEVEL_MIN};
use crate::discover::Device;

/// The long-polling timeout passed to the BluOS device
const DEFAULT_POLL_TIMEOUT: u8 = 60; // In seconds
/// The timeout grace period of our HTTP client
const POLL_GRACE_PERIOD: u64 = 5; // In seconds
/// The default request timeout if not long-polling
const REQUEST_TIMEOUT: u64 = 5; // In seconds
/// The timeout for the add slaves request
const REQUEST_TIMEOUT_ADD_SLAVES: u64 = 120; // In seconds

trait RequestBuilderExt {
    fn poll_opts(self, opts: Option<PollOpts>) -> Self;
}

impl RequestBuilderExt for RequestBuilder {
    fn poll_opts(self, opts: Option<PollOpts>) -> Self {
        if let Some(opts) = opts {
            self.query(&opts)
                .timeout(Duration::from_secs(opts.timeout as u64 + POLL_GRACE_PERIOD))
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PollOpts {
    /// The etag attribute from the previous poll response
    pub etag: String,
    /// Poll timeout in seconds
    pub timeout: u8,
}

impl PollOpts {
    pub fn new(etag: &str) -> Self {
        Self {
            etag: etag.to_owned(),
            timeout: DEFAULT_POLL_TIMEOUT,
        }
    }
}

#[derive(Debug, Clone)]
pub enum ZoneMode {
    Group {
        group_name: Option<String>,
    },
    MultiplayerGroup {
        group_name: Option<String>,
    },
    HomeTheaterGroup {
        group_name: Option<String>,
        channel_mode: ZoneChannel,
        // In meters
        distance: f64,
        zone_opts: Vec<(ZoneChannel, f64 /* distance in meters */)>,
    },
}

#[derive(Clone)]
pub struct HttpClient {
    ip_addr: IpAddr,
    api_port: u16,
    web_port: Option<u16>,
    client: Client,
}

impl HttpClient {
    pub fn new(ip_addr: IpAddr, api_port: u16) -> Self {
        let client = Client::new();

        Self {
            ip_addr,
            api_port,
            web_port: None,
            client,
        }
    }

    pub fn ip_and_port(&self) -> (IpAddr, u16) {
        (self.ip_addr, self.api_port)
    }

    pub fn from_device(device: &Device) -> Self {
        let mut client = Self::new(device.ip_addr, device.api_port());
        client.web_port = device.web_port();
        client
    }

    pub async fn get_device_status(
        &self,
        poll_opts: Option<PollOpts>,
    ) -> anyhow::Result<DeviceStatus> {
        let response = self
            .client
            .get(self.api_path("Status")?)
            .poll_opts(poll_opts)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let device_status = quick_xml::de::from_str(&response)?;

        Ok(device_status)
    }

    pub async fn get_group_status(
        &self,
        poll_opts: Option<PollOpts>,
    ) -> anyhow::Result<DeviceGroupStatus> {
        let response = self
            .client
            .get(self.api_path("SyncStatus")?)
            .poll_opts(poll_opts)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let group_status = quick_xml::de::from_str(&response)?;

        Ok(group_status)
    }

    pub async fn get_zone_slave_group_status(
        &self,
        (slave_ip, slave_port): (IpAddr, u16),
        poll_opts: Option<PollOpts>,
    ) -> anyhow::Result<DeviceGroupStatus> {
        let response = self
            .client
            .get(self.api_path("proxyToSlave")?)
            .query(&[
                ("slave", format!("{slave_ip}:{slave_port}")),
                ("url", "/SyncStatus".to_string()),
            ])
            .poll_opts(poll_opts)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let group_status = quick_xml::de::from_str(&response)?;

        Ok(group_status)
    }

    pub async fn get_volume(&self, poll_opts: Option<PollOpts>) -> anyhow::Result<DeviceVolume> {
        let response = self
            .client
            .get(self.api_path("Volume")?)
            .poll_opts(poll_opts)
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let device_volume = quick_xml::de::from_str(&response)?;

        Ok(device_volume)
    }

    pub async fn get_diagnostics(&self) -> anyhow::Result<DeviceDiagnostics> {
        const SELECTORS: &[(&str, &str)] = &[
            ("div.ui-block-a", "div.ui-block-b"),
            // Since version: 4.18.18
            ("dl.diag-kv > dt", "dl.diag-kv > dd"),
        ];

        let response = self
            .client
            .get(self.web_path("diagnostics")?)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let html = Html::parse_document(&response);

        let mut fields = HashMap::new();
        for (key_selector, value_selector) in SELECTORS {
            let key_selector = Selector::parse(key_selector)
                .map_err(|_| anyhow::anyhow!("invalid key selector"))?;
            let value_selector = Selector::parse(value_selector)
                .map_err(|_| anyhow::anyhow!("invalid value selector"))?;
            fields.extend(
                html.select(&key_selector)
                    .zip(html.select(&value_selector))
                    .map(|(key, value)| {
                        (
                            key.inner_html().to_ascii_lowercase(),
                            value.inner_html().trim().to_owned(),
                        )
                    }),
            );
        }

        Ok(DeviceDiagnostics {
            connected_to_network: fields.remove("connected to network:"),
            signal_strength: fields.remove("signal strength:"),
            uptime: fields.remove("uptime:"),
            bluos_version: fields.remove("bluos version:"),
        })
    }

    pub async fn get_input_selection(&self) -> anyhow::Result<DeviceInputSelection> {
        let response = self
            .client
            .get(self.api_path("RadioBrowse")?)
            .query(&[("service", "Capture")])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let input_selection = quick_xml::de::from_str(&response)?;

        Ok(input_selection)
    }

    pub async fn get_audio_settings(&self) -> anyhow::Result<DeviceAudioSettings> {
        let response = self
            .client
            .get(self.api_path("Settings")?)
            .query(&[("id", "audio")])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let settings: DeviceSettings = quick_xml::de::from_str(&response)?;
        let audio_settings = DeviceAudioSettings {
            audio_preset: settings
                .find_and_then("preset", |s| s.value.as_ref().and_then(|v| v.parse().ok())),
            audio_replay_gain: settings.find_and_then("replayGainMode", |s| {
                s.value.as_ref().and_then(|v| v.parse().ok())
            }),
            equalizer_treble_db: settings.find_and_then("eq-treble", |s| s.try_into().ok()),
            equalizer_bass_db: settings.find_and_then("eq-bass", |s| s.try_into().ok()),
            equalizer_center_trim_db: settings
                .find_and_then("eq-centre-trim", |s| s.try_into().ok()),
            surround_upmixer: settings.find_and_then("eq-upmix", |s| {
                s.value.as_ref().and_then(|v| v.parse().ok())
            }),
            volume_leveler: settings.find_and_then("eq-vlamp", |s| {
                s.value.as_ref().and_then(|v| v.parse().ok())
            }),
            virtualizer: settings
                .find_and_then("eq-virt", |s| s.value.as_ref().and_then(|v| v.parse().ok())),
        };

        Ok(audio_settings)
    }

    pub async fn get_player_settings(&self) -> anyhow::Result<DevicePlayerSettings> {
        let response = self
            .client
            .get(self.api_path("Settings")?)
            .query(&[("id", "player")])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let settings: DeviceSettings = quick_xml::de::from_str(&response)?;
        let player_settings = DevicePlayerSettings {
            led_brightness: settings.find_and_then("ledbrightness", |s| {
                s.value.as_ref().and_then(|v| v.parse().ok())
            }),
            wifi_direct: settings.find_and_then("zoneap-enable", |s| {
                s.value.as_ref().and_then(|v| v.parse().ok())
            }),
            amplifier_standby: settings.find_and_then("amplifierStandby", |s| {
                s.value.as_ref().and_then(|v| v.parse().ok())
            }),
        };

        Ok(player_settings)
    }

    pub async fn get_presets(&self) -> anyhow::Result<DevicePresets> {
        let response = self
            .client
            .get(self.api_path("Presets")?)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let presets = quick_xml::de::from_str(&response)?;

        Ok(presets)
    }

    pub async fn set_audio_preset(&self, preset: AudioPreset) -> anyhow::Result<()> {
        anyhow::ensure!(
            preset != AudioPreset::Unknown,
            "unknown audio preset not supported"
        );
        self.client
            .post(self.api_path("alsa_setting")?)
            .form(&[("preset", preset.to_string())])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_audio_replay_gain(&self, replay_gain: AudioReplayGain) -> anyhow::Result<()> {
        anyhow::ensure!(
            replay_gain != AudioReplayGain::Unknown,
            "unknown audio replay gain not supported"
        );
        self.client
            .post(self.api_path("audiomodes")?)
            .form(&[("replayGainMode", replay_gain.to_string())])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_equalizer_treble(&self, db: f64) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("alsa_setting")?)
            .form(&[("eq-treble", format!("{:.2}", db))])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_equalizer_bass(&self, db: f64) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("alsa_setting")?)
            .form(&[("eq-bass", format!("{:.2}", db))])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_equalizer_center_trim(&self, db: f64) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("alsa_setting")?)
            .form(&[("eq-centre-trim", format!("{:.2}", db))])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_equalizer_upmixer(&self, state: SettingState) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("alsa_setting")?)
            .form(&[("eq-upmix", state.into_boolean())])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_equalizer_virtualizer(&self, state: SettingState) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("alsa_setting")?)
            .form(&[("eq-virt", state.into_boolean())])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_equalizer_volume_leveler(&self, state: SettingState) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("alsa_setting")?)
            .form(&[("eq-vlamp", state.into_boolean())])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_volume_level(
        &self,
        level: u8,
        tell_slaves: bool,
    ) -> anyhow::Result<DeviceVolume> {
        let response = self
            .client
            .get(self.api_path("Volume")?)
            .query(&[
                (
                    "level",
                    format!("{}", level.clamp(VOLUME_LEVEL_MIN, VOLUME_LEVEL_MAX)),
                ),
                ("tell_slaves", format!("{}", tell_slaves as u8)),
            ])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let device_volume = quick_xml::de::from_str(&response)?;

        Ok(device_volume)
    }

    pub async fn set_zone_slave_volume(
        &self,
        (slave_ip, slave_port): (IpAddr, u16),
        db: f64,
    ) -> anyhow::Result<()> {
        self.client
            .get(self.api_path("SlaveVolume")?)
            .query(&[
                ("slave", format!("{slave_ip}:{slave_port}")),
                ("db", format!("{:.2}", db)),
            ])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_led_brightness(&self, brightness: LedBrightness) -> anyhow::Result<()> {
        anyhow::ensure!(
            brightness != LedBrightness::Unknown,
            "unknown led brightness not supported"
        );
        self.client
            .post(self.api_path("setting")?)
            .form(&[("ledbrightness", brightness.to_string())])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_zone_slave_led_brightness(
        &self,
        (slave_ip, slave_port): (IpAddr, u16),
        brightness: LedBrightness,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            brightness != LedBrightness::Unknown,
            "unknown led brightness not supported"
        );
        self.client
            .post(self.api_path("proxyToSlave")?)
            .query(&[
                ("slave", format!("{slave_ip}:{slave_port}")),
                ("url", "/setting".to_string()),
            ])
            .form(&[("ledbrightness", brightness.to_string())])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_node_name(&self, name: &str) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("Name")?)
            .form(&[("nodename", name)])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn set_zone_name(&self, name: &str) -> anyhow::Result<()> {
        self.client
            .post(self.api_path("setting")?)
            .form(&[("zonename", name)])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn volume_step(
        &self,
        db_step: f64,
        tell_slaves: bool,
    ) -> anyhow::Result<DeviceVolume> {
        let response = self
            .client
            .get(self.api_path("Volume")?)
            .query(&[
                ("db", format!("{:.2}", db_step)),
                ("tell_slaves", format!("{}", tell_slaves as u8)),
            ])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let device_volume = quick_xml::de::from_str(&response)?;

        Ok(device_volume)
    }

    pub async fn mute(&self, on: bool) -> anyhow::Result<DeviceVolume> {
        let response = self
            .client
            .get(self.api_path("Volume")?)
            .query(&[("mute", on)])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        let device_volume = quick_xml::de::from_str(&response)?;

        Ok(device_volume)
    }

    pub async fn load_preset(&self, preset_id: usize) -> anyhow::Result<()> {
        anyhow::ensure!(preset_id > 0, "preset id must be > 0");

        self.client
            .get(self.api_path("Preset")?)
            .query(&[("id", preset_id)])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn play(&self, url_encoded: Option<String>) -> anyhow::Result<()> {
        self.client
            .get(self.api_path(&match url_encoded {
                Some(url) => format!("Play?url={url}"),
                None => "Play".to_string(),
            })?)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn pause(&self) -> anyhow::Result<()> {
        self.client
            .get(self.api_path("Pause")?)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn stop(&self) -> anyhow::Result<()> {
        self.client
            .get(self.api_path("Stop")?)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn skip(&self) -> anyhow::Result<()> {
        self.client
            .get(self.api_path("Skip")?)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn back(&self) -> anyhow::Result<()> {
        self.client
            .get(self.api_path("Back")?)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn add_slaves(
        &self,
        endpoints: &[(IpAddr, u16)],
        mode: ZoneMode,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(!endpoints.is_empty(), "no endpoints provided");

        let mut query = vec![
            ("slaves", endpoints.iter().map(|(ip, _)| ip).join(",")),
            ("ports", endpoints.iter().map(|(_, port)| port).join(",")),
        ];
        match mode {
            ZoneMode::Group { group_name } => {
                if let Some(group_name) = group_name {
                    query.push(("group", group_name));
                }
            }
            ZoneMode::MultiplayerGroup { group_name } => {
                query.push(("channelMode", ZoneChannel::Default.to_string()));
                query.push((
                    "slaveChannelMode",
                    endpoints
                        .iter()
                        .map(|_| ZoneChannel::Default.to_string())
                        .join(","),
                ));
                if let Some(group_name) = group_name {
                    query.push(("group", group_name));
                }
            }
            ZoneMode::HomeTheaterGroup {
                group_name,
                channel_mode,
                distance,
                zone_opts,
            } => {
                anyhow::ensure!(
                    endpoints.len() == zone_opts.len(),
                    "zone_opts must match endpoints"
                );
                query.push(("channelMode", channel_mode.to_string()));
                query.push(("distance", format!("{:.1}", distance)));
                query.push((
                    "slaveChannelMode",
                    zone_opts
                        .iter()
                        .map(|(channel, _)| channel.to_string())
                        .join(","),
                ));
                query.push((
                    "slaveDistance",
                    zone_opts
                        .iter()
                        .map(|(_, distance)| format!("{:.1}", distance))
                        .join(","),
                ));
                if let Some(group_name) = group_name {
                    query.push(("group", group_name));
                }
            }
        }

        self.client
            .get(self.api_path("AddSlave")?)
            .query(&query)
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_ADD_SLAVES))
            .send()
            .await?
            .error_for_status()?;

        Ok(())
    }

    pub async fn remove_slaves(
        &self,
        endpoints: &[(IpAddr, u16)],
    ) -> anyhow::Result<DeviceGroupStatus> {
        anyhow::ensure!(!endpoints.is_empty(), "no endpoints provided");

        let response = self
            .client
            .get(self.api_path("RemoveSlave")?)
            .query(&[
                ("slaves", endpoints.iter().map(|(ip, _)| ip).join(",")),
                ("ports", endpoints.iter().map(|(_, port)| port).join(",")),
            ])
            .timeout(Duration::from_secs(REQUEST_TIMEOUT))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;

        let group_status = quick_xml::de::from_str(&response)?;

        Ok(group_status)
    }

    fn api_path(&self, endpoint: &str) -> anyhow::Result<Url> {
        let base_url: Url = format!("http://{}:{}/", self.ip_addr, self.api_port).parse()?;
        Ok(base_url.join(endpoint)?)
    }

    fn web_path(&self, endpoint: &str) -> anyhow::Result<Url> {
        let base_url: Url = if let Some(web_port) = self.web_port {
            format!("http://{}:{web_port}/", self.ip_addr)
        } else {
            format!("http://{}/", self.ip_addr)
        }
        .parse()?;
        Ok(base_url.join(endpoint)?)
    }
}
