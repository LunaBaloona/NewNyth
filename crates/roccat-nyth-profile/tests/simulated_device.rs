//! `NythDevice` end to end against a simulated mouse.
//!
//! These run the real profile API and the real hidraw handshake code; only
//! the device node is replaced by `MockNyth`. They pin the protocol
//! sequences (what is written, in which order, under which lock), the
//! guarantees the API makes (finalised headers and checksums, rejected
//! cross-profile replies) and how failures surface (busy, error statuses,
//! an unplugged mouse), none of which CI could check without hardware.

use std::sync::Arc;
use std::time::Duration;

use roccat_nyth_hid::error::{ControlStatus, Error as HidError};
use roccat_nyth_hid::mock::{Errno, MockNyth, Op};
use roccat_nyth_profile::protocol::*;
use roccat_nyth_profile::{Error, NythDevice};

fn device() -> NythDevice<MockNyth> {
    let mock = MockNyth::new();
    let info = mock.device_info();
    NythDevice::with_transport(mock, info)
}

fn mock(nyth: &NythDevice<MockNyth>) -> &MockNyth {
    nyth.transport()
}

/// Every read and write happened under the lock, locks never nested, and
/// every lock was released again.
fn assert_lock_discipline(ops: &[Op]) {
    let mut depth = 0;
    for (i, op) in ops.iter().enumerate() {
        match op {
            Op::Lock => {
                depth += 1;
                assert_eq!(depth, 1, "nested lock at op {i}: {ops:#?}");
            }
            Op::Unlock => {
                depth -= 1;
                assert_eq!(depth, 0, "unlock without lock at op {i}: {ops:#?}");
            }
            Op::Read { locked, .. } | Op::Write { locked, .. } => {
                assert!(*locked, "ioctl outside the lock at op {i}: {ops:#?}");
            }
            Op::Sleep(_) => {}
        }
    }
    assert_eq!(depth, 0, "lock left held: {ops:#?}");
}

fn is_hid(err: &Error, pred: impl Fn(&HidError) -> bool) -> bool {
    matches!(err, Error::Hid(e) if pred(e))
}

const fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

// ── Reads ───────────────────────────────────────────────────────────

#[test]
fn fresh_device_reports_its_factory_state() {
    let nyth = device();
    assert_eq!(nyth.read_firmware_version().unwrap(), "1.10");
    assert_eq!(nyth.read_active_profile().unwrap(), 0);
    let defaults: ProfileSettings = bytemuck::pod_read_unaligned(&ProfileSettings::DEFAULT_BYTES);
    for p in 0..NYTH_PROFILE_NUM {
        let s = nyth.read_profile_settings(p).unwrap();
        assert_eq!(s.profile_index, p);
        assert!(s.validate_checksum(), "profile {p}");
        for level in 0..NYTH_CPI_LEVELS_NUM {
            assert_eq!(s.cpi_level(level), defaults.cpi_level(level));
        }
        assert_eq!(nyth.read_profile_buttons(p).unwrap().profile_index, p);
        let set = nyth.read_button_set(p).unwrap();
        assert_eq!(set.name_str(), format!("Preset {}", p + 1));
    }
    assert_lock_discipline(&mock(&nyth).ops());
}

#[test]
fn settings_read_is_one_select_then_read_under_one_lock() {
    let nyth = device();
    nyth.read_profile_settings(2).unwrap();
    assert_eq!(
        mock(&nyth).ops(),
        [
            Op::Lock,
            Op::Write {
                bytes: vec![
                    ReportId::Control as u8,
                    2,
                    ControlRequest::ProfileSettings as u8
                ],
                locked: true,
            },
            Op::Sleep(ms(150)),
            Op::Read {
                report_id: ReportId::Control as u8,
                len: 3,
                locked: true,
            },
            Op::Read {
                report_id: ReportId::ProfileSettings as u8,
                len: ProfileSettings::SIZE,
                locked: true,
            },
            Op::Unlock,
        ]
    );
}

#[test]
fn every_operation_keeps_its_ioctls_inside_one_lock() {
    let nyth = device();
    let mut s = nyth.read_profile_settings(1).unwrap();
    nyth.write_profile_settings(1, &mut s).unwrap();
    let mut b = nyth.read_profile_buttons(1).unwrap();
    nyth.write_profile_buttons(1, &mut b).unwrap();
    nyth.read_button_set(1).unwrap();
    nyth.write_active_profile(1).unwrap();
    nyth.read_active_profile().unwrap();
    nyth.read_firmware_version().unwrap();
    nyth.enable_driver_mode().unwrap();
    nyth.disable_driver_mode().unwrap();
    nyth.read_control_unit().unwrap();
    nyth.write_distance_control(DistanceControl::Low).unwrap();
    nyth.write_tracking_control_start().unwrap();
    nyth.write_tracking_control_accept().unwrap();
    nyth.write_tracking_control_cancel().unwrap();
    nyth.write_tracking_control_off().unwrap();
    nyth.reset_to_defaults().unwrap();
    assert_lock_discipline(&mock(&nyth).ops());
}

// ── Writes ──────────────────────────────────────────────────────────

#[test]
fn active_profile_round_trips() {
    let nyth = device();
    nyth.write_active_profile(4).unwrap();
    assert_eq!(mock(&nyth).active_profile(), 4);
    assert_eq!(nyth.read_active_profile().unwrap(), 4);
}

#[test]
fn out_of_range_profiles_are_rejected_before_touching_the_device() {
    let nyth = device();
    let mut s = nyth.read_profile_settings(0).unwrap();
    let mut b = nyth.read_profile_buttons(0).unwrap();
    mock(&nyth).take_ops();

    let bad = NYTH_PROFILE_NUM;
    assert!(matches!(
        nyth.write_active_profile(bad),
        Err(Error::ProfileOutOfRange(5))
    ));
    assert!(matches!(
        nyth.read_profile_settings(bad),
        Err(Error::ProfileOutOfRange(5))
    ));
    assert!(matches!(
        nyth.write_profile_settings(bad, &mut s),
        Err(Error::ProfileOutOfRange(5))
    ));
    assert!(matches!(
        nyth.read_profile_buttons(bad),
        Err(Error::ProfileOutOfRange(5))
    ));
    assert!(matches!(
        nyth.write_profile_buttons(bad, &mut b),
        Err(Error::ProfileOutOfRange(5))
    ));
    assert!(matches!(
        nyth.read_button_set(bad),
        Err(Error::ProfileOutOfRange(5))
    ));
    assert_eq!(mock(&nyth).ops(), [], "nothing may reach the device");
}

#[test]
fn settings_write_finalizes_header_and_checksum() {
    let nyth = device();
    let mut s = nyth.read_profile_settings(0).unwrap();
    // A caller that edits a copy and leaves stale header bytes behind.
    s.set_cpi_level(0, 1600);
    s.report_id = 0;
    s.size = 0;
    s.profile_index = 4;
    nyth.write_profile_settings(2, &mut s).unwrap();

    let stored = mock(&nyth).settings(2);
    assert_eq!(stored.report_id, ReportId::ProfileSettings as u8);
    assert_eq!(stored.size as usize, ProfileSettings::SIZE);
    assert_eq!(stored.profile_index, 2);
    assert!(stored.validate_checksum());
    assert_eq!(stored.cpi_level(0), 1600);
    // The caller's copy is finalised too, so it matches what was sent.
    assert_eq!(bytemuck::bytes_of(&s), bytemuck::bytes_of(&stored));
    // The profile the copy came from is untouched.
    assert_ne!(mock(&nyth).settings(0).cpi_level(0), 1600);
}

#[test]
fn settings_round_trip_independently_per_profile() {
    let nyth = device();
    for p in 0..NYTH_PROFILE_NUM {
        let mut s = nyth.read_profile_settings(p).unwrap();
        s.set_cpi_level(1, 1000 + u16::from(p) * 100);
        nyth.write_profile_settings(p, &mut s).unwrap();
    }
    for p in 0..NYTH_PROFILE_NUM {
        let s = nyth.read_profile_settings(p).unwrap();
        assert_eq!(s.cpi_level(1), 1000 + u16::from(p) * 100, "profile {p}");
    }
}

#[test]
fn buttons_write_finalizes_header_and_round_trips() {
    let nyth = device();
    let mut b = nyth.read_profile_buttons(0).unwrap();
    // Change the first button's payload byte and break the header.
    bytemuck::bytes_of_mut(&mut b)[3] = 0x05;
    b.report_id = 0;
    b.profile_index = 4;
    nyth.write_profile_buttons(3, &mut b).unwrap();

    let stored = mock(&nyth).buttons(3);
    assert_eq!(stored.report_id, ReportId::ProfileButtons as u8);
    assert_eq!(stored.size as usize, ProfileButtons::SIZE);
    assert_eq!(stored.profile_index, 3);
    let back = nyth.read_profile_buttons(3).unwrap();
    assert_eq!(bytemuck::bytes_of(&back)[3], 0x05);
}

#[test]
fn reset_restores_factory_settings() {
    let nyth = device();
    let mut s = nyth.read_profile_settings(1).unwrap();
    s.set_cpi_level(0, 4200);
    nyth.write_profile_settings(1, &mut s).unwrap();
    nyth.reset_to_defaults().unwrap();
    let defaults: ProfileSettings = bytemuck::pod_read_unaligned(&ProfileSettings::DEFAULT_BYTES);
    assert_eq!(
        nyth.read_profile_settings(1).unwrap().cpi_level(0),
        defaults.cpi_level(0)
    );
}

#[test]
fn driver_mode_toggles() {
    let nyth = device();
    nyth.enable_driver_mode().unwrap();
    assert_eq!(mock(&nyth).driver_mode(), DeviceStateReport::STATE_ON);
    nyth.disable_driver_mode().unwrap();
    assert_eq!(mock(&nyth).driver_mode(), DeviceStateReport::STATE_OFF);
}

#[test]
fn distance_and_tracking_controls_leave_each_other_alone() {
    let nyth = device();
    let (_, tcu_before, _) = mock(&nyth).control_unit();

    nyth.write_distance_control(DistanceControl::ExtraLow)
        .unwrap();
    assert_eq!(
        mock(&nyth).control_unit(),
        (
            DistanceControl::ExtraLow as u8,
            tcu_before,
            TcuAction::Off as u8
        )
    );

    let dcu = DistanceControl::ExtraLow as u8;
    for (call, tcu, action) in [
        (
            NythDevice::write_tracking_control_start as fn(&_) -> _,
            1,
            TcuAction::Start,
        ),
        (
            NythDevice::write_tracking_control_accept,
            1,
            TcuAction::Accept,
        ),
        (
            NythDevice::write_tracking_control_cancel,
            1,
            TcuAction::Cancel,
        ),
        (NythDevice::write_tracking_control_off, 0, TcuAction::Off),
    ] {
        call(&nyth).unwrap();
        assert_eq!(
            mock(&nyth).control_unit(),
            (dcu, tcu, action as u8),
            "{action:?}"
        );
    }

    let report = nyth.read_control_unit().unwrap();
    assert_eq!((report.dcu, report.tcu), (dcu, 0));
}

// ── Guarantees under interference ───────────────────────────────────

#[test]
fn a_reply_for_another_profile_is_rejected() {
    // Another program re-pointed the selection between select and read.
    let nyth = device();
    let mismatch = |e: &HidError| {
        matches!(
            e,
            HidError::ProfileMismatch {
                expected: 1,
                got: 3
            }
        )
    };

    mock(&nyth).reply_with_profile_once(3);
    let err = nyth.read_profile_settings(1).unwrap_err();
    assert!(is_hid(&err, mismatch), "{err}");

    mock(&nyth).reply_with_profile_once(3);
    let err = nyth.read_profile_buttons(1).unwrap_err();
    assert!(is_hid(&err, mismatch), "{err}");

    mock(&nyth).reply_with_profile_once(3);
    let err = nyth.read_button_set(1).unwrap_err();
    assert!(is_hid(&err, mismatch), "{err}");

    assert_lock_discipline(&mock(&nyth).ops());
}

#[test]
fn a_corrupt_settings_checksum_is_returned_not_fatal() {
    // Current behaviour: the mismatch is logged and the data still shown,
    // so a user can repair the profile by saving it again.
    let nyth = device();
    mock(&nyth).corrupt_settings_checksum(2);
    let s = nyth.read_profile_settings(2).unwrap();
    assert!(!s.validate_checksum());
}

#[test]
fn concurrent_clients_never_see_each_others_selection() {
    // Four threads share one mouse, each reading a different profile over
    // and over. Without the lock held across select+read, a thread's read
    // would regularly return another thread's selection.
    let nyth = Arc::new(device());
    let workers: Vec<_> = (0..4u8)
        .map(|p| {
            let nyth = Arc::clone(&nyth);
            std::thread::spawn(move || {
                for _ in 0..25 {
                    assert_eq!(nyth.read_profile_settings(p).unwrap().profile_index, p);
                    assert_eq!(nyth.read_profile_buttons(p).unwrap().profile_index, p);
                }
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    assert_lock_discipline(&mock(&nyth).ops());
}

// ── Failure surfacing ───────────────────────────────────────────────

#[test]
fn a_briefly_busy_device_still_completes_the_write() {
    let nyth = device();
    mock(&nyth).script_statuses(&[ControlStatus::Busy, ControlStatus::Busy]);
    nyth.write_active_profile(2).unwrap();
    assert_eq!(mock(&nyth).active_profile(), 2);
    assert_eq!(mock(&nyth).elapsed(), ms(150 + 200 + 400));
}

#[test]
fn a_stuck_device_times_out_and_releases_the_lock() {
    let nyth = device();
    mock(&nyth).set_stuck_busy(true);
    let err = nyth.write_active_profile(2).unwrap_err();
    assert!(
        is_hid(&err, |e| matches!(e, HidError::BusyTimeout { .. })),
        "{err}"
    );
    assert!(!mock(&nyth).is_locked());

    // Once the device recovers, the very next call works.
    mock(&nyth).set_stuck_busy(false);
    nyth.write_active_profile(3).unwrap();
    assert_lock_discipline(&mock(&nyth).ops());
}

#[test]
fn error_statuses_reach_the_caller() {
    for status in [ControlStatus::Critical, ControlStatus::Invalid] {
        let nyth = device();
        mock(&nyth).script_statuses(&[status]);
        let err = nyth.enable_driver_mode().unwrap_err();
        assert!(
            is_hid(
                &err,
                |e| matches!(e, HidError::DeviceStatus(s) if *s == status)
            ),
            "{status:?}: {err}"
        );
    }
}

#[test]
fn a_failed_select_aborts_the_read() {
    let nyth = device();
    mock(&nyth).script_statuses(&[ControlStatus::Critical]);
    assert!(nyth.read_profile_settings(0).is_err());
    let reads_of_settings = mock(&nyth)
        .ops()
        .iter()
        .filter(|op| {
            matches!(op, Op::Read { report_id, .. } if *report_id == ReportId::ProfileSettings as u8)
        })
        .count();
    assert_eq!(reads_of_settings, 0, "must not read after a refused select");
}

#[test]
fn an_unplugged_mouse_fails_every_call_cleanly() {
    let nyth = device();
    mock(&nyth).unplug();
    let enodev = |e: &HidError| {
        matches!(
            e,
            HidError::Ioctl {
                source: Errno::ENODEV,
                ..
            }
        )
    };
    let mut s = bytemuck::pod_read_unaligned(&ProfileSettings::DEFAULT_BYTES);
    let results: Vec<(&str, Error)> = vec![
        (
            "read_active_profile",
            nyth.read_active_profile().unwrap_err(),
        ),
        (
            "write_active_profile",
            nyth.write_active_profile(1).unwrap_err(),
        ),
        (
            "read_profile_settings",
            nyth.read_profile_settings(0).unwrap_err(),
        ),
        (
            "write_profile_settings",
            nyth.write_profile_settings(0, &mut s).unwrap_err(),
        ),
        (
            "read_firmware_version",
            nyth.read_firmware_version().unwrap_err(),
        ),
        ("enable_driver_mode", nyth.enable_driver_mode().unwrap_err()),
        ("read_control_unit", nyth.read_control_unit().unwrap_err()),
    ];
    for (name, err) in &results {
        assert!(is_hid(err, enodev), "{name}: {err}");
    }
    assert!(!mock(&nyth).is_locked());
}

#[test]
fn a_one_off_ioctl_failure_does_not_poison_the_handle() {
    let nyth = device();
    mock(&nyth).fail_next_ioctl(Errno::EIO);
    assert!(nyth.read_active_profile().is_err());
    assert_eq!(nyth.read_active_profile().unwrap(), 0);
}
