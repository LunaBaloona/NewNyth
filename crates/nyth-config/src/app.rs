//! NewNyth egui application

use eframe::egui;

use roccat_nyth_hid::display;
use roccat_nyth_hid::protocol::*;

use crate::daemon::{Call, DaemonLink, Reply};
use crate::device::{Job, Outcome, TcuOp, Worker};
use crate::state::{ASSIGNABLE_BUTTON_TYPES, DeviceState, hid_key_name};
use roccat_nyth_profile::config::ProfileLockWatch;

mod advanced;
mod autoswitch;
mod buttons;
mod config_backup;
mod guards;
mod lighting;
mod settings;
mod tcu;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Settings,
    Buttons,
    Advanced,
    Lighting,
    AutoSwitch,
}

/// How long the device may take to finish a surface test. The original
/// wizard (roccat-tools `nyth_tcu_calibration_assistant.c`) expects the
/// answer within 8 s and waits 15 s.
const TCU_TEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

/// How long the "Keep settings?" dialogues wait before reverting. The
/// original uses a 20 s timeout dialogue for both the calibration keep
/// question and the lift-off distance keep question.
const KEEP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// Seconds left before `started` passes `total` (never negative).
fn countdown_left(started: std::time::Instant, total: std::time::Duration) -> f32 {
    (total.as_secs_f32() - started.elapsed().as_secs_f32()).max(0.0)
}

/// Modal surface-calibration wizard for the tracking control unit.
///
/// The device only switches the TCU on through the Start → event →
/// Accept handshake, so the wizard drives: intro, testing (waiting for
/// the calibration event forwarded by the daemon), keep (20 s to
/// decide), result page. Every exit path sends the pending cancel and
/// tears the event watch down.
struct TcuWizard {
    stage: TcuWizardStage,
}

enum TcuWizardStage {
    Intro,
    /// Checking that the daemon runs before the handshake starts.
    Checking,
    /// Waiting for the calibration event; `started` drives the timeout.
    Testing {
        started: std::time::Instant,
    },
    /// The device answered; `started` drives the keep-or-discard timeout.
    Keep {
        started: std::time::Instant,
    },
    /// A handshake step is on its way to the mouse; buttons wait for it.
    Working {
        op: TcuOp,
        label: &'static str,
    },
    /// Terminal page shown before the window closes.
    Done {
        message: String,
    },
}

/// Open "Keep settings?" revert dialogue after a lift-off distance write.
///
/// The device applies distance changes immediately, so the dialogue owns
/// the undo: `previous` is written back on Revert, on closing the
/// window, or when the countdown runs out, mirroring the original
/// `dcu_changed_cb`.
struct DcuKeep {
    /// Setting the dialogue asks about (currently applied on the device).
    applied: DistanceControl,
    /// Setting written back when the dialogue reverts.
    previous: DistanceControl,
    started: std::time::Instant,
}

/// What a save chain does once every pending edit is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum After {
    /// Answer to the switch guard: move to this profile.
    Switch(u8),
    /// Answer to the close guard: quit.
    Quit,
    /// Auto-apply: a profile was selected while edits were pending; move
    /// to it once they are written, without the guard dialogue.
    SwitchNow(u8),
}

/// How long the GUI waits after the last edit before Auto-apply writes it.
const AUTO_APPLY_DELAY: std::time::Duration = std::time::Duration::from_secs(1);

/// Shown when a window capture starts but nythd is not on the bus.
const CAPTURE_NEEDS_DAEMON: &str = "nythd is not running, so no window can be captured. \
     Start it with: systemctl --user enable --now nythd";

/// Tag on each device job: what the window does with its outcome.
enum Then {
    Loaded {
        initial: bool,
    },
    /// The 1 Hz active-profile poll. Background: never shown as busy.
    Poll,
    Activated,
    /// `sent` is the edit buffer as submitted; `chain` continues a
    /// save-everything sequence.
    Settings {
        sent: ProfileSettings,
        chain: Option<After>,
    },
    Buttons {
        sent: ProfileButtons,
        chain: Option<After>,
    },
    TcuOff,
    TcuStarted,
    TcuAccepted,
    TcuDiscarded {
        why: &'static str,
    },
    TcuTimedOut,
    TcuAbandoned,
    DcuSet,
    DcuReverted,
    /// A config backup was written to the mouse (`file` names it).
    Restored {
        file: String,
    },
}

/// Tag on each daemon call: what the window does with the reply.
enum DaemonThen {
    /// A config save inside a save chain: a failed nudge is only logged
    /// (the daemon still picks the file up on its next poll).
    Quiet,
    /// A config save the user just made: show `saved` in the status bar,
    /// or say the daemon will catch up when the nudge fails.
    Report { saved: &'static str },
    /// The calibration wizard's Start: begin the handshake if the daemon
    /// is running.
    TcuStart,
    /// A profile was just locked: warn if the daemon will not apply it.
    LockCheck,
    /// A window capture just started: only nythd sees focus changes, so
    /// without it the capture would wait forever. Cancel it and say why.
    CaptureCheck,
}

pub struct NythConfigApp {
    state: DeviceState,
    /// The device thread; every read and write of the mouse goes there.
    worker: Worker<Then>,
    /// The daemon thread; every D-Bus call to nythd goes there.
    daemon: DaemonLink<DaemonThen>,
    /// Jobs in flight that the user is waiting for (everything but the
    /// poll). Device controls are disabled while it is non-zero.
    user_jobs: usize,
    /// The first read of the mouse has not come back yet.
    loading: bool,
    /// The window was closed while a device job was in flight; close once
    /// the worker is idle, so no write is cut off half way.
    quit_when_idle: bool,
    selected_profile: u8,
    section: Section,
    /// Selecting a profile also activates it on the mouse (profile bar
    /// switch, kept in settings.json).
    auto_apply_profile: bool,
    /// Edits are written (or saved) by themselves a second after the last
    /// change (action bar switch, kept in settings.json).
    auto_apply_changes: bool,
    /// The pending edits as last seen (a fingerprint) and when they last
    /// changed: Auto-apply waits for them to stay put for a second.
    edit_stamp: Option<(u64, std::time::Instant)>,
    /// Fingerprint of the edits Auto-apply last sent, so a failed write
    /// is not retried until something changes.
    auto_applied: Option<u64>,
    status_message: Option<(String, f64)>,
    pending_settings: Option<ProfileSettings>,
    settings_dirty: bool,
    pending_buttons: Option<ProfileButtons>,
    buttons_dirty: bool,
    selected_button: Option<usize>,
    opener_edit_buf: String,
    // Auto-switch state
    autoswitch_dirty: bool,
    /// PC-side profile display-name edit buffers, indexed by profile.
    /// The Nyth has no name field, so these map straight onto
    /// `state.profile_names` and are saved as soon as they change.
    profile_name_buf: [String; NYTH_PROFILE_NUM as usize],
    /// When capturing: (profile_index, slot_index) to assign the next captured app to.
    capturing_for: Option<(u8, usize)>,
    /// Open TCU surface-calibration wizard (Advanced tab).
    tcu_wizard: Option<TcuWizard>,
    /// A file dialogue (config export/import) is open on its helper
    /// thread; its result arrives here.
    file_dialog: Option<std::sync::mpsc::Receiver<config_backup::FilePick>>,
    /// Import waiting for confirmation (Advanced tab, Config Backup card).
    import_prompt: Option<config_backup::ImportPrompt>,
    /// Open DCU keep-or-revert dialogue (Advanced tab).
    dcu_keep: Option<DcuKeep>,
    /// Profile clicked in the bar while edits are pending: held here
    /// until the user answers Save / Discard / Cancel.
    switch_prompt: Option<u8>,
    /// Set when a window close was intercepted because edits are pending.
    close_prompt: bool,
    /// Set once the guard dialogue answered "quit": lets the close request
    /// through even though the dirty flags may still be set.
    quitting: bool,
    /// Auto-switch card whose header name field is open (pencil button).
    name_editing: Option<u8>,
    /// Ask the header name field for keyboard focus once it appears.
    name_edit_focus: bool,
    /// Last time the active-profile byte was re-read (indicator refresh poll).
    last_profile_poll: std::time::Instant,
    /// The profile lock, re-read whenever its file changes, so a lock set
    /// in NewNyth Mini shows up here at once (and the other way round).
    profile_lock: ProfileLockWatch,
    /// Mouse illustrations for the Buttons tab, decoded lazily on first visit.
    tex_nyth_top: Option<egui::TextureHandle>,
    tex_nyth_side: Option<egui::TextureHandle>,
}

impl NythConfigApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        crate::theme::apply(&cc.egui_ctx);

        // The first read runs on the device thread too: the window opens
        // at once and shows "Reading the mouse" until it is back.
        let wake_ctx = cc.egui_ctx.clone();
        let mut worker = Worker::spawn(
            roccat_nyth_profile::NythDevice::open_first,
            roccat_nyth_profile::daemon_client::notify_profile_changed,
            move || wake_ctx.request_repaint(),
        );
        worker.submit(Job::Load, Then::Loaded { initial: true });
        let wake_ctx = cc.egui_ctx.clone();
        let daemon = DaemonLink::spawn(crate::daemon::session_bus, move || {
            wake_ctx.request_repaint()
        });
        Self::build(DeviceState::disconnected(), worker, daemon, true)
    }

    /// The window around `state`, with `worker` doing its device I/O and
    /// `daemon` its D-Bus calls. `loading` means a [`Job::Load`] is
    /// already in flight.
    fn build(
        state: DeviceState,
        worker: Worker<Then>,
        daemon: DaemonLink<DaemonThen>,
        loading: bool,
    ) -> Self {
        let auto_apply_profile = state.app_settings.auto_apply_profile;
        let auto_apply_changes = state.app_settings.auto_apply_changes;
        Self {
            daemon,
            pending_settings: None,
            pending_buttons: None,
            state,
            worker,
            user_jobs: usize::from(loading),
            loading,
            quit_when_idle: false,
            selected_profile: 0,
            section: Section::Settings,
            auto_apply_profile,
            auto_apply_changes,
            edit_stamp: None,
            auto_applied: None,
            status_message: None,
            settings_dirty: false,
            buttons_dirty: false,
            selected_button: None,
            opener_edit_buf: String::new(),
            autoswitch_dirty: false,
            profile_name_buf: Default::default(),
            capturing_for: None,
            tcu_wizard: None,
            dcu_keep: None,
            file_dialog: None,
            import_prompt: None,
            switch_prompt: None,
            close_prompt: false,
            quitting: false,
            name_editing: None,
            name_edit_focus: false,
            last_profile_poll: std::time::Instant::now(),
            profile_lock: ProfileLockWatch::new(),
            tex_nyth_top: None,
            tex_nyth_side: None,
        }
    }

    fn set_status(&mut self, msg: impl Into<String>, ctx: &egui::Context) {
        self.status_message = Some((msg.into(), ctx.input(|i| i.time)));
    }

    /// Start capturing the next focused window into `slot` of
    /// `profile_idx`, and check in the background that nythd is there to
    /// see it (see [`DaemonThen::CaptureCheck`]).
    fn begin_capture(&mut self, profile_idx: u8, slot: usize, msg: String, ctx: &egui::Context) {
        self.capturing_for = Some((profile_idx, slot));
        DeviceState::start_capture();
        self.set_status(msg, ctx);
        self.daemon
            .submit(Call::IsRunning, DaemonThen::CaptureCheck);
    }

    /// Re-read everything from the mouse (header Refresh).
    fn reload_device(&mut self) {
        self.submit(Job::Load, Then::Loaded { initial: false });
    }

    /// Hand a job to the device thread.
    fn submit(&mut self, job: Job, then: Then) {
        if !matches!(then, Then::Poll) {
            self.user_jobs += 1;
        }
        self.worker.submit(job, then);
    }

    /// A device job the user is waiting for is in flight.
    fn busy(&self) -> bool {
        self.user_jobs > 0
    }

    /// Collect finished device jobs (top of every frame).
    fn drain_outcomes(&mut self, ctx: &egui::Context) {
        while let Some((then, outcome)) = self.worker.try_recv() {
            if !matches!(then, Then::Poll) {
                self.user_jobs = self.user_jobs.saturating_sub(1);
            }
            self.on_outcome(then, outcome, ctx);
        }
        while let Some((then, reply)) = self.daemon.try_recv() {
            self.on_daemon_reply(then, reply, ctx);
        }
    }

    /// Tell the daemon a config file changed, without waiting for it.
    fn nudge_daemon(&mut self, then: DaemonThen) {
        self.daemon.submit(Call::ConfigChanged, then);
    }

    /// Work still on a background thread that a quit must not cut off.
    fn background_work(&self) -> bool {
        self.worker.in_flight() > 0 || self.daemon.in_flight() > 0
    }

    fn on_daemon_reply(&mut self, then: DaemonThen, reply: Reply, ctx: &egui::Context) {
        match (then, reply) {
            (DaemonThen::Quiet, Reply::ConfigChanged(Err(e))) => {
                log::warn!("Saved, but could not notify daemon: {e}");
            }
            (DaemonThen::Report { saved }, Reply::ConfigChanged(result)) => match result {
                Ok(()) => self.set_status(saved, ctx),
                Err(e) => {
                    log::warn!("Saved, but could not notify daemon: {e}");
                    self.set_status(
                        "Saved - daemon unreachable, it will reload the file shortly",
                        ctx,
                    );
                }
            },
            (DaemonThen::TcuStart, Reply::IsRunning(running)) => {
                // The wizard may have been closed while the check ran.
                let waiting = self
                    .tcu_wizard
                    .as_ref()
                    .is_some_and(|w| matches!(w.stage, TcuWizardStage::Checking));
                if !waiting {
                    return;
                }
                if running {
                    DeviceState::start_tcu_watch();
                    self.tcu_send(TcuOp::Start, "Starting the test…", Then::TcuStarted);
                } else {
                    self.tcu_show_done(
                        "The nythd service must be running to detect the end of the test.\n\
                         Start it with: systemctl --user start nythd",
                    );
                }
            }
            (DaemonThen::LockCheck, Reply::LockWarning(Some(warning))) => {
                self.set_status(warning, ctx);
            }
            (DaemonThen::CaptureCheck, Reply::IsRunning(false)) => {
                // The capture may have been cancelled or finished already.
                if self.capturing_for.take().is_some() {
                    DeviceState::cancel_capture();
                    self.set_status(CAPTURE_NEEDS_DAEMON, ctx);
                }
            }
            _ => {}
        }
    }

    fn load_pending_from_profile(&mut self) {
        let profile = self
            .state
            .profiles
            .get(self.selected_profile as usize)
            .and_then(|p| p.as_ref());
        self.pending_settings = profile.map(|p| p.settings);
        self.pending_buttons = profile.map(|p| p.buttons);
        self.settings_dirty = false;
        self.buttons_dirty = false;
        self.selected_button = None;
        self.opener_edit_buf.clear();
    }

    /// Send the viewed profile's pending settings to the device. The
    /// outcome clears the dirty flag (see [`Then::Settings`]); on failure
    /// the status bar shows why and the edit stays pending.
    fn submit_settings(&mut self, chain: Option<After>) {
        let Some(settings) = self.pending_settings else {
            return;
        };
        let index = self.selected_profile;
        self.submit(
            Job::WriteSettings {
                index,
                settings,
                reactivate: index == self.state.active_profile,
            },
            Then::Settings {
                sent: settings,
                chain,
            },
        );
    }

    /// Send the viewed profile's pending button mappings (the openers
    /// file is saved once the write succeeds). See `submit_settings`.
    fn submit_buttons(&mut self, chain: Option<After>) {
        let Some(buttons) = self.pending_buttons else {
            return;
        };
        let index = self.selected_profile;
        self.submit(
            Job::WriteButtons {
                index,
                buttons,
                reactivate: index == self.state.active_profile,
            },
            Then::Buttons {
                sent: buttons,
                chain,
            },
        );
    }

    /// True while any panel holds edits that have not been saved.
    fn has_unsaved(&self) -> bool {
        self.settings_dirty || self.buttons_dirty || self.autoswitch_dirty
    }

    /// One step of "save everything, then `after`": writes the viewed
    /// profile's settings, then its buttons (each step continues from its
    /// outcome), then the auto-switch config file, then runs `after`. A
    /// failed step stops the chain with the error in the status bar, so
    /// the guard dialogue stays open and nothing is lost.
    fn save_step(&mut self, after: After, ctx: &egui::Context) {
        if self.settings_dirty && self.pending_settings.is_some() {
            self.submit_settings(Some(after));
            return;
        }
        if self.buttons_dirty && self.pending_buttons.is_some() {
            self.submit_buttons(Some(after));
            return;
        }
        if self.autoswitch_dirty {
            match self.state.save_autoswitch() {
                Ok(()) => {
                    self.autoswitch_dirty = false;
                    // Same contract as the auto-switch save bar: a failed
                    // nudge only delays pickup via the daemon's mtime poll.
                    self.nudge_daemon(DaemonThen::Quiet);
                }
                Err(e) => {
                    self.set_status(format!("Error: {}", e), ctx);
                    return;
                }
            }
        }
        // Only finish what the user still wants: the guard dialogue may have
        // been cancelled while the writes were running.
        match after {
            After::Switch(target) if self.switch_prompt == Some(target) => {
                self.perform_profile_switch(target);
            }
            After::SwitchNow(target) => self.perform_profile_switch(target),
            After::Quit if self.close_prompt => {
                self.close_prompt = false;
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
    }

    fn activate_profile_on_device(&mut self, index: u8) {
        // A locked profile is a hard lock: nothing else is activated.
        self.profile_lock.refresh();
        if let Some(locked) = self.profile_lock.locked_profile()
            && locked != index
        {
            log::info!(
                "Not activating profile {}: profile {} is locked",
                index + 1,
                locked + 1
            );
            return;
        }
        self.submit(Job::Activate(index), Then::Activated);
    }

    /// Re-read the active-profile byte so the sidebar indicator follows
    /// changes made elsewhere — the daemon's auto-switch flips the profile
    /// on the device, and without this the GUI would keep highlighting
    /// whichever profile was active when it started. Throttled to 1 Hz,
    /// and skipped while other device work is queued.
    fn poll_active_profile(&mut self) {
        if self.last_profile_poll.elapsed() < std::time::Duration::from_secs(1)
            || self.worker.in_flight() > 0
        {
            return;
        }
        self.last_profile_poll = std::time::Instant::now();
        self.submit(Job::PollActiveProfile, Then::Poll);
    }

    /// The lock above profile `index` was clicked: lock that profile, or
    /// release it when it is the locked one. The daemon moves the mouse
    /// and the profile poll shows the switch.
    fn toggle_profile_lock(&mut self, index: u8, ctx: &egui::Context) {
        match self.profile_lock.toggle(index) {
            Ok(lock) => {
                let msg = match lock.locked_profile {
                    Some(p) => format!(
                        "Profile {} locked: it stays active whatever window is in front",
                        p + 1
                    ),
                    None => format!("Profile {} unlocked", index + 1),
                };
                let locking = lock.locked_profile.is_some();
                self.set_status(msg, ctx);
                self.nudge_daemon(DaemonThen::Quiet);
                if locking {
                    self.daemon.submit(Call::LockSupport, DaemonThen::LockCheck);
                }
            }
            Err(e) => self.set_status(format!("Could not save the profile lock: {e}"), ctx),
        }
    }

    /// The poll came back. When the device moved on by itself, the viewed
    /// profile follows it (like the mini window), so the coloured
    /// highlight tracks the device. Unsaved edits in the current view
    /// block the follow until they are saved or discarded.
    fn on_polled_profile(&mut self, profile: u8) {
        if profile == self.state.active_profile {
            return;
        }
        self.state.active_profile = profile;
        if !self.settings_dirty && !self.buttons_dirty && self.selected_profile != profile {
            self.selected_profile = profile;
            // The sidebar's own change detection can no longer
            // see the jump (prev is already updated), so load
            // the newly viewed profile's data here.
            self.load_pending_from_profile();
        }
    }

    /// Act on one finished device job.
    fn on_outcome(&mut self, then: Then, outcome: Outcome, ctx: &egui::Context) {
        match (then, outcome) {
            (Then::Loaded { initial }, Outcome::Loaded(result)) => {
                self.loading = false;
                self.state = match result {
                    Ok(snapshot) => DeviceState::from_snapshot(snapshot),
                    Err(e) => DeviceState::not_found(e),
                };
                if initial {
                    self.selected_profile = self.state.active_profile;
                }
                self.load_pending_from_profile();
                self.profile_name_buf = std::array::from_fn(|i| {
                    self.state
                        .profile_names
                        .get(i as u8)
                        .unwrap_or_default()
                        .to_string()
                });
                if !initial && self.state.connected {
                    self.set_status("Device data reloaded", ctx);
                }
            }

            (Then::Restored { file }, Outcome::Restored { result, snapshot }) => {
                // The PC-side files were saved before the job: reloading
                // them with the mouse's contents shows the restored setup.
                self.state = match snapshot {
                    Ok(snapshot) => DeviceState::from_snapshot(snapshot),
                    Err(e) => DeviceState::not_found(e),
                };
                self.load_pending_from_profile();
                self.profile_name_buf = std::array::from_fn(|i| {
                    self.state
                        .profile_names
                        .get(i as u8)
                        .unwrap_or_default()
                        .to_string()
                });
                match result {
                    Ok(()) => self.set_status(format!("Config restored from {file}"), ctx),
                    Err(e) => self.set_status(
                        format!(
                            "Restore stopped: {e}. Some profiles may not be restored; \
                             import the backup again."
                        ),
                        ctx,
                    ),
                }
            }

            (Then::Poll, Outcome::ActiveProfile(result)) => match result {
                Ok(profile) => self.on_polled_profile(profile),
                Err(e) => log::debug!("Active-profile poll failed: {e}"),
            },

            (Then::Activated, Outcome::Activated { index, result }) => match result {
                Ok(()) => {
                    self.state.active_profile = index;
                    self.set_status(format!("Switched to profile {}", index + 1), ctx);
                }
                Err(e) => self.set_status(format!("Error: {}", e), ctx),
            },

            (
                Then::Settings { sent, chain },
                Outcome::SettingsWritten {
                    index,
                    settings,
                    result,
                },
            ) => match result {
                Ok(()) => {
                    if let Some(Some(p)) = self.state.profiles.get_mut(index as usize) {
                        p.settings = settings;
                    }
                    // Edits made while the write ran stay pending.
                    let unchanged = self
                        .pending_settings
                        .is_some_and(|p| bytemuck::bytes_of(&p) == bytemuck::bytes_of(&sent));
                    if index == self.selected_profile && unchanged {
                        self.pending_settings = Some(settings);
                        self.settings_dirty = false;
                    }
                    self.set_status(format!("Profile {} settings saved", index + 1), ctx);
                    if let Some(after) = chain {
                        self.save_step(after, ctx);
                    }
                }
                Err(e) => self.set_status(format!("Error: {}", e), ctx),
            },

            (
                Then::Buttons { sent, chain },
                Outcome::ButtonsWritten {
                    index,
                    buttons,
                    result,
                },
            ) => match result {
                Ok(()) => {
                    if let Some(Some(p)) = self.state.profiles.get_mut(index as usize) {
                        p.buttons = buttons;
                    }
                    let unchanged = self
                        .pending_buttons
                        .is_some_and(|p| bytemuck::bytes_of(&p) == bytemuck::bytes_of(&sent));
                    if index == self.selected_profile && unchanged {
                        self.pending_buttons = Some(buttons);
                        self.buttons_dirty = false;
                    }
                    // Also save the openers config for any Open Application buttons.
                    if let Err(e) = self.state.save_openers() {
                        log::warn!("Could not save openers config: {}", e);
                    }
                    self.set_status(format!("Profile {} buttons saved", index + 1), ctx);
                    if let Some(after) = chain {
                        self.save_step(after, ctx);
                    }
                }
                Err(e) => self.set_status(format!("Error: {}", e), ctx),
            },

            (
                then @ (Then::TcuOff
                | Then::TcuStarted
                | Then::TcuAccepted
                | Then::TcuDiscarded { .. }
                | Then::TcuTimedOut
                | Then::TcuAbandoned),
                Outcome::Tcu {
                    op,
                    result,
                    control_unit,
                },
            ) => {
                log::debug!("TCU {op:?}: {result:?}");
                self.state.control_unit = control_unit;
                self.on_tcu_outcome(then, result, ctx);
            }

            (
                then @ (Then::DcuSet | Then::DcuReverted),
                Outcome::Distance {
                    target,
                    previous,
                    written,
                    result,
                    control_unit,
                },
            ) => {
                self.state.control_unit = control_unit;
                let reverted = matches!(then, Then::DcuReverted);
                match (reverted, result) {
                    (true, Err(e)) => self.set_status(format!("Could not revert: {e}"), ctx),
                    (false, Err(e)) => self.set_status(format!("Error: {e}"), ctx),
                    (true, Ok(())) => {
                        self.set_status(format!("Reverted to {}", Self::dcu_label(target)), ctx);
                    }
                    (false, Ok(())) => match previous {
                        Some(previous) if written => {
                            self.dcu_keep = Some(DcuKeep {
                                applied: target,
                                previous,
                                started: std::time::Instant::now(),
                            });
                            self.set_status(
                                format!("Lift-off distance: {}", Self::dcu_label(target)),
                                ctx,
                            );
                        }
                        Some(_) => {}
                        None => self.set_status("Could not read the sensor state.", ctx),
                    },
                }
            }

            _ => log::error!("Device outcome does not match its job; ignored"),
        }
    }
}

// ─── Main update loop ──────────────────────────────────────────────

impl eframe::App for NythConfigApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.draw(ui);
    }
}

impl NythConfigApp {
    /// One frame of the whole window. Split from [`eframe::App::ui`] so
    /// tests can drive it without an eframe frame.
    fn draw(&mut self, ui: &mut egui::Ui) {
        // Panels below need `ui` mutably, so grab a cheap context handle up
        // front (Context is an Arc internally; cloning is cheap).
        let ctx = ui.ctx().clone();

        // Results from the device thread first, so this frame shows them.
        self.drain_outcomes(&ctx);
        self.poll_file_dialog(&ctx);

        // Unsaved-edit guard for the window close button: eframe would quit
        // without asking, so cancel the close while edits are pending and
        // let `ui_close_confirm` decide what happens next. `quitting` marks
        // an answered dialogue: its own close request must not be re-cancelled.
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.has_unsaved() && !self.quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.close_prompt = true;
            } else if self.background_work() {
                // Never cut a device write off half way: close once both
                // threads are idle (they wake us when each job finishes).
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.quit_when_idle = true;
            }
        }
        if self.quit_when_idle && !self.background_work() {
            self.quit_when_idle = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // A lock set in NewNyth Mini shows up on the next repaint.
        self.profile_lock.refresh();

        // Follow external profile changes (daemon auto-switch): refresh the
        // sidebar indicator at 1 Hz. The read is throttled internally, the
        // repaint request just keeps the app waking up at that rate.
        if self.state.connected {
            self.poll_active_profile();
            ctx.request_repaint_after(std::time::Duration::from_secs(1));
        }

        // ── Header: branding, device info, refresh ─────
        egui::Panel::top("header").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.heading(egui::RichText::new("NEWNYTH").strong());
                ui.separator();
                if self.state.connected {
                    ui.label(&self.state.device_name);
                    ui.label(format!("Firmware {}", self.state.firmware));
                    ui.label(egui::RichText::new(&self.state.hidraw_path).small().weak());
                } else if self.loading {
                    ui.spinner();
                    ui.label("Connecting to the mouse…");
                } else {
                    ui.colored_label(egui::Color32::from_rgb(200, 80, 80), "No device found");
                    if let Some(ref msg) = self.state.error_message {
                        ui.label(egui::RichText::new(msg).small().weak());
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "v{}",
                            roccat_nyth_profile::version_with_commit()
                        ))
                        .small()
                        .weak(),
                    );
                    ui.separator();
                    if ui
                        .add_enabled(!self.busy(), egui::Button::new("↻ Refresh"))
                        .clicked()
                    {
                        self.reload_device();
                    }
                });
            });
        });

        // ── Tab strip ──────────────────────────────────
        egui::Panel::top("tabs").show(ui, |ui| {
            ui.horizontal(|ui| {
                for (section, label) in [
                    (Section::Settings, "SETTINGS"),
                    (Section::Buttons, "BUTTON ASSIGNMENT"),
                    (Section::Advanced, "ADVANCED"),
                    (Section::Lighting, "LIGHTING"),
                    (Section::AutoSwitch, "AUTO-SWITCH"),
                ] {
                    if ui
                        .selectable_label(
                            self.section == section,
                            egui::RichText::new(label).strong(),
                        )
                        .clicked()
                    {
                        self.section = section;
                    }
                }
            });
        });

        // ── Bottom profile bar (the Swarm "game profiles" strip) ──
        egui::Panel::bottom("profile_bar").show(ui, |ui| {
            ui.horizontal(|ui| {
                if self.state.connected {
                    // Level with the buttons, below their locks.
                    ui.vertical(|ui| {
                        ui.add_space(17.0);
                        ui.label(crate::theme::section_title("Profile"));
                    });

                    let prev = self.selected_profile;
                    let mut lock_click = None;
                    let mut save_then_switch = None;
                    for i in 0..NYTH_PROFILE_NUM {
                        // Each profile is a column: its lock above its button.
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let locked = self.profile_lock.locked_profile() == Some(i);
                            let lock_tip = if locked {
                                format!(
                                    "Profile {} is locked: auto-switch leaves it active \
                                 whatever window is in front. Click to unlock.",
                                    i + 1
                                )
                            } else {
                                format!(
                                    "Lock profile {}: switch to it and keep it active \
                                 whatever window is in front",
                                    i + 1
                                )
                            };
                            if crate::widgets::lock_button(ui, locked, 30.0, egui::vec2(30.0, 15.0))
                                .on_hover_text(lock_tip)
                                .clicked()
                            {
                                lock_click = Some(i);
                            }
                            let btn = if i == self.selected_profile {
                                egui::Button::new(
                                    egui::RichText::new(format!("{}", i + 1)).strong(),
                                )
                                .fill(ui.visuals().selection.bg_fill)
                            } else {
                                egui::Button::new(format!("{}", i + 1))
                            };
                            let tip = match self.state.profile_names.get(i) {
                                Some(name) => format!("Profile {}: {}", i + 1, name),
                                None => format!("Profile {}", i + 1),
                            };
                            // While a profile is locked the others stay
                            // shut: unlock it (or lock another) first.
                            let held = self.profile_lock.locked_profile().is_some_and(|l| l != i);
                            let r = ui
                                .add_enabled_ui(!held, |ui| ui.add_sized([30.0, 26.0], btn))
                                .inner
                                .on_hover_text(tip)
                                .on_disabled_hover_text(format!(
                                    "Profile {} is locked: unlock it, or lock this one, to switch",
                                    self.profile_lock.locked_profile().map_or(0, |l| l + 1)
                                ));
                            if r.clicked() && i != self.selected_profile {
                                if (self.settings_dirty || self.buttons_dirty)
                                    && self.auto_apply_changes
                                {
                                    // Auto-apply: write the edits, then switch.
                                    save_then_switch = Some(i);
                                } else if self.settings_dirty || self.buttons_dirty {
                                    // Switching reloads the editor and would
                                    // drop pending edits: ask first. Auto-switch
                                    // edits are global and survive a switch, so
                                    // they do not trigger this prompt.
                                    self.switch_prompt = Some(i);
                                } else {
                                    self.selected_profile = i;
                                }
                            }
                            if i == self.state.active_profile {
                                ui.painter().line_segment(
                                    [r.rect.left_bottom(), r.rect.right_bottom()],
                                    ui.visuals().widgets.active.fg_stroke,
                                );
                            }
                        });
                    }
                    if let Some(i) = lock_click {
                        self.toggle_profile_lock(i, &ctx);
                    }
                    if let Some(i) = save_then_switch
                        && !self.busy()
                    {
                        self.save_step(After::SwitchNow(i), &ctx);
                    }

                    if prev != self.selected_profile {
                        self.load_pending_from_profile();
                    }

                    ui.separator();
                    if ui
                        .checkbox(&mut self.auto_apply_profile, "Auto-apply profile")
                        .on_hover_text(
                            "Make a profile active on the mouse as soon as you select it here",
                        )
                        .changed()
                    {
                        self.save_auto_apply(&ctx);
                    }

                    if self.auto_apply_profile
                        && prev != self.selected_profile
                        && self.selected_profile != self.state.active_profile
                    {
                        let idx = self.selected_profile;
                        self.activate_profile_on_device(idx);
                    }

                    if !self.auto_apply_profile
                        && self.selected_profile != self.state.active_profile
                        && self.profile_lock.locked_profile().is_none()
                    {
                        ui.separator();
                        if ui.button("Activate on device").clicked() {
                            let idx = self.selected_profile;
                            self.activate_profile_on_device(idx);
                        }
                    }
                } else if !self.loading {
                    ui.colored_label(
                        egui::Color32::from_rgb(200, 80, 80),
                        "Plug in the Roccat Nyth to configure profiles.",
                    );
                }

                // Transient status messages, right-aligned, after a
                // spinner while the mouse is being written.
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if self.busy() {
                        ui.spinner();
                    }
                    if let Some((ref msg, ts)) = self.status_message
                        && ui.input(|i| i.time) - ts < 5.0
                    {
                        ui.label(egui::RichText::new(msg).weak().italics());
                    }
                });
            });
        });

        // ── Poll for captured app (when in capture mode) ───
        if self.capturing_for.is_some() {
            if let Some((profile_idx, slot_idx)) = self.capturing_for
                && let Some(app_class) = DeviceState::poll_captured_app()
            {
                self.capturing_for = None;
                // One app class may belong to only one mouse profile, so
                // check the other profiles before touching this one and
                // name the owner if there is a conflict.
                let owner = self
                    .state
                    .autoswitch
                    .app_owner_other(&app_class, profile_idx);
                let apps = self.state.autoswitch.apps_for_profile_mut(profile_idx);

                // Check for duplicate.
                let already_exists = apps
                    .iter()
                    .any(|a| a.to_lowercase() == app_class.to_lowercase());

                if let Some(owner) = owner {
                    self.set_status(
                        format!(
                            "'{}' is already assigned to MP {} - remove it there first",
                            app_class,
                            owner + 1
                        ),
                        &ctx,
                    );
                } else if already_exists {
                    self.set_status(format!("'{}' is already assigned", app_class), &ctx);
                } else if slot_idx < apps.len() {
                    // Replace existing slot.
                    apps[slot_idx] = app_class.clone();
                    self.autoswitch_dirty = true;
                    self.set_status(
                        format!(
                            "Captured {} for Mouse Profile {}, slot {}",
                            app_class,
                            profile_idx + 1,
                            slot_idx + 1
                        ),
                        &ctx,
                    );
                } else if apps.len() < roccat_nyth_profile::config::MAX_APPS_PER_PROFILE {
                    // Append to next empty slot.
                    apps.push(app_class.clone());
                    self.autoswitch_dirty = true;
                    self.set_status(
                        format!(
                            "Captured {} for Mouse Profile {}",
                            app_class,
                            profile_idx + 1
                        ),
                        &ctx,
                    );
                } else {
                    self.set_status("All slots full", &ctx);
                }
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }

        egui::CentralPanel::default().show(ui, |ui| {
            if self.loading {
                ui.centered_and_justified(|ui| {
                    ui.heading("Reading the mouse…");
                });
                return;
            }
            if !self.state.connected {
                ui.centered_and_justified(|ui| {
                    ui.heading("No Roccat Nyth detected");
                });
                return;
            }
            if self.section == Section::Buttons {
                // The button detail editor and Apply/Revert bar stay pinned
                // at the bottom of the pane (outside the scroll), so they
                // remain visible while the three button strips scroll.
                egui::Panel::bottom("buttons_actions").show(ui, |ui| {
                    self.ui_buttons_actions(ui, &ctx);
                });
                egui::ScrollArea::vertical()
                    .id_salt("section_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.ui_section(ui, &ctx));
            } else if matches!(
                self.section,
                Section::Settings | Section::Advanced | Section::Lighting
            ) {
                // The Apply/Revert bar sits in a pinned bottom strip (the
                // Buttons tab's dedicated bottom section, reduced to just
                // the bar), so it stays at the foot of the tab instead of
                // floating at the end of the scroll body. Long card stacks
                // must stay reachable when the window is short.
                egui::Panel::bottom("section_actions").show(ui, |ui| {
                    // The panel draws its own top line.
                    self.apply_revert_bar(ui, &ctx, true);
                });
                egui::ScrollArea::vertical()
                    .id_salt("section_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| self.ui_section(ui, &ctx));
            } else {
                // Auto-switch: its save bar pins to the same bottom-strip
                // style; the profile cards keep their own width-wrapping
                // scroll above it and must not be wrapped twice.
                egui::Panel::bottom("autoswitch_actions").show(ui, |ui| {
                    // The panel draws its own top line.
                    self.ui_autoswitch_save_bar(ui, &ctx);
                });
                self.ui_section(ui, &ctx);
            }
        });

        // Modal helper windows on top of the panels (calibration wizard,
        // unsaved-edit guards). They pump their own timers and early-return
        // when closed.
        self.ui_tcu_wizard(&ctx);
        self.ui_dcu_keep(&ctx);
        self.ui_import_prompt(&ctx);
        self.ui_switch_confirm(&ctx);
        self.ui_close_confirm(&ctx);

        self.auto_apply_tick(&ctx);
    }
}

// ─── Tab bodies (one module per tab) and the shared apply bar ──────

impl NythConfigApp {
    /// Paint the body of the active tab. Lives outside the `eframe::App`
    /// impl so both the plain and the scroll-wrapped CentralPanel paths
    /// can call it.
    fn ui_section(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        match self.section {
            Section::Settings => self.ui_settings(ui, ctx),
            Section::Buttons => self.ui_buttons(ui, ctx),
            Section::Advanced => self.ui_advanced(ui, ctx),
            Section::Lighting => self.ui_lighting(ui, ctx),
            Section::AutoSwitch => self.ui_autoswitch(ui, ctx),
        }
    }

    // ─── Shared apply / revert bar ─────────────────────────────

    /// The bar at the foot of every tab: the Auto-apply switch, the tab's
    /// Apply (or Save) button and Revert, centred together as one row.
    /// Both buttons share `enabled`. Returns `(apply_clicked,
    /// revert_clicked)`.
    pub(super) fn action_bar(
        &mut self,
        ui: &mut egui::Ui,
        enabled: bool,
        apply_label: &str,
    ) -> (bool, bool) {
        let auto_apply = &mut self.auto_apply_changes;
        let mut toggled = false;
        // centered_row_fit parks the row on its parent's centre line, so
        // the parent has to be a centring layout.
        let clicks = ui
            .vertical_centered(|ui| {
                crate::theme::centered_row_fit(ui, |ui| {
                    toggled |= ui
                        .checkbox(auto_apply, "Auto-apply")
                        .on_hover_text(
                            "Apply your changes by themselves, a second after the last one",
                        )
                        .changed();
                    ui.add_space(8.0);
                    let apply = ui
                        .add_enabled(enabled, egui::Button::new(apply_label))
                        .clicked();
                    let revert = ui
                        .add_enabled(enabled, egui::Button::new("Revert"))
                        .clicked();
                    (apply, revert)
                })
                .inner
            })
            .inner;
        if toggled {
            let ctx = ui.ctx().clone();
            self.save_auto_apply(&ctx);
        }
        clicks
    }

    /// Keep both Auto-apply switches in settings.json.
    fn save_auto_apply(&mut self, ctx: &egui::Context) {
        self.state.app_settings.auto_apply_changes = self.auto_apply_changes;
        self.state.app_settings.auto_apply_profile = self.auto_apply_profile;
        if let Err(e) = self.state.save_settings() {
            self.set_status(format!("Could not save the Auto-apply setting: {e}"), ctx);
        }
        self.edit_stamp = None;
        self.auto_applied = None;
    }

    /// A fingerprint of every pending edit, to notice when they change.
    fn edit_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (
            self.settings_dirty,
            self.buttons_dirty,
            self.autoswitch_dirty,
        )
            .hash(&mut h);
        self.selected_profile.hash(&mut h);
        if let Some(s) = &self.pending_settings {
            bytemuck::bytes_of(s).hash(&mut h);
        }
        if let Some(b) = &self.pending_buttons {
            bytemuck::bytes_of(b).hash(&mut h);
        }
        if self.autoswitch_dirty {
            serde_json::to_string(&self.state.autoswitch)
                .unwrap_or_default()
                .hash(&mut h);
        }
        h.finish()
    }

    /// Auto-apply: once the pending edits have stayed the same for
    /// `AUTO_APPLY_DELAY` (and no button is held, as during a slider
    /// drag), write them as Apply or Save would. One write per tick;
    /// the next pending part follows when the mouse is free again.
    fn auto_apply_tick(&mut self, ctx: &egui::Context) {
        if !self.auto_apply_changes
            || !self.state.connected
            || !self.has_unsaved()
            || self.switch_prompt.is_some()
            || self.close_prompt
            || self.import_prompt.is_some()
        {
            self.edit_stamp = None;
            return;
        }
        let fingerprint = self.edit_fingerprint();
        let now = std::time::Instant::now();
        let since = match self.edit_stamp {
            Some((seen, at)) if seen == fingerprint => now - at,
            _ => {
                self.edit_stamp = Some((fingerprint, now));
                ctx.request_repaint_after(AUTO_APPLY_DELAY);
                return;
            }
        };
        if since < AUTO_APPLY_DELAY {
            ctx.request_repaint_after(AUTO_APPLY_DELAY - since);
            return;
        }
        if self.auto_applied == Some(fingerprint) {
            // Sent already and it did not take (the error is in the
            // status bar): wait for the next edit.
            return;
        }
        if self.busy() || ctx.input(|i| i.pointer.any_down()) {
            ctx.request_repaint_after(AUTO_APPLY_DELAY / 4);
            return;
        }
        self.auto_applied = Some(fingerprint);
        if self.settings_dirty && self.pending_settings.is_some() {
            self.submit_settings(None);
        } else if self.buttons_dirty && self.pending_buttons.is_some() {
            self.submit_buttons(None);
        } else if self.autoswitch_dirty {
            self.save_autoswitch_now(ctx);
        }
    }

    fn apply_revert_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, is_settings: bool) {
        let dirty = if is_settings {
            self.settings_dirty
        } else {
            self.buttons_dirty
        };
        // The buttons hug the centre line of the pinned bottom strip at
        // any font scale (theme half-strip trick); the unsaved-changes
        // note gets its own centred line above them.
        if dirty {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("● Unsaved changes").weak().italics());
            });
        }
        let label = if is_settings {
            "Apply settings"
        } else {
            "Apply button mappings"
        };
        let busy = self.busy();
        let (apply_clicked, revert_clicked) = self.action_bar(ui, dirty && !busy, label);
        if apply_clicked {
            if is_settings {
                self.submit_settings(None);
            } else {
                self.submit_buttons(None);
            }
        }
        if revert_clicked {
            self.load_pending_from_profile();
            self.set_status("Changes reverted", ctx);
        }
    }
}

/// Truncate a string for display, adding "…" if too long.
/// Counts characters, not bytes: slicing multi-byte text (Cyrillic or CJK
/// paths, emoji) at an arbitrary byte index panics the whole GUI.
fn truncate(s: &str, max_len: usize) -> String {
    if s.chars().count() <= max_len {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_len).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::truncate;

    #[test]
    fn truncate_leaves_short_strings_alone() {
        assert_eq!(truncate("kwrite", 20), "kwrite");
        assert_eq!(truncate("12345678901234567890", 20), "12345678901234567890");
        // 4 CJK characters are 12 bytes but must not be truncated at 4.
        let cjk = "\u{4e00}\u{4e8c}\u{4e09}\u{56db}";
        assert_eq!(truncate(cjk, 4), cjk);
    }

    #[test]
    fn truncate_cuts_long_ascii() {
        assert_eq!(
            truncate(&"x".repeat(30), 20),
            format!("{}…", "x".repeat(20))
        );
    }

    #[test]
    fn truncate_multibyte_does_not_panic() {
        // Review finding 1.3: byte-slicing at the limit panicked the whole
        // GUI on this kind of path, and the panic returned on every start
        // because the command was persisted in openers.json.
        let s = "~/Документы/kwrite.desktop --max";
        let out = truncate(s, 20);
        assert!(out.ends_with('…'));
        assert_eq!(out.chars().count(), 21);
    }
}

#[cfg(test)]
mod auto_apply_tests;
#[cfg(test)]
mod daemon_tests;
#[cfg(test)]
mod lock_tests;
#[cfg(test)]
mod preview;
