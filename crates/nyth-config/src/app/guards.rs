//! Unsaved-edit guards: the dialogues shown before a profile switch or a
//! window close would drop pending edits.

use super::*;

impl NythConfigApp {
    // ─── Unsaved-edit guard dialogues ───────────────────────────────────

    /// Guard dialogue for the profile bar: switching profiles reloads the
    /// editor from the cached profile data and would silently drop unsaved
    /// settings or button edits.
    pub(super) fn ui_switch_confirm(&mut self, ctx: &egui::Context) {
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
            // they all succeed. On a failed write the dialogue stays open on
            // the current profile and the status bar shows the error.
            self.save_step(After::Switch(target), ctx);
        } else if discard_and_switch {
            self.perform_profile_switch(target);
        }
    }

    /// Answer to the switch guard: move the editor to `target` and apply
    /// the same Auto-apply follow-through the plain profile-bar click does
    /// (that check runs in the click's own frame, which the dialogue answer
    /// comes after). Without this the device would keep the old profile
    /// while the GUI shows the new one.
    pub(super) fn perform_profile_switch(&mut self, target: u8) {
        self.selected_profile = target;
        self.load_pending_from_profile();
        self.switch_prompt = None;
        if self.auto_apply_profile && self.selected_profile != self.state.active_profile {
            self.activate_profile_on_device(target);
        }
    }

    /// Guard dialogue for a window close intercepted in `ui`: saving quits
    /// only after every pending edit reaches the device or a config file,
    /// discarding quits at once, and closing the dialogue keeps editing.
    pub(super) fn ui_close_confirm(&mut self, ctx: &egui::Context) {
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
}
