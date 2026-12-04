//! The tracking control unit (TCU) surface-calibration wizard.

use super::*;

impl NythConfigApp {
    // ─── TCU surface-calibration wizard ─────────────────────────────

    pub(super) fn tcu_show_done(&mut self, message: impl Into<String>) {
        self.tcu_wizard = Some(TcuWizard {
            stage: TcuWizardStage::Done {
                message: message.into(),
            },
        });
    }

    /// Hand a handshake step to the device thread; the wizard shows
    /// `label` and no buttons until the outcome moves it on.
    pub(super) fn tcu_send(&mut self, op: TcuOp, label: &'static str, then: Then) {
        self.tcu_wizard = Some(TcuWizard {
            stage: TcuWizardStage::Working { op, label },
        });
        self.submit(Job::Tcu(op), then);
    }

    /// "Start" on the intro page: arm the daemon watch, then open the
    /// handshake. The daemon owns the event endpoints, so without it
    /// the completion event could never reach the wizard.
    /// The check runs on the daemon thread; `on_daemon_reply` continues.
    pub(super) fn tcu_start_test(&mut self) {
        self.tcu_wizard = Some(TcuWizard {
            stage: TcuWizardStage::Checking,
        });
        self.daemon.submit(Call::IsRunning, DaemonThen::TcuStart);
    }

    /// The keep dialogue was answered with "Keep": commit the new data.
    fn tcu_accept(&mut self) {
        self.tcu_send(
            TcuOp::Accept,
            "Activating the calibration…",
            Then::TcuAccepted,
        );
    }

    /// Discard the calibration (Discard button, mid-test Cancel, or an
    /// unanswered keep dialogue).
    fn tcu_discard(&mut self, why: &'static str) {
        self.tcu_send(
            TcuOp::Cancel,
            "Discarding the calibration…",
            Then::TcuDiscarded { why },
        );
    }

    /// Window X: cancel whatever handshake is pending, then close. This
    /// is the teardown the C original forgets when its calibration dialogue is
    /// closed mid-calibration. A step already on its way settles the
    /// handshake itself, except Start, which still needs the cancel
    /// (queued behind it, so it reaches the mouse second).
    pub(super) fn tcu_abandon(&mut self) {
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
    pub(super) fn on_tcu_outcome(
        &mut self,
        then: Then,
        result: Result<(), String>,
        ctx: &egui::Context,
    ) {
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
    pub(super) fn ui_tcu_wizard(&mut self, ctx: &egui::Context) {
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
                        // colour), matching the dialogues' question lines.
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
}
