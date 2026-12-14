//! The window's side of the daemon thread: replies land where the old
//! blocking calls used to act, and late replies are ignored.

use std::time::{Duration, Instant};

use super::*;
use crate::daemon::{Call, DaemonLink, Reply};

/// A window on a simulated mouse whose daemon answers with `running`
/// and `nudge`.
fn app(running: bool, nudge: Result<(), String>) -> NythConfigApp {
    let worker: Worker<Then> = Worker::spawn(
        || {
            let mock = roccat_nyth_hid::mock::MockNyth::new();
            let info = mock.device_info();
            Ok(roccat_nyth_profile::NythDevice::with_transport(mock, info))
        },
        |_| {},
        || {},
    );
    let daemon = DaemonLink::spawn(
        move |call| match call {
            Call::IsRunning => Reply::IsRunning(running),
            Call::ConfigChanged => Reply::ConfigChanged(nudge.clone()),
            Call::LockSupport => Reply::LockWarning((!running).then_some("nythd is not running")),
        },
        || {},
    );
    NythConfigApp::build(DeviceState::disconnected(), worker, daemon, false)
}

/// Collect replies until the daemon thread is idle (bounded).
fn settle(app: &mut NythConfigApp, ctx: &egui::Context) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while app.daemon.in_flight() > 0 {
        assert!(Instant::now() < deadline, "daemon reply never came");
        std::thread::sleep(Duration::from_millis(1));
        app.drain_outcomes(ctx);
    }
}

fn status(app: &NythConfigApp) -> &str {
    app.status_message.as_ref().map_or("", |(m, _)| m.as_str())
}

fn stage(app: &NythConfigApp) -> Option<&TcuWizardStage> {
    app.tcu_wizard.as_ref().map(|w| &w.stage)
}

#[test]
fn tcu_start_waits_for_the_daemon_then_starts_the_handshake() {
    let ctx = egui::Context::default();
    let mut app = app(true, Ok(()));
    app.tcu_start_test();
    assert!(matches!(stage(&app), Some(TcuWizardStage::Checking)));
    assert_eq!(app.worker.in_flight(), 0, "nothing sent to the mouse yet");
    settle(&mut app, &ctx);
    assert!(matches!(
        stage(&app),
        Some(TcuWizardStage::Working {
            op: TcuOp::Start,
            ..
        })
    ));
    assert_eq!(app.worker.in_flight(), 1);
}

#[test]
fn tcu_start_without_the_daemon_explains_and_sends_nothing() {
    let ctx = egui::Context::default();
    let mut app = app(false, Ok(()));
    app.tcu_start_test();
    settle(&mut app, &ctx);
    match stage(&app) {
        Some(TcuWizardStage::Done { message }) => {
            assert!(message.contains("systemctl --user start nythd"));
        }
        _ => panic!("expected the Done page"),
    }
    assert_eq!(app.worker.in_flight(), 0);
}

#[test]
fn tcu_check_reply_after_the_wizard_closed_is_ignored() {
    let ctx = egui::Context::default();
    let mut app = app(true, Ok(()));
    app.tcu_start_test();
    // Closing mid-check needs no cancel: the mouse has seen nothing.
    app.tcu_abandon();
    assert_eq!(app.worker.in_flight(), 0);
    settle(&mut app, &ctx);
    assert!(app.tcu_wizard.is_none());
    assert_eq!(app.worker.in_flight(), 0);
}

#[test]
fn reported_save_shows_its_message_or_the_fallback() {
    let ctx = egui::Context::default();
    let mut ok = app(true, Ok(()));
    ok.nudge_daemon(DaemonThen::Report { saved: "Saved it" });
    assert_eq!(status(&ok), "", "status waits for the reply");
    settle(&mut ok, &ctx);
    assert_eq!(status(&ok), "Saved it");

    let mut down = app(true, Err("no bus".into()));
    down.nudge_daemon(DaemonThen::Report { saved: "Saved it" });
    settle(&mut down, &ctx);
    assert!(status(&down).contains("daemon unreachable"));
}

#[test]
fn quiet_nudge_never_touches_the_status_bar() {
    let ctx = egui::Context::default();
    let mut app = app(true, Err("no bus".into()));
    app.nudge_daemon(DaemonThen::Quiet);
    settle(&mut app, &ctx);
    assert_eq!(status(&app), "");
}

#[test]
fn a_pending_nudge_holds_the_quit() {
    let mut app = app(true, Ok(()));
    assert!(!app.background_work());
    app.nudge_daemon(DaemonThen::Quiet);
    assert!(app.background_work());
}

#[test]
fn a_lock_the_daemon_cannot_apply_is_reported() {
    // The check runs after a lock is saved; toggling here would write the
    // real lock file, so the call is submitted directly.
    let ctx = egui::Context::default();
    let mut app = app(false, Ok(()));
    app.set_status("Profile 3 locked", &ctx);
    app.daemon.submit(Call::LockSupport, DaemonThen::LockCheck);
    settle(&mut app, &ctx);
    assert_eq!(status(&app), "nythd is not running");

    let mut app = self::app(true, Ok(()));
    app.set_status("Profile 3 locked", &ctx);
    app.daemon.submit(Call::LockSupport, DaemonThen::LockCheck);
    settle(&mut app, &ctx);
    assert_eq!(
        status(&app),
        "Profile 3 locked",
        "a daemon that applies it: no warning"
    );
}

#[test]
fn a_capture_without_the_daemon_is_cancelled() {
    // begin_capture would write the request file, so the capture state is
    // set directly. The cancel only removes the two transient handshake
    // files (capture request and answer), never a config file.
    let ctx = egui::Context::default();
    let mut app = app(false, Ok(()));
    app.capturing_for = Some((2, 0));
    app.daemon.submit(Call::IsRunning, DaemonThen::CaptureCheck);
    settle(&mut app, &ctx);
    assert_eq!(app.capturing_for, None);
    assert_eq!(status(&app), CAPTURE_NEEDS_DAEMON);

    let mut app = self::app(true, Ok(()));
    app.capturing_for = Some((2, 0));
    app.set_status("Click a window", &ctx);
    app.daemon.submit(Call::IsRunning, DaemonThen::CaptureCheck);
    settle(&mut app, &ctx);
    assert_eq!(
        app.capturing_for,
        Some((2, 0)),
        "a running daemon: keep waiting"
    );
    assert_eq!(status(&app), "Click a window");
}

#[test]
fn a_capture_cancelled_before_the_check_stays_quiet() {
    let ctx = egui::Context::default();
    let mut app = app(false, Ok(()));
    app.set_status("Capture cancelled", &ctx);
    app.daemon.submit(Call::IsRunning, DaemonThen::CaptureCheck);
    settle(&mut app, &ctx);
    assert_eq!(status(&app), "Capture cancelled");
}
