use anyhow::Context;
use itertools::Itertools;
use strum::IntoEnumIterator;

use super::prelude::*;
use crate::bluos::profile::{
    DeviceProfile, GroupProfile, GroupProfileDevice, HomeTheaterGroupProfile,
    HomeTheaterGroupProfileSlave, MultiplayerGroupProfile, MultiplayerGroupProfileSlave, Profile,
    SourceSelection,
};
use crate::bluos::{
    AudioPreset, AudioReplayGain, DISTANCE_MAX, DISTANCE_MIN, DISTANCE_STEP_RESOLUTION,
    DeviceAudioSettings, LedBrightness, SettingState,
};
use crate::profile::validate_profile_name;
use crate::terminal::app::DeviceState;
use crate::types::DeviceId;

const DB_STEP_RESOLUTION: f64 = 0.5;
const VOLUME_LEVEL_RESOLUTION: f64 = 1.0;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, strum_macros::EnumIter)]
enum ProfileType {
    StandaloneDevice,
    #[default]
    NormalGroup,
    MultiplayerGroup,
    HomeTheaterGroup,
}

impl ProfileType {
    fn list_text(&self) -> &'static str {
        match self {
            Self::StandaloneDevice => "Standalone Device",
            Self::NormalGroup => "Normal Group",
            Self::MultiplayerGroup => "Multi Player Group",
            Self::HomeTheaterGroup => "Home-theater Group",
        }
    }

    fn description_text(&self) -> &'static str {
        match self {
            Self::NormalGroup => {
                "A standard group of BluOS players that can be controlled individually."
            }
            Self::MultiplayerGroup => "Multiple BluOS players playing the same audio in sync.",
            Self::StandaloneDevice => "A standalone BluOS player.",
            Self::HomeTheaterGroup => {
                "Multiple BluOS players in a home-theater surround sound setup."
            }
        }
    }

    fn min_num_devices(&self) -> usize {
        match self {
            Self::StandaloneDevice => 1,
            Self::NormalGroup => 2,
            Self::MultiplayerGroup => 2,
            Self::HomeTheaterGroup => 3,
        }
    }

    fn max_num_devices(&self) -> usize {
        match self {
            Self::StandaloneDevice => 1,
            Self::NormalGroup => usize::MAX,
            Self::MultiplayerGroup => usize::MAX,
            Self::HomeTheaterGroup => 3,
        }
    }

    fn is_multiplayer_group(&self) -> bool {
        matches!(self, Self::MultiplayerGroup)
    }

    fn is_home_theater_group(&self) -> bool {
        matches!(self, Self::HomeTheaterGroup)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum WizardStep {
    #[default]
    SelectProfileType,
    SelectDevices,
    EditDeviceSettings,
    SelectSourceInput,
    ChooseGroupName,
    ChooseProfileName,
}

impl WizardStep {
    fn header(&self) -> &'static str {
        match self {
            Self::SelectProfileType => "select profile type",
            Self::SelectDevices => "select devices",
            Self::EditDeviceSettings => "edit device settings",
            Self::SelectSourceInput => "select source input",
            Self::ChooseGroupName => "choose a group name",
            Self::ChooseProfileName => "choose a profile name",
        }
    }
}

#[derive(Debug, Clone, strum_macros::EnumIter)]
enum SourceSelectionState {
    Input(Option<String>),
    Preset(Option<usize>),
}

impl PartialEq for SourceSelectionState {
    fn eq(&self, other: &Self) -> bool {
        matches!(
            (self, other),
            (Self::Input(_), Self::Input(_)) | (Self::Preset(_), Self::Preset(_))
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceRole {
    Master,
    Slave,
    Front,
    SideLeft,
    SideRight,
    Standalone,
    None,
}

#[derive(Debug, Clone)]
struct DeviceSettings {
    device_id: DeviceId,
    volume_level: Option<u8>,
    led_brightness: Option<LedBrightness>,
    node_name: Option<String>,
    audio_preset: Option<AudioPreset>,
    audio_replay_gain: Option<AudioReplayGain>,
    treble_eq: Option<f64>,
    bass_eq: Option<f64>,
    center_trim: Option<f64>,
    volume_trim: Option<f64>,
    surround_upmixer: Option<SettingState>,
    volume_leveler: Option<SettingState>,
    virtualizer: Option<SettingState>,
    distance: Option<f64>,
}

impl DeviceSettings {
    fn new(device_id: DeviceId) -> Self {
        Self {
            device_id,
            volume_level: None,
            led_brightness: None,
            node_name: None,
            audio_preset: None,
            audio_replay_gain: None,
            treble_eq: None,
            bass_eq: None,
            center_trim: None,
            volume_trim: None,
            surround_upmixer: None,
            volume_leveler: None,
            virtualizer: None,
            distance: None,
        }
    }

    fn is_set(&self, setting: &DeviceSetting) -> bool {
        match setting.kind() {
            DeviceSettingKind::VolumeLevel => self.volume_level.is_some(),
            DeviceSettingKind::LedBrightness => self.led_brightness.is_some(),
            DeviceSettingKind::AudioPreset => self.audio_preset.is_some(),
            DeviceSettingKind::AudioReplayGain => self.audio_replay_gain.is_some(),
            DeviceSettingKind::VolumeTrim => self.volume_trim.is_some(),
            DeviceSettingKind::TrebleEq => self.treble_eq.is_some(),
            DeviceSettingKind::BassEq => self.bass_eq.is_some(),
            DeviceSettingKind::CenterTrim => self.center_trim.is_some(),
            DeviceSettingKind::NodeName => self.node_name.is_some(),
            DeviceSettingKind::SurroundUpmixer => self.surround_upmixer.is_some(),
            DeviceSettingKind::VolumeLeveler => self.volume_leveler.is_some(),
            DeviceSettingKind::Virtualizer => self.virtualizer.is_some(),
            DeviceSettingKind::Distance => self.distance.is_some(),
        }
    }

    fn adjust(
        &mut self,
        setting: &DeviceSetting,
        step: i8,
        audio_settings: Option<&DeviceAudioSettings>,
    ) {
        let kind = setting.kind();
        let (step_resolution, min, max) = match kind {
            DeviceSettingKind::TrebleEq => audio_settings
                .and_then(|s| s.equalizer_treble_db)
                .and_then(|s| Some((s.step?, s.min?, s.max?)))
                .unwrap_or((DB_STEP_RESOLUTION, -6.0, 6.0)),
            DeviceSettingKind::BassEq => audio_settings
                .and_then(|s| s.equalizer_bass_db)
                .and_then(|s| Some((s.step?, s.min?, s.max?)))
                .unwrap_or((DB_STEP_RESOLUTION, -6.0, 6.0)),
            DeviceSettingKind::CenterTrim => audio_settings
                .and_then(|s| s.equalizer_center_trim_db)
                .and_then(|s| Some((s.step?, s.min?, s.max?)))
                .unwrap_or((DB_STEP_RESOLUTION, -6.0, 6.0)),
            // TODO: these values should come from the settings of the BluOS device itself
            DeviceSettingKind::VolumeTrim => (DB_STEP_RESOLUTION, -10.0, 10.0),
            DeviceSettingKind::VolumeLevel => (VOLUME_LEVEL_RESOLUTION, 0.0, 100.0),
            DeviceSettingKind::Distance => (DISTANCE_STEP_RESOLUTION, DISTANCE_MIN, DISTANCE_MAX),
            _ => return,
        };
        let current = match kind {
            DeviceSettingKind::TrebleEq => self.treble_eq.unwrap_or_default(),
            DeviceSettingKind::BassEq => self.bass_eq.unwrap_or_default(),
            DeviceSettingKind::CenterTrim => self.center_trim.unwrap_or_default(),
            DeviceSettingKind::VolumeTrim => self.volume_trim.unwrap_or_default(),
            DeviceSettingKind::VolumeLevel => self.volume_level.unwrap_or_default() as f64,
            DeviceSettingKind::Distance => self.distance.unwrap_or_default(),
            _ => unreachable!(),
        };
        let delta = step as f64 * step_resolution;
        let new = (current + delta).clamp(min, max);
        match kind {
            DeviceSettingKind::TrebleEq => self.treble_eq = Some(new),
            DeviceSettingKind::BassEq => self.bass_eq = Some(new),
            DeviceSettingKind::CenterTrim => self.center_trim = Some(new),
            DeviceSettingKind::VolumeTrim => self.volume_trim = Some(new),
            DeviceSettingKind::VolumeLevel => self.volume_level = Some(new as u8),
            DeviceSettingKind::Distance => self.distance = Some(new),
            _ => unreachable!(),
        }
    }

    fn toggle_set(&mut self, setting: &DeviceSetting) {
        match setting.kind() {
            DeviceSettingKind::VolumeLevel => {
                self.volume_level = self.volume_level.map(|_| None).unwrap_or(Some(0));
            }
            DeviceSettingKind::LedBrightness => {
                self.led_brightness = cycle_or_none(&self.led_brightness, LedBrightness::iter())
            }
            DeviceSettingKind::AudioPreset => {
                self.audio_preset = cycle_or_none(&self.audio_preset, AudioPreset::iter())
            }
            DeviceSettingKind::AudioReplayGain => {
                self.audio_replay_gain =
                    cycle_or_none(&self.audio_replay_gain, AudioReplayGain::iter())
            }
            DeviceSettingKind::VolumeTrim => {
                self.volume_trim = self.volume_trim.map(|_| None).unwrap_or_default()
            }
            DeviceSettingKind::SurroundUpmixer => {
                self.surround_upmixer = cycle_or_none(&self.surround_upmixer, SettingState::iter());
            }
            DeviceSettingKind::VolumeLeveler => {
                self.volume_leveler = cycle_or_none(&self.volume_leveler, SettingState::iter());
            }
            DeviceSettingKind::Virtualizer => {
                self.virtualizer = cycle_or_none(&self.virtualizer, SettingState::iter());
            }
            DeviceSettingKind::TrebleEq => {
                self.treble_eq = self.treble_eq.map(|_| None).unwrap_or(Some(0.0));
            }
            DeviceSettingKind::BassEq => {
                self.bass_eq = self.bass_eq.map(|_| None).unwrap_or(Some(0.0))
            }
            DeviceSettingKind::CenterTrim => {
                self.center_trim = self.center_trim.map(|_| None).unwrap_or(Some(0.0));
            }
            DeviceSettingKind::Distance => {
                self.distance = self.distance.map(|_| None).unwrap_or_default()
            }
            _ => {}
        }
    }

    fn value_text(&self, setting: &DeviceSetting, stylesheet: &Stylesheet) -> Span<'_> {
        let unset_text = if setting.is_required() {
            "unset (required)".fg(stylesheet.error_color)
        } else {
            "unset".fg(stylesheet.text_color)
        };

        match setting.kind() {
            DeviceSettingKind::VolumeLevel => match self.volume_level {
                Some(v) => format!("{v}").fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::LedBrightness => match self.led_brightness {
                Some(v) => v.to_string().fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::NodeName => match self.node_name.as_deref() {
                Some(s) if !s.is_empty() => s.fg(stylesheet.text_color),
                _ => unset_text,
            },
            DeviceSettingKind::AudioPreset => match self.audio_preset {
                Some(v) => v.to_string().fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::AudioReplayGain => match self.audio_replay_gain {
                Some(v) => v.to_string().fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::VolumeTrim => match self.volume_trim {
                Some(v) => format!("{v:.1} dB").fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::TrebleEq => match self.treble_eq {
                Some(v) => format!("{v:.1} dB").fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::BassEq => match self.bass_eq {
                Some(v) => format!("{v:.1} dB").fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::CenterTrim => match self.center_trim {
                Some(v) => format!("{v:.1} dB").fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::SurroundUpmixer => match self.surround_upmixer {
                Some(v) => v.to_string().fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::VolumeLeveler => match self.volume_leveler {
                Some(v) => v.to_string().fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::Virtualizer => match self.virtualizer {
                Some(v) => v.to_string().fg(stylesheet.text_color),
                None => unset_text,
            },
            DeviceSettingKind::Distance => match self.distance {
                Some(v) => format!("{v:.1} meter").fg(stylesheet.text_color),
                None => unset_text,
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceSetting {
    Required(DeviceSettingKind),
    Optional(DeviceSettingKind),
}

impl DeviceSetting {
    fn is_available(self, state: &DeviceState) -> bool {
        match self.kind() {
            DeviceSettingKind::LedBrightness => state
                .player_settings
                .as_ref()
                .is_some_and(|s| s.led_brightness.is_some()),
            DeviceSettingKind::AudioPreset => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.audio_preset.is_some()),
            DeviceSettingKind::AudioReplayGain => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.audio_replay_gain.is_some()),
            DeviceSettingKind::TrebleEq => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.equalizer_treble_db.is_some()),
            DeviceSettingKind::BassEq => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.equalizer_bass_db.is_some()),
            DeviceSettingKind::CenterTrim => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.equalizer_center_trim_db.is_some()),
            DeviceSettingKind::SurroundUpmixer => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.surround_upmixer.is_some()),
            DeviceSettingKind::VolumeLeveler => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.volume_leveler.is_some()),
            DeviceSettingKind::Virtualizer => state
                .audio_settings
                .as_ref()
                .is_some_and(|s| s.virtualizer.is_some()),
            _ => true,
        }
    }

    fn is_required(&self) -> bool {
        matches!(self, Self::Required(_))
    }

    fn kind(&self) -> DeviceSettingKind {
        match self {
            Self::Required(kind) => *kind,
            Self::Optional(kind) => *kind,
        }
    }

    fn label(&self) -> &'static str {
        match self.kind() {
            DeviceSettingKind::VolumeLevel => "Volume level",
            DeviceSettingKind::LedBrightness => "LED brightness",
            DeviceSettingKind::NodeName => "Device name",
            DeviceSettingKind::AudioPreset => "Audio preset",
            DeviceSettingKind::AudioReplayGain => "Replay gain",
            DeviceSettingKind::TrebleEq => "Treble EQ",
            DeviceSettingKind::BassEq => "Bass EQ",
            DeviceSettingKind::CenterTrim => "Center trim",
            DeviceSettingKind::VolumeTrim => "Volume trim",
            DeviceSettingKind::SurroundUpmixer => "Surround upmixer",
            DeviceSettingKind::VolumeLeveler => "Volume leveler",
            DeviceSettingKind::Virtualizer => "Virtualizer",
            DeviceSettingKind::Distance => "Distance",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeviceSettingKind {
    VolumeLevel,
    LedBrightness,
    NodeName,
    AudioPreset,
    AudioReplayGain,
    TrebleEq,
    BassEq,
    CenterTrim,
    VolumeTrim,
    SurroundUpmixer,
    VolumeLeveler,
    Virtualizer,
    Distance,
}

impl DeviceSettingKind {
    const fn optional(self) -> DeviceSetting {
        DeviceSetting::Optional(self)
    }

    const fn required(self) -> DeviceSetting {
        DeviceSetting::Required(self)
    }
}

#[derive(Debug, Default)]
pub struct NewOrEditProfileDialog {
    is_editing: bool,
    step: WizardStep,
    selected_profile_type: ProfileType,
    /// If the selected profile type is a (zone) group then the first
    /// entry is the group master, the remaining entries are slaves
    selected_devices_for_group: Vec<DeviceSettings>,
    profile_name_input: TextFieldState,
    group_name_input: TextFieldState,
    focused_device: Option<DeviceId>,
    focused_row: usize,
    inline_text_input: Option<TextFieldState>,
    source_selection_input: Option<SourceSelectionState>,
}

impl NewOrEditProfileDialog {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn edit(profile_name: String, profile: Profile) -> Self {
        let mut dialog = Self::new();
        dialog.is_editing = true;
        dialog.profile_name_input = TextFieldState::with_value(profile_name);
        dialog.step = WizardStep::EditDeviceSettings;

        let apply_source = |dialog: &mut Self, source: Option<SourceSelection>| {
            dialog.source_selection_input = source.map(|source| match source {
                SourceSelection::Input { input } => SourceSelectionState::Input(Some(input)),
                SourceSelection::Preset { preset_id } => {
                    SourceSelectionState::Preset(Some(preset_id))
                }
            });
        };

        match profile {
            Profile::Device(p) => {
                dialog.selected_profile_type = ProfileType::StandaloneDevice;
                dialog.selected_devices_for_group.push(DeviceSettings {
                    device_id: p.device_id,
                    volume_level: p.volume_level,
                    led_brightness: p.led_brightness,
                    node_name: p.node_name,
                    audio_preset: p.audio_preset,
                    audio_replay_gain: p.audio_replay_gain,
                    ..DeviceSettings::new(p.device_id)
                });
                apply_source(&mut dialog, p.source);
            }
            Profile::Group(p) => {
                dialog.selected_profile_type = ProfileType::NormalGroup;
                dialog.selected_devices_for_group.push(DeviceSettings {
                    device_id: p.master.device_id,
                    volume_level: p.master.volume_level,
                    led_brightness: p.master.led_brightness,
                    node_name: p.master.node_name,
                    audio_preset: p.master.audio_preset,
                    audio_replay_gain: p.master.audio_replay_gain,
                    treble_eq: p.master.treble_eq,
                    bass_eq: p.master.bass_eq,
                    center_trim: p.master.center_trim,
                    surround_upmixer: p.master.surround_upmixer,
                    volume_leveler: p.master.volume_leveler,
                    virtualizer: p.master.virtualizer,
                    volume_trim: None,
                    distance: None,
                });
                for slave in p.slaves {
                    dialog.selected_devices_for_group.push(DeviceSettings {
                        device_id: slave.device_id,
                        volume_level: slave.volume_level,
                        led_brightness: slave.led_brightness,
                        node_name: slave.node_name,
                        audio_preset: slave.audio_preset,
                        audio_replay_gain: None,
                        treble_eq: slave.treble_eq,
                        bass_eq: slave.bass_eq,
                        center_trim: slave.center_trim,
                        surround_upmixer: slave.surround_upmixer,
                        volume_leveler: slave.volume_leveler,
                        virtualizer: slave.virtualizer,
                        volume_trim: None,
                        distance: None,
                    });
                }
                apply_source(&mut dialog, p.source);
            }
            Profile::MultiplayerGroup(p) => {
                dialog.group_name_input =
                    TextFieldState::with_value(p.group_name.clone().unwrap_or_default());
                dialog.selected_profile_type = ProfileType::MultiplayerGroup;
                dialog.selected_devices_for_group.push(DeviceSettings {
                    device_id: p.master,
                    volume_level: p.volume_level,
                    led_brightness: p.led_brightness,
                    node_name: p.node_name,
                    audio_preset: p.audio_preset,
                    audio_replay_gain: p.audio_replay_gain,
                    treble_eq: p.treble_eq,
                    bass_eq: p.bass_eq,
                    center_trim: p.center_trim,
                    surround_upmixer: p.surround_upmixer,
                    volume_leveler: p.volume_leveler,
                    virtualizer: p.virtualizer,
                    volume_trim: None,
                    distance: None,
                });
                for slave in p.slaves {
                    dialog.selected_devices_for_group.push(DeviceSettings {
                        device_id: slave.device_id,
                        node_name: Some(slave.node_name),
                        volume_trim: slave.volume_trim,
                        led_brightness: slave.led_brightness,
                        volume_level: None,
                        audio_preset: None,
                        audio_replay_gain: None,
                        treble_eq: None,
                        bass_eq: None,
                        center_trim: None,
                        surround_upmixer: None,
                        volume_leveler: None,
                        virtualizer: None,
                        distance: None,
                    });
                }
                apply_source(&mut dialog, p.source);
            }
            Profile::HomeTheaterGroup(p) => {
                dialog.group_name_input =
                    TextFieldState::with_value(p.group_name.clone().unwrap_or_default());
                dialog.selected_profile_type = ProfileType::HomeTheaterGroup;
                dialog.selected_devices_for_group.push(DeviceSettings {
                    device_id: p.master,
                    volume_level: p.volume_level,
                    led_brightness: p.led_brightness,
                    node_name: p.node_name,
                    audio_preset: p.audio_preset,
                    audio_replay_gain: p.audio_replay_gain,
                    treble_eq: p.treble_eq,
                    bass_eq: p.bass_eq,
                    center_trim: p.center_trim,
                    surround_upmixer: p.surround_upmixer,
                    volume_leveler: p.volume_leveler,
                    virtualizer: p.virtualizer,
                    volume_trim: None,
                    distance: Some(p.distance),
                });
                dialog.selected_devices_for_group.push(DeviceSettings {
                    device_id: p.side_left.device_id,
                    node_name: Some(p.side_left.node_name),
                    volume_trim: p.side_left.volume_trim,
                    led_brightness: p.side_left.led_brightness,
                    volume_level: None,
                    audio_preset: None,
                    audio_replay_gain: None,
                    treble_eq: None,
                    bass_eq: None,
                    center_trim: None,
                    surround_upmixer: None,
                    volume_leveler: None,
                    virtualizer: None,
                    distance: Some(p.side_left.distance),
                });
                dialog.selected_devices_for_group.push(DeviceSettings {
                    device_id: p.side_right.device_id,
                    node_name: Some(p.side_right.node_name),
                    volume_trim: p.side_right.volume_trim,
                    led_brightness: p.side_right.led_brightness,
                    volume_level: None,
                    audio_preset: None,
                    audio_replay_gain: None,
                    treble_eq: None,
                    bass_eq: None,
                    center_trim: None,
                    surround_upmixer: None,
                    volume_leveler: None,
                    virtualizer: None,
                    distance: Some(p.side_right.distance),
                });

                apply_source(&mut dialog, p.source);
            }
        }

        dialog.focused_device = dialog
            .selected_devices_for_group
            .first()
            .map(|d| d.device_id);
        dialog
    }

    fn device_role(&self, device_id: &DeviceId) -> DeviceRole {
        match (
            self.selected_profile_type,
            self.selected_devices_for_group
                .iter()
                .position(|d| d.device_id == *device_id),
        ) {
            (ProfileType::HomeTheaterGroup, Some(0)) => DeviceRole::Front,
            (ProfileType::HomeTheaterGroup, Some(1)) => DeviceRole::SideLeft,
            (ProfileType::HomeTheaterGroup, Some(2)) => DeviceRole::SideRight,
            (ProfileType::HomeTheaterGroup, Some(_)) => DeviceRole::None,
            (ProfileType::NormalGroup | ProfileType::MultiplayerGroup, Some(0)) => {
                DeviceRole::Master
            }
            (ProfileType::NormalGroup | ProfileType::MultiplayerGroup, Some(_)) => {
                DeviceRole::Slave
            }
            (ProfileType::StandaloneDevice, Some(0)) => DeviceRole::Standalone,
            _ => DeviceRole::None,
        }
    }

    fn device_settings(&self, device_id: &DeviceId, state: &AppState) -> Vec<DeviceSetting> {
        let profile_settings = match self.selected_profile_type {
            ProfileType::MultiplayerGroup if self.device_role(device_id) == DeviceRole::Master => {
                vec![
                    DeviceSettingKind::VolumeLevel.optional(),
                    DeviceSettingKind::LedBrightness.optional(),
                    DeviceSettingKind::NodeName.optional(),
                    DeviceSettingKind::AudioPreset.optional(),
                    DeviceSettingKind::AudioReplayGain.optional(),
                    DeviceSettingKind::TrebleEq.optional(),
                    DeviceSettingKind::BassEq.optional(),
                    DeviceSettingKind::CenterTrim.optional(),
                    DeviceSettingKind::SurroundUpmixer.optional(),
                    DeviceSettingKind::VolumeLeveler.optional(),
                    DeviceSettingKind::Virtualizer.optional(),
                ]
            }
            ProfileType::MultiplayerGroup => vec![
                DeviceSettingKind::NodeName.required(),
                DeviceSettingKind::VolumeTrim.optional(),
                DeviceSettingKind::LedBrightness.optional(),
            ],
            ProfileType::HomeTheaterGroup if self.device_role(device_id) == DeviceRole::Front => {
                vec![
                    DeviceSettingKind::VolumeLevel.optional(),
                    DeviceSettingKind::LedBrightness.optional(),
                    DeviceSettingKind::NodeName.optional(),
                    DeviceSettingKind::AudioPreset.optional(),
                    DeviceSettingKind::AudioReplayGain.optional(),
                    DeviceSettingKind::TrebleEq.optional(),
                    DeviceSettingKind::BassEq.optional(),
                    DeviceSettingKind::CenterTrim.optional(),
                    DeviceSettingKind::SurroundUpmixer.optional(),
                    DeviceSettingKind::VolumeLeveler.optional(),
                    DeviceSettingKind::Virtualizer.optional(),
                    DeviceSettingKind::Distance.required(),
                ]
            }
            ProfileType::HomeTheaterGroup => vec![
                DeviceSettingKind::NodeName.required(),
                DeviceSettingKind::VolumeTrim.optional(),
                DeviceSettingKind::LedBrightness.optional(),
                DeviceSettingKind::Distance.required(),
            ],
            ProfileType::NormalGroup if self.device_role(device_id) == DeviceRole::Master => vec![
                DeviceSettingKind::VolumeLevel.optional(),
                DeviceSettingKind::LedBrightness.optional(),
                DeviceSettingKind::NodeName.optional(),
                DeviceSettingKind::AudioPreset.optional(),
                DeviceSettingKind::AudioReplayGain.optional(),
                DeviceSettingKind::TrebleEq.optional(),
                DeviceSettingKind::BassEq.optional(),
                DeviceSettingKind::CenterTrim.optional(),
                DeviceSettingKind::SurroundUpmixer.optional(),
                DeviceSettingKind::VolumeLeveler.optional(),
                DeviceSettingKind::Virtualizer.optional(),
            ],
            ProfileType::StandaloneDevice | ProfileType::NormalGroup => vec![
                DeviceSettingKind::VolumeLevel.optional(),
                DeviceSettingKind::LedBrightness.optional(),
                DeviceSettingKind::NodeName.optional(),
                DeviceSettingKind::AudioPreset.optional(),
                DeviceSettingKind::TrebleEq.optional(),
                DeviceSettingKind::BassEq.optional(),
                DeviceSettingKind::CenterTrim.optional(),
                DeviceSettingKind::SurroundUpmixer.optional(),
                DeviceSettingKind::VolumeLeveler.optional(),
                DeviceSettingKind::Virtualizer.optional(),
            ],
        };

        let device = state.find_device(device_id);
        let device_settings = self
            .selected_devices_for_group
            .iter()
            .find(|d| d.device_id == *device_id);

        profile_settings
            .into_iter()
            .filter(|kind| {
                device.map_or_else(
                    || device_settings.is_some_and(|s| s.is_set(kind)),
                    |device| kind.is_available(device),
                )
            })
            .collect()
    }

    fn adjust_focused_device_setting(&mut self, step: i8, state: &AppState) {
        let Some(device_id) = self.focused_device else {
            return;
        };
        let Some(setting) = self
            .device_settings(&device_id, state)
            .get(self.focused_row)
            .copied()
        else {
            return;
        };
        let Some(device) = self
            .selected_devices_for_group
            .iter_mut()
            .find(|d| d.device_id == device_id)
        else {
            return;
        };

        let audio_settings = state
            .find_device(&device_id)
            .and_then(|d| d.audio_settings.as_ref());

        device.adjust(&setting, step, audio_settings);
    }

    fn device_selection_block_reason(&self, state: &AppState) -> Option<String> {
        if self.selected_devices_for_group.len() < self.selected_profile_type.min_num_devices() {
            return Some(format!(
                "select min required amount of devices: {}",
                self.selected_profile_type.min_num_devices(),
            ));
        }

        if self.selected_profile_type.is_multiplayer_group() {
            if !self
                .selected_devices_for_group
                .first()
                .and_then(|d| state.find_device(&d.device_id))
                .and_then(|d| d.group_status.as_ref())
                .and_then(|s| s.zone_options.as_ref())
                .is_some_and(|o| o.is_master_capable())
            {
                return Some("selected master device is not master capable".to_owned());
            }

            if !self.selected_devices_for_group.iter().skip(1).all(|d| {
                state
                    .find_device(&d.device_id)
                    .and_then(|d| d.group_status.as_ref())
                    .and_then(|s| s.zone_options.as_ref())
                    .is_some_and(|o| o.is_slave_capable())
            }) {
                return Some("all slaves must be slave-capable devices".to_owned());
            }
        }

        if self.selected_profile_type.is_home_theater_group() {
            let mut devices = self.selected_devices_for_group.iter();
            if !devices
                .next()
                .and_then(|d| state.find_device(&d.device_id))
                .and_then(|d| d.group_status.as_ref())
                .and_then(|s| s.zone_options.as_ref())
                .is_some_and(|o| o.is_front_capable())
            {
                return Some("selected master device is not front capable".to_owned());
            }

            if !devices
                .next()
                .and_then(|d| state.find_device(&d.device_id))
                .and_then(|d| d.group_status.as_ref())
                .and_then(|s| s.zone_options.as_ref())
                .is_some_and(|o| o.is_side_left_capable())
            {
                return Some("selected slave device is not side left capable".to_owned());
            }

            if !devices
                .next()
                .and_then(|d| state.find_device(&d.device_id))
                .and_then(|d| d.group_status.as_ref())
                .and_then(|s| s.zone_options.as_ref())
                .is_some_and(|o| o.is_side_left_capable())
            {
                return Some("selected slave device is not side right capable".to_owned());
            }
        }

        None
    }

    fn edit_settings_block_reason(&self, state: &AppState) -> Option<String> {
        let device_count = self.selected_devices_for_group.len();
        if device_count == 0 {
            return None;
        }

        let focused_index = self
            .selected_devices_for_group
            .iter()
            .position(|d| self.focused_device.is_some_and(|id| d.device_id == id))
            .unwrap_or_default();

        for offset in 0..device_count {
            let device_index = (focused_index + offset) % device_count;
            let device = self.selected_devices_for_group.get(device_index)?;

            if let Some(setting) = self
                .device_settings(&device.device_id, state)
                .iter()
                .find(|s| s.is_required() && !device.is_set(s))
            {
                let reason = if device_index == focused_index {
                    format!("missing required setting '{}'", setting.label())
                } else {
                    format!(
                        "missing required setting '{}' for device {}",
                        setting.label(),
                        device_index + 1
                    )
                };
                return Some(reason);
            }
        }

        None
    }

    fn source_selection_block_reason(&self) -> Option<String> {
        match self.source_selection_input.as_ref()? {
            SourceSelectionState::Input(None) => Some("select an input source".to_owned()),
            SourceSelectionState::Input(Some(s)) if s.trim().is_empty() => {
                Some("type an input source name".to_owned())
            }
            SourceSelectionState::Preset(None) => Some("select a preset".to_owned()),
            SourceSelectionState::Preset(Some(preset_id)) if *preset_id == 0 => {
                Some("preset id must be greater than 0".to_owned())
            }
            _ => None,
        }
    }

    fn build_profile(&self) -> anyhow::Result<Profile> {
        let source = self.source_selection_input.clone().and_then(|i| match i {
            SourceSelectionState::Input(Some(input)) => Some(SourceSelection::Input { input }),
            SourceSelectionState::Preset(Some(preset_id)) => {
                Some(SourceSelection::Preset { preset_id })
            }
            _ => None,
        });
        let group_name = match self.group_name_input.value().trim() {
            "" => None,
            s => Some(s.to_owned()),
        };

        let profile = match self.selected_profile_type {
            ProfileType::NormalGroup => {
                let (mut masters, slaves): (Vec<_>, Vec<_>) = self
                    .selected_devices_for_group
                    .iter()
                    .map(|d| GroupProfileDevice {
                        device_id: d.device_id,
                        volume_level: d.volume_level,
                        led_brightness: d.led_brightness,
                        node_name: d.node_name.clone(),
                        audio_preset: d.audio_preset,
                        audio_replay_gain: d.audio_replay_gain,
                        treble_eq: d.treble_eq,
                        bass_eq: d.bass_eq,
                        center_trim: d.center_trim,
                        surround_upmixer: d.surround_upmixer,
                        virtualizer: d.virtualizer,
                        volume_leveler: d.volume_leveler,
                    })
                    .partition(|d| self.device_role(&d.device_id) == DeviceRole::Master);

                anyhow::ensure!(masters.len() == 1, "master not found");
                anyhow::ensure!(!slaves.is_empty(), "slaves not found");

                Profile::Group(GroupProfile {
                    source,
                    master: masters.remove(0),
                    slaves,
                    ungroup_extra: None,
                })
            }
            ProfileType::MultiplayerGroup => {
                let master = self
                    .selected_devices_for_group
                    .iter()
                    .find(|d| self.device_role(&d.device_id) == DeviceRole::Master)
                    .context("no master")?;
                let slaves = self
                    .selected_devices_for_group
                    .iter()
                    .filter(|d| self.device_role(&d.device_id) == DeviceRole::Slave)
                    .map(|d| {
                        anyhow::Ok(MultiplayerGroupProfileSlave {
                            device_id: d.device_id,
                            led_brightness: d.led_brightness,
                            node_name: d.node_name.clone().context("missing node name")?,
                            volume_trim: d.volume_trim,
                        })
                    })
                    .try_collect()?;

                Profile::MultiplayerGroup(MultiplayerGroupProfile {
                    slaves,
                    source,
                    group_name,
                    master: master.device_id,
                    volume_level: master.volume_level,
                    node_name: master.node_name.clone(),
                    audio_preset: master.audio_preset,
                    audio_replay_gain: master.audio_replay_gain,
                    treble_eq: master.treble_eq,
                    bass_eq: master.bass_eq,
                    center_trim: master.center_trim,
                    surround_upmixer: master.surround_upmixer,
                    virtualizer: master.virtualizer,
                    volume_leveler: master.volume_leveler,
                    led_brightness: master.led_brightness,
                    ungroup_extra: None,
                })
            }
            ProfileType::StandaloneDevice => {
                let device = self
                    .selected_devices_for_group
                    .first()
                    .context("no device")?;
                Profile::Device(DeviceProfile {
                    source,
                    device_id: device.device_id,
                    volume_level: device.volume_level,
                    node_name: device.node_name.clone(),
                    audio_preset: device.audio_preset,
                    audio_replay_gain: device.audio_replay_gain,
                    treble_eq: device.treble_eq,
                    bass_eq: device.bass_eq,
                    center_trim: device.center_trim,
                    surround_upmixer: device.surround_upmixer,
                    virtualizer: device.virtualizer,
                    volume_leveler: device.volume_leveler,
                    led_brightness: device.led_brightness,
                })
            }
            ProfileType::HomeTheaterGroup => {
                let master = self
                    .selected_devices_for_group
                    .iter()
                    .find(|d| self.device_role(&d.device_id) == DeviceRole::Front)
                    .context("no master/front")?;
                let side_left = self
                    .selected_devices_for_group
                    .iter()
                    .find(|d| self.device_role(&d.device_id) == DeviceRole::SideLeft)
                    .map(|d| {
                        anyhow::Ok(HomeTheaterGroupProfileSlave {
                            device_id: d.device_id,
                            led_brightness: d.led_brightness,
                            node_name: d.node_name.clone().context("missing node name")?,
                            volume_trim: d.volume_trim,
                            distance: d.distance.context("missing distance")?,
                        })
                    })
                    .transpose()?
                    .context("no side left")?;
                let side_right = self
                    .selected_devices_for_group
                    .iter()
                    .find(|d| self.device_role(&d.device_id) == DeviceRole::SideRight)
                    .map(|d| {
                        anyhow::Ok(HomeTheaterGroupProfileSlave {
                            device_id: d.device_id,
                            led_brightness: d.led_brightness,
                            node_name: d.node_name.clone().context("missing node name")?,
                            volume_trim: d.volume_trim,
                            distance: d.distance.context("missing distance")?,
                        })
                    })
                    .transpose()?
                    .context("no side right")?;

                Profile::HomeTheaterGroup(HomeTheaterGroupProfile {
                    side_right,
                    side_left,
                    source,
                    group_name,
                    master: master.device_id,
                    distance: master.distance.context("missing distance")?,
                    volume_level: master.volume_level,
                    node_name: master.node_name.clone(),
                    audio_preset: master.audio_preset,
                    audio_replay_gain: master.audio_replay_gain,
                    treble_eq: master.treble_eq,
                    bass_eq: master.bass_eq,
                    center_trim: master.center_trim,
                    surround_upmixer: master.surround_upmixer,
                    virtualizer: master.virtualizer,
                    volume_leveler: master.volume_leveler,
                    led_brightness: master.led_brightness,
                    ungroup_extra: None,
                })
            }
        };

        profile.validate()?;
        Ok(profile)
    }

    fn render_select_profile_type(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let [body, footer] = area.layout(
            &Layout::new(
                Direction::Vertical,
                [Constraint::Fill(1), Constraint::Length(1)],
            )
            .margin(1),
        );
        let [list_area, description_area] = body.layout(
            &Layout::new(
                Direction::Vertical,
                [
                    Constraint::Length(ProfileType::iter().len() as u16),
                    Constraint::Fill(1),
                ],
            )
            .spacing(1)
            .margin(1),
        );

        let mut selected = None;
        let list = ProfileType::iter()
            .enumerate()
            .map(|(index, ty)| {
                if ty == self.selected_profile_type {
                    selected = Some(index);
                }

                ty.list_text().fg(ctx.stylesheet.text_color)
            })
            .collect::<List>()
            .highlight_symbol("> ".fg(ctx.stylesheet.highlight_color).bold())
            .highlight_style(Style::new().bg(ctx.stylesheet.accent_color_dark).bold());
        StatefulWidget::render(
            list,
            list_area,
            ctx.buffer,
            &mut ListState::default().with_selected(selected),
        );

        let mut description = Text::default();
        description.push_line(
            Line::from(self.selected_profile_type.description_text())
                .fg(ctx.stylesheet.text_color_sub),
        );
        let description = Paragraph::new(description)
            .wrap(Wrap { trim: false })
            .alignment(Alignment::Center);
        description.render(description_area, ctx.buffer);

        Keybindings::new(&[("🡳/🡱", "Selection"), ("ESC", "Close"), ("ENTER", "Next")])
            .render(footer, ctx);
    }

    fn render_select_devices(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let [body, footer] = area.layout(
            &Layout::new(
                Direction::Vertical,
                [Constraint::Fill(1), Constraint::Length(1)],
            )
            .margin(1),
        );

        let devices: Vec<_> = ctx
            .state
            .sorted_device_state_iter()
            .map(|(id, state)| (*id, state))
            .collect();

        if devices.is_empty() {
            let area = body.centered(Constraint::Length(30), Constraint::Length(1));
            let text = Paragraph::new(
                Line::from("Detecting devices... ⏳".fg(ctx.stylesheet.accent_color))
                    .alignment(Alignment::Center),
            );
            text.render(area, ctx.buffer);
            Keybindings::new(&[("u", "Ungroup all devices"), ("ESC", "Close")]).render(footer, ctx);
        } else {
            let [list_area, hint_area] = body.layout(
                &Layout::new(
                    Direction::Vertical,
                    [
                        Constraint::Length(devices.len().min(10) as u16),
                        Constraint::Fill(1),
                    ],
                )
                .spacing(1)
                .margin(1),
            );

            let mut selected = None;
            let list = devices
                .iter()
                .enumerate()
                .map(|(index, (device_id, state))| {
                    if self.focused_device.is_some_and(|d| d == *device_id) {
                        selected = Some(index);
                    }

                    let DeviceState { group_status, .. } = &state;
                    let device_name = ctx
                        .state
                        .device_name(device_id)
                        .unwrap_or_else(|| device_id.to_string());
                    let device_model = ctx
                        .state
                        .device_model(device_id)
                        .unwrap_or("N/A".to_string());

                    let mut line = vec![match self.device_role(device_id) {
                        DeviceRole::Master => "MASTER ".fg(ctx.stylesheet.highlight_color).bold(),
                        DeviceRole::Front => "FRONT ".fg(ctx.stylesheet.highlight_color).bold(),
                        DeviceRole::SideLeft => {
                            "SIDE LEFT ".fg(ctx.stylesheet.highlight_color_dark).bold()
                        }
                        DeviceRole::SideRight => {
                            "SIDE RIGHT ".fg(ctx.stylesheet.highlight_color_dark).bold()
                        }
                        DeviceRole::Slave | DeviceRole::Standalone => {
                            "☑ ".fg(ctx.stylesheet.text_color).bold()
                        }
                        DeviceRole::None => "☐ ".fg(ctx.stylesheet.text_color_sub).bold(),
                    }];
                    line.push(device_name.fg(ctx.stylesheet.text_color));
                    line.push(format!(" ({device_model})").fg(ctx.stylesheet.text_color_sub));
                    if self.selected_profile_type.is_multiplayer_group() {
                        let (is_master_capable, is_slave_capable) = group_status
                            .as_ref()
                            .and_then(|s| s.zone_options.as_ref())
                            .map(|o| (o.is_master_capable(), o.is_slave_capable()))
                            .unwrap_or_default();
                        let mut capabilities = Vec::new();
                        if is_master_capable {
                            capabilities.push('M');
                        }
                        if is_slave_capable {
                            capabilities.push('S');
                        }
                        if !capabilities.is_empty() {
                            line.push(
                                format!(" [{}]", capabilities.iter().join("/"))
                                    .fg(ctx.stylesheet.highlight_color)
                                    .bold(),
                            );
                        }
                    }
                    if self.selected_profile_type.is_home_theater_group() {
                        let (is_front_capable, is_side_left_capable, is_side_right_capable) =
                            group_status
                                .as_ref()
                                .and_then(|s| s.zone_options.as_ref())
                                .map(|o| {
                                    (
                                        o.is_front_capable(),
                                        o.is_side_left_capable(),
                                        o.is_side_right_capable(),
                                    )
                                })
                                .unwrap_or_default();
                        let mut capabilities = Vec::new();
                        if is_front_capable {
                            capabilities.push('F');
                        }
                        if is_side_left_capable {
                            capabilities.push('L');
                        }
                        if is_side_right_capable {
                            capabilities.push('R');
                        }
                        if !capabilities.is_empty() {
                            line.push(
                                format!(" [{}]", capabilities.iter().join("/"))
                                    .fg(ctx.stylesheet.highlight_color)
                                    .bold(),
                            );
                        }
                    }
                    if group_status.as_ref().is_some_and(|s| s.am_i_grouped()) {
                        line.push(" — ".fg(ctx.stylesheet.text_color_sub));
                        line.push("currently grouped".fg(ctx.stylesheet.error_color).bold());
                    }

                    Line::from(line)
                })
                .collect::<List>()
                .highlight_symbol("> ".fg(ctx.stylesheet.highlight_color).bold())
                .highlight_style(Style::new().bg(ctx.stylesheet.accent_color_dark).bold());
            StatefulWidget::render(
                list,
                list_area,
                ctx.buffer,
                &mut ListState::default().with_selected(selected),
            );

            if let Some(reason) = self.device_selection_block_reason(ctx.state) {
                Line::from(reason)
                    .fg(ctx.stylesheet.error_color)
                    .bold()
                    .alignment(Alignment::Center)
                    .render(hint_area, ctx.buffer);
                Keybindings::new(&[
                    ("🡳/🡱", "Selection"),
                    ("SPACE", "Select device"),
                    ("u", "Ungroup all devices"),
                    ("ESC", "Close"),
                ])
                .render(footer, ctx);
            } else {
                Line::from("selection OK")
                    .fg(ctx.stylesheet.success_color)
                    .bold()
                    .alignment(Alignment::Center)
                    .render(hint_area, ctx.buffer);
                Keybindings::new(&[
                    ("🡳/🡱", "Selection"),
                    ("SPACE", "Select device"),
                    ("u", "Ungroup all devices"),
                    ("ESC", "Close"),
                    ("ENTER", "Next"),
                ])
                .render(footer, ctx);
            };
        }
    }

    fn render_edit_device_settings(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let [body, footer] = area.layout(
            &Layout::new(
                Direction::Vertical,
                [Constraint::Fill(1), Constraint::Length(1)],
            )
            .margin(1),
        );
        let [header_area, list_area, input_or_hint_area] = body.layout(
            &Layout::new(
                Direction::Vertical,
                [
                    Constraint::Length(1),
                    Constraint::Fill(1),
                    Constraint::Length(3),
                ],
            )
            .spacing(1),
        );

        let device_count = self.selected_devices_for_group.len();
        let device_index = self
            .selected_devices_for_group
            .iter()
            .position(|d| {
                self.focused_device
                    .is_some_and(|device_id| d.device_id == device_id)
            })
            .unwrap_or_default();
        let device = self.selected_devices_for_group.get(device_index);

        let device_name = device
            .map(|d| {
                ctx.state
                    .device_name(&d.device_id)
                    .unwrap_or_else(|| d.device_id.to_string())
            })
            .unwrap_or_default();
        let header = Line::from(vec![
            format!("device {} of {device_count}: ", device_index + 1)
                .fg(ctx.stylesheet.text_color_sub),
            device_name.fg(ctx.stylesheet.text_color).bold(),
        ]);
        header.render(header_area, ctx.buffer);

        let list = self
            .focused_device
            .iter()
            .flat_map(|device_id| self.device_settings(device_id, ctx.state))
            .map(|setting| {
                let value = device
                    .map(|d| d.value_text(&setting, ctx.stylesheet))
                    .unwrap_or_else(|| "N/A".fg(ctx.stylesheet.text_color));
                Line::from(vec![
                    format!("{:<20}", setting.label()).fg(ctx.stylesheet.text_color_sub),
                    value,
                ])
            })
            .collect::<List>()
            .highlight_symbol("> ".fg(ctx.stylesheet.highlight_color).bold())
            .highlight_style(Style::new().bg(ctx.stylesheet.accent_color_dark).bold());
        StatefulWidget::render(
            list,
            list_area,
            ctx.buffer,
            &mut ListState::default().with_selected(Some(self.focused_row)),
        );

        if let Some(mut text_input) = self.inline_text_input.clone() {
            TextField::new()
                .block(
                    Block::bordered()
                        .border_type(BorderType::Thick)
                        .fg(ctx.stylesheet.highlight_color),
                )
                .label_style(Style::new().fg(ctx.stylesheet.text_color_sub))
                .text_style(Style::new().fg(ctx.stylesheet.text_color))
                .render(input_or_hint_area, ctx.buffer, &mut text_input);
            Keybindings::new(&[("ESC", "Cancel"), ("ENTER", "Confirm")]).render(footer, ctx);

            return;
        }

        if let Some(reason) = self.edit_settings_block_reason(ctx.state) {
            Line::from(reason)
                .fg(ctx.stylesheet.error_color)
                .bold()
                .alignment(Alignment::Center)
                .render(input_or_hint_area, ctx.buffer);
            Keybindings::new(&[
                ("🡳/🡱", "Setting"),
                ("🡰/🡲", "Adjust"),
                ("SPACE", "Toggle / Edit"),
                ("TAB", "Change Device"),
                ("ESC", "Close"),
            ])
            .render(footer, ctx);
        } else {
            Line::from("settings OK")
                .fg(ctx.stylesheet.success_color)
                .bold()
                .alignment(Alignment::Center)
                .render(input_or_hint_area, ctx.buffer);
            Keybindings::new(&[
                ("🡳/🡱", "Setting"),
                ("🡰/🡲", "Adjust"),
                ("SPACE", "Toggle / Edit"),
                ("TAB", "Device"),
                ("ENTER", "Next"),
                ("ESC", "Close"),
            ])
            .render(footer, ctx);
        };
    }

    fn render_select_source_input(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        const TABS_LABEL: &str = "Select the input source:";

        let [body, footer] = area.layout(
            &Layout::new(
                Direction::Vertical,
                [Constraint::Fill(1), Constraint::Length(1)],
            )
            .margin(1),
        );
        let [header_area, list_area, input_or_hint_area] = body.layout(
            &Layout::new(
                Direction::Vertical,
                [
                    Constraint::Length(1),
                    Constraint::Fill(1),
                    Constraint::Length(3),
                ],
            )
            .spacing(1)
            .margin(1),
        );
        let [tabs_label_area, tabs_area] = header_area.layout(
            &Layout::new(
                Direction::Horizontal,
                [
                    Constraint::Length(TABS_LABEL.len() as u16),
                    Constraint::Fill(1),
                ],
            )
            .spacing(1),
        );

        Line::from(TABS_LABEL)
            .fg(ctx.stylesheet.text_color)
            .bold()
            .alignment(Alignment::Center)
            .render(tabs_label_area, ctx.buffer);
        Tabs::new(["Keep current", "Select input", "Load preset"])
            .select(match self.source_selection_input {
                None => 0,
                Some(SourceSelectionState::Input(..)) => 1,
                Some(SourceSelectionState::Preset(..)) => 2,
            })
            .style(Style::default().fg(ctx.stylesheet.text_color))
            .divider(DOT_DIVIDER.fg(ctx.stylesheet.text_color_sub))
            .highlight_style(Style::default().bg(ctx.stylesheet.accent_color_dark).bold())
            .render(tabs_area, ctx.buffer);

        match self.source_selection_input.as_ref() {
            None => {
                let text = Paragraph::new(
                    Line::from("This profile will keep the current source selection.")
                        .fg(ctx.stylesheet.text_color_sub)
                        .bold()
                        .alignment(Alignment::Center),
                );
                text.render(list_area, ctx.buffer);

                Keybindings::new(&[("TAB", "Change Input"), ("ESC", "Close"), ("ENTER", "Next")])
                    .render(footer, ctx);
            }
            Some(SourceSelectionState::Input(selection)) => {
                let mut selected = None;
                let list = self
                    .selected_devices_for_group
                    .first()
                    .and_then(|d| ctx.state.find_device(&d.device_id))
                    .and_then(|d| d.input_selection.as_ref())
                    .iter()
                    .flat_map(|i| i.item.iter())
                    .enumerate()
                    .map(|(index, item)| {
                        if selection
                            .as_ref()
                            .is_some_and(|s| s.eq_ignore_ascii_case(&item.text))
                        {
                            selected = Some(index);
                        }

                        item.text.to_owned().fg(ctx.stylesheet.text_color)
                    })
                    .collect::<List>()
                    .highlight_symbol("> ".fg(ctx.stylesheet.highlight_color).bold())
                    .highlight_style(Style::new().bg(ctx.stylesheet.accent_color_dark).bold());
                StatefulWidget::render(
                    list,
                    list_area,
                    ctx.buffer,
                    &mut ListState::default().with_selected(selected),
                );

                if let Some(reason) = self.source_selection_block_reason() {
                    Line::from(reason)
                        .fg(ctx.stylesheet.error_color)
                        .bold()
                        .alignment(Alignment::Center)
                        .render(input_or_hint_area, ctx.buffer);
                } else if let Some(input) = selection.as_deref()
                    && selected.is_none()
                {
                    Line::from(format!(
                        "NB: Current input source '{input}' is not available."
                    ))
                    .fg(ctx.stylesheet.text_color_sub)
                    .bold()
                    .alignment(Alignment::Center)
                    .render(input_or_hint_area, ctx.buffer);
                } else {
                    Line::from("NB: Some input sources are only available when connected or configured via the app.")
                        .fg(ctx.stylesheet.text_color_sub)
                        .bold()
                        .alignment(Alignment::Center)
                        .render(input_or_hint_area, ctx.buffer);
                };
                Keybindings::new(&[
                    ("TAB", "Change Input"),
                    ("🡳/🡱", "Selection"),
                    ("ESC", "Close"),
                    ("ENTER", "Next"),
                ])
                .render(footer, ctx);
            }
            Some(SourceSelectionState::Preset(selection)) => {
                let mut selected = None;
                let list = self
                    .selected_devices_for_group
                    .first()
                    .and_then(|d| ctx.state.find_device(&d.device_id))
                    .and_then(|d| d.presets.as_ref())
                    .iter()
                    .flat_map(|i| i.preset.iter())
                    .enumerate()
                    .map(|(index, preset)| {
                        if selection.as_ref().is_some_and(|s| *s == *preset.id) {
                            selected = Some(index);
                        }

                        preset.name.to_owned().fg(ctx.stylesheet.text_color)
                    })
                    .collect::<List>()
                    .highlight_symbol("> ".fg(ctx.stylesheet.highlight_color).bold())
                    .highlight_style(Style::new().bg(ctx.stylesheet.accent_color_dark).bold());
                StatefulWidget::render(
                    list,
                    list_area,
                    ctx.buffer,
                    &mut ListState::default().with_selected(selected),
                );

                if let Some(reason) = self.source_selection_block_reason() {
                    Line::from(reason)
                        .fg(ctx.stylesheet.error_color)
                        .bold()
                        .alignment(Alignment::Center)
                        .render(input_or_hint_area, ctx.buffer);
                    Keybindings::new(&[("🡳/🡱", "Selection"), ("ENTER", "Next"), ("ESC", "Close")])
                        .render(footer, ctx);
                } else if let Some(preset_id) = selection.as_ref()
                    && selected.is_none()
                {
                    Line::from(format!(
                        "NB: Current preset ({preset_id}) is not available."
                    ))
                    .fg(ctx.stylesheet.text_color_sub)
                    .bold()
                    .alignment(Alignment::Center)
                    .render(input_or_hint_area, ctx.buffer);
                }

                Keybindings::new(&[
                    ("TAB", "Change Input"),
                    ("🡳/🡱", "Selection"),
                    ("ESC", "Close"),
                    ("ENTER", "Next"),
                ])
                .render(footer, ctx);
            }
        }
    }

    fn render_choose_group_name(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let [body, footer] = area.layout(&Layout::new(
            Direction::Vertical,
            [Constraint::Fill(1), Constraint::Length(1)],
        ));
        let [input_area, hint_area] = body.layout(
            &Layout::new(
                Direction::Vertical,
                [Constraint::Length(3), Constraint::Fill(1)],
            )
            .spacing(1)
            .margin(1),
        );

        let input = TextField::with_label("group name")
            .block(
                Block::bordered()
                    .border_type(BorderType::Thick)
                    .fg(ctx.stylesheet.highlight_color),
            )
            .label_style(Style::new().fg(ctx.stylesheet.text_color_sub))
            .text_style(Style::new().fg(ctx.stylesheet.text_color));
        input.render(input_area, ctx.buffer, &mut self.group_name_input.clone());

        Line::from("NB: the group name is not set if empty")
            .fg(ctx.stylesheet.text_color_sub)
            .alignment(Alignment::Center)
            .render(hint_area, ctx.buffer);
        Keybindings::new(&[("ESC", "Close"), ("ENTER", "Confirm")]).render(footer, ctx);
    }

    fn render_choose_profile_name(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let [body, footer] = area.layout(&Layout::new(
            Direction::Vertical,
            [Constraint::Fill(1), Constraint::Length(1)],
        ));
        let [input_area, hint_area] = body.layout(
            &Layout::new(
                Direction::Vertical,
                [Constraint::Length(3), Constraint::Length(1)],
            )
            .spacing(1)
            .margin(1),
        );

        let input = TextField::with_label("profile name")
            .block(
                Block::bordered()
                    .border_type(BorderType::Thick)
                    .fg(ctx.stylesheet.highlight_color),
            )
            .label_style(Style::new().fg(ctx.stylesheet.text_color_sub))
            .text_style(Style::new().fg(ctx.stylesheet.text_color));
        input.render(input_area, ctx.buffer, &mut self.profile_name_input.clone());

        if let Err(error) = validate_profile_name(self.profile_name_input.value()) {
            Line::from(format!("{error}"))
                .fg(ctx.stylesheet.error_color)
                .bold()
                .alignment(Alignment::Center)
                .render(hint_area, ctx.buffer);
            Keybindings::new(&[("ESC", "Close")]).render(footer, ctx);
        } else {
            Line::from("profile name OK")
                .fg(ctx.stylesheet.success_color)
                .alignment(Alignment::Center)
                .render(hint_area, ctx.buffer);
            Keybindings::new(&[("ESC", "Close"), ("ENTER", "Confirm")]).render(footer, ctx);
        };
    }
}

impl DialogComponent for NewOrEditProfileDialog {
    fn on_key_press(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        state: &AppState,
    ) -> Option<DialogEvent> {
        match (self.step, code) {
            // Select profile type
            (WizardStep::SelectProfileType, KeyCode::Enter) => {
                self.step = WizardStep::SelectDevices;
                self.focused_device = state
                    .sorted_device_state_iter()
                    .map(|(device_id, _)| *device_id)
                    .next();
                None
            }
            (WizardStep::SelectProfileType, KeyCode::Up) => {
                self.selected_profile_type =
                    select_previous(ProfileType::iter(), |t| t, Some(self.selected_profile_type))
                        .unwrap_or_default();
                None
            }
            (WizardStep::SelectProfileType, KeyCode::Down) => {
                self.selected_profile_type =
                    select_next(ProfileType::iter(), |t| t, Some(self.selected_profile_type))
                        .unwrap_or_default();
                None
            }

            // Select devices
            (WizardStep::SelectDevices, KeyCode::Enter) => {
                if self.device_selection_block_reason(state).is_none() {
                    self.focused_device =
                        self.selected_devices_for_group.first().map(|d| d.device_id);
                    self.step = WizardStep::EditDeviceSettings;
                }
                None
            }
            (WizardStep::SelectDevices, KeyCode::Up) => {
                self.focused_device = select_previous(
                    state.sorted_device_state_iter(),
                    |(device_id, _)| *device_id,
                    self.focused_device,
                );
                None
            }
            (WizardStep::SelectDevices, KeyCode::Down) => {
                self.focused_device = select_next(
                    state.sorted_device_state_iter(),
                    |(device_id, _)| *device_id,
                    self.focused_device,
                );
                None
            }
            (WizardStep::SelectDevices, KeyCode::Char(' ')) => {
                if let Some(device_id) = self.focused_device {
                    if let Some(index) = self
                        .selected_devices_for_group
                        .iter()
                        .position(|d| d.device_id == device_id)
                    {
                        if matches!(
                            self.device_role(&device_id),
                            DeviceRole::Master | DeviceRole::Front
                        ) {
                            self.selected_devices_for_group.clear();
                        } else {
                            self.selected_devices_for_group.remove(index);
                        }
                    } else if self.selected_devices_for_group.len()
                        < self.selected_profile_type.max_num_devices()
                    {
                        if self.selected_profile_type.is_multiplayer_group() {
                            // For multiplayer groups the first selected device becomes the master, the rest become slaves
                            let (is_master_capable, is_slave_capable) = state
                                .find_device(&device_id)
                                .and_then(|d| d.group_status.as_ref())
                                .and_then(|s| s.zone_options.as_ref())
                                .map(|o| (o.is_master_capable(), o.is_slave_capable()))
                                .unwrap_or_default();

                            if self.selected_devices_for_group.is_empty() {
                                // First device must be master capable
                                if is_master_capable {
                                    self.selected_devices_for_group
                                        .push(DeviceSettings::new(device_id));
                                }
                            } else if is_slave_capable {
                                // Other devices must be slave capable
                                self.selected_devices_for_group
                                    .push(DeviceSettings::new(device_id));
                            }
                        } else if self.selected_profile_type.is_home_theater_group() {
                            // For multiplayer groups the first selected device becomes the master, the rest become slaves
                            let (is_front_capable, is_side_left_capable, is_side_right_capable) =
                                state
                                    .find_device(&device_id)
                                    .and_then(|d| d.group_status.as_ref())
                                    .and_then(|s| s.zone_options.as_ref())
                                    .map(|o| {
                                        (
                                            o.is_front_capable(),
                                            o.is_side_left_capable(),
                                            o.is_side_right_capable(),
                                        )
                                    })
                                    .unwrap_or_default();
                            if match self.selected_devices_for_group.len() {
                                0 if is_front_capable => true,
                                1 if is_side_left_capable => true,
                                2 if is_side_right_capable => true,
                                _ => false,
                            } {
                                self.selected_devices_for_group
                                    .push(DeviceSettings::new(device_id));
                            }
                        } else {
                            self.selected_devices_for_group
                                .push(DeviceSettings::new(device_id));
                        }
                    }
                }
                None
            }
            (WizardStep::SelectDevices, KeyCode::Char('u') | KeyCode::Char('U')) => {
                Some(DialogEvent::Actions(vec![UserAction::UngroupAll]))
            }

            // Edit devices
            (WizardStep::EditDeviceSettings, KeyCode::Esc) if self.inline_text_input.is_some() => {
                self.inline_text_input = None;
                None
            }
            (WizardStep::EditDeviceSettings, KeyCode::Enter)
                if let Some(text_input) = self
                    .inline_text_input
                    .as_ref()
                    .map(|i| i.value().trim().to_owned()) =>
            {
                if let Some((setting, device)) = self.focused_device.and_then(|device_id| {
                    Some((
                        self.device_settings(&device_id, state)
                            .get(self.focused_row)?
                            .to_owned(),
                        self.selected_devices_for_group
                            .iter_mut()
                            .find(|d| d.device_id == device_id)?,
                    ))
                }) && setting.kind() == DeviceSettingKind::NodeName
                {
                    device.node_name = if text_input.is_empty() {
                        None
                    } else {
                        Some(text_input)
                    }
                }
                self.inline_text_input = None;
                None
            }
            (WizardStep::EditDeviceSettings, _)
                if let Some(text_input) = self.inline_text_input.as_mut() =>
            {
                text_input.on_key_press(code, modifiers);
                None
            }
            (WizardStep::EditDeviceSettings, KeyCode::Enter) => {
                if self.edit_settings_block_reason(state).is_none() {
                    self.step = WizardStep::SelectSourceInput;
                    self.focused_row = 0;
                    self.focused_device = None;
                }
                None
            }
            (WizardStep::EditDeviceSettings, KeyCode::Char(' ')) => {
                if let Some((setting, device)) = self.focused_device.and_then(|device_id| {
                    Some((
                        self.device_settings(&device_id, state)
                            .get(self.focused_row)?
                            .to_owned(),
                        self.selected_devices_for_group
                            .iter_mut()
                            .find(|d| d.device_id == device_id)?,
                    ))
                }) {
                    match setting.kind() {
                        DeviceSettingKind::NodeName => {
                            self.inline_text_input = Some(TextFieldState::with_value(
                                device
                                    .node_name
                                    .clone()
                                    .or_else(|| state.device_name(&device.device_id))
                                    .unwrap_or_default(),
                            ));
                        }
                        _ => {
                            device.toggle_set(&setting);
                        }
                    }
                }

                None
            }
            (WizardStep::EditDeviceSettings, KeyCode::Tab) => {
                self.focused_row = 0;
                self.focused_device = select_next(
                    self.selected_devices_for_group.iter(),
                    |d| d.device_id,
                    self.focused_device,
                );
                None
            }
            (WizardStep::EditDeviceSettings, KeyCode::Up) => {
                self.focused_row = self.focused_row.saturating_sub(1);
                None
            }
            (WizardStep::EditDeviceSettings, KeyCode::Down) => {
                self.focused_row = (self.focused_row + 1).min(
                    self.focused_device
                        .map(|device_id| {
                            self.device_settings(&device_id, state)
                                .len()
                                .saturating_sub(1)
                        })
                        .unwrap_or_default(),
                );
                None
            }
            (
                WizardStep::EditDeviceSettings,
                KeyCode::Right | KeyCode::Char('+') | KeyCode::Char('='),
            ) => {
                self.adjust_focused_device_setting(1, state);
                None
            }
            (
                WizardStep::EditDeviceSettings,
                KeyCode::Left | KeyCode::Char('-') | KeyCode::Char('_'),
            ) => {
                self.adjust_focused_device_setting(-1, state);
                None
            }

            // Configure source
            (WizardStep::SelectSourceInput, KeyCode::Tab) => {
                self.focused_row = 0;
                self.source_selection_input =
                    cycle_or_none(&self.source_selection_input, SourceSelectionState::iter());
                None
            }
            (WizardStep::SelectSourceInput, KeyCode::Up) => {
                match self.source_selection_input.as_mut() {
                    Some(SourceSelectionState::Input(selection)) => {
                        *selection = select_previous(
                            self.selected_devices_for_group
                                .first()
                                .and_then(|d| state.find_device(&d.device_id))
                                .and_then(|d| d.input_selection.as_ref())
                                .map(|i| i.item.clone())
                                .unwrap_or_default(),
                            |d| d.text.to_ascii_lowercase(),
                            selection.to_owned(),
                        );
                    }
                    Some(SourceSelectionState::Preset(selection)) => {
                        *selection = select_previous(
                            self.selected_devices_for_group
                                .first()
                                .and_then(|d| state.find_device(&d.device_id))
                                .and_then(|d| d.presets.as_ref())
                                .map(|i| i.preset.clone())
                                .unwrap_or_default(),
                            |d| *d.id,
                            selection.to_owned(),
                        );
                    }
                    _ => {}
                }
                None
            }
            (WizardStep::SelectSourceInput, KeyCode::Down) => {
                match self.source_selection_input.as_mut() {
                    Some(SourceSelectionState::Input(selection)) => {
                        *selection = select_next(
                            self.selected_devices_for_group
                                .first()
                                .and_then(|d| state.find_device(&d.device_id))
                                .and_then(|d| d.input_selection.as_ref())
                                .map(|i| i.item.clone())
                                .unwrap_or_default(),
                            |d| d.text.to_ascii_lowercase(),
                            selection.to_owned(),
                        );
                    }
                    Some(SourceSelectionState::Preset(selection)) => {
                        *selection = select_next(
                            self.selected_devices_for_group
                                .first()
                                .and_then(|d| state.find_device(&d.device_id))
                                .and_then(|d| d.presets.as_ref())
                                .map(|i| i.preset.clone())
                                .unwrap_or_default(),
                            |d| *d.id,
                            selection.to_owned(),
                        );
                    }
                    _ => {}
                }
                None
            }
            (WizardStep::SelectSourceInput, KeyCode::Enter) => {
                if self.source_selection_block_reason().is_none() {
                    self.step = if self.selected_profile_type.is_home_theater_group()
                        || self.selected_profile_type.is_multiplayer_group()
                    {
                        WizardStep::ChooseGroupName
                    } else {
                        WizardStep::ChooseProfileName
                    };
                }
                None
            }

            // Choose group name
            (WizardStep::ChooseGroupName, KeyCode::Enter) => {
                self.step = WizardStep::ChooseProfileName;
                None
            }
            (WizardStep::ChooseGroupName, KeyCode::Esc) => Some(DialogEvent::Closed),
            (WizardStep::ChooseGroupName, code) => {
                self.group_name_input.on_key_press(code, modifiers);
                None
            }

            // Choose profile name
            (WizardStep::ChooseProfileName, KeyCode::Enter) => {
                if validate_profile_name(self.profile_name_input.value()).is_ok() {
                    let event = match self.build_profile() {
                        Ok(profile) => DialogEvent::Submitted(vec![UserAction::StoreProfile(
                            self.profile_name_input.value().to_owned(),
                            profile,
                        )]),
                        Err(error) => DialogEvent::ClosedErr(error),
                    };

                    return Some(event);
                }

                None
            }
            (WizardStep::ChooseProfileName, KeyCode::Esc) => Some(DialogEvent::Closed),
            (WizardStep::ChooseProfileName, code) => {
                self.profile_name_input.on_key_press(code, modifiers);
                None
            }

            (_, KeyCode::Esc) => Some(DialogEvent::Closed),
            _ => None,
        }
    }
}

impl Component for NewOrEditProfileDialog {
    fn render(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let dialog = Popup::with_title(&format!(
            "{} - {}",
            if self.is_editing {
                "Edit profile"
            } else {
                "Create profile"
            },
            self.step.header()
        ))
        .constraints([Constraint::Ratio(3, 5), Constraint::Ratio(1, 2)])
        .block(
            Block::bordered()
                .border_type(BorderType::Thick)
                .bg(ctx.stylesheet.popup_background_color),
        );
        let drawable_area = dialog.drawable_area(area);
        dialog.render(area, ctx.buffer);

        match self.step {
            WizardStep::SelectProfileType => self.render_select_profile_type(drawable_area, ctx),
            WizardStep::SelectDevices => self.render_select_devices(drawable_area, ctx),
            WizardStep::EditDeviceSettings => self.render_edit_device_settings(drawable_area, ctx),
            WizardStep::SelectSourceInput => self.render_select_source_input(drawable_area, ctx),
            WizardStep::ChooseGroupName => self.render_choose_group_name(drawable_area, ctx),
            WizardStep::ChooseProfileName => self.render_choose_profile_name(drawable_area, ctx),
        }
    }
}
