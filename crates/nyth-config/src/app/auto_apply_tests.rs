//! Auto-apply: edits are written by themselves once they have stayed
//! the same for a second, and a profile switch writes them first.
//!
//! Only settings edits are exercised: they go to the simulated mouse,
//! while button and auto-switch edits would also save the real config
//! files.

use std::time::{Duration, Instant};

use super::*;

fn app() -> NythConfigApp {
    let mut app = super::preview::sample_app(Section::Settings);
    app.auto_apply_changes = true;
    app
}

/// Change the viewed profile's first CPI level, as a slider would.
fn edit(app: &mut NythConfigApp, cpi: u16) {
    let settings = app.pending_settings.as_mut().unwrap();
    settings.set_cpi_level(0, cpi);
    app.settings_dirty = true;
}

/// Pretend the current edits were made `ago`.
fn age(app: &mut NythConfigApp, ago: Duration) {
    let (seen, _) = app.edit_stamp.expect("the edits are being watched");
    app.edit_stamp = Some((seen, Instant::now() - ago));
}

/// Collect device outcomes until the worker is idle (bounded).
fn settle(app: &mut NythConfigApp, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.worker.in_flight() > 0 {
        assert!(Instant::now() < deadline, "device job never finished");
        std::thread::sleep(Duration::from_millis(1));
        app.drain_outcomes(ctx);
    }
}

#[test]
fn edits_are_written_once_they_have_stayed_put_for_a_second() {
    let ctx = egui::Context::default();
    let mut app = app();
    edit(&mut app, 4000);

    app.auto_apply_tick(&ctx);
    assert_eq!(
        app.worker.in_flight(),
        0,
        "nothing is written straight away"
    );
    age(&mut app, Duration::from_millis(500));
    app.auto_apply_tick(&ctx);
    assert_eq!(app.worker.in_flight(), 0, "half a second is not enough");

    age(&mut app, AUTO_APPLY_DELAY);
    app.auto_apply_tick(&ctx);
    assert_eq!(app.worker.in_flight(), 1, "written after a second");
    settle(&mut app, &ctx);
    assert!(!app.settings_dirty);
    let written = app.state.profiles[1].as_ref().unwrap().settings;
    assert_eq!(written.cpi_level(0), 4000);
}

#[test]
fn another_edit_restarts_the_wait() {
    let ctx = egui::Context::default();
    let mut app = app();
    edit(&mut app, 4000);
    app.auto_apply_tick(&ctx);
    age(&mut app, Duration::from_millis(900));

    edit(&mut app, 4200);
    app.auto_apply_tick(&ctx);
    assert_eq!(app.worker.in_flight(), 0);
    let (_, since) = app.edit_stamp.unwrap();
    assert!(
        since.elapsed() < Duration::from_millis(500),
        "the wait restarted"
    );
}

#[test]
fn nothing_is_written_with_auto_apply_off() {
    let ctx = egui::Context::default();
    let mut app = app();
    app.auto_apply_changes = false;
    edit(&mut app, 4000);
    app.auto_apply_tick(&ctx);
    assert!(app.edit_stamp.is_none());
    assert_eq!(app.worker.in_flight(), 0);
    assert!(app.settings_dirty);
}

#[test]
fn switching_profiles_writes_the_edits_first_without_asking() {
    let ctx = egui::Context::default();
    let mut app = app();
    edit(&mut app, 4000);
    app.save_step(After::SwitchNow(3), &ctx);
    settle(&mut app, &ctx);
    assert!(app.switch_prompt.is_none(), "no dialogue");
    assert_eq!(app.selected_profile, 3);
    assert_eq!(
        app.state.profiles[1]
            .as_ref()
            .unwrap()
            .settings
            .cpi_level(0),
        4000
    );
}
