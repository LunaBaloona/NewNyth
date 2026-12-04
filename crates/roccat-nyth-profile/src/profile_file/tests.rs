use super::*;

fn default_settings() -> ProfileSettings {
    bytemuck::pod_read_unaligned(&ProfileSettings::DEFAULT_BYTES)
}

fn finalised(mut s: ProfileSettings) -> Vec<u8> {
    s.finalize(0);
    bytemuck::bytes_of(&s).to_vec()
}

/// A small deterministic generator, so "random" cases repeat exactly.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Settings with every field set to a random value the format can hold.
fn random_settings(r: &mut Lcg) -> ProfileSettings {
    let mut s = default_settings();
    for i in 0..NYTH_CPI_LEVELS_NUM {
        s.set_cpi_level(i, NYTH_CPI_MIN + NYTH_CPI_STEP * r.below(1181) as u16);
    }
    s.cpi_levels_enabled = r.below(32) as u8;
    s.cpi_active = r.below(5) as u8;
    s.sensitivity_x = 1 + r.below(11) as u8;
    s.sensitivity_y = 1 + r.below(11) as u8;
    s.advanced_sensitivity = r.below(2) as u8;
    s.polling_rate = 1 + r.below(4) as u8;
    s.light_effect = r.below(5) as u8;
    s.effect_speed = 1 + r.below(3) as u8;
    s.color_effect = r.below(4) as u8;
    s.lights_enabled = [0x00, 0x01, 0x02, 0x03][r.below(4) as usize]
        | [0x00, 0x10, 0x20, 0x30][r.below(4) as usize];
    for l in &mut s.lights {
        *l = Light {
            index: r.below(256) as u8,
            red: r.below(256) as u8,
            green: r.below(256) as u8,
            blue: r.below(256) as u8,
        };
    }
    s
}

fn random_buttons(r: &mut Lcg) -> ProfileButtons {
    let mut b: ProfileButtons = bytemuck::Zeroable::zeroed();
    for button in &mut b.buttons {
        // Mostly named actions, sometimes a byte with no name.
        let button_type = if r.below(10) == 0 {
            0xe0 + r.below(16) as u8
        } else {
            ACTIONS[r.below(ACTIONS.len() as u64) as usize].0
        };
        *button = match button_type {
            SHORTCUT => Button {
                button_type,
                modifier: r.below(32) as u8,
                key: keys::KEYS[r.below(keys::KEYS.len() as u64) as usize].id,
            },
            // Extra bytes on other actions survive too.
            _ if r.below(4) == 0 => Button {
                button_type,
                modifier: r.below(256) as u8,
                key: r.below(256) as u8,
            },
            _ => Button {
                button_type,
                modifier: 0,
                key: 0,
            },
        };
    }
    b
}

#[test]
fn default_settings_round_trip_to_the_same_bytes() {
    let s = default_settings();
    let back = Settings::from_device(&s).to_device().unwrap();
    assert_eq!(finalised(back), finalised(s));
}

#[test]
fn random_settings_round_trip_to_the_same_bytes() {
    let mut r = Lcg(7);
    for _ in 0..2000 {
        let s = random_settings(&mut r);
        let file = Settings::from_device(&s);
        // Through JSON text too, as a real export and import would go.
        let text = serde_json::to_string(&file).unwrap();
        let parsed: Settings = serde_json::from_str(&text).unwrap();
        let back = parsed.to_device().unwrap();
        assert_eq!(finalised(back), finalised(s), "{text}");
    }
}

#[test]
fn random_buttons_round_trip_to_the_same_bytes() {
    let mut r = Lcg(11);
    for _ in 0..500 {
        let b = random_buttons(&mut r);
        let file = Buttons::from_device(&b, |_| None);
        let text = serde_json::to_string(&file).unwrap();
        let parsed: Buttons = serde_json::from_str(&text).unwrap();
        let (back, _) = parsed.to_device().unwrap();
        assert_eq!(back.buttons, b.buttons, "{text}");
    }
}

#[test]
fn open_application_commands_travel_with_their_buttons() {
    let mut b: ProfileButtons = bytemuck::Zeroable::zeroed();
    b.buttons[8].button_type = OPEN_APPLICATION; // Side 1
    b.buttons[29].button_type = OPEN_APPLICATION; // Shift+Side 2
    b.buttons[3].button_type = OPEN_APPLICATION; // no command saved
    let file = Buttons::from_device(&b, |i| match i {
        8 => Some("kate".into()),
        29 => Some("dolphin --new-window".into()),
        // A command left behind on a button that no longer opens an
        // application is not exported.
        0 => Some("stale".into()),
        _ => None,
    });
    assert_eq!(file.standard.side_1.command.as_deref(), Some("kate"));
    assert_eq!(file.standard.wheel_up.command, None);
    assert_eq!(file.standard.left.command, None);
    let (_, commands) = file.to_device().unwrap();
    assert_eq!(
        commands,
        vec![
            (8, "kate".to_string()),
            (29, "dolphin --new-window".to_string())
        ]
    );
}

#[test]
fn shortcuts_read_and_write_by_name() {
    assert_eq!(shortcut_text(0b0000_0110, 0x04), "ctrl+shift+a");
    assert_eq!(shortcut_text(1 << 4, 0x3e), "super+f5");
    assert_eq!(shortcut_text(0, 0x57), "numpad_plus");
    assert_eq!(shortcut_text(0b0000_0001, 0x66), "raw:1+raw:102");
    assert_eq!(parse_shortcut("Ctrl+Shift+A"), Ok((0b0000_0110, 0x04)));
    assert_eq!(parse_shortcut("win + f5"), Ok((1 << 4, 0x3e)));
    assert_eq!(parse_shortcut("meta+numpad_plus"), Ok((1 << 4, 0x57)));
    assert_eq!(parse_shortcut("raw:1+raw:102"), Ok((1, 102)));
    assert!(parse_shortcut("ctrl+").unwrap_err().contains("unknown key"));
    assert!(
        parse_shortcut("hyper+a")
            .unwrap_err()
            .contains("unknown modifier")
    );
}

#[test]
fn polling_rate_accepts_the_obvious_spellings() {
    for text in ["1000hz", "1000 Hz", "1000", " 1000HZ "] {
        assert_eq!(polling_value(text), Some(4), "{text}");
    }
    assert_eq!(polling_value("raw:9"), Some(9));
    assert_eq!(polling_value("2000hz"), None);
}

/// The default profile, written out. This pins the version 1 format:
/// if this test has to change, the format changed, which needs a new
/// version number and a reader for the old one.
#[test]
fn default_profile_file_is_pinned() {
    let mut b: ProfileButtons = bytemuck::Zeroable::zeroed();
    b.buttons[0].button_type = 0x01;
    b.buttons[8] = Button {
        button_type: SHORTCUT,
        modifier: 1 << 2,
        key: 0x06,
    };
    b.buttons[9].button_type = OPEN_APPLICATION;
    let file = ProfileFile::new(
        Some("Gaming".into()),
        Settings::from_device(&default_settings()),
        Buttons::from_device(&b, |i| (i == 9).then(|| "steam".to_string())),
    );
    let text = file.to_json();
    let expected_start = r##"{
  "format": "newnyth-profile",
  "version": 1,
  "name": "Gaming",
  "settings": {
    "cpi": {
      "levels": [
        {
          "value": 800,
          "enabled": true
        },
        {
          "value": 1600,
          "enabled": true
        },
        {
          "value": 3200,
          "enabled": true
        },
        {
          "value": 6400,
          "enabled": true
        },
        {
          "value": 12000,
          "enabled": true
        }
      ],
      "active_level": 1
    },
    "sensitivity": {
      "x": 0,
      "y": 0,
      "separate_axes": false
    },
    "polling_rate": "500hz",
    "lighting": {
      "effect": "breathing",
      "effect_speed": 2,
      "colour_effect": "simultaneously",
      "logo": {
        "on": true,
        "custom_colour": false,
        "colour": "#0064fa",
        "palette_index": 1
      },
      "bottom": {
        "on": true,
        "custom_colour": false,
        "colour": "#0064fa",
        "palette_index": 1
      }
    }
  },
  "buttons": {
    "standard": {
      "left": {
        "action": "left_click"
      },
      "right": {
        "action": "disabled"
      },
"##;
    assert!(text.starts_with(expected_start), "{text}");
    assert!(text.contains(
        r#"      "side_1": {
        "action": "shortcut",
        "shortcut": "ctrl+c"
      },
      "side_2": {
        "action": "open_application",
        "command": "steam"
      },"#
    ));
    // And it reads back to the same thing.
    assert_eq!(ProfileFile::from_json(&text), Ok(file));
}

#[test]
fn every_problem_is_reported_with_its_path() {
    let mut file = ProfileFile::new(
        None,
        Settings::from_device(&default_settings()),
        Buttons::from_device(&bytemuck::Zeroable::zeroed(), |_| None),
    );
    file.settings.cpi.levels[2].value = 12345;
    file.settings.cpi.active_level = 6;
    file.settings.sensitivity.y = 9;
    file.settings.polling_rate = "2000hz".into();
    file.settings.lighting.logo.colour = "blue".into();
    file.buttons.standard.top = ButtonAction::named("teleport");
    file.buttons.easyshift.side_3 = ButtonAction::named("shortcut");
    file.buttons.standard.left.command = Some("kate".into());
    let errors = file.to_device().unwrap_err();
    for expected in [
        "settings.cpi.levels[3].value: 12345",
        "settings.cpi.active_level: 6",
        "settings.sensitivity.y: 9",
        "settings.polling_rate: \"2000hz\"",
        "settings.lighting.logo.colour: \"blue\"",
        "buttons.standard.top.action: unknown action \"teleport\"",
        "buttons.easyshift.side_3.shortcut: a shortcut action needs one",
        "buttons.standard.left.command: only the open_application action",
    ] {
        assert!(
            errors.iter().any(|e| e.starts_with(expected)),
            "missing {expected:?} in {errors:#?}"
        );
    }
    assert_eq!(errors.len(), 8, "{errors:#?}");
}

#[test]
fn effect_speed_only_matters_for_animated_effects() {
    let mut s = Settings::from_device(&default_settings());
    s.lighting.effect = "fully_lit".into();
    s.lighting.effect_speed = 0;
    assert!(s.to_device().is_ok());
    s.lighting.effect = "breathing".into();
    assert!(s.to_device().is_err());
}

#[test]
fn other_files_get_a_clear_message() {
    assert!(
        ProfileFile::from_json("{")
            .unwrap_err()
            .contains("not valid JSON")
    );
    assert!(
        ProfileFile::from_json(r#"{"version": 1}"#)
            .unwrap_err()
            .contains("not a NewNyth profile file")
    );
    assert!(
        ProfileFile::from_json(r#"{"format": "newnyth-profile", "version": 2}"#)
            .unwrap_err()
            .contains("newer than this program reads")
    );
    let file = ProfileFile::new(
        None,
        Settings::from_device(&default_settings()),
        Buttons::from_device(&bytemuck::Zeroable::zeroed(), |_| None),
    );
    let typo = file.to_json().replace("\"wheel_up\"", "\"wheel_upp\"");
    assert!(
        ProfileFile::from_json(&typo)
            .unwrap_err()
            .contains("wheel_upp")
    );
}

#[test]
fn button_names_match_the_mouse_order() {
    for (i, name) in BUTTON_NAMES.iter().enumerate() {
        let label = roccat_nyth_hid::display::BUTTON_NAMES[i];
        assert_eq!(*name, label.to_ascii_lowercase().replace(' ', "_"));
    }
}

// ─── Against the simulated mouse ────────────────────────────────────

fn simulated() -> crate::NythDevice<roccat_nyth_hid::mock::MockNyth> {
    let mock = roccat_nyth_hid::mock::MockNyth::new();
    let info = mock.device_info();
    crate::NythDevice::with_transport(mock, info)
}

#[test]
fn a_profile_moves_to_another_slot_unchanged() {
    let nyth = simulated();
    let mut r = Lcg(3);
    let mut s = random_settings(&mut r);
    nyth.write_profile_settings(1, &mut s).unwrap();
    let mut b = random_buttons(&mut r);
    nyth.write_profile_buttons(1, &mut b).unwrap();

    let file = nyth.export_profile(1, |_| None, None).unwrap();
    let text = file.to_json();
    let p = ProfileFile::from_json(&text).unwrap().to_device().unwrap();
    nyth.write_profile(3, Some(p.settings), Some(p.buttons))
        .unwrap();

    let mut moved = nyth.read_profile_settings(3).unwrap();
    let mut original = nyth.read_profile_settings(1).unwrap();
    // Same content; only the slot number in the header differs.
    moved.finalize(0);
    original.finalize(0);
    assert_eq!(bytemuck::bytes_of(&moved), bytemuck::bytes_of(&original));
    assert_eq!(
        nyth.read_profile_buttons(3).unwrap().buttons,
        nyth.read_profile_buttons(1).unwrap().buttons
    );
}

#[test]
fn writing_the_active_profile_selects_it_again() {
    let nyth = simulated();
    nyth.write_active_profile(2).unwrap();
    let s = Settings::from_device(&nyth.read_profile_settings(2).unwrap())
        .to_device()
        .unwrap();
    nyth.transport().take_ops();
    nyth.write_profile(2, Some(s), None).unwrap();
    // The last write is the profile selector, for slot 2.
    let last = nyth.transport().writes().pop().unwrap();
    assert_eq!(last[0], ReportId::Profile as u8);
    assert_eq!(last[2], 2);

    // Another slot leaves the selection alone.
    nyth.write_profile(4, Some(s), None).unwrap();
    let last = nyth.transport().writes().pop().unwrap();
    assert_eq!(last[0], ReportId::ProfileSettings as u8);
    assert_eq!(nyth.read_active_profile().unwrap(), 2);
}

#[test]
fn pc_side_commands_are_replaced_and_names_set() {
    use crate::config::{OpenersConfig, ProfileNames};
    let mut openers = OpenersConfig::default();
    openers.set(2, 8, "old-side-1");
    openers.set(2, 9, "old-side-2");
    openers.set(3, 8, "other-profile");
    let mut names = ProfileNames::default();
    names.set(2, "Old");

    let changed = apply_pc_side(
        &mut openers,
        &mut names,
        2,
        &[(9, "new-side-2".into())],
        Some("Gaming"),
    );
    assert!(changed);
    assert_eq!(
        openers.get(2, 8),
        None,
        "commands not in the file are removed"
    );
    assert_eq!(openers.get(2, 9), Some("new-side-2"));
    assert_eq!(
        openers.get(3, 8),
        Some("other-profile"),
        "other slots untouched"
    );
    assert_eq!(names.get(2), Some("Gaming"));

    // The same again changes nothing; no name leaves the name alone.
    assert!(!apply_pc_side(
        &mut openers,
        &mut names,
        2,
        &[(9, "new-side-2".into())],
        None
    ));
    assert_eq!(names.get(2), Some("Gaming"));
}

#[test]
fn changes_list_only_what_differs() {
    let old = Settings::from_device(&default_settings());
    let mut new = old.clone();
    new.cpi.levels[1].value = 1800;
    new.lighting.logo.colour = "#ff0000".into();
    assert_eq!(
        changes(&old, &new),
        vec![
            "cpi.levels[2].value: 1600 -> 1800".to_string(),
            "lighting.logo.colour: \"#0064fa\" -> \"#ff0000\"".to_string(),
        ]
    );
    assert!(changes(&old, &old).is_empty());
}

/// The example in docs/PROFILE-FILES.md stays a real profile: its
/// settings parse and check, and its buttons are real actions.
#[test]
fn documented_example_matches_the_format() {
    let doc = include_str!("../../../../docs/PROFILE-FILES.md");
    let start = doc.find("```json\n").expect("example block") + "```json\n".len();
    let end = start + doc[start..].find("```").expect("end of example");
    let value: serde_json::Value = serde_json::from_str(&doc[start..end]).unwrap();
    assert_eq!(value["format"], FORMAT);
    assert_eq!(value["version"], VERSION);
    let settings: Settings = serde_json::from_value(value["settings"].clone()).unwrap();
    assert!(settings.to_device().is_ok());
    for (name, button) in value["buttons"]["standard"].as_object().unwrap() {
        if name == "..." {
            continue;
        }
        assert!(BUTTON_NAMES.contains(&name.as_str()), "{name}");
        let action: ButtonAction = serde_json::from_value(button.clone()).unwrap();
        assert!(action_to_device(&action).is_ok(), "{name}");
    }
}

#[test]
fn a_checked_import_compares_in_normal_spelling() {
    let base = ProfileFile::new(
        Some("Work".into()),
        Settings::from_device(&default_settings()),
        Buttons::from_device(&bytemuck::Zeroable::zeroed(), |_| None),
    );
    let mut typed = base.clone();
    typed.name = None;
    typed.settings.polling_rate = "500 Hz".into();
    typed.buttons.standard.side_1 = ButtonAction {
        action: "Shortcut".into(),
        shortcut: Some("Ctrl+C".into()),
        command: None,
        data: None,
    };
    let device = typed.to_device().unwrap();
    let view = device.to_file(&base);
    // Only the shortcut is a real change; spelling and the kept name are not.
    assert_eq!(
        changes(&base, &view),
        vec![
            "buttons.standard.side_1.action: \"disabled\" -> \"shortcut\"".to_string(),
            "buttons.standard.side_1.shortcut: none -> \"ctrl+c\"".to_string(),
        ]
    );
}

#[test]
fn auto_switch_apps_are_checked_and_trimmed() {
    let base = ProfileFile::new(
        None,
        Settings::from_device(&default_settings()),
        Buttons::from_device(&bytemuck::Zeroable::zeroed(), |_| None),
    );
    let ok = base
        .clone()
        .with_auto_switch(&[" steam ".into(), "kate".into()]);
    assert_eq!(
        ok.to_device().unwrap().auto_switch_apps,
        Some(vec!["steam".to_string(), "kate".to_string()])
    );
    // No list in the file means "leave the slot's list alone".
    assert_eq!(base.to_device().unwrap().auto_switch_apps, None);

    let mut apps: Vec<String> = vec!["Kate".into(), " ".into(), "kate".into()];
    apps.extend((0..9).map(|i| format!("app{i}")));
    let problems = base.with_auto_switch(&apps).to_device().unwrap_err();
    assert_eq!(
        problems,
        vec![
            "auto_switch_apps[2]: empty application name".to_string(),
            "auto_switch_apps[3]: \"kate\" is listed twice".to_string(),
            "auto_switch_apps: 12 applications, but a profile holds at most 10".to_string(),
        ]
    );
}

#[test]
fn auto_switch_lists_round_trip_and_compare_as_a_whole() {
    let base = ProfileFile::new(
        Some("Work".into()),
        Settings::from_device(&default_settings()),
        Buttons::from_device(&bytemuck::Zeroable::zeroed(), |_| None),
    )
    .with_auto_switch(&["steam".into(), "kate".into()]);
    let text = base.to_json();
    assert!(text.contains("\"auto_switch_apps\": [\n    \"steam\",\n    \"kate\"\n  ]"));
    assert_eq!(ProfileFile::from_json(&text).unwrap(), base);

    let restored = base.clone().with_auto_switch(&["steam".into()]);
    assert_eq!(
        changes(&base, &restored.to_device().unwrap().to_file(&base)),
        vec!["auto_switch_apps: [\"steam\",\"kate\"] -> [\"steam\"]".to_string()]
    );
    // A file without a list keeps the slot's: no change.
    let mut older = base.clone();
    older.auto_switch_apps = None;
    assert!(changes(&base, &older.to_device().unwrap().to_file(&base)).is_empty());
}

#[test]
fn importing_auto_switch_apps_replaces_the_slot_and_moves_owned_apps() {
    use crate::config::AutoSwitchConfig;
    let mut config = AutoSwitchConfig::default();
    *config.apps_for_profile_mut(1) = vec!["Steam".into(), "kate".into()];
    *config.apps_for_profile_mut(3) = vec!["test-app".into(), "firefox".into()];

    // Restoring slot 4 to its backed-up list drops the test application.
    let apps = vec!["firefox".to_string(), "steam".to_string()];
    assert_eq!(
        auto_switch_moves(&config, 3, &apps),
        vec![("steam".to_string(), 1)]
    );
    assert!(apply_auto_switch(&mut config, 3, &apps));
    assert_eq!(config.apps_for_profile(3), apps.as_slice());
    assert_eq!(
        config.apps_for_profile(1),
        ["kate".to_string()],
        "an application switches to one profile only"
    );
    assert!(
        !apply_auto_switch(&mut config, 3, &apps),
        "nothing left to change"
    );

    // An empty list clears the slot, and leaves no empty entry behind.
    assert!(apply_auto_switch(&mut config, 3, &[]));
    assert!(!config.profiles.contains_key("3"));
    assert!(!apply_auto_switch(&mut config, 4, &[]));
}
