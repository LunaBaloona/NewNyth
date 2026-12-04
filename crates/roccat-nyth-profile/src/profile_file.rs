//! The `newnyth-profile` file: one mouse profile as readable JSON.
//!
//! `nythctl export` writes it and `nythctl import` reads it back; the
//! `--json` output of `nythctl settings` and `nythctl buttons` uses the
//! same `settings` and `buttons` objects. The format is versioned and,
//! once released, covered by the stability promise
//! (`docs/API-STABILITY.md`): version 1 files stay readable for all of 1.x.
//!
//! Values are written the way people think of them: CPI in DPI, the
//! sensitivity as -5..+5 like the GUI, the polling rate in Hz, colours as
//! `#rrggbb`, buttons and keys by name. A value this program has no name
//! for is written as `raw:N` (its byte, in decimal) so an export never
//! fails and an import puts the same byte back.
//!
//! Everything is checked before anything reaches the mouse:
//! [`ProfileFile::to_device`] returns every problem at once, each with the
//! path of the field it is about.

use serde::{Deserialize, Serialize};

use roccat_nyth_hid::keys;
use roccat_nyth_hid::protocol::*;

/// The `format` field of every profile file.
pub const FORMAT: &str = "newnyth-profile";
/// The newest file version this program writes and reads.
pub const VERSION: u32 = 1;

/// A whole profile file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileFile {
    pub format: String,
    pub version: u32,
    /// The profile's display name (a PC-side label; the mouse has none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub settings: Settings,
    pub buttons: Buttons,
    /// The applications (window classes) that make the daemon switch to
    /// this profile. An export always writes it, an empty list included;
    /// a file without it leaves the slot's list as it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_switch_apps: Option<Vec<String>>,
}

/// Per-profile hardware settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub cpi: Cpi,
    pub sensitivity: Sensitivity,
    /// `"125hz"`, `"250hz"`, `"500hz"` or `"1000hz"`.
    pub polling_rate: String,
    pub lighting: Lighting,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cpi {
    /// Exactly five levels, in order.
    pub levels: Vec<CpiLevel>,
    /// The level in use, 1-5.
    pub active_level: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CpiLevel {
    /// DPI, 200-12000 in steps of 10.
    pub value: u16,
    /// Whether the CPI button cycles through this level.
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sensitivity {
    /// -5..=5, 0 is neutral.
    pub x: i16,
    /// -5..=5; follows `x` unless `separate_axes` is set.
    pub y: i16,
    pub separate_axes: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Lighting {
    /// `off`, `fully_lit`, `blinking`, `breathing` or `heartbeat`.
    pub effect: String,
    /// 1-3 for the animated effects.
    pub effect_speed: u8,
    /// `off`, `simultaneously`, `up` or `down`.
    pub colour_effect: String,
    pub logo: Zone,
    pub bottom: Zone,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Zone {
    pub on: bool,
    /// Use `colour` instead of the colour from the mouse's palette.
    pub custom_colour: bool,
    /// `#rrggbb`.
    pub colour: String,
    /// Entry of the mouse's built-in colour palette.
    pub palette_index: u8,
}

/// What one button does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ButtonAction {
    /// An action name from [`ACTIONS`], or `raw:N`.
    pub action: String,
    /// For `shortcut`: modifiers and one key, e.g. `ctrl+shift+a`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shortcut: Option<String>,
    /// For `open_application`: the command the daemon runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// The two extra bytes some actions carry; only present when non-zero.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<[u8; 2]>,
}

impl ButtonAction {
    /// A plain action with no extras.
    pub fn named(action: &str) -> Self {
        Self {
            action: action.to_string(),
            shortcut: None,
            command: None,
            data: None,
        }
    }
}

/// Generates [`Layer`]: one named field per physical button, in the
/// mouse's order, so the file lists them in that order and a misspelt
/// or missing button is an error.
macro_rules! layer {
    ($($field:ident),* $(,)?) => {
        /// The 20 buttons of one layer (standard or EasyShift).
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(deny_unknown_fields)]
        pub struct Layer {
            $(pub $field: ButtonAction,)*
        }

        /// Button names as used in files and on the command line, by
        /// position within a layer.
        pub const BUTTON_NAMES: [&str; NYTH_PHYSICAL_BUTTON_NUM] = [$(stringify!($field)),*];

        impl Layer {
            fn from_fn(mut f: impl FnMut(usize) -> ButtonAction) -> Self {
                let mut i = 0;
                Self {
                    $($field: { let a = f(i); i += 1; let _ = i; a },)*
                }
            }

            /// The buttons in mouse order.
            pub fn iter(&self) -> impl Iterator<Item = &ButtonAction> {
                [$(&self.$field),*].into_iter()
            }

            /// The button at `position` (0-19).
            pub fn get_mut(&mut self, position: usize) -> Option<&mut ButtonAction> {
                [$(&mut self.$field),*].into_iter().nth(position)
            }
        }
    };
}

layer!(
    left, right, middle, wheel_up, wheel_down, top, fin_left, fin_right, side_1, side_2, side_3,
    side_4, side_5, side_6, side_7, side_8, side_9, side_10, side_11, side_12,
);

/// Both layers of button mappings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Buttons {
    pub standard: Layer,
    pub easyshift: Layer,
}

/// Button action names, by the type byte the mouse stores.
pub const ACTIONS: &[(u8, &str)] = &[
    (0x00, "disabled"),
    (0x01, "left_click"),
    (0x02, "right_click"),
    (0x03, "universal_scrolling"),
    (0x04, "double_click"),
    (0x05, "shortcut"),
    (0x07, "browser_forward"),
    (0x08, "browser_backward"),
    (0x09, "tilt_left"),
    (0x0a, "tilt_right"),
    (0x0d, "scroll_up"),
    (0x0e, "scroll_down"),
    (0x0f, "open_application"),
    (0x10, "profile_cycle"),
    (0x11, "profile_up"),
    (0x12, "profile_down"),
    (0x14, "cpi_cycle"),
    (0x15, "cpi_up"),
    (0x16, "cpi_down"),
    (0x17, "sensitivity_cycle"),
    (0x18, "sensitivity_up"),
    (0x19, "sensitivity_down"),
    (0x1b, "open_driver"),
    (0x21, "previous_track"),
    (0x22, "next_track"),
    (0x23, "play_pause"),
    (0x24, "stop"),
    (0x25, "mute"),
    (0x26, "volume_down"),
    (0x27, "volume_up"),
    (0x30, "macro"),
    (0x31, "timer"),
    (0x32, "timer_stop"),
    (0x33, "easyaim_1"),
    (0x34, "easyaim_2"),
    (0x35, "easyaim_3"),
    (0x36, "easyaim_4"),
    (0x37, "easyaim_5"),
    (0x41, "easyshift_self"),
    (0x42, "easywheel_sensitivity"),
    (0x43, "easywheel_profile"),
    (0x44, "easywheel_cpi"),
    (0x45, "easywheel_volume"),
    (0x46, "easywheel_alt_tab"),
    (0x47, "easywheel_aero_flip_3d"),
    (0x51, "easyshift_other"),
    (0x52, "easyshift_lock_other"),
    (0x53, "easyshift_all"),
    (0x62, "home"),
    (0x63, "end"),
    (0xbf, "profile_1"),
    (0xc0, "profile_2"),
    (0xc1, "profile_3"),
    (0xc2, "profile_4"),
    (0xc3, "profile_5"),
];

const SHORTCUT: u8 = 0x05;
const OPEN_APPLICATION: u8 = 0x0f;

const POLLING_RATES: &[(u8, &str)] = &[(1, "125hz"), (2, "250hz"), (3, "500hz"), (4, "1000hz")];
const LIGHT_EFFECTS: &[(u8, &str)] = &[
    (0, "off"),
    (1, "fully_lit"),
    (2, "blinking"),
    (3, "breathing"),
    (4, "heartbeat"),
];
const COLOUR_EFFECTS: &[(u8, &str)] = &[(0, "off"), (1, "simultaneously"), (2, "up"), (3, "down")];

/// Sensitivity byte for the neutral 0.
const SENSITIVITY_NEUTRAL: i16 = 6;
const SENSITIVITY_RANGE: std::ops::RangeInclusive<i16> = -5..=5;
const EFFECT_SPEED_RANGE: std::ops::RangeInclusive<u8> = 1..=3;

// ─── Names and `raw:N` ───────────────────────────────────────────────

/// The name of `value` in `table`, or `raw:N`.
fn name_of(table: &[(u8, &str)], value: u8) -> String {
    table
        .iter()
        .find(|(v, _)| *v == value)
        .map_or_else(|| format!("raw:{value}"), |(_, n)| (*n).to_string())
}

/// The byte for `name` in `table`, or a `raw:N` byte.
fn value_of(table: &[(u8, &str)], name: &str) -> Option<u8> {
    let name = name.trim();
    if let Some(raw) = name.strip_prefix("raw:") {
        return raw.trim().parse().ok();
    }
    table
        .iter()
        .find(|(_, n)| n.eq_ignore_ascii_case(name))
        .map(|(v, _)| *v)
}

fn names(table: &[(u8, &str)]) -> String {
    table.iter().map(|(_, n)| *n).collect::<Vec<_>>().join(", ")
}

/// `"1000hz"`, `"1000 Hz"` and `"1000"` all name the same rate.
fn polling_value(text: &str) -> Option<u8> {
    let t = text.trim().to_ascii_lowercase().replace(' ', "");
    if t.starts_with("raw:") {
        return value_of(POLLING_RATES, &t);
    }
    let t = t.strip_suffix("hz").unwrap_or(&t);
    value_of(POLLING_RATES, &format!("{t}hz"))
}

fn colour_text(light: &Light) -> String {
    format!("#{:02x}{:02x}{:02x}", light.red, light.green, light.blue)
}

fn parse_colour(text: &str) -> Option<[u8; 3]> {
    let hex = text.trim().strip_prefix('#')?;
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some([byte(0)?, byte(2)?, byte(4)?])
}

/// `ctrl+shift+a` from a modifier mask and key ID.
pub fn shortcut_text(modifier: u8, key: u8) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut rest = modifier;
    for (bit, name) in keys::MODIFIERS {
        if modifier & bit != 0 {
            parts.push((*name).to_string());
            rest &= !bit;
        }
    }
    if rest != 0 {
        parts.push(format!("raw:{rest}"));
    }
    parts.push(keys::by_id(key).map_or_else(|| format!("raw:{key}"), |k| k.name.to_string()));
    parts.join("+")
}

/// Modifier mask and key ID from `ctrl+shift+a`. The last part is the
/// key; `win` and `meta` are accepted for `super`.
pub fn parse_shortcut(text: &str) -> Result<(u8, u8), String> {
    let parts: Vec<&str> = text.split('+').map(str::trim).collect();
    let (key, mods) = parts.split_last().ok_or("empty shortcut")?;
    let key = match key.strip_prefix("raw:") {
        Some(raw) => raw.parse().map_err(|_| format!("\"{key}\" is not a key"))?,
        None => {
            keys::by_name(key)
                .ok_or_else(|| format!("unknown key \"{key}\""))?
                .id
        }
    };
    let mut modifier = 0u8;
    for m in mods {
        let lower = m.to_ascii_lowercase();
        let name = match lower.as_str() {
            "win" | "meta" => "super",
            other => other,
        };
        let bit = match name.strip_prefix("raw:") {
            Some(raw) => raw
                .parse()
                .map_err(|_| format!("\"{m}\" is not a modifier"))?,
            None => keys::MODIFIERS
                .iter()
                .find(|(_, n)| *n == name)
                .map(|(b, _)| *b)
                .ok_or_else(|| {
                    format!("unknown modifier \"{m}\" (use ctrl, shift, alt or super)")
                })?,
        };
        modifier |= bit;
    }
    Ok((modifier, key))
}

// ─── Device → file ───────────────────────────────────────────────────

impl Settings {
    /// Describe the settings the mouse holds.
    pub fn from_device(s: &ProfileSettings) -> Self {
        let zone = |i: usize| {
            let light = s.lights[i];
            Zone {
                on: s.lights_enabled & (1 << i) != 0,
                custom_colour: s.lights_enabled & (1 << (4 + i)) != 0,
                colour: colour_text(&light),
                palette_index: light.index,
            }
        };
        Self {
            cpi: Cpi {
                levels: (0..NYTH_CPI_LEVELS_NUM)
                    .map(|i| CpiLevel {
                        value: s.cpi_level(i),
                        enabled: s.cpi_levels_enabled & (1 << i) != 0,
                    })
                    .collect(),
                active_level: s.cpi_active.saturating_add(1),
            },
            sensitivity: Sensitivity {
                x: i16::from(s.sensitivity_x) - SENSITIVITY_NEUTRAL,
                y: i16::from(s.sensitivity_y) - SENSITIVITY_NEUTRAL,
                separate_axes: s.advanced_sensitivity != 0,
            },
            polling_rate: name_of(POLLING_RATES, s.polling_rate),
            lighting: Lighting {
                effect: name_of(LIGHT_EFFECTS, s.light_effect),
                effect_speed: s.effect_speed,
                colour_effect: name_of(COLOUR_EFFECTS, s.color_effect),
                logo: zone(0),
                bottom: zone(1),
            },
        }
    }

    /// The settings as the mouse stores them, or every problem found.
    /// The result still needs [`ProfileSettings::finalize`] (the device
    /// API does that when writing).
    pub fn to_device(&self) -> Result<ProfileSettings, Vec<String>> {
        let mut errors = Vec::new();
        let mut s: ProfileSettings = bytemuck::pod_read_unaligned(&ProfileSettings::DEFAULT_BYTES);

        // CPI
        if self.cpi.levels.len() != NYTH_CPI_LEVELS_NUM {
            errors.push(format!(
                "settings.cpi.levels: needs exactly {NYTH_CPI_LEVELS_NUM} levels, found {}",
                self.cpi.levels.len()
            ));
        }
        s.cpi_levels_enabled = 0;
        for (i, level) in self.cpi.levels.iter().enumerate().take(NYTH_CPI_LEVELS_NUM) {
            if !(NYTH_CPI_MIN..=NYTH_CPI_MAX).contains(&level.value)
                || !(level.value - NYTH_CPI_MIN).is_multiple_of(NYTH_CPI_STEP)
            {
                errors.push(format!(
                    "settings.cpi.levels[{}].value: {} is not {NYTH_CPI_MIN}-{NYTH_CPI_MAX} \
                     in steps of {NYTH_CPI_STEP}",
                    i + 1,
                    level.value
                ));
            }
            s.set_cpi_level(i, level.value);
            if level.enabled {
                s.cpi_levels_enabled |= 1 << i;
            }
        }
        if !(1..=NYTH_CPI_LEVELS_NUM as u8).contains(&self.cpi.active_level) {
            errors.push(format!(
                "settings.cpi.active_level: {} is not 1-{NYTH_CPI_LEVELS_NUM}",
                self.cpi.active_level
            ));
        }
        s.cpi_active = self.cpi.active_level.saturating_sub(1);

        // Sensitivity
        let mut axis = |name: &str, v: i16| {
            if !SENSITIVITY_RANGE.contains(&v) {
                errors.push(format!("settings.sensitivity.{name}: {v} is not -5 to 5"));
            }
            (v.clamp(-5, 5) + SENSITIVITY_NEUTRAL) as u8
        };
        s.sensitivity_x = axis("x", self.sensitivity.x);
        s.sensitivity_y = axis("y", self.sensitivity.y);
        s.advanced_sensitivity = u8::from(self.sensitivity.separate_axes);

        // Polling rate
        match polling_value(&self.polling_rate) {
            Some(v) => s.polling_rate = v,
            None => errors.push(format!(
                "settings.polling_rate: \"{}\" is not one of {}",
                self.polling_rate,
                names(POLLING_RATES)
            )),
        }

        // Lighting
        let l = &self.lighting;
        match value_of(LIGHT_EFFECTS, &l.effect) {
            Some(v) => s.light_effect = v,
            None => errors.push(format!(
                "settings.lighting.effect: \"{}\" is not one of {}",
                l.effect,
                names(LIGHT_EFFECTS)
            )),
        }
        let animated = matches!(s.light_effect, 2..=4);
        if animated && !EFFECT_SPEED_RANGE.contains(&l.effect_speed) {
            errors.push(format!(
                "settings.lighting.effect_speed: {} is not 1-3",
                l.effect_speed
            ));
        }
        s.effect_speed = l.effect_speed;
        match value_of(COLOUR_EFFECTS, &l.colour_effect) {
            Some(v) => s.color_effect = v,
            None => errors.push(format!(
                "settings.lighting.colour_effect: \"{}\" is not one of {}",
                l.colour_effect,
                names(COLOUR_EFFECTS)
            )),
        }
        s.lights_enabled = 0;
        for (i, (name, zone)) in [("logo", &l.logo), ("bottom", &l.bottom)]
            .into_iter()
            .enumerate()
        {
            if zone.on {
                s.lights_enabled |= 1 << i;
            }
            if zone.custom_colour {
                s.lights_enabled |= 1 << (4 + i);
            }
            let [red, green, blue] = parse_colour(&zone.colour).unwrap_or_else(|| {
                errors.push(format!(
                    "settings.lighting.{name}.colour: \"{}\" is not #rrggbb",
                    zone.colour
                ));
                [0; 3]
            });
            s.lights[i] = Light {
                index: zone.palette_index,
                red,
                green,
                blue,
            };
        }

        if errors.is_empty() {
            Ok(s)
        } else {
            Err(errors)
        }
    }
}

impl Buttons {
    /// Describe the mappings the mouse holds. `command` gives the
    /// open-application command saved for a button index (0-39), if any.
    pub fn from_device(b: &ProfileButtons, command: impl Fn(usize) -> Option<String>) -> Self {
        let describe = |i: usize| {
            let button = b.buttons[i];
            let mut action = ButtonAction::named(&name_of(ACTIONS, button.button_type));
            match button.button_type {
                SHORTCUT => action.shortcut = Some(shortcut_text(button.modifier, button.key)),
                _ if button.modifier != 0 || button.key != 0 => {
                    action.data = Some([button.modifier, button.key]);
                }
                _ => {}
            }
            if button.button_type == OPEN_APPLICATION {
                action.command = command(i).filter(|c| !c.trim().is_empty());
            }
            action
        };
        Self {
            standard: Layer::from_fn(describe),
            easyshift: Layer::from_fn(|i| describe(i + NYTH_PHYSICAL_BUTTON_NUM)),
        }
    }

    /// The mappings as the mouse stores them, plus the open-application
    /// commands by button index (0-39), or every problem found.
    #[allow(clippy::type_complexity)]
    pub fn to_device(&self) -> Result<(ProfileButtons, Vec<(u8, String)>), Vec<String>> {
        let mut errors = Vec::new();
        let mut out: ProfileButtons = bytemuck::Zeroable::zeroed();
        let mut commands = Vec::new();
        let layers = [("standard", &self.standard), ("easyshift", &self.easyshift)];
        for (layer_index, (layer_name, layer)) in layers.into_iter().enumerate() {
            for (pos, action) in layer.iter().enumerate() {
                let index = layer_index * NYTH_PHYSICAL_BUTTON_NUM + pos;
                let path = format!("buttons.{layer_name}.{}", BUTTON_NAMES[pos]);
                match action_to_device(action) {
                    Ok((button, command)) => {
                        out.buttons[index] = button;
                        if let Some(c) = command {
                            commands.push((index as u8, c));
                        }
                    }
                    Err(e) => errors.extend(e.into_iter().map(|e| format!("{path}{e}"))),
                }
            }
        }
        if errors.is_empty() {
            Ok((out, commands))
        } else {
            Err(errors)
        }
    }
}

/// One button as the mouse stores it, plus its command. Errors are
/// suffixes for the caller's field path.
pub fn action_to_device(a: &ButtonAction) -> Result<(Button, Option<String>), Vec<String>> {
    let mut errors = Vec::new();
    let button_type = value_of(ACTIONS, &a.action).unwrap_or_else(|| {
        errors.push(format!(
            ".action: unknown action \"{}\" (see nythctl buttons --help)",
            a.action
        ));
        0
    });
    let mut button = Button {
        button_type,
        modifier: 0,
        key: 0,
    };
    match (&a.shortcut, button_type) {
        (Some(text), SHORTCUT) => match parse_shortcut(text) {
            Ok((m, k)) => (button.modifier, button.key) = (m, k),
            Err(e) => errors.push(format!(".shortcut: {e}")),
        },
        (None, SHORTCUT) => errors.push(".shortcut: a shortcut action needs one".into()),
        (Some(_), _) => errors.push(".shortcut: only the shortcut action takes one".into()),
        (None, _) => {}
    }
    if let Some([m, k]) = a.data {
        if button_type == SHORTCUT {
            errors.push(".data: a shortcut is given by \"shortcut\", not \"data\"".into());
        } else {
            (button.modifier, button.key) = (m, k);
        }
    }
    let command = match (&a.command, button_type) {
        (Some(c), OPEN_APPLICATION) => Some(c.trim().to_string()).filter(|c| !c.is_empty()),
        (Some(_), _) => {
            errors.push(".command: only the open_application action takes one".into());
            None
        }
        (None, _) => None,
    };
    if errors.is_empty() {
        Ok((button, command))
    } else {
        Err(errors)
    }
}

/// A profile ready to write: what goes to the mouse and to the PC-side
/// config files.
#[derive(Debug, Clone)]
pub struct DeviceProfile {
    pub settings: ProfileSettings,
    pub buttons: ProfileButtons,
    /// Open-application commands by button index (0-39).
    pub commands: Vec<(u8, String)>,
    pub name: Option<String>,
    /// The auto-switch applications, trimmed; `None` keeps the slot's.
    pub auto_switch_apps: Option<Vec<String>>,
}

impl DeviceProfile {
    /// The profile as a file again, every value in its normal spelling
    /// ("1000 Hz" becomes "1000hz", "Ctrl+C" becomes "ctrl+c"), for
    /// comparing with what a slot holds (`current`). Without a name or an
    /// auto-switch list of its own it keeps the slot's, as an import does.
    pub fn to_file(&self, current: &ProfileFile) -> ProfileFile {
        ProfileFile {
            auto_switch_apps: self
                .auto_switch_apps
                .clone()
                .or_else(|| current.auto_switch_apps.clone()),
            ..ProfileFile::new(
                self.name.clone().or_else(|| current.name.clone()),
                Settings::from_device(&self.settings),
                Buttons::from_device(&self.buttons, |i| {
                    self.commands
                        .iter()
                        .find(|(b, _)| usize::from(*b) == i)
                        .map(|(_, c)| c.clone())
                }),
            )
        }
    }
}

impl ProfileFile {
    /// A file describing one profile.
    pub fn new(name: Option<String>, settings: Settings, buttons: Buttons) -> Self {
        Self {
            format: FORMAT.to_string(),
            version: VERSION,
            name,
            settings,
            buttons,
            auto_switch_apps: None,
        }
    }

    /// The same file with the slot's auto-switch applications.
    pub fn with_auto_switch(mut self, apps: &[String]) -> Self {
        self.auto_switch_apps = Some(apps.to_vec());
        self
    }

    /// Parse a file. Syntax errors, unknown fields and a wrong format or
    /// version are reported here; the values are checked by
    /// [`ProfileFile::to_device`].
    pub fn from_json(text: &str) -> Result<Self, String> {
        // Check the header first, so an unrelated JSON file gets a clear
        // message instead of a list of missing fields.
        let header: serde_json::Value =
            serde_json::from_str(text).map_err(|e| format!("not valid JSON: {e}"))?;
        if header.get("format").and_then(|f| f.as_str()) != Some(FORMAT) {
            return Err(format!(
                "not a NewNyth profile file (\"format\" is not \"{FORMAT}\")"
            ));
        }
        match header.get("version").and_then(|v| v.as_u64()) {
            Some(v) if v == u64::from(VERSION) => {}
            Some(v) => {
                return Err(format!(
                    "profile file version {v} is newer than this program reads ({VERSION}); \
                     update NewNyth"
                ));
            }
            None => return Err("profile file has no \"version\"".into()),
        }
        serde_json::from_value(header).map_err(|e| format!("invalid profile file: {e}"))
    }

    /// The file as pretty-printed JSON, ending in a newline.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).expect("plain data always serialises");
        text.push('\n');
        text
    }

    /// Check every value and build what to write, or list every problem.
    pub fn to_device(&self) -> Result<DeviceProfile, Vec<String>> {
        let settings = self.settings.to_device();
        let buttons = self.buttons.to_device();
        let apps = match &self.auto_switch_apps {
            Some(apps) => check_apps(apps).map(Some),
            None => Ok(None),
        };
        match (settings, buttons, apps) {
            (Ok(settings), Ok((buttons, commands)), Ok(auto_switch_apps)) => Ok(DeviceProfile {
                settings,
                buttons,
                commands,
                name: self
                    .name
                    .as_deref()
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(str::to_string),
                auto_switch_apps,
            }),
            (s, b, a) => Err(s
                .err()
                .unwrap_or_default()
                .into_iter()
                .chain(b.err().unwrap_or_default())
                .chain(a.err().unwrap_or_default())
                .collect()),
        }
    }
}

/// Check an auto-switch list: no blank entries, no application twice
/// (letter case aside, as the daemon matches), and no more than a
/// profile can hold. Returns the entries trimmed.
fn check_apps(apps: &[String]) -> Result<Vec<String>, Vec<String>> {
    let max = crate::config::MAX_APPS_PER_PROFILE;
    let mut problems = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for (i, app) in apps.iter().enumerate() {
        let app = app.trim();
        if app.is_empty() {
            problems.push(format!(
                "auto_switch_apps[{}]: empty application name",
                i + 1
            ));
        } else if !seen.insert(app.to_lowercase()) {
            problems.push(format!(
                "auto_switch_apps[{}]: \"{app}\" is listed twice",
                i + 1
            ));
        } else {
            out.push(app.to_string());
        }
    }
    if apps.len() > max {
        problems.push(format!(
            "auto_switch_apps: {} applications, but a profile holds at most {max}",
            apps.len()
        ));
    }
    if problems.is_empty() {
        Ok(out)
    } else {
        Err(problems)
    }
}

// ─── Reading and writing a profile slot ─────────────────────────────

impl<T: roccat_nyth_hid::transport::Transport> crate::NythDevice<T> {
    /// Profile slot `index` (0-4) as a file. `command` gives the saved
    /// open-application command for a button index (0-39).
    pub fn export_profile(
        &self,
        index: u8,
        command: impl Fn(usize) -> Option<String>,
        name: Option<String>,
    ) -> crate::Result<ProfileFile> {
        let settings = self.read_profile_settings(index)?;
        let buttons = self.read_profile_buttons(index)?;
        Ok(ProfileFile::new(
            name,
            Settings::from_device(&settings),
            Buttons::from_device(&buttons, command),
        ))
    }

    /// Write checked settings and/or buttons to slot `index` (0-4). When
    /// it is the active profile, it is selected again afterwards so the
    /// mouse uses the new values at once (as the GUI does).
    pub fn write_profile(
        &self,
        index: u8,
        settings: Option<ProfileSettings>,
        buttons: Option<ProfileButtons>,
    ) -> crate::Result<()> {
        if let Some(mut s) = settings {
            self.write_profile_settings(index, &mut s)?;
        }
        if let Some(mut b) = buttons {
            self.write_profile_buttons(index, &mut b)?;
        }
        if self.read_active_profile()? == index {
            self.write_active_profile(index)?;
        }
        Ok(())
    }
}

/// Make slot `index`'s open-application commands exactly `commands`
/// (button index, command), and set its name when `name` is given.
/// Returns whether anything changed.
pub fn apply_pc_side(
    openers: &mut crate::config::OpenersConfig,
    names: &mut crate::config::ProfileNames,
    index: u8,
    commands: &[(u8, String)],
    name: Option<&str>,
) -> bool {
    let before = (
        openers.profiles.get(&index.to_string()).cloned(),
        names.get(index).map(str::to_string),
    );
    openers.profiles.remove(&index.to_string());
    for (button, command) in commands {
        openers.set(index, *button, command);
    }
    if openers
        .profiles
        .get(&index.to_string())
        .is_some_and(|m| m.is_empty())
    {
        openers.profiles.remove(&index.to_string());
    }
    if let Some(name) = name {
        names.set(index, name);
    }
    let after = (
        openers.profiles.get(&index.to_string()).cloned(),
        names.get(index).map(str::to_string),
    );
    before != after
}

/// Make `apps` slot `index`'s auto-switch list. An application switches
/// to one profile only, so any of them listed under another slot are
/// taken from it ([`auto_switch_moves`] names those beforehand).
/// Returns whether anything changed.
pub fn apply_auto_switch(
    config: &mut crate::config::AutoSwitchConfig,
    index: u8,
    apps: &[String],
) -> bool {
    let before = config.profiles.clone();
    let wanted: std::collections::HashSet<String> = apps.iter().map(|a| a.to_lowercase()).collect();
    for list in config.profiles.values_mut() {
        list.retain(|a| !wanted.contains(&a.to_lowercase()));
    }
    *config.apps_for_profile_mut(index) = apps.to_vec();
    config.profiles.retain(|_, list| !list.is_empty());
    let tidy = |m: &std::collections::HashMap<String, Vec<String>>| {
        m.iter()
            .filter(|(_, l)| !l.is_empty())
            .map(|(k, l)| (k.clone(), l.clone()))
            .collect::<std::collections::HashMap<_, _>>()
    };
    tidy(&before) != tidy(&config.profiles)
}

/// The applications in `apps` that another slot lists now, with that
/// slot (0-4): importing takes them from it.
pub fn auto_switch_moves(
    config: &crate::config::AutoSwitchConfig,
    index: u8,
    apps: &[String],
) -> Vec<(String, u8)> {
    apps.iter()
        .filter_map(|app| config.app_owner_other(app, index).map(|o| (app.clone(), o)))
        .collect()
}

/// Every leaf of a JSON value as `path: value`, for listing changes. A
/// list of strings (the auto-switch applications) is one leaf, compared
/// as a whole.
fn leaves(value: &serde_json::Value, path: String, out: &mut Vec<(String, String)>) {
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let p = if path.is_empty() {
                    k.clone()
                } else {
                    format!("{path}.{k}")
                };
                leaves(v, p, out);
            }
        }
        serde_json::Value::Array(items) if items.iter().all(|v| v.is_string()) => {
            out.push((path, value.to_string()));
        }
        serde_json::Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                leaves(v, format!("{path}[{}]", i + 1), out);
            }
        }
        other => out.push((path, other.to_string())),
    }
}

/// One difference between two values: the field's path (`.`-separated,
/// list positions 1-based as `[n]`) and its JSON text on each side
/// (`None` where the field is absent).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub path: String,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Every field that differs between two serialisable values, in field
/// order.
pub fn change_list<V: Serialize>(old: &V, new: &V) -> Vec<Change> {
    let flat = |v: &V| {
        let mut out = Vec::new();
        leaves(
            &serde_json::to_value(v).expect("plain data always serialises"),
            String::new(),
            &mut out,
        );
        out
    };
    let (old, new) = (flat(old), flat(new));
    let find = |list: &[(String, String)], path: &str| {
        list.iter().find(|(p, _)| p == path).map(|(_, v)| v.clone())
    };
    let mut seen = std::collections::HashSet::new();
    old.iter()
        .chain(new.iter())
        .map(|(p, _)| p)
        .filter(|p| seen.insert(p.as_str()))
        .filter_map(|p| {
            let (a, b) = (find(&old, p), find(&new, p));
            (a != b).then(|| Change {
                path: p.clone(),
                old: a,
                new: b,
            })
        })
        .collect()
}

/// The differences as text, one line each: `path: old -> new` (a
/// missing side shows as `none`).
pub fn changes<V: Serialize>(old: &V, new: &V) -> Vec<String> {
    change_list(old, new)
        .into_iter()
        .map(|c| {
            format!(
                "{}: {} -> {}",
                c.path,
                c.old.as_deref().unwrap_or("none"),
                c.new.as_deref().unwrap_or("none")
            )
        })
        .collect()
}

#[cfg(test)]
mod tests;
