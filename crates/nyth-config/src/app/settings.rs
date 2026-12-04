//! The Settings tab: DPI switcher and sensitivity.

use super::*;

impl NythConfigApp {
    pub(super) fn ui_settings(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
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
}
