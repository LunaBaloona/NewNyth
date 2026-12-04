//! The GUI's device jobs and worker thread against a simulated mouse.

use std::cell::Cell;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use roccat_nyth_hid::error::Error as HidError;
use roccat_nyth_hid::mock::{Errno, MockNyth, Op};
use roccat_nyth_hid::protocol::{ReportId, TcuAction};

use super::*;

fn device(mock: MockNyth) -> roccat_nyth_profile::Result<NythDevice<MockNyth>> {
    let info = mock.device_info();
    Ok(NythDevice::with_transport(mock, info))
}

fn no_device() -> roccat_nyth_profile::Result<NythDevice<MockNyth>> {
    Err(HidError::DeviceNotFound.into())
}

/// Run `job` on `mock` (kept for inspection), counting daemon notices.
fn run(mock: &Arc<MockNyth>, job: Job, notices: &Cell<Vec<u8>>) -> Outcome {
    let notify = |n: u8| {
        let mut v = notices.take();
        v.push(n);
        notices.set(v);
    };
    run_job(shared(mock), job, &notify)
}

fn ignore(_: u8) {}

/// Report IDs written, in order.
fn written_reports(mock: &MockNyth) -> Vec<u8> {
    mock.writes().iter().map(|w| w[0]).collect()
}

// A transport handle sharing one simulated mouse, so a test can inspect
// the mouse after the job's own handle is gone (each job connects anew).
struct Shared(Arc<MockNyth>);

impl Transport for Shared {
    type Guard<'a> = <MockNyth as Transport>::Guard<'a>;

    fn path(&self) -> &str {
        self.0.path()
    }
    fn lock(&self) -> roccat_nyth_hid::error::Result<Self::Guard<'_>> {
        self.0.lock()
    }
    fn read_feature_report(&self, id: u8, buf: &mut [u8]) -> roccat_nyth_hid::error::Result<()> {
        self.0.read_feature_report(id, buf)
    }
    fn write_feature_report(&self, buf: &[u8]) -> roccat_nyth_hid::error::Result<()> {
        self.0.write_feature_report(buf)
    }
    fn sleep(&self, d: Duration) {
        self.0.sleep(d)
    }
    fn now(&self) -> std::time::Instant {
        self.0.now()
    }
}

fn shared(mock: &Arc<MockNyth>) -> roccat_nyth_profile::Result<NythDevice<Shared>> {
    let info = mock.device_info();
    Ok(NythDevice::with_transport(Shared(Arc::clone(mock)), info))
}

// ── Jobs ────────────────────────────────────────────────────────────

#[test]
fn restore_all_writes_every_profile_and_reads_back() {
    let mock = Arc::new(MockNyth::new());
    let notices = Cell::new(Vec::new());
    let Outcome::Loaded(Ok(before)) = run(&mock, Job::Load, &notices) else {
        panic!("load failed");
    };
    let profiles: Vec<_> = before
        .profiles
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let p = p.as_ref().unwrap();
            let mut s = p.settings;
            s.set_cpi_level(0, 1000 + 200 * i as u16);
            (s, p.buttons)
        })
        .collect();
    let Outcome::Restored { result, snapshot } = run(&mock, Job::RestoreAll(profiles), &notices)
    else {
        panic!("wrong outcome");
    };
    result.unwrap();
    let after = snapshot.unwrap();
    for (i, p) in after.profiles.iter().enumerate() {
        assert_eq!(
            p.as_ref().unwrap().settings.cpi_level(0),
            1000 + 200 * i as u16
        );
    }
    assert_eq!(after.active_profile, before.active_profile);
}

#[test]
fn restore_all_without_a_mouse_reports_both_failures() {
    let Outcome::Restored { result, snapshot } =
        run_job(no_device(), Job::RestoreAll(Vec::new()), &|_| {})
    else {
        panic!("wrong outcome");
    };
    assert!(result.is_err() && snapshot.is_err());
}

#[test]
fn load_reads_the_whole_mouse() {
    let mock = MockNyth::new();
    mock.set_active_profile(3);
    let mut settings = mock.settings(1);
    settings.set_cpi_level(0, 1600);
    settings.finalize(1);
    mock.set_settings(1, settings);

    let Outcome::Loaded(Ok(snap)) = run_job(device(mock), Job::Load, &ignore) else {
        panic!("load failed");
    };
    assert_eq!(snap.device_name, "Roccat Nyth (simulated)");
    assert_eq!(snap.hidraw_path, roccat_nyth_hid::mock::MOCK_PATH);
    assert_ne!(snap.firmware, "?");
    assert_eq!(snap.active_profile, 3);
    assert!(snap.profiles.iter().all(Option::is_some));
    let p1 = snap.profiles[1].as_ref().unwrap();
    assert_eq!(p1.settings.cpi_level(0), 1600);
    assert!(snap.control_unit.is_some());
}

#[test]
fn load_without_a_mouse_says_so() {
    let Outcome::Loaded(Err(e)) = run_job(no_device(), Job::Load, &ignore) else {
        panic!("expected an error");
    };
    assert!(e.starts_with("No device found: "), "{e}");
}

#[test]
fn load_keeps_going_past_unreadable_parts() {
    // A mouse that answers the first reads and then stops: what was read
    // is kept, the rest is marked missing instead of failing the load.
    let mock = MockNyth::new();
    mock.unplug();
    let Outcome::Loaded(Ok(snap)) = run_job(device(mock), Job::Load, &ignore) else {
        panic!("an open but silent mouse still loads");
    };
    assert_eq!(snap.firmware, "?");
    assert_eq!(snap.active_profile, 0);
    assert!(snap.profiles.iter().all(Option::is_none));
    assert!(snap.control_unit.is_none());
}

#[test]
fn activate_switches_and_tells_the_daemon_once() {
    let mock = Arc::new(MockNyth::new());
    let notices = Cell::new(Vec::new());
    let Outcome::Activated { index, result } = run(&mock, Job::Activate(4), &notices) else {
        panic!()
    };
    assert_eq!((index, result), (4, Ok(())));
    assert_eq!(mock.active_profile(), 4);
    assert_eq!(notices.take(), [5], "1-based, exactly once");
}

#[test]
fn failed_activate_does_not_tell_the_daemon() {
    let mock = Arc::new(MockNyth::new());
    mock.unplug();
    let notices = Cell::new(Vec::new());
    let Outcome::Activated { result, .. } = run(&mock, Job::Activate(2), &notices) else {
        panic!()
    };
    assert!(result.is_err());
    assert!(notices.take().is_empty());
}

#[test]
fn write_settings_finalizes_and_reactivates_only_when_asked() {
    let mock = Arc::new(MockNyth::new());
    let mut edited = mock.settings(2);
    edited.set_cpi_level(1, 3200);

    let notices = Cell::new(Vec::new());
    let job = |reactivate| Job::WriteSettings {
        index: 2,
        settings: edited,
        reactivate,
    };
    let Outcome::SettingsWritten {
        index,
        settings,
        result,
    } = run(&mock, job(false), &notices)
    else {
        panic!()
    };
    assert_eq!((index, result), (2, Ok(())));
    assert!(
        settings.validate_checksum(),
        "outcome carries the finalised copy"
    );
    assert_eq!(mock.settings(2).cpi_level(1), 3200);
    assert_eq!(written_reports(&mock), [ReportId::ProfileSettings as u8]);

    mock.take_ops();
    run(&mock, job(true), &notices);
    assert_eq!(
        written_reports(&mock),
        [ReportId::ProfileSettings as u8, ReportId::Profile as u8]
    );
    assert!(notices.take().is_empty(), "a reactivation is no switch");
}

#[test]
fn write_buttons_round_trips() {
    let mock = Arc::new(MockNyth::new());
    let buttons = mock.buttons(1);
    let Outcome::ButtonsWritten { index, result, .. } = run(
        &mock,
        Job::WriteButtons {
            index: 1,
            buttons,
            reactivate: true,
        },
        &Cell::new(Vec::new()),
    ) else {
        panic!()
    };
    assert_eq!((index, result), (1, Ok(())));
    assert_eq!(
        written_reports(&mock),
        [ReportId::ProfileButtons as u8, ReportId::Profile as u8]
    );
}

#[test]
fn failed_write_reports_the_error() {
    let mock = Arc::new(MockNyth::new());
    let settings = mock.settings(0);
    mock.fail_next_ioctl(Errno::EIO);
    let Outcome::SettingsWritten { result, .. } = run(
        &mock,
        Job::WriteSettings {
            index: 0,
            settings,
            reactivate: true,
        },
        &Cell::new(Vec::new()),
    ) else {
        panic!()
    };
    assert!(result.is_err());
}

#[test]
fn distance_click_writes_only_a_real_change() {
    let mock = Arc::new(MockNyth::new());
    let click = |target| Job::SetDistance {
        target,
        only_if_changed: true,
    };

    // The factory setting is Normal: clicking it again writes nothing.
    let Outcome::Distance {
        previous, written, ..
    } = run(
        &mock,
        click(DistanceControl::Normal),
        &Cell::new(Vec::new()),
    )
    else {
        panic!()
    };
    assert_eq!(previous, Some(DistanceControl::Normal));
    assert!(!written);
    assert!(mock.writes().is_empty());

    let Outcome::Distance {
        target,
        previous,
        written,
        result,
        control_unit,
    } = run(&mock, click(DistanceControl::Low), &Cell::new(Vec::new()))
    else {
        panic!()
    };
    assert_eq!(target, DistanceControl::Low);
    assert_eq!(previous, Some(DistanceControl::Normal), "for the revert");
    assert!(written && result.is_ok());
    assert_eq!(mock.control_unit().0, DistanceControl::Low as u8);
    assert_eq!(
        control_unit.map(|c| c.dcu),
        Some(DistanceControl::Low as u8),
        "read back after the write"
    );
}

#[test]
fn distance_click_on_an_unreadable_mouse_writes_nothing() {
    let mock = Arc::new(MockNyth::new());
    mock.unplug();
    let Outcome::Distance {
        previous,
        written,
        result,
        ..
    } = run(
        &mock,
        Job::SetDistance {
            target: DistanceControl::Low,
            only_if_changed: true,
        },
        &Cell::new(Vec::new()),
    )
    else {
        panic!()
    };
    assert_eq!(previous, None);
    assert!(!written);
    assert!(result.is_ok(), "nothing attempted, nothing failed");
}

#[test]
fn distance_revert_writes_unconditionally() {
    let mock = Arc::new(MockNyth::new());
    let Outcome::Distance {
        previous, written, ..
    } = run(
        &mock,
        Job::SetDistance {
            target: DistanceControl::Normal,
            only_if_changed: false,
        },
        &Cell::new(Vec::new()),
    )
    else {
        panic!()
    };
    assert_eq!(previous, None, "no pre-read");
    assert!(written);
    assert_eq!(written_reports(&mock), [ReportId::ControlUnit as u8]);
}

#[test]
fn tcu_steps_send_their_action_and_read_back() {
    let mock = Arc::new(MockNyth::new());
    for (op, action, tcu) in [
        (TcuOp::Start, TcuAction::Start, 1),
        (TcuOp::Cancel, TcuAction::Cancel, 1),
        (TcuOp::Start, TcuAction::Start, 1),
        (TcuOp::Accept, TcuAction::Accept, 1),
        (TcuOp::Off, TcuAction::Off, 0),
    ] {
        let Outcome::Tcu {
            op: got,
            result,
            control_unit,
        } = run(&mock, Job::Tcu(op), &Cell::new(Vec::new()))
        else {
            panic!()
        };
        assert_eq!((got, result), (op, Ok(())));
        assert_eq!(mock.control_unit().2, action as u8, "{op:?}");
        assert_eq!(control_unit.map(|c| c.tcu), Some(tcu), "{op:?}");
    }
}

#[test]
fn every_job_holds_the_device_lock() {
    let mock = Arc::new(MockNyth::new());
    let settings = mock.settings(0);
    let buttons = mock.buttons(0);
    for job in [
        Job::Load,
        Job::PollActiveProfile,
        Job::Activate(1),
        Job::WriteSettings {
            index: 0,
            settings,
            reactivate: true,
        },
        Job::WriteButtons {
            index: 0,
            buttons,
            reactivate: true,
        },
        Job::SetDistance {
            target: DistanceControl::Low,
            only_if_changed: true,
        },
        Job::Tcu(TcuOp::Off),
    ] {
        run(&mock, job, &Cell::new(Vec::new()));
    }
    for op in mock.ops() {
        if let Op::Read { locked, .. } | Op::Write { locked, .. } = op {
            assert!(locked, "ioctl outside the lock: {op:?}");
        }
    }
}

// ── Worker thread ───────────────────────────────────────────────────

/// Wait (bounded) for the worker's next outcome.
fn next<C: Send + 'static>(worker: &mut Worker<C>) -> (C, Outcome) {
    for _ in 0..500 {
        if let Some(out) = worker.try_recv() {
            return out;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("worker did not answer within 5 s");
}

#[test]
fn worker_runs_jobs_in_order_and_returns_their_tags() {
    let mock = Arc::new(MockNyth::new());
    let wakes = Arc::new(Mutex::new(0));
    let notices = Arc::new(Mutex::new(Vec::new()));
    let (m, w, n) = (Arc::clone(&mock), Arc::clone(&wakes), Arc::clone(&notices));
    let mut worker = Worker::spawn(
        move || shared(&m),
        move |p| n.lock().unwrap().push(p),
        move || *w.lock().unwrap() += 1,
    );

    worker.submit(Job::Activate(2), "first");
    worker.submit(Job::PollActiveProfile, "second");
    worker.submit(Job::Activate(0), "third");
    assert!(worker.in_flight() <= 3);

    let (tag, out) = next(&mut worker);
    assert_eq!(tag, "first");
    assert!(matches!(
        out,
        Outcome::Activated {
            index: 2,
            result: Ok(())
        }
    ));
    let (tag, out) = next(&mut worker);
    assert_eq!(tag, "second");
    assert!(
        matches!(out, Outcome::ActiveProfile(Ok(2))),
        "the poll sees the switch queued before it"
    );
    let (tag, _) = next(&mut worker);
    assert_eq!(tag, "third");

    assert_eq!(worker.in_flight(), 0);
    assert!(worker.try_recv().is_none());
    assert_eq!(*wakes.lock().unwrap(), 3, "one wake per outcome");
    assert_eq!(*notices.lock().unwrap(), [3, 1]);
    assert_eq!(mock.active_profile(), 0);
}

#[test]
fn worker_survives_an_unplugged_mouse() {
    // Each job connects anew: a missing mouse fails that job only, and
    // the worker carries on once it is back.
    let present = Arc::new(Mutex::new(false));
    let mock = Arc::new(MockNyth::new());
    let (p, m) = (Arc::clone(&present), Arc::clone(&mock));
    let mut worker = Worker::spawn(
        move || {
            if *p.lock().unwrap() {
                shared(&m)
            } else {
                Err(HidError::DeviceNotFound.into())
            }
        },
        ignore,
        || {},
    );

    worker.submit(Job::Load, ());
    assert!(matches!(next(&mut worker).1, Outcome::Loaded(Err(_))));

    *present.lock().unwrap() = true;
    worker.submit(Job::Load, ());
    assert!(matches!(next(&mut worker).1, Outcome::Loaded(Ok(_))));
}
