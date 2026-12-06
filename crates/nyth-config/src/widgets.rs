//! Custom widgets in the Roccat Swarm idiom.
//!
//! The centrepiece is [`SegmentedSlider`]: Swarm never shows a bare
//! slider — its rails are chunky rows of segments filled with the
//! accent colour, tick labels underneath, and the current value in a
//! dark box to the right that also takes a typed value.

use eframe::egui;
use std::ops::RangeInclusive;

/// Rail height and handle width; sized after the Swarm bars.
const RAIL_H: f32 = 14.0;
const HANDLE_W: f32 = 10.0;
/// Gap between adjacent segments.
const GAP: f32 = 1.5;
/// Extra room below the rail for tick labels.
const TICK_H: f32 = 14.0;
/// Width of the value read-out box.
const BOX_W: f32 = 56.0;
/// Chunky default segment count when the value domain is too fine to
/// show one segment per value (e.g. CPI 200–12000 in steps of 10).
const DECORATIVE_SEGMENTS: usize = 19;

/// A segmented slider in the spirit of Roccat Swarm.
///
/// The rail is drawn as `segments` chunks, filled with the theme accent
/// up to the current value; a knob sits at the value position and picks
/// up the theme's hover/active styling (accent ring, matching the
/// sliders). Optional tick labels sit under the rail, proportionally
/// positioned.
///
/// ```ignore
/// let mut v = 6400.0;
/// ui.add(
///     widgets::SegmentedSlider::new(&mut v, 200.0..=12000.0)
///         .step(10.0)
///         .tick(200.0, "200")
///         .tick(12000.0, "12000")
///         .value_box(0),
/// );
/// ```
///
/// Interaction: click-to-jump, drag the knob anywhere along the rail,
/// focus and use the arrow keys, or type a value into the value box
/// (Enter or clicking elsewhere applies it, snapped to the step and
/// clamped to the range; Esc cancels).
pub struct SegmentedSlider<'a> {
    value: &'a mut f32,
    range: RangeInclusive<f32>,
    step: f32,
    width: f32,
    ticks: Vec<(f32, String)>,
    value_box: bool,
    decimals: usize,
}

impl<'a> SegmentedSlider<'a> {
    pub fn new(value: &'a mut f32, range: RangeInclusive<f32>) -> Self {
        Self {
            value,
            range,
            step: 1.0,
            width: 280.0,
            ticks: Vec::new(),
            value_box: false,
            decimals: 0,
        }
    }

    /// Snap increment along the rail (default 1).
    pub fn step(mut self, step: f32) -> Self {
        self.step = step;
        self
    }

    /// Rail width, excluding the value box (default 280).
    pub fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Add a tick label under the rail at `value` (proportional).
    pub fn tick(mut self, value: f32, label: impl Into<String>) -> Self {
        self.ticks.push((value, label.into()));
        self
    }

    /// Show the current value in a dark box right of the rail, where it
    /// can also be typed.
    pub fn value_box(mut self, decimals: usize) -> Self {
        self.value_box = true;
        self.decimals = decimals;
        self
    }

    /// One segment per value up to 26 values, decorative otherwise.
    fn auto_segments(min: f32, max: f32, step: f32) -> usize {
        if step > 0.0 && max > min {
            let values = ((max - min) / step).floor() as usize + 1;
            if (2..=26).contains(&values) {
                return values;
            }
        }
        DECORATIVE_SEGMENTS
    }
}

/// Snap `raw` to the nearest multiple of `step` counted from `min`,
/// clamped into `[min, max]`.
fn quantize(raw: f32, min: f32, max: f32, step: f32) -> f32 {
    if step <= 0.0 || max <= min {
        return raw;
    }
    let steps = ((raw - min) / step).round();
    (min + steps * step).clamp(min, max)
}

impl egui::Widget for SegmentedSlider<'_> {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let Self {
            value,
            range,
            step,
            width,
            ticks,
            value_box,
            decimals,
        } = self;
        let (min, max) = (*range.start(), *range.end());
        let enabled = ui.is_enabled();
        let spacing = ui.spacing().item_spacing.x;

        let segs = Self::auto_segments(min, max, step);
        let box_w = if value_box { BOX_W + spacing } else { 0.0 };
        let ticks_h = if ticks.is_empty() { 0.0 } else { GAP + TICK_H };

        let desired = egui::vec2(
            width + box_w,
            RAIL_H.max(ui.spacing().interact_size.y) + ticks_h,
        );
        let (rect, _) = ui.allocate_at_least(desired, egui::Sense::hover());
        let rail = egui::Rect::from_min_size(rect.min, egui::vec2(width, RAIL_H));

        // Hit area: the rail plus a few px of slack; not the value box.
        let id = ui.auto_id_with("segmented_slider");
        let mut response = ui.interact(
            rail.expand2(egui::vec2(2.0, 5.0)),
            id,
            egui::Sense::click_and_drag(),
        );

        // Pointer: click jumps, drag follows (travel measured handle-centre
        // to handle-centre, like egui's Slider).
        let travel = (rail.width() - HANDLE_W).max(1.0);
        if enabled
            && (response.dragged() || response.clicked())
            && let Some(pos) = response.interact_pointer_pos()
        {
            let t = ((pos.x - rail.min.x - HANDLE_W / 2.0) / travel).clamp(0.0, 1.0);
            let v = quantize(min + t * (max - min), min, max, step);
            if set_value(value, v) {
                response.mark_changed();
            }
        }
        // Keyboard nudge once focused.
        if enabled && response.has_focus() {
            let (up, down) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowDown),
                )
            });
            if up || down {
                let d = if up { step } else { -step };
                let v = quantize(*value + d, min, max, step);
                if set_value(value, v) {
                    response.mark_changed();
                }
            }
        }

        // ── Paint ────────────────────────────────────────────────────
        let ratio = if max > min {
            ((*value - min) / (max - min)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        // Disabled rows (Swarm dims the sliders of unchecked CPI levels)
        // come through add_enabled_ui: `enabled` is false, everything
        // below is drawn dark — including the accent fill, which goes to
        // the dark blue Swarm uses rather than flat grey.
        let seg_on = crate::theme::ACCENT;
        let seg_off = ui.visuals().widgets.inactive.bg_fill;
        let seg_stroke = ui.visuals().widgets.noninteractive.bg_stroke;

        // Place segment edges on whole physical pixels with a Bresenham
        // split: the gaps are exact whole pixels (fractional gaps round
        // alternately up and down, which read as uneven spacing), and
        // the per-segment width variation of one pixel lands on the
        // boxes instead, where it is invisible.
        let ppf = ui.ctx().pixels_per_point();
        let rail_x0 = rail.min.x * ppf;
        let w_px = rail.width() * ppf;
        let segs_f = segs as f32;
        let gap_px = (GAP * ppf).round().max(1.0);
        let body_px = (w_px - (segs_f - 1.0) * gap_px).max(segs_f);
        for i in 0..segs {
            let i = i as f32;
            let x0 = (rail_x0 + ((i * body_px / segs_f).floor() + i * gap_px)) / ppf;
            let x1 = (rail_x0 + (((i + 1.0) * body_px / segs_f).floor() + i * gap_px)) / ppf;
            let seg =
                egui::Rect::from_min_max(egui::pos2(x0, rail.min.y), egui::pos2(x1, rail.max.y));
            let filled = (i + 0.5) / segs_f <= ratio + f32::EPSILON;
            let mut fill = if filled { seg_on } else { seg_off };
            if !enabled {
                fill = fill.linear_multiply(0.5);
            }
            ui.painter().rect_filled(seg, 1.0, fill);
            ui.painter().rect(
                seg,
                1.0,
                egui::Color32::TRANSPARENT,
                seg_stroke,
                egui::StrokeKind::Inside,
            );
        }

        // Knob: theme's interact() visuals — grey at rest, accent ring
        // on hover, accent-dim while dragged.
        let knob = ui.style().interact(&response);
        let kx = rail.min.x + HANDLE_W / 2.0 + ratio * travel;
        let knob_rect = egui::Rect::from_center_size(
            egui::pos2(kx, rail.center().y),
            egui::vec2(HANDLE_W, RAIL_H + 8.0),
        )
        .round();
        ui.painter().rect(
            knob_rect,
            2.0,
            knob.bg_fill,
            knob.fg_stroke,
            egui::StrokeKind::Inside,
        );

        if !ticks.is_empty() {
            let ty = rect.min.y + RAIL_H + GAP + TICK_H / 2.0;
            let mut weak = ui.visuals().weak_text_color();
            if !enabled {
                weak = weak.linear_multiply(0.55);
            }
            for (v, label) in &ticks {
                let t = if max > min {
                    ((v - min) / (max - min)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let x = (rail.min.x + t * rail.width()).clamp(rail.min.x + 14.0, rail.max.x - 14.0);
                ui.painter().text(
                    egui::pos2(x, ty),
                    egui::Align2::CENTER_CENTER,
                    label,
                    egui::FontId::proportional(11.5),
                    weak,
                );
            }
        }

        if value_box {
            let bx = rail.max.x + spacing;
            let brect = egui::Rect::from_min_max(
                egui::pos2(bx, rail.min.y - 4.0),
                egui::pos2(bx + BOX_W, rail.max.y + 4.0),
            )
            .round();
            ui.painter()
                .rect_filled(brect, 2.0, ui.visuals().extreme_bg_color);
            ui.painter().rect(
                brect,
                2.0,
                egui::Color32::TRANSPARENT,
                seg_stroke,
                egui::StrokeKind::Inside,
            );
            let mut box_text = ui.visuals().widgets.inactive.fg_stroke.color;
            if !enabled {
                box_text = box_text.linear_multiply(0.55);
            }

            // The box is a frameless text field over the painted frame.
            // While it has focus the typed text lives in egui's temp
            // memory; otherwise it always shows the current value.
            let edit_id = id.with("value_box");
            let shown = format!("{:.*}", decimals, *value);
            let focused = ui.memory(|m| m.has_focus(edit_id));
            let mut text = if focused {
                ui.data_mut(|d| d.get_temp::<String>(edit_id))
                    .unwrap_or_else(|| shown.clone())
            } else {
                shown
            };
            // A child Ui so the field does not allocate space twice: the
            // box is already part of this widget's rect.
            let mut field_ui = ui.new_child(egui::UiBuilder::new().max_rect(brect));
            let field = field_ui.add_sized(
                brect.size(),
                egui::TextEdit::singleline(&mut text)
                    .id(edit_id)
                    .frame(egui::Frame::NONE)
                    .margin(egui::Margin::ZERO)
                    .align(egui::Align2::CENTER_CENTER)
                    .font(egui::FontId::proportional(13.0))
                    .text_color(box_text)
                    .char_limit(8),
            );
            if field.has_focus() {
                ui.data_mut(|d| d.insert_temp(edit_id, text.clone()));
            } else {
                ui.data_mut(|d| d.remove::<String>(edit_id));
            }
            // Enter or a click elsewhere applies. Esc needs no check here:
            // egui drops the focus first, so the next frame starts from
            // the current value again and the typed text is gone.
            if enabled
                && field.lost_focus()
                && let Some(v) = parse_typed(&text, min, max, step)
                && set_value(value, v)
            {
                response.mark_changed();
            }
        }

        response.on_hover_cursor(egui::CursorIcon::Grab)
    }
}

/// A value typed into the box, snapped and clamped like a drag; `None`
/// when it is not a number (the box then shows the old value again).
fn parse_typed(text: &str, min: f32, max: f32, step: f32) -> Option<f32> {
    let v: f32 = text.trim().replace(',', ".").parse().ok()?;
    v.is_finite().then(|| quantize(v, min, max, step))
}

/// Assign if different; returns whether the value changed.
fn set_value(value: &mut f32, new: f32) -> bool {
    if *value != new {
        *value = new;
        true
    } else {
        false
    }
}

/// A small lock button, `size` wide and high, centred in a slot
/// `slot_width` wide (the width of the button below it). Locked, it is
/// filled like a selected button and shows a closed padlock; unlocked,
/// it shows an open one. The padlock is drawn with shapes, as the
/// bundled font has no padlock character.
pub fn lock_button(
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

/// Paint a padlock about 10 by 13 points (times `scale`) around `centre`.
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quantize_snaps_to_steps_from_min() {
        // CPI: 200..=12000 step 10 — an odd drag position snaps to the grid.
        assert_eq!(quantize(9097.0, 200.0, 12000.0, 10.0), 9100.0);
        // Even number of values still lands on the grid, not on 0.
        assert_eq!(quantize(204.0, 200.0, 12000.0, 10.0), 200.0);
        assert_eq!(quantize(205.0, 200.0, 12000.0, 10.0), 210.0);
    }

    #[test]
    fn quantize_clamps_and_passes_through_degenerate_cases() {
        assert_eq!(quantize(-50.0, 0.0, 10.0, 1.0), 0.0);
        assert_eq!(quantize(42.0, 0.0, 10.0, 1.0), 10.0);
        assert_eq!(quantize(3.7, 0.0, 10.0, 0.0), 3.7);
    }

    #[test]
    fn typed_values_snap_clamp_or_are_refused() {
        // CPI 200..=12000 step 10.
        assert_eq!(parse_typed("6650", 200.0, 12000.0, 10.0), Some(6650.0));
        assert_eq!(parse_typed(" 6655 ", 200.0, 12000.0, 10.0), Some(6660.0));
        assert_eq!(parse_typed("50", 200.0, 12000.0, 10.0), Some(200.0));
        assert_eq!(parse_typed("99999", 200.0, 12000.0, 10.0), Some(12000.0));
        // Sensitivity -5..=5 step 1, including a decimal comma.
        assert_eq!(parse_typed("-3", -5.0, 5.0, 1.0), Some(-3.0));
        assert_eq!(parse_typed("2,6", -5.0, 5.0, 1.0), Some(3.0));
        // Not a number: refused.
        assert_eq!(parse_typed("", 200.0, 12000.0, 10.0), None);
        assert_eq!(parse_typed("abc", 200.0, 12000.0, 10.0), None);
        assert_eq!(parse_typed("NaN", 200.0, 12000.0, 10.0), None);
        assert_eq!(parse_typed("inf", 200.0, 12000.0, 10.0), None);
    }

    // ── Typing into the value box, driven through real egui input ──

    /// A CPI slider (200..=12000, step 10) with its value box, run one
    /// frame at a time with synthetic input.
    struct Harness {
        ctx: egui::Context,
        frame: u32,
        box_centre: egui::Pos2,
    }

    impl Harness {
        fn new(value: &mut f32, enabled: bool) -> Self {
            let mut h = Self {
                ctx: egui::Context::default(),
                frame: 0,
                box_centre: egui::Pos2::ZERO,
            };
            // Two quiet frames to settle the layout and find the box.
            h.run(value, enabled, vec![]);
            h.run(value, enabled, vec![]);
            h
        }

        /// One frame with `events`; true if the slider reported a change.
        fn run(&mut self, value: &mut f32, enabled: bool, events: Vec<egui::Event>) -> bool {
            let mut changed = false;
            let mut centre = self.box_centre;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 200.0),
                )),
                time: Some(f64::from(self.frame) / 60.0),
                events,
                ..Default::default()
            };
            let mut out = self.ctx.run_pass(raw, |ctx| {
                ctx.root_ui(|root| {
                    egui::CentralPanel::default().show(root, |ui| {
                        let spacing = ui.spacing().item_spacing.x;
                        let slider = SegmentedSlider::new(value, 200.0..=12000.0)
                            .step(10.0)
                            .value_box(0);
                        let r = ui.add_enabled(enabled, slider);
                        changed = r.changed();
                        // The response covers the rail plus 2 pt of slack.
                        centre = egui::pos2(
                            r.rect.max.x - 2.0 + spacing + BOX_W / 2.0,
                            r.rect.center().y,
                        );
                    });
                });
            });
            // No glyph backend here: drop the atlas updates (see theme.rs).
            out.textures_delta.clear();
            self.box_centre = centre;
            self.frame += 1;
            changed
        }

        /// Click `pos` (press and release on separate frames).
        fn click(&mut self, value: &mut f32, enabled: bool, pos: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            self.run(
                value,
                enabled,
                vec![egui::Event::PointerMoved(pos), button(true)],
            );
            self.run(value, enabled, vec![button(false)]);
        }

        /// Click the box, clear it and type `text` (no Enter yet).
        fn type_in(&mut self, value: &mut f32, enabled: bool, text: &str) {
            let centre = self.box_centre;
            self.click(value, enabled, centre);
            let mut events = vec![key(egui::Key::End)];
            events.extend((0..8).map(|_| key(egui::Key::Backspace)));
            events.push(egui::Event::Text(text.into()));
            self.run(value, enabled, events);
        }
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::default(),
        }
    }

    #[test]
    fn typed_value_applies_on_enter_snapped_to_the_step() {
        let mut v = 6650.0;
        let mut h = Harness::new(&mut v, true);
        h.type_in(&mut v, true, "6655");
        assert_eq!(v, 6650.0, "nothing applies while typing");
        assert!(h.run(&mut v, true, vec![key(egui::Key::Enter)]));
        assert_eq!(v, 6660.0);
        // Settled: the next frame reports no further change.
        assert!(!h.run(&mut v, true, vec![]));
    }

    #[test]
    fn typed_value_applies_when_clicking_elsewhere() {
        let mut v = 6650.0;
        let mut h = Harness::new(&mut v, true);
        h.type_in(&mut v, true, "800");
        h.click(&mut v, true, egui::pos2(700.0, 180.0));
        assert_eq!(v, 800.0);
    }

    #[test]
    fn typed_value_is_clamped_to_the_range() {
        let mut v = 6650.0;
        let mut h = Harness::new(&mut v, true);
        h.type_in(&mut v, true, "50000");
        h.run(&mut v, true, vec![key(egui::Key::Enter)]);
        assert_eq!(v, 12000.0);
    }

    #[test]
    fn escape_and_garbage_leave_the_value_alone() {
        let mut v = 6650.0;
        let mut h = Harness::new(&mut v, true);
        h.type_in(&mut v, true, "9000");
        assert!(!h.run(&mut v, true, vec![key(egui::Key::Escape)]));
        // Nor on the frames after, when the field reports its lost focus.
        for _ in 0..3 {
            assert!(!h.run(&mut v, true, vec![]));
        }
        assert_eq!(v, 6650.0);

        h.type_in(&mut v, true, "abc");
        assert!(!h.run(&mut v, true, vec![key(egui::Key::Enter)]));
        assert_eq!(v, 6650.0);
    }

    #[test]
    fn disabled_box_cannot_be_typed_into() {
        let mut v = 1600.0;
        let mut h = Harness::new(&mut v, false);
        h.type_in(&mut v, false, "3200");
        assert!(!h.run(&mut v, false, vec![key(egui::Key::Enter)]));
        assert_eq!(v, 1600.0);
    }

    #[test]
    fn auto_segments_per_value_when_coarse() {
        // sensitivity −5..=5 step 1 → 11 values → 11 segments.
        assert_eq!(SegmentedSlider::auto_segments(-5.0, 5.0, 1.0), 11);
        // CPI is way too fine → decorative chunky count.
        assert_eq!(
            SegmentedSlider::auto_segments(200.0, 12000.0, 10.0),
            DECORATIVE_SEGMENTS
        );
    }
}
