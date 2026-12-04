//! The Config Backup card's logic against the simulated mouse.
//!
//! These tests stop short of confirming a restore: that step saves the
//! real config files.

use super::*;
use crate::daemon::{DaemonLink, Reply};
use crate::device::{Job, Outcome, Worker};

/// A window with the simulated mouse's profiles loaded.
fn app() -> NythConfigApp {
    let connect = || {
        let mock = roccat_nyth_hid::mock::MockNyth::new();
        let info = mock.device_info();
        Ok(roccat_nyth_profile::NythDevice::with_transport(mock, info))
    };
    let Outcome::Loaded(Ok(snapshot)) = crate::device::run_job(connect(), Job::Load, &|_| {})
    else {
        panic!("the simulated mouse did not load");
    };
    let mut state = DeviceState::disconnected();
    state.connected = true;
    state.profiles = snapshot.profiles;
    state.active_profile = snapshot.active_profile;
    *state.autoswitch.apps_for_profile_mut(1) = vec!["steam".into()];
    *state.autoswitch.apps_for_profile_mut(3) = vec!["firefox".into()];
    let worker: Worker<Then> = Worker::spawn(connect, |_| {}, || {});
    let daemon = DaemonLink::spawn(|_| Reply::IsRunning(false), || {});
    let mut app = NythConfigApp::build(state, worker, daemon, false);
    app.selected_profile = 1;
    app.load_pending_from_profile();
    app
}

fn exported(app: &NythConfigApp) -> ConfigBackup {
    app.current_backup().unwrap()
}

fn changes_for(app: &NythConfigApp, backup: &ConfigBackup) -> Vec<String> {
    match app.plan_import(&backup.to_json()) {
        ImportPlan::Write { changes, .. } => changes,
        other => panic!("expected a write, got {other:?}"),
    }
}

#[test]
fn the_setups_own_backup_changes_nothing() {
    let app = app();
    let backup = exported(&app);
    assert_eq!(backup.profiles.len(), 5);
    assert!(
        backup
            .created_with
            .as_deref()
            .is_some_and(|c| c.starts_with("NewNyth "))
    );
    assert!(matches!(
        app.plan_import(&backup.to_json()),
        ImportPlan::NoChanges
    ));
}

#[test]
fn a_backup_restores_every_profile_and_the_auto_switch_lists() {
    let mut app = app();
    let backup = exported(&app);
    // After the backup: a test application on profile 4, another on
    // profile 1, auto-switching off and a renamed profile.
    app.state
        .autoswitch
        .apps_for_profile_mut(3)
        .push("test-app".into());
    *app.state.autoswitch.apps_for_profile_mut(0) = vec!["dolphin".into()];
    app.state.autoswitch.enabled = true;
    app.state.profile_names.set(2, "Test");
    assert_eq!(
        changes_for(&app, &backup),
        vec![
            "Auto-switching: from Yes to No".to_string(),
            "Mouse Profile 1: Auto-switch applications: from dolphin to (none)".to_string(),
            "Mouse Profile 3: Name: from Test to (none)".to_string(),
            "Mouse Profile 4: Auto-switch applications: from firefox, test-app to firefox"
                .to_string(),
        ]
    );
    let ImportPlan::Write { restore, .. } = app.plan_import(&backup.to_json()) else {
        panic!("expected a write");
    };
    assert_eq!(restore.device_profiles().len(), 5);
    assert_eq!(
        restore.profiles[3].auto_switch_apps,
        Some(vec!["firefox".to_string()])
    );
}

#[test]
fn device_changes_name_their_mouse_profile() {
    let app = app();
    let mut backup = exported(&app);
    let old = backup.profiles[1].settings.cpi.levels[0].value;
    backup.profiles[1].settings.cpi.levels[0].value = 1230;
    backup.profiles[4].buttons.standard.side_4 = profile_file::ButtonAction {
        action: "open_application".into(),
        shortcut: None,
        command: Some("kate".into()),
        data: None,
    };
    backup.auto_switch.default_profile = Some(2);
    assert_eq!(
        changes_for(&app, &backup),
        vec![
            "Auto-switch default profile: from Stay on current to Mouse Profile 2".to_string(),
            format!("Mouse Profile 2: CPI level 1: from {old} to 1230"),
            "Mouse Profile 5: Side 4: from Disabled to Open application".to_string(),
            "Mouse Profile 5: Side 4 command: from (none) to kate".to_string(),
        ]
    );
}

#[test]
fn bad_files_are_refused_with_every_problem() {
    let app = app();
    let ImportPlan::Problems(p) = app.plan_import("not json") else {
        panic!("accepted garbage");
    };
    assert!(p[0].contains("not valid JSON"));

    let text = exported(&app).to_json().replace("\"500hz\"", "\"2000hz\"");
    let ImportPlan::Problems(p) = app.plan_import(&text) else {
        panic!("accepted bad values");
    };
    // Every profile has the bad polling rate; each is named.
    assert_eq!(p.len(), 5, "{p:#?}");
    assert!(
        p[0].starts_with("Mouse Profile 1: settings.polling_rate"),
        "{p:#?}"
    );

    let mut twice = exported(&app);
    twice.profiles[0].auto_switch_apps = vec!["Firefox".into()];
    let ImportPlan::Problems(p) = app.plan_import(&twice.to_json()) else {
        panic!("accepted an application listed twice");
    };
    assert!(p[0].contains("also listed under profile 1"), "{p:#?}");
}

#[test]
fn a_single_profile_file_is_not_a_backup() {
    let app = app();
    let single = ProfileFile::new(
        None,
        exported(&app).profiles[0].settings.clone(),
        exported(&app).profiles[0].buttons.clone(),
    );
    let ImportPlan::Problems(p) = app.plan_import(&single.to_json()) else {
        panic!("accepted a profile file");
    };
    assert!(p[0].contains("single-profile"));
}

#[test]
fn an_unread_profile_blocks_export_and_import() {
    let mut app = app();
    let text = exported(&app).to_json();
    app.state.profiles[3] = None;
    assert!(app.current_backup().is_none());
    let ImportPlan::Problems(p) = app.plan_import(&text) else {
        panic!("imported without knowing the current setup");
    };
    assert!(p[0].contains("press Refresh"));
}

#[test]
fn oversized_files_are_not_read() {
    let path = std::env::temp_dir().join(format!("newnyth-big-{}.json", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    // Sparse: no real disk space is used.
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    let result = read_backup_text(&path);
    std::fs::remove_file(&path).unwrap();
    assert!(result.unwrap_err().contains("too large"));
}

#[test]
fn changes_read_in_plain_words() {
    use roccat_nyth_profile::profile_file::Change;
    let c = |path: &str, old: Option<&str>, new: Option<&str>| {
        describe_change(&Change {
            path: path.into(),
            old: old.map(str::to_string),
            new: new.map(str::to_string),
        })
    };
    assert_eq!(
        c(
            "profiles[2].settings.polling_rate",
            Some("\"500hz\""),
            Some("\"1000hz\"")
        ),
        "Mouse Profile 2: Polling rate: from 500 Hz to 1000 Hz"
    );
    assert_eq!(
        c(
            "profiles[1].settings.cpi.levels[5].enabled",
            Some("true"),
            Some("false")
        ),
        "Mouse Profile 1: CPI level 5 in the CPI cycle: from Yes to No"
    );
    assert_eq!(
        c(
            "profiles[3].settings.lighting.effect",
            Some("\"fully_lit\""),
            Some("\"heartbeat\"")
        ),
        "Mouse Profile 3: Light effect: from Fully lit to Heartbeat"
    );
    assert_eq!(
        c(
            "profiles[3].settings.lighting.logo.colour",
            Some("\"#0064fa\""),
            Some("\"#ff8800\"")
        ),
        "Mouse Profile 3: Logo colour: from #0064fa to #ff8800"
    );
    assert_eq!(
        c(
            "profiles[5].buttons.easyshift.wheel_up.action",
            Some("\"disabled\""),
            Some("\"volume_up\"")
        ),
        "Mouse Profile 5: EasyShift + Wheel up: from Disabled to Volume up"
    );
    assert_eq!(
        c(
            "profiles[1].buttons.standard.side_1.shortcut",
            None,
            Some("\"ctrl+shift+a\"")
        ),
        "Mouse Profile 1: Side 1 shortcut: from (none) to Ctrl+Shift+A"
    );
    assert_eq!(
        c("profiles[2].name", Some("\"Work\""), Some("\"Gaming\"")),
        "Mouse Profile 2: Name: from Work to Gaming"
    );
    assert_eq!(
        c(
            "profiles[4].auto_switch_apps",
            Some("[\"steam\",\"test-app\"]"),
            Some("[]")
        ),
        "Mouse Profile 4: Auto-switch applications: from steam, test-app to (none)"
    );
    assert_eq!(
        c("auto_switch.default_profile", Some("3"), Some("null")),
        "Auto-switch default profile: from Mouse Profile 3 to Stay on current"
    );
    assert_eq!(
        c("desktop_notifications", Some("true"), Some("false")),
        "Desktop notifications: from Yes to No"
    );
    // Anything unforeseen still reads, by its path.
    assert_eq!(c("odd.path", Some("1"), Some("2")), "odd.path: from 1 to 2");
}
