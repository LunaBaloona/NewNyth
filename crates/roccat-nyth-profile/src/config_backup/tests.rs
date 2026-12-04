use super::*;
use crate::profile_file::{ButtonAction, change_list};

fn simulated() -> crate::NythDevice<roccat_nyth_hid::mock::MockNyth> {
    let mock = roccat_nyth_hid::mock::MockNyth::new();
    let info = mock.device_info();
    crate::NythDevice::with_transport(mock, info)
}

/// The simulated mouse's five profiles, with a command, a name and
/// auto-switch lists on some of them.
fn setup() -> (
    crate::NythDevice<roccat_nyth_hid::mock::MockNyth>,
    OpenersConfig,
    ProfileNames,
    AutoSwitchConfig,
    AppSettings,
) {
    let nyth = simulated();
    let mut openers = OpenersConfig::default();
    openers.set(1, 8, "kate");
    let mut names = ProfileNames::default();
    names.set(1, "Work");
    let mut autoswitch = AutoSwitchConfig {
        enabled: true,
        default_profile: Some(0),
        ..AutoSwitchConfig::default()
    };
    *autoswitch.apps_for_profile_mut(3) = vec!["firefox".into()];
    (nyth, openers, names, autoswitch, AppSettings::default())
}

fn capture(
    nyth: &crate::NythDevice<roccat_nyth_hid::mock::MockNyth>,
    openers: &OpenersConfig,
    names: &ProfileNames,
    autoswitch: &AutoSwitchConfig,
    app: &AppSettings,
) -> ConfigBackup {
    let profiles = (0..NYTH_PROFILE_NUM)
        .map(|i| {
            nyth.export_profile(
                i,
                |b| openers.get(i, b as u8).map(str::to_string),
                names.get(i).map(str::to_string),
            )
            .unwrap()
            .with_auto_switch(autoswitch.apps_for_profile(i))
        })
        .collect();
    ConfigBackup::new(Some("NewNyth test".into()), profiles, autoswitch, app)
}

#[test]
fn a_backup_restores_everything_it_holds() {
    let (nyth, mut openers, mut names, mut autoswitch, mut app) = setup();
    let backup = capture(&nyth, &openers, &names, &autoswitch, &app);
    let text = backup.to_json();
    assert_eq!(ConfigBackup::from_json(&text).unwrap(), backup);

    // Change things everywhere after the backup was taken.
    let mut s = nyth.read_profile_settings(2).unwrap();
    s.set_cpi_level(0, 4000);
    nyth.write_profile_settings(2, &mut s).unwrap();
    openers.set(4, 9, "steam");
    openers.set(1, 8, "");
    names.set(1, "");
    names.set(3, "Test");
    autoswitch.apps_for_profile_mut(3).push("test-app".into());
    *autoswitch.apps_for_profile_mut(0) = vec!["dolphin".into()];
    autoswitch.enabled = false;
    autoswitch.default_profile = None;
    app.notifications = false;
    assert_ne!(
        capture(&nyth, &openers, &names, &autoswitch, &app).profiles,
        backup.profiles
    );

    // Restore.
    let restore = ConfigBackup::from_json(&text)
        .unwrap()
        .to_restore()
        .unwrap();
    nyth.write_all_profiles(&restore.device_profiles()).unwrap();
    restore.apply_pc_side(&mut openers, &mut names, &mut autoswitch, &mut app);

    let mut after = capture(&nyth, &openers, &names, &autoswitch, &app);
    after.created_with = backup.created_with.clone();
    assert_eq!(after, backup);
    assert_eq!(autoswitch.apps_for_profile(3), ["firefox".to_string()]);
    assert!(autoswitch.apps_for_profile(0).is_empty());
    assert_eq!(openers.get(4, 9), None);
    assert_eq!(names.get(3), None);
}

#[test]
fn restoring_selects_the_active_profile_again() {
    let (nyth, ..) = setup();
    nyth.write_active_profile(3).unwrap();
    let profiles: Vec<_> = (0..NYTH_PROFILE_NUM)
        .map(|i| {
            (
                nyth.read_profile_settings(i).unwrap(),
                nyth.read_profile_buttons(i).unwrap(),
            )
        })
        .collect();
    nyth.transport().take_ops();
    nyth.write_all_profiles(&profiles).unwrap();
    let last = nyth.transport().writes().pop().unwrap();
    assert_eq!(last[0], roccat_nyth_hid::protocol::ReportId::Profile as u8);
    assert_eq!(last[2], 3);
}

#[test]
fn bad_backups_list_every_problem_and_restore_nothing() {
    let (nyth, openers, names, autoswitch, app) = setup();
    let mut backup = capture(&nyth, &openers, &names, &autoswitch, &app);
    backup.auto_switch.default_profile = Some(6);
    backup.profiles[1].settings.sensitivity.x = 9;
    backup.profiles[4].auto_switch_apps = vec!["Firefox".into()];
    backup.profiles[2].buttons.standard.left = ButtonAction::named("no_such_action");
    let problems = backup.to_restore().unwrap_err();
    assert_eq!(problems.len(), 4, "{problems:#?}");
    assert!(problems[0].starts_with("auto_switch.default_profile: 6"));
    assert!(problems[1].starts_with("profiles[2].settings.sensitivity.x"));
    assert!(problems[2].starts_with("profiles[3].buttons.standard.left"));
    assert!(problems[3].contains("\"Firefox\" is also listed under profile 4"));

    backup.profiles.pop();
    assert!(backup.to_restore().unwrap_err()[0].starts_with("profiles: 4 listed"));
}

#[test]
fn other_files_are_refused_by_their_header() {
    assert!(
        ConfigBackup::from_json("[]")
            .unwrap_err()
            .contains("not a NewNyth config backup")
    );
    let single = crate::profile_file::ProfileFile::new(
        None,
        Settings::from_device(&bytemuck::pod_read_unaligned(
            &ProfileSettings::DEFAULT_BYTES,
        )),
        Buttons::from_device(&bytemuck::Zeroable::zeroed(), |_| None),
    );
    assert!(
        ConfigBackup::from_json(&single.to_json())
            .unwrap_err()
            .contains("single-profile")
    );
    let newer = r#"{"format":"newnyth-config-backup","version":2}"#;
    assert!(
        ConfigBackup::from_json(newer)
            .unwrap_err()
            .contains("newer")
    );
}

#[test]
fn the_current_setup_compares_equal_to_its_own_backup() {
    let (nyth, openers, names, autoswitch, app) = setup();
    // Compared without the "created with" note, as an import does.
    let mut current = capture(&nyth, &openers, &names, &autoswitch, &app);
    current.created_with = None;
    let normalised = current.to_restore().unwrap().to_backup();
    assert!(change_list(&current, &normalised).is_empty());

    let mut edited = current.clone();
    edited.profiles[3].auto_switch_apps.clear();
    edited.auto_switch.enabled = false;
    let paths: Vec<String> = change_list(&current, &edited.to_restore().unwrap().to_backup())
        .into_iter()
        .map(|c| c.path)
        .collect();
    assert_eq!(
        paths,
        ["auto_switch.enabled", "profiles[4].auto_switch_apps"]
    );
}

#[test]
fn file_names_carry_the_date_and_build() {
    assert_eq!(
        file_name("2026-12-04", "1.1.0 #abc1234"),
        "NewNyth_Config_Backup_2026-12-04_1.1.0-abc1234.json"
    );
    assert_eq!(
        file_name("2026-12-04", "1.1.0"),
        "NewNyth_Config_Backup_2026-12-04_1.1.0.json"
    );
}
