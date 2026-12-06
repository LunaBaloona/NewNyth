//! What the daemon decides, separated from how it acts.
//!
//! [`Session`] holds the state of one connection to the mouse (the active
//! profile as the daemon sees it, the loaded configs) and makes every
//! decision: what a hardware event means, when a window change switches
//! the profile, when a profile change from another program is news.
//! Everything that leaves the process goes through [`Effects`]:
//! notifications, launched programs, media keys and the D-Bus mirror.
//!
//! `main.rs` keeps the plumbing (reader threads, the window poller, config
//! file watching) and plugs in [`SystemEffects`]. Tests plug in a recorder
//! and a simulated mouse instead, so the whole decision layer runs in CI.

use std::path::PathBuf;

use roccat_nyth_hid::transport::Transport;
use roccat_nyth_profile::NythDevice;
use roccat_nyth_profile::config::{AppSettings, AutoSwitchConfig, OpenersConfig, ProfileLock};

use crate::dbus_service::NythDbusServer;
use crate::events::{self, NythEvent};

/// Window classes of our own programs: the GUI reports "newnyth", the
/// Mini switcher "newnyth-mini". A capture must never bind them, and
/// focusing them must never switch the profile: the user opened them to
/// look at or change the profile they were just using.
const OWN_WINDOW_CLASSES: [&str; 2] = ["newnyth", "newnyth-mini"];

fn is_own_window(app_class: &str) -> bool {
    OWN_WINDOW_CLASSES
        .iter()
        .any(|own| own.eq_ignore_ascii_case(app_class))
}

/// Everything the daemon does to the world outside the mouse.
pub trait Effects {
    /// Show a desktop notification. The session has already applied the
    /// user's notification switch.
    fn notify(&mut self, summary: &str, body: &str);

    /// Start a user-facing program.
    fn launch(&mut self, program: &str, args: &[&str]) -> std::io::Result<()>;

    /// Open an XDG user directory (`DOCUMENTS`, `MUSIC`, ...).
    fn open_xdg_folder(&mut self, xdg_name: &str);

    /// Perform a multimedia key action (raw byte from the event).
    fn media_key(&mut self, action: u8);

    /// The active profile is now `number` (1-based): update the D-Bus
    /// mirror and emit `ProfileChanged`.
    fn publish_profile(&mut self, number: u8);
}

/// The real side effects: helper programs and the session bus.
pub struct SystemEffects {
    pub dbus: Option<NythDbusServer>,
}

impl Effects for SystemEffects {
    fn notify(&mut self, summary: &str, body: &str) {
        events::send_notification(summary, body);
    }

    fn launch(&mut self, program: &str, args: &[&str]) -> std::io::Result<()> {
        events::launch_app(program, args)
    }

    fn open_xdg_folder(&mut self, xdg_name: &str) {
        events::open_xdg_folder(xdg_name);
    }

    fn media_key(&mut self, action: u8) {
        events::simulate_media_key(action);
    }

    fn publish_profile(&mut self, number: u8) {
        if let Some(dbus) = &self.dbus {
            dbus.set_active_profile(number);
            dbus.emit_profile_changed(number);
        }
    }
}

/// Put a freshly opened mouse into daemon mode: driver mode on (so the
/// special events reach us) and the active profile read back (0-based,
/// profile 1 if the read fails).
pub fn prepare_device<T: Transport>(nyth: &NythDevice<T>) -> u8 {
    if let Err(e) = nyth.enable_driver_mode() {
        log::warn!("Could not enable driver mode: {}", e);
    }
    let active_profile = nyth.read_active_profile().unwrap_or(0);
    log::info!("Active profile: {}", active_profile + 1);
    active_profile
}

/// The configs the daemon acts on, loaded together.
#[derive(Debug, Clone, Default)]
pub struct Configs {
    pub openers: OpenersConfig,
    pub autoswitch: AutoSwitchConfig,
    pub settings: AppSettings,
    pub lock: ProfileLock,
}

impl Configs {
    pub fn load() -> Self {
        Self {
            openers: OpenersConfig::load(),
            autoswitch: AutoSwitchConfig::load(),
            settings: AppSettings::load(),
            lock: ProfileLock::load(),
        }
    }
}

/// One connection to the mouse, from connect to disconnect.
pub struct Session<T: Transport, E: Effects> {
    nyth: NythDevice<T>,
    effects: E,
    /// Active profile as the daemon sees it, 0-based.
    current_profile: u8,
    configs: Configs,
    /// Where the GUI handshake files live (window capture, TCU watch).
    config_dir: PathBuf,
}

impl<T: Transport, E: Effects> Session<T, E> {
    pub fn new(
        nyth: NythDevice<T>,
        effects: E,
        active_profile: u8,
        configs: Configs,
        config_dir: PathBuf,
    ) -> Self {
        Self {
            nyth,
            effects,
            current_profile: active_profile,
            configs,
            config_dir,
        }
    }

    /// Active profile as the daemon sees it, 0-based.
    #[cfg(test)]
    pub fn current_profile(&self) -> u8 {
        self.current_profile
    }

    pub fn configs(&self) -> &Configs {
        &self.configs
    }

    pub fn effects(&self) -> &E {
        &self.effects
    }

    #[cfg(test)]
    pub fn device(&self) -> &NythDevice<T> {
        &self.nyth
    }

    /// Replace the configs (startup, D-Bus reload request, file change).
    /// A newly set profile lock moves the mouse to the locked profile.
    pub fn set_configs(&mut self, configs: Configs) {
        let lock_changed = configs.lock.locked_profile != self.configs.lock.locked_profile;
        self.configs = configs;
        if lock_changed {
            self.enforce_lock();
        }
    }

    /// A lock is a hard lock: when something switched the mouse away
    /// from the locked profile (its own profile button, or a program
    /// that does not know about the lock), switch straight back and say
    /// why. True when it did.
    fn hold_lock(&mut self) -> bool {
        let Some(locked) = self.configs.lock.locked_profile else {
            return false;
        };
        if locked == self.current_profile {
            return false;
        }
        log::info!(
            "Profile lock: profile {} requested, holding profile {}",
            self.current_profile + 1,
            locked + 1
        );
        self.enforce_lock();
        self.notify(
            "Profile locked",
            &format!("Profile {} stays active until you unlock it", locked + 1),
        );
        true
    }

    /// Move the mouse to the locked profile, if one is locked and the
    /// mouse is elsewhere. Runs when the lock is set, on connect and
    /// whenever something switches away from it.
    pub fn enforce_lock(&mut self) {
        if let Some(locked) = self.configs.lock.locked_profile
            && locked != self.current_profile
        {
            log::info!("Profile lock: moving to profile {}", locked + 1);
            if let Err(e) = self.switch_profile(locked) {
                log::warn!("Profile lock: could not switch: {}", e);
            }
        }
    }

    /// Show a notification unless the user switched them off. Callers log
    /// unconditionally, so nothing is lost but the popup.
    fn notify(&mut self, summary: &str, body: &str) {
        if self.configs.settings.notifications {
            self.effects.notify(summary, body);
        }
    }

    /// Announce the connection.
    pub fn announce(&mut self) {
        let body = format!("Profile {}", self.current_profile + 1);
        self.notify("Roccat Nyth connected", &body);
    }

    /// The D-Bus mirror reports `number` (1-based) as active. Anything
    /// other than what the daemon last saw was set by another program
    /// (GUI, Mini, nythctl) on the mouse directly: follow it and tell
    /// listeners. 0 means "no report" and is ignored.
    pub fn on_bus_profile(&mut self, number: u8) {
        if number < 1 || number == self.current_profile + 1 {
            return;
        }
        log::info!(
            "D-Bus: external profile change notified (profile {})",
            number
        );
        self.current_profile = number - 1;
        if self.hold_lock() {
            return;
        }
        self.effects.publish_profile(number);
        self.notify("Profile changed", &format!("Profile {number}"));
    }

    /// The active window changed to `app_class`. Either completes a
    /// pending capture request from the GUI or, with auto-switch on,
    /// moves the mouse to the profile bound to that app (or the default).
    /// Our own windows and a profile lock leave the profile alone.
    pub fn on_window(&mut self, app_class: &str) {
        let request = self.config_dir.join("capture_request.txt");
        if request.exists() {
            if !is_own_window(app_class) {
                log::info!("Captured app class: {}", app_class);
                let _ = std::fs::create_dir_all(&self.config_dir);
                let _ = std::fs::write(self.config_dir.join("captured_app.txt"), app_class);
                let _ = std::fs::remove_file(&request);
            }
            return;
        }

        if is_own_window(app_class) {
            log::trace!("Auto-switch: {} is NewNyth itself, staying put", app_class);
            return;
        }
        if let Some(locked) = self.configs.lock.locked_profile {
            log::trace!(
                "Auto-switch: {} ignored, profile {} is locked",
                app_class,
                locked + 1
            );
            return;
        }

        let autoswitch = &self.configs.autoswitch;
        if !autoswitch.enabled {
            return;
        }
        if let Some(target) = autoswitch.profile_for_app(app_class) {
            if target != self.current_profile {
                log::info!("Auto-switch: {} → profile {}", app_class, target + 1);
                if let Err(e) = self.switch_profile(target) {
                    log::warn!("Auto-switch failed: {}", e);
                }
            }
        } else if let Some(default_idx) = autoswitch.default_profile
            && default_idx != self.current_profile
        {
            log::trace!(
                "Auto-switch: {} (no match) → default profile {}",
                app_class,
                default_idx + 1
            );
            if let Err(e) = self.switch_profile(default_idx) {
                log::warn!("Auto-switch default failed: {}", e);
            }
        }
    }

    /// Write `index` to the mouse and, once it took, adopt and publish it.
    fn switch_profile(&mut self, index: u8) -> roccat_nyth_profile::Result<()> {
        self.nyth.write_active_profile(index)?;
        self.current_profile = index;
        self.effects.publish_profile(index + 1);
        Ok(())
    }

    /// Act on one event from the mouse.
    pub fn handle_event(&mut self, event: &NythEvent) {
        match event {
            NythEvent::ProfileChanged { profile_index } => {
                self.current_profile = *profile_index;
                // The mouse's own profile button: a lock holds against it.
                if self.hold_lock() {
                    return;
                }
                let number = profile_index + 1;
                log::info!("Profile changed to {}", number);
                // Keep the D-Bus mirror of the active profile in sync.
                // Without this the next on_bus_profile() sees the old
                // number, mistakes it for an external change, and reverts
                // current_profile, so later decisions use the wrong profile.
                self.effects.publish_profile(number);
                self.notify("Profile changed", &format!("Profile {number}"));
            }

            NythEvent::CpiChanged { cpi_index } => {
                let cpi_str = match self.nyth.read_profile_settings(self.current_profile) {
                    Ok(settings) => {
                        let cpi = settings.cpi_level(*cpi_index as usize);
                        format!("{cpi} DPI (level {})", cpi_index + 1)
                    }
                    Err(_) => format!("Level {}", cpi_index + 1),
                };
                log::info!("CPI changed: {}", cpi_str);
                self.notify("CPI changed", &cpi_str);
            }

            NythEvent::SensitivityChanged { x, y } => {
                log::info!("Sensitivity changed: X={x} Y={y}");
                self.notify("Sensitivity changed", &format!("X={x} Y={y}"));
            }

            NythEvent::WindowsAction { subtype } => {
                if let Some(xdg_dir) = events::xdg_folder_for_windows_subtype(*subtype) {
                    self.effects.open_xdg_folder(xdg_dir);
                } else {
                    log::debug!("Unsupported Windows action subtype: {:#04x}", subtype);
                }
            }

            NythEvent::OpenDriver => {
                log::info!("Open driver/config requested");
                // No nythctl fallback: run with no arguments it only prints
                // help, which nobody asked for. Warn honestly instead.
                if let Err(e) = self.effects.launch("newnyth", &[]) {
                    log::warn!("Could not open the NewNyth GUI: {e}");
                }
            }

            NythEvent::OpenApplication { button_index } => {
                let command = self
                    .configs
                    .openers
                    .get(self.current_profile, *button_index)
                    .map(str::to_owned);
                let Some(command) = command else {
                    log::info!(
                        "Open application for button {} - no command configured (profile {})",
                        button_index,
                        self.current_profile + 1
                    );
                    return;
                };
                log::info!(
                    "Launching application for button {}: {}",
                    button_index,
                    command
                );
                // Split command into program + args (shell-style).
                let parts: Vec<&str> = command.split_whitespace().collect();
                if let Some((program, args)) = parts.split_first()
                    && let Err(e) = self.effects.launch(program, args)
                {
                    log::warn!("Failed to launch '{}': {}", command, e);
                    self.notify("Launch failed", &format!("Could not run: {command}"));
                }
            }

            NythEvent::TimerStart { button_index } => {
                log::info!("Timer start for button index {}", button_index);
                self.notify("Timer started", "");
            }

            NythEvent::TimerStop => {
                log::info!("Timer stop");
                self.notify("Timer stopped", "");
            }

            NythEvent::EasyShift {
                button_index,
                action,
            } => {
                let action_str = if *action == 0 { "press" } else { "release" };
                log::trace!("EasyShift button {} {}", button_index, action_str);
            }

            NythEvent::Multimedia { action } => {
                self.effects.media_key(*action);
            }

            NythEvent::OpenAction {
                subtype,
                button_index,
            } => {
                log::info!(
                    "Open action subtype={:#04x} button={}",
                    subtype,
                    button_index
                );
                // The original protocol can also store document, folder and
                // website shortcuts in profile data; NewNyth neither reads
                // nor configures those, so these events are logged and
                // ignored.
            }

            NythEvent::Tcu => {
                log::debug!("TCU calibration event");
                // Forward this single event to the config GUI while its
                // calibration wizard holds a watch request (file handshake,
                // same pattern as the window capture). The daemon owns the
                // event endpoints, the GUI cannot listen.
                forward_tcu_event(&self.config_dir);
            }

            NythEvent::Disconnected => {
                self.notify("Roccat Nyth", "Device disconnected");
            }
        }
    }

    /// Leave daemon mode on the way out (best effort: the mouse may
    /// already be gone).
    pub fn shutdown(&self) {
        if let Err(e) = self.nyth.disable_driver_mode() {
            log::debug!("Could not disable driver mode on shutdown: {}", e);
        }
    }
}

/// One-shot watch handshake for the calibration wizard: consumes a
/// pending watch request and leaves the event file behind for the GUI
/// to pick up. Events without a waiting watcher are dropped.
fn forward_tcu_event(dir: &std::path::Path) {
    let watch = dir.join("tcu_watch.txt");
    if watch.exists() {
        let _ = std::fs::remove_file(&watch);
        if let Err(e) = std::fs::write(dir.join("tcu_event.txt"), "1") {
            log::warn!("Could not write TCU event result file: {}", e);
        }
    }
}

#[cfg(test)]
mod tests;
