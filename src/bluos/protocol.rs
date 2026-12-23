use std::net::IpAddr;

use itertools::Itertools;
use serde::{Deserialize, Deserializer, Serialize, de};
use strum_macros::{Display, EnumIter, EnumString};

use crate::serde::number::{StrU16, StrUsize};
use crate::types::GroupId;

fn deserialize_device_id<'de, D>(deserializer: D) -> Result<(IpAddr, u16), D::Error>
where
    D: Deserializer<'de>,
{
    let s = String::deserialize(deserializer)?;
    let (ip_str, port_str) = s
        .rsplit_once(':')
        .ok_or_else(|| de::Error::custom("missing ':' in ID field"))?;

    let ip = ip_str
        .parse()
        .map_err(|e| de::Error::custom(format!("invalid IP address: {e}")))?;

    let port = port_str
        .parse()
        .map_err(|e| de::Error::custom(format!("invalid port: {e}")))?;

    Ok((ip, port))
}

#[derive(
    Debug,
    Clone,
    Serialize,
    Deserialize,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Display,
    EnumString,
    EnumIter,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum DevicePlaybackState {
    Play,
    Pause,
    Stop,
    Connecting,
    Stream,
    #[serde(other)]
    #[strum(disabled)]
    Unknown,
}

impl DevicePlaybackState {
    pub fn is_playing(&self) -> bool {
        matches!(self, Self::Play | Self::Stream)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceStatus {
    #[serde(skip_serializing, rename = "@etag")]
    pub etag: String,
    pub volume: i32,
    pub db: f64,
    pub title1: Option<String>,
    pub title2: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub state: DevicePlaybackState,
    pub service: Option<String>,
    pub image: Option<String>,
    pub totlen: Option<u64>,
    pub secs: Option<u64>,
    #[serde(rename = "groupName")]
    pub group_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceVolume {
    #[serde(skip_serializing, rename = "@etag")]
    pub etag: String,
    #[serde(rename = "@db")]
    pub db: f64,
    #[serde(rename = "@offsetDb")]
    pub offset_db: f64,
    #[serde(rename = "@mute")]
    pub mute: bool,
    #[serde(rename = "@source")]
    pub source: Option<String>,
    #[serde(rename = "$text")]
    pub volume: i32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceGroupMaster {
    #[serde(rename = "$text")]
    pub ip_addr: IpAddr,
    #[serde(rename = "@port")]
    pub port: u16,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceGroupSlave {
    #[serde(rename = "@id")]
    pub ip_addr: IpAddr,
    #[serde(rename = "@port")]
    pub port: StrU16,
    #[serde(rename = "@name")]
    pub name: Option<String>,
    #[serde(rename = "@model")]
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceGroupZoneSlave {
    #[serde(rename = "@id")]
    pub ip_addr: IpAddr,
    #[serde(rename = "@port")]
    pub port: StrU16,
    #[serde(rename = "@name")]
    pub name: Option<String>,
    #[serde(rename = "@modelName")]
    pub model: Option<String>,
}

impl DeviceGroupZoneSlave {
    pub fn ip_and_port(&self) -> (IpAddr, u16) {
        (self.ip_addr, *self.port)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioPresetUrl {
    #[serde(rename = "@url")]
    pub url: String,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Serialize,
    Deserialize,
    Display,
    EnumString,
    EnumIter,
)]
#[serde(rename_all = "snake_case")]
#[strum(serialize_all = "snake_case")]
pub enum ZoneChannel {
    // Soundbar, powernode, etc
    Front,
    // Sattelite speaker like pulse flex, pulse m
    Left,
    // Sattelite speaker like pulse flex, pulse m
    Right,
    // Sattelite speaker like pulse flex, pulse m
    SideLeft,
    // Sattelite speaker like pulse flex, pulse m
    SideRight,
    // Powernode, etc
    Side,
    Default,
    #[serde(other)]
    #[strum(disabled)]
    Unknown,
}

impl ZoneChannel {
    pub fn can_be_master(&self) -> bool {
        matches!(self, Self::Front)
    }

    pub fn can_be_front(&self) -> bool {
        matches!(self, Self::Front)
    }

    pub fn can_be_side_left(&self) -> bool {
        matches!(self, Self::SideLeft)
    }

    pub fn can_be_side_right(&self) -> bool {
        matches!(self, Self::SideRight)
    }

    pub fn can_be_slave(&self) -> bool {
        matches!(
            self,
            Self::Left | Self::Right | Self::SideLeft | Self::SideRight | Self::Front
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceZoneOption {
    #[serde(rename = "$text")]
    pub channel: ZoneChannel,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceZoneOptions {
    #[serde(default)]
    pub option: Vec<DeviceZoneOption>,
}

impl DeviceZoneOptions {
    pub fn is_master_capable(&self) -> bool {
        self.option.iter().any(|o| o.channel.can_be_master())
    }

    pub fn is_front_capable(&self) -> bool {
        self.option.iter().any(|o| o.channel.can_be_front())
    }

    pub fn is_side_left_capable(&self) -> bool {
        self.option.iter().any(|o| o.channel.can_be_side_left())
    }

    pub fn is_side_right_capable(&self) -> bool {
        self.option.iter().any(|o| o.channel.can_be_side_right())
    }

    pub fn is_slave_capable(&self) -> bool {
        self.option.iter().any(|o| o.channel.can_be_slave())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceGroupStatus {
    #[serde(skip_serializing, rename = "@etag")]
    pub etag: String,
    #[serde(rename = "@brand")]
    pub brand: Option<String>,
    #[serde(rename = "@model")]
    pub model: String,
    #[serde(rename = "@name")]
    pub name: Option<String>,
    #[serde(rename = "@mac")]
    pub mac_address: Option<String>,
    #[serde(rename = "@channelMode")]
    pub channel: Option<ZoneChannel>,
    #[serde(rename = "@distance")]
    pub distance: Option<f64>,
    pub master: Option<DeviceGroupMaster>,
    #[serde(default)]
    pub slave: Vec<DeviceGroupSlave>,
    #[serde(rename = "zoneSlave", default)]
    pub zone_slave: Vec<DeviceGroupZoneSlave>,
    #[serde(rename = "@id", deserialize_with = "deserialize_device_id")]
    pub id: (IpAddr, u16),
    #[serde(rename = "audioPresetUrl")]
    pub audio_preset_url: Option<AudioPresetUrl>,
    #[serde(rename = "zoneOptions")]
    pub zone_options: Option<DeviceZoneOptions>,
}

impl DeviceGroupStatus {
    pub fn num_of_slaves(&self) -> usize {
        self.zone_slave.len() + self.slave.len()
    }

    pub fn am_i_grouped(&self) -> bool {
        self.am_i_master() || self.am_i_slave() || self.am_i_zone_slave()
    }

    pub fn am_i_slave(&self) -> bool {
        self.master.is_some()
    }

    pub fn am_i_zone_slave(&self) -> bool {
        self.am_i_slave()
            && self
                .zone_options
                .as_ref()
                .is_none_or(|o| o.option.is_empty())
    }

    pub fn am_i_master(&self) -> bool {
        !self.slave.is_empty() || !self.zone_slave.is_empty()
    }

    pub fn am_i_zone_master(&self) -> bool {
        !self.zone_slave.is_empty() && self.slave.is_empty()
    }

    pub fn group_id(&self) -> Option<GroupId> {
        if let Some(ref master) = self.master {
            Some(GroupId::new(master.ip_addr, master.port))
        } else if self.am_i_master() {
            let (ip_addr, port) = self.id;
            Some(GroupId::new(ip_addr, port))
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceDiagnostics {
    pub connected_to_network: Option<String>,
    pub signal_strength: Option<String>,
    pub uptime: Option<String>,
    pub bluos_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInputSelectionItem {
    #[serde(rename = "@text")]
    pub text: String,
    #[serde(rename = "@URL")]
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInputSelection {
    #[serde(default)]
    pub item: Vec<DeviceInputSelectionItem>,
}

impl DeviceInputSelection {
    pub fn find_input(&self, selection: &str) -> Option<&DeviceInputSelectionItem> {
        self.item
            .iter()
            .find(|v| v.text.eq_ignore_ascii_case(selection))
    }

    pub fn list_inputs(&self) -> String {
        self.item
            .iter()
            .map(|i| i.text.to_ascii_lowercase())
            .join(", ")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicePreset {
    #[serde(rename = "@id")]
    pub id: StrUsize,
    #[serde(rename = "@name")]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicePresets {
    #[serde(default)]
    pub preset: Vec<DevicePreset>,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct SettingWithRange<T> {
    pub value: Option<T>,
    pub min: Option<T>,
    pub max: Option<T>,
    pub step: Option<T>,
}

impl TryFrom<&DeviceSetting> for SettingWithRange<f64> {
    type Error = anyhow::Error;

    fn try_from(setting: &DeviceSetting) -> Result<Self, Self::Error> {
        let options = setting.options.first();

        Ok(Self {
            value: setting.value.as_ref().map(|s| s.parse()).transpose()?,
            min: options
                .and_then(|o| o.min.as_ref())
                .map(|s| s.parse())
                .transpose()?,
            max: options
                .and_then(|o| o.max.as_ref())
                .map(|s| s.parse())
                .transpose()?,
            step: options
                .and_then(|o| o.step.as_ref())
                .map(|s| s.parse())
                .transpose()?,
        })
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DeviceAudioSettings {
    /// NB: Only available on specific devices
    pub audio_preset: Option<AudioPreset>,
    /// NB: Only available on specific devices
    pub audio_replay_gain: Option<AudioReplayGain>,
    /// NB: Only available on specific devices
    pub equalizer_treble_db: Option<SettingWithRange<f64>>,
    /// NB: Only available on specific devices
    pub equalizer_bass_db: Option<SettingWithRange<f64>>,
    /// NB: Only available on specific devices
    pub equalizer_center_trim_db: Option<SettingWithRange<f64>>,
    /// NB: Only available on specific devices
    pub surround_upmixer: Option<SettingState>,
    /// NB: Only available on specific devices
    pub volume_leveler: Option<SettingState>,
    /// NB: Only available on specific devices
    pub virtualizer: Option<SettingState>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DevicePlayerSettings {
    /// NB: Only available on specific devices
    pub led_brightness: Option<LedBrightness>,
    /// NB: Only available on specific devices
    pub wifi_direct: Option<SettingState>,
    /// NB: Only available on specific devices
    pub amplifier_standby: Option<SettingState>,
}

#[derive(
    Debug,
    Clone,
    Copy,
    Hash,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Deserialize,
    Serialize,
    Display,
    EnumString,
    EnumIter,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum LedBrightness {
    #[serde(alias = "on", alias = "normal")]
    Default,
    Dim,
    Off,
    #[serde(other)]
    #[strum(disabled)]
    Unknown,
}

#[derive(
    Debug,
    Clone,
    Copy,
    Hash,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Deserialize,
    Serialize,
    Display,
    EnumString,
    EnumIter,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum AudioPreset {
    Off,
    Music,
    Movie,
    Night,
    #[serde(other)]
    #[strum(disabled)]
    Unknown,
}

#[derive(
    Debug,
    Clone,
    Copy,
    Hash,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Deserialize,
    Serialize,
    Display,
    EnumString,
    EnumIter,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase")]
pub enum AudioReplayGain {
    None,
    Track,
    Album,
    Smart,
    #[serde(other)]
    #[strum(disabled)]
    Unknown,
}

#[derive(Debug, Deserialize)]
pub struct DeviceSettings {
    #[serde(rename = "menuGroup")]
    pub menu_group: DeviceMenuGroup,
}

impl DeviceSettings {
    pub fn find(&self, setting_id: &str) -> Option<&DeviceSetting> {
        self.menu_group.setting.iter().find(|s| s.id == setting_id)
    }

    pub fn find_and_then<R>(
        &self,
        setting_id: &str,
        f: impl FnOnce(&DeviceSetting) -> Option<R>,
    ) -> Option<R> {
        self.find(setting_id).and_then(f)
    }
}

#[derive(Debug, Deserialize)]
pub struct DeviceMenuGroup {
    // This requires `overlapped-lists` on quick_xml
    // https://docs.rs/quick-xml/latest/quick_xml/#overlapped-lists
    #[serde(default)]
    pub setting: Vec<DeviceSetting>,
}

#[derive(Debug, Deserialize)]
pub struct DeviceSetting {
    #[serde(rename = "@id")]
    pub id: String,
    #[serde(rename = "@value")]
    pub value: Option<String>,
    #[serde(default, rename = "value")]
    pub options: Vec<DeviceSettingOptions>,
}

#[allow(unused)]
#[derive(Debug, Deserialize)]
pub struct DeviceSettingOptions {
    #[serde(rename = "@min")]
    pub min: Option<String>,
    #[serde(rename = "@max")]
    pub max: Option<String>,
    #[serde(rename = "@step")]
    pub step: Option<String>,
    #[serde(rename = "@units")]
    pub units: Option<String>,
    #[serde(rename = "@displayName")]
    pub display_name: Option<String>,
    #[serde(rename = "@name")]
    pub name: Option<String>,
}

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Deserialize,
    Serialize,
    Display,
    EnumString,
    EnumIter,
)]
#[serde(rename_all = "lowercase")]
#[strum(serialize_all = "lowercase", ascii_case_insensitive)]
pub enum SettingState {
    On,
    Off,
}

impl SettingState {
    pub fn into_boolean(self) -> bool {
        match self {
            Self::On => true,
            Self::Off => false,
        }
    }
}
