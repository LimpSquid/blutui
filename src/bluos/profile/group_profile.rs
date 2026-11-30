use std::time::{Duration, Instant};

use itertools::Itertools;
use serde::{Deserialize, Serialize};
use strum::IntoEnumIterator;

use super::super::client::ZoneMode;
use super::super::protocol::{AudioPreset, AudioReplayGain, LedBrightness, SettingState};
use super::super::{VOLUME_LEVEL_MAX, VOLUME_LEVEL_MIN};
use super::common::*;
use crate::types::DeviceId;

#[derive(Default, Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    #[default]
    Check,
    UngroupSlaves,
    UngroupMasters,
    WaitForDevices,
    Group,
    ConfigureInput,
    // NB: process this state after configuring the input. Input selection changes
    // implicitly also cause audio preset changes in bluesound devices.
    Configure,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GroupProfileDevice {
    pub device_id: DeviceId,
    /// Volume level 0 - 100, if `None` use the current level
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_level: Option<u8>,
    /// Led brightness, if `None` use the current brightness
    #[serde(skip_serializing_if = "Option::is_none")]
    pub led_brightness: Option<LedBrightness>,
    /// Node name, if `None` use the current name
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node_name: Option<String>,
    /// Audio preset, if `None` use the current audio preset value.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_preset: Option<AudioPreset>,
    /// Audio replay gain, if `None` use the current audio replay gain value.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_replay_gain: Option<AudioReplayGain>,
    /// Treble equalizer offset, if `None` use the current treble equalizer offset.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub treble_eq: Option<f64>,
    /// Bass equalizer offset, if `None` use the current bass equalizer offset.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bass_eq: Option<f64>,
    /// Center trim offset, if `None` use the current center trim offset.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub center_trim: Option<f64>,
    /// Surround upmixer, if `None` use the current surround upmixer value.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub surround_upmixer: Option<SettingState>,
    /// Virtualizer, if `None` use the current virtualizer value.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub virtualizer: Option<SettingState>,
    /// Volume leveler, if `None` use the current volume leveler value.
    /// NB: this settings is not available on all devices
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume_leveler: Option<SettingState>,
}

impl GroupProfileDevice {
    pub fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            (VOLUME_LEVEL_MIN..=VOLUME_LEVEL_MAX).contains(&self.volume_level.unwrap_or(0)),
            "invalid volume level (allowed: {VOLUME_LEVEL_MIN} - {VOLUME_LEVEL_MAX})"
        );

        if let Some(node_name) = self.node_name.as_deref() {
            validate_name(node_name)?;
        }
        if let Some(led_brightness) = self.led_brightness {
            anyhow::ensure!(
                led_brightness != LedBrightness::Unknown,
                "led brightness invalid, must be one of: {}",
                LedBrightness::iter().map(|v| v.to_string()).join(", ")
            );
        }
        if let Some(audio_preset) = self.audio_preset {
            anyhow::ensure!(
                audio_preset != AudioPreset::Unknown,
                "audio preset invalid, must be one of: {}",
                AudioPreset::iter().map(|v| v.to_string()).join(", ")
            );
        }
        if let Some(replay_gain) = self.audio_replay_gain {
            anyhow::ensure!(
                replay_gain != AudioReplayGain::Unknown,
                "audio replay gain invalid, must be one of: {}",
                AudioReplayGain::iter().map(|v| v.to_string()).join(", ")
            );
        }

        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct GroupProfile {
    /// The master of the group
    pub master: GroupProfileDevice,
    /// One or more slaves of the group
    pub slaves: Vec<GroupProfileDevice>,
    /// The source selection of this group, if `None` use the current source selection
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceSelection>,
    /// Extra devices to ungroup. In certain cases we cannot determine
    /// which devices need to be ungrouped to form the new group specified
    /// by this profile. For example a device that is currently part of a
    /// fixed group and acts as secondary device called a zone slave. A zone
    /// slave does not announce itself, lives in its own network formed by the
    /// master and the master does not announce the device ID of the zone slave
    /// itself. In order to make one of the zone slaves available for the profile
    /// that is about to be applied, the master of the fixed group needs to be
    /// ungrouped. Note that you do not need to specify the zone master of a fixed
    /// group. A zone master does still announce itself, if the zone master needs
    /// to be part of the group formed by this profile, it will automatically be
    /// ungrouped.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ungroup_extra: Option<Vec<DeviceId>>,
}

impl GroupProfile {
    fn device_ids(&self) -> impl Iterator<Item = DeviceId> {
        self.slaves
            .iter()
            .chain(std::iter::once(&self.master))
            .map(|s| s.device_id)
            .chain(self.ungroup_extra.iter().flatten().copied())
    }
}

impl Profile for GroupProfile {
    fn validate(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.slaves.is_empty(),
            "at least one slave needs to be specified"
        );

        self.slaves
            .iter()
            .chain(std::iter::once(&self.master))
            .try_for_each(GroupProfileDevice::validate)?;

        anyhow::ensure!(
            self.slaves
                .iter()
                .find(|s| s.device_id == self.master.device_id)
                .is_none(),
            "master device is also specified in slaves"
        );

        anyhow::ensure!(
            self.slaves.iter().unique_by(|s| s.device_id).count() == self.slaves.len(),
            "duplicate slave specified"
        );

        anyhow::ensure!(
            self.slaves.iter().all(|s| s.audio_replay_gain.is_none()),
            "slaves cannot specify audio replay gain"
        );

        if let Some(source) = self.source.as_ref() {
            source.validate()?;
        }

        Ok(())
    }

    #[tracing::instrument(err, skip_all)]
    async fn apply(self, clients: SharedClientMap) -> anyhow::Result<()> {
        self.run(clients).await
    }
}

impl StateMachine for GroupProfile {
    type State = State;

    async fn run_state(
        &self,
        state: &Self::State,
        facts: &FactMap,
        clients: &ClientMap,
        transition_time_point: Instant,
    ) -> anyhow::Result<NextState<Self::State>> {
        match state {
            State::Check => {
                if let Ok((master_ip, master_port)) =
                    try_find_client_by_id(clients, &self.master.device_id).map(|m| m.ip_and_port())
                {
                    let master = try_find_facts_by_id(facts, &self.master.device_id)?;
                    if master.group_status.zone_slave.is_empty()
                        && self.slaves.len() == master.group_status.slave.len()
                        && self.slaves.iter().all(|s| {
                            match try_find_facts_by_id(facts, &s.device_id) {
                                Ok(f) => {
                                    f.group_status.am_i_slave()
                                        && f.group_status.master.as_ref().is_some_and(|m| {
                                            m.ip_addr == master_ip && m.port == master_port
                                        })
                                }
                                Err(_) => false,
                            }
                        })
                    {
                        Ok(NextState::Immediate(State::ConfigureInput))
                    } else {
                        Ok(NextState::Immediate(State::UngroupSlaves))
                    }
                } else {
                    Ok(NextState::Immediate(State::UngroupSlaves))
                }
            }
            State::UngroupSlaves => {
                ungroup_slaves_from_master(self.device_ids(), facts, clients).await?;

                Ok(NextState::After(
                    Duration::from_secs(1),
                    State::UngroupMasters,
                ))
            }
            State::UngroupMasters => {
                ungroup_masters(self.device_ids(), facts, clients).await?;

                Ok(NextState::Immediate(State::WaitForDevices))
            }
            State::WaitForDevices => {
                let not_found: Vec<_> = self
                    .slaves
                    .iter()
                    .chain(std::iter::once(&self.master))
                    .map(|s| s.device_id)
                    // Wait until device is reachable
                    .filter(|device_id| try_find_facts_by_id(facts, device_id).is_err())
                    .collect();

                if not_found.is_empty() {
                    Ok(NextState::Immediate(State::Group))
                } else {
                    anyhow::ensure!(
                        transition_time_point.elapsed() < Duration::from_secs(90),
                        "timeout waiting on devices to become available, not found: {}",
                        not_found.into_iter().join(", ")
                    );

                    Ok(NextState::After(
                        Duration::from_secs(5),
                        State::WaitForDevices,
                    ))
                }
            }
            State::Group => {
                let endpoints_to_add: Vec<_> = self
                    .slaves
                    .iter()
                    .filter_map(|s| try_find_client_by_id(clients, &s.device_id).ok())
                    .map(|client| client.ip_and_port())
                    .collect();

                anyhow::ensure!(!endpoints_to_add.is_empty(), "no devices found to group");

                try_find_client_by_id(clients, &self.master.device_id)?
                    .add_slaves(&endpoints_to_add, ZoneMode::Group { group_name: None })
                    .await?;

                Ok(NextState::After(
                    Duration::from_secs(5),
                    State::ConfigureInput,
                ))
            }
            State::ConfigureInput => {
                if let Some(source) = self.source.as_ref() {
                    source.apply(clients, facts, &self.master.device_id).await?;
                }

                Ok(NextState::Immediate(State::Configure))
            }
            State::Configure => {
                for (client, profile) in self
                    .slaves
                    .iter()
                    .chain(std::iter::once(&self.master))
                    .filter_map(|p| Some((try_find_client_by_id(clients, &p.device_id).ok()?, p)))
                {
                    if let Some(brightness) = profile.led_brightness {
                        client.set_led_brightness(brightness).await?;
                    }
                    if let Some(node_name) = profile.node_name.as_deref() {
                        client.set_node_name(node_name).await?;
                    }
                    if let Some(level) = profile.volume_level {
                        client.set_volume_level(level, false).await?;
                    }
                    if let Some(db) = profile.treble_eq {
                        client.set_equalizer_treble(db).await?;
                    }
                    if let Some(db) = profile.bass_eq {
                        client.set_equalizer_bass(db).await?;
                    }
                    if let Some(db) = profile.center_trim {
                        client.set_equalizer_center_trim(db).await?;
                    }
                    if let Some(state) = profile.surround_upmixer {
                        client.set_equalizer_upmixer(state).await?;
                    }
                    if let Some(state) = profile.virtualizer {
                        client.set_equalizer_virtualizer(state).await?;
                    }
                    if let Some(state) = profile.volume_leveler {
                        client.set_equalizer_volume_leveler(state).await?;
                    }
                    if let Some(audio_preset) = profile.audio_preset {
                        client.set_audio_preset(audio_preset).await?;
                    }
                    if let Some(replay_gain) = profile.audio_replay_gain {
                        client.set_audio_replay_gain(replay_gain).await?;
                    }
                }

                Ok(NextState::Finished)
            }
        }
    }
}
