//! How result grids are shown: false colours, iso-lines (lines of equal value,
//! such as iso-lux lines) and a grid of values with the lowest and highest
//! values marked.
//!
//! Iso-lines are traced by marching squares over the calculation points, so
//! they join points of equal value by straight-line interpolation between
//! neighbouring points. Cells with a point left out (inside furniture or
//! outside the room) have no line.

use calc::GridResult;
use eframe::egui::{self, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, Vec2};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Display settings, saved with the project.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Display {
    /// Fill the grid with false colours.
    pub colours: bool,
    /// Draw iso-lines.
    pub lines: bool,
    /// Write the value at the calculation points.
    pub values: bool,
    /// Mark the lowest and highest values.
    pub min_max: bool,
    /// Iso-line values chosen automatically; otherwise `levels`.
    pub auto_levels: bool,
    /// Iso-line values typed by the user, such as "100, 200, 300, 500".
    pub levels: String,
    /// Lines in black (or the text colour) instead of coloured by value.
    pub black_lines: bool,
    /// Values picked out in colour, such as below 300 lx or 500 lx and more. The first rule
    /// that a value meets gives its colour.
    pub highlights: Vec<Highlight>,
    /// Fill the cells of highlighted values with their colour, not only the value.
    pub fill_cells: bool,
    /// While placing a luminaire, show the iso-lines the room would have with it.
    pub preview: bool,
}

/// Which values a highlight picks out.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rule {
    /// Below `a`.
    Below,
    /// `a` or more.
    Above,
    /// From `a` up to (not including) `b`.
    Between,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Highlight {
    pub on: bool,
    pub rule: Rule,
    pub a: f64,
    pub b: f64,
    pub colour: [u8; 3],
}

impl Default for Highlight {
    fn default() -> Self {
        Self { on: true, rule: Rule::Below, a: 300.0, b: 500.0, colour: [215, 30, 30] }
    }
}

impl Highlight {
    pub fn matches(&self, v: f64) -> bool {
        let (lo, hi) = (self.a.min(self.b), self.a.max(self.b));
        self.on
            && match self.rule {
                Rule::Below => v < self.a,
                Rule::Above => v >= self.a,
                Rule::Between => v >= lo && v < hi,
            }
    }

    pub fn colour(&self) -> Color32 {
        Color32::from_rgb(self.colour[0], self.colour[1], self.colour[2])
    }

    /// What the rule picks out, such as "below 300 lx".
    pub fn describe(&self, unit: &str) -> String {
        let (lo, hi) = (self.a.min(self.b), self.a.max(self.b));
        match self.rule {
            Rule::Below => format!("below {} {unit}", label(self.a)),
            Rule::Above => format!("{} {unit} or more", label(self.a)),
            Rule::Between => format!("{} to {} {unit}", label(lo), label(hi)),
        }
    }
}

impl Default for Display {
    fn default() -> Self {
        Self {
            colours: true,
            lines: false,
            values: true,
            min_max: true,
            auto_levels: true,
            levels: String::new(),
            black_lines: false,
            highlights: Vec::new(),
            fill_cells: false,
            preview: true,
        }
    }
}

/// Black or white, whichever reads better on `fill`.
pub fn ink_on(fill: Color32) -> Color32 {
    let lum = 0.3 * fill.r() as f32 + 0.6 * fill.g() as f32 + 0.1 * fill.b() as f32;
    if lum > 120.0 { Color32::BLACK } else { Color32::WHITE }
}

/// Colours offered for a new highlight, in turn.
const NEW_COLOURS: [[u8; 3]; 4] = [[215, 30, 30], [30, 160, 60], [240, 150, 0], [150, 50, 200]];

pub const MIN_COLOUR: Color32 = Color32::from_rgb(30, 90, 220);
pub const MAX_COLOUR: Color32 = Color32::from_rgb(215, 40, 40);

impl Display {
    /// The colour of the first highlight `v` meets.
    pub fn highlight(&self, v: f64) -> Option<Color32> {
        self.highlights.iter().find(|h| h.matches(v)).map(Highlight::colour)
    }

    /// The fill of a grid cell with value `v` on a scale up to `max`: its highlight when
    /// cells are filled, otherwise its false colour (none when false colours are off).
    pub fn cell_fill(&self, v: f64, max: f64) -> Option<Color32> {
        match self.highlight(v).filter(|_| self.fill_cells) {
            Some(c) => Some(c),
            None if self.colours => Some(crate::plan::false_colour((v / max.max(1e-9)).min(1.0))),
            None => None,
        }
    }

    /// The colour to write value `v` in, over a view whose own text colour is `base`.
    pub fn value_ink(&self, v: f64, max: f64, base: Color32) -> Color32 {
        match (self.cell_fill(v, max), self.highlight(v)) {
            (Some(fill), Some(_)) if self.fill_cells => ink_on(fill),
            (_, Some(c)) => c,
            (Some(_), None) => Color32::BLACK,
            (None, None) => base,
        }
    }

    /// The iso-line values for results between `min` and `max`.
    pub fn levels(&self, min: f64, max: f64) -> Vec<f64> {
        let typed = parse_levels(&self.levels);
        if self.auto_levels || typed.is_empty() { auto_levels(min, max) } else { typed }
    }

    /// The settings row for a view of results in `unit`.
    pub fn controls(&mut self, ui: &mut egui::Ui, unit: &str) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Show:");
            ui.checkbox(&mut self.colours, "False colours");
            ui.checkbox(&mut self.lines, "Iso-lines");
            ui.checkbox(&mut self.values, "Values");
            ui.checkbox(&mut self.min_max, "Lowest and highest")
                .on_hover_text("A blue box marks the lowest value, a red box the highest");
        });
        let in_use = self.highlights.iter().filter(|h| h.on).count();
        let title = if in_use > 0 { format!("Iso-line values and highlights ({in_use} on)") } else { "Iso-line values and highlights".to_string() };
        egui::CollapsingHeader::new(title).id_salt("display-more").show(ui, |ui| self.more_controls(ui, unit));
    }

    /// The folded part of the settings: iso-line values, the preview and the highlights.
    fn more_controls(&mut self, ui: &mut egui::Ui, unit: &str) {
        ui.horizontal_wrapped(|ui| {
            ui.label("Iso-lines at:");
            ui.radio_value(&mut self.auto_levels, true, "Round steps");
            ui.radio_value(&mut self.auto_levels, false, "My values");
            if !self.auto_levels {
                ui.add(egui::TextEdit::singleline(&mut self.levels).hint_text("100, 200, 300, 500").desired_width(160.0));
                if parse_levels(&self.levels).is_empty() {
                    ui.label(egui::RichText::new("type values, using round steps for now").weak().small());
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.black_lines, "Black lines");
            ui.checkbox(&mut self.preview, "Preview while placing")
                .on_hover_text("With Place luminaires and iso-lines on, dashed lines show the room with one more luminaire under the pointer");
        });
        let mut remove = None;
        for (k, h) in self.highlights.iter_mut().enumerate() {
            ui.horizontal_wrapped(|ui| {
                ui.checkbox(&mut h.on, "");
                egui::ComboBox::from_id_salt(("highlight-rule", k))
                    .selected_text(match h.rule {
                        Rule::Below => "Below",
                        Rule::Above => "At least",
                        Rule::Between => "From",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut h.rule, Rule::Below, "Below");
                        ui.selectable_value(&mut h.rule, Rule::Above, "At least");
                        ui.selectable_value(&mut h.rule, Rule::Between, "From … to");
                    });
                let speed = (h.a.abs() * 0.01).max(0.01);
                ui.add(egui::DragValue::new(&mut h.a).range(-1e6..=1e6).speed(speed).suffix(format!(" {unit}")));
                if h.rule == Rule::Between {
                    ui.label("to");
                    ui.add(egui::DragValue::new(&mut h.b).range(-1e6..=1e6).speed(speed).suffix(format!(" {unit}")));
                }
                ui.color_edit_button_srgb(&mut h.colour);
                if ui.small_button("Remove").clicked() {
                    remove = Some(k);
                }
            });
        }
        if let Some(k) = remove {
            self.highlights.remove(k);
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button("+ Highlight").on_hover_text("Pick out values below, at least or between levels in a colour").clicked() {
                let colour = NEW_COLOURS[self.highlights.len() % NEW_COLOURS.len()];
                let rule = match self.highlights.len() {
                    0 => Rule::Below,
                    1 => Rule::Above,
                    _ => Rule::Between,
                };
                self.highlights.push(Highlight { rule, colour, ..Default::default() });
            }
            if !self.highlights.is_empty() {
                ui.checkbox(&mut self.fill_cells, "Fill the highlighted cells")
                    .on_hover_text("Colour the whole cell, not only its value");
            }
        });
    }
}

/// Values in `text`, separated by commas, semicolons or spaces; sorted, without repeats.
pub fn parse_levels(text: &str) -> Vec<f64> {
    let mut v: Vec<f64> = text
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter_map(|s| s.trim().parse::<f64>().ok())
        .filter(|x| x.is_finite())
        .collect();
    v.sort_by(f64::total_cmp);
    v.dedup();
    v
}

/// A round step (1, 2, 2.5 or 5 × a power of ten) giving about `count` steps over `span`.
pub fn nice_step(span: f64, count: usize) -> f64 {
    let raw = span / count.max(1) as f64;
    if !(raw.is_finite() && raw > 0.0) {
        return 1.0;
    }
    let mag = 10f64.powf(raw.log10().floor());
    [1.0, 2.0, 2.5, 5.0, 10.0].iter().map(|m| m * mag).find(|s| *s >= raw * 0.999).unwrap_or(10.0 * mag)
}

/// Round values strictly between `min` and `max`, about six to eight of them.
pub fn auto_levels(min: f64, max: f64) -> Vec<f64> {
    if !(min.is_finite() && max.is_finite() && max > min) {
        return Vec::new();
    }
    let step = nice_step(max - min, 8);
    let mut k = (min / step).floor() as i64 + 1;
    let mut out = Vec::new();
    while out.len() < 50 {
        let v = k as f64 * step;
        if v >= max {
            break;
        }
        if v > min {
            out.push(v);
        }
        k += 1;
    }
    out
}

/// A value as a short label: at most three decimals, trailing zeros removed.
pub fn label(v: f64) -> String {
    let s = format!("{v:.3}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.to_string() }
}

/// The lowest and highest points, as (i, j).
pub fn min_max_points(r: &GridResult) -> Option<((usize, usize), (usize, usize))> {
    let mut lo: Option<(f64, usize)> = None;
    let mut hi: Option<(f64, usize)> = None;
    for (k, &v) in r.values.iter().enumerate() {
        if !v.is_finite() {
            continue;
        }
        if lo.is_none_or(|(m, _)| v < m) {
            lo = Some((v, k));
        }
        if hi.is_none_or(|(m, _)| v > m) {
            hi = Some((v, k));
        }
    }
    let at = |k: usize| (k % r.nu, k / r.nu);
    Some((at(lo?.1), at(hi?.1)))
}

/// A point where an iso-line crosses the side between two neighbouring points:
/// (0, i, j) is the side from (i, j) to (i + 1, j), (1, i, j) from (i, j) to (i, j + 1).
type Side = (u8, usize, usize);

/// Iso-lines of `r` at `level`, as polylines in point coordinates: (x, y) = (i, j)
/// is calculation point (i, j). A closed line ends where it starts.
pub fn contours(r: &GridResult, level: f64) -> Vec<Vec<(f64, f64)>> {
    let (nu, nv) = (r.nu, r.nv);
    if nu < 2 || nv < 2 || r.values.len() < nu * nv {
        return Vec::new();
    }
    let v = |i: usize, j: usize| r.values[j * nu + i];
    let mut where_at: HashMap<Side, (f64, f64)> = HashMap::new();
    let mut crossing = |s: Side| -> Side {
        where_at.entry(s).or_insert_with(|| {
            let (k, i, j) = s;
            let (a, b, (x0, y0), (x1, y1)) = if k == 0 {
                (v(i, j), v(i + 1, j), (i as f64, j as f64), ((i + 1) as f64, j as f64))
            } else {
                (v(i, j), v(i, j + 1), (i as f64, j as f64), (i as f64, (j + 1) as f64))
            };
            let t = if (b - a).abs() > 1e-12 { ((level - a) / (b - a)).clamp(0.0, 1.0) } else { 0.5 };
            (x0 + (x1 - x0) * t, y0 + (y1 - y0) * t)
        });
        s
    };
    let mut segments: Vec<(Side, Side)> = Vec::new();
    for j in 0..nv - 1 {
        for i in 0..nu - 1 {
            let (a, b, c, d) = (v(i, j), v(i + 1, j), v(i + 1, j + 1), v(i, j + 1));
            if !(a.is_finite() && b.is_finite() && c.is_finite() && d.is_finite()) {
                continue;
            }
            let ins = |x: f64| x >= level;
            let code = (ins(a) as u8) | (ins(b) as u8) << 1 | (ins(c) as u8) << 2 | (ins(d) as u8) << 3;
            // Sides: bottom a–b, right b–c, top d–c, left a–d.
            let (bottom, right, top, left) = ((0, i, j), (1, i + 1, j), (0, i, j + 1), (1, i, j));
            let pairs: &[(Side, Side)] = match code {
                0 | 15 => &[],
                1 | 14 => &[(left, bottom)],
                2 | 13 => &[(bottom, right)],
                3 | 12 => &[(left, right)],
                4 | 11 => &[(right, top)],
                6 | 9 => &[(bottom, top)],
                7 | 8 => &[(left, top)],
                // Saddles: the centre decides which corners are joined.
                5 | 10 => {
                    let centre_in = ins((a + b + c + d) / 4.0);
                    // With a and c inside (5) and the centre inside, a and c join, so b and d are cut off.
                    if (code == 5) == centre_in {
                        &[(bottom, right), (top, left)]
                    } else {
                        &[(left, bottom), (right, top)]
                    }
                }
                _ => &[],
            };
            for &(p, q) in pairs {
                segments.push((crossing(p), crossing(q)));
            }
        }
    }
    // Join the pieces into lines through the sides they share.
    let mut by_side: HashMap<Side, Vec<usize>> = HashMap::new();
    for (k, &(p, q)) in segments.iter().enumerate() {
        by_side.entry(p).or_default().push(k);
        by_side.entry(q).or_default().push(k);
    }
    let mut used = vec![false; segments.len()];
    let mut lines = Vec::new();
    for start in 0..segments.len() {
        if used[start] {
            continue;
        }
        used[start] = true;
        let mut chain: Vec<Side> = vec![segments[start].0, segments[start].1];
        for forward in [true, false] {
            loop {
                let end = if forward { *chain.last().unwrap() } else { chain[0] };
                let next = by_side.get(&end).and_then(|ks| ks.iter().copied().find(|&k| !used[k]));
                let Some(k) = next else { break };
                used[k] = true;
                let (p, q) = segments[k];
                let other = if p == end { q } else { p };
                if forward { chain.push(other) } else { chain.insert(0, other) }
            }
        }
        lines.push(chain.iter().map(|s| where_at[s]).collect());
    }
    lines
}

/// Draw iso-lines, values and the lowest/highest marks for `r` over its false
/// colours (when shown). `at(x, y)` takes point coordinates to the screen; `ink`
/// is the text colour of the view, used when there are no false colours.
#[allow(clippy::too_many_arguments)]
pub fn draw(
    painter: &Painter,
    d: &Display,
    r: &GridResult,
    max: f64,
    decimals: usize,
    at: &dyn Fn(f64, f64) -> Pos2,
    ink: Color32,
    font_size: f32,
) {
    let max = max.max(1e-9);
    let on_colours = d.colours;
    let text_ink = if on_colours { Color32::BLACK } else { ink };
    let mut placed: Vec<Rect> = Vec::new();
    // Lowest and highest first, so value labels keep clear of them.
    let marks = if d.min_max { min_max_points(r) } else { None };
    let font = FontId::monospace(font_size);
    if let Some((lo, hi)) = marks {
        for ((i, j), colour) in [(lo, MIN_COLOUR), (hi, MAX_COLOUR)] {
            let p = at(i as f64, j as f64);
            let t = format!("{:.decimals$}", r.at(i, j));
            let galley = painter.layout_no_wrap(t, FontId::monospace(font_size + 1.0), Color32::BLACK);
            let rect = Rect::from_center_size(p, galley.size() + Vec2::new(6.0, 3.0));
            painter.rect_filled(rect, 2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 235));
            painter.rect_stroke(rect, 2.0, Stroke::new(2.0, colour), egui::StrokeKind::Middle);
            painter.galley(rect.center() - galley.size() / 2.0, galley, Color32::BLACK);
            placed.push(rect.expand(2.0));
        }
    }
    if d.lines {
        let levels = d.levels(r.stats.min, r.stats.max);
        let line_ink = if on_colours { Color32::from_gray(25) } else { ink };
        let label_font = FontId::proportional((font_size).clamp(9.0, 12.0));
        for &level in &levels {
            let colour = if on_colours || d.black_lines { line_ink } else { crate::plan::false_colour((level / max).min(1.0)) };
            let stroke = Stroke::new(if on_colours { 1.2 } else { 1.6 }, colour);
            for line in contours(r, level) {
                let pts: Vec<Pos2> = line.iter().map(|&(x, y)| at(x, y)).collect();
                if pts.len() < 2 {
                    continue;
                }
                painter.add(Shape::line(pts.clone(), stroke));
                // Label the line half way along, if it is long enough and the spot is free.
                let lengths: Vec<f32> = pts.windows(2).map(|w| w[0].distance(w[1])).collect();
                let total: f32 = lengths.iter().sum();
                if total < 70.0 {
                    continue;
                }
                let mut left = total / 2.0;
                let mut spot = pts[0];
                for (k, l) in lengths.iter().enumerate() {
                    if left <= *l {
                        spot = pts[k] + (pts[k + 1] - pts[k]) * (left / l.max(1e-6));
                        break;
                    }
                    left -= l;
                }
                let galley = painter.layout_no_wrap(label(level), label_font.clone(), Color32::BLACK);
                let rect = Rect::from_center_size(spot, galley.size() + Vec2::new(4.0, 1.0));
                if placed.iter().any(|p| p.intersects(rect)) {
                    continue;
                }
                painter.rect_filled(rect, 2.0, Color32::from_rgba_unmultiplied(255, 255, 255, 220));
                painter.galley(rect.center() - galley.size() / 2.0, galley, Color32::BLACK);
                placed.push(rect.expand(3.0));
            }
        }
    }
    if d.values {
        // Space the values so they do not overlap: every point, or every second, third…
        let o = at(0.0, 0.0);
        let (du, dv) = (at(1.0, 0.0).distance(o), at(0.0, 1.0).distance(o));
        let sample = format!("{:.decimals$}", r.stats.max);
        let w = painter.layout_no_wrap(sample, font.clone(), text_ink).size();
        // Points along u may run up the screen (a turned grid): allow for both directions.
        let step = |d: f32| -> usize { if d <= 0.0 { usize::MAX } else { ((w.x.max(w.y * 2.0) + 6.0) / d).ceil().max(1.0) as usize } };
        let (su, sv) = (step(du), step(dv).max(((w.y + 4.0) / dv.max(1e-6)).ceil() as usize));
        if su < r.nu.max(2) * 4 && sv < r.nv.max(2) * 4 {
            let (off_u, off_v) = ((r.nu - 1) % su / 2, (r.nv - 1) % sv / 2);
            for j in (off_v..r.nv).step_by(sv) {
                for i in (off_u..r.nu).step_by(su) {
                    let value = r.at(i, j);
                    if !value.is_finite() || marks.is_some_and(|(lo, hi)| (i, j) == lo || (i, j) == hi) {
                        continue;
                    }
                    let p = at(i as f64, j as f64);
                    let colour = d.value_ink(value, max, ink);
                    let galley = painter.layout_no_wrap(format!("{value:.decimals$}"), font.clone(), colour);
                    let rect = Rect::from_center_size(p, galley.size());
                    if placed.iter().any(|q| q.intersects(rect)) {
                        continue;
                    }
                    painter.galley(rect.center() - galley.size() / 2.0, galley, colour);
                }
            }
        }
    }
}

/// One line telling what the marks mean, for under a view; None when nothing needs saying.
pub fn key(d: &Display, unit: &str) -> Option<String> {
    let mut parts = Vec::new();
    if d.min_max {
        parts.push("blue box: lowest, red box: highest".to_string());
    }
    if d.lines {
        parts.push(format!("iso-lines in {unit}"));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The highlights in use, as (colour, what it picks out).
pub fn swatches(d: &Display, unit: &str) -> Vec<(Color32, String)> {
    d.highlights.iter().filter(|h| h.on).map(|h| (h.colour(), h.describe(unit))).collect()
}

/// Draw the highlight swatches in a row from `at` (bottom left); returns the height used.
pub fn draw_swatches(painter: &Painter, d: &Display, unit: &str, at: Pos2, text: Color32) -> f32 {
    let items = swatches(d, unit);
    if items.is_empty() {
        return 0.0;
    }
    let font = FontId::proportional(11.0);
    let mut x = at.x;
    for (colour, what) in items {
        let r = Rect::from_min_size(Pos2::new(x, at.y - 11.0), Vec2::new(11.0, 11.0));
        painter.rect_filled(r, 2.0, colour);
        let g = painter.layout_no_wrap(what, font.clone(), text);
        let w = g.size().x;
        painter.galley(Pos2::new(x + 15.0, at.y - g.size().y), g, text);
        x += 15.0 + w + 14.0;
    }
    16.0
}

/// Colour of the preview lines while placing a luminaire.
pub const PREVIEW_COLOUR: Color32 = Color32::from_rgb(200, 0, 170);

/// Iso-lines of `r` as dashed preview lines, labelled like the others.
pub fn draw_preview(painter: &Painter, levels: &[f64], r: &GridResult, at: &dyn Fn(f64, f64) -> Pos2) {
    let stroke = Stroke::new(2.0, PREVIEW_COLOUR);
    let font = FontId::proportional(11.0);
    let mut placed: Vec<Rect> = Vec::new();
    for &level in levels {
        for line in contours(r, level) {
            let pts: Vec<Pos2> = line.iter().map(|&(x, y)| at(x, y)).collect();
            if pts.len() < 2 {
                continue;
            }
            painter.extend(Shape::dashed_line(&pts, stroke, 6.0, 4.0));
            let total: f32 = pts.windows(2).map(|w| w[0].distance(w[1])).sum();
            if total < 70.0 {
                continue;
            }
            // Label at the point nearest a quarter of the way along, away from the main labels.
            let mut left = total / 4.0;
            let mut spot = pts[0];
            for w in pts.windows(2) {
                let l = w[0].distance(w[1]);
                if left <= l {
                    spot = w[0] + (w[1] - w[0]) * (left / l.max(1e-6));
                    break;
                }
                left -= l;
            }
            let g = painter.layout_no_wrap(label(level), font.clone(), Color32::WHITE);
            let rect = Rect::from_center_size(spot, g.size() + Vec2::new(4.0, 1.0));
            if placed.iter().any(|p| p.intersects(rect)) {
                continue;
            }
            painter.rect_filled(rect, 2.0, PREVIEW_COLOUR);
            painter.galley(rect.center() - g.size() / 2.0, g, Color32::WHITE);
            placed.push(rect.expand(3.0));
        }
    }
}

/// `base` plus `extra`, point by point; points left out of either stay out.
pub fn add_grids(base: Option<&GridResult>, extra: &GridResult) -> GridResult {
    let values: Vec<f64> = match base.filter(|b| b.nu == extra.nu && b.nv == extra.nv) {
        Some(b) => b.values.iter().zip(&extra.values).map(|(a, e)| a + e).collect(),
        None => extra.values.clone(),
    };
    GridResult { stats: calc::Stats::of(&values), values, nu: extra.nu, nv: extra.nv }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(nu: usize, nv: usize, f: impl Fn(f64, f64) -> f64) -> GridResult {
        let values: Vec<f64> = (0..nv).flat_map(|j| (0..nu).map(move |i| (i, j))).map(|(i, j)| f(i as f64, j as f64)).collect();
        let stats = calc::Stats::of(&values);
        GridResult { values, nu, nv, stats }
    }

    #[test]
    fn round_steps() {
        assert_eq!(nice_step(600.0, 6), 100.0);
        assert_eq!(nice_step(130.0, 6), 25.0);
        assert_eq!(nice_step(9.0, 6), 2.0);
        assert_eq!(auto_levels(120.0, 730.0), vec![200.0, 300.0, 400.0, 500.0, 600.0, 700.0]);
        assert!(auto_levels(5.0, 5.0).is_empty());
        assert_eq!(parse_levels("500, 100;300 300 x"), vec![100.0, 300.0, 500.0]);
        assert_eq!(label(2.50), "2.5");
        assert_eq!(label(300.0), "300");
    }

    #[test]
    fn a_ramp_gives_one_straight_line_where_the_value_is_met() {
        // Value = 100 × i: the 250 line runs up the grid at i = 2.5.
        let r = grid(6, 5, |i, _| 100.0 * i);
        let lines = contours(&r, 250.0);
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].len(), 5);
        assert!(lines[0].iter().all(|&(x, _)| (x - 2.5).abs() < 1e-9));
    }

    #[test]
    fn a_hill_gives_a_closed_ring_at_the_right_distance() {
        // A cone: value falls by 1 per point from 10 at the centre; the 7 line is a ring of radius 3.
        let r = grid(21, 21, |i, j| 10.0 - ((i - 10.0).powi(2) + (j - 10.0).powi(2)).sqrt());
        let lines = contours(&r, 7.0);
        assert_eq!(lines.len(), 1);
        let ring = &lines[0];
        assert_eq!(ring.first(), ring.last(), "the ring closes");
        for &(x, y) in ring {
            let d = ((x - 10.0).powi(2) + (y - 10.0).powi(2)).sqrt();
            assert!((d - 3.0).abs() < 0.2, "point at distance {d}");
        }
    }

    #[test]
    fn highlights_pick_out_values_and_the_first_rule_wins() {
        let red = Highlight { rule: Rule::Below, a: 300.0, colour: [200, 0, 0], ..Default::default() };
        let green = Highlight { rule: Rule::Above, a: 500.0, colour: [0, 160, 0], ..Default::default() };
        // Written the wrong way round: from 500 to 300 still means 300 up to 500.
        let amber = Highlight { rule: Rule::Between, a: 500.0, b: 300.0, colour: [240, 150, 0], ..Default::default() };
        let d = Display { highlights: vec![red.clone(), green.clone(), amber.clone()], ..Default::default() };
        assert_eq!(d.highlight(299.9), Some(red.colour()));
        assert_eq!(d.highlight(300.0), Some(amber.colour()));
        assert_eq!(d.highlight(499.9), Some(amber.colour()));
        assert_eq!(d.highlight(500.0), Some(green.colour()));
        assert_eq!(amber.describe("lx"), "300 to 500 lx");
        // Switched off: no colour; values take the view's ink.
        let off = Display { highlights: vec![Highlight { on: false, ..red.clone() }], colours: false, ..Default::default() };
        assert_eq!(off.highlight(10.0), None);
        assert_eq!(off.value_ink(10.0, 100.0, Color32::GRAY), Color32::GRAY);
        // Filled cells take the highlight colour, and their value is written in black or white on it.
        let filled = Display { highlights: vec![red], fill_cells: true, ..Default::default() };
        assert_eq!(filled.cell_fill(100.0, 600.0), Some(Color32::from_rgb(200, 0, 0)));
        assert_eq!(filled.value_ink(100.0, 600.0, Color32::GRAY), Color32::WHITE);
        assert_eq!(filled.cell_fill(400.0, 600.0), Some(crate::plan::false_colour(400.0 / 600.0)));
    }

    #[test]
    fn grids_add_point_by_point() {
        let a = grid(3, 2, |i, _| i);
        let mut b = grid(3, 2, |_, j| 10.0 * j);
        b.values[1] = f64::NAN;
        let s = add_grids(Some(&a), &b);
        assert_eq!(s.values[0], 0.0);
        assert!(s.values[1].is_nan());
        assert_eq!(s.values[5], 12.0);
        assert_eq!(add_grids(None, &b).values[5], 10.0);
    }

    #[test]
    fn points_left_out_break_the_line() {
        let mut r = grid(6, 5, |i, _| 100.0 * i);
        r.values[2 * 6 + 2] = f64::NAN;
        let lines = contours(&r, 250.0);
        assert_eq!(lines.len(), 2, "the line stops either side of the missing point");
        assert_eq!(min_max_points(&r), Some(((0, 0), (5, 0))));
    }
}
