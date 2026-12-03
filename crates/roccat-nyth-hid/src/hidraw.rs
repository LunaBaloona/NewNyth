//! Low-level Linux hidraw ioctl communication.
//!
//! This module wraps `HIDIOCGFEATURE` (get feature report) and
//! `HIDIOCSFEATURE` (set feature report) — the same ioctls the
//! original C driver uses to read and write mouse configuration.

use std::fs::{File, OpenOptions};
use std::os::unix::io::AsRawFd;

use crate::error::{ControlStatus, Error, Result};
use crate::protocol::{ControlReport, ReportId};
use crate::transport::Transport;

// ─── ioctl definitions ──────────────────────────────────────────────
//
// From <linux/hidraw.h>:
//   #define HIDIOCGFEATURE(len)  _IOC(_IOC_WRITE|_IOC_READ, 'H', 0x07, len)
//   #define HIDIOCSFEATURE(len)  _IOC(_IOC_WRITE|_IOC_READ, 'H', 0x06, len)
//
// nix's ioctl macros use the direction + type + nr + size encoding.
// We define read_write ioctls parameterised by a byte-slice length.

/// Maximum HID feature report size we'll ever send/receive.
/// The largest Nyth report is the macro at 1026 bytes; round up.
const MAX_REPORT_SIZE: usize = 2048;

// Linux ioctl number encoding:
//   _IOC(dir, type, nr, size) = (dir << 30) | (size << 16) | (type << 8) | nr
// HIDIOCGFEATURE(len) = _IOC(_IOC_WRITE|_IOC_READ, 'H', 0x07, len)
// HIDIOCSFEATURE(len) = _IOC(_IOC_WRITE|_IOC_READ, 'H', 0x06, len)
const IOC_READ: u32 = 2;
const IOC_WRITE: u32 = 1;

const fn ioc(dir: u32, ty: u32, nr: u32, size: u32) -> nix::libc::c_ulong {
    ((dir << 30) | (size << 16) | (ty << 8) | nr) as nix::libc::c_ulong
}

fn hidiocgfeature_nr(len: usize) -> nix::libc::c_ulong {
    ioc(IOC_WRITE | IOC_READ, b'H' as u32, 0x07, len as u32)
}

fn hidiocsfeature_nr(len: usize) -> nix::libc::c_ulong {
    ioc(IOC_WRITE | IOC_READ, b'H' as u32, 0x06, len as u32)
}

// ─── HidrawDevice ───────────────────────────────────────────────────

/// A handle to an open hidraw file descriptor for one HID interface
/// endpoint of the Nyth.
///
/// Nyth ioctls form stateful sequences: a `select` decides what the
/// *next* read returns, and every write must be followed by a control
/// register check. Another process running its own sequence in between
/// corrupts both, so multi-ioctl operations must hold [`Self::lock`]
/// across all of their steps.
#[derive(Debug)]
pub struct HidrawDevice {
    file: File,
    path: String,
}

impl HidrawDevice {
    /// Open a hidraw device node (e.g. `/dev/hidraw3`).
    pub fn open(path: &str) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|e| Error::DeviceOpen {
                path: path.to_string(),
                source: e,
            })?;

        Ok(Self {
            file,
            path: path.to_string(),
        })
    }

    /// The filesystem path this device was opened from.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// Acquire the exclusive device lock (blocks until it is free).
    ///
    /// The lock is an advisory `flock` on the device node, so it
    /// serializes every NewNyth process that opens the mouse through
    /// this crate (daemon, GUI, CLI). Tools that issue raw ioctls without
    /// flock (e.g. roccat-tools) are not stopped by it.
    ///
    /// Multi-ioctl operations (select + read, write + control check)
    /// must hold the returned guard across all of their steps.
    pub fn lock(&self) -> Result<DeviceGuard<'_>> {
        let rc = unsafe { nix::libc::flock(self.file.as_raw_fd(), nix::libc::LOCK_EX) };
        if rc != 0 {
            return Err(Error::Lock {
                path: self.path.clone(),
                source: nix::Error::last(),
            });
        }
        Ok(DeviceGuard {
            file: &self.file,
            path: &self.path,
        })
    }

    /// Non-blocking variant of [`Self::lock`]: returns `Ok(None)` when
    /// another process currently holds the device.
    pub fn try_lock(&self) -> Result<Option<DeviceGuard<'_>>> {
        let rc = unsafe {
            nix::libc::flock(
                self.file.as_raw_fd(),
                nix::libc::LOCK_EX | nix::libc::LOCK_NB,
            )
        };
        if rc == 0 {
            return Ok(Some(DeviceGuard {
                file: &self.file,
                path: &self.path,
            }));
        }
        let err = nix::Error::last();
        if err == nix::errno::Errno::EWOULDBLOCK {
            return Ok(None);
        }
        Err(Error::Lock {
            path: self.path.clone(),
            source: err,
        })
    }

    /// Read a HID feature report.
    ///
    /// `report_id` is written into `buf[0]` before the ioctl, and the
    /// device fills the remaining bytes with the report data.
    pub fn read_feature_report(&self, report_id: u8, buf: &mut [u8]) -> Result<()> {
        assert!(!buf.is_empty() && buf.len() <= MAX_REPORT_SIZE);
        buf[0] = report_id;

        let ret = unsafe {
            nix::libc::ioctl(
                self.file.as_raw_fd(),
                hidiocgfeature_nr(buf.len()),
                buf.as_mut_ptr(),
            )
        };

        if ret < 0 {
            return Err(Error::Ioctl {
                operation: "HIDIOCGFEATURE",
                source: nix::Error::last(),
            });
        }

        log::trace!(
            "HID read  {:02x} ({} bytes) from {}",
            report_id,
            buf.len(),
            self.path
        );
        Ok(())
    }

    /// Write a HID feature report.
    ///
    /// `buf[0]` must already contain the report ID.
    pub fn write_feature_report(&self, buf: &[u8]) -> Result<()> {
        assert!(!buf.is_empty() && buf.len() <= MAX_REPORT_SIZE);

        let ret = unsafe {
            nix::libc::ioctl(
                self.file.as_raw_fd(),
                hidiocsfeature_nr(buf.len()),
                buf.as_ptr(),
            )
        };

        if ret < 0 {
            return Err(Error::Ioctl {
                operation: "HIDIOCSFEATURE",
                source: nix::Error::last(),
            });
        }

        log::trace!(
            "HID write {:02x} ({} bytes) to {}",
            buf[0],
            buf.len(),
            self.path
        );
        Ok(())
    }

    /// Read a feature report and return it as a fixed-size array.
    pub fn read_report<const N: usize>(&self, report_id: u8) -> Result<[u8; N]> {
        let mut buf = [0u8; N];
        self.read_feature_report(report_id, &mut buf)?;
        Ok(buf)
    }

    /// Write a feature report from a fixed-size array.
    pub fn write_report<const N: usize>(&self, buf: &[u8; N]) -> Result<()> {
        self.write_feature_report(buf)
    }
}

/// Exclusive device lock held for a multi-ioctl sequence, released when
/// dropped. Created by [`HidrawDevice::lock`] / [`HidrawDevice::try_lock`].
#[derive(Debug)]
pub struct DeviceGuard<'a> {
    file: &'a File,
    path: &'a str,
}

impl Drop for DeviceGuard<'_> {
    fn drop(&mut self) {
        let rc = unsafe { nix::libc::flock(self.file.as_raw_fd(), nix::libc::LOCK_UN) };
        if rc != 0 {
            log::warn!(
                "flock unlock failed on {}: {}",
                self.path,
                nix::Error::last()
            );
        }
    }
}

impl Transport for HidrawDevice {
    type Guard<'a> = DeviceGuard<'a>;

    fn path(&self) -> &str {
        HidrawDevice::path(self)
    }

    fn lock(&self) -> Result<DeviceGuard<'_>> {
        HidrawDevice::lock(self)
    }

    fn read_feature_report(&self, report_id: u8, buf: &mut [u8]) -> Result<()> {
        HidrawDevice::read_feature_report(self, report_id, buf)
    }

    fn write_feature_report(&self, buf: &[u8]) -> Result<()> {
        HidrawDevice::write_feature_report(self, buf)
    }
}

// ─── Control register helpers ───────────────────────────────────────

/// Poll the device control register until the write is acknowledged.
///
/// This mirrors the original `roccat_check_write()`:
///   1. Sleep `init_wait_ms` (gives the device time to start processing).
///   2. Read the control register in a loop.
///   3. If BUSY, wait `busy_wait_ms` (increasing each retry) and try again.
///   4. If OK, return success.
///   5. If CRITICAL or INVALID, return an error.
///
/// Unlike the original, a device stuck in BUSY cannot pin this call (and
/// with it the exclusive device lock held by the caller) forever: the
/// busy waits are bounded by [`BUSY_BUDGET`] of wall time, after which
/// `Error::BusyTimeout` is returned and callers surface the failure.
/// Real devices clear BUSY within a few hundred milliseconds; the whole
/// budget exists for the pathological case of a half-hung device.
pub fn check_write<T: Transport + ?Sized>(
    dev: &T,
    init_wait_ms: u64,
    busy_wait_ms: u64,
) -> Result<()> {
    /// Maximum wall time spent waiting for a busy device before giving up.
    const BUSY_BUDGET: std::time::Duration = std::time::Duration::from_secs(5);

    dev.sleep(std::time::Duration::from_millis(init_wait_ms));

    let started = dev.now();
    let mut increasing_wait = busy_wait_ms;
    loop {
        let mut buf = [0u8; 3];
        dev.read_feature_report(ReportId::Control as u8, &mut buf)?;
        let status = ControlStatus::from_byte(buf[1]);

        match status {
            ControlStatus::Ok => return Ok(()),
            ControlStatus::Busy => {
                let wait = std::time::Duration::from_millis(increasing_wait);
                let elapsed = dev.now().saturating_duration_since(started);
                if elapsed + wait >= BUSY_BUDGET {
                    return Err(Error::BusyTimeout {
                        waited_ms: elapsed.as_millis() as u64,
                    });
                }
                dev.sleep(wait);
                increasing_wait += busy_wait_ms;
            }
            other => return Err(Error::DeviceStatus(other)),
        }
    }
}

/// Send a select command via the control register, then wait for ACK.
///
/// This tells the device which data to prepare for a subsequent read.
/// Equivalent to the original `nyth_select()`.
///
/// Locking: select + the read it arms must be atomic with respect to
/// other processes. Hold a [`DeviceGuard`] across both steps.
pub fn select<T: Transport + ?Sized>(
    dev: &T,
    profile_index: u8,
    data_index: u8,
    request: u8,
) -> Result<()> {
    let report = ControlReport {
        report_id: ReportId::Control as u8,
        value: data_index | profile_index,
        request,
    };
    dev.write_feature_report(bytemuck::bytes_of(&report))?;
    // The original uses init_wait=150ms, busy_wait=200ms for Nyth.
    check_write(dev, 150, 200)
}

/// Write a feature report and then check the control register.
///
/// This is the standard Nyth write-then-verify pattern from the
/// original `nyth_device_write()`.
pub fn write_checked<T: Transport + ?Sized>(dev: &T, buf: &[u8]) -> Result<()> {
    dev.write_feature_report(buf)?;
    check_write(dev, 150, 200)
}

// ─── Higher-level typed read/write helpers ──────────────────────────

/// Read a typed report struct from the device.
///
/// This handles the select-then-read pattern for reports that require
/// it (profile settings, profile buttons), and direct reads for
/// reports that don't (profile, info, device state).
pub fn read_struct<R: bytemuck::Pod>(
    dev: &(impl Transport + ?Sized),
    report_id: ReportId,
) -> Result<R> {
    let size = std::mem::size_of::<R>();
    let mut buf = vec![0u8; size];
    dev.read_feature_report(report_id as u8, &mut buf)?;
    Ok(*bytemuck::from_bytes(&buf))
}

/// Write a typed report struct to the device with check-write.
pub fn write_struct<R: bytemuck::Pod>(dev: &(impl Transport + ?Sized), data: &R) -> Result<()> {
    write_checked(dev, bytemuck::bytes_of(data))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// The two handles below are opened on a regular file, but the point
    /// under test is the kernel `flock` on the open file description, which
    /// behaves identically for a shared `/dev/hidrawN` node.
    #[test]
    fn device_lock_is_exclusive_across_handles() {
        let mut path = std::env::temp_dir();
        path.push(format!("nyth-hid-lock-{}.test", std::process::id()));
        let path_str = path.to_str().unwrap().to_string();

        // Create a temp file to act as the shared device node.
        {
            let mut f = File::create(&path_str).unwrap();
            f.write_all(b"x").unwrap();
        }

        let a = HidrawDevice::open(&path_str).unwrap();
        let b = HidrawDevice::open(&path_str).unwrap();

        let guard = a.lock().unwrap();

        // A second handle cannot take the lock while it is held: this is
        // what keeps another process's select+read from interleaving.
        assert!(b.try_lock().unwrap().is_none(), "lock should be busy");

        // Dropping the guard releases it for the next caller.
        drop(guard);
        assert!(b.try_lock().unwrap().is_some(), "lock should be free");

        std::fs::remove_file(&path_str).ok();
    }
}
