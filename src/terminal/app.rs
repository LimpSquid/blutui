use std::cmp::Reverse;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use itertools::Itertools;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::prelude::*;

use super::ui::{Ui, UserAction};
use crate::bluos::{
    DeviceAudioSettings, DeviceController, DeviceDiagnostics, DeviceGroupStatus,
    DeviceInputSelection, DevicePlayerSettings, DevicePresets, DeviceStatus, DeviceVolume,
    ProfileController,
};
use crate::discover::{Device, DeviceDiscovery};
use crate::event::{Event, EventBus};
#[cfg(feature = "ui-enable-image")]
use crate::image_cache::{Image, ImageCache};
use crate::profile::{ProfileManager, StoredProfile, create_profile};
use crate::types::{DeviceId, GroupId, ProfileId};

macro_rules! debug_diff {
    (~ $current_opt:expr, $new:expr, $label:literal) => {{
        if let Some(current) = $current_opt.as_ref() {
            let diff = crate::serde::diff::json_diff(current, &$new);
            if !diff.is_empty() {
                tracing::debug!(?diff, $label);
            }
        }
    }};
    ($current:expr, $new:expr, $label:literal) => {{
        let diff = crate::serde::diff::json_diff(&$current, &$new);
        if !diff.is_empty() {
            tracing::debug!(?diff, $label);
        }
    }};
}

bitflags::bitflags! {
    pub struct BusyFlags: u32 {
        const PROFILE_TRANSITIONING = 1 << 0;
    }
}

#[derive(Clone)]
pub struct DeviceState {
    pub device: Device,
    pub status: Option<DeviceStatus>,
    // Invariant: if `status` is `Some` so is `status_updated_at`
    pub status_updated_at: Option<Instant>,
    pub volume: Option<DeviceVolume>,
    pub group_status: Option<DeviceGroupStatus>,
    pub diagnostics: Option<DeviceDiagnostics>,
    pub input_selection: Option<DeviceInputSelection>,
    pub audio_settings: Option<DeviceAudioSettings>,
    pub player_settings: Option<DevicePlayerSettings>,
    pub presets: Option<DevicePresets>,
    pub zone_slave_group_status: Vec<DeviceGroupStatus>,
}

impl From<Device> for DeviceState {
    fn from(device: Device) -> Self {
        Self {
            device,
            status: None,
            status_updated_at: None,
            volume: None,
            group_status: None,
            diagnostics: None,
            input_selection: None,
            audio_settings: None,
            player_settings: None,
            presets: None,
            zone_slave_group_status: Default::default(),
        }
    }
}

pub struct AppState {
    pub device_state: HashMap<DeviceId, DeviceState>,
    pub profiles: HashMap<ProfileId, StoredProfile>,
    pub busy_flags: BusyFlags,
    #[cfg(feature = "ui-enable-image")]
    pub image_cache: ImageCache,
    #[cfg(feature = "ui-enable-logs")]
    pub logs: std::collections::VecDeque<String>,
}

impl AppState {
    fn new(#[allow(unused)] event_bus: EventBus) -> anyhow::Result<Self> {
        Ok(Self {
            device_state: Default::default(),
            profiles: Default::default(),
            busy_flags: BusyFlags::empty(),
            #[cfg(feature = "ui-enable-image")]
            image_cache: ImageCache::new(event_bus)?,
            #[cfg(feature = "ui-enable-logs")]
            logs: Default::default(),
        })
    }
}

impl AppState {
    pub fn sorted_device_state_iter(&self) -> std::vec::IntoIter<(&DeviceId, &DeviceState)> {
        self.device_state.iter().sorted_by_key(|(id, device)| {
            (
                Reverse(device.group_status.as_ref().map(|g| g.group_id())),
                Reverse(device.group_status.as_ref().map(|g| g.am_i_master())),
                **id,
            )
        })
    }

    pub fn sorted_profiles_iter(&self) -> std::vec::IntoIter<(&ProfileId, &StoredProfile)> {
        self.profiles
            .iter()
            .sorted_by_key(|(_, profile)| &profile.filepath)
    }

    pub fn find_master_of_slave(&self, device_id: DeviceId) -> Option<DeviceId> {
        let group_id = self
            .find_device(&device_id)?
            .group_status
            .as_ref()?
            .group_id()?;
        self.find_master_in_group(group_id)
    }

    pub fn find_slaves_in_group(&self, group_id: GroupId) -> Option<Vec<DeviceId>> {
        let master_device_id = self.find_master_in_group(group_id)?;
        let master = self.find_device(&master_device_id)?;

        Some(
            self.device_state
                .iter()
                .filter_map(|(id, s)| Some((id, s.group_status.as_ref()?)))
                .filter(|(_, s)| s.group_id().is_some_and(|id| id == group_id))
                .map(|(id, _)| *id)
                .chain(
                    master
                        .zone_slave_group_status
                        .iter()
                        .filter_map(|s| DeviceId::from_mac(s.mac_address.as_deref()?).ok()),
                )
                .filter(|id| *id != master_device_id)
                .collect(),
        )
    }

    pub fn find_master_in_group(&self, group_id: GroupId) -> Option<DeviceId> {
        self.device_state
            .iter()
            .filter(|(_, s)| {
                s.group_status
                    .as_ref()
                    .and_then(|s| s.group_id())
                    .is_some_and(|id| id == group_id)
            })
            .find(|(_, s)| s.group_status.as_ref().is_some_and(|s| s.am_i_master()))
            .map(|(id, _)| id.to_owned())
    }

    pub fn find_profile(&self, profile_id: &ProfileId) -> Option<&StoredProfile> {
        self.profiles.get(profile_id)
    }

    pub fn find_device(&self, device_id: &DeviceId) -> Option<&DeviceState> {
        self.device_state.get(device_id)
    }

    pub fn find_zone_slave_group_status(&self, device_id: &DeviceId) -> Option<&DeviceGroupStatus> {
        self.device_state.values().flat_map(|s| s.zone_slave_group_status.as_slice())
            .find(|s| matches!(s.mac_address.as_deref().map(DeviceId::from_mac), Some(Ok(id)) if id == *device_id))
    }

    pub fn is_device_playing(&self, device_id: &DeviceId) -> bool {
        self.device_state
            .get(device_id)
            .and_then(|s| s.status.as_ref())
            .is_some_and(|s| s.state.is_playing())
    }

    pub fn device_name(&self, device_id: &DeviceId) -> Option<String> {
        if let Some(device) = self.find_device(device_id)
            && let Some(group_status) = device.group_status.as_ref()
        {
            if let Some(name) = group_status.name.as_ref() {
                return Some(name.to_owned());
            }
            if let Some(name) = device
                .device
                .attributes
                .first()
                .and_then(|a| a.fields.get("name"))
            {
                return Some(name.to_owned());
            }
        }
        if let Some(group_status) = self.find_zone_slave_group_status(device_id)
            && let Some(name) = group_status.name.as_ref()
        {
            return Some(name.to_owned());
        }

        None
    }

    pub fn device_model(&self, device_id: &DeviceId) -> Option<String> {
        if let Some(device) = self.find_device(device_id) {
            if let Some(group_status) = device.group_status.as_ref() {
                return Some(group_status.model.clone());
            }
            if let Some(model) = device
                .device
                .attributes
                .iter()
                .flat_map(|a| a.fields.iter())
                .find(|(k, _)| *k == "model")
                .map(|(_, v)| v.to_owned())
            {
                return Some(model);
            }
        }
        if let Some(group_status) = self.find_zone_slave_group_status(device_id) {
            return Some(group_status.model.clone());
        }

        None
    }

    #[cfg(feature = "ui-enable-image")]
    pub fn get_device_image(&self, device_id: &DeviceId) -> Option<Image> {
        let device = self.find_device(&device_id)?;
        let image_url = device.status.as_ref()?.image.as_deref()?;
        let request_url = if image_url.starts_with("/") {
            &format!(
                "http://{}:{}{image_url}",
                device.device.ip_addr,
                device.device.api_port()
            )
        } else {
            image_url
        };

        self.image_cache.get(request_url).image()
    }
}

#[allow(unused)]
pub struct App {
    pub device_discovery: DeviceDiscovery,
    pub device_controller: DeviceController,
    pub profile_controller: ProfileController,
    pub profile_manager: ProfileManager,
    pub state: AppState,
    pub ui: Ui,
}

impl App {
    pub async fn new(event_bus: EventBus) -> anyhow::Result<Self> {
        let device_discovery = DeviceDiscovery::start(event_bus.clone()).await?;
        let device_controller = DeviceController::start(event_bus.clone()).await?;
        let profile_controller = ProfileController::start(event_bus.clone()).await?;
        let profile_manager = ProfileManager::start(event_bus.clone()).await?;
        let state = AppState::new(event_bus.clone())?;
        let ui = Ui::default();

        Ok(Self {
            device_discovery,
            device_controller,
            profile_controller,
            profile_manager,
            state,
            ui,
        })
    }

    #[tracing::instrument(skip(self), fields(%event))]
    pub async fn handle_app_event(&mut self, event: Event) -> anyhow::Result<()> {
        match &event {
            #[cfg(feature = "ui-enable-logs")]
            Event::Logs(..) => { /* ignore traces */ }
            _ => tracing::debug!("handling app event"),
        };

        match event {
            Event::DeviceAnnouncement(device) => {
                self.device_controller.poll(&device).await?;
                self.state
                    .device_state
                    .entry(device.id)
                    .or_insert_with(|| device.into())
                    .device = device.clone();
            }
            Event::DeviceGone(device) => {
                self.state.device_state.remove(&device.id);
            }
            Event::DeviceStatusUpdated(id, value) => {
                self.device_controller.poll(id).await?;

                if let Some(state) = self.state.device_state.get_mut(&id) {
                    debug_diff!(~ state.status, value, "device status updated");
                    state.status = Some(value);
                    state.status_updated_at = Some(Instant::now());
                }
            }
            Event::DeviceVolumeUpdated(id, value) => {
                if let Some(state) = self.state.device_state.get_mut(&id) {
                    state.volume = Some(value);
                }
            }
            Event::DeviceGroupStatusUpdated(id, value) => {
                if let Some(state) = self.state.device_state.get_mut(&id) {
                    debug_diff!(~ state.group_status, value, "device group status updated");
                    state.group_status = Some(value);
                }
            }
            Event::DeviceZoneSlaveGroupStatusUpdated(id, value) => {
                if let Some(state) = self.state.device_state.get_mut(&id) {
                    debug_diff!(
                        state.zone_slave_group_status,
                        value,
                        "zone slave group status updated"
                    );
                    state.zone_slave_group_status = value;
                }
            }
            Event::DevicePolled(
                id,
                diagnostics,
                input_selection,
                audio_settings,
                player_settings,
                presets,
            ) => {
                if let Some(state) = self.state.device_state.get_mut(&id) {
                    debug_diff!(~ state.diagnostics, diagnostics, "device diagnostics polled");
                    debug_diff!(~ state.input_selection, input_selection, "device input selection polled");
                    debug_diff!(~ state.audio_settings, audio_settings, "device audio settings polled");
                    debug_diff!(~ state.player_settings, player_settings, "device player settings polled");
                    debug_diff!(~ state.presets, presets, "device presets polled");
                    state.diagnostics = Some(diagnostics);
                    state.input_selection = Some(input_selection);
                    state.audio_settings = Some(audio_settings);
                    state.player_settings = Some(player_settings);
                    state.presets = Some(presets);
                }
            }
            Event::ProfilesLoaded(profiles) => {
                self.state.profiles = profiles
                    .iter()
                    .map(|profile| (profile.id(), profile.to_owned()))
                    .collect();
            }
            Event::ProfileTransitionStarted => {
                self.state
                    .busy_flags
                    .insert(BusyFlags::PROFILE_TRANSITIONING);
            }
            Event::ProfileTransitionCompleted(result) => {
                self.state
                    .busy_flags
                    .remove(BusyFlags::PROFILE_TRANSITIONING);
                self.device_controller
                    .poll_many(self.state.device_state.keys().copied())
                    .await?;

                if let Err(error) = result.as_ref() {
                    tracing::error!(?error, "failed to apply profile");
                    self.ui.show_notification(format!("{error:?}"));
                }
            }
            Event::DiscoveryAnnouncement(..) => { /* do nothing */ }
            #[cfg(feature = "ui-enable-image")]
            Event::ImageFetched(_) => { /* do nothing */ }
            #[cfg(feature = "ui-enable-logs")]
            Event::Logs(logs) => {
                const N: usize = 64;
                logs.iter()
                    .take(N)
                    .for_each(|log| self.state.logs.push_front(log.to_owned()));
                self.state.logs.truncate(N);
            }
        }

        Ok(())
    }

    #[tracing::instrument(skip(self))]
    pub async fn handle_user_action(&mut self, action: UserAction) -> anyhow::Result<()> {
        tracing::debug!("handling user action");

        match action {
            UserAction::RefreshDevices => {
                self.device_discovery.refresh_all().await?;
                self.device_controller
                    .poll_many(self.state.device_state.keys().copied())
                    .await?;
            }
            UserAction::DeviceVolumeUp(device_id) => {
                self.device_controller.volume_up(device_id, false).await?;
            }
            UserAction::DeviceVolumeDown(device_id) => {
                self.device_controller.volume_down(device_id, false).await?;
            }
            UserAction::GroupVolumeUp(group_id) => {
                if let Some(device_id) = self.state.find_master_in_group(group_id) {
                    self.device_controller.volume_up(device_id, true).await?;
                }
            }
            UserAction::GroupVolumeDown(group_id) => {
                if let Some(device_id) = self.state.find_master_in_group(group_id) {
                    self.device_controller.volume_down(device_id, true).await?;
                }
            }
            UserAction::TogglePausePlay(device_id) => {
                if self.state.is_device_playing(&device_id) {
                    self.device_controller.pause(device_id).await?;
                } else {
                    self.device_controller.play(device_id).await?;
                }
            }
            UserAction::Skip(device_id) => {
                self.device_controller
                    .skip(
                        self.state
                            .find_master_of_slave(device_id)
                            .unwrap_or(device_id),
                    )
                    .await?;
            }
            UserAction::Back(device_id) => {
                self.device_controller
                    .back(
                        self.state
                            .find_master_of_slave(device_id)
                            .unwrap_or(device_id),
                    )
                    .await?;
            }
            UserAction::Mute(device_id) => {
                self.device_controller.mute(device_id, true).await?;
            }
            UserAction::Unmute(device_id) => {
                self.device_controller.mute(device_id, false).await?;
            }
            UserAction::ApplyProfile(profile_id) => {
                if let Some(p) = self.state.find_profile(&profile_id)
                    && let Ok(profile) = p.profile.to_owned()
                {
                    self.profile_controller.apply_profile(profile).await?;
                }
            }
            UserAction::StoreProfile(profile_name, profile) => {
                if let Err(error) = create_profile(profile_name.as_str(), &profile).await {
                    tracing::error!(?error, "failed to create profile");
                    self.ui.show_notification(format!("{:?}", error));
                }
            }
            UserAction::DeleteProfile(profile) => {
                if let Err(error) = tokio::fs::remove_file(&profile.filepath).await {
                    tracing::error!(
                        ?error,
                        filepath = %profile.filepath.to_string_lossy(),
                        "failed to remove profile"
                    );
                    self.ui.show_notification(format!("{:?}", error));
                }
            }
            UserAction::UngroupAll => {
                for device_id in self
                    .state
                    .device_state
                    .iter()
                    .filter(|(_, s)| s.group_status.as_ref().is_some_and(|s| s.am_i_master()))
                    .map(|(device_id, _)| *device_id)
                {
                    self.device_controller.ungroup(device_id).await?;
                }
            }
        };

        Ok(())
    }
}

pub fn app_dir() -> PathBuf {
    #[allow(deprecated)]
    std::env::home_dir()
        .expect("failed to read homedir?")
        .join(std::env::var("APP_DIR").unwrap_or("blutui".to_owned()))
}

pub fn profiles_dir() -> PathBuf {
    app_dir().join("profiles")
}

#[cfg(feature = "fs-enable-logs")]
pub fn logs_dir() -> PathBuf {
    app_dir().join("logs")
}

#[must_use]
#[allow(unused)]
pub struct LogGuard(Option<WorkerGuard>);

pub fn app_init_logging(#[allow(unused)] event_bus: EventBus) -> LogGuard {
    #[cfg(feature = "fs-enable-logs")]
    let (file_layer_guard, file_layer) = {
        let file_appender = tracing_appender::rolling::daily(logs_dir(), "rolling.log");
        let (tracing_writer, worker_guard) = tracing_appender::non_blocking(file_appender);
        (
            LogGuard(Some(worker_guard)),
            tracing_subscriber::fmt::layer()
                .pretty()
                .with_thread_ids(false)
                .with_file(false)
                .with_line_number(false)
                .with_writer(tracing_writer),
        )
    };

    #[cfg(feature = "ui-enable-logs")]
    let event_layer = {
        use std::io::{ErrorKind, Result, Write};
        use std::mem::take;
        use std::time::Instant;
        use tokio::sync::mpsc;

        use crate::event::Event;

        struct ChannelWriter(mpsc::Sender<String>);

        impl Write for ChannelWriter {
            fn write(&mut self, buffer: &[u8]) -> Result<usize> {
                let message = str::from_utf8(buffer)
                    .map_err(|_| ErrorKind::InvalidData)?
                    .to_owned();

                match self.0.try_send(message) {
                    Ok(_) => Ok(buffer.len()),
                    Err(e) => match e {
                        mpsc::error::TrySendError::Closed(_) => Err(ErrorKind::UnexpectedEof)?,
                        mpsc::error::TrySendError::Full(_) => Err(ErrorKind::WouldBlock)?,
                    },
                }
            }

            fn flush(&mut self) -> Result<()> {
                Ok(())
            }
        }

        let (tx, mut rx) = mpsc::channel(8);
        tokio::spawn(async move {
            let mut logs: Vec<String> = Vec::new();
            let mut sent_at = Instant::now();

            loop {
                use std::time::Duration;

                if !logs.is_empty() && sent_at.elapsed().as_millis() >= 100 {
                    event_bus.publish_lossy(Event::Logs(std::sync::Arc::new(take(&mut logs))));
                    sent_at = Instant::now();
                }

                if let Ok(log) = tokio::time::timeout(Duration::from_secs(1), rx.recv()).await {
                    match log {
                        Some(log) => logs.push(log),
                        None => break,
                    }
                }
            }
        });

        Some(
            tracing_subscriber::fmt::layer()
                .pretty()
                .with_thread_ids(false)
                .with_file(false)
                .with_line_number(false)
                .with_writer(move || ChannelWriter(tx.clone())),
        )
    };

    #[allow(unused)]
    let registry = tracing_subscriber::registry().with(
        tracing_subscriber::EnvFilter::builder()
            .with_default_directive(tracing_subscriber::filter::LevelFilter::INFO.into())
            .from_env_lossy(),
    );

    #[cfg(all(feature = "fs-enable-logs", feature = "ui-enable-logs"))]
    {
        registry.with(file_layer).with(event_layer).init();
        file_layer_guard
    }
    #[cfg(all(feature = "fs-enable-logs", not(feature = "ui-enable-logs")))]
    {
        registry.with(file_layer).init();
        file_layer_guard
    }
    #[cfg(all(not(feature = "fs-enable-logs"), feature = "ui-enable-logs"))]
    {
        registry.with(event_layer).init();
        LogGuard(None)
    }
    #[cfg(all(not(feature = "fs-enable-logs"), not(feature = "ui-enable-logs")))]
    {
        LogGuard(None)
    }
}

pub fn app_init_dir_structure() -> anyhow::Result<()> {
    std::fs::create_dir_all(app_dir())?;
    std::fs::create_dir_all(profiles_dir())?;
    #[cfg(feature = "fs-enable-logs")]
    std::fs::create_dir_all(logs_dir())?;

    Ok(())
}
