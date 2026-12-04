//! The Advanced tab: separate-axis sensitivity, polling rate, tracking
//! control unit and lift-off distance, the Config Backup card (see
//! `config_backup`), plus the lift-off keep-or-revert dialogue.

use super::*;

impl NythConfigApp {
    // ─── Advanced panel (Swarm's third tab) ──────────────────────────

    pub(super) fn ui_advanced(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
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

        ui.add_space(12.0);
        self.card_config_backup(ui);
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
                                    // opens the keep-or-revert dialogue.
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
    pub(super) fn dcu_label(d: DistanceControl) -> &'static str {
        match d {
            DistanceControl::Off => "Off (default)",
            DistanceControl::Normal => "Normal",
            DistanceControl::Low => "Low",
            DistanceControl::ExtraLow => "Extra Low",
        }
    }

    // ─── DCU keep-or-revert dialogue ────────────────────────────────────

    /// Pump and draw the "Keep settings?" dialogue for a lift-off
    /// distance change, mirroring the original 20 s timeout dialogue:
    /// Revert, closing the window, or simply not answering all restore
    /// the previous setting.
    pub(super) fn ui_dcu_keep(&mut self, ctx: &egui::Context) {
        let Some(keep) = &self.dcu_keep else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(250));
        let applied = keep.applied;
        let previous = keep.previous;
        let left = countdown_left(keep.started, KEEP_TIMEOUT);

        // Running out of time answers the dialogue with "Revert".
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
}
