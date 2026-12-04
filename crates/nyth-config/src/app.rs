//! NewNyth egui application

use eframe::egui;

use roccat_nyth_hid::display;
use roccat_nyth_hid::protocol::*;

use crate::daemon::{Call, DaemonLink, Reply};
use crate::device::{Job, Outcome, TcuOp, Worker};
use crate::state::{ASSIGNABLE_BUTTON_TYPES, DeviceState, HID_KEYS, hid_key_name};

/// Flat-vector Nyth illustrations with the button numbering baked in, used
/// on the Buttons tab. Rendered in-repo (not Roccat artwork; see ROADMAP).
const NYTH_TOP_PNG: &[u8] = include_bytes!("../../../assets/images/nyth_top.png");
const NYTH_SIDE_PNG: &[u8] = include_bytes!("../../../assets/images/nyth_side.png");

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

/// How long the "Keep settings?" dialogs wait before reverting. The
/// original uses a 20 s timeout dialog for both the calibration keep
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

/// Open "Keep settings?" revert dialog after a lift-off distance write.
///
/// The device applies distance changes immediately, so the dialog owns
/// the undo: `previous` is written back on Revert, on closing the
/// window, or when the countdown runs out, mirroring the original
/// `dcu_changed_cb`.
struct DcuKeep {
    /// Setting the dialog asks about (currently applied on the device).
    applied: DistanceControl,
    /// Setting written back when the dialog reverts.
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
}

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
    auto_apply_profile: bool,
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
    /// Open DCU keep-or-revert dialog (Advanced tab).
    dcu_keep: Option<DcuKeep>,
    /// Profile clicked in the bar while edits are pending: held here
    /// until the user answers Save / Discard / Cancel.
    switch_prompt: Option<u8>,
    /// Set when a window close was intercepted because edits are pending.
    close_prompt: bool,
    /// Set once the guard dialog answered "quit": lets the close request
    /// through even though the dirty flags may still be set.
    quitting: bool,
    /// Auto-switch card whose header name field is open (pencil button).
    name_editing: Option<u8>,
    /// Ask the header name field for keyboard focus once it appears.
    name_edit_focus: bool,
    /// Last time the active-profile byte was re-read (indicator refresh poll).
    last_profile_poll: std::time::Instant,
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
            crate::state::notify_daemon_profile_changed,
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
            auto_apply_profile: true,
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
            switch_prompt: None,
            close_prompt: false,
            quitting: false,
            name_editing: None,
            name_edit_focus: false,
            last_profile_poll: std::time::Instant::now(),
            tex_nyth_top: None,
            tex_nyth_side: None,
        }
    }

    /// Decode one of the embedded mouse illustrations into a texture (once).
    fn mouse_texture(
        cache: &mut Option<egui::TextureHandle>,
        ctx: &egui::Context,
        name: &str,
        png: &[u8],
    ) -> Option<egui::TextureHandle> {
        if cache.is_none() {
            let rgba = image::load_from_memory(png).ok()?.into_rgba8();
            let color_img = egui::ColorImage::from_rgba_unmultiplied(
                [rgba.width() as usize, rgba.height() as usize],
                rgba.as_raw(),
            );
            *cache = Some(ctx.load_texture(name, color_img, egui::TextureOptions::LINEAR));
        }
        cache.clone()
    }

    /// Paint a mouse illustration aspect-fitted into `max_h` of the column,
    /// centred, never above `max_scale` of its natural size.
    fn mouse_illustration(
        ui: &mut egui::Ui,
        tex: Option<&egui::TextureHandle>,
        max_h: f32,
        max_scale: f32,
    ) {
        let Some(tex) = tex else { return };
        let avail_w = ui.available_width();
        let size = tex.size_vec2();
        let scale = (avail_w / size.x)
            .min(max_h / size.y)
            .min(1.0)
            .min(max_scale.max(0.0));
        let img_size = size * scale;
        let frame =
            egui::Rect::from_min_size(ui.cursor().min, egui::vec2(avail_w, max_h.max(img_size.y)));
        ui.advance_cursor_after_rect(frame);
        let rect = egui::Rect::from_center_size(frame.center(), img_size);
        let pad = 1.0;
        ui.painter()
            .rect_filled(rect.expand(pad), 4.0, crate::theme::ILLU_BG);
        ui.painter().image(
            tex.id(),
            rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            egui::Color32::WHITE,
        );
        ui.painter().rect_stroke(
            rect.expand(pad),
            4.0,
            egui::Stroke::new(1.0, crate::theme::EDGE),
            egui::StrokeKind::Outside,
        );
    }

    fn set_status(&mut self, msg: impl Into<String>, ctx: &egui::Context) {
        self.status_message = Some((msg.into(), ctx.input(|i| i.time)));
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
    /// the guard dialog stays open and nothing is lost.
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
        // Only finish what the user still wants: the guard dialog may have
        // been cancelled while the writes were running.
        match after {
            After::Switch(target) if self.switch_prompt == Some(target) => {
                self.perform_profile_switch(target);
            }
            After::Quit if self.close_prompt => {
                self.close_prompt = false;
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            _ => {}
        }
    }

    fn activate_profile_on_device(&mut self, index: u8) {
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

        // Unsaved-edit guard for the window close button: eframe would quit
        // without asking, so cancel the close while edits are pending and
        // let `ui_close_confirm` decide what happens next. `quitting` marks
        // an answered dialog: its own close request must not be re-cancelled.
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
                    ui.label(egui::RichText::new("Profile").strong());

                    let prev = self.selected_profile;
                    for i in 0..NYTH_PROFILE_NUM {
                        let btn = if i == self.selected_profile {
                            egui::Button::new(egui::RichText::new(format!("{}", i + 1)).strong())
                                .fill(ui.visuals().selection.bg_fill)
                        } else {
                            egui::Button::new(format!("{}", i + 1))
                        };
                        let tip = match self.state.profile_names.get(i) {
                            Some(name) => format!("Profile {}: {}", i + 1, name),
                            None => format!("Profile {}", i + 1),
                        };
                        let r = ui.add_sized([30.0, 26.0], btn).on_hover_text(tip);
                        if r.clicked() && i != self.selected_profile {
                            if self.settings_dirty || self.buttons_dirty {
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
                    }

                    if prev != self.selected_profile {
                        self.load_pending_from_profile();
                    }

                    ui.separator();
                    ui.checkbox(&mut self.auto_apply_profile, "Auto-apply");

                    if self.auto_apply_profile
                        && prev != self.selected_profile
                        && self.selected_profile != self.state.active_profile
                    {
                        let idx = self.selected_profile;
                        self.activate_profile_on_device(idx);
                    }

                    if !self.auto_apply_profile
                        && self.selected_profile != self.state.active_profile
                        && ui.button("Activate on device").clicked()
                    {
                        let idx = self.selected_profile;
                        self.activate_profile_on_device(idx);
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
            if let Some(app_class) = DeviceState::poll_captured_app() {
                let (profile_idx, slot_idx) = self.capturing_for.take().unwrap();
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
                            "Captured: {} → MP {} slot {}",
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
                        format!("Captured: {} → MP {}", app_class, profile_idx + 1),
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
                    ui.separator();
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
                    ui.separator();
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
        self.ui_switch_confirm(&ctx);
        self.ui_close_confirm(&ctx);
    }
}

// ─── Settings panel (unchanged from v0.3.0) ────────────────────────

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

    fn ui_settings(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        // The edit buffer is lent out of `self` while the tab draws, so
        // the cards can change it and still call `&mut self` helpers. It
        // goes back at the end; nothing in between reads the field. The
        // other tabs do the same.
        let Some(mut lent) = self.pending_settings.take() else {
            ui.label("No settings available.");
            return;
        };
        let settings = &mut lent;

        ui.heading(format!("Profile {}: Settings", self.selected_profile + 1));
        ui.add_space(8.0);

        // Single stacked column, contents centred (Swarm keeps Settings
        // narrow and vertical rather than spreading over two columns).
        crate::theme::card(ui, "DPI switcher", |ui| {
            ui.vertical_centered(|ui| {
                for i in 0..NYTH_CPI_LEVELS_NUM {
                    crate::theme::centered_row_fit_sized(ui, 34.0, |ui| {
                        let mut en = settings.cpi_levels_enabled & (1 << i) != 0;
                        if ui.checkbox(&mut en, "").changed() {
                            if en {
                                settings.cpi_levels_enabled |= 1 << i;
                            } else {
                                settings.cpi_levels_enabled &= !(1 << i);
                            }
                            self.settings_dirty = true;
                        }
                        let mut cpi = settings.cpi_level(i) as f32;
                        let label = if settings.cpi_active as usize == i {
                            format!("Level {} ★", i + 1)
                        } else {
                            format!("Level {}", i + 1)
                        };
                        // Whole row (name, bar, value box) dims while the
                        // level is unchecked — only the checkbox stays live.
                        ui.add_enabled_ui(en, |ui| {
                            let text = if en {
                                egui::RichText::new(label)
                            } else {
                                egui::RichText::new(label).weak()
                            };
                            ui.add_sized(
                                [88.0, 20.0],
                                egui::Label::new(text).halign(egui::Align::Max),
                            );
                            // Swarm's DPI switcher: chunky segmented rail
                            // with preset ticks and a value box.
                            let slider = crate::widgets::SegmentedSlider::new(
                                &mut cpi,
                                NYTH_CPI_MIN as f32..=NYTH_CPI_MAX as f32,
                            )
                            .step(NYTH_CPI_STEP as f32)
                            .width(300.0)
                            .value_box(0)
                            .tick(200.0, "200")
                            .tick(2000.0, "2000")
                            .tick(4000.0, "4000")
                            .tick(6000.0, "6000")
                            .tick(8200.0, "8200")
                            .tick(12000.0, "12000");
                            if ui.add(slider).changed() {
                                settings.set_cpi_level(i, cpi as u16);
                                self.settings_dirty = true;
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                crate::theme::centered_row_fit(ui, |ui| {
                    ui.label("Active level:");
                    for i in 0..NYTH_CPI_LEVELS_NUM {
                        if ui
                            .selectable_label(
                                settings.cpi_active as usize == i,
                                format!("{}", i + 1),
                            )
                            .clicked()
                            && settings.cpi_active as usize != i
                        {
                            settings.cpi_active = i as u8;
                            self.settings_dirty = true;
                        }
                    }
                });
            });
        });

        ui.add_space(8.0);
        crate::theme::card(ui, "Sensitivity", |ui| {
            ui.vertical_centered(|ui| {
                // Swarm shows sensitivity as −5…+5 around a neutral 0;
                // the device stores 1…11 (6 = neutral), a straight −6 shift.
                // This is the synced control: Y follows X unless advanced
                // sensitivity (Advanced tab) has split the axes.
                let mut sx = settings.sensitivity_x as f32 - 6.0;
                crate::theme::centered_row_fit_sized(ui, 34.0, |ui| {
                    let mut slider =
                        crate::widgets::SegmentedSlider::new(&mut sx, -5.0..=5.0).width(300.0);
                    for t in -5..=5 {
                        slider = slider.tick(t as f32, t.to_string());
                    }
                    if ui.add(slider.value_box(0)).changed() {
                        let v = (sx + 6.0).round() as u8;
                        settings.sensitivity_x = v;
                        if settings.advanced_sensitivity == 0 {
                            settings.sensitivity_y = v;
                        }
                        self.settings_dirty = true;
                    }
                });
                if settings.advanced_sensitivity != 0 {
                    ui.label(
                        egui::RichText::new(
                            "Separate axes are enabled - set X and Y on the Advanced tab.",
                        )
                        .small()
                        .weak(),
                    );
                }
            });
        });
        self.pending_settings = Some(lent);
    }

    // ─── Advanced panel (Swarm's third tab) ──────────────────────────

    fn ui_advanced(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let Some(mut lent) = self.pending_settings.take() else {
            ui.label("No settings available.");
            return;
        };
        let settings = &mut lent;

        ui.heading(format!("Profile {}: Advanced", self.selected_profile + 1));
        ui.add_space(8.0);

        // Two-up when the window is wide enough, stacked when narrow
        // (the same width-driven reflow the Auto-Switch profile cards
        // use). The cards clamp their contents to the column width, so
        // a narrower column just shrinks the sliders, never overflows.
        let gap = ui.spacing().item_spacing.x.max(14.0);
        // `ui.horizontal` inserts its own item spacing between the three
        // children (left card, spacer, right card) on top of the explicit
        // gap; if the row is even a few points wider than the viewport,
        // the right card spills past the window - account for every point
        // here (same trap as the Button Assignment three-column block).
        let junction = gap + ui.spacing().item_spacing.x;
        let min_col_w = 500.0;
        let avail_w = ui.available_width();
        let col_w = (avail_w - 2.0 * junction - 2.0) / 2.0;
        let wide = col_w >= min_col_w;
        let col_w = if wide { col_w } else { avail_w };

        if wide {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    self.card_advanced_sensitivity(ui, settings);
                });
                ui.add_space(gap);
                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    self.card_polling_rate(ui, settings);
                });
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    self.card_tcu(ui);
                });
                ui.add_space(gap);
                ui.vertical(|ui| {
                    ui.set_width(col_w);
                    self.card_dcu(ui);
                });
            });
        } else {
            self.card_advanced_sensitivity(ui, settings);
            ui.add_space(8.0);
            self.card_polling_rate(ui, settings);
            ui.add_space(8.0);
            self.card_tcu(ui);
            ui.add_space(8.0);
            self.card_dcu(ui);
        }

        ui.add_space(6.0);
        ui.label(
            egui::RichText::new(
                "Tracking and lift-off distance are mouse-wide settings: they apply immediately and are shared by all profiles.",
            )
            .weak(),
        );
        self.pending_settings = Some(lent);
    }

    /// Split-axis sensitivity card (Advanced tab, per-profile).
    fn card_advanced_sensitivity(&mut self, ui: &mut egui::Ui, settings: &mut ProfileSettings) {
        crate::theme::card(ui, "Advanced sensitivity", |ui| {
            ui.vertical_centered(|ui| {
                let adv = settings.advanced_sensitivity != 0;
                let axes = [
                    ('X', settings.sensitivity_x, true),
                    ('Y', settings.sensitivity_y, adv),
                ];
                for (axis, value, enabled) in axes {
                    // −5…+5 display, device stores 1…11 (see Settings tab).
                    let mut v = value as f32 - 6.0;
                    crate::theme::centered_row_fit_sized(ui, 34.0, |ui| {
                        ui.add_sized(
                            [30.0, 20.0],
                            egui::Label::new(format!("{axis}:")).halign(egui::Align::Max),
                        );
                        ui.add_enabled_ui(enabled, |ui| {
                            let mut slider =
                                crate::widgets::SegmentedSlider::new(&mut v, -5.0..=5.0)
                                    .width(300.0);
                            for t in -5..=5 {
                                slider = slider.tick(t as f32, t.to_string());
                            }
                            if ui.add(slider.value_box(0)).changed() {
                                let raw = (v + 6.0).round() as u8;
                                if axis == 'X' {
                                    settings.sensitivity_x = raw;
                                } else {
                                    settings.sensitivity_y = raw;
                                }
                                self.settings_dirty = true;
                            }
                        });
                    });
                }
                ui.add_space(4.0);
                let mut adv = settings.advanced_sensitivity != 0;
                if ui
                    .checkbox(&mut adv, "Enable advanced sensitivity")
                    .changed()
                {
                    settings.advanced_sensitivity = if adv { 1 } else { 0 };
                    // Never jump: the Y axis starts where X is, whichever
                    // way the switch is thrown.
                    settings.sensitivity_y = settings.sensitivity_x;
                    self.settings_dirty = true;
                }
            });
        });
    }

    /// Polling-rate card (Advanced tab, per-profile).
    fn card_polling_rate(&mut self, ui: &mut egui::Ui, settings: &mut ProfileSettings) {
        crate::theme::card(ui, "Polling rate", |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new("How often the mouse reports to the computer.").weak(),
                );
                let mut rate = settings.polling_rate;
                ui.vertical_centered(|ui| {
                    for (v, l) in [
                        (1u8, "125 Hz"),
                        (2, "250 Hz"),
                        (3, "500 Hz"),
                        (4, "1000 Hz"),
                    ] {
                        if ui.radio_value(&mut rate, v, l).changed() {
                            settings.polling_rate = rate;
                            self.settings_dirty = true;
                        }
                    }
                });
            });
        });
    }

    /// Tracking Control Unit card (Advanced tab, mouse-wide setting).
    fn card_tcu(&mut self, ui: &mut egui::Ui) {
        crate::theme::card(ui, "Tracking Control Unit", |ui| {
            ui.vertical_centered(|ui| {
                match self.state.control_unit {
                    Some(cu) => {
                        let on = cu.tcu != 0;
                        ui.label(
                            egui::RichText::new(format!(
                                "Lift-off detection is currently {}.",
                                if on { "on" } else { "off" }
                            ))
                            .weak(),
                        );
                        // Measured and centred as a group (a plain
                        // horizontal fills the card and packs left; the
                        // old fixed-width `centered_row` strip packed
                        // narrower content against its left edge too).
                        crate::theme::centered_row_fit(ui, |ui| {
                            // The device only ever switches the TCU on
                            // through the surface-calibration handshake,
                            // so selecting "On" opens the wizard and
                            // "Off" stays the direct write.
                            let idle = self.tcu_wizard.is_none() && !self.busy();
                            if ui.radio(on, "On").clicked() && !on && idle {
                                self.tcu_wizard = Some(TcuWizard {
                                    stage: TcuWizardStage::Intro,
                                });
                            }
                            if ui.radio(!on, "Off").clicked() && on && idle {
                                self.submit(Job::Tcu(TcuOp::Off), Then::TcuOff);
                            }
                        });
                        ui.label(
                            egui::RichText::new(
                                "Switching it back on runs the surface-calibration wizard.",
                            )
                            .weak(),
                        );
                    }
                    None => {
                        ui.label("Could not read the sensor state.");
                        ui.label(
                            egui::RichText::new("Use ↻ Refresh once the mouse is reachable.")
                                .weak(),
                        );
                    }
                }
            });
        });
    }

    /// Distance Control Unit card (Advanced tab, mouse-wide setting).
    fn card_dcu(&mut self, ui: &mut egui::Ui) {
        crate::theme::card(ui, "Distance Control Unit", |ui| {
            ui.vertical_centered(|ui| {
                match self.state.control_unit {
                    Some(cu) => {
                        let current = DistanceControl::from_u8(cu.dcu);
                        ui.label(
                            egui::RichText::new(
                                "Lift-off distance: how high the mouse may float before tracking stops.",
                            )
                            .weak(),
                        );
                        // Measured and centred as a group (see the TCU
                        // note above).
                        crate::theme::centered_row_fit(ui, |ui| {
                            for d in DistanceControl::ALL {
                                if ui.radio(d == current, Self::dcu_label(d)).clicked()
                                    && d != current
                                    && self.dcu_keep.is_none()
                                    && !self.busy()
                                {
                                    // Mirrors the original dcu_changed_cb:
                                    // the device thread live-reads the old
                                    // value, skips when it already matches,
                                    // writes the new one; the outcome then
                                    // opens the keep-or-revert dialog.
                                    self.submit(
                                        Job::SetDistance {
                                            target: d,
                                            only_if_changed: true,
                                        },
                                        Then::DcuSet,
                                    );
                                }
                            }
                        });
                    }
                    None => {
                        ui.label("Could not read the sensor state.");
                    }
                }
            });
        });
    }

    /// Swarm's labels for the lift-off distance settings.
    fn dcu_label(d: DistanceControl) -> &'static str {
        match d {
            DistanceControl::Off => "Off (default)",
            DistanceControl::Normal => "Normal",
            DistanceControl::Low => "Low",
            DistanceControl::ExtraLow => "Extra Low",
        }
    }

    // ─── TCU surface-calibration wizard ─────────────────────────────

    fn tcu_show_done(&mut self, message: impl Into<String>) {
        self.tcu_wizard = Some(TcuWizard {
            stage: TcuWizardStage::Done {
                message: message.into(),
            },
        });
    }

    /// Hand a handshake step to the device thread; the wizard shows
    /// `label` and no buttons until the outcome moves it on.
    fn tcu_send(&mut self, op: TcuOp, label: &'static str, then: Then) {
        self.tcu_wizard = Some(TcuWizard {
            stage: TcuWizardStage::Working { op, label },
        });
        self.submit(Job::Tcu(op), then);
    }

    /// "Start" on the intro page: arm the daemon watch, then open the
    /// handshake. The daemon owns the event endpoints, so without it
    /// the completion event could never reach the wizard.
    /// The check runs on the daemon thread; `on_daemon_reply` continues.
    fn tcu_start_test(&mut self) {
        self.tcu_wizard = Some(TcuWizard {
            stage: TcuWizardStage::Checking,
        });
        self.daemon.submit(Call::IsRunning, DaemonThen::TcuStart);
    }

    /// The keep dialog was answered with "Keep": commit the new data.
    fn tcu_accept(&mut self) {
        self.tcu_send(
            TcuOp::Accept,
            "Activating the calibration…",
            Then::TcuAccepted,
        );
    }

    /// Discard the calibration (Discard button, mid-test Cancel, or an
    /// unanswered keep dialog).
    fn tcu_discard(&mut self, why: &'static str) {
        self.tcu_send(
            TcuOp::Cancel,
            "Discarding the calibration…",
            Then::TcuDiscarded { why },
        );
    }

    /// Window X: cancel whatever handshake is pending, then close. This
    /// is the teardown the C original forgets when its calibration dialog is
    /// closed mid-calibration. A step already on its way settles the
    /// handshake itself, except Start, which still needs the cancel
    /// (queued behind it, so it reaches the mouse second).
    fn tcu_abandon(&mut self) {
        let needs_cancel = self.tcu_wizard.as_ref().is_some_and(|w| {
            matches!(
                w.stage,
                TcuWizardStage::Testing { .. }
                    | TcuWizardStage::Keep { .. }
                    | TcuWizardStage::Working {
                        op: TcuOp::Start,
                        ..
                    }
            )
        });
        if needs_cancel {
            DeviceState::cancel_tcu_watch();
            self.submit(Job::Tcu(TcuOp::Cancel), Then::TcuAbandoned);
        }
        self.tcu_wizard = None;
    }

    /// A handshake step came back. The wizard may have been closed in the
    /// meantime; then only the status bar reports.
    fn on_tcu_outcome(&mut self, then: Then, result: Result<(), String>, ctx: &egui::Context) {
        let open = self.tcu_wizard.is_some();
        match then {
            Then::TcuOff => match result {
                Ok(()) => self.set_status("Tracking Control Unit off", ctx),
                Err(e) => self.set_status(format!("Error: {e}"), ctx),
            },
            Then::TcuStarted => match result {
                Ok(()) if open => {
                    self.tcu_wizard = Some(TcuWizard {
                        stage: TcuWizardStage::Testing {
                            started: std::time::Instant::now(),
                        },
                    });
                }
                // Abandoned while starting: tcu_abandon queued the cancel.
                Ok(()) => {}
                Err(e) => {
                    DeviceState::cancel_tcu_watch();
                    if open {
                        self.tcu_show_done(format!("Could not start the calibration: {e}"));
                    }
                }
            },
            Then::TcuAccepted => {
                DeviceState::cancel_tcu_watch();
                match result {
                    Ok(()) => {
                        if open {
                            self.tcu_show_done("New calibration data activated.");
                        }
                        self.set_status("Tracking Control Unit on", ctx);
                    }
                    Err(e) if open => {
                        self.tcu_show_done(format!("Could not activate the calibration: {e}"));
                    }
                    Err(e) => self.set_status(format!("Error: {e}"), ctx),
                }
            }
            Then::TcuDiscarded { why } => {
                DeviceState::cancel_tcu_watch();
                match result {
                    Ok(()) => {
                        if open {
                            self.tcu_show_done(why);
                        }
                        self.set_status("Tracking Control Unit stays off", ctx);
                    }
                    Err(e) if open => {
                        self.tcu_show_done(format!("Could not discard the calibration: {e}"));
                    }
                    Err(e) => self.set_status(format!("Error: {e}"), ctx),
                }
            }
            Then::TcuTimedOut => {
                DeviceState::cancel_tcu_watch();
                if let Err(e) = result {
                    log::warn!("Could not send TCU cancel: {e}");
                }
                if open {
                    self.tcu_show_done(
                        "The mouse did not answer in time. Put it on the surface you use \
                         and keep it moving in slow circles while the test runs.",
                    );
                }
            }
            Then::TcuAbandoned => {
                if let Err(e) = result {
                    log::warn!("Could not send TCU cancel: {e}");
                }
                self.set_status("Calibration aborted", ctx);
            }
            _ => {}
        }
    }

    /// Pump the wizard timers and draw its window, once per frame while
    /// it is open. The `request_repaint_after` calls keep the countdowns
    /// moving without spinning the event loop.
    fn ui_tcu_wizard(&mut self, ctx: &egui::Context) {
        enum Tick {
            None,
            Responded,
            TestTimedOut,
            KeepExpired,
        }
        #[derive(Clone, Copy, PartialEq)]
        enum WizardAction {
            None,
            Start,
            CancelTest,
            Accept,
            Discard,
            Close,
            Abandon,
        }

        // 1) Time- and event-driven transitions, decided without
        //    holding a wizard borrow across any device write.
        let mut tick = Tick::None;
        match &self.tcu_wizard {
            None => return,
            Some(w) => match w.stage {
                TcuWizardStage::Testing { started } => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(150));
                    if DeviceState::poll_tcu_event() {
                        tick = Tick::Responded;
                    } else if started.elapsed() > TCU_TEST_TIMEOUT {
                        tick = Tick::TestTimedOut;
                    }
                }
                TcuWizardStage::Keep { started } => {
                    ctx.request_repaint_after(std::time::Duration::from_millis(250));
                    if started.elapsed() > KEEP_TIMEOUT {
                        tick = Tick::KeepExpired;
                    }
                }
                _ => {}
            },
        }
        match tick {
            Tick::None => {}
            Tick::Responded => {
                self.tcu_wizard = Some(TcuWizard {
                    stage: TcuWizardStage::Keep {
                        started: std::time::Instant::now(),
                    },
                });
            }
            Tick::TestTimedOut => {
                self.tcu_send(TcuOp::Cancel, "Stopping the test…", Then::TcuTimedOut);
            }
            Tick::KeepExpired => self.tcu_discard("Reverted automatically: calibration discarded."),
        }

        // 2) Draw the current stage, collecting the pressed button.
        let Some(wizard) = self.tcu_wizard.as_mut() else {
            return;
        };
        let busy = self.user_jobs > 0;
        let mut action = WizardAction::None;
        let mut open = true;
        egui::Window::new("Surface calibration")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| match &mut wizard.stage {
                    TcuWizardStage::Intro => {
                        // `.strong()` renders in the theme's accent blue
                        // (egui paints strong text with the active-widget
                        // colour), matching the dialogs' question lines.
                        ui.label(
                            egui::RichText::new(
                                "The tracking unit can only be switched on by \
                                 calibrating the surface it works on.",
                            )
                            .strong(),
                        );
                        ui.add_space(8.0);
                        ui.label(
                            "1. Put the mouse on the surface you use.\n\
                             2. Press Start, then lift the mouse and move it\n     slowly in circles.\n\
                             3. Stop as soon as the test reports back.",
                        );
                        ui.add_space(12.0);
                        // Start waits for any device write still running
                        // (e.g. a settings Apply) so the handshake is not
                        // queued behind it with the timer already going.
                        let (start, cancel) = crate::theme::centered_pair_enabled(
                            ui, !busy, "Start", true, "Cancel",
                        );
                        if start {
                            action = WizardAction::Start;
                        }
                        if cancel {
                            action = WizardAction::Abandon;
                        }
                    }
                    TcuWizardStage::Testing { started } => {
                        let left = countdown_left(*started, TCU_TEST_TIMEOUT);
                        ui.label("Calibrating: lift the mouse and move it in\nslow circles…");
                        ui.add_space(8.0);
                        let frac = 1.0 - left / TCU_TEST_TIMEOUT.as_secs_f32();
                        ui.add_sized(
                            [320.0, 20.0],
                            egui::ProgressBar::new(frac.clamp(0.0, 1.0))
                                .animate(true)
                                .text(format!("{left:.0} s")),
                        );
                        ui.add_space(12.0);
                        if ui.button("Cancel").clicked() {
                            action = WizardAction::CancelTest;
                        }
                    }
                    TcuWizardStage::Keep { started } => {
                        let left = countdown_left(*started, KEEP_TIMEOUT);
                        ui.label(egui::RichText::new("Keep the new calibration?").strong());
                        ui.label(format!("Reverting automatically in {left:.0} s."));
                        ui.add_space(12.0);
                        let (keep, discard) = crate::theme::centered_pair(ui, "Keep", "Discard");
                        if keep {
                            action = WizardAction::Accept;
                        }
                        if discard {
                            action = WizardAction::Discard;
                        }
                    }
                    TcuWizardStage::Checking => {
                        ui.label("Checking the nythd service…");
                        ui.add_space(8.0);
                        ui.spinner();
                    }
                    TcuWizardStage::Working { label, .. } => {
                        ui.label(*label);
                        ui.add_space(8.0);
                        ui.spinner();
                    }
                    TcuWizardStage::Done { message } => {
                        ui.label(message.as_str());
                        ui.add_space(12.0);
                        if ui.button("Close").clicked() {
                            action = WizardAction::Close;
                        }
                    }
                });
            });
        if !open {
            action = WizardAction::Abandon;
        }

        // 3) Apply the pressed button (the writes need `&mut self`,
        //    which the window borrow above has released).
        match action {
            WizardAction::None => {}
            WizardAction::Start => self.tcu_start_test(),
            WizardAction::CancelTest => {
                self.tcu_discard("Calibration cancelled. The tracking unit stays off.");
            }
            WizardAction::Accept => self.tcu_accept(),
            WizardAction::Discard => {
                self.tcu_discard("Calibration discarded. The tracking unit stays off.");
            }
            WizardAction::Close => self.tcu_wizard = None,
            WizardAction::Abandon => self.tcu_abandon(),
        }
    }

    // ─── Unsaved-edit guard dialogs ───────────────────────────────────

    /// Guard dialog for the profile bar: switching profiles reloads the
    /// editor from the cached profile data and would silently drop unsaved
    /// settings or button edits.
    fn ui_switch_confirm(&mut self, ctx: &egui::Context) {
        let Some(target) = self.switch_prompt else {
            return;
        };
        let busy = self.busy();
        let mut save_and_switch = false;
        let mut discard_and_switch = false;
        let mut cancelled = false;
        let mut open = true;
        egui::Window::new("Switch profiles?")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "Profile {} has unsaved changes.",
                            self.selected_profile + 1
                        ))
                        .strong(),
                    );
                    ui.label(format!(
                        "Switching to profile {} would discard them.",
                        target + 1
                    ));
                    ui.add_space(12.0);
                    let (save, discard) = crate::theme::centered_pair_enabled(
                        ui,
                        !busy,
                        "Save & switch",
                        !busy,
                        "Discard & switch",
                    );
                    if save {
                        save_and_switch = true;
                    }
                    if discard {
                        discard_and_switch = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });
        if !open || cancelled {
            self.switch_prompt = None;
            return;
        }
        if save_and_switch {
            // The writes run on the device thread; the switch happens once
            // they all succeed. On a failed write the dialog stays open on
            // the current profile and the status bar shows the error.
            self.save_step(After::Switch(target), ctx);
        } else if discard_and_switch {
            self.perform_profile_switch(target);
        }
    }

    /// Answer to the switch guard: move the editor to `target` and apply
    /// the same Auto-apply follow-through the plain profile-bar click does
    /// (that check runs in the click's own frame, which the dialog answer
    /// comes after). Without this the device would keep the old profile
    /// while the GUI shows the new one.
    fn perform_profile_switch(&mut self, target: u8) {
        self.selected_profile = target;
        self.load_pending_from_profile();
        self.switch_prompt = None;
        if self.auto_apply_profile && self.selected_profile != self.state.active_profile {
            self.activate_profile_on_device(target);
        }
    }

    /// Guard dialog for a window close intercepted in `ui`: saving quits
    /// only after every pending edit reaches the device or a config file,
    /// discarding quits at once, and closing the dialog keeps editing.
    fn ui_close_confirm(&mut self, ctx: &egui::Context) {
        if !self.close_prompt {
            return;
        }
        let busy = self.busy();
        let mut save_and_quit = false;
        let mut discard_and_quit = false;
        let mut keep_editing = false;
        let mut open = true;
        egui::Window::new("Unsaved changes")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new("You have unsaved changes.").strong());
                    ui.label("Quitting now would discard them.");
                    ui.add_space(12.0);
                    let (save, discard) = crate::theme::centered_pair_enabled(
                        ui,
                        !busy,
                        "Save & quit",
                        !busy,
                        "Discard & quit",
                    );
                    if save {
                        save_and_quit = true;
                    }
                    if discard {
                        discard_and_quit = true;
                    }
                    if ui.button("Keep editing").clicked() {
                        keep_editing = true;
                    }
                });
            });
        if save_and_quit {
            // Quits from the save chain once everything is written.
            self.save_step(After::Quit, ctx);
        } else if discard_and_quit {
            self.close_prompt = false;
            self.quitting = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if keep_editing || !open {
            self.close_prompt = false;
        }
    }

    // ─── DCU keep-or-revert dialog ────────────────────────────────────

    /// Pump and draw the "Keep settings?" dialog for a lift-off
    /// distance change, mirroring the original 20 s timeout dialog:
    /// Revert, closing the window, or simply not answering all restore
    /// the previous setting.
    fn ui_dcu_keep(&mut self, ctx: &egui::Context) {
        let Some(keep) = &self.dcu_keep else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let applied = keep.applied;
        let previous = keep.previous;
        let left = countdown_left(keep.started, KEEP_TIMEOUT);

        // Running out of time answers the dialog with "Revert".
        #[derive(Clone, Copy, PartialEq)]
        enum Answer {
            None,
            Keep,
            Revert,
        }
        let mut action = if left <= 0.0 {
            Answer::Revert
        } else {
            Answer::None
        };
        let mut open = true;
        egui::Window::new("Keep settings?")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(340.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(format!(
                            "Keep the lift-off distance: {}?",
                            Self::dcu_label(applied)
                        ))
                        .strong(),
                    );
                    ui.label(format!(
                        "Reverting automatically in {:.0} s.",
                        left.max(0.0)
                    ));
                    ui.add_space(12.0);
                    let (keep, revert) = crate::theme::centered_pair(ui, "Keep", "Revert");
                    if keep {
                        action = Answer::Keep;
                    }
                    if revert {
                        action = Answer::Revert;
                    }
                });
            });
        if !open {
            action = Answer::Revert;
        }

        match action {
            Answer::None => {}
            Answer::Keep => {
                self.dcu_keep = None;
                self.set_status("Lift-off distance kept", ctx);
            }
            Answer::Revert => {
                self.dcu_keep = None;
                self.submit(
                    Job::SetDistance {
                        target: previous,
                        only_if_changed: false,
                    },
                    Then::DcuReverted,
                );
            }
        }
    }

    // ─── Lighting panel ──────────────────────────────────────

    fn ui_lighting(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        let Some(mut lent) = self.pending_settings.take() else {
            ui.label("No settings available.");
            return;
        };
        let settings = &mut lent;

        ui.heading(format!("Profile {}: Lighting", self.selected_profile + 1));
        ui.add_space(8.0);

        let mut enabled = (settings.lights_enabled & 0x03) == 3;
        if ui.checkbox(&mut enabled, "Lighting enabled").changed() {
            settings.lights_enabled = if enabled {
                (settings.lights_enabled & !0x03) | 0x03
            } else {
                settings.lights_enabled & !0x03
            };
            self.settings_dirty = true;
        }

        if !enabled {
            ui.label(egui::RichText::new("Lighting is turned off.").weak());
        } else {
            ui.add_space(8.0);
            crate::theme::card(ui, "Colours", |ui| {
                // Roomier text and fatter swatches take up the space the
                // (removed) preview card used to fill — the colour well
                // sizes itself from `interact_size`. `style_mut` is
                // clone-on-write: it applies to this card's `Ui` and its
                // children, not to the sibling cards.
                let style = ui.style_mut();
                style
                    .text_styles
                    .insert(egui::TextStyle::Body, egui::FontId::proportional(16.0));
                style
                    .text_styles
                    .insert(egui::TextStyle::Button, egui::FontId::proportional(16.0));
                style.spacing.interact_size = egui::vec2(26.0, 26.0);
                ui.vertical_centered(|ui| {
                    for (i, zone) in ["Logo", "Bottom"].iter().enumerate() {
                        crate::theme::centered_row_fit(ui, |ui| {
                            ui.add_sized(
                                [72.0, 26.0],
                                egui::Label::new(format!("{zone}:")).halign(egui::Align::Max),
                            );
                            let l = &mut settings.lights[i];
                            let mut c = [
                                l.red as f32 / 255.0,
                                l.green as f32 / 255.0,
                                l.blue as f32 / 255.0,
                            ];
                            if ui.color_edit_button_rgb(&mut c).changed() {
                                l.red = (c[0] * 255.0) as u8;
                                l.green = (c[1] * 255.0) as u8;
                                l.blue = (c[2] * 255.0) as u8;
                                self.settings_dirty = true;
                            }
                            ui.add_sized(
                                [98.0, 26.0],
                                egui::Label::new(format!(
                                    "#{:02x}{:02x}{:02x}",
                                    l.red, l.green, l.blue
                                ))
                                .halign(egui::Align::Min),
                            );
                            let bit = 4 + i;
                            let mut custom = settings.lights_enabled & (1 << bit) != 0;
                            if ui.checkbox(&mut custom, "Custom colour").changed() {
                                if custom {
                                    settings.lights_enabled |= 1 << bit;
                                } else {
                                    settings.lights_enabled &= !(1 << bit);
                                }
                                self.settings_dirty = true;
                            }
                        });
                    }
                });
            });
            ui.add_space(8.0);
            crate::theme::card(ui, "Effects", |ui| {
                ui.vertical_centered(|ui| {
                    crate::theme::centered_row_fit(ui, |ui| {
                        ui.label("Light effect:");
                        for (v, l) in [
                            (1u8, "Fully lit"),
                            (2, "Blinking"),
                            (3, "Breathing"),
                            (4, "Heartbeat"),
                        ] {
                            if ui.selectable_label(settings.light_effect == v, l).clicked()
                                && settings.light_effect != v
                            {
                                settings.light_effect = v;
                                self.settings_dirty = true;
                            }
                        }
                    });
                    if settings.light_effect > 1 {
                        let mut spd = settings.effect_speed as f32;
                        crate::theme::centered_row(ui, 400.0, |ui| {
                            if ui
                                .add(egui::Slider::new(&mut spd, 1.0..=3.0).text("Speed"))
                                .changed()
                            {
                                settings.effect_speed = spd as u8;
                                self.settings_dirty = true;
                            }
                        });
                    }
                    ui.add_space(4.0);
                    crate::theme::centered_row_fit(ui, |ui| {
                        ui.label("Colour effect:");
                        for (v, l) in [(0u8, "Off"), (1, "Simultaneously"), (2, "Up"), (3, "Down")]
                        {
                            if ui.selectable_label(settings.color_effect == v, l).clicked()
                                && settings.color_effect != v
                            {
                                settings.color_effect = v;
                                self.settings_dirty = true;
                            }
                        }
                    });
                });
            });
        }
        self.pending_settings = Some(lent);
    }

    // ─── Buttons panel (v0.7.1: 4-quadrant layout) ──────────

    fn ui_buttons(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        ui.heading(format!("Profile {}: Buttons", self.selected_profile + 1));
        ui.add_space(4.0);
        ui.label(egui::RichText::new("Select a button to configure. Shortcut and Open application have additional options below.").weak().italics());
        ui.add_space(8.0);

        let Some(mut lent) = self.pending_buttons.take() else {
            ui.label("No button data available.");
            return;
        };
        let buttons = &mut lent;

        // Button index ranges:
        // Standard main: 0..8    (Left, Right, Middle, Wheel up/down, Top, Fin left/right)
        // Standard side: 8..20   (Side 1–12)
        // EasyShift main: 20..28
        // EasyShift side: 28..40

        // The three-column block below flows directly into the outer
        // `section_scroll` (same as the other tabs) so the scrollbar
        // styling stays uniform; it must not open a second scroll area.
        {
            // Three columns sized to their content: Standard combos,
            // EasyShift combos (each hugging the dropdowns), and the
            // numbered mouse illustrations taking the remaining width.
            let avail_w = ui.available_width();
            let gap = ui.spacing().item_spacing.x.max(10.0);
            // `ui.horizontal` inserts its own item spacing between the
            // columns on top of the explicit gaps; if the block is even a
            // few points wider than the viewport, egui shrinks the outer
            // scrollbar to a sliver, so account for every point here.
            let junction = gap + ui.spacing().item_spacing.x;
            let combo_w = 292.0f32;
            let img_w = (avail_w - 2.0 * combo_w - 2.0 * junction - 2.0).clamp(220.0, 560.0);
            let block_w = 2.0 * combo_w + img_w + 2.0 * junction;
            let pad = ((avail_w - block_w) / 2.0).max(0.0);

            let top_tex =
                Self::mouse_texture(&mut self.tex_nyth_top, ui.ctx(), "nyth_top", NYTH_TOP_PNG);
            let side_tex = Self::mouse_texture(
                &mut self.tex_nyth_side,
                ui.ctx(),
                "nyth_side",
                NYTH_SIDE_PNG,
            );

            let mut main_card_h = 0.0f32;
            let mut side_card_h = 0.0f32;

            ui.horizontal(|ui| {
                ui.add_space(pad);

                // ── Column 1: Standard layer ────────────────
                ui.vertical(|ui| {
                    ui.set_width(combo_w);
                    main_card_h = crate::theme::card(ui, "Standard | Main buttons", |ui| {
                        self.button_grid(ui, buttons, 0..8, "btn_std_main", 0, true);
                    })
                    .response
                    .rect
                    .height();
                    ui.add_space(6.0);
                    side_card_h = crate::theme::card(ui, "Standard | Side buttons", |ui| {
                        self.button_grid(ui, buttons, 8..20, "btn_std_side", 4, false);
                    })
                    .response
                    .rect
                    .height();
                });

                ui.add_space(gap);

                // ── Column 2: EasyShift layer ───────────────
                ui.vertical(|ui| {
                    ui.set_width(combo_w);
                    crate::theme::card(ui, "EasyShift | Main buttons", |ui| {
                        self.button_grid(ui, buttons, 20..28, "btn_es_main", 0, true);
                    });
                    ui.add_space(6.0);
                    crate::theme::card(ui, "EasyShift | Side buttons", |ui| {
                        self.button_grid(ui, buttons, 28..40, "btn_es_side", 4, false);
                    });
                });

                ui.add_space(gap);

                // ── Column 3: numbered mouse illustrations ──
                // Top mouse: 25% more height than the card beside it
                // (fixed — its numbers are the tab's legend). Side
                // keypad: capped at 0.55× natural size (~470px wide on
                // the user's 160% display), the size that reads best
                // beside the combo cards without dominating them.
                ui.vertical(|ui| {
                    ui.set_width(img_w);
                    Self::mouse_illustration(ui, top_tex.as_ref(), main_card_h * 1.25, 1.0);
                    ui.add_space(6.0);
                    Self::mouse_illustration(ui, side_tex.as_ref(), side_card_h, 0.55);
                });
            });
        }

        // The detail editor + Apply/Revert bar are pinned at the bottom of
        // the pane by the CentralPanel path (see `ui_buttons_actions`),
        // outside this scroll body.
        self.pending_buttons = Some(lent);
    }

    /// Detail editor + Apply/Revert bar for the Buttons tab, shown in a
    /// pinned bottom panel so they stay visible while the strips scroll.
    fn ui_buttons_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut lent) = self.pending_buttons.take() else {
            return;
        };
        let buttons = &mut lent;

        ui.separator();

        // ── Detail editor for selected button ───────
        self.ui_button_detail(ui, buttons);
        self.pending_buttons = Some(lent);

        ui.add_space(8.0);
        self.apply_revert_bar(ui, ctx, false);
    }

    fn button_grid(
        &mut self,
        ui: &mut egui::Ui,
        buttons: &mut ProfileButtons,
        range: std::ops::Range<usize>,
        grid_id: &str,
        group_every: usize,
        numbered: bool,
    ) {
        let range_start = range.start;
        // Long grids (12-key side keypads) are split into groups of
        // `group_every` rows separated by an accent-blue rule, mirroring
        // the 4×3 keypad blocks on the physical mouse.
        let mut groups = Vec::new();
        if group_every == 0 {
            groups.push(range);
        } else {
            let mut start = range.start;
            while start < range.end {
                let end = (start + group_every).min(range.end);
                groups.push(start..end);
                start += group_every;
            }
        }

        let row_h = ui.spacing().interact_size.y;
        let band = crate::theme::CardRowBand::for_card(ui);
        for (gi, group) in groups.into_iter().enumerate() {
            if gi > 0 {
                ui.add_space(5.0);
                crate::theme::accent_rule(ui);
                ui.add_space(5.0);
            }
            // Hand-painted alternating bands: egui's `striped` only
            // paints behind the grid's columns, but the band should
            // reach the card edges (theme::card_row_band).
            egui::Grid::new(format!("{grid_id}_{gi}"))
                .num_columns(2)
                .spacing([8.0, 2.0])
                .striped(false)
                .show(ui, |ui| {
                    for (row_i, i) in group.enumerate() {
                        if row_i % 2 == 0 {
                            band.paint(ui.cursor().min.y, row_h);
                        }
                        let is_selected = self.selected_button == Some(i);
                        let btn = &mut buttons.buttons[i];
                        let name = if i >= NYTH_PHYSICAL_BUTTON_NUM {
                            display::BUTTON_NAMES[i]
                                .strip_prefix("Shift+")
                                .unwrap_or(display::BUTTON_NAMES[i])
                        } else {
                            display::BUTTON_NAMES[i]
                        };

                        // Main-button rows carry the illustration number as
                        // a "N: " prefix so the cards and the numbered mouse
                        // art cross-reference (side grids self-number).
                        let name_text = if numbered {
                            format!("{}: {}", i - range_start + 1, name)
                        } else {
                            name.to_string()
                        };

                        // Button name (clickable to select), pinned width so
                        // the dropdown column lines up across the groups,
                        // left-aligned inside that column.
                        let name_label = if is_selected {
                            egui::RichText::new(name_text).strong()
                        } else {
                            egui::RichText::new(name_text)
                        };
                        let name_response = ui
                            .allocate_ui_with_layout(
                                egui::vec2(96.0, row_h),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(name_label)
                                            .selectable(false)
                                            .sense(egui::Sense::click()),
                                    )
                                },
                            )
                            .inner;
                        if name_response.clicked() {
                            self.selected_button = Some(i);
                            // Load opener text if this is an Open application button.
                            self.opener_edit_buf = self
                                .state
                                .openers
                                .get(self.selected_profile, i as u8)
                                .unwrap_or("")
                                .to_string();
                        }

                        // Type dropdown
                        let current_name = display::button_type_name(btn.button_type);
                        let display_text = match btn.button_type {
                            0x05 => {
                                // Show shortcut summary inline
                                let mods = display::modifier_string(btn.modifier);
                                let key = hid_key_name(btn.key);
                                if btn.key != 0 {
                                    format!("⌨ {mods}+{key}")
                                } else {
                                    "⌨ Shortcut (click to set)".into()
                                }
                            }
                            0x0f => {
                                let cmd = self
                                    .state
                                    .openers
                                    .get(self.selected_profile, i as u8)
                                    .unwrap_or("");
                                if cmd.is_empty() {
                                    "▶ Open app (click to set)".into()
                                } else {
                                    format!("▶ {}", truncate(cmd, 20))
                                }
                            }
                            _ => current_name.to_string(),
                        };

                        let mut changed = false;
                        egui::ComboBox::from_id_salt(format!("btn_{i}"))
                            .selected_text(&display_text)
                            .width(170.0)
                            .show_ui(ui, |ui| {
                                for &(type_val, type_name) in ASSIGNABLE_BUTTON_TYPES {
                                    if ui
                                        .selectable_label(btn.button_type == type_val, type_name)
                                        .clicked()
                                        && btn.button_type != type_val
                                    {
                                        btn.button_type = type_val;
                                        if type_val != 0x05 {
                                            btn.modifier = 0;
                                            btn.key = 0;
                                        }
                                        changed = true;
                                        // Auto-select this button for detail editing.
                                        self.selected_button = Some(i);
                                        self.opener_edit_buf = String::new();
                                    }
                                }
                            });

                        if changed {
                            self.buttons_dirty = true;
                        }
                        ui.end_row();
                    }
                });
        }
    }

    /// Detail editor panel shown below the button grids.
    fn ui_button_detail(&mut self, ui: &mut egui::Ui, buttons: &mut ProfileButtons) {
        let btn_idx = match self.selected_button {
            Some(i) => i,
            // Nothing picked yet: the detail panel stays empty.
            None => return,
        };

        let btn = &mut buttons.buttons[btn_idx];
        let name = display::BUTTON_NAMES[btn_idx];

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("Editing: {name}")).strong());
            ui.label(format!(
                "(type: {})",
                display::button_type_name(btn.button_type)
            ));
        });

        match btn.button_type {
            // ── Shortcut editor ──────────────────────
            0x05 => {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Modifiers:");

                    let mut ctrl = btn.modifier & (1 << 2) != 0;
                    let mut shift = btn.modifier & (1 << 1) != 0;
                    let mut alt = btn.modifier & (1 << 3) != 0;
                    let mut win = btn.modifier & (1 << 4) != 0;

                    let mut mod_changed = false;
                    if ui.checkbox(&mut ctrl, "Ctrl").changed() {
                        mod_changed = true;
                    }
                    if ui.checkbox(&mut shift, "Shift").changed() {
                        mod_changed = true;
                    }
                    if ui.checkbox(&mut alt, "Alt").changed() {
                        mod_changed = true;
                    }
                    if ui.checkbox(&mut win, "Win").changed() {
                        mod_changed = true;
                    }

                    if mod_changed {
                        btn.modifier = 0;
                        if ctrl {
                            btn.modifier |= 1 << 2;
                        }
                        if shift {
                            btn.modifier |= 1 << 1;
                        }
                        if alt {
                            btn.modifier |= 1 << 3;
                        }
                        if win {
                            btn.modifier |= 1 << 4;
                        }
                        self.buttons_dirty = true;
                    }
                });

                ui.horizontal(|ui| {
                    ui.label("Key:");
                    let current_key_name = hid_key_name(btn.key);
                    egui::ComboBox::from_id_salt("shortcut_key")
                        .selected_text(current_key_name)
                        .width(180.0)
                        .show_ui(ui, |ui| {
                            for &(hid_val, hid_name) in HID_KEYS {
                                if ui.selectable_label(btn.key == hid_val, hid_name).clicked()
                                    && btn.key != hid_val
                                {
                                    btn.key = hid_val;
                                    self.buttons_dirty = true;
                                }
                            }
                        });

                    if btn.key != 0 {
                        let summary = format!(
                            "Result: {}+{}",
                            display::modifier_string(btn.modifier),
                            hid_key_name(btn.key)
                        );
                        ui.label(egui::RichText::new(summary).weak());
                    }
                });
            }

            // ── Open application editor ─────────────
            0x0f => {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label("Command:");
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut self.opener_edit_buf)
                            .hint_text("e.g. firefox, /usr/bin/dolphin, flatpak run ...")
                            .desired_width(400.0),
                    );
                    if response.changed() {
                        self.state.openers.set(
                            self.selected_profile,
                            btn_idx as u8,
                            &self.opener_edit_buf,
                        );
                        self.buttons_dirty = true;
                    }
                });
                ui.label(
                    egui::RichText::new(
                        "Enter any command or application path. The daemon (nythd) will launch it when this button is pressed."
                    ).small().weak()
                );
            }

            // ── Other types: no additional config ───
            _ => {
                ui.label(
                    egui::RichText::new("No additional configuration for this button type.").weak(),
                );
            }
        }
    }

    // ─── Shared apply / revert bar ─────────────────────────────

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
        let (apply_clicked, revert_clicked) = crate::theme::centered_pair_enabled(
            ui,
            dirty && !busy,
            label,
            dirty && !busy,
            "Revert",
        );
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

    // ─── Auto-switch panel (vertical stacked layout) ──────────

    fn ui_autoswitch(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("Profile Auto-switch");
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "Automatically switch mouse profiles when you focus different application windows.",
            )
            .weak()
            .italics(),
        );
        ui.add_space(8.0);

        if ui
            .checkbox(
                &mut self.state.autoswitch.enabled,
                "Enable profile auto-switching",
            )
            .changed()
        {
            self.autoswitch_dirty = true;
        }

        ui.add_space(8.0);

        // App-level daemon preference, saved on the spot: it is not a
        // per-profile edit and nothing needs reverting, so it skips
        // the save bar (the status line confirms each change). Off
        // silences the daemon's pop-ups without touching anything
        // else; the daemon reloads settings.json within a second even
        // if the D-Bus nudge fails.
        let mut notifications = self.state.app_settings.notifications;
        if ui
            .checkbox(&mut notifications, "Desktop notifications")
            .changed()
        {
            self.state.app_settings.notifications = notifications;
            match self.state.save_settings() {
                Ok(()) => self.nudge_daemon(DaemonThen::Report {
                    saved: if notifications {
                        "Desktop notifications enabled"
                    } else {
                        "Desktop notifications disabled"
                    },
                }),
                Err(e) => self.set_status(format!("Could not save settings: {e}"), ctx),
            }
        }
        ui.label(
            egui::RichText::new("Pop-ups announcing profile, CPI and sensitivity changes.")
                .small()
                .weak(),
        );

        ui.add_space(8.0);

        if !self.state.autoswitch.enabled {
            ui.add_space(8.0);
            ui.label(egui::RichText::new("Auto-switching is disabled.").weak());
            return;
        }

        ui.add_space(8.0);

        // Capture mode indicator
        if let Some((cap_profile, _)) = self.capturing_for {
            ui.horizontal(|ui| {
                ui.colored_label(
                    egui::Color32::from_rgb(255, 180, 50),
                    format!(
                        "⏳ Click any window to assign it to Mouse Profile {}…",
                        cap_profile + 1
                    ),
                );
                if ui.button("Cancel").clicked() {
                    self.capturing_for = None;
                    DeviceState::cancel_capture();
                    self.set_status("Capture cancelled", ctx);
                }
            });
            ui.add_space(4.0);
        }

        // ── Profile cards, wrapping into width-responsive columns ──
        // One card per profile; the column count is recomputed from the
        // available width every frame, so resizing the window reflows the
        // layout (Swarm crams the profiles into a table; we keep cards).
        let max_apps = roccat_nyth_profile::config::MAX_APPS_PER_PROFILE;
        let min_card_w = 340.0;
        // Wide, even gaps between the cards, across and down.
        let gap = 16.0;
        let avail_w = ui.available_width();
        let num_cols = (((avail_w + gap) / (min_card_w + gap)).floor() as usize)
            .clamp(1, NYTH_PROFILE_NUM as usize);

        egui::ScrollArea::vertical()
            .id_salt("autoswitch_main_scroll")
            .show(ui, |ui| {
                // Row-major flow: 1 2 3 across the top, 4 5 (… 6) below.
                // Each card stretches to fill an equal-width cell of its row.
                let rows = (NYTH_PROFILE_NUM as usize).div_ceil(num_cols);
                for row in 0..rows {
                    // Equal card heights per row: pad each body to the
                    // tallest natural body of the row, measured last frame
                    // (stored in egui's temp memory, re-measured each frame
                    // so cards shrink again when apps are removed).
                    let row_key = ui.scope_id().with(("autoswitch_row_h", row));
                    let want_h: Option<f32> = ui.data(|d| d.get_temp(row_key));
                    let mut row_max: f32 = 0.0;
                    ui.horizontal(|ui| {
                        // Explicit `add_space` gaps keep the cells exactly
                        // `gap` apart without double-counting item spacing.
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let cell_w =
                            (ui.available_width() - (num_cols - 1) as f32 * gap) / num_cols as f32;
                        for col in 0..num_cols {
                            let p = row * num_cols + col;
                            if p >= NYTH_PROFILE_NUM as usize {
                                break;
                            }
                            if col > 0 {
                                ui.add_space(gap);
                            }
                            let profile_idx = p as u8;
                            let is_default =
                                self.state.autoswitch.default_profile == Some(profile_idx);
                            let cap_here =
                                self.capturing_for.map(|(pp, _)| pp) == Some(profile_idx);

                            // The header's "Default" toggle must not borrow
                            // `self` (the body closure already does), so it
                            // parks the desired change for after the card.
                            let mut new_default: Option<Option<u8>> = None;
                            // Same parking pattern for the header's inline
                            // name editor: the closures only see locals.
                            let editing = self.name_editing == Some(profile_idx);
                            let focus_open = editing && self.name_edit_focus;
                            let mut name_buf =
                                self.profile_name_buf[profile_idx as usize].clone();
                            let mut toggle_edit = false;
                            let mut name_changed = false;
                            let mut close_editor = false;
                            let mut focus_done = false;

                            ui.vertical(|ui| {
                                ui.set_width(cell_w);
                                // Fixed "Mouse Profile N" heading plus the
                                // optional custom name: drawn as two lines
                                // in the taller header band.
                                let custom_name = self
                                    .state
                                    .profile_names
                                    .get(profile_idx)
                                    .map(str::to_owned);
                                // Cards lift off the page; the profile the
                                // mouse is on right now is outlined in the
                                // accent colour (it follows the device, so
                                // an auto-switch moves the outline too).
                                let active = profile_idx == self.state.active_profile;
                                let look = crate::theme::CardLook::lifted(active);
                                crate::theme::card_with_header_and_actions(
                                    ui,
                                    &format!("autoswitch_profile_{}", profile_idx + 1),
                                    &look,
                                    &mut |ui| {
                                        // Pencil at the very left of the
                                        // header strip; it toggles the name
                                        // field in the centre band.
                                        if ui
                                            .small_button("✏")
                                            .on_hover_text("Rename this profile")
                                            .clicked()
                                        {
                                            toggle_edit = true;
                                        }
                                    },
                                    &mut |ui| {
                                        // The header band lays out
                                        // top-down: pad the content down
                                        // so the one- or two-line block
                                        // sits on the bar's middle line.
                                        let font_id = ui
                                            .style()
                                            .text_styles
                                            .get(&egui::TextStyle::Body)
                                            .cloned()
                                            .unwrap_or_else(|| {
                                                egui::FontId::proportional(14.0)
                                            });
                                        let lines = 1
                                            + usize::from(!editing && custom_name.is_some());
                                        let block_h = lines as f32
                                            * ui.fonts_mut(|f| f.row_height(&font_id))
                                            + (lines - 1) as f32 * ui.spacing().item_spacing.y;
                                        let pad =
                                            ((ui.max_rect().height() - block_h) * 0.5).max(0.0);
                                        ui.add_space(pad);
                                        if !editing {
                                            // Two lines: "Mouse Profile N"
                                            // with the custom name (when
                                            // set) centred below it. Each
                                            // line ellipsises instead of
                                            // spilling over the header bar.
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(format!(
                                                        "Mouse Profile {}",
                                                        profile_idx + 1
                                                    ))
                                                    .strong(),
                                                )
                                                .halign(egui::Align::Center)
                                                .truncate(),
                                            );
                                            if let Some(name) = &custom_name {
                                                ui.add(
                                                    egui::Label::new(name.as_str())
                                                        .halign(egui::Align::Center)
                                                        .truncate(),
                                                );
                                            }
                                            return;
                                        }
                                        // Inline rename: the field sits in the
                                        // header strip itself. Enter or clicking
                                        // away closes it; the value is committed
                                        // to the PC config (the device has no
                                        // name field) after the card.
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "Mouse Profile {}:",
                                                        profile_idx + 1
                                                    ))
                                                    .strong(),
                                                );
                                                let resp = ui.add(
                                                    egui::TextEdit::singleline(&mut name_buf)
                                                        .hint_text("no name"),
                                                );
                                                if focus_open {
                                                    resp.request_focus();
                                                    focus_done = true;
                                                }
                                                if resp.changed() {
                                                    name_changed = true;
                                                }
                                                let enter =
                                                    ui.input(|i| i.key_pressed(egui::Key::Enter));
                                                if resp.lost_focus() || (enter && resp.has_focus())
                                                {
                                                    resp.surrender_focus();
                                                    close_editor = true;
                                                }
                                            },
                                        );
                                    },
                                    &mut |ui| {
                                        // The Default box: the tick is
                                        // painted with the inactive-widget
                                        // foreground stroke, so raising it
                                        // to the accent blue here (this
                                        // strip only) makes it readable.
                                        ui.visuals_mut().widgets.inactive.fg_stroke.color =
                                            crate::theme::ACCENT;
                                        let mut def = is_default;
                                        if ui
                                            .checkbox(&mut def, "")
                                            .on_hover_text(
                                                "Profile to activate when no listed app is focused",
                                            )
                                            .changed()
                                        {
                                            new_default =
                                                Some(if def { Some(profile_idx) } else { None });
                                        }
                                        ui.label("Default");
                                    },
                                    |ui| {
                                        let body_top = ui.min_rect().top();
                                        let apps = self
                                        .state
                                        .autoswitch
                                        .apps_for_profile(profile_idx)
                                        .to_vec();
                                    let mut to_remove: Option<usize> = None;

                                    let row_h = ui.spacing().interact_size.y;
                                    let band = crate::theme::CardRowBand::for_card(ui);

                                    // A second header strip below the Mouse
                                    // Profile bar: the add button centred in
                                    // it, closed off by a card-wide rule;
                                    // captured slots appear below the rule.
                                    // One compact row instead of a wall of
                                    // empty capture slots.
                                    if apps.len() < max_apps {
                                        ui.add_space(2.0);
                                        // A single widget added straight
                                        // to the centring layout hugs the
                                        // centre line at natural width.
                                        ui.vertical_centered(|ui| {
                                            if cap_here {
                                                ui.label(
                                                    egui::RichText::new(
                                                        "Waiting for you to click a window…",
                                                    )
                                                    .weak()
                                                    .italics(),
                                                );
                                            } else if ui.button("＋ Add application").clicked() {
                                                let slot = self
                                                    .state
                                                    .autoswitch
                                                    .apps_for_profile(profile_idx)
                                                    .len();
                                                self.capturing_for = Some((profile_idx, slot));
                                                DeviceState::start_capture();
                                                self.set_status(
                                                    format!(
                                                        "Click a window to add it to Mouse Profile {}…",
                                                        profile_idx + 1
                                                    ),
                                                    ctx,
                                                );
                                            }
                                        });
                                        ui.add_space(6.0);
                                        band.paint_bar(
                                            ui.cursor().min.y - 3.0,
                                            3.0,
                                            crate::theme::EDGE,
                                        );
                                        ui.add_space(6.0);
                                    }

                                    for (slot, app) in apps.iter().enumerate() {
                                        // Same alternating bands as the
                                        // button grids: light grey on the
                                        // first row, then dark, and so on.
                                        if slot % 2 == 0 {
                                            band.paint(ui.cursor().min.y, row_h);
                                        }
                                        ui.horizontal(|ui| {
                                            let name_w =
                                                (ui.available_width() - 140.0).max(60.0);
                                            ui.add_sized(
                                                [name_w, 20.0],
                                                egui::Label::new(
                                                    egui::RichText::new(app.as_str()).monospace(),
                                                )
                                                .truncate(),
                                            );
                                            if self.capturing_for == Some((profile_idx, slot)) {
                                                ui.label(
                                                    egui::RichText::new("Waiting…")
                                                        .weak()
                                                        .italics(),
                                                );
                                            } else if ui
                                                .button("Capture")
                                                .on_hover_text(
                                                    "Assign a newly focused window to this slot",
                                                )
                                                .clicked()
                                            {
                                                self.capturing_for = Some((profile_idx, slot));
                                                DeviceState::start_capture();
                                                self.set_status(
                                                    format!(
                                                        "Click a window to replace slot {} in MP {}…",
                                                        slot + 1,
                                                        profile_idx + 1
                                                    ),
                                                    ctx,
                                                );
                                            }
                                            if ui.button("✕").on_hover_text("Remove").clicked() {
                                                to_remove = Some(slot);
                                            }
                                        });
                                    }

                                    if let Some(slot) = to_remove {
                                        self.state
                                            .autoswitch
                                            .apps_for_profile_mut(profile_idx)
                                            .remove(slot);
                                        self.autoswitch_dirty = true;
                                    }
                                    let natural = ui.min_rect().bottom() - body_top;
                                    row_max = row_max.max(natural);
                                    if let Some(want) = want_h
                                        && want > natural
                                    {
                                        // add_space adds one item gap too.
                                        let gap_y = ui.spacing().item_spacing.y;
                                        ui.add_space((want - natural - gap_y).max(0.0));
                                    }
                                },
                                );
                            });

                            if let Some(nd) = new_default {
                                self.state.autoswitch.default_profile = nd;
                                self.autoswitch_dirty = true;
                            }

                            // Apply the parked name-editor results now that
                            // `self` is free again.
                            if toggle_edit {
                                self.name_editing = if editing { None } else { Some(profile_idx) };
                                self.name_edit_focus = !editing;
                            }
                            if focus_done {
                                self.name_edit_focus = false;
                            }
                            if close_editor && !toggle_edit {
                                self.name_editing = None;
                            }
                            if name_changed {
                                let i = profile_idx as usize;
                                self.profile_name_buf[i] = name_buf
                                    .chars()
                                    .take(roccat_nyth_profile::config::MAX_PROFILE_NAME_LEN)
                                    .collect();
                                self.state
                                    .profile_names
                                    .set(profile_idx, &self.profile_name_buf[i]);
                                if let Err(e) = self.state.save_profile_names() {
                                    self.set_status(
                                        format!("Could not save profile name: {e}"),
                                        ctx,
                                    );
                                }
                            }
                        }
                    });
                    if want_h.is_none_or(|w| (w - row_max).abs() > 0.5) {
                        ui.data_mut(|d| d.insert_temp(row_key, row_max));
                        ui.ctx().request_repaint();
                    }
                    if row + 1 < rows {
                        ui.add_space(gap);
                    }
                }
            });
    }

    fn ui_autoswitch_save_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Buttons hug the centre line of the pinned bottom strip (theme
        // half-strip trick); the unsaved-changes note sits centred above.
        if self.autoswitch_dirty {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("● Unsaved changes").weak().italics());
            });
        }
        let (save_clicked, revert_clicked) = crate::theme::centered_pair_enabled(
            ui,
            self.autoswitch_dirty,
            "Save auto-switch settings",
            self.autoswitch_dirty,
            "Revert",
        );
        if save_clicked {
            match self.state.save_autoswitch() {
                Ok(()) => {
                    self.autoswitch_dirty = false;
                    // Tell the daemon to reload config. If the nudge
                    // fails the daemon still picks the file up via its
                    // mtime watch, but say so instead of staying quiet.
                    self.nudge_daemon(DaemonThen::Report {
                        saved: "Auto-switch settings saved",
                    });
                }
                Err(e) => self.set_status(format!("Error saving: {}", e), ctx),
            }
        }
        if revert_clicked {
            self.state.autoswitch = roccat_nyth_profile::config::AutoSwitchConfig::load();
            self.autoswitch_dirty = false;
            self.set_status("Auto-switch settings reverted", ctx);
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
mod daemon_tests;
#[cfg(test)]
mod preview;
