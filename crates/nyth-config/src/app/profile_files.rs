//! Saving a profile to a file and loading one back (Advanced tab).
//!
//! The same `newnyth-profile` files as `nythctl export` / `import`. The
//! desktop's own file dialogue (through the XDG portal) runs on a helper
//! thread, so the window keeps drawing while it is open. An import is
//! never written straight away: a dialogue lists every change (or every
//! problem in the file) and writes only when the user confirms, through
//! the same path as Apply.

use std::path::PathBuf;
use std::sync::mpsc;

use roccat_nyth_profile::profile_file::{self, Buttons, DeviceProfile, ProfileFile, Settings};

use super::*;

/// Larger than any profile file could be; anything bigger is refused
/// before it is parsed.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// What the file dialogue thread hands back.
pub(super) enum FilePick {
    Cancelled,
    Exported(Result<PathBuf, String>),
    Opened(Result<(PathBuf, String), String>),
}

/// An import waiting for the user's answer.
pub(super) struct ImportPrompt {
    /// Profile slot (0-4) the file would be written to.
    index: u8,
    /// File name, for the dialogue and the status line.
    file: String,
    plan: ImportPlan,
}

/// What importing a file would do.
#[derive(Debug)]
pub(super) enum ImportPlan {
    /// The file cannot be used; nothing would be written.
    Problems(Vec<String>),
    /// The slot already holds exactly this.
    NoChanges,
    /// Write `profile`; `changes` lists the differences in plain words.
    Write {
        profile: Box<DeviceProfile>,
        changes: Vec<String>,
    },
}

impl NythConfigApp {
    /// What slot `index` holds, as a file: the values last read from or
    /// written to the mouse (not unsaved edits), its commands, name and
    /// auto-switch applications.
    pub(super) fn profile_as_file(&self, index: u8) -> Option<ProfileFile> {
        let p = self.state.profiles.get(index as usize)?.as_ref()?;
        Some(
            ProfileFile::new(
                self.state.profile_names.get(index).map(str::to_string),
                Settings::from_device(&p.settings),
                Buttons::from_device(&p.buttons, |button| {
                    self.state
                        .openers
                        .get(index, button as u8)
                        .map(str::to_string)
                }),
            )
            .with_auto_switch(self.state.autoswitch.apps_for_profile(index)),
        )
    }

    /// Check `text` as a profile file for slot `index` and list what
    /// writing it would change.
    pub(super) fn plan_import(&self, index: u8, text: &str) -> ImportPlan {
        let doc = match ProfileFile::from_json(text) {
            Ok(doc) => doc,
            Err(e) => return ImportPlan::Problems(vec![e]),
        };
        let profile = match doc.to_device() {
            Ok(p) => p,
            Err(problems) => return ImportPlan::Problems(problems),
        };
        let Some(current) = self.profile_as_file(index) else {
            return ImportPlan::Problems(vec![format!(
                "Profile {} could not be read from the mouse; press Refresh and try again.",
                index + 1
            )]);
        };
        let mut changes: Vec<String> =
            profile_file::change_list(&current, &profile.to_file(&current))
                .iter()
                .map(describe_change)
                .collect();
        if let Some(apps) = &profile.auto_switch_apps {
            changes.extend(
                profile_file::auto_switch_moves(&self.state.autoswitch, index, apps)
                    .into_iter()
                    .map(|(app, from)| {
                        format!("Auto-switch: {app} moves here from profile {}", from + 1)
                    }),
            );
        }
        if changes.is_empty() {
            ImportPlan::NoChanges
        } else {
            ImportPlan::Write {
                profile: Box::new(profile),
                changes,
            }
        }
    }

    /// Run a file dialogue on a helper thread; `poll_file_dialog` picks
    /// up the result.
    fn spawn_file_dialog(
        &mut self,
        ctx: &egui::Context,
        task: impl FnOnce() -> FilePick + Send + 'static,
    ) {
        let (tx, rx) = mpsc::channel();
        let wake = ctx.clone();
        let started = std::thread::Builder::new()
            .name("newnyth-file-dialog".into())
            .spawn(move || {
                let _ = tx.send(task());
                wake.request_repaint();
            });
        match started {
            Ok(_) => self.file_dialog = Some(rx),
            Err(e) => self.set_status(format!("Could not open the file dialogue: {e}"), ctx),
        }
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let index = self.selected_profile;
        let Some(doc) = self.profile_as_file(index) else {
            return;
        };
        let text = doc.to_json();
        let suggested = suggested_file_name(index, doc.name.as_deref());
        self.spawn_file_dialog(ctx, move || {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Export profile")
                .set_file_name(suggested)
                .add_filter("NewNyth profile", &["json"])
                .save_file()
            else {
                return FilePick::Cancelled;
            };
            FilePick::Exported(
                std::fs::write(&path, text)
                    .map(|()| path.clone())
                    .map_err(|e| format!("{}: {e}", path.display())),
            )
        });
    }

    fn start_import(&mut self, ctx: &egui::Context) {
        self.spawn_file_dialog(ctx, || {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Import profile")
                .add_filter("NewNyth profile", &["json"])
                .add_filter("All files", &["*"])
                .pick_file()
            else {
                return FilePick::Cancelled;
            };
            FilePick::Opened(read_profile_text(&path).map(|text| (path, text)))
        });
    }

    /// Collect the file dialogue's result (top of every frame).
    pub(super) fn poll_file_dialog(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.file_dialog else {
            return;
        };
        let pick = match rx.try_recv() {
            Ok(pick) => pick,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => FilePick::Cancelled,
        };
        self.file_dialog = None;
        match pick {
            FilePick::Cancelled => {}
            FilePick::Exported(Ok(path)) => self.set_status(
                format!(
                    "Profile {} saved to {}",
                    self.selected_profile + 1,
                    path.display()
                ),
                ctx,
            ),
            FilePick::Exported(Err(e)) => self.set_status(format!("Could not save: {e}"), ctx),
            FilePick::Opened(Err(e)) => self.set_status(format!("Could not open: {e}"), ctx),
            FilePick::Opened(Ok((path, text))) => {
                let index = self.selected_profile;
                self.import_prompt = Some(ImportPrompt {
                    index,
                    file: path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    ),
                    plan: self.plan_import(index, &text),
                });
            }
        }
    }

    /// Write a confirmed import through the Apply path: the file's values
    /// become the profile's edits and are sent like an Apply, so the
    /// cache, the open-application commands and the active-profile
    /// re-select all behave as for any other edit.
    pub(super) fn apply_import(&mut self, index: u8, file: &str, profile: &DeviceProfile) {
        self.pending_settings = Some(profile.settings);
        self.pending_buttons = Some(profile.buttons);
        self.settings_dirty = true;
        self.buttons_dirty = true;
        let names_before = self.state.profile_names.get(index).map(str::to_string);
        let mut pc_changed = false;
        roccat_nyth_profile::profile_file::apply_pc_side(
            &mut self.state.openers,
            &mut self.state.profile_names,
            index,
            &profile.commands,
            profile.name.as_deref(),
        );
        if self.state.profile_names.get(index).map(str::to_string) != names_before {
            self.profile_name_buf[index as usize] = self
                .state
                .profile_names
                .get(index)
                .unwrap_or_default()
                .to_string();
            if let Err(e) = self.state.save_profile_names() {
                log::warn!("Could not save profile names: {e}");
            }
            pc_changed = true;
        }
        if let Some(apps) = &profile.auto_switch_apps
            && profile_file::apply_auto_switch(&mut self.state.autoswitch, index, apps)
        {
            // Unsaved Auto-switch tab edits stay unsaved (and on screen,
            // with the file's list applied): only the saved copy gets the
            // file's list now.
            let saved = if self.autoswitch_dirty {
                let mut on_disk = roccat_nyth_profile::config::AutoSwitchConfig::load();
                profile_file::apply_auto_switch(&mut on_disk, index, apps);
                on_disk.save()
            } else {
                self.state.save_autoswitch()
            };
            if let Err(e) = saved {
                log::warn!("Could not save the auto-switch list: {e}");
            }
            pc_changed = true;
        }
        if pc_changed {
            self.nudge_daemon(DaemonThen::Quiet);
        }
        self.import_note = Some((index, format!("Profile {} imported from {file}", index + 1)));
        self.submit_settings(None);
        self.submit_buttons(None);
    }

    /// The "Profile file" card at the foot of the Advanced tab.
    pub(super) fn card_profile_file(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let number = self.selected_profile + 1;
        let readable = self.profile_as_file(self.selected_profile).is_some();
        let idle = !self.busy() && self.file_dialog.is_none() && readable;
        crate::theme::card(ui, "Profile file", |ui| {
            ui.vertical_centered(|ui| {
                ui.label(format!(
                    "Save profile {number} (settings, buttons, name and auto-switch \
                     applications) to a file, or load a saved profile into it."
                ));
                ui.add_space(6.0);
                let (export, import) = crate::theme::centered_pair_enabled(
                    ui,
                    idle,
                    &format!("Export profile {number}…"),
                    idle,
                    &format!("Import into profile {number}…"),
                );
                if export {
                    self.start_export(&ctx);
                }
                if import {
                    self.start_import(&ctx);
                }
                if self.settings_dirty || self.buttons_dirty || self.autoswitch_dirty {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Export saves the profile as last applied: \
                             apply or save unsaved changes first to include them.",
                        )
                        .weak(),
                    );
                }
            });
        });
    }

    /// The import confirmation dialogue.
    pub(super) fn ui_import_prompt(&mut self, ctx: &egui::Context) {
        let Some(prompt) = &self.import_prompt else {
            return;
        };
        // The edits it would replace belong to the profile on screen; if
        // that changed underneath the dialogue, drop it rather than write
        // to the wrong slot.
        if prompt.index != self.selected_profile {
            self.import_prompt = None;
            self.set_status("Import cancelled: another profile was selected", ctx);
            return;
        }
        let number = prompt.index + 1;
        let dirty = self.settings_dirty || self.buttons_dirty;
        let mut confirmed = false;
        let mut close = false;
        let mut open = true;
        egui::Window::new("Import profile")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(520.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(&prompt.file).strong());
                    ui.add_space(6.0);
                    let list = |ui: &mut egui::Ui, lines: &[String]| {
                        egui::ScrollArea::vertical()
                            .max_height(260.0)
                            .show(ui, |ui| {
                                for l in lines {
                                    ui.label(l.as_str());
                                }
                            });
                    };
                    match &prompt.plan {
                        ImportPlan::Problems(problems) => {
                            ui.label(format!(
                                "This file cannot be imported. Profile {number} was not changed."
                            ));
                            ui.add_space(4.0);
                            list(ui, problems);
                            ui.add_space(10.0);
                            close = ui.button("Close").clicked();
                        }
                        ImportPlan::NoChanges => {
                            ui.label(format!("Profile {number} already matches this file."));
                            ui.add_space(10.0);
                            close = ui.button("Close").clicked();
                        }
                        ImportPlan::Write { changes, .. } => {
                            ui.label(format!(
                                "Importing this file makes these changes to profile {number}:"
                            ));
                            ui.add_space(4.0);
                            list(ui, changes);
                            if dirty {
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new(
                                        "Unsaved changes to this profile will be replaced.",
                                    )
                                    .strong(),
                                );
                            }
                            ui.add_space(10.0);
                            let (import, cancel) = crate::theme::centered_pair_enabled(
                                ui,
                                !self.busy(),
                                "Import",
                                true,
                                "Cancel",
                            );
                            confirmed = import;
                            close = cancel;
                        }
                    }
                });
            });
        if !open {
            close = true;
        }
        if confirmed
            && let Some(ImportPrompt {
                index,
                file,
                plan: ImportPlan::Write { profile, .. },
            }) = self.import_prompt.take()
        {
            self.apply_import(index, &file, &profile);
        } else if close {
            self.import_prompt = None;
        }
    }
}

/// One change in the words the GUI uses: `CPI level 1: 800 → 1200`,
/// `Side 1: Disabled → Shortcut`, `Polling rate: 500 Hz → 1000 Hz`.
pub(super) fn describe_change(change: &profile_file::Change) -> String {
    let parts: Vec<&str> = change.path.split('.').collect();
    let field = field_label(&parts).unwrap_or_else(|| change.path.clone());
    let value = |v: &Option<String>| value_label(parts.last().copied().unwrap_or(""), v);
    format!("{field}: {} → {}", value(&change.old), value(&change.new))
}

/// `levels[3]` → (`levels`, Some(3)).
fn indexed(part: &str) -> (&str, Option<usize>) {
    match part.split_once('[') {
        Some((name, rest)) => (name, rest.trim_end_matches(']').parse().ok()),
        None => (part, None),
    }
}

fn field_label(parts: &[&str]) -> Option<String> {
    let label = match parts {
        ["name"] => "Profile name".to_string(),
        ["auto_switch_apps"] => "Auto-switch applications".to_string(),
        ["settings", "cpi", level, field] => {
            let (_, n) = indexed(level);
            let n = n?;
            match *field {
                "value" => format!("CPI level {n}"),
                "enabled" => format!("CPI level {n} in the CPI cycle"),
                _ => return None,
            }
        }
        ["settings", "cpi", "active_level"] => "CPI level in use".into(),
        ["settings", "sensitivity", "x"] => "Sensitivity (X)".into(),
        ["settings", "sensitivity", "y"] => "Sensitivity (Y)".into(),
        ["settings", "sensitivity", "separate_axes"] => "Separate X and Y sensitivity".into(),
        ["settings", "polling_rate"] => "Polling rate".into(),
        ["settings", "lighting", "effect"] => "Light effect".into(),
        ["settings", "lighting", "effect_speed"] => "Effect speed".into(),
        ["settings", "lighting", "colour_effect"] => "Colour effect".into(),
        ["settings", "lighting", zone, field] => {
            let zone = match *zone {
                "logo" => "Logo",
                "bottom" => "Bottom",
                _ => return None,
            };
            match *field {
                "on" => format!("{zone} light"),
                "custom_colour" => format!("{zone} custom colour"),
                "colour" => format!("{zone} colour"),
                "palette_index" => format!("{zone} palette colour"),
                _ => return None,
            }
        }
        ["buttons", layer, button, field] => {
            let pos = profile_file::BUTTON_NAMES
                .iter()
                .position(|b| b == button)?;
            let name = display::BUTTON_NAMES[pos];
            let name = match *layer {
                "standard" => name.to_string(),
                "easyshift" => format!("EasyShift + {name}"),
                _ => return None,
            };
            match indexed(field) {
                ("action", None) => name,
                ("shortcut", None) => format!("{name} shortcut"),
                ("command", None) => format!("{name} command"),
                ("data", Some(n)) => format!("{name} extra data {n}"),
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(label)
}

/// A value as the GUI shows it, from its JSON text; `field` is the last
/// part of its path.
fn value_label(field: &str, value: &Option<String>) -> String {
    let Some(text) = value else {
        return "(none)".into();
    };
    let json: serde_json::Value = serde_json::from_str(text).unwrap_or(serde_json::Value::Null);
    match json {
        serde_json::Value::Bool(b) => if b { "Yes" } else { "No" }.into(),
        serde_json::Value::Array(items) if items.is_empty() => "(none)".into(),
        serde_json::Value::Array(items) => items
            .iter()
            .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_string))
            .collect::<Vec<_>>()
            .join(", "),
        serde_json::Value::String(s) => match field {
            "action" => profile_file::ACTIONS
                .iter()
                .find(|(_, n)| *n == s)
                .map_or(s.clone(), |(v, _)| {
                    display::button_type_name(*v).to_string()
                }),
            "polling_rate" => s
                .strip_suffix("hz")
                .map_or(s.clone(), |hz| format!("{hz} Hz")),
            "shortcut" => match profile_file::parse_shortcut(&s) {
                Ok((0, key)) => roccat_nyth_hid::keys::label(key).to_string(),
                Ok((m, key)) => format!(
                    "{}+{}",
                    display::modifier_string(m),
                    roccat_nyth_hid::keys::label(key)
                ),
                Err(_) => s,
            },
            "effect" | "colour_effect" => {
                let words = s.replace('_', " ");
                let mut chars = words.chars();
                chars
                    .next()
                    .map_or(String::new(), |c| c.to_uppercase().chain(chars).collect())
            }
            _ => s,
        },
        other => other.to_string(),
    }
}

/// `nyth-profile-2-gaming.json`: the slot number, plus the name when the
/// profile has one, in characters safe for any file system.
fn suggested_file_name(index: u8, name: Option<&str>) -> String {
    let slug: String = name
        .unwrap_or_default()
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if slug.is_empty() {
        format!("nyth-profile-{}.json", index + 1)
    } else {
        format!("nyth-profile-{}-{slug}.json", index + 1)
    }
}

/// Read a chosen file, refusing anything too large to be a profile.
fn read_profile_text(path: &std::path::Path) -> Result<String, String> {
    let shown = path.display();
    let size = std::fs::metadata(path)
        .map_err(|e| format!("{shown}: {e}"))?
        .len();
    if size > MAX_FILE_BYTES {
        return Err(format!("{shown} is too large to be a profile file"));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))
}

#[cfg(test)]
mod tests;
