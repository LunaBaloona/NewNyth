//! # NewNyth Mini compact profile switcher
//!
//! Just a tiny floating window for quick profile switching, until I can get auto profile-switch working.

use eframe::egui;
use roccat_nyth_hid::protocol::NYTH_PROFILE_NUM;
use roccat_nyth_profile::NythDevice;
use roccat_nyth_profile::config::{ProfileLockWatch, ProfileNames};

fn main() -> Result<(), eframe::Error> {
    let args: Vec<String> = std::env::args().collect();
    for arg in args.iter().skip(1) {
        match arg.as_str() {
            "--version" | "-V" => {
                println!(
                    "newnyth-mini {}",
                    roccat_nyth_profile::version_with_commit()
                );
                return Ok(());
            }
            "--help" | "-h" => {
                println!("NewNyth Mini - Compact profile switcher");
                println!();
                println!("Usage: newnyth-mini [OPTIONS]");
                println!();
                println!("Options:");
                println!("  -V, --version    Print version information");
                println!("  -h, --help       Print this help message");
                return Ok(());
            }
            _ => {}
        }
    }

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("NewNyth Mini")
        .with_inner_size([220.0, 130.0])
        .with_min_inner_size([200.0, 120.0])
        .with_resizable(false);

    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "newnyth-mini",
        options,
        Box::new(|_cc| Ok(Box::new(MiniApp::new()))),
    )
}

struct MiniApp {
    active_profile: u8,
    connected: bool,
    status: Option<String>,
    last_poll: std::time::Instant,
    /// PC-side profile display names (read-only here; editing lives in
    /// the main app). Re-read with every device poll, so names rename
    /// themselves in the tooltips while both apps run.
    profile_names: ProfileNames,
    /// The profile lock, re-read whenever its file changes, so a lock set
    /// in the main window shows up here at once (and the other way round).
    profile_lock: ProfileLockWatch,
}

impl MiniApp {
    fn new() -> Self {
        let (active, connected) = match NythDevice::open_first() {
            Ok(nyth) => {
                let profile = nyth.read_active_profile().unwrap_or(0);
                (profile, true)
            }
            Err(_) => (0, false),
        };

        Self {
            active_profile: active,
            connected,
            status: None,
            last_poll: std::time::Instant::now(),
            profile_names: ProfileNames::load(),
            profile_lock: ProfileLockWatch::new(),
        }
    }

    fn switch_profile(&mut self, index: u8) {
        // A locked profile is a hard lock: nothing else is activated.
        self.profile_lock.refresh();
        if let Some(locked) = self.profile_lock.locked_profile()
            && locked != index
        {
            self.status = Some(format!("Profile {} is locked", locked + 1));
            return;
        }
        match NythDevice::open_first() {
            Ok(nyth) => match nyth.write_active_profile(index) {
                Ok(()) => {
                    self.active_profile = index;
                    self.connected = true;
                    self.status = None;
                    roccat_nyth_profile::daemon_client::notify_profile_changed(index + 1);
                }
                Err(e) => {
                    self.status = Some(format!("Error: {e}"));
                }
            },
            Err(_) => {
                self.connected = false;
                self.status = Some("No device".into());
            }
        }
    }

    /// The lock above profile `index` was clicked: lock it, or release
    /// it when it is the locked one, and tell the daemon, which moves
    /// the mouse.
    fn toggle_lock(&mut self, index: u8) {
        match self.profile_lock.toggle(index) {
            Ok(lock) => {
                let locking = lock.locked_profile.is_some();
                use roccat_nyth_profile::daemon_client;
                if let Err(e) = daemon_client::notify_config_changed() {
                    log::warn!("Could not notify the daemon: {e}");
                }
                // Short forms of the main window's warnings: this window
                // is small.
                self.status = match locking.then(daemon_client::lock_support) {
                    Some(Some(false)) => Some("nythd is too old: restart it".into()),
                    Some(None) => Some("nythd is not running".into()),
                    _ => None,
                };
            }
            Err(e) => self.status = Some(format!("Error: {e}")),
        }
    }

    /// Re-read the active profile from the device so the highlighted button
    /// follows the daemon's auto-switch; doubles as a cheap reconnect check.
    fn refresh_active_profile(&mut self) {
        match NythDevice::open_first() {
            Ok(nyth) => {
                if let Ok(profile) = nyth.read_active_profile() {
                    self.active_profile = profile;
                    if !self.connected {
                        self.connected = true;
                        self.status = None;
                    }
                }
            }
            Err(_) => {
                self.connected = false;
                self.status = Some("No device".into());
            }
        }
    }
}

impl eframe::App for MiniApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        // Wake up at 1 Hz so the highlighted button can follow the daemon's
        // auto-switches (and unplugging/replugging the device is noticed).
        ui.ctx()
            .request_repaint_after(std::time::Duration::from_secs(1));
        if self.last_poll.elapsed() >= std::time::Duration::from_secs(1) {
            self.last_poll = std::time::Instant::now();
            self.refresh_active_profile();
            // Display names are edited in the main app; re-reading the
            // tiny config file each poll keeps the tooltips fresh.
            self.profile_names = ProfileNames::load();
        }
        // A lock set in the main window shows up on the next repaint.
        self.profile_lock.refresh();

        egui::CentralPanel::default().show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new("NewNyth Mini").strong().size(16.0));
                ui.add_space(8.0);

                if !self.connected {
                    ui.colored_label(egui::Color32::from_rgb(200, 80, 80), "No device");
                    if ui.small_button("Retry").clicked() {
                        *self = MiniApp::new();
                    }
                } else {
                    // Profile buttons, centered. Allocate a fixed-size row
                    // exactly wide enough for the 5 buttons; the enclosing
                    // vertical_centered layout then centres it horizontally.
                    // (The previous manual add_space() hack assumed 4px item
                    // spacing while the theme ships ~8px, and eframe 0.37
                    // layout made the resulting skew visible.)
                    let row_width =
                        NYTH_PROFILE_NUM as f32 * 34.0 + (NYTH_PROFILE_NUM as f32 - 1.0) * 4.0;
                    let row_layout = egui::Layout::left_to_right(egui::Align::Center)
                        .with_cross_align(egui::Align::Center);
                    let mut lock_click = None;
                    ui.allocate_ui_with_layout(egui::vec2(row_width, 45.0), row_layout, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for i in 0..NYTH_PROFILE_NUM {
                            // Each profile is a column: its lock above its button.
                            ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 2.0;
                            let locked = self.profile_lock.locked_profile() == Some(i);
                            let lock_tip = if locked {
                                format!("Profile {} is locked. Click to unlock.", i + 1)
                            } else {
                                format!(
                                    "Lock profile {}: keep it active whatever window is in front",
                                    i + 1
                                )
                            };
                            if lock_button(ui, locked, 34.0, egui::vec2(34.0, 15.0))
                                .on_hover_text(lock_tip)
                                .clicked()
                            {
                                lock_click = Some(i);
                            }
                            let is_active = i == self.active_profile;
                            let btn = if is_active {
                                egui::Button::new(
                                    egui::RichText::new(format!("{}", i + 1)).strong(),
                                )
                                .fill(ui.visuals().selection.bg_fill)
                            } else {
                                egui::Button::new(format!("{}", i + 1))
                            };

                            let tip = match self.profile_names.get(i) {
                                Some(name) => format!("Profile {}: {}", i + 1, name),
                                None => format!("Profile {}", i + 1),
                            };
                            // While a profile is locked the others stay
                            // shut: unlock it (or lock another) first.
                            let held = self
                                .profile_lock
                                .locked_profile()
                                .is_some_and(|l| l != i);
                            let response = ui
                                .add_enabled_ui(!held, |ui| ui.add_sized([34.0, 28.0], btn))
                                .inner;
                            // Tooltip ABOVE the button: egui's default
                            // placement hangs below the cursor, which
                            // crowds this tiny window. Same show/hide
                            // heuristics, only anchored differently.
                            if egui::Tooltip::should_show_tooltip(&response, false) {
                                // Above the button, centred where it fits.
                                // Without the TOP_START/TOP_END fallbacks
                                // egui would flip the edge buttons' tips
                                // below, as the centred version does not
                                // fit inside the small window there.
                                egui::Popup::from_response(&response)
                                    .kind(egui::PopupKind::Tooltip)
                                    .align(egui::RectAlign::TOP)
                                    .align_alternatives(&[
                                        egui::RectAlign::TOP_START,
                                        egui::RectAlign::TOP_END,
                                    ])
                                    .gap(6.0)
                                    .show(|ui| {
                                        ui.label(&tip);
                                    });
                            }
                            if response.clicked() && !is_active {
                                self.switch_profile(i);
                            }
                            if is_active {
                                let rect = response.rect;
                                ui.painter().line_segment(
                                    [rect.left_bottom(), rect.right_bottom()],
                                    ui.visuals().widgets.active.fg_stroke,
                                );
                            }
                            });
                        }
                    });
                    if let Some(i) = lock_click {
                        self.toggle_lock(i);
                    }

                    if let Some(ref status) = self.status {
                        ui.add_space(4.0);
                        ui.label(egui::RichText::new(status).small().weak());
                    }
                }

                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new(format!("v{}", roccat_nyth_profile::version_with_commit()))
                        .small()
                        .weak(),
                );
            });
        });
    }
}

/// A small lock button, `size` wide and high, centred in a slot
/// `slot_width` wide (the width of the button below it). Locked, it is
/// filled like a selected button and shows a closed padlock; unlocked,
/// it shows an open one. Same look as the main window's lock buttons.
fn lock_button(
    ui: &mut egui::Ui,
    locked: bool,
    slot_width: f32,
    size: egui::Vec2,
) -> egui::Response {
    let (slot, _) = ui.allocate_exact_size(egui::vec2(slot_width, size.y), egui::Sense::hover());
    let mut button = egui::Button::new("").min_size(size);
    if locked {
        button = button.fill(ui.visuals().selection.bg_fill);
    }
    let response = ui.put(egui::Rect::from_center_size(slot.center(), size), button);
    let colour = if locked || response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().weak_text_color()
    };
    paint_padlock(ui.painter(), response.rect.center(), locked, 0.8, colour);
    response
}

/// Paint a padlock about 10 by 13 points (times `scale`) around `centre`,
/// drawn with shapes as not every font has a padlock character.
fn paint_padlock(
    painter: &egui::Painter,
    centre: egui::Pos2,
    locked: bool,
    scale: f32,
    colour: egui::Color32,
) {
    let body = egui::Rect::from_center_size(
        centre + egui::vec2(0.0, 2.5 * scale),
        egui::vec2(10.0, 7.0) * scale,
    );
    painter.rect_filled(body, 1.5 * scale, colour);
    // The shackle: two legs joined by a half circle. Open, it is lifted
    // and its left leg stops short of the body.
    let r = 3.0 * scale;
    let lift = if locked { 0.0 } else { 2.0 * scale };
    let arc_y = body.top() - 1.5 * scale - lift;
    let mut points = vec![
        egui::pos2(centre.x + r, body.top()),
        egui::pos2(centre.x + r, arc_y),
    ];
    for step in 1..12 {
        let a = std::f32::consts::PI * step as f32 / 12.0;
        points.push(egui::pos2(centre.x + r * a.cos(), arc_y - r * a.sin()));
    }
    points.push(egui::pos2(centre.x - r, arc_y));
    let left_end = if locked {
        body.top()
    } else {
        arc_y + 1.5 * scale
    };
    points.push(egui::pos2(centre.x - r, left_end));
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(1.4 * scale, colour),
    ));
}

fn load_icon() -> Option<egui::IconData> {
    let candidates = [
        "assets/newnyth.png",
        "/usr/share/icons/hicolor/128x128/apps/newnyth.png",
    ];
    for path in candidates {
        if let Ok(data) = std::fs::read(path)
            && let Some(icon) = decode_png_icon(&data)
        {
            return Some(icon);
        }
    }
    None
}

fn decode_png_icon(png_data: &[u8]) -> Option<egui::IconData> {
    let img = image::load_from_memory(png_data).ok()?;
    let rgba = img.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some(egui::IconData {
        rgba: rgba.into_raw(),
        width: w,
        height: h,
    })
}
