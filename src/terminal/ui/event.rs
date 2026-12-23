use strum::EnumCount;

use super::{Ui, UserAction, components::dialog::*, render::*, utils::*};
use crate::editor::open_external_editor;
use crate::terminal::app::{AppState, BusyFlags};

#[derive(Debug, Clone, Copy)]
pub enum KeyCode {
    Esc,
    Up,
    Down,
    Left,
    Right,
    Tab,
    Home,
    End,
    Enter,
    Backspace,
    Char(char),
}

#[allow(unused)]
#[derive(Debug, Clone, Copy)]
pub struct KeyModifiers {
    pub ctrl: bool,
    pub shift: bool,
}

#[derive(Debug, Clone)]
pub enum UserEvent {
    Key(KeyCode, KeyModifiers),
    Resize(u16, u16),
    FocusGained,
}

pub fn user_event(event: UserEvent, state: &AppState, ui: &mut Ui) {
    use Tab::*;
    use WindowFocus::*;

    match event {
        UserEvent::Resize(_cols, _rows) => {
            ui.query_for_graphics_capabilities();
        }
        UserEvent::FocusGained => ui.action(UserAction::RefreshDevices),
        UserEvent::Key(code, modifiers) => match (ui.window_focus, code) {
            // Re-route input to dialog and handle event
            (_, _) if let Some(dialog) = ui.active_dialogs.front_mut() => {
                match dialog.on_key_press(code, modifiers, state) {
                    Some(DialogEvent::Actions(actions)) => ui.actions(actions),
                    Some(DialogEvent::Submitted(actions)) => {
                        ui.actions(actions);
                        ui.active_dialogs.pop_front();
                    }
                    Some(DialogEvent::Closed) => {
                        ui.active_dialogs.pop_front();
                    }
                    Some(DialogEvent::ClosedErr(error)) => {
                        ui.active_dialogs.pop_front();
                        ui.show_notification(format!("{:?}", error));
                    }
                    None => {}
                }
            }
            // Quit app
            (_, KeyCode::Char('q' | 'Q')) => ui.quit(),
            // Cycle window focus
            (_, KeyCode::Char(' ')) => {
                ui.window_focus = (((ui.window_focus as usize)
                    .checked_add(1)
                    .unwrap_or_default())
                    % WindowFocus::COUNT)
                    .into();
            }

            // Cycle selected tab
            (Tabs, KeyCode::Tab) => {
                ui.selected_tab = (((ui.selected_tab as usize)
                    .checked_add(1)
                    .unwrap_or_default())
                    % Tab::COUNT)
                    .into();
            }

            (Tabs, KeyCode::Down) if ui.selected_tab == Profile => {
                ui.selected_profile = select_next(
                    state.sorted_profiles_iter(),
                    |(id, _)| id.to_owned(),
                    ui.selected_profile.clone(),
                );
            }
            (Tabs, KeyCode::Up) if ui.selected_tab == Profile => {
                ui.selected_profile = select_previous(
                    state.sorted_profiles_iter(),
                    |(id, _)| id.to_owned(),
                    ui.selected_profile.clone(),
                );
            }
            (Tabs, KeyCode::Home) if ui.selected_tab == Profile => {
                ui.selected_profile =
                    select_first(state.sorted_profiles_iter(), |(id, _)| id.to_owned());
            }
            (Tabs, KeyCode::End) if ui.selected_tab == Profile => {
                ui.selected_profile =
                    select_last(state.sorted_profiles_iter(), |(id, _)| id.to_owned());
            }
            (Tabs, KeyCode::Enter) if ui.selected_tab == Profile => {
                if !state.busy_flags.contains(BusyFlags::PROFILE_TRANSITIONING)
                    && let Some(profile_id) = ui.selected_profile.clone()
                {
                    ui.action(UserAction::ApplyProfile(profile_id));
                }
            }
            (Tabs, KeyCode::Char('n' | 'N')) if ui.selected_tab == Profile => {
                ui.open_dialog(NewOrEditProfileDialog::new());
            }
            (Tabs, KeyCode::Char('s' | 'S')) if ui.selected_tab == Profile => {
                ui.open_dialog(SnapshotProfileDialog::new());
            }
            (Tabs, KeyCode::Char('d' | 'D')) if ui.selected_tab == Profile => {
                if let Some(profile) = ui
                    .selected_profile
                    .as_ref()
                    .and_then(|profile_id| state.find_profile(profile_id))
                {
                    ui.open_dialog(DeleteProfileDialog::new(profile.to_owned()));
                }
            }
            (Tabs, KeyCode::Char('e' | 'E')) if ui.selected_tab == Profile => {
                if let Some(profile_id) = ui.selected_profile.as_ref()
                    && let Some(profile) = state.find_profile(profile_id)
                {
                    match profile.profile.to_owned() {
                        Ok(p) => {
                            ui.open_dialog(NewOrEditProfileDialog::edit(profile.name(), p));
                        }
                        // Fallback to manually editing the file for profiles
                        Err(_) => {
                            if let Some(p) = state.find_profile(profile_id)
                                && let Err(error) = open_external_editor(&p.filepath)
                            {
                                tracing::error!(?error, "failed to open external editor");
                                ui.show_notification(format!("{:?}", error));
                            }
                        }
                    }
                }
            }
            (Tabs, KeyCode::Char('l' | 'L')) if ui.selected_tab == Music => {
                if let Some(device) = ui
                    .selected_device
                    .and_then(|id| state.device_state.get(&id))
                {
                    if !modifiers.ctrl
                        && let Some(group_id) =
                            device.group_status.as_ref().and_then(|s| s.group_id())
                    {
                        ui.action(UserAction::GroupVolumeUp(group_id));
                    } else {
                        ui.action(UserAction::DeviceVolumeUp(device.device.id));
                    }
                }
            }
            (Tabs, KeyCode::Char('j' | 'J')) if ui.selected_tab == Music => {
                if let Some(device) = ui
                    .selected_device
                    .and_then(|id| state.device_state.get(&id))
                {
                    if !modifiers.ctrl
                        && let Some(group_id) =
                            device.group_status.as_ref().and_then(|s| s.group_id())
                    {
                        ui.action(UserAction::GroupVolumeDown(group_id));
                    } else {
                        ui.action(UserAction::DeviceVolumeDown(device.device.id));
                    }
                }
            }
            (Tabs, KeyCode::Char('p' | 'P')) if ui.selected_tab == Music => {
                if let Some(device_id) = ui.selected_device {
                    ui.action(UserAction::TogglePausePlay(device_id));
                }
            }
            (Tabs, KeyCode::Char('n' | 'N')) if ui.selected_tab == Music => {
                if let Some(device_id) = ui.selected_device {
                    ui.action(UserAction::Skip(device_id));
                }
            }
            (Tabs, KeyCode::Char('b' | 'B')) if ui.selected_tab == Music => {
                if let Some(device_id) = ui.selected_device {
                    ui.action(UserAction::Back(device_id));
                }
            }
            (Tabs, KeyCode::Down) if ui.selected_tab == Music => {
                ui.selected_device = select_next(
                    state.sorted_device_state_iter(),
                    |(id, _)| *id,
                    ui.selected_device,
                );
            }
            (Tabs, KeyCode::Up) if ui.selected_tab == Music => {
                ui.selected_device = select_previous(
                    state.sorted_device_state_iter(),
                    |(id, _)| *id,
                    ui.selected_device,
                );
            }
            (Tabs, KeyCode::Home) if ui.selected_tab == Music => {
                ui.selected_device = select_first(state.sorted_device_state_iter(), |(id, _)| *id);
            }
            (Tabs, KeyCode::End) if ui.selected_tab == Music => {
                ui.selected_device = select_last(state.sorted_device_state_iter(), |(id, _)| *id);
            }

            (DiscoveredDevices, KeyCode::Char('r' | 'R')) => ui.action(UserAction::RefreshDevices),
            (DiscoveredDevices, KeyCode::Char('l' | 'L')) => {
                if let Some(device) = ui
                    .selected_device
                    .and_then(|id| state.device_state.get(&id))
                {
                    if !modifiers.ctrl
                        && let Some(group_id) =
                            device.group_status.as_ref().and_then(|s| s.group_id())
                    {
                        ui.action(UserAction::GroupVolumeUp(group_id));
                    } else {
                        ui.action(UserAction::DeviceVolumeUp(device.device.id));
                    }
                }
            }
            (DiscoveredDevices, KeyCode::Char('j' | 'J')) => {
                if let Some(device) = ui
                    .selected_device
                    .and_then(|id| state.device_state.get(&id))
                {
                    if !modifiers.ctrl
                        && let Some(group_id) =
                            device.group_status.as_ref().and_then(|s| s.group_id())
                    {
                        ui.action(UserAction::GroupVolumeDown(group_id));
                    } else {
                        ui.action(UserAction::DeviceVolumeDown(device.device.id));
                    }
                }
            }
            (DiscoveredDevices, KeyCode::Char('p' | 'P')) => {
                if let Some(device_id) = ui.selected_device {
                    ui.action(UserAction::TogglePausePlay(device_id));
                }
            }
            (DiscoveredDevices, KeyCode::Char('n' | 'N')) => {
                if let Some(device_id) = ui.selected_device {
                    ui.action(UserAction::Skip(device_id));
                }
            }
            (DiscoveredDevices, KeyCode::Char('b' | 'B')) => {
                if let Some(device_id) = ui.selected_device {
                    ui.action(UserAction::Back(device_id));
                }
            }
            (DiscoveredDevices, KeyCode::Down) => {
                ui.selected_device = select_next(
                    state.sorted_device_state_iter(),
                    |(id, _)| *id,
                    ui.selected_device,
                );
            }
            (DiscoveredDevices, KeyCode::Up) => {
                ui.selected_device = select_previous(
                    state.sorted_device_state_iter(),
                    |(id, _)| *id,
                    ui.selected_device,
                );
            }
            (DiscoveredDevices, KeyCode::Home) => {
                ui.selected_device = select_first(state.sorted_device_state_iter(), |(id, _)| *id);
            }
            (DiscoveredDevices, KeyCode::End) => {
                ui.selected_device = select_last(state.sorted_device_state_iter(), |(id, _)| *id);
            }
            _ => {}
        },
    };
}
