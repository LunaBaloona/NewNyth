//! The Profile file card's logic against the simulated mouse.
//!
//! These tests stop short of letting a write's outcome be collected:
//! that step saves the real open-application config file.

use super::*;
use crate::daemon::{DaemonLink, Reply};
use crate::device::{Job, Outcome, Worker};

/// A window with the simulated mouse's profiles loaded, on profile 2.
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
    let worker: Worker<Then> = Worker::spawn(connect, |_| {}, || {});
    let daemon = DaemonLink::spawn(|_| Reply::IsRunning(false), || {});
    let mut app = NythConfigApp::build(state, worker, daemon, false);
    app.selected_profile = 1;
    app.load_pending_from_profile();
    app
}

fn exported(app: &NythConfigApp, index: u8) -> String {
    app.profile_as_file(index).unwrap().to_json()
}

#[test]
fn a_profiles_own_file_changes_nothing() {
    let app = app();
    let text = exported(&app, 1);
    assert!(matches!(app.plan_import(1, &text), ImportPlan::NoChanges));
}

#[test]
fn an_edited_file_lists_exactly_its_changes() {
    let app = app();
    let mut doc = ProfileFile::from_json(&exported(&app, 1)).unwrap();
    let old = doc.settings.cpi.levels[0].value;
    doc.settings.cpi.levels[0].value = 1230;
    doc.buttons.standard.side_4 = profile_file::ButtonAction {
        action: "open_application".into(),
        shortcut: None,
        command: Some("kate".into()),
        data: None,
    };
    match app.plan_import(1, &doc.to_json()) {
        ImportPlan::Write { changes, profile } => {
            assert_eq!(
                changes,
                vec![
                    format!("CPI level 1: {old} → 1230"),
                    "Side 4: Disabled → Open application".to_string(),
                    "Side 4 command: (none) → kate".to_string(),
                ]
            );
            assert_eq!(profile.commands, vec![(11, "kate".to_string())]);
        }
        other => panic!("expected a write, got {other:?}"),
    }
}

#[test]
fn auto_switch_lists_are_restored_and_moves_named() {
    let mut app = app();
    *app.state.autoswitch.apps_for_profile_mut(1) = vec!["steam".into()];
    *app.state.autoswitch.apps_for_profile_mut(3) = vec!["firefox".into()];
    let backup = exported(&app, 3);
    assert!(backup.contains("\"auto_switch_apps\""));

    // A test application added after the backup is listed for removal.
    app.state
        .autoswitch
        .apps_for_profile_mut(3)
        .push("test-app".into());
    match app.plan_import(3, &backup) {
        ImportPlan::Write { changes, .. } => assert_eq!(
            changes,
            vec!["Auto-switch applications: firefox, test-app → firefox".to_string()]
        ),
        other => panic!("expected a write, got {other:?}"),
    }

    // An application another profile switches to is named as moving.
    let mut doc = ProfileFile::from_json(&backup).unwrap();
    doc.auto_switch_apps = Some(vec!["firefox".into(), "steam".into()]);
    match app.plan_import(3, &doc.to_json()) {
        ImportPlan::Write { changes, .. } => assert_eq!(
            changes,
            vec![
                "Auto-switch applications: firefox, test-app → firefox, steam".to_string(),
                "Auto-switch: steam moves here from profile 2".to_string(),
            ]
        ),
        other => panic!("expected a write, got {other:?}"),
    }

    // A file from before the list existed leaves it alone.
    doc.auto_switch_apps = None;
    assert!(matches!(
        app.plan_import(3, &doc.to_json()),
        ImportPlan::NoChanges
    ));
}

#[test]
fn bad_files_are_refused_with_every_problem() {
    let app = app();
    let ImportPlan::Problems(p) = app.plan_import(1, "not json") else {
        panic!("accepted garbage");
    };
    assert!(p[0].contains("not valid JSON"));

    let text = exported(&app, 1)
        .replace("\"500hz\"", "\"2000hz\"")
        .replace("\"value\": 800", "\"value\": 5");
    let ImportPlan::Problems(p) = app.plan_import(1, &text) else {
        panic!("accepted bad values");
    };
    assert_eq!(p.len(), 2, "{p:#?}");
}

#[test]
fn an_unread_slot_cannot_be_compared_or_imported() {
    let mut app = app();
    let text = exported(&app, 1);
    app.state.profiles[3] = None;
    let ImportPlan::Problems(p) = app.plan_import(3, &text) else {
        panic!("imported over an unread slot");
    };
    assert!(p[0].contains("press Refresh"));
}

#[test]
fn a_confirmed_import_goes_through_apply() {
    let mut app = app();
    let mut doc = ProfileFile::from_json(&exported(&app, 1)).unwrap();
    doc.settings.cpi.levels[0].value = 1230;
    doc.buttons.standard.side_4 = profile_file::ButtonAction {
        action: "open_application".into(),
        shortcut: None,
        command: Some("kate".into()),
        data: None,
    };
    let ImportPlan::Write { profile, .. } = app.plan_import(1, &doc.to_json()) else {
        panic!("expected a write");
    };
    app.apply_import(1, "test.json", &profile);

    // The file's values are the profile's edits, sent like an Apply.
    assert_eq!(app.pending_settings.unwrap().cpi_level(0), 1230);
    assert!(app.settings_dirty && app.buttons_dirty);
    assert_eq!(app.worker.in_flight(), 2, "settings and buttons written");
    assert!(app.busy());
    // The command is in place for the save that follows the write.
    assert_eq!(app.state.openers.get(1, 11), Some("kate"));
    assert_eq!(
        app.import_note,
        Some((1, "Profile 2 imported from test.json".to_string()))
    );
}

#[test]
fn the_dialogue_is_dropped_if_the_profile_changes() {
    let mut app = app();
    app.import_prompt = Some(ImportPrompt {
        index: 1,
        file: "test.json".into(),
        plan: ImportPlan::NoChanges,
    });
    app.selected_profile = 2;
    app.ui_import_prompt(&egui::Context::default());
    assert!(app.import_prompt.is_none());
    assert_eq!(app.worker.in_flight(), 0, "nothing written");
}

#[test]
fn suggested_names_are_safe_file_names() {
    assert_eq!(suggested_file_name(1, None), "nyth-profile-2.json");
    assert_eq!(
        suggested_file_name(3, Some("3D modelling")),
        "nyth-profile-4-3d-modelling.json"
    );
    assert_eq!(
        suggested_file_name(0, Some(" Work / Play! ")),
        "nyth-profile-1-work-play.json"
    );
    assert_eq!(suggested_file_name(4, Some("///")), "nyth-profile-5.json");
}

#[test]
fn oversized_files_are_not_read() {
    let path = std::env::temp_dir().join(format!("newnyth-big-{}.json", std::process::id()));
    let file = std::fs::File::create(&path).unwrap();
    // Sparse: no real disk space is used.
    file.set_len(MAX_FILE_BYTES + 1).unwrap();
    let result = read_profile_text(&path);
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
            "settings.polling_rate",
            Some("\"500hz\""),
            Some("\"1000hz\"")
        ),
        "Polling rate: 500 Hz → 1000 Hz"
    );
    assert_eq!(
        c(
            "settings.cpi.levels[5].enabled",
            Some("true"),
            Some("false")
        ),
        "CPI level 5 in the CPI cycle: Yes → No"
    );
    assert_eq!(
        c(
            "settings.lighting.effect",
            Some("\"fully_lit\""),
            Some("\"heartbeat\"")
        ),
        "Light effect: Fully lit → Heartbeat"
    );
    assert_eq!(
        c(
            "settings.lighting.logo.colour",
            Some("\"#0064fa\""),
            Some("\"#ff8800\"")
        ),
        "Logo colour: #0064fa → #ff8800"
    );
    assert_eq!(
        c(
            "buttons.easyshift.wheel_up.action",
            Some("\"disabled\""),
            Some("\"volume_up\"")
        ),
        "EasyShift + Wheel up: Disabled → Volume up"
    );
    assert_eq!(
        c(
            "buttons.standard.side_1.shortcut",
            None,
            Some("\"ctrl+shift+a\"")
        ),
        "Side 1 shortcut: (none) → Ctrl+Shift+A"
    );
    assert_eq!(
        c("name", Some("\"Work\""), Some("\"Gaming\"")),
        "Profile name: Work → Gaming"
    );
    assert_eq!(
        c(
            "auto_switch_apps",
            Some("[\"steam\",\"test-app\"]"),
            Some("[]")
        ),
        "Auto-switch applications: steam, test-app → (none)"
    );
    // Anything unforeseen still reads, by its path.
    assert_eq!(c("odd.path", Some("1"), Some("2")), "odd.path: 1 → 2");
}
