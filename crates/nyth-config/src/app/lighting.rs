//! The Lighting tab: colours and effects.

use super::*;

impl NythConfigApp {
    // ─── Lighting panel ──────────────────────────────────────

    pub(super) fn ui_lighting(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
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
}
