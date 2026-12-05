//! # NewNyth Mini compact profile switcher
//!
//! Just a tiny floating window for quick profile switching, until I can get auto profile-switch working.

use eframe::egui;
use roccat_nyth_hid::protocol::NYTH_PROFILE_NUM;
use roccat_nyth_profile::NythDevice;
use roccat_nyth_profile::config::{ProfileLock, ProfileNames};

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
        .with_inner_size([220.0, 128.0])
        .with_min_inner_size([200.0, 118.0])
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
    /// The profile lock, re-read with every poll like the names.
    profile_lock: ProfileLock,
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
            profile_lock: ProfileLock::load(),
        }
    }

    fn switch_profile(&mut self, index: u8) {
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
        let lock = self.profile_lock.toggled(index);
        match lock.save() {
            Ok(()) => {
                self.profile_lock = lock;
                self.status = None;
                if let Err(e) = roccat_nyth_profile::daemon_client::notify_config_changed() {
                    log::warn!("Could not notify the daemon: {e}");
                }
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
            self.profile_lock = ProfileLock::load();
        }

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
                    ui.allocate_ui_with_layout(egui::vec2(row_width, 43.0), row_layout, |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for i in 0..NYTH_PROFILE_NUM {
                            // Each profile is a column: its lock above its button.
                            ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 1.0;
                            let locked = self.profile_lock.locked_profile == Some(i);
                            let lock_tip = if locked {
                                format!("Profile {} is locked. Click to unlock.", i + 1)
                            } else {
                                format!(
                                    "Lock profile {}: keep it active whatever window is in front",
                                    i + 1
                                )
                            };
                            if padlock(ui, locked, egui::vec2(34.0, 14.0))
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
                            let response = ui.add_sized([34.0, 28.0], btn);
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

/// A small padlock button: closed and highlighted when `locked`, open
/// and dim otherwise. Drawn with shapes, as not every font has a
/// padlock character.
fn padlock(ui: &mut egui::Ui, locked: bool, size: egui::Vec2) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let colour = if locked {
            ui.visuals().selection.stroke.color
        } else if response.hovered() {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        let centre = rect.center();
        let body =
            egui::Rect::from_center_size(centre + egui::vec2(0.0, 2.5), egui::vec2(10.0, 7.0));
        ui.painter().rect_filled(body, 1.5, colour);
        // The shackle: two legs joined by a half circle. Open, it is
        // lifted and its left leg stops short of the body.
        let r = 3.0;
        let lift = if locked { 0.0 } else { 2.5 };
        let arc_y = body.top() - 2.0 - lift;
        let mut points = vec![
            egui::pos2(centre.x + r, body.top()),
            egui::pos2(centre.x + r, arc_y),
        ];
        for step in 1..12 {
            let a = std::f32::consts::PI * step as f32 / 12.0;
            points.push(egui::pos2(centre.x + r * a.cos(), arc_y - r * a.sin()));
        }
        points.push(egui::pos2(centre.x - r, arc_y));
        let left_end = if locked { body.top() } else { arc_y + 1.5 };
        points.push(egui::pos2(centre.x - r, left_end));
        ui.painter()
            .add(egui::Shape::line(points, egui::Stroke::new(1.5, colour)));
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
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
