//! The Auto-switch tab: the per-profile application cards, profile
//! names and the daemon preferences.

use super::*;

impl NythConfigApp {
    // ─── Auto-switch panel (vertical stacked layout) ──────────

    pub(super) fn ui_autoswitch(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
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
                                        // The title line uses the larger
                                        // section style, the name line body text.
                                        let title_font = ui
                                            .style()
                                            .text_styles
                                            .get(&crate::theme::section_style())
                                            .cloned()
                                            .unwrap_or_else(|| font_id.clone());
                                        let title_h =
                                            ui.fonts_mut(|f| f.row_height(&title_font));
                                        let body_h = ui.fonts_mut(|f| f.row_height(&font_id));
                                        let block_h = title_h
                                            + (lines - 1) as f32
                                                * (body_h + ui.spacing().item_spacing.y);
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
                                                    crate::theme::section_title(format!(
                                                        "Mouse Profile {}",
                                                        profile_idx + 1
                                                    )),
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
                                                ui.label(crate::theme::section_title(
                                                    format!("Mouse Profile {}:", profile_idx + 1),
                                                ));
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
                                        // button grids: dark on the first
                                        // row, then light, and so on.
                                        band.paint_row(slot, ui.cursor().min.y, row_h);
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

    /// Save the auto-switch settings and tell the daemon (Save button and
    /// Auto-apply).
    pub(super) fn save_autoswitch_now(&mut self, ctx: &egui::Context) {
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

    pub(super) fn ui_autoswitch_save_bar(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        // Buttons hug the centre line of the pinned bottom strip (theme
        // half-strip trick); the unsaved-changes note sits centred above.
        if self.autoswitch_dirty {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("● Unsaved changes").weak().italics());
            });
        }
        let (save_clicked, revert_clicked) =
            self.action_bar(ui, self.autoswitch_dirty, "Save auto-switch settings");
        if save_clicked {
            self.save_autoswitch_now(ctx);
        }
        if revert_clicked {
            self.state.autoswitch = roccat_nyth_profile::config::AutoSwitchConfig::load();
            self.autoswitch_dirty = false;
            self.set_status("Auto-switch settings reverted", ctx);
        }
    }
}
