//! The Buttons tab: the button grids, the mouse illustrations and the
//! per-button detail editor.

use super::*;

/// Flat-vector Nyth illustrations with the button numbering baked in, used
/// on the Buttons tab. Rendered in-repo (not Roccat artwork; see ROADMAP).
const NYTH_TOP_PNG: &[u8] = include_bytes!("../../../../assets/images/nyth_top.png");
const NYTH_SIDE_PNG: &[u8] = include_bytes!("../../../../assets/images/nyth_side.png");

impl NythConfigApp {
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
        let size = tex.resolution_vec2();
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

    // ─── Buttons panel (v0.7.1: 4-quadrant layout) ──────────

    pub(super) fn ui_buttons(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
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
    pub(super) fn ui_buttons_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(mut lent) = self.pending_buttons.take() else {
            return;
        };
        let buttons = &mut lent;

        // The pinned panel draws its own top line; a separator here
        // would double it.
        ui.add_space(4.0);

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
                        band.paint_row(row_i, ui.cursor().min.y, row_h);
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
                            for k in roccat_nyth_hid::keys::KEYS {
                                if ui.selectable_label(btn.key == k.id, k.label).clicked()
                                    && btn.key != k.id
                                {
                                    btn.key = k.id;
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
}
