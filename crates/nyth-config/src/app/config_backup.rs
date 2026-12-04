//! The Config Backup card (Advanced tab): the whole NewNyth setup saved
//! to one file and restored from it.
//!
//! A backup holds all five mouse profiles with their names, launch
//! commands and auto-switch applications, plus the auto-switch and
//! notification settings (`roccat_nyth_profile::config_backup`). The
//! desktop's own file dialogue (through the XDG portal) runs on a helper
//! thread, so the window keeps drawing while it is open. A restore is
//! never written straight away: a dialogue lists every change (or every
//! problem in the file) and writes only when the user confirms.

use std::path::PathBuf;
use std::sync::mpsc;

use roccat_nyth_profile::config_backup::{self, ConfigBackup, Restore};
use roccat_nyth_profile::profile_file::{self, Buttons, ProfileFile, Settings};

use super::*;

/// Larger than any backup could be; anything bigger is refused before
/// it is parsed.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// What the file dialogue thread hands back.
pub(super) enum FilePick {
    Cancelled,
    Exported(Result<PathBuf, String>),
    Opened(Result<(PathBuf, String), String>),
}

/// A restore waiting for the user's answer.
pub(super) struct ImportPrompt {
    /// File name, for the dialogue and the status line.
    file: String,
    plan: ImportPlan,
}

/// What importing a backup would do.
#[derive(Debug)]
pub(super) enum ImportPlan {
    /// The file cannot be used; nothing would be written.
    Problems(Vec<String>),
    /// The setup already matches the backup.
    NoChanges,
    /// Put `restore` back; `changes` lists the differences in plain words.
    Write {
        restore: Box<Restore>,
        changes: Vec<String>,
    },
}

impl NythConfigApp {
    /// The current setup as a backup: each profile as last read from or
    /// written to the mouse (not unsaved edits), and the PC-side config.
    /// `None` until all five profiles have been read.
    pub(super) fn current_backup(&self) -> Option<ConfigBackup> {
        if !self.state.connected {
            return None;
        }
        let profiles = (0..NYTH_PROFILE_NUM)
            .map(|index| {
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
            })
            .collect::<Option<Vec<_>>>()?;
        Some(ConfigBackup::new(
            Some(format!(
                "NewNyth {}",
                roccat_nyth_profile::version_with_commit()
            )),
            profiles,
            &self.state.autoswitch,
            &self.state.app_settings,
        ))
    }

    /// Check `text` as a backup and list what restoring it would change.
    pub(super) fn plan_import(&self, text: &str) -> ImportPlan {
        let backup = match ConfigBackup::from_json(text) {
            Ok(b) => b,
            Err(e) => return ImportPlan::Problems(vec![e]),
        };
        let restore = match backup.to_restore() {
            Ok(r) => r,
            Err(problems) => {
                return ImportPlan::Problems(
                    problems.iter().map(|p| describe_problem(p)).collect(),
                );
            }
        };
        let Some(mut current) = self.current_backup() else {
            return ImportPlan::Problems(vec![
                "The mouse's profiles could not all be read; press Refresh and try again.".into(),
            ]);
        };
        current.created_with = None;
        let changes: Vec<String> = profile_file::change_list(&current, &restore.to_backup())
            .iter()
            .map(describe_change)
            .collect();
        if changes.is_empty() {
            ImportPlan::NoChanges
        } else {
            ImportPlan::Write {
                restore: Box::new(restore),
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
        let Some(backup) = self.current_backup() else {
            return;
        };
        let text = backup.to_json();
        let suggested = config_backup::file_name(
            &jiff::ZonedDateTime::now().date().to_string(),
            &roccat_nyth_profile::version_with_commit(),
        );
        self.spawn_file_dialog(ctx, move || {
            let Some(path) = rfd::FileDialog::new()
                .set_title("Export config")
                .set_file_name(suggested)
                .add_filter("NewNyth config backup", &["json"])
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
                .set_title("Import config")
                .add_filter("NewNyth config backup", &["json"])
                .add_filter("All files", &["*"])
                .pick_file()
            else {
                return FilePick::Cancelled;
            };
            FilePick::Opened(read_backup_text(&path).map(|text| (path, text)))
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
            FilePick::Exported(Ok(path)) => {
                self.set_status(format!("Config saved to {}", path.display()), ctx)
            }
            FilePick::Exported(Err(e)) => self.set_status(format!("Could not save: {e}"), ctx),
            FilePick::Opened(Err(e)) => self.set_status(format!("Could not open: {e}"), ctx),
            FilePick::Opened(Ok((path, text))) => {
                self.import_prompt = Some(ImportPrompt {
                    file: path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned(),
                    ),
                    plan: self.plan_import(&text),
                });
            }
        }
    }

    /// Put a confirmed backup back. The PC-side files are saved first
    /// (the daemon is told to reload them), then one device job writes
    /// all five profiles and reads everything back; its outcome rebuilds
    /// the window from the mouse and the saved files, so unsaved edits
    /// are dropped.
    pub(super) fn apply_import(&mut self, file: &str, restore: &Restore) {
        let mut openers = self.state.openers.clone();
        let mut names = self.state.profile_names.clone();
        // Saved copies only: unsaved Auto-switch tab edits are dropped
        // with the rest when the outcome rebuilds the window.
        let mut autoswitch = roccat_nyth_profile::config::AutoSwitchConfig::load();
        let mut app_settings = self.state.app_settings.clone();
        restore.apply_pc_side(&mut openers, &mut names, &mut autoswitch, &mut app_settings);
        for (what, saved) in [
            ("launch commands", openers.save()),
            ("profile names", names.save()),
            ("auto-switch settings", autoswitch.save()),
            ("settings", app_settings.save()),
        ] {
            if let Err(e) = saved {
                log::warn!("Could not save the {what}: {e}");
            }
        }
        self.nudge_daemon(DaemonThen::Quiet);
        self.settings_dirty = false;
        self.buttons_dirty = false;
        self.autoswitch_dirty = false;
        self.submit(
            Job::RestoreAll(restore.device_profiles()),
            Then::Restored {
                file: file.to_string(),
            },
        );
    }

    /// The Config Backup card at the foot of the Advanced tab.
    pub(super) fn card_config_backup(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let readable = self.current_backup().is_some();
        let idle = !self.busy() && self.file_dialog.is_none() && readable;
        crate::theme::card(ui, "Config Backup", |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    "Save your whole setup to one file, or restore it from a backup: \
                     all five mouse profiles with their names, launch commands and \
                     auto-switch applications, plus the auto-switch and notification \
                     settings.",
                );
                ui.add_space(6.0);
                let (export, import) = crate::theme::centered_pair_enabled(
                    ui,
                    idle,
                    "Export config",
                    idle,
                    "Import config",
                );
                if export {
                    self.start_export(&ctx);
                }
                if import {
                    self.start_import(&ctx);
                }
                if self.has_unsaved() {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Export saves the setup as last applied: \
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
        let dirty = self.has_unsaved();
        let mut confirmed = false;
        let mut close = false;
        let mut open = true;
        egui::Window::new("Import config")
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .collapsible(false)
            .resizable(false)
            .default_width(560.0)
            .open(&mut open)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(&prompt.file).strong());
                    ui.add_space(6.0);
                    let list = |ui: &mut egui::Ui, lines: &[String]| {
                        egui::ScrollArea::vertical()
                            .max_height(300.0)
                            .show(ui, |ui| {
                                for l in lines {
                                    ui.label(l.as_str());
                                }
                            });
                    };
                    match &prompt.plan {
                        ImportPlan::Problems(problems) => {
                            ui.label("This file cannot be imported. Nothing was changed.");
                            ui.add_space(4.0);
                            list(ui, problems);
                            ui.add_space(10.0);
                            close = ui.button("Close").clicked();
                        }
                        ImportPlan::NoChanges => {
                            ui.label("Your setup already matches this backup.");
                            ui.add_space(10.0);
                            close = ui.button("Close").clicked();
                        }
                        ImportPlan::Write { changes, .. } => {
                            ui.label("Importing this backup makes these changes:");
                            ui.add_space(4.0);
                            list(ui, changes);
                            if dirty {
                                ui.add_space(6.0);
                                ui.label(
                                    egui::RichText::new("Unsaved changes will be discarded.")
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
                file,
                plan: ImportPlan::Write { restore, .. },
            }) = self.import_prompt.take()
        {
            self.apply_import(&file, &restore);
        } else if close {
            self.import_prompt = None;
        }
    }
}

/// One change in the words the GUI uses: `Mouse Profile 2: CPI level 1:
/// from 800 to 1200`, `Auto-switching: from Yes to No`. Words rather
/// than an arrow: the GUI font has no arrow, and they read aloud well.
pub(super) fn describe_change(change: &profile_file::Change) -> String {
    let all: Vec<&str> = change.path.split('.').collect();
    // `profiles[n].…` is about one mouse profile; the rest of the path
    // reads as in a profile file.
    let (profile, parts) = match all.split_first() {
        Some((first, rest)) if indexed(first).0 == "profiles" => (
            indexed(first).1.map(|n| format!("Mouse Profile {n}: ")),
            rest,
        ),
        _ => (None, &all[..]),
    };
    let field = field_label(parts).unwrap_or_else(|| parts.join("."));
    let value = |v: &Option<String>| value_label(parts.last().copied().unwrap_or(""), v);
    format!(
        "{}{field}: from {} to {}",
        profile.unwrap_or_default(),
        value(&change.old),
        value(&change.new)
    )
}

/// A problem with its mouse profile named the way the window names it:
/// `profiles[2].settings.polling_rate: …` becomes
/// `Mouse Profile 2: settings.polling_rate: …`.
fn describe_problem(problem: &str) -> String {
    problem
        .strip_prefix("profiles[")
        .and_then(|rest| rest.split_once("]."))
        .and_then(|(n, rest)| Some(format!("Mouse Profile {}: {rest}", n.parse::<u8>().ok()?)))
        .unwrap_or_else(|| problem.to_string())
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
        ["name"] => "Name".to_string(),
        ["auto_switch_apps"] => "Auto-switch applications".to_string(),
        ["auto_switch", "enabled"] => "Auto-switching".to_string(),
        ["auto_switch", "default_profile"] => "Auto-switch default profile".to_string(),
        ["desktop_notifications"] => "Desktop notifications".to_string(),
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
        serde_json::Value::Null if field == "default_profile" => "Stay on current".into(),
        serde_json::Value::Number(n) if field == "default_profile" => format!("Mouse Profile {n}"),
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

/// Read a chosen file, refusing anything too large to be a profile.
fn read_backup_text(path: &std::path::Path) -> Result<String, String> {
    let shown = path.display();
    let size = std::fs::metadata(path)
        .map_err(|e| format!("{shown}: {e}"))?
        .len();
    if size > MAX_FILE_BYTES {
        return Err(format!("{shown} is too large to be a config backup"));
    }
    std::fs::read_to_string(path).map_err(|e| format!("{shown}: {e}"))
}

#[cfg(test)]
mod tests;
