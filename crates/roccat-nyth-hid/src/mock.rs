//! A simulated Roccat Nyth for tests that run without a mouse attached.
//!
//! Enabled by the `mock` cargo feature (and always inside this crate's own
//! tests), so it never ships in release binaries. Other crates opt in from
//! `[dev-dependencies]`:
//!
//! ```toml
//! roccat-nyth-hid = { path = "../roccat-nyth-hid", features = ["mock"] }
//! ```
//!
//! [`MockNyth`] implements [`Transport`], so the real protocol code
//! (`hidraw::select`, `hidraw::check_write`, the whole `NythDevice` API)
//! runs against it unchanged. It models the protocol as roccat-tools
//! drives it, not undocumented device internals:
//!
//! - five profiles of settings, buttons and button-set presets, the active
//!   profile, firmware version, driver mode and the TCU/DCU control unit;
//! - `select` (a control-register write with request `0x80`/`0x90`/`0xa0`)
//!   arms which profile the next settings/buttons/button-set read returns,
//!   and reading one of those without a selection is refused;
//! - every control-register read pops the next scripted status, defaulting
//!   to OK, so the write-then-verify handshake can be steered through
//!   BUSY, INVALID or CRITICAL;
//! - writes of a known report with the wrong length, unknown report IDs and
//!   reads into a wrongly sized buffer fail with an ioctl error, so a
//!   protocol bug in the code under test shows up instead of passing
//!   silently. (What the real device does with such traffic is undefined.)
//!
//! Every lock, unlock, read, write and sleep is recorded in order with the
//! lock state at that moment ([`MockNyth::ops`]), so tests can assert whole
//! sequences, e.g. that a select and the read it arms happen under one
//! lock. Time is virtual: [`Transport::sleep`] advances a counter instead
//! of blocking, so busy back-off and timeouts cost no wall time.
//!
//! Faults can be injected: a stuck-busy device, an unplugged device
//! (`ENODEV` on every ioctl), a one-shot ioctl failure, a reply carrying
//! another profile's data (the selection race the echoed profile index
//! guards against) and a corrupted settings checksum.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// Re-exported so callers of [`MockNyth::fail_next_ioctl`] and tests that
/// match `Error::Ioctl` need no direct `nix` dependency.
pub use nix::errno::Errno;

use crate::device::NythDeviceInfo;
use crate::error::{ControlStatus, Error, Result};
use crate::protocol::*;
use crate::transport::{Transport, check_report_len};

/// The path a [`MockNyth`] reports for itself.
pub const MOCK_PATH: &str = "/dev/hidraw-mock";

/// Firmware byte a fresh [`MockNyth`] reports (renders as "1.10").
pub const MOCK_FIRMWARE: u8 = 110;

/// One recorded interaction with the simulated device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Op {
    /// The exclusive lock was taken.
    Lock,
    /// The exclusive lock was released.
    Unlock,
    /// A feature report read, with whether the lock was held at the time.
    Read {
        report_id: u8,
        len: usize,
        locked: bool,
    },
    /// A feature report write (full bytes), with the lock state.
    Write { bytes: Vec<u8>, locked: bool },
    /// A protocol wait, in virtual time.
    Sleep(Duration),
}

#[derive(Debug)]
struct State {
    active_profile: u8,
    settings: [ProfileSettings; NYTH_PROFILE_NUM as usize],
    buttons: [ProfileButtons; NYTH_PROFILE_NUM as usize],
    button_sets: [ButtonSet; NYTH_PROFILE_NUM as usize],
    firmware: u8,
    driver_mode: u8,
    dcu: u8,
    tcu: u8,
    tcu_action: u8,
    /// (request, profile) armed by the last select.
    selection: Option<(u8, u8)>,
    statuses: VecDeque<ControlStatus>,
    stuck_busy: bool,
    unplugged: bool,
    fail_next: Option<Errno>,
    reply_profile_once: Option<u8>,
    lock_depth: u32,
    ops: Vec<Op>,
    clock: Duration,
}

/// A simulated Roccat Nyth. See the [module docs](self).
///
/// All methods take `&self` and the type is `Send + Sync`, so one
/// simulated mouse can be shared between threads the way a real device
/// node is shared between processes: [`Transport::lock`] is exclusive
/// across threads.
#[derive(Debug)]
pub struct MockNyth {
    state: Mutex<State>,
    /// Held by a [`MockGuard`] for exclusivity, like `flock` on the node.
    exclusive: Mutex<()>,
    epoch: Instant,
}

impl Default for MockNyth {
    fn default() -> Self {
        Self::new()
    }
}

fn factory_settings(profile: u8) -> ProfileSettings {
    let mut s: ProfileSettings = bytemuck::pod_read_unaligned(&ProfileSettings::DEFAULT_BYTES);
    s.finalize(profile);
    s
}

fn factory_buttons(profile: u8) -> ProfileButtons {
    let mut b: ProfileButtons = bytemuck::Zeroable::zeroed();
    b.finalize(profile);
    b
}

fn factory_button_set(profile: u8) -> ButtonSet {
    let mut set: ButtonSet = bytemuck::Zeroable::zeroed();
    set.report_id = ReportId::ButtonSet as u8;
    set.size = ButtonSet::SIZE as u8;
    set.profile_index = profile;
    let name = format!("Preset {}", profile + 1);
    set.name[..name.len()].copy_from_slice(name.as_bytes());
    set
}

fn status_byte(status: ControlStatus) -> u8 {
    match status {
        ControlStatus::Ok => 1,
        ControlStatus::Invalid => 2,
        ControlStatus::Busy => 3,
        ControlStatus::Critical => 4,
        ControlStatus::Unknown(v) => v,
    }
}

fn ioctl_err(operation: &'static str, errno: Errno) -> Error {
    Error::Ioctl {
        operation,
        source: errno,
    }
}

impl MockNyth {
    /// A connected mouse in its factory state: profile 1 active, default
    /// settings on every profile, all buttons zeroed, driver mode off,
    /// firmware [`MOCK_FIRMWARE`].
    pub fn new() -> Self {
        Self {
            state: Mutex::new(State {
                active_profile: 0,
                settings: std::array::from_fn(|i| factory_settings(i as u8)),
                buttons: std::array::from_fn(|i| factory_buttons(i as u8)),
                button_sets: std::array::from_fn(|i| factory_button_set(i as u8)),
                firmware: MOCK_FIRMWARE,
                driver_mode: DeviceStateReport::STATE_OFF,
                dcu: DistanceControl::Normal as u8,
                tcu: 0,
                tcu_action: TcuAction::Off as u8,
                selection: None,
                statuses: VecDeque::new(),
                stuck_busy: false,
                unplugged: false,
                fail_next: None,
                reply_profile_once: None,
                lock_depth: 0,
                ops: Vec::new(),
                clock: Duration::ZERO,
            }),
            exclusive: Mutex::new(()),
            epoch: Instant::now(),
        }
    }

    /// Device info describing this simulated mouse, for constructing a
    /// high-level handle around it.
    pub fn device_info(&self) -> NythDeviceInfo {
        NythDeviceInfo {
            hidraw_path: PathBuf::from(MOCK_PATH),
            product_id: USB_PID_NYTH_BLACK,
            name: "Roccat Nyth (simulated)".to_string(),
            interface_number: Some(0),
        }
    }

    fn st(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    // ── Fault injection and scripting ───────────────────────────────

    /// Queue control-register statuses, returned by the following control
    /// reads in order. Once the queue is empty every read reports OK.
    pub fn script_statuses(&self, statuses: &[ControlStatus]) {
        self.st().statuses.extend(statuses.iter().copied());
    }

    /// Make every control-register read report BUSY (a half-hung device).
    pub fn set_stuck_busy(&self, stuck: bool) {
        self.st().stuck_busy = stuck;
    }

    /// Simulate the mouse being unplugged: every ioctl from now on fails
    /// with `ENODEV`, as hidraw does for a vanished device. The lock still
    /// works, as `flock` on an already open node does.
    pub fn unplug(&self) {
        self.st().unplugged = true;
    }

    /// Fail the next read or write ioctl with `errno`.
    pub fn fail_next_ioctl(&self, errno: Errno) {
        self.st().fail_next = Some(errno);
    }

    /// Make the next select-armed read return `profile`'s report instead of
    /// the selected one: what a client sees when another program re-points
    /// the selection between its select and its read.
    pub fn reply_with_profile_once(&self, profile: u8) {
        self.st().reply_profile_once = Some(profile);
    }

    /// Corrupt the stored settings checksum of `profile`.
    pub fn corrupt_settings_checksum(&self, profile: u8) {
        let mut st = self.st();
        let s = &mut st.settings[profile as usize];
        let mut bytes = bytemuck::bytes_of(s).to_vec();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        *s = bytemuck::pod_read_unaligned(&bytes);
    }

    // ── Seeding and inspection ──────────────────────────────────────

    /// Store `settings` as `profile`'s settings verbatim (not finalised).
    pub fn set_settings(&self, profile: u8, settings: ProfileSettings) {
        self.st().settings[profile as usize] = settings;
    }

    /// Set the active profile directly, as the mouse's own profile button
    /// would.
    pub fn set_active_profile(&self, profile: u8) {
        self.st().active_profile = profile;
    }

    /// The active profile index (0-4).
    pub fn active_profile(&self) -> u8 {
        self.st().active_profile
    }

    /// The settings stored for `profile`, exactly as last written.
    pub fn settings(&self, profile: u8) -> ProfileSettings {
        self.st().settings[profile as usize]
    }

    /// The button mappings stored for `profile`, exactly as last written.
    pub fn buttons(&self, profile: u8) -> ProfileButtons {
        self.st().buttons[profile as usize]
    }

    /// The device-state byte (driver mode on or off).
    pub fn driver_mode(&self) -> u8 {
        self.st().driver_mode
    }

    /// The control unit as (dcu, tcu, last tcu action).
    pub fn control_unit(&self) -> (u8, u8, u8) {
        let st = self.st();
        (st.dcu, st.tcu, st.tcu_action)
    }

    /// Everything recorded so far, in order.
    pub fn ops(&self) -> Vec<Op> {
        self.st().ops.clone()
    }

    /// Return the recorded operations and start a fresh record.
    pub fn take_ops(&self) -> Vec<Op> {
        std::mem::take(&mut self.st().ops)
    }

    /// The writes recorded so far, as raw bytes.
    pub fn writes(&self) -> Vec<Vec<u8>> {
        self.st()
            .ops
            .iter()
            .filter_map(|op| match op {
                Op::Write { bytes, .. } => Some(bytes.clone()),
                _ => None,
            })
            .collect()
    }

    /// Total virtual time spent in protocol waits.
    pub fn elapsed(&self) -> Duration {
        self.st().clock
    }

    /// Whether the exclusive lock is currently held.
    pub fn is_locked(&self) -> bool {
        self.st().lock_depth > 0
    }

    // ── Device behaviour ────────────────────────────────────────────

    fn reply(st: &mut State, report_id: u8) -> std::result::Result<Vec<u8>, Errno> {
        let armed = |st: &mut State, request: ControlRequest| -> std::result::Result<u8, Errno> {
            match st.selection {
                Some((r, p)) if r == request as u8 => Ok(st.reply_profile_once.take().unwrap_or(p)),
                _ => Err(Errno::EPROTO),
            }
        };
        let bytes = match report_id {
            id if id == ReportId::Control as u8 => {
                let status = if st.stuck_busy {
                    ControlStatus::Busy
                } else {
                    st.statuses.pop_front().unwrap_or(ControlStatus::Ok)
                };
                vec![id, status_byte(status), 0]
            }
            id if id == ReportId::Profile as u8 => {
                bytemuck::bytes_of(&ProfileReport::new(st.active_profile, NYTH_PROFILE_NUM))
                    .to_vec()
            }
            id if id == ReportId::ProfileSettings as u8 => {
                let p = armed(st, ControlRequest::ProfileSettings)?;
                bytemuck::bytes_of(&st.settings[p as usize]).to_vec()
            }
            id if id == ReportId::ProfileButtons as u8 => {
                let p = armed(st, ControlRequest::ProfileButtons)?;
                bytemuck::bytes_of(&st.buttons[p as usize]).to_vec()
            }
            id if id == ReportId::ButtonSet as u8 => {
                let p = armed(st, ControlRequest::ButtonSetPreset)?;
                bytemuck::bytes_of(&st.button_sets[p as usize]).to_vec()
            }
            id if id == ReportId::Info as u8 => bytemuck::bytes_of(&InfoReport {
                report_id: id,
                size: InfoReport::SIZE as u8,
                firmware_or_function: st.firmware,
                unknown1: 0,
                unknown2: 0,
                unknown3: 0,
            })
            .to_vec(),
            id if id == ReportId::DeviceState as u8 => {
                bytemuck::bytes_of(&DeviceStateReport::new(st.driver_mode)).to_vec()
            }
            id if id == ReportId::ControlUnit as u8 => {
                let mut r = ControlUnitReport::new(st.dcu, st.tcu, st.tcu_action);
                r.report_id = id;
                bytemuck::bytes_of(&r).to_vec()
            }
            _ => return Err(Errno::EPROTO),
        };
        Ok(bytes)
    }

    /// Apply a write. Returns `Err` for traffic the device cannot parse;
    /// out-of-range indices are answered through the control register
    /// (INVALID on the next status read), as a parsed-but-refused
    /// command would be.
    fn apply(st: &mut State, buf: &[u8]) -> std::result::Result<(), Errno> {
        let expect = |len: usize| {
            if buf.len() == len {
                Ok(())
            } else {
                Err(Errno::EINVAL)
            }
        };
        let refuse = |st: &mut State| st.statuses.push_front(ControlStatus::Invalid);
        let in_range = |p: u8| p < NYTH_PROFILE_NUM;
        match buf[0] {
            id if id == ReportId::Control as u8 => {
                expect(std::mem::size_of::<ControlReport>())?;
                let (value, request) = (buf[1], buf[2]);
                let selects = [
                    ControlRequest::ProfileSettings as u8,
                    ControlRequest::ProfileButtons as u8,
                    ControlRequest::ButtonSetPreset as u8,
                ];
                if selects.contains(&request) {
                    let profile = value & 0x0f;
                    if in_range(profile) {
                        st.selection = Some((request, profile));
                    } else {
                        refuse(st);
                    }
                }
            }
            id if id == ReportId::Profile as u8 => {
                expect(ProfileReport::SIZE)?;
                if in_range(buf[2]) {
                    st.active_profile = buf[2];
                } else {
                    refuse(st);
                }
            }
            id if id == ReportId::ProfileSettings as u8 => {
                expect(ProfileSettings::SIZE)?;
                if in_range(buf[2]) {
                    st.settings[buf[2] as usize] = bytemuck::pod_read_unaligned(buf);
                } else {
                    refuse(st);
                }
            }
            id if id == ReportId::ProfileButtons as u8 => {
                expect(ProfileButtons::SIZE)?;
                if in_range(buf[2]) {
                    st.buttons[buf[2] as usize] = bytemuck::pod_read_unaligned(buf);
                } else {
                    refuse(st);
                }
            }
            id if id == ReportId::Info as u8 => {
                expect(InfoReport::SIZE)?;
                if buf[2] == InfoReport::FUNCTION_RESET {
                    st.settings = std::array::from_fn(|i| factory_settings(i as u8));
                    st.buttons = std::array::from_fn(|i| factory_buttons(i as u8));
                }
            }
            id if id == ReportId::DeviceState as u8 => {
                expect(DeviceStateReport::SIZE)?;
                st.driver_mode = buf[2];
            }
            id if id == ReportId::ControlUnit as u8 => {
                expect(ControlUnitReport::SIZE)?;
                if buf[2] != ControlUnitReport::UNCHANGED {
                    st.dcu = buf[2];
                }
                if buf[3] != ControlUnitReport::UNCHANGED {
                    st.tcu = buf[3];
                }
                st.tcu_action = buf[5];
            }
            _ => return Err(Errno::EPROTO),
        }
        Ok(())
    }
}

/// Exclusive access to a [`MockNyth`], released (and recorded) on drop.
#[derive(Debug)]
pub struct MockGuard<'a> {
    mock: &'a MockNyth,
    _exclusive: MutexGuard<'a, ()>,
}

impl Drop for MockGuard<'_> {
    fn drop(&mut self) {
        let mut st = self.mock.st();
        st.lock_depth -= 1;
        st.ops.push(Op::Unlock);
    }
}

impl Transport for MockNyth {
    type Guard<'a> = MockGuard<'a>;

    fn path(&self) -> &str {
        MOCK_PATH
    }

    fn lock(&self) -> Result<MockGuard<'_>> {
        let exclusive = self.exclusive.lock().unwrap_or_else(|e| e.into_inner());
        let mut st = self.st();
        st.lock_depth += 1;
        st.ops.push(Op::Lock);
        Ok(MockGuard {
            mock: self,
            _exclusive: exclusive,
        })
    }

    fn read_feature_report(&self, report_id: u8, buf: &mut [u8]) -> Result<()> {
        const OP: &str = "HIDIOCGFEATURE";
        // Same gate as the real device: a bad length never reaches it.
        check_report_len(buf.len())?;
        let mut st = self.st();
        let locked = st.lock_depth > 0;
        st.ops.push(Op::Read {
            report_id,
            len: buf.len(),
            locked,
        });
        if st.unplugged {
            return Err(ioctl_err(OP, Errno::ENODEV));
        }
        if let Some(errno) = st.fail_next.take() {
            return Err(ioctl_err(OP, errno));
        }
        let bytes = Self::reply(&mut st, report_id).map_err(|e| ioctl_err(OP, e))?;
        if bytes.len() != buf.len() {
            return Err(ioctl_err(OP, Errno::EINVAL));
        }
        buf.copy_from_slice(&bytes);
        Ok(())
    }

    fn write_feature_report(&self, buf: &[u8]) -> Result<()> {
        const OP: &str = "HIDIOCSFEATURE";
        check_report_len(buf.len())?;
        let mut st = self.st();
        let locked = st.lock_depth > 0;
        st.ops.push(Op::Write {
            bytes: buf.to_vec(),
            locked,
        });
        if st.unplugged {
            return Err(ioctl_err(OP, Errno::ENODEV));
        }
        if let Some(errno) = st.fail_next.take() {
            return Err(ioctl_err(OP, errno));
        }
        if buf.is_empty() {
            return Err(ioctl_err(OP, Errno::EINVAL));
        }
        Self::apply(&mut st, buf).map_err(|e| ioctl_err(OP, e))
    }

    fn sleep(&self, duration: Duration) {
        let mut st = self.st();
        st.clock += duration;
        st.ops.push(Op::Sleep(duration));
    }

    fn now(&self) -> Instant {
        self.epoch + self.st().clock
    }
}

#[cfg(test)]
mod tests {
    //! The handshake helpers in `hidraw` against the simulated device.
    use super::*;
    use crate::hidraw;

    const fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn sleeps(mock: &MockNyth) -> Vec<Duration> {
        mock.ops()
            .into_iter()
            .filter_map(|op| match op {
                Op::Sleep(d) => Some(d),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn bad_report_lengths_are_errors_and_never_reach_the_device() {
        let mock = MockNyth::new();
        let too_big = vec![0u8; crate::transport::MAX_REPORT_SIZE + 1];
        for result in [
            mock.read_feature_report(0x06, &mut []),
            mock.read_feature_report(0x06, &mut too_big.clone()),
            mock.write_feature_report(&[]),
            mock.write_feature_report(&too_big),
        ] {
            assert!(
                matches!(result, Err(Error::ReportSize { max: 2048, .. })),
                "{result:?}"
            );
        }
        assert!(mock.ops().is_empty(), "nothing may reach the device");
        // The limit itself passes the gate and reaches the device.
        let mut max = vec![0u8; crate::transport::MAX_REPORT_SIZE];
        let _ = mock.read_feature_report(0x06, &mut max);
        assert_eq!(mock.ops().len(), 1);
    }

    #[test]
    fn mock_is_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<MockNyth>();
    }

    #[test]
    fn check_write_waits_once_when_device_is_ready() {
        let mock = MockNyth::new();
        hidraw::check_write(&mock, 150, 200).unwrap();
        assert_eq!(sleeps(&mock), [ms(150)]);
    }

    #[test]
    fn check_write_backs_off_while_busy() {
        let mock = MockNyth::new();
        mock.script_statuses(&[ControlStatus::Busy, ControlStatus::Busy]);
        hidraw::check_write(&mock, 150, 200).unwrap();
        // Initial wait, then a growing back-off: 200, 400.
        assert_eq!(sleeps(&mock), [ms(150), ms(200), ms(400)]);
    }

    #[test]
    fn check_write_gives_up_on_a_stuck_device_without_real_waiting() {
        let mock = MockNyth::new();
        mock.set_stuck_busy(true);
        let wall = Instant::now();
        let err = hidraw::check_write(&mock, 150, 200).unwrap_err();
        assert!(matches!(err, Error::BusyTimeout { .. }), "{err}");
        // Bounded by the five-second budget, in virtual time only.
        assert!(
            mock.elapsed() < Duration::from_secs(6),
            "{:?}",
            mock.elapsed()
        );
        assert!(
            mock.elapsed() >= Duration::from_secs(4),
            "{:?}",
            mock.elapsed()
        );
        assert!(wall.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn check_write_surfaces_error_statuses() {
        for (status, expected) in [
            (ControlStatus::Critical, ControlStatus::Critical),
            (ControlStatus::Invalid, ControlStatus::Invalid),
            (ControlStatus::Unknown(0x42), ControlStatus::Unknown(0x42)),
        ] {
            let mock = MockNyth::new();
            mock.script_statuses(&[status]);
            match hidraw::check_write(&mock, 150, 200) {
                Err(Error::DeviceStatus(got)) => assert_eq!(got, expected),
                other => panic!("{status:?}: expected DeviceStatus, got {other:?}"),
            }
        }
    }

    #[test]
    fn select_writes_the_control_report_and_arms_the_read() {
        let mock = MockNyth::new();
        hidraw::select(&mock, 3, 0, ControlRequest::ProfileSettings as u8).unwrap();
        assert_eq!(mock.writes(), [vec![0x04, 3, 0x80]]);
        let s: ProfileSettings = hidraw::read_struct(&mock, ReportId::ProfileSettings).unwrap();
        assert_eq!(s.profile_index, 3);
    }

    #[test]
    fn armed_reads_without_a_select_are_refused() {
        let mock = MockNyth::new();
        let err =
            hidraw::read_struct::<ProfileSettings>(&mock, ReportId::ProfileSettings).unwrap_err();
        assert!(matches!(
            err,
            Error::Ioctl {
                source: Errno::EPROTO,
                ..
            }
        ));
    }

    #[test]
    fn malformed_writes_are_refused() {
        let mock = MockNyth::new();
        // A settings report one byte short.
        let short = vec![ReportId::ProfileSettings as u8; ProfileSettings::SIZE - 1];
        assert!(hidraw::write_checked(&mock, &short).is_err());
        // An unknown report ID.
        assert!(hidraw::write_checked(&mock, &[0x7f, 0, 0]).is_err());
    }

    #[test]
    fn out_of_range_profile_is_answered_with_invalid() {
        let mock = MockNyth::new();
        let report = ProfileReport::new(NYTH_PROFILE_NUM, NYTH_PROFILE_NUM);
        let err = hidraw::write_struct(&mock, &report).unwrap_err();
        assert!(matches!(err, Error::DeviceStatus(ControlStatus::Invalid)));
        assert_eq!(mock.active_profile(), 0);
    }

    #[test]
    fn lock_is_exclusive_across_threads() {
        let mock = std::sync::Arc::new(MockNyth::new());
        let guard = mock.lock().unwrap();
        let other = std::sync::Arc::clone(&mock);
        let (tx, rx) = std::sync::mpsc::channel();
        let t = std::thread::spawn(move || {
            let _g = other.lock().unwrap();
            tx.send(()).unwrap();
        });
        // The second locker must still be waiting while we hold the guard.
        assert!(rx.recv_timeout(ms(100)).is_err());
        drop(guard);
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        t.join().unwrap();
        assert!(!mock.is_locked());
    }
}
