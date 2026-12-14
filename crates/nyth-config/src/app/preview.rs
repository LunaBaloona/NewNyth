//! Screenshots of the real window without a display.
//!
//! egui hands every frame over as triangles plus textures (the font
//! atlas); a small software rasteriser turns that into a PNG. The output
//! is what the real renderer draws, up to minor anti-aliasing and gamma
//! differences, so layout and colour work can be reviewed before a
//! hardware round.
//!
//! Run (writes PNGs into the given folder):
//!
//! ```text
//! NEWNYTH_PREVIEW_DIR=/some/dir cargo test --release -p nyth-config preview -- --ignored
//! ```

use std::collections::HashMap;
use std::path::PathBuf;

use eframe::egui;
use egui::epaint::textures::TexturesDelta;
use egui::epaint::{ClippedPrimitive, ImageData, Primitive, TextureId};

use super::*;
use crate::device::Worker;

struct Texture {
    w: usize,
    h: usize,
    px: Vec<egui::Color32>,
}

fn apply_textures(textures: &mut HashMap<TextureId, Texture>, delta: &TexturesDelta) {
    for (id, patches) in &delta.set {
        for patch in patches {
            let ImageData::Color(image) = &patch.image;
            let [w, h] = image.resolution();
            match patch.pos {
                None => {
                    textures.insert(
                        *id,
                        Texture {
                            w,
                            h,
                            px: image.pixels().to_vec(),
                        },
                    );
                }
                Some([x0, y0]) => {
                    let Some(t) = textures.get_mut(id) else {
                        continue;
                    };
                    for y in 0..h {
                        for x in 0..w {
                            t.px[(y0 + y) * t.w + x0 + x] = image.pixels()[y * w + x];
                        }
                    }
                }
            }
        }
    }
    for id in &delta.free {
        textures.remove(id);
    }
}

/// Premultiplied RGBA in 0..=1.
type Px = [f32; 4];

fn to_px(c: egui::Color32) -> Px {
    let [r, g, b, a] = c.to_array();
    [r, g, b, a].map(|v| f32::from(v) / 255.0)
}

/// Bilinear sample at normalised `uv`.
fn sample(t: &Texture, u: f32, v: f32) -> Px {
    let x = (u * t.w as f32 - 0.5).clamp(0.0, (t.w - 1) as f32);
    let y = (v * t.h as f32 - 0.5).clamp(0.0, (t.h - 1) as f32);
    let (x0, y0) = (x.floor() as usize, y.floor() as usize);
    let (x1, y1) = ((x0 + 1).min(t.w - 1), (y0 + 1).min(t.h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    let at = |x: usize, y: usize| to_px(t.px[y * t.w + x]);
    let (a, b, c, d) = (at(x0, y0), at(x1, y0), at(x0, y1), at(x1, y1));
    std::array::from_fn(|i| {
        let top = a[i] + (b[i] - a[i]) * fx;
        let bot = c[i] + (d[i] - c[i]) * fx;
        top + (bot - top) * fy
    })
}

fn rasterise(
    prims: &[ClippedPrimitive],
    textures: &HashMap<TextureId, Texture>,
    w: usize,
    h: usize,
    ppp: f32,
) -> Vec<Px> {
    let mut fb = vec![[0.0, 0.0, 0.0, 1.0]; w * h];
    for prim in prims {
        let Primitive::Mesh(mesh) = &prim.primitive else {
            continue;
        };
        let Some(tex) = textures.get(&mesh.texture_id) else {
            continue;
        };
        let clip = prim.clip_rect;
        let (cx0, cy0) = ((clip.min.x * ppp).max(0.0), (clip.min.y * ppp).max(0.0));
        let (cx1, cy1) = (
            (clip.max.x * ppp).min(w as f32),
            (clip.max.y * ppp).min(h as f32),
        );
        for tri in mesh.indices.as_chunks::<3>().0 {
            let v = [0, 1, 2].map(|k| &mesh.vertices[tri[k] as usize]);
            let p = v.map(|v| (v.pos.x * ppp, v.pos.y * ppp));
            let area =
                (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-6 {
                continue;
            }
            let min_x = p.iter().map(|q| q.0).fold(f32::MAX, f32::min).max(cx0);
            let max_x = p.iter().map(|q| q.0).fold(f32::MIN, f32::max).min(cx1);
            let min_y = p.iter().map(|q| q.1).fold(f32::MAX, f32::min).max(cy0);
            let max_y = p.iter().map(|q| q.1).fold(f32::MIN, f32::max).min(cy1);
            if min_x >= max_x || min_y >= max_y {
                continue;
            }
            let cols = v.map(|v| to_px(v.color));
            for y in (min_y.floor() as usize)..(max_y.ceil() as usize).min(h) {
                for x in (min_x.floor() as usize)..(max_x.ceil() as usize).min(w) {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    if px < cx0 || px >= cx1 || py < cy0 || py >= cy1 {
                        continue;
                    }
                    let edge = |a: (f32, f32), b: (f32, f32)| {
                        (b.0 - a.0) * (py - a.1) - (b.1 - a.1) * (px - a.0)
                    };
                    let w0 = edge(p[1], p[2]) / area;
                    let w1 = edge(p[2], p[0]) / area;
                    let w2 = edge(p[0], p[1]) / area;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let u = w0 * v[0].uv.x + w1 * v[1].uv.x + w2 * v[2].uv.x;
                    let t = w0 * v[0].uv.y + w1 * v[1].uv.y + w2 * v[2].uv.y;
                    let texel = sample(tex, u, t);
                    let src: Px = std::array::from_fn(|i| {
                        (w0 * cols[0][i] + w1 * cols[1][i] + w2 * cols[2][i]) * texel[i]
                    });
                    let dst = &mut fb[y * w + x];
                    for i in 0..4 {
                        dst[i] = src[i] + dst[i] * (1.0 - src[3]);
                    }
                }
            }
        }
    }
    fb
}

/// Run `frames` frames of `draw` in a `width` x `height` point window at
/// `ppp` pixels per point and return the last one as an image.
pub fn render(
    ctx: &egui::Context,
    width: f32,
    height: f32,
    ppp: f32,
    frames: u32,
    mut draw: impl FnMut(&mut egui::Ui),
) -> image::RgbaImage {
    ctx.set_zoom_factor(ppp);
    let mut textures = HashMap::new();
    let mut out = egui::FullOutput::default();
    for frame in 0..frames {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, height),
            )),
            time: Some(f64::from(frame) / 60.0),
            ..Default::default()
        };
        out = ctx.run_pass(raw, |ctx| ctx.root_ui(|root| draw(root)));
        apply_textures(&mut textures, &out.textures_delta);
        out.textures_delta.clear();
    }
    let ppp = out.pixels_per_point;
    let prims = ctx.tessellate(std::mem::take(&mut out.shapes), ppp);
    let (w, h) = (
        (width * ppp).round() as usize,
        (height * ppp).round() as usize,
    );
    let fb = rasterise(&prims, &textures, w, h, ppp);
    let mut img = image::RgbaImage::new(w as u32, h as u32);
    for (i, px) in fb.iter().enumerate() {
        let c = px.map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8);
        img.put_pixel(
            (i % w) as u32,
            (i / w) as u32,
            image::Rgba([c[0], c[1], c[2], 255]),
        );
    }
    img
}

/// The simulated mouse's profiles and control unit, read the way the
/// window reads a real mouse.
fn simulated_snapshot() -> crate::device::Snapshot {
    let mock = roccat_nyth_hid::mock::MockNyth::new();
    let info = mock.device_info();
    let device = Ok(roccat_nyth_profile::NythDevice::with_transport(mock, info));
    match crate::device::run_job(device, crate::device::Job::Load, &|_| {}) {
        crate::device::Outcome::Loaded(Ok(snapshot)) => snapshot,
        _ => panic!("the simulated mouse did not load"),
    }
}

/// A connected mouse with a realistic auto-switch setup.
pub(super) fn sample_state() -> DeviceState {
    let snapshot = simulated_snapshot();
    use roccat_nyth_profile::config::{AutoSwitchConfig, OpenersConfig, ProfileNames};
    let mut autoswitch = AutoSwitchConfig {
        enabled: true,
        default_profile: Some(0),
        ..Default::default()
    };
    for (p, apps) in [
        (0u8, &["firefox", "org.kde.dolphin", "kate"][..]),
        (1, &["steam", "discord", "obs", "vlc", "lutris"][..]),
        (2, &[][..]),
        (3, &["blender"][..]),
        (4, &["org.kde.krita", "gimp"][..]),
    ] {
        *autoswitch.apps_for_profile_mut(p) = apps.iter().map(|a| a.to_string()).collect();
    }
    let mut names = ProfileNames::default();
    names.set(0, "Desktop");
    names.set(1, "Gaming");
    names.set(3, "3D modelling");
    DeviceState {
        device_name: "Roccat Nyth".into(),
        hidraw_path: "/dev/hidraw4".into(),
        firmware: "1.10".into(),
        active_profile: 1,
        profiles: snapshot.profiles,
        connected: true,
        error_message: None,
        openers: OpenersConfig::default(),
        autoswitch,
        profile_names: names,
        app_settings: roccat_nyth_profile::config::AppSettings::default(),
        control_unit: snapshot.control_unit,
    }
}

/// The window on `section` with the sample setup, its device thread on a
/// simulated mouse.
pub(super) fn sample_app(section: Section) -> NythConfigApp {
    let worker: Worker<Then> = Worker::spawn(
        || {
            let mock = roccat_nyth_hid::mock::MockNyth::new();
            let info = mock.device_info();
            Ok(roccat_nyth_profile::NythDevice::with_transport(mock, info))
        },
        |_| {},
        || {},
    );
    let daemon =
        crate::daemon::DaemonLink::spawn(|_| crate::daemon::Reply::IsRunning(false), || {});
    let mut app = NythConfigApp::build(sample_state(), worker, daemon, false);
    app.selected_profile = 1;
    // Profile 4 locked, so the previews show both padlock states.
    app.profile_lock = roccat_nyth_profile::config::ProfileLockWatch::showing(
        roccat_nyth_profile::config::ProfileLock {
            locked_profile: Some(3),
            ..Default::default()
        },
    );
    app.load_pending_from_profile();
    app.section = section;
    app.profile_name_buf = std::array::from_fn(|i| {
        app.state
            .profile_names
            .get(i as u8)
            .unwrap_or_default()
            .to_string()
    });
    app
}

fn out_dir() -> Option<PathBuf> {
    std::env::var_os("NEWNYTH_PREVIEW_DIR").map(PathBuf::from)
}

/// Render the Auto-switch tab at the user's 160 % scale, in a wide
/// (three columns) and a narrower (two columns) window.
#[test]
#[ignore = "writes PNGs; run with NEWNYTH_PREVIEW_DIR set"]
fn preview_autoswitch() {
    let Some(dir) = out_dir() else {
        eprintln!("NEWNYTH_PREVIEW_DIR not set, nothing written");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (label, w, h) in [("wide", 1200.0, 820.0), ("narrow", 820.0, 900.0)] {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut app = sample_app(Section::AutoSwitch);
        let img = render(&ctx, w, h, 1.6, 8, |ui| app.draw(ui));
        let path = dir.join(format!("autoswitch-{label}.png"));
        img.save(&path).unwrap();
        eprintln!("wrote {}", path.display());
    }
}

/// Render every tab at the user's 160 % scale.
#[test]
#[ignore = "writes PNGs; run with NEWNYTH_PREVIEW_DIR set"]
fn preview_tabs() {
    let Some(dir) = out_dir() else {
        eprintln!("NEWNYTH_PREVIEW_DIR not set, nothing written");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    for (label, section) in [
        ("settings", Section::Settings),
        ("buttons", Section::Buttons),
        ("advanced", Section::Advanced),
        ("lighting", Section::Lighting),
    ] {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut app = sample_app(section);
        let img = render(&ctx, 1200.0, 820.0, 1.6, 8, |ui| app.draw(ui));
        let path = dir.join(format!("tab-{label}.png"));
        img.save(&path).unwrap();
        eprintln!("wrote {}", path.display());
    }
}

/// Render the import confirmation dialogue: a backup with a few
/// changes, and one with mistakes.
#[test]
#[ignore = "writes PNGs; run with NEWNYTH_PREVIEW_DIR set"]
fn preview_import_dialogue() {
    let Some(dir) = out_dir() else {
        eprintln!("NEWNYTH_PREVIEW_DIR not set, nothing written");
        return;
    };
    std::fs::create_dir_all(&dir).unwrap();
    let mut backup = sample_app(Section::Advanced).current_backup().unwrap();
    let base = backup.to_json();
    backup.profiles[1].settings.cpi.levels[0].value = 1200;
    backup.profiles[3].auto_switch_apps.clear();
    backup.auto_switch.enabled = !backup.auto_switch.enabled;
    let changed = backup
        .to_json()
        .replacen("\"500hz\"", "\"1000hz\"", 1)
        .replacen("\"action\": \"disabled\"", "\"action\": \"volume_up\"", 1);
    let broken = base.replacen("\"500hz\"", "\"2000hz\"", 1).replacen(
        "\"action\": \"disabled\"",
        "\"action\": \"teleport\"",
        1,
    );
    for (label, text) in [("changes", changed), ("problems", broken)] {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        let mut app = sample_app(Section::Advanced);
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send(config_backup::FilePick::Opened(Ok((
            PathBuf::from("NewNyth_Config_Backup_2026-12-04_1.0.0-a25cd80.json"),
            text,
        ))))
        .unwrap();
        app.file_dialog = Some(rx);
        // Windows fade in; render long enough for that to finish.
        let img = render(&ctx, 1200.0, 820.0, 1.6, 40, |ui| app.draw(ui));
        let path = dir.join(format!("import-{label}.png"));
        img.save(&path).unwrap();
        eprintln!("wrote {}", path.display());
    }
}
