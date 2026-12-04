//! Device state management for the NewNyth GUI.

use roccat_nyth_hid::protocol::*;
use roccat_nyth_profile::config::{AppSettings, AutoSwitchConfig, OpenersConfig, ProfileNames};

pub use crate::device::ProfileState;

/// All device state needed by the GUI.
pub struct DeviceState {
    pub device_name: String,
    pub hidraw_path: String,
    pub firmware: String,
    pub active_profile: u8,
    pub profiles: Vec<Option<ProfileState>>,
    pub connected: bool,
    pub error_message: Option<String>,
    pub openers: OpenersConfig,
    pub autoswitch: AutoSwitchConfig,
    /// PC-side profile display names (the device has no name field).
    pub profile_names: ProfileNames,
    /// App-level preferences (the desktop notification switch), loaded
    /// from `settings.json`. Not device state, but this is the one
    /// loaded-everywhere config holder the GUI reads at startup.
    pub app_settings: AppSettings,
    /// Device-level TCU/DCU state, read on (re)connect and after every
    /// TCU/DCU write.
    pub control_unit: Option<ControlUnitReport>,
}

impl DeviceState {
    pub fn disconnected() -> Self {
        Self {
            device_name: String::new(),
            hidraw_path: String::new(),
            firmware: String::new(),
            active_profile: 0,
            profiles: vec![None; NYTH_PROFILE_NUM as usize],
            connected: false,
            error_message: None,
            openers: OpenersConfig::default(),
            autoswitch: AutoSwitchConfig::default(),
            profile_names: ProfileNames::default(),
            // App preferences are plain files; read them even without
            // a device so the Auto-switch tab shows the live switch.
            app_settings: AppSettings::load(),
            control_unit: None,
        }
    }

    /// A connected mouse as read by the device thread, plus the config
    /// files (cheap local reads).
    pub fn from_snapshot(snapshot: crate::device::Snapshot) -> Self {
        Self {
            device_name: snapshot.device_name,
            hidraw_path: snapshot.hidraw_path,
            firmware: snapshot.firmware,
            active_profile: snapshot.active_profile,
            profiles: snapshot.profiles,
            connected: true,
            error_message: None,
            openers: OpenersConfig::load(),
            autoswitch: AutoSwitchConfig::load(),
            profile_names: ProfileNames::load(),
            app_settings: AppSettings::load(),
            control_unit: snapshot.control_unit,
        }
    }

    /// No mouse: `error` says why.
    pub fn not_found(error: String) -> Self {
        let mut state = Self::disconnected();
        state.error_message = Some(error);
        state
    }

    // ── TCU calibration event watch ──────────────────────────────
    //
    // The daemon owns the event hidraw endpoints, so the wizard cannot
    // read the calibration-complete event itself. It asks the daemon to
    // forward that one event through two files in the config dir, the
    // same handshake style as the window capture above: writing the
    // request, polling for the result, deleting both on teardown.

    /// Arm a one-shot forward of the next TCU calibration event.
    pub fn start_tcu_watch() {
        let dir = roccat_nyth_profile::config::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::remove_file(dir.join("tcu_event.txt"));
        let _ = std::fs::write(dir.join("tcu_watch.txt"), "1");
    }

    /// True once the daemon has forwarded the calibration event
    /// (consumes the result file).
    pub fn poll_tcu_event() -> bool {
        let path = roccat_nyth_profile::config::config_dir().join("tcu_event.txt");
        std::fs::remove_file(&path).is_ok()
    }

    /// Disarm the watch and drop any unconsumed event (wizard teardown).
    pub fn cancel_tcu_watch() {
        let dir = roccat_nyth_profile::config::config_dir();
        let _ = std::fs::remove_file(dir.join("tcu_watch.txt"));
        let _ = std::fs::remove_file(dir.join("tcu_event.txt"));
    }

    pub fn save_openers(&self) -> Result<(), String> {
        self.openers.save()
    }

    pub fn save_autoswitch(&self) -> Result<(), String> {
        self.autoswitch.save()
    }

    pub fn save_profile_names(&self) -> Result<(), String> {
        self.profile_names.save()
    }

    pub fn save_settings(&self) -> Result<(), String> {
        self.app_settings.save()
    }

    /// Ask the daemon to capture the next focused window.
    /// Creates a request file that the daemon checks in its polling loop.
    pub fn start_capture() {
        let dir = roccat_nyth_profile::config::config_dir();
        let _ = std::fs::create_dir_all(&dir);
        // Clear any previous result.
        let _ = std::fs::remove_file(dir.join("captured_app.txt"));
        // Write the request file — the daemon watches for this.
        let _ = std::fs::write(dir.join("capture_request.txt"), "1");
    }

    /// Cancel a pending capture.
    pub fn cancel_capture() {
        let dir = roccat_nyth_profile::config::config_dir();
        let _ = std::fs::remove_file(dir.join("capture_request.txt"));
        let _ = std::fs::remove_file(dir.join("captured_app.txt"));
    }

    /// Check if a captured app class is available.
    pub fn poll_captured_app() -> Option<String> {
        let path = roccat_nyth_profile::config::config_dir().join("captured_app.txt");
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                let app = content.trim().to_string();
                let _ = std::fs::remove_file(&path);
                if app.is_empty() { None } else { Some(app) }
            }
            Err(_) => None,
        }
    }
}

// ─── Button type list (Shortcut and Open application at top) ────────

pub const ASSIGNABLE_BUTTON_TYPES: &[(u8, &str)] = &[
    // User-configurable actions first
    (0x05, "Shortcut"),
    (0x0f, "Open application"),
    // Separator: standard actions
    (0x00, "Disabled"),
    // Mouse clicks
    (0x01, "Left click"),
    (0x02, "Right click / Menu"),
    (0x03, "Universal scrolling"),
    (0x04, "Double click"),
    // Scroll / tilt
    (0x0d, "Scroll up"),
    (0x0e, "Scroll down"),
    (0x09, "Tilt left"),
    (0x0a, "Tilt right"),
    // Navigation
    (0x07, "Browser forward"),
    (0x08, "Browser backward"),
    (0x62, "Home"),
    (0x63, "End"),
    // Profile
    (0x10, "Profile cycle"),
    (0x11, "Profile up"),
    (0x12, "Profile down"),
    (0xbf, "Profile 1"),
    (0xc0, "Profile 2"),
    (0xc1, "Profile 3"),
    (0xc2, "Profile 4"),
    (0xc3, "Profile 5"),
    // CPI
    (0x14, "CPI cycle"),
    (0x15, "CPI up"),
    (0x16, "CPI down"),
    // Sensitivity
    (0x17, "Sensitivity cycle"),
    (0x18, "Sensitivity up"),
    (0x19, "Sensitivity down"),
    // Media
    (0x21, "Previous track"),
    (0x22, "Next track"),
    (0x23, "Play / pause"),
    (0x24, "Stop"),
    (0x25, "Mute"),
    (0x26, "Volume down"),
    (0x27, "Volume up"),
    // EasyShift
    (0x41, "EasyShift (self)"),
    (0x51, "EasyShift (other)"),
    (0x52, "EasyShift lock (other)"),
    (0x53, "EasyShift (all)"),
    // EasyWheel
    (0x42, "EasyWheel sensitivity"),
    (0x43, "EasyWheel profile"),
    (0x44, "EasyWheel CPI"),
    (0x45, "EasyWheel volume"),
    (0x46, "EasyWheel Alt+Tab"),
    // EasyAim
    (0x33, "EasyAim 1"),
    (0x34, "EasyAim 2"),
    (0x35, "EasyAim 3"),
    (0x36, "EasyAim 4"),
    (0x37, "EasyAim 5"),
];

/// Display label of a HID key usage ID (see [`roccat_nyth_hid::keys`]).
pub fn hid_key_name(key: u8) -> &'static str {
    roccat_nyth_hid::keys::label(key)
}

#[cfg(test)]
mod tests {
    use super::hid_key_name;

    #[test]
    fn hid_key_names_resolve() {
        assert_eq!(hid_key_name(0x04), "A");
        assert_eq!(hid_key_name(0x27), "0");
        assert_eq!(hid_key_name(0x28), "Enter");
        assert_eq!(hid_key_name(0x73), "F24");
    }

    #[test]
    fn unknown_hid_keys_fall_back() {
        assert_eq!(hid_key_name(0x00), "(none)");
        // The reserved gap between Menu (0x65) and F13 (0x68).
        assert_eq!(hid_key_name(0x66), "Unknown");
        assert_eq!(hid_key_name(0xFF), "Unknown");
    }
}
