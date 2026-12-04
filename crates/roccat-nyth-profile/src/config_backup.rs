//! The `newnyth-config-backup` file: the whole NewNyth setup in one
//! readable JSON file.
//!
//! A backup holds all five mouse profiles (settings, both button layers,
//! open-application commands, names and auto-switch applications), the
//! auto-switch switch and default profile, and the desktop notification
//! switch. Restoring one puts all of that back exactly: anything the
//! file does not list (a command, a name, an application) is removed.
//!
//! Each profile uses the same `settings` and `buttons` objects as a
//! profile file ([`crate::profile_file`]), so the two formats read alike
//! and are checked by the same code.
//!
//! Left out on purpose: macro keystrokes (they stay on the mouse), and
//! the tracking and lift-off settings, which suit the surface the mouse
//! is on rather than the setup.

use serde::{Deserialize, Serialize};

use crate::config::{AppSettings, AutoSwitchConfig, OpenersConfig, ProfileNames};
use crate::profile_file::{Buttons, DeviceProfile, ProfileFile, Settings};
use roccat_nyth_hid::protocol::{NYTH_PROFILE_NUM, ProfileButtons, ProfileSettings};

/// The `format` field of every backup file.
pub const FORMAT: &str = "newnyth-config-backup";
/// The newest backup version this program writes and reads.
pub const VERSION: u32 = 1;

/// A whole backup file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigBackup {
    pub format: String,
    pub version: u32,
    /// The program that wrote the file, e.g. "NewNyth 1.1.0 #abc1234".
    /// For information only: restoring ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_with: Option<String>,
    pub auto_switch: AutoSwitch,
    pub desktop_notifications: bool,
    /// Mouse profiles 1 to 5, in order.
    pub profiles: Vec<BackupProfile>,
}

/// The auto-switch settings shared by all profiles.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoSwitch {
    pub enabled: bool,
    /// The mouse profile (1-5) used when no listed application is in
    /// front; `null` stays on the current profile.
    pub default_profile: Option<u8>,
}

/// One mouse profile in a backup.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub settings: Settings,
    pub buttons: Buttons,
    pub auto_switch_apps: Vec<String>,
}

/// A checked backup, ready to put back.
#[derive(Debug, Clone)]
pub struct Restore {
    /// Mouse profiles 1 to 5. Every `auto_switch_apps` is `Some`.
    pub profiles: Vec<DeviceProfile>,
    pub auto_switch_enabled: bool,
    /// 0-based.
    pub default_profile: Option<u8>,
    pub desktop_notifications: bool,
}

impl BackupProfile {
    fn from_file(file: ProfileFile) -> Self {
        Self {
            name: file.name,
            settings: file.settings,
            buttons: file.buttons,
            auto_switch_apps: file.auto_switch_apps.unwrap_or_default(),
        }
    }

    fn as_file(&self) -> ProfileFile {
        ProfileFile::new(
            self.name.clone(),
            self.settings.clone(),
            self.buttons.clone(),
        )
        .with_auto_switch(&self.auto_switch_apps)
    }
}

impl ConfigBackup {
    /// A backup of the given profiles (one file per slot, 1 to 5, each
    /// with its commands, name and auto-switch list) and the shared
    /// settings.
    pub fn new(
        created_with: Option<String>,
        profiles: Vec<ProfileFile>,
        autoswitch: &AutoSwitchConfig,
        app_settings: &AppSettings,
    ) -> Self {
        Self {
            format: FORMAT.to_string(),
            version: VERSION,
            created_with,
            auto_switch: AutoSwitch {
                enabled: autoswitch.enabled,
                default_profile: autoswitch.default_profile.map(|p| p + 1),
            },
            desktop_notifications: app_settings.notifications,
            profiles: profiles.into_iter().map(BackupProfile::from_file).collect(),
        }
    }

    /// Parse a file. Syntax errors, unknown fields and a wrong format or
    /// version are reported here; the values are checked by
    /// [`ConfigBackup::to_restore`].
    pub fn from_json(text: &str) -> Result<Self, String> {
        let value: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
        match value.get("format").and_then(|f| f.as_str()) {
            Some(FORMAT) => {}
            Some(crate::profile_file::FORMAT) => {
                return Err("this is a single-profile file, not a config backup \
                     (import it with nythctl import)"
                    .into());
            }
            _ => {
                return Err(format!(
                    "not a NewNyth config backup (\"format\" is not \"{FORMAT}\")"
                ));
            }
        }
        match value.get("version").and_then(|v| v.as_u64()) {
            Some(v) if v == u64::from(VERSION) => {}
            Some(v) => {
                return Err(format!(
                    "backup version {v} is newer than this program reads ({VERSION}); \
                     update NewNyth"
                ));
            }
            None => return Err("backup has no \"version\"".into()),
        }
        serde_json::from_value(value).map_err(|e| format!("invalid config backup: {e}"))
    }

    /// The file as pretty-printed JSON, ending in a newline.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("plain data always serialises");
        text.push('\n');
        text
    }

    /// Check every value and build what to put back, or list every
    /// problem (each with the path of its field).
    pub fn to_restore(&self) -> Result<Restore, Vec<String>> {
        let mut problems = Vec::new();
        if self.profiles.len() != usize::from(NYTH_PROFILE_NUM) {
            problems.push(format!(
                "profiles: {} listed, a backup holds exactly {NYTH_PROFILE_NUM}",
                self.profiles.len()
            ));
        }
        if let Some(p) = self.auto_switch.default_profile
            && !(1..=NYTH_PROFILE_NUM).contains(&p)
        {
            problems.push(format!(
                "auto_switch.default_profile: {p} is not 1 to {NYTH_PROFILE_NUM} (or null)"
            ));
        }
        let mut profiles = Vec::new();
        for (i, p) in self.profiles.iter().enumerate() {
            match p.as_file().to_device() {
                Ok(d) => profiles.push(d),
                Err(e) => {
                    problems.extend(e.into_iter().map(|e| format!("profiles[{}].{e}", i + 1)))
                }
            }
        }
        // An application switches to one profile only.
        let mut owner: Vec<(String, usize)> = Vec::new();
        // Read from the file itself: a profile with other problems is
        // missing from `profiles`, which would shift the numbers.
        for (i, p) in self.profiles.iter().enumerate() {
            for app in &p.auto_switch_apps {
                let app = app.trim();
                let key = app.to_lowercase();
                if key.is_empty() {
                    continue;
                }
                match owner.iter().find(|(a, _)| *a == key) {
                    Some((_, first)) => problems.push(format!(
                        "profiles[{}].auto_switch_apps: \"{app}\" is also listed under \
                         profile {}; an application can switch to one profile only",
                        i + 1,
                        first + 1
                    )),
                    None => owner.push((key, i)),
                }
            }
        }
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(Restore {
            profiles,
            auto_switch_enabled: self.auto_switch.enabled,
            default_profile: self.auto_switch.default_profile.map(|p| p - 1),
            desktop_notifications: self.desktop_notifications,
        })
    }
}

impl Restore {
    /// The restore as a backup again, every value in its normal
    /// spelling, for comparing with the current setup.
    pub fn to_backup(&self) -> ConfigBackup {
        let empty = ProfileFile::new(
            None,
            Settings::from_device(&bytemuck::Zeroable::zeroed()),
            Buttons::from_device(&bytemuck::Zeroable::zeroed(), |_| None),
        );
        ConfigBackup {
            format: FORMAT.to_string(),
            version: VERSION,
            created_with: None,
            auto_switch: AutoSwitch {
                enabled: self.auto_switch_enabled,
                default_profile: self.default_profile.map(|p| p + 1),
            },
            desktop_notifications: self.desktop_notifications,
            profiles: self
                .profiles
                .iter()
                .map(|p| BackupProfile::from_file(p.to_file(&empty)))
                .collect(),
        }
    }

    /// What goes to the mouse: each profile's settings and buttons, 1 to 5.
    pub fn device_profiles(&self) -> Vec<(ProfileSettings, ProfileButtons)> {
        self.profiles
            .iter()
            .map(|p| (p.settings, p.buttons))
            .collect()
    }

    /// Make the PC-side config match the backup exactly: commands, names
    /// and auto-switch lists of every profile (anything not in the backup
    /// is removed), the auto-switch settings and the notification switch.
    pub fn apply_pc_side(
        &self,
        openers: &mut OpenersConfig,
        names: &mut ProfileNames,
        autoswitch: &mut AutoSwitchConfig,
        app_settings: &mut AppSettings,
    ) {
        openers.profiles.clear();
        names.names.clear();
        autoswitch.profiles.clear();
        for (i, p) in self.profiles.iter().enumerate() {
            let index = i as u8;
            for (button, command) in &p.commands {
                openers.set(index, *button, command);
            }
            if let Some(name) = &p.name {
                names.set(index, name);
            }
            let apps = p.auto_switch_apps.clone().unwrap_or_default();
            if !apps.is_empty() {
                *autoswitch.apps_for_profile_mut(index) = apps;
            }
        }
        autoswitch.enabled = self.auto_switch_enabled;
        autoswitch.default_profile = self.default_profile;
        app_settings.notifications = self.desktop_notifications;
    }
}

/// A backup file name: `NewNyth_Config_Backup_2026-12-04_1.1.0-abc1234.json`
/// for `date` "2026-12-04" and `version` "1.1.0 #abc1234".
pub fn file_name(date: &str, version: &str) -> String {
    let version: String = version
        .chars()
        .filter_map(|c| match c {
            ' ' => Some('-'),
            '#' => None,
            c if c.is_ascii_alphanumeric() || c == '.' || c == '-' => Some(c),
            _ => Some('-'),
        })
        .collect();
    format!("NewNyth_Config_Backup_{date}_{version}.json")
}

// ─── Reading and writing the mouse ──────────────────────────────────

impl<T: roccat_nyth_hid::transport::Transport> crate::NythDevice<T> {
    /// Write every profile's settings and buttons (slots 1 to 5, in
    /// order), then select the active profile again so the mouse uses
    /// the new values at once. Stops at the first failed write.
    pub fn write_all_profiles(
        &self,
        profiles: &[(ProfileSettings, ProfileButtons)],
    ) -> crate::Result<()> {
        for (i, (settings, buttons)) in profiles.iter().enumerate() {
            let index = i as u8;
            self.write_profile_settings(index, &mut settings.clone())?;
            self.write_profile_buttons(index, &mut buttons.clone())?;
        }
        let active = self.read_active_profile()?;
        self.write_active_profile(active)
    }
}

#[cfg(test)]
mod tests;
