use std::io::{Read, Write};
use std::process;

use clap::{Args, Parser, Subcommand, ValueEnum};

use roccat_nyth_hid::display;
use roccat_nyth_hid::protocol::*;
use roccat_nyth_profile::NythDevice;
use roccat_nyth_profile::config::{AppSettings, AutoSwitchConfig, OpenersConfig, ProfileNames};
use roccat_nyth_profile::config_backup::ConfigBackup;
use roccat_nyth_profile::profile_file::{
    self, ACTIONS, BUTTON_NAMES, ButtonAction, Buttons, ProfileFile, Settings,
};

type CmdResult = Result<(), Box<dyn std::error::Error>>;

/// NewNyth CLI: control tool for the Roccat Nyth mouse.
///
/// Reads and writes profiles, CPI levels, button mappings, lighting,
/// firmware version and device state. Run with no subcommand to see a
/// full device status overview.
#[derive(Parser)]
#[command(
    name = "nythctl",
    version = roccat_nyth_profile::version_with_commit(),
    about,
    long_about = None
)]
struct Cli {
    /// Enable verbose debug logging (set RUST_LOG=trace for maximum detail).
    #[arg(short, long, global = true)]
    verbose: bool,

    /// Print the read commands' output as JSON, for scripts.
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Show full device status overview (default if no command given).
    Status,

    /// Show or change the active profile.
    Profile {
        #[command(subcommand)]
        action: Option<ProfileAction>,
    },

    /// Show profile settings (CPI, sensitivity, polling rate, lighting),
    /// or change them with `settings set`.
    #[command(args_conflicts_with_subcommands = true)]
    Settings {
        /// Profile number (1–5). Defaults to the active profile.
        #[arg(short, long)]
        profile: Option<u8>,

        #[command(subcommand)]
        action: Option<SettingsAction>,
    },

    /// Show button mappings for a profile, or change one with
    /// `buttons set`.
    #[command(args_conflicts_with_subcommands = true)]
    Buttons {
        /// Profile number (1–5). Defaults to the active profile.
        #[arg(short, long)]
        profile: Option<u8>,

        /// Also show the EasyShift layer mappings.
        #[arg(short, long)]
        easyshift: bool,

        #[command(subcommand)]
        action: Option<ButtonsAction>,
    },

    /// Save a profile (settings, buttons, name) to a file.
    Export {
        /// Profile number (1–5). Defaults to the active profile.
        #[arg(short, long)]
        profile: Option<u8>,

        /// File to write; standard output when left out or `-`.
        file: Option<String>,

        /// Replace the file if it already exists.
        #[arg(short, long)]
        force: bool,
    },

    /// Write a profile file to a profile slot.
    Import {
        /// Profile number (1–5) to overwrite.
        #[arg(short, long)]
        profile: u8,

        /// Profile file to read; `-` reads standard input.
        file: String,

        /// Show what would change without writing anything.
        #[arg(long)]
        dry_run: bool,
    },

    /// Save the whole setup (all five profiles with their names, commands
    /// and auto-switch applications, and the auto-switch and notification
    /// settings) to one file, as the GUI's Export config does.
    Backup {
        /// File to write; standard output when left out or `-`.
        file: Option<String>,

        /// Replace the file if it already exists.
        #[arg(short, long)]
        force: bool,
    },

    /// Put a config backup back exactly, as the GUI's Import config does.
    Restore {
        /// Backup file to read; `-` reads standard input.
        file: String,

        /// Show what would change without writing anything.
        #[arg(long)]
        dry_run: bool,
    },

    /// Show firmware version.
    Firmware,

    /// Enable or disable driver-managed mode.
    Driver {
        #[command(subcommand)]
        action: DriverAction,
    },

    /// Reset the device to factory defaults.
    Reset {
        /// Skip the confirmation prompt.
        #[arg(short = 'y', long)]
        yes: bool,
    },

    /// List detected Nyth devices.
    Detect,
}

#[derive(Subcommand)]
enum ProfileAction {
    /// Show the currently active profile number.
    Get,
    /// Switch to a different profile.
    Set {
        /// Profile number (1–5).
        number: u8,
    },
}

#[derive(Subcommand)]
enum SettingsAction {
    /// Change one or more settings of a profile.
    Set(SettingsSet),
}

#[derive(Args)]
struct SettingsSet {
    /// Profile number (1–5). Defaults to the active profile.
    #[arg(short, long)]
    profile: Option<u8>,

    /// Set a CPI level's DPI (200–12000, steps of 10), e.g. `--cpi 2=1600`.
    /// Repeat for more levels.
    #[arg(long, value_name = "LEVEL=DPI", value_parser = parse_level_dpi)]
    cpi: Vec<(u8, u16)>,

    /// Let the CPI button cycle through this level (1–5). Repeatable.
    #[arg(long, value_name = "LEVEL")]
    enable_level: Vec<u8>,

    /// Skip this level when cycling CPI (1–5). Repeatable.
    #[arg(long, value_name = "LEVEL")]
    disable_level: Vec<u8>,

    /// The CPI level in use (1–5).
    #[arg(long, value_name = "LEVEL")]
    active_level: Option<u8>,

    /// Sensitivity for both axes, −5 to 5 (0 is neutral).
    #[arg(long, allow_negative_numbers = true, conflicts_with_all = ["sensitivity_x", "sensitivity_y"])]
    sensitivity: Option<i16>,

    /// X-axis sensitivity, −5 to 5; turns on separate axes.
    #[arg(long, allow_negative_numbers = true)]
    sensitivity_x: Option<i16>,

    /// Y-axis sensitivity, −5 to 5; turns on separate axes.
    #[arg(long, allow_negative_numbers = true)]
    sensitivity_y: Option<i16>,

    /// Polling rate: 125, 250, 500 or 1000 (Hz).
    #[arg(long, value_name = "HZ")]
    polling_rate: Option<String>,

    /// Turn both light zones on or off.
    #[arg(long)]
    lighting: Option<OnOff>,

    /// Light effect: off, fully_lit, blinking, breathing or heartbeat.
    #[arg(long)]
    effect: Option<String>,

    /// Speed of the blinking, breathing and heartbeat effects (1–3).
    #[arg(long)]
    effect_speed: Option<u8>,

    /// Colour effect: off, simultaneously, up or down.
    #[arg(long)]
    colour_effect: Option<String>,

    /// Custom colour for the logo light, e.g. `#ff8800`.
    #[arg(long, value_name = "#RRGGBB")]
    logo_colour: Option<String>,

    /// Custom colour for the bottom light, e.g. `#ff8800`.
    #[arg(long, value_name = "#RRGGBB")]
    bottom_colour: Option<String>,

    /// Show what would change without writing anything.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Clone, Copy, ValueEnum)]
enum OnOff {
    On,
    Off,
}

#[derive(Subcommand)]
enum ButtonsAction {
    /// Change what one button does.
    #[command(after_long_help = buttons_set_help())]
    Set(ButtonsSet),
}

#[derive(Args)]
struct ButtonsSet {
    /// Profile number (1–5). Defaults to the active profile.
    #[arg(short, long)]
    profile: Option<u8>,

    /// Change the button's EasyShift mapping instead.
    #[arg(short, long)]
    easyshift: bool,

    /// Button: left, right, middle, wheel_up, wheel_down, top, fin_left,
    /// fin_right or side_1 … side_12.
    button: String,

    /// Action name (listed below with --help).
    action: String,

    /// For `shortcut`: modifiers and one key, e.g. `ctrl+shift+a`.
    #[arg(long, value_name = "KEYS")]
    shortcut: Option<String>,

    /// For `open_application`: the command the daemon runs.
    #[arg(long)]
    command: Option<String>,

    /// Show what would change without writing anything.
    #[arg(long)]
    dry_run: bool,
}

#[derive(Subcommand)]
enum DriverAction {
    /// Enable driver mode (driver handles special events).
    On,
    /// Disable driver mode (device sends HID keycodes directly).
    Off,
}

/// Action and key names for `buttons set --help`.
fn buttons_set_help() -> String {
    let wrap = |words: Vec<&str>| {
        let mut lines = vec![String::from(" ")];
        for (i, w) in words.iter().enumerate() {
            let piece = if i + 1 < words.len() {
                format!(" {w},")
            } else {
                format!(" {w}")
            };
            let line = lines.last_mut().expect("never empty");
            if line.len() + piece.len() > 78 {
                lines.push(format!(" {piece}"));
            } else {
                line.push_str(&piece);
            }
        }
        lines.join("\n")
    };
    let actions = ACTIONS.iter().map(|(_, n)| *n).collect();
    let keys = roccat_nyth_hid::keys::KEYS
        .iter()
        .filter(|k| k.id != 0)
        .map(|k| k.name)
        .collect();
    format!(
        "Actions:\n{}\n\nShortcut modifiers: ctrl, shift, alt, super\nShortcut keys:\n{}\n\n\
         Examples:\n  nythctl buttons set side_1 shortcut --shortcut ctrl+c\n  \
         nythctl buttons set -p 2 side_3 open_application --command kate\n  \
         nythctl buttons set --easyshift wheel_up volume_up",
        wrap(actions),
        wrap(keys)
    )
}

fn parse_level_dpi(text: &str) -> Result<(u8, u16), String> {
    let (level, dpi) = text.split_once('=').ok_or("use LEVEL=DPI, e.g. 2=1600")?;
    let level = level.trim().parse().map_err(|_| "LEVEL must be 1–5")?;
    let dpi = dpi.trim().parse().map_err(|_| "DPI must be a number")?;
    Ok((level, dpi))
}

fn main() {
    let cli = Cli::parse();

    // Edition 2024 made `set_var` unsafe; env_logger applies the RUST_LOG
    // default itself, so no environment mutation is needed at startup.
    let default_filter = if cli.verbose { "trace" } else { "error" };
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_filter))
        .init();

    let json = cli.json;
    let result = match cli.command {
        None | Some(Command::Status) => cmd_status(json),
        Some(Command::Profile { action }) => cmd_profile(action, json),
        Some(Command::Settings {
            action: Some(SettingsAction::Set(set)),
            ..
        }) => cmd_settings_set(set),
        Some(Command::Settings { profile, .. }) => cmd_settings(profile, json),
        Some(Command::Buttons {
            action: Some(ButtonsAction::Set(set)),
            ..
        }) => cmd_buttons_set(set),
        Some(Command::Buttons {
            profile, easyshift, ..
        }) => cmd_buttons(profile, easyshift, json),
        Some(Command::Export {
            profile,
            file,
            force,
        }) => cmd_export(profile, file, force),
        Some(Command::Import {
            profile,
            file,
            dry_run,
        }) => cmd_import(profile, &file, dry_run),
        Some(Command::Backup { file, force }) => cmd_backup(file, force),
        Some(Command::Restore { file, dry_run }) => cmd_restore(&file, dry_run),
        Some(Command::Firmware) => cmd_firmware(json),
        Some(Command::Driver { action }) => cmd_driver(action),
        Some(Command::Reset { yes }) => cmd_reset(yes),
        Some(Command::Detect) => cmd_detect(json),
    };

    if let Err(e) = result {
        eprintln!("Error: {e}");
        process::exit(1);
    }
}

// ─── Helpers ────────────────────────────────────────────────────────

fn open_device() -> Result<NythDevice, roccat_nyth_profile::Error> {
    NythDevice::open_first()
}

/// A user-facing 1–5 profile number as a 0–4 index.
fn profile_index(number: u8) -> Result<u8, String> {
    if (1..=NYTH_PROFILE_NUM).contains(&number) {
        Ok(number - 1)
    } else {
        Err(format!("Profile number must be 1–5 (got {number})."))
    }
}

/// Resolve a user-facing 1–5 profile number to a 0–4 index.
/// If `user_num` is None, read the active profile from the device.
fn resolve_profile(
    nyth: &NythDevice,
    user_num: Option<u8>,
) -> Result<u8, Box<dyn std::error::Error>> {
    match user_num {
        Some(n) => Ok(profile_index(n)?),
        None => Ok(nyth.read_active_profile()?),
    }
}

fn print_json(value: &serde_json::Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(value).expect("plain data always serialises")
    );
}

fn format_light(light: &Light) -> String {
    format!("#{:02x}{:02x}{:02x}", light.red, light.green, light.blue)
}

/// Saved open-application command for (profile index, button index).
fn opener(openers: &OpenersConfig, profile: u8) -> impl Fn(usize) -> Option<String> + '_ {
    move |button| openers.get(profile, button as u8).map(str::to_string)
}

/// Report every problem found in a profile edit; nothing is written.
fn problems(list: Vec<String>) -> Box<dyn std::error::Error> {
    for p in &list {
        eprintln!("  {p}");
    }
    format!(
        "{} problem{} found; nothing was written.",
        list.len(),
        if list.len() == 1 { "" } else { "s" }
    )
    .into()
}

/// Print the change list of an edit; `None` when there is nothing to do.
fn report_changes(number: u8, lines: &[String], dry_run: bool) -> Option<()> {
    if lines.is_empty() {
        println!("Profile {number}: nothing to change.");
        return None;
    }
    let verb = if dry_run { "would change" } else { "changing" };
    println!("Profile {number}: {verb}:");
    for l in lines {
        println!("  {l}");
    }
    Some(())
}

/// Ask the daemon to reload the PC-side config files we just saved.
fn nudge_daemon() {
    if let Err(e) = roccat_nyth_profile::daemon_client::notify_config_changed() {
        log::info!("daemon not notified ({e}); it picks the change up from the file");
    }
}

// ─── Read commands ──────────────────────────────────────────────────

fn cmd_detect(json: bool) -> CmdResult {
    let devices = roccat_nyth_hid::device::scan_devices();
    if json {
        print_json(&serde_json::Value::Array(
            devices
                .iter()
                .map(|d| {
                    serde_json::json!({
                        "name": d.name,
                        "path": d.hidraw_path.display().to_string(),
                        "vendor_id": format!("{USB_VENDOR_ROCCAT:04x}"),
                        "product_id": format!("{:04x}", d.product_id),
                        "interface": d.interface_number,
                    })
                })
                .collect(),
        ));
        return Ok(());
    }
    if devices.is_empty() {
        println!("No Roccat Nyth devices found.");
        println!();
        println!("Troubleshooting:");
        println!("  1. Is the mouse plugged in?");
        println!("  2. Are the udev rules installed?");
        println!("     /usr/lib/udev/rules.d/70-roccat-nyth.rules should exist;");
        println!("     run ./install.sh from the source tree if it does not.");
        println!("     sudo udevadm control --reload-rules && sudo udevadm trigger");
        println!("  3. Is your user in the 'roccat' group?");
        println!("     sudo usermod -aG roccat $USER");
        println!("     (log out and back in after adding)");
    } else {
        for d in &devices {
            let iface = match d.interface_number {
                Some(0) => " [mouse]",
                Some(1) => " [keyboard]",
                Some(_) => "",
                None => " [interface unknown]",
            };
            println!(
                "  {} at {} (USB {:04x}:{:04x}){}",
                d.name,
                d.hidraw_path.display(),
                USB_VENDOR_ROCCAT,
                d.product_id,
                iface,
            );
        }
    }
    Ok(())
}

fn cmd_status(json: bool) -> CmdResult {
    let nyth = open_device()?;
    let info = nyth.info();

    let firmware = nyth.read_firmware_version()?;
    let active = nyth.read_active_profile()?;

    if json {
        let settings = Settings::from_device(&nyth.read_profile_settings(active)?);
        print_json(&serde_json::json!({
            "device": info.name,
            "path": info.hidraw_path.display().to_string(),
            "firmware": firmware,
            "active_profile": active + 1,
            "settings": settings,
        }));
        return Ok(());
    }

    println!("{}", info.name);
    println!("  Device:      {}", info.hidraw_path.display());
    println!("  Firmware:    {firmware}");
    println!("  Profile:     {} / {}", active + 1, NYTH_PROFILE_NUM);
    println!();

    // Show settings for the active profile.
    print_profile_settings(&nyth, active)?;

    Ok(())
}

fn cmd_profile(action: Option<ProfileAction>, json: bool) -> CmdResult {
    let nyth = open_device()?;

    match action {
        None | Some(ProfileAction::Get) => {
            let active = nyth.read_active_profile()?;
            if json {
                print_json(&serde_json::json!({ "active_profile": active + 1 }));
            } else {
                println!("{}", active + 1);
            }
        }
        Some(ProfileAction::Set { number }) => {
            let index = profile_index(number)?;
            if let Some(locked) = roccat_nyth_profile::config::ProfileLock::load().locked_profile
                && locked != index
            {
                return Err(format!(
                    "Profile {} is locked. Unlock it in NewNyth or NewNyth Mini first.",
                    locked + 1
                )
                .into());
            }
            nyth.write_active_profile(index)?;
            println!("Switched to profile {number}.");

            // Notify the daemon (if running) so it updates its state.
            roccat_nyth_profile::daemon_client::notify_profile_changed(number);
        }
    }

    Ok(())
}

fn cmd_settings(profile: Option<u8>, json: bool) -> CmdResult {
    let nyth = open_device()?;
    let index = resolve_profile(&nyth, profile)?;
    if json {
        let settings = Settings::from_device(&nyth.read_profile_settings(index)?);
        print_json(&serde_json::json!({ "profile": index + 1, "settings": settings }));
        return Ok(());
    }
    print_profile_settings(&nyth, index)?;
    Ok(())
}

fn print_profile_settings(nyth: &NythDevice, profile_index: u8) -> CmdResult {
    let settings = nyth.read_profile_settings(profile_index)?;

    println!("Profile {} settings:", profile_index + 1);

    // Polling rate
    let hz = display::polling_rate_hz(settings.polling_rate);
    println!("  Polling rate: {} Hz", hz);

    // CPI levels
    print!("  CPI levels:   ");
    for i in 0..NYTH_CPI_LEVELS_NUM {
        let cpi = settings.cpi_level(i);
        let enabled = settings.cpi_levels_enabled & (1 << i) != 0;
        let active = settings.cpi_active as usize == i;

        if i > 0 {
            print!(" / ");
        }

        if !enabled {
            print!("({cpi})");
        } else if active {
            print!("{cpi}*");
        } else {
            print!("{cpi}");
        }
    }
    println!();

    // Sensitivity
    println!(
        "  Sensitivity:  X={} Y={}{}",
        settings.sensitivity_x,
        settings.sensitivity_y,
        if settings.advanced_sensitivity != 0 {
            " (independent)"
        } else {
            ""
        }
    );

    // Lighting
    let lights_on = (settings.lights_enabled & 0x03) == 3;
    if !lights_on {
        println!("  Lighting:     Off");
    } else {
        println!(
            "  Light effect: {} (speed {})",
            display::light_effect_name(settings.light_effect),
            settings.effect_speed
        );
        println!(
            "  Colour effect: {}",
            display::color_effect_name(settings.color_effect)
        );
        for (i, light) in settings.lights.iter().enumerate() {
            let zone = match i {
                0 => "Logo",
                1 => "Bottom",
                _ => "Unknown",
            };
            let custom = settings.lights_enabled & (1 << (4 + i)) != 0;
            println!(
                "  {zone:>11}:  {}{}",
                format_light(light),
                if custom { "" } else { " (profile colour)" }
            );
        }
    }

    Ok(())
}

fn cmd_buttons(profile: Option<u8>, show_easyshift: bool, json: bool) -> CmdResult {
    let nyth = open_device()?;
    let index = resolve_profile(&nyth, profile)?;
    let buttons = nyth.read_profile_buttons(index)?;

    if json {
        let openers = OpenersConfig::load();
        let doc = Buttons::from_device(&buttons, opener(&openers, index));
        print_json(&serde_json::json!({ "profile": index + 1, "buttons": doc }));
        return Ok(());
    }

    println!("Profile {} button mappings:", index + 1);
    println!();

    // Normal layer (first 20 buttons)
    let limit = if show_easyshift {
        NYTH_PROFILE_BUTTON_NUM
    } else {
        NYTH_PHYSICAL_BUTTON_NUM
    };

    let mut printed_shift_header = false;

    for (i, btn) in buttons.buttons.iter().enumerate().take(limit) {
        if i == NYTH_PHYSICAL_BUTTON_NUM && !printed_shift_header {
            println!();
            println!("EasyShift layer:");
            println!();
            printed_shift_header = true;
        }

        let name = display::BUTTON_NAMES[i];
        let action = display::button_type_name(btn.button_type);

        let detail = match btn.button_type {
            0x05 => {
                // Shortcut: show modifier + key
                let mods = display::modifier_string(btn.modifier);
                format!(
                    "{action} ({mods}+{})",
                    roccat_nyth_hid::keys::label(btn.key)
                )
            }
            _ if btn.modifier != 0 || btn.key != 0 => {
                format!("{action} [0x{:02x}, 0x{:02x}]", btn.modifier, btn.key)
            }
            _ => action.to_string(),
        };

        println!("  {name:<16} {detail}");
    }

    Ok(())
}

fn cmd_firmware(json: bool) -> CmdResult {
    let nyth = open_device()?;
    let version = nyth.read_firmware_version()?;
    if json {
        print_json(&serde_json::json!({ "firmware": version }));
    } else {
        println!("{version}");
    }
    Ok(())
}

// ─── Write commands ─────────────────────────────────────────────────

/// `old` with the options of `settings set` applied, or every problem
/// with the options themselves. The values are checked afterwards by
/// [`Settings::to_device`].
fn apply_settings_edit(old: &Settings, set: &SettingsSet) -> Result<Settings, Vec<String>> {
    let mut new = old.clone();
    let mut errors = Vec::new();
    let mut level = |n: u8, what: &str| {
        if (1..=NYTH_CPI_LEVELS_NUM as u8).contains(&n) {
            Some(usize::from(n - 1))
        } else {
            errors.push(format!("{what}: level {n} is not 1–5"));
            None
        }
    };
    for (n, dpi) in &set.cpi {
        if let Some(i) = level(*n, "--cpi") {
            new.cpi.levels[i].value = *dpi;
        }
    }
    for n in &set.enable_level {
        if let Some(i) = level(*n, "--enable-level") {
            new.cpi.levels[i].enabled = true;
        }
    }
    for n in &set.disable_level {
        if let Some(i) = level(*n, "--disable-level") {
            new.cpi.levels[i].enabled = false;
        }
    }
    if let Some(n) = set.active_level {
        new.cpi.active_level = n;
    }
    if let Some(v) = set.sensitivity {
        new.sensitivity.x = v;
        new.sensitivity.y = v;
        new.sensitivity.separate_axes = false;
    }
    if set.sensitivity_x.is_some() || set.sensitivity_y.is_some() {
        new.sensitivity.separate_axes = true;
        if let Some(v) = set.sensitivity_x {
            new.sensitivity.x = v;
        }
        if let Some(v) = set.sensitivity_y {
            new.sensitivity.y = v;
        }
    }
    if let Some(rate) = set.polling_rate.clone() {
        new.polling_rate = rate;
    }
    if let Some(onoff) = set.lighting {
        let on = matches!(onoff, OnOff::On);
        new.lighting.logo.on = on;
        new.lighting.bottom.on = on;
    }
    if let Some(e) = set.effect.clone() {
        new.lighting.effect = e;
    }
    if let Some(s) = set.effect_speed {
        new.lighting.effect_speed = s;
    }
    if let Some(e) = set.colour_effect.clone() {
        new.lighting.colour_effect = e;
    }
    if let Some(c) = set.logo_colour.clone() {
        new.lighting.logo.colour = c;
        new.lighting.logo.custom_colour = true;
    }
    if let Some(c) = set.bottom_colour.clone() {
        new.lighting.bottom.colour = c;
        new.lighting.bottom.custom_colour = true;
    }

    if errors.is_empty() {
        Ok(new)
    } else {
        Err(errors)
    }
}

fn cmd_settings_set(set: SettingsSet) -> CmdResult {
    let nyth = open_device()?;
    let index = resolve_profile(&nyth, set.profile)?;
    let old = Settings::from_device(&nyth.read_profile_settings(index)?);
    let new = apply_settings_edit(&old, &set).map_err(problems)?;
    let device = new.to_device().map_err(problems)?;
    // Compare the normalised values ("1000" and "1000hz" are the same).
    let lines = profile_file::changes(&old, &Settings::from_device(&device));
    if report_changes(index + 1, &lines, set.dry_run).is_none() || set.dry_run {
        return Ok(());
    }
    nyth.write_profile(index, Some(device), None)?;
    println!("Done.");
    Ok(())
}

/// `side 1`, `Side-1` and `side_1` all name the same button.
fn button_position(name: &str) -> Result<usize, String> {
    let wanted = name.trim().to_ascii_lowercase().replace([' ', '-'], "_");
    BUTTON_NAMES
        .iter()
        .position(|n| *n == wanted)
        .ok_or_else(|| {
            format!(
                "unknown button \"{name}\" (use {})",
                BUTTON_NAMES.join(", ")
            )
        })
}

fn cmd_buttons_set(set: ButtonsSet) -> CmdResult {
    let position = button_position(&set.button)?;
    let nyth = open_device()?;
    let index = resolve_profile(&nyth, set.profile)?;
    let mut openers = OpenersConfig::load();
    let old = Buttons::from_device(&nyth.read_profile_buttons(index)?, opener(&openers, index));

    let mut new = old.clone();
    let layer = if set.easyshift {
        &mut new.easyshift
    } else {
        &mut new.standard
    };
    *layer.get_mut(position).expect("position checked") = ButtonAction {
        action: set.action,
        shortcut: set.shortcut,
        command: set.command,
        data: None,
    };

    let (buttons, commands) = new.to_device().map_err(problems)?;
    let lines = profile_file::changes(&old, &new);
    if report_changes(index + 1, &lines, set.dry_run).is_none() || set.dry_run {
        return Ok(());
    }
    nyth.write_profile(index, None, Some(buttons))?;
    let mut names = ProfileNames::load();
    if profile_file::apply_pc_side(&mut openers, &mut names, index, &commands, None) {
        openers.save()?;
        nudge_daemon();
    }
    println!("Done.");
    Ok(())
}

fn cmd_export(profile: Option<u8>, file: Option<String>, force: bool) -> CmdResult {
    let nyth = open_device()?;
    let index = resolve_profile(&nyth, profile)?;
    let openers = OpenersConfig::load();
    let names = ProfileNames::load();
    let autoswitch = AutoSwitchConfig::load();
    let doc = nyth
        .export_profile(
            index,
            opener(&openers, index),
            names.get(index).map(str::to_string),
        )?
        .with_auto_switch(autoswitch.apps_for_profile(index));
    let text = doc.to_json();
    match file.as_deref() {
        None | Some("-") => {
            std::io::stdout().write_all(text.as_bytes())?;
        }
        Some(path) => {
            if !force && std::path::Path::new(path).exists() {
                return Err(format!("{path} already exists (use --force to replace it)").into());
            }
            std::fs::write(path, text)?;
            eprintln!("Profile {} saved to {path}.", index + 1);
        }
    }
    Ok(())
}

fn cmd_import(number: u8, file: &str, dry_run: bool) -> CmdResult {
    let index = profile_index(number)?;
    let text = if file == "-" {
        let mut t = String::new();
        std::io::stdin().read_to_string(&mut t)?;
        t
    } else {
        std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?
    };
    let doc = ProfileFile::from_json(&text)?;
    let device = doc.to_device().map_err(problems)?;

    let nyth = open_device()?;
    let mut openers = OpenersConfig::load();
    let mut names = ProfileNames::load();
    let mut autoswitch = AutoSwitchConfig::load();
    let current = nyth
        .export_profile(
            index,
            opener(&openers, index),
            names.get(index).map(str::to_string),
        )?
        .with_auto_switch(autoswitch.apps_for_profile(index));
    // Compare normalised values, so only real changes are listed.
    let incoming = device.to_file(&current);
    let mut lines = profile_file::changes(&current, &incoming);
    if let Some(apps) = &device.auto_switch_apps {
        lines.extend(
            profile_file::auto_switch_moves(&autoswitch, index, apps)
                .into_iter()
                .map(|(app, from)| {
                    format!(
                        "auto_switch_apps: \"{app}\" is taken from profile {}",
                        from + 1
                    )
                }),
        );
    }
    if report_changes(number, &lines, dry_run).is_none() || dry_run {
        return Ok(());
    }

    nyth.write_profile(index, Some(device.settings), Some(device.buttons))?;
    let mut pc_changed = false;
    if profile_file::apply_pc_side(
        &mut openers,
        &mut names,
        index,
        &device.commands,
        device.name.as_deref(),
    ) {
        openers.save()?;
        names.save()?;
        pc_changed = true;
    }
    if let Some(apps) = &device.auto_switch_apps
        && profile_file::apply_auto_switch(&mut autoswitch, index, apps)
    {
        autoswitch.save()?;
        pc_changed = true;
    }
    if pc_changed {
        nudge_daemon();
    }
    println!("Done.");
    Ok(())
}

/// Read a whole input file, or standard input for `-`.
fn read_input(file: &str) -> Result<String, Box<dyn std::error::Error>> {
    if file == "-" {
        let mut t = String::new();
        std::io::stdin().read_to_string(&mut t)?;
        Ok(t)
    } else {
        Ok(std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}"))?)
    }
}

/// Write `text` to `file` (standard output for none or `-`), refusing to
/// replace an existing file without `force`.
fn write_output(
    file: Option<&str>,
    text: &str,
    force: bool,
) -> Result<bool, Box<dyn std::error::Error>> {
    match file {
        None | Some("-") => {
            std::io::stdout().write_all(text.as_bytes())?;
            Ok(false)
        }
        Some(path) => {
            if !force && std::path::Path::new(path).exists() {
                return Err(format!("{path} already exists (use --force to replace it)").into());
            }
            std::fs::write(path, text)?;
            Ok(true)
        }
    }
}

/// The current setup as a backup: every profile from the mouse plus the
/// saved config files.
fn current_backup(
    nyth: &NythDevice,
    openers: &OpenersConfig,
    names: &ProfileNames,
    autoswitch: &AutoSwitchConfig,
    app_settings: &AppSettings,
) -> Result<ConfigBackup, Box<dyn std::error::Error>> {
    let profiles = (0..NYTH_PROFILE_NUM)
        .map(|i| {
            Ok(nyth
                .export_profile(i, opener(openers, i), names.get(i).map(str::to_string))?
                .with_auto_switch(autoswitch.apps_for_profile(i)))
        })
        .collect::<Result<Vec<_>, roccat_nyth_profile::Error>>()?;
    Ok(ConfigBackup::new(
        Some(format!(
            "NewNyth {}",
            roccat_nyth_profile::version_with_commit()
        )),
        profiles,
        autoswitch,
        app_settings,
    ))
}

fn cmd_backup(file: Option<String>, force: bool) -> CmdResult {
    let nyth = open_device()?;
    let backup = current_backup(
        &nyth,
        &OpenersConfig::load(),
        &ProfileNames::load(),
        &AutoSwitchConfig::load(),
        &AppSettings::load(),
    )?;
    if write_output(file.as_deref(), &backup.to_json(), force)? {
        eprintln!("Config saved to {}.", file.unwrap_or_default());
    }
    Ok(())
}

fn cmd_restore(file: &str, dry_run: bool) -> CmdResult {
    let restore = ConfigBackup::from_json(&read_input(file)?)?
        .to_restore()
        .map_err(problems)?;

    let nyth = open_device()?;
    let mut openers = OpenersConfig::load();
    let mut names = ProfileNames::load();
    let mut autoswitch = AutoSwitchConfig::load();
    let mut app_settings = AppSettings::load();
    let mut current = current_backup(&nyth, &openers, &names, &autoswitch, &app_settings)?;
    current.created_with = None;
    // Compare normalised values, so only real changes are listed.
    let lines = profile_file::changes(&current, &restore.to_backup());
    if lines.is_empty() {
        println!("Nothing to change: the setup already matches the backup.");
        return Ok(());
    }
    println!("{}:", if dry_run { "Would change" } else { "Changing" });
    for l in &lines {
        println!("  {l}");
    }
    if dry_run {
        return Ok(());
    }

    restore.apply_pc_side(&mut openers, &mut names, &mut autoswitch, &mut app_settings);
    openers.save()?;
    names.save()?;
    autoswitch.save()?;
    app_settings.save()?;
    nudge_daemon();
    nyth.write_all_profiles(&restore.device_profiles())?;
    println!("Done.");
    Ok(())
}

fn cmd_driver(action: DriverAction) -> CmdResult {
    let nyth = open_device()?;

    match action {
        DriverAction::On => {
            nyth.enable_driver_mode()?;
            println!("Driver mode enabled.");
        }
        DriverAction::Off => {
            nyth.disable_driver_mode()?;
            println!("Driver mode disabled.");
        }
    }

    Ok(())
}

fn cmd_reset(skip_confirm: bool) -> CmdResult {
    if !skip_confirm {
        eprint!("This will reset the Nyth to factory defaults. Continue? [y/N] ");
        let mut input = String::new();
        std::io::stdin().read_line(&mut input).ok();
        if !input.trim().eq_ignore_ascii_case("y") {
            println!("Cancelled.");
            return Ok(());
        }
    }

    let nyth = open_device()?;
    nyth.reset_to_defaults()?;
    println!("Device reset to factory defaults.");

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn old_command_lines_still_parse() {
        for line in [
            "nythctl",
            "nythctl settings -p 2",
            "nythctl buttons -e",
            "nythctl buttons -p 3 --easyshift",
            "nythctl profile set 3",
            "nythctl driver on",
            "nythctl reset -y",
        ] {
            Cli::try_parse_from(line.split(' ')).unwrap_or_else(|e| panic!("{line}: {e}"));
        }
    }

    #[test]
    fn new_command_lines_parse() {
        let parse = |line: &str| {
            Cli::try_parse_from(line.split(' ')).unwrap_or_else(|e| panic!("{line}: {e}"))
        };
        parse("nythctl settings --json");
        parse("nythctl --json status");
        parse("nythctl settings set -p 2 --cpi 2=1600 --cpi 3=3200 --sensitivity -3");
        parse("nythctl settings set --sensitivity-x -2 --sensitivity-y 4 --dry-run");
        parse("nythctl settings set --lighting off --logo-colour #ff8800");
        parse("nythctl buttons set side_1 shortcut --shortcut ctrl+c");
        parse("nythctl buttons set -e -p 2 wheel_up volume_up --dry-run");
        parse("nythctl export -p 2 gaming.json --force");
        parse("nythctl import -p 4 gaming.json --dry-run");
        // --sensitivity and the per-axis options exclude each other.
        assert!(
            Cli::try_parse_from(
                "nythctl settings set --sensitivity 1 --sensitivity-x 2".split(' ')
            )
            .is_err()
        );
        // Import needs an explicit target slot.
        assert!(Cli::try_parse_from("nythctl import gaming.json".split(' ')).is_err());
    }

    #[test]
    fn level_dpi_and_button_names_parse_leniently() {
        assert_eq!(parse_level_dpi("2=1600"), Ok((2, 1600)));
        assert_eq!(parse_level_dpi(" 5 = 12000 "), Ok((5, 12000)));
        assert!(parse_level_dpi("1600").is_err());
        assert_eq!(button_position("side_1"), Ok(8));
        assert_eq!(button_position("Side 12"), Ok(19));
        assert_eq!(button_position("wheel-up"), Ok(3));
        assert!(button_position("thumb").is_err());
    }

    /// The `settings set` options of a command line.
    fn settings_set(line: &str) -> SettingsSet {
        match Cli::try_parse_from(line.split(' ')).unwrap().command {
            Some(Command::Settings {
                action: Some(SettingsAction::Set(set)),
                ..
            }) => set,
            _ => panic!("not settings set: {line}"),
        }
    }

    fn defaults() -> Settings {
        Settings::from_device(&bytemuck::pod_read_unaligned(
            &ProfileSettings::DEFAULT_BYTES,
        ))
    }

    #[test]
    fn settings_edit_changes_only_what_was_asked() {
        let old = defaults();
        let new = apply_settings_edit(
            &old,
            &settings_set(
                "nythctl settings set --cpi 2=1800 --disable-level 5 --active-level 2 \
                 --sensitivity -3 --polling-rate 1000 --logo-colour #ff8800",
            ),
        )
        .unwrap();
        assert_eq!(
            profile_file::changes(&old, &Settings::from_device(&new.to_device().unwrap())),
            vec![
                "cpi.levels[2].value: 1600 -> 1800",
                "cpi.levels[5].enabled: true -> false",
                "cpi.active_level: 1 -> 2",
                "sensitivity.x: 0 -> -3",
                "sensitivity.y: 0 -> -3",
                "polling_rate: \"500hz\" -> \"1000hz\"",
                "lighting.logo.custom_colour: false -> true",
                "lighting.logo.colour: \"#0064fa\" -> \"#ff8800\"",
            ]
        );
    }

    #[test]
    fn per_axis_sensitivity_turns_on_separate_axes() {
        let new = apply_settings_edit(
            &defaults(),
            &settings_set("nythctl settings set --sensitivity-y 4"),
        )
        .unwrap();
        assert_eq!(
            (
                new.sensitivity.x,
                new.sensitivity.y,
                new.sensitivity.separate_axes
            ),
            (0, 4, true)
        );
    }

    #[test]
    fn bad_options_are_all_reported() {
        let errors = apply_settings_edit(
            &defaults(),
            &settings_set("nythctl settings set --cpi 7=800 --enable-level 0"),
        )
        .unwrap_err();
        assert_eq!(
            errors,
            vec![
                "--cpi: level 7 is not 1–5",
                "--enable-level: level 0 is not 1–5"
            ]
        );
        // Values out of range are caught by the format's own check.
        let new = apply_settings_edit(
            &defaults(),
            &settings_set("nythctl settings set --cpi 1=150 --effect-speed 9"),
        )
        .unwrap();
        assert_eq!(new.to_device().unwrap_err().len(), 2);
    }

    #[test]
    fn help_lists_every_action_and_key() {
        let help = buttons_set_help();
        for (_, name) in ACTIONS {
            assert!(help.contains(name), "{name}");
        }
        assert!(help.contains("numpad_plus") && help.contains("f24"));
        assert!(
            help.lines()
                .all(|l| l.chars().count() <= 80 && !l.ends_with(' '))
        );
    }
}
