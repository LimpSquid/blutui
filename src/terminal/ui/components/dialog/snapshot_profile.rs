use anyhow::Context;

use super::prelude::*;
use crate::bluos::ZoneChannel;
use crate::bluos::profile::{GroupProfile, GroupProfileDevice, Profile};
use crate::profile::validate_profile_name;
use crate::terminal::app::DeviceState;
use crate::types::DeviceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupType {
    NormalGroup,
    MultiplayerGroup,
    HomeTheaterGroup,
}

impl GroupType {
    fn text(self) -> &'static str {
        match self {
            Self::NormalGroup => "Normal Group",
            Self::MultiplayerGroup => "Multi Player Group",
            Self::HomeTheaterGroup => "Home-theater Group",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum WizardStep {
    #[default]
    SelectGroup,
    ChooseProfileName,
}

impl WizardStep {
    fn header(self) -> &'static str {
        match self {
            Self::SelectGroup => "snapshot current configuration",
            Self::ChooseProfileName => "choose a profile name",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct GroupEntry {
    master: DeviceId,
    group_type: GroupType,
    num_of_slaves: usize,
}

impl GroupEntry {
    fn group_name<'a>(&self, state: &'a AppState) -> Option<&'a str> {
        state
            .find_device(&self.master)
            .and_then(|d| d.status.as_ref())
            .and_then(|s| s.group_name.as_deref())
    }
}

fn group_entries(state: &AppState) -> Vec<GroupEntry> {
    state
        .device_state
        .iter()
        .filter_map(|(device_id, device)| {
            let group_status = device.group_status.as_ref()?;
            if !group_status.am_i_master() {
                return None;
            }

            let group_type = if group_status.am_i_zone_master() {
                match group_status.channel {
                    Some(ZoneChannel::Default) => GroupType::MultiplayerGroup,
                    Some(ZoneChannel::Front) => GroupType::HomeTheaterGroup,
                    _ => return None,
                }
            } else {
                GroupType::NormalGroup
            };

            Some(GroupEntry {
                master: *device_id,
                group_type,
                num_of_slaves: group_status.num_of_slaves(),
            })
        })
        .collect()
}

impl From<&DeviceState> for GroupProfileDevice {
    fn from(state: &DeviceState) -> Self {
        GroupProfileDevice {
            device_id: state.device.id,
            volume_level: state
                .volume
                .as_ref()
                .map(|v| v.volume)
                .or_else(|| state.status.as_ref().map(|s| s.volume))
                .map(|v| v.clamp(0, u8::MAX as i32) as u8),
            led_brightness: state
                .player_settings
                .as_ref()
                .and_then(|s| s.led_brightness),
            node_name: state.group_status.as_ref().and_then(|s| s.name.clone()),
            audio_preset: state.audio_settings.as_ref().and_then(|s| s.audio_preset),
            audio_replay_gain: state
                .audio_settings
                .as_ref()
                .and_then(|s| s.audio_replay_gain),
            treble_eq: state
                .audio_settings
                .as_ref()
                .and_then(|s| s.equalizer_treble_db)
                .and_then(|s| s.value),
            bass_eq: state
                .audio_settings
                .as_ref()
                .and_then(|s| s.equalizer_bass_db)
                .and_then(|s| s.value),
            center_trim: state
                .audio_settings
                .as_ref()
                .and_then(|s| s.equalizer_center_trim_db)
                .and_then(|s| s.value),
            surround_upmixer: state
                .audio_settings
                .as_ref()
                .and_then(|s| s.surround_upmixer),
            virtualizer: state.audio_settings.as_ref().and_then(|s| s.virtualizer),
            volume_leveler: state.audio_settings.as_ref().and_then(|s| s.volume_leveler),
        }
    }
}

#[derive(Debug, Default)]
pub struct SnapshotProfileDialog {
    step: WizardStep,
    focused_row: usize,
    selected_group: Option<GroupEntry>,
    profile_name_input: TextFieldState,
}

impl SnapshotProfileDialog {
    pub fn new() -> Self {
        Self::default()
    }

    fn build_profile(&self, state: &AppState) -> anyhow::Result<Profile> {
        let group = self.selected_group.context("no group selected")?;
        let group_status = state
            .find_device(&group.master)
            .and_then(|d| d.group_status.as_ref())
            .context("selected group is no longer available")?;
        let group_master = state
            .find_device(&group.master)
            .context("cannot find master")?;

        let profile = match group.group_type {
            GroupType::NormalGroup => {
                let group_slaves = state
                    .find_slaves_in_group(
                        group_status
                            .group_id()
                            .context("selected group is no longer available")?,
                    )
                    .into_iter()
                    .flatten()
                    .filter_map(|device_id| state.find_device(&device_id))
                    .map(Into::into)
                    .collect();

                Profile::Group(GroupProfile {
                    master: group_master.into(),
                    slaves: group_slaves,
                    source: None, // TODO: implement via play URL or separate selection in the wizard?
                    ungroup_extra: None,
                })
            }
            _ => anyhow::bail!("not supported"),
        };

        profile.validate()?;

        Ok(profile)
    }

    fn render_select_group(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let [body, footer] = area.layout(
            &Layout::new(
                Direction::Vertical,
                [Constraint::Fill(1), Constraint::Length(1)],
            )
            .margin(1),
        );

        let groups = group_entries(ctx.state);

        if groups.is_empty() {
            let area = body.centered(Constraint::Length(30), Constraint::Length(1));
            let text = Paragraph::new(
                Line::from("No groups detected... ⏳".fg(ctx.stylesheet.accent_color))
                    .alignment(Alignment::Center),
            );
            text.render(area, ctx.buffer);
            Keybindings::new(&[("ESC", "Close")]).render(footer, ctx);
            return;
        }

        let list = groups
            .iter()
            .map(|entry| {
                let mut line = Vec::new();
                line.push(
                    format!("[{}]", entry.group_type.text())
                        .fg(ctx.stylesheet.highlight_color)
                        .bold(),
                );
                if let Some(group_name) = entry.group_name(ctx.state) {
                    line.push(format!(" {group_name}",).fg(ctx.stylesheet.text_color));
                }
                line.push(
                    format!(" ({} devices)", entry.num_of_slaves + 1)
                        .fg(ctx.stylesheet.text_color_sub),
                );

                Line::from(line)
            })
            .collect::<List>()
            .highlight_symbol("> ".fg(ctx.stylesheet.highlight_color).bold())
            .highlight_style(Style::new().bg(ctx.stylesheet.accent_color_dark).bold());
        StatefulWidget::render(
            list,
            body,
            ctx.buffer,
            &mut ListState::default().with_selected(Some(self.focused_row)),
        );
        Keybindings::new(&[("🡳/🡱", "Selection"), ("ESC", "Close"), ("ENTER", "Next")])
            .render(footer, ctx);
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
        }
    }
}

impl DialogComponent for SnapshotProfileDialog {
    fn on_key_press(
        &mut self,
        code: KeyCode,
        modifiers: KeyModifiers,
        state: &AppState,
    ) -> Option<DialogEvent> {
        match (self.step, code) {
            // Select group
            (WizardStep::SelectGroup, KeyCode::Enter) => {
                if let Some(entry) = group_entries(state).get(self.focused_row) {
                    self.selected_group = Some(*entry);
                    self.step = WizardStep::ChooseProfileName;
                }
                None
            }
            (WizardStep::SelectGroup, KeyCode::Up) => {
                self.focused_row = self.focused_row.saturating_sub(1);
                None
            }
            (WizardStep::SelectGroup, KeyCode::Down) => {
                self.focused_row =
                    (self.focused_row + 1).min(group_entries(state).len().saturating_sub(1));
                None
            }

            // Choose profile name
            (WizardStep::ChooseProfileName, KeyCode::Enter) => {
                if validate_profile_name(self.profile_name_input.value()).is_ok() {
                    let event = match self.build_profile(state) {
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

impl Component for SnapshotProfileDialog {
    fn render(&self, area: Rect, ctx: &mut ComponentContext<'_>) {
        let dialog = Popup::with_title(&format!("New profile - {}", self.step.header()))
            .constraints([Constraint::Ratio(3, 5), Constraint::Ratio(1, 2)])
            .block(
                Block::bordered()
                    .border_type(BorderType::Thick)
                    .bg(ctx.stylesheet.popup_background_color),
            );
        let drawable_area = dialog.drawable_area(area);
        dialog.render(area, ctx.buffer);

        match self.step {
            WizardStep::SelectGroup => self.render_select_group(drawable_area, ctx),
            WizardStep::ChooseProfileName => self.render_choose_profile_name(drawable_area, ctx),
        }
    }
}
