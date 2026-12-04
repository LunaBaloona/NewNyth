//! The seam between the Nyth protocol logic and the device it talks to.
//!
//! Everything above this module (the select/check-write handshake in
//! [`crate::hidraw`], the profile API in `roccat-nyth-profile`) needs only
//! four operations from a device: take the exclusive lock, read a feature
//! report, write a feature report, and name itself in errors. [`Transport`]
//! is exactly that, so the same protocol code drives the real hidraw node
//! ([`crate::hidraw::HidrawDevice`]) and the simulated mouse used by the
//! hardware-free test suites (`MockNyth`, behind the `mock` feature).
//!
//! The trait also owns the clock. The handshake sleeps between polls of
//! the control register and gives up on a device that stays busy for too
//! long; routing both through the transport lets a simulated device run
//! those waits on virtual time, so a test of a five-second busy timeout
//! finishes instantly.

use std::time::{Duration, Instant};

use crate::error::{Error, Result};

/// Largest feature report a transport accepts. The largest Nyth report
/// is the 1026-byte macro; the limit leaves headroom.
pub const MAX_REPORT_SIZE: usize = 2048;

/// Reject a report buffer no device could take: empty (there is no byte
/// for the report ID) or over [`MAX_REPORT_SIZE`]. Every transport calls
/// this first, so a bad length is an error, never a panic or an ioctl
/// with a nonsense size.
pub fn check_report_len(len: usize) -> Result<()> {
    if len == 0 || len > MAX_REPORT_SIZE {
        return Err(Error::ReportSize {
            len,
            max: MAX_REPORT_SIZE,
        });
    }
    Ok(())
}

/// A device that speaks Nyth HID feature reports.
///
/// Implementations must give multi-step sequences the same guarantee the
/// real device lock does: while a [`Transport::Guard`] is alive, no other
/// client's reads or writes interleave with the holder's.
pub trait Transport {
    /// Exclusive access token returned by [`Transport::lock`]; access is
    /// released when it is dropped.
    type Guard<'a>
    where
        Self: 'a;

    /// Human-readable name of the device (the hidraw path), for errors
    /// and logs.
    fn path(&self) -> &str;

    /// Acquire exclusive access, blocking until it is free. Hold the
    /// guard across every step of a multi-ioctl sequence.
    fn lock(&self) -> Result<Self::Guard<'_>>;

    /// Read a feature report. `buf[0]` is set to `report_id` and the
    /// device fills the rest; `buf.len()` is the report size.
    fn read_feature_report(&self, report_id: u8, buf: &mut [u8]) -> Result<()>;

    /// Write a feature report. `buf[0]` must already hold the report ID.
    fn write_feature_report(&self, buf: &[u8]) -> Result<()>;

    /// Wait between protocol steps. Real devices sleep the thread.
    fn sleep(&self, duration: Duration) {
        std::thread::sleep(duration);
    }

    /// The current time, for protocol deadlines. Real devices use the
    /// monotonic clock.
    fn now(&self) -> Instant {
        Instant::now()
    }
}
