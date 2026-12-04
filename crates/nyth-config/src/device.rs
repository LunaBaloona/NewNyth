//! All mouse I/O for the GUI, on one background thread.
//!
//! Every device operation takes at least one 150 ms status wait, and a
//! busy mouse can hold a write for seconds. Run on the UI thread, that
//! froze the window on every Apply. The window now hands [`Job`]s to a
//! [`Worker`] and picks up each [`Outcome`] on a later frame; the worker
//! wakes the window when one is ready.
//!
//! One worker thread runs the jobs in the order they were submitted, so
//! device access stays serialised exactly as before. Each job opens the
//! mouse afresh (as the GUI always did), which keeps unplug and replug
//! working without any reconnect logic.
//!
//! Every job carries a caller-chosen tag that comes back with its
//! outcome, so the window knows what to do next (finish a save chain,
//! open the keep dialogue, ...) without tracking queue positions.

use std::sync::mpsc;

use roccat_nyth_hid::protocol::{
    ControlUnitReport, DistanceControl, NYTH_PROFILE_NUM, ProfileButtons, ProfileSettings,
};
use roccat_nyth_hid::transport::Transport;
use roccat_nyth_profile::NythDevice;

/// Cached state for a single profile.
#[derive(Clone)]
pub struct ProfileState {
    pub settings: ProfileSettings,
    pub buttons: ProfileButtons,
}

/// Everything read from the mouse on (re)connect.
#[derive(Clone)]
pub struct Snapshot {
    pub device_name: String,
    pub hidraw_path: String,
    pub firmware: String,
    pub active_profile: u8,
    pub profiles: Vec<Option<ProfileState>>,
    pub control_unit: Option<ControlUnitReport>,
}

/// One step of the tracking control unit (TCU) handshake.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TcuOp {
    Off,
    Start,
    Accept,
    Cancel,
}

/// A device operation for the worker.
#[derive(Clone)]
pub enum Job {
    /// Read everything (startup, Refresh).
    Load,
    /// Read the active-profile byte (1 Hz indicator poll).
    PollActiveProfile,
    /// Make `index` the active profile and tell the daemon.
    Activate(u8),
    /// Write a profile's settings; `reactivate` re-selects the profile
    /// afterwards so the mouse picks the new values up at once.
    WriteSettings {
        index: u8,
        settings: ProfileSettings,
        reactivate: bool,
    },
    /// Write a profile's button mappings, as [`Job::WriteSettings`].
    WriteButtons {
        index: u8,
        buttons: ProfileButtons,
        reactivate: bool,
    },
    /// Set the lift-off distance. With `only_if_changed`, the current
    /// value is read first and nothing is written when it already matches
    /// (a click on the Advanced tab); without, the write is unconditional
    /// (the keep dialogue's revert).
    SetDistance {
        target: DistanceControl,
        only_if_changed: bool,
    },
    /// One TCU handshake step; the control unit is read back afterwards.
    Tcu(TcuOp),
    /// Write all five profiles from a config backup (1 to 5, in order),
    /// then read everything back.
    RestoreAll(Vec<(ProfileSettings, ProfileButtons)>),
}

/// What a [`Job`] produced. Errors are display strings, ready for the
/// status bar.
pub enum Outcome {
    Loaded(Result<Snapshot, String>),
    ActiveProfile(Result<u8, String>),
    Activated {
        index: u8,
        result: Result<(), String>,
    },
    /// `settings` as written, header and checksum finalised.
    SettingsWritten {
        index: u8,
        settings: ProfileSettings,
        result: Result<(), String>,
    },
    /// `buttons` as written, header and checksum finalised.
    ButtonsWritten {
        index: u8,
        buttons: ProfileButtons,
        result: Result<(), String>,
    },
    Distance {
        target: DistanceControl,
        /// The setting before the job (only read with `only_if_changed`;
        /// `None` there means it could not be read and nothing was
        /// written).
        previous: Option<DistanceControl>,
        /// Whether `target` was written.
        written: bool,
        result: Result<(), String>,
        control_unit: Option<ControlUnitReport>,
    },
    Tcu {
        op: TcuOp,
        result: Result<(), String>,
        control_unit: Option<ControlUnitReport>,
    },
    /// The writes' result, and the mouse as read back afterwards (also
    /// after a failed write, so the window shows what it really holds).
    Restored {
        result: Result<(), String>,
        snapshot: Result<Snapshot, String>,
    },
}

/// Run one job against a connection attempt. Split from the thread so
/// tests can drive it directly against a simulated mouse.
pub fn run_job<T: Transport>(
    device: roccat_nyth_profile::Result<NythDevice<T>>,
    job: Job,
    notify_profile: &dyn Fn(u8),
) -> Outcome {
    let device = device.map_err(|e| e.to_string());
    let with = |f: &dyn Fn(&NythDevice<T>) -> roccat_nyth_profile::Result<()>| {
        device
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|d| f(d).map_err(|e| e.to_string()))
    };
    let control_unit = || {
        device
            .as_ref()
            .ok()
            .and_then(|d| d.read_control_unit().ok())
    };

    match job {
        Job::Load => Outcome::Loaded(
            device
                .as_ref()
                .map(load)
                .map_err(|e| format!("No device found: {e}")),
        ),

        Job::PollActiveProfile => Outcome::ActiveProfile(
            device
                .as_ref()
                .map_err(Clone::clone)
                .and_then(|d| d.read_active_profile().map_err(|e| e.to_string())),
        ),

        Job::Activate(index) => {
            let result = with(&|d| d.write_active_profile(index));
            if result.is_ok() {
                notify_profile(index + 1);
            }
            Outcome::Activated { index, result }
        }

        Job::WriteSettings {
            index,
            mut settings,
            reactivate,
        } => {
            let result = device.as_ref().map_err(Clone::clone).and_then(|d| {
                d.write_profile_settings(index, &mut settings)
                    .map_err(|e| e.to_string())?;
                if reactivate {
                    let _ = d.write_active_profile(index);
                }
                Ok(())
            });
            Outcome::SettingsWritten {
                index,
                settings,
                result,
            }
        }

        Job::WriteButtons {
            index,
            mut buttons,
            reactivate,
        } => {
            let result = device.as_ref().map_err(Clone::clone).and_then(|d| {
                d.write_profile_buttons(index, &mut buttons)
                    .map_err(|e| e.to_string())?;
                if reactivate {
                    let _ = d.write_active_profile(index);
                }
                Ok(())
            });
            Outcome::ButtonsWritten {
                index,
                buttons,
                result,
            }
        }

        Job::SetDistance {
            target,
            only_if_changed,
        } => {
            // Mirrors the original dcu_changed_cb: live-read the old
            // value, skip when it already matches, write the new one.
            let previous = if only_if_changed {
                control_unit().map(|c| DistanceControl::from_u8(c.dcu))
            } else {
                None
            };
            let should_write = !only_if_changed || previous.is_some_and(|p| p != target);
            let result = if should_write {
                with(&|d| d.write_distance_control(target))
            } else {
                Ok(())
            };
            Outcome::Distance {
                target,
                previous,
                written: should_write && result.is_ok(),
                result,
                control_unit: control_unit(),
            }
        }

        Job::Tcu(op) => {
            let result = with(&|d| match op {
                TcuOp::Off => d.write_tracking_control_off(),
                TcuOp::Start => d.write_tracking_control_start(),
                TcuOp::Accept => d.write_tracking_control_accept(),
                TcuOp::Cancel => d.write_tracking_control_cancel(),
            });
            Outcome::Tcu {
                op,
                result,
                control_unit: control_unit(),
            }
        }

        Job::RestoreAll(profiles) => {
            let result = with(&|d| d.write_all_profiles(&profiles));
            Outcome::Restored {
                result,
                snapshot: device.as_ref().map(load).map_err(Clone::clone),
            }
        }
    }
}

/// Read everything the window shows. Profiles that fail to read stay
/// `None` (logged), as before.
fn load<T: Transport>(nyth: &NythDevice<T>) -> Snapshot {
    let info = nyth.info();
    let mut snapshot = Snapshot {
        device_name: info.name.clone(),
        hidraw_path: info.hidraw_path.to_string_lossy().to_string(),
        firmware: nyth.read_firmware_version().unwrap_or_else(|_| "?".into()),
        active_profile: nyth.read_active_profile().unwrap_or(0),
        profiles: vec![None; NYTH_PROFILE_NUM as usize],
        control_unit: nyth.read_control_unit().ok(),
    };
    for i in 0..NYTH_PROFILE_NUM {
        let settings = match nyth.read_profile_settings(i) {
            Ok(s) => s,
            Err(e) => {
                log::warn!("Could not read profile {} settings: {}", i + 1, e);
                continue;
            }
        };
        let buttons = match nyth.read_profile_buttons(i) {
            Ok(b) => b,
            Err(e) => {
                log::warn!("Could not read profile {} buttons: {}", i + 1, e);
                continue;
            }
        };
        snapshot.profiles[i as usize] = Some(ProfileState { settings, buttons });
    }
    snapshot
}

/// The background thread and its two channels. `C` is the caller's tag
/// type, handed back with each outcome.
pub struct Worker<C> {
    jobs: mpsc::Sender<(Job, C)>,
    outcomes: mpsc::Receiver<(C, Outcome)>,
    in_flight: usize,
}

impl<C: Send + 'static> Worker<C> {
    /// Start the thread. `connect` opens the mouse for each job,
    /// `notify_profile` tells the daemon about a profile the GUI switched
    /// (1-based), and `wake` is called after every outcome so the window
    /// repaints and collects it.
    pub fn spawn<T, F, N, W>(connect: F, notify_profile: N, wake: W) -> Self
    where
        T: Transport,
        F: Fn() -> roccat_nyth_profile::Result<NythDevice<T>> + Send + 'static,
        N: Fn(u8) + Send + 'static,
        W: Fn() + Send + 'static,
    {
        let (job_tx, job_rx) = mpsc::channel::<(Job, C)>();
        let (out_tx, out_rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("newnyth-device".into())
            .spawn(move || {
                // Ends when the window drops its Worker (sender closed).
                for (job, tag) in job_rx {
                    let outcome = run_job(connect(), job, &notify_profile);
                    if out_tx.send((tag, outcome)).is_err() {
                        break;
                    }
                    wake();
                }
            })
            .expect("could not start the device thread");
        Self {
            jobs: job_tx,
            outcomes: out_rx,
            in_flight: 0,
        }
    }

    /// Queue a job behind any already submitted.
    pub fn submit(&mut self, job: Job, tag: C) {
        if self.jobs.send((job, tag)).is_ok() {
            self.in_flight += 1;
        } else {
            log::error!("Device thread is gone; job dropped");
        }
    }

    /// The next finished job, if any (never blocks).
    pub fn try_recv(&mut self) -> Option<(C, Outcome)> {
        let next = self.outcomes.try_recv().ok();
        if next.is_some() {
            self.in_flight -= 1;
        }
        next
    }

    /// Jobs submitted but not yet collected.
    pub fn in_flight(&self) -> usize {
        self.in_flight
    }
}

#[cfg(test)]
mod tests;
