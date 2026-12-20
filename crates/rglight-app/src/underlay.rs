//! A DXF floor plan shown behind the plan view, and rooms taken from it.

use crate::app::Room;
use crate::room::RoomShape;
use eframe::egui::{self, Color32, Painter, Pos2, Rect, RichText, Shape, Stroke};
use glam::DVec2;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::Arc;

/// The drawing's linework, relative to its lower-left corner, in drawing units.
#[derive(Default, Debug)]
pub struct PlanData {
    pub layers: Vec<String>,
    pub paths: Vec<PlanPath>,
    /// Block chains the paths came from (outermost first, joined by "/").
    pub blocks: Vec<String>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct PlanPath {
    pub layer: u32,
    pub closed: bool,
    pub points: Vec<[f32; 2]>,
    /// Index into the data's blocks, when the path was drawn from a block.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub block: Option<u32>,
    /// Lower-left and upper-right corners, for skipping paths outside the view.
    #[serde(skip)]
    pub bounds: [[f32; 2]; 2],
}

impl PlanPath {
    fn new(layer: u32, closed: bool, points: Vec<[f32; 2]>, block: Option<u32>) -> Self {
        let mut p = Self { layer, closed, points, block, bounds: [[0.0; 2]; 2] };
        p.update_bounds();
        p
    }

    fn update_bounds(&mut self) {
        let mut lo = [f32::MAX; 2];
        let mut hi = [f32::MIN; 2];
        for q in &self.points {
            lo = [lo[0].min(q[0]), lo[1].min(q[1])];
            hi = [hi[0].max(q[0]), hi[1].max(q[1])];
        }
        self.bounds = [lo, hi];
    }
}

#[derive(Serialize, Deserialize)]
struct PlanDataFile {
    layers: Vec<String>,
    paths: Vec<PlanPath>,
    #[serde(default)]
    blocks: Vec<String>,
}

/// Drawing data shared by every undo step: it is never copied, and two rooms have the
/// same drawing only if they share it.
#[derive(Clone, Default, Debug)]
pub struct Shared(pub Arc<PlanData>);

impl PartialEq for Shared {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Serialize for Shared {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        #[derive(Serialize)]
        struct Out<'a> {
            layers: &'a [String],
            paths: &'a [PlanPath],
            blocks: &'a [String],
        }
        Out { layers: &self.0.layers, paths: &self.0.paths, blocks: &self.0.blocks }.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Shared {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut f = PlanDataFile::deserialize(d)?;
        for p in &mut f.paths {
            p.update_bounds();
        }
        Ok(Shared(Arc::new(PlanData { layers: f.layers, paths: f.paths, blocks: f.blocks })))
    }
}

/// A floor plan placed in the room's coordinates.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Underlay {
    pub file_name: String,
    pub data: Shared,
    /// Metres per drawing unit.
    pub unit: f64,
    /// Where the drawing's lower-left corner lies in the room (m).
    pub offset: [f64; 2],
    /// Shown layers, one per entry in the data's layers.
    pub visible: Vec<bool>,
    pub show: bool,
}

impl Default for Underlay {
    fn default() -> Self {
        Self { file_name: String::new(), data: Shared::default(), unit: 0.001, offset: [0.0; 2], visible: Vec::new(), show: true }
    }
}

/// The drawing units a user can choose.
const UNITS: [(f64, &str); 5] = [(0.001, "mm"), (0.01, "cm"), (1.0, "m"), (0.0254, "inches"), (0.3048, "feet")];

impl Underlay {
    /// A floor plan from a DXF drawing, with messages about it.
    pub fn from_drawing(file_name: String, d: &cad::Drawing) -> (Self, Vec<String>) {
        let mut notes = d.warnings.clone();
        // The corner of the shown layers (a hidden construction line far away would move it).
        let shown = cad::Drawing {
            paths: d.paths.iter().filter(|p| d.layers[p.layer].visible).cloned().collect(),
            ..Default::default()
        };
        let (lo, hi) = shown.bounds().or(d.bounds()).unwrap_or(([0.0; 2], [0.0; 2]));
        let span = (hi[0] - lo[0]).max(hi[1] - lo[1]);
        let unit = match d.units.metres() {
            Some(m) => m,
            None => {
                let guess = cad::Units::guess(span);
                notes.push(format!(
                    "the drawing does not say its units; assumed {} (change them under Floor plan if the size is wrong)",
                    guess.name()
                ));
                guess.metres().unwrap_or(1.0)
            }
        };
        let paths = d
            .paths
            .iter()
            .map(|p| {
                let pts = p.points.iter().map(|q| [(q[0] - lo[0]) as f32, (q[1] - lo[1]) as f32]).collect();
                PlanPath::new(p.layer as u32, p.closed, pts, p.block.map(|b| b as u32))
            })
            .collect();
        let data = PlanData { layers: d.layers.iter().map(|l| l.name.clone()).collect(), paths, blocks: d.blocks.clone() };
        let visible = d.layers.iter().map(|l| l.visible).collect();
        (Self { file_name, data: Shared(Arc::new(data)), unit, offset: [0.0; 2], visible, show: true }, notes)
    }

    pub fn to_world(&self, p: [f32; 2]) -> DVec2 {
        DVec2::new(self.offset[0] + p[0] as f64 * self.unit, self.offset[1] + p[1] as f64 * self.unit)
    }

    fn layer_shown(&self, layer: u32) -> bool {
        self.visible.get(layer as usize).copied().unwrap_or(true)
    }

    fn shown_paths(&self) -> impl Iterator<Item = &PlanPath> {
        self.data.0.paths.iter().filter(|p| self.layer_shown(p.layer))
    }

    pub fn point_count(&self) -> usize {
        self.data.0.paths.iter().map(|p| p.points.len()).sum()
    }

    /// Corners of the shown linework in the room (m).
    pub fn bounds(&self) -> Option<(DVec2, DVec2)> {
        let mut it = self.shown_paths();
        let first = it.next()?;
        let (mut lo, mut hi) = (first.bounds[0], first.bounds[1]);
        for p in it {
            lo = [lo[0].min(p.bounds[0][0]), lo[1].min(p.bounds[0][1])];
            hi = [hi[0].max(p.bounds[1][0]), hi[1].max(p.bounds[1][1])];
        }
        Some((self.to_world(lo), self.to_world(hi)))
    }

    fn path_box(&self, p: &PlanPath) -> (DVec2, DVec2) {
        (self.to_world(p.bounds[0]), self.to_world(p.bounds[1]))
    }

    /// The smallest closed outline in the drawing around `w`.
    pub fn closed_outline_at(&self, w: DVec2) -> Option<Vec<DVec2>> {
        self.shown_paths()
            .filter(|p| p.closed && p.points.len() >= 3)
            .filter(|p| {
                let (lo, hi) = self.path_box(p);
                w.cmpge(lo).all() && w.cmple(hi).all()
            })
            .map(|p| p.points.iter().map(|&q| self.to_world(q)).collect::<Vec<_>>())
            .filter(|pts| contains(pts, w))
            .min_by(|a, b| area(a).abs().total_cmp(&area(b).abs()))
    }

    /// The nearest drawing corner within `tol` (m) of `w`; failing that, the nearest point
    /// on a line within half of `tol`.
    pub fn snap(&self, w: DVec2, tol: f64) -> Option<(DVec2, bool)> {
        let mut best: Option<(f64, DVec2)> = None;
        let near = |p: &PlanPath| {
            let (lo, hi) = self.path_box(p);
            w.cmpge(lo - tol).all() && w.cmple(hi + tol).all()
        };
        for p in self.shown_paths().filter(|p| near(p)) {
            for &q in &p.points {
                let q = self.to_world(q);
                let d = q.distance(w);
                if d <= tol && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, q));
                }
            }
        }
        if let Some((_, q)) = best {
            return Some((q, true));
        }
        let tol = tol / 2.0;
        for p in self.shown_paths().filter(|p| near(p)) {
            let n = p.points.len();
            let segments = if p.closed { n } else { n - 1 };
            for k in 0..segments {
                let (a, b) = (self.to_world(p.points[k]), self.to_world(p.points[(k + 1) % n]));
                let ab = b - a;
                let t = if ab.length_squared() > 0.0 { ((w - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
                let q = a + ab * t;
                let d = q.distance(w);
                if d <= tol && best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, q));
                }
            }
        }
        best.map(|(_, q)| (q, false))
    }

    /// Draws the shown linework.
    /// Windows in the drawing along the walls of `outline` (the room, in m): for each one,
    /// (wall, start, end) measured along the wall from its first corner. A path counts as
    /// a window when its layer or one of its blocks is named like one (WINDOW, A-GLAZ,
    /// FENSTER, …) and all of it lies within `WALL_BAND` of one wall.
    pub fn find_windows(&self, outline: &[DVec2]) -> Vec<(usize, f64, f64)> {
        let d = &self.data.0;
        let n = outline.len();
        if n < 3 {
            return Vec::new();
        }
        let window_layer: Vec<bool> = d.layers.iter().map(|l| is_window_name(l)).collect();
        let window_block: Vec<bool> = d.blocks.iter().map(|b| is_window_name(b)).collect();
        let mut spans: Vec<Vec<(f64, f64)>> = vec![Vec::new(); n];
        for p in self.shown_paths() {
            let named = window_layer.get(p.layer as usize).copied().unwrap_or(false)
                || p.block.is_some_and(|b| window_block.get(b as usize).copied().unwrap_or(false));
            if !named {
                continue;
            }
            let pts: Vec<DVec2> = p.points.iter().map(|&q| self.to_world(q)).collect();
            // The wall every point lies close to, with the farthest point's distance.
            let mut best: Option<(f64, usize, f64, f64)> = None;
            for k in 0..n {
                let (a, b) = (outline[k], outline[(k + 1) % n]);
                let len = a.distance(b);
                if len < 1e-6 {
                    continue;
                }
                let dir = (b - a) / len;
                let (mut far, mut t0, mut t1) = (0.0f64, f64::MAX, f64::MIN);
                for &q in &pts {
                    let t = (q - a).dot(dir);
                    far = far.max((q - a).perp_dot(dir).abs());
                    t0 = t0.min(t);
                    t1 = t1.max(t);
                }
                if far <= WALL_BAND && t0 >= -END_TOLERANCE && t1 <= len + END_TOLERANCE && best.is_none_or(|b| far < b.0) {
                    best = Some((far, k, t0.max(0.0), t1.min(len)));
                }
            }
            if let Some((_, k, t0, t1)) = best
                && t1 > t0
            {
                spans[k].push((t0, t1));
            }
        }
        let mut out = Vec::new();
        for (k, mut s) in spans.into_iter().enumerate() {
            s.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut merged: Vec<(f64, f64)> = Vec::new();
            for (a, b) in s {
                match merged.last_mut() {
                    Some(last) if a <= last.1 + MERGE_GAP => last.1 = last.1.max(b),
                    _ => merged.push((a, b)),
                }
            }
            out.extend(merged.into_iter().filter(|(a, b)| b - a >= MIN_WINDOW).map(|(a, b)| (k, a, b)));
        }
        out
    }

    /// Shown paths overlapping the box `view` (m), as (closed, points in m).
    pub fn paths_in(&self, view: (DVec2, DVec2)) -> impl Iterator<Item = (bool, Vec<DVec2>)> + '_ {
        self.shown_paths()
            .filter(move |p| {
                let (lo, hi) = self.path_box(p);
                !(hi.x < view.0.x || hi.y < view.0.y || lo.x > view.1.x || lo.y > view.1.y)
            })
            .map(|p| (p.closed, p.points.iter().map(|&q| self.to_world(q)).collect()))
    }

    pub fn draw(&self, painter: &Painter, to_screen: &dyn Fn(f64, f64) -> Pos2, view: (DVec2, DVec2), colour: Color32) {
        let stroke = Stroke::new(1.0, colour);
        for p in self.shown_paths() {
            let (lo, hi) = self.path_box(p);
            if hi.x < view.0.x || hi.y < view.0.y || lo.x > view.1.x || lo.y > view.1.y {
                continue;
            }
            let pts: Vec<Pos2> = p.points.iter().map(|&q| {
                let w = self.to_world(q);
                to_screen(w.x, w.y)
            }).collect();
            painter.add(if p.closed { Shape::closed_line(pts, stroke) } else { Shape::line(pts, stroke) });
        }
    }
}

/// How far window linework may lie from the wall line (m): walls up to about 0.5 m thick.
const WALL_BAND: f64 = 0.6;
/// How far past a wall's ends a window may reach (m), at corners.
const END_TOLERANCE: f64 = 0.3;
/// Pieces of one window closer than this along the wall are joined (m).
const MERGE_GAP: f64 = 0.05;
const MIN_WINDOW: f64 = 0.25;

/// True for a layer or block name that marks windows, in several languages: a word
/// starting WIN (WINDOW, WIN1500), GLAZ or GLAS, or the German, French, Spanish, Italian,
/// Dutch and Scandinavian words for window.
pub fn is_window_name(name: &str) -> bool {
    const STARTS: [&str; 10] = ["WIN", "GLAZ", "GLAS", "FENST", "FENET", "FENÊT", "VENTAN", "FINESTR", "RAAM", "VINDU"];
    let upper = name.to_uppercase();
    upper
        .split(|c: char| !c.is_alphanumeric())
        .any(|w| STARTS.iter().any(|s| w.starts_with(s)) || w.starts_with("FÖNST") || w.starts_with("FONST"))
}

/// Signed area (positive anticlockwise).
fn area(pts: &[DVec2]) -> f64 {
    let n = pts.len();
    (0..n).map(|k| pts[k].perp_dot(pts[(k + 1) % n])).sum::<f64>() / 2.0
}

/// Even-odd point-in-polygon test.
fn contains(pts: &[DVec2], w: DVec2) -> bool {
    let n = pts.len();
    let mut inside = false;
    for k in 0..n {
        let (a, b) = (pts[k], pts[(k + 1) % n]);
        if (a.y > w.y) != (b.y > w.y) && w.x < a.x + (w.y - a.y) / (b.y - a.y) * (b.x - a.x) {
            inside = !inside;
        }
    }
    inside
}

/// Corners for a room outline: repeated points and corners on a straight line removed.
pub fn clean_outline(pts: &[DVec2]) -> Vec<DVec2> {
    let mut out: Vec<DVec2> = Vec::with_capacity(pts.len());
    for &p in pts {
        if out.last().is_none_or(|q| q.distance(p) > 1e-3) {
            out.push(p);
        }
    }
    while out.len() > 2 && out[0].distance(out[out.len() - 1]) <= 1e-3 {
        out.pop();
    }
    // Drop corners where the outline runs straight on (within 1 mm of the line).
    let mut changed = true;
    while changed && out.len() > 3 {
        changed = false;
        let n = out.len();
        for k in 0..n {
            let (a, b, c) = (out[(k + n - 1) % n], out[k], out[(k + 1) % n]);
            let ac = c - a;
            if ac.length() > 0.0 && ((b - a).perp_dot(ac) / ac.length()).abs() < 1e-3 && (b - a).dot(c - b) >= 0.0 {
                out.remove(k);
                changed = true;
                break;
            }
        }
    }
    out
}

/// Makes `pts` the room's outline. The room is moved so its lower-left corner is at
/// (0, 0), and the floor plan with it. Returns a message for the log.
pub fn use_as_room(room: &mut Room, pts: &[DVec2]) -> Result<String, String> {
    let pts = clean_outline(pts);
    if pts.len() < 3 {
        return Err("an outline needs at least three corners".into());
    }
    let checked = calc::geometry::validate_outline(&pts)?;
    let lo = checked.iter().fold(DVec2::splat(f64::INFINITY), |m, p| m.min(*p));
    let shifted: Vec<DVec2> = checked.iter().map(|p| *p - lo).collect();
    room.shape = RoomShape::Custom;
    room.outline_text = shifted.iter().map(|p| format!("{}, {}", round(p.x), round(p.y))).collect::<Vec<_>>().join("\n");
    if let Some(u) = &mut room.underlay {
        u.offset = [u.offset[0] - lo.x, u.offset[1] - lo.y];
    }
    Ok(format!("Room taken from the floor plan: {} corners, {:.2} m²", shifted.len(), area(&shifted).abs()))
}

/// Millimetre precision, without trailing zeros.
fn round(v: f64) -> String {
    let s = format!("{:.3}", (v * 1000.0).round() / 1000.0);
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" { "0".into() } else { s.into() }
}

/// What the floor-plan section of the room panel asked for.
pub enum PanelAction {
    None,
    Import,
    TakeRoom,
    FindWindows,
}

/// The "Floor plan (DXF)" section.
pub fn panel(ui: &mut egui::Ui, room: &mut Room) -> PanelAction {
    let mut action = PanelAction::None;
    let Some(u) = &mut room.underlay else {
        ui.label(RichText::new("Import a CAD floor plan (DXF) to trace the room from it and show it behind the plan.").weak().small());
        if ui.button("Import DXF floor plan…").clicked() {
            action = PanelAction::Import;
        }
        return action;
    };
    ui.label(format!("{} · {} points", u.file_name, u.point_count()));
    ui.horizontal(|ui| {
        ui.checkbox(&mut u.show, "Show on the plan");
        ui.label("Units");
        let name = UNITS.iter().find(|(m, _)| (m - u.unit).abs() < 1e-12).map_or("?", |(_, n)| n);
        egui::ComboBox::from_id_salt("underlay_units").width(70.0).selected_text(name).show_ui(ui, |ui| {
            for (m, n) in UNITS {
                ui.selectable_value(&mut u.unit, m, n);
            }
        });
    });
    if let Some((lo, hi)) = u.bounds() {
        let s = hi - lo;
        ui.label(RichText::new(format!("Drawing size {:.2} × {:.2} m", s.x, s.y)).weak().small());
    }
    let n = u.data.0.layers.len();
    u.visible.resize(n, true);
    egui::CollapsingHeader::new(format!("Layers ({} of {n} shown)", u.visible.iter().filter(|v| **v).count()))
        .id_salt("underlay_layers")
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("All").clicked() {
                    u.visible.iter_mut().for_each(|v| *v = true);
                }
                if ui.small_button("None").clicked() {
                    u.visible.iter_mut().for_each(|v| *v = false);
                }
            });
            egui::ScrollArea::vertical().max_height(180.0).id_salt("underlay_layer_list").show(ui, |ui| {
                for (k, name) in u.data.0.layers.iter().enumerate() {
                    ui.checkbox(&mut u.visible[k], name);
                }
            });
        });
    ui.horizontal(|ui| {
        if ui.button("Take room from plan").on_hover_text("Click inside a closed outline, or click the corners").clicked() {
            action = PanelAction::TakeRoom;
        }
        if ui
            .button("Find windows")
            .on_hover_text("Add a window for each window drawn along the room's walls (layer or block named WINDOW, GLAZ…)")
            .clicked()
        {
            action = PanelAction::FindWindows;
        }
    });
    ui.horizontal(|ui| {
        if ui.button("Replace…").clicked() {
            action = PanelAction::Import;
        }
        if ui.button("Remove").clicked() {
            room.underlay = None;
        }
    });
    action
}

/// Highlight for the outline under the pointer, or the corners being clicked.
pub fn draw_trace(painter: &Painter, pts: &[Pos2], next: Option<Pos2>, closing: bool, accent: Color32) {
    let stroke = Stroke::new(2.0, accent);
    if pts.len() >= 2 {
        painter.add(Shape::line(pts.to_vec(), stroke));
    }
    if let (Some(&last), Some(n)) = (pts.last(), next) {
        painter.add(Shape::dashed_line(&[last, if closing { pts[0] } else { n }], stroke, 6.0, 4.0));
    }
    for p in pts {
        painter.circle_filled(*p, 3.5, accent);
    }
    if closing {
        painter.circle_stroke(pts[0], 8.0, stroke);
    }
}

/// Fills an outline (any shape) faintly and strokes it.
pub fn draw_outline_highlight(painter: &Painter, pts: &[DVec2], to_screen: &dyn Fn(f64, f64) -> Pos2, accent: Color32) {
    for piece in calc::geometry::convex_pieces(&calc::geometry::validate_outline(pts).unwrap_or_else(|_| pts.to_vec())) {
        let s: Vec<Pos2> = piece.iter().map(|p| to_screen(p.x, p.y)).collect();
        painter.add(Shape::convex_polygon(s, accent.gamma_multiply(0.18), Stroke::NONE));
    }
    let s: Vec<Pos2> = pts.iter().map(|p| to_screen(p.x, p.y)).collect();
    painter.add(Shape::closed_line(s, Stroke::new(2.5, accent)));
}

/// The part of the world (m) visible in `rect`.
pub fn visible_world(rect: Rect, to_world: &dyn Fn(Pos2) -> DVec2) -> (DVec2, DVec2) {
    let (a, b) = (to_world(rect.left_bottom()), to_world(rect.right_top()));
    (a.min(b), a.max(b))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn drawing() -> cad::Drawing {
        // Units in millimetres; an outer wall with an inner room outline, and a line.
        let text = [
            "0", "SECTION", "2", "HEADER", "9", "$INSUNITS", "70", "4", "0", "ENDSEC",
            "0", "SECTION", "2", "ENTITIES",
            "0", "LWPOLYLINE", "8", "Walls", "70", "1",
            "10", "1000", "20", "1000", "10", "13000", "20", "1000", "10", "13000", "20", "9000", "10", "1000", "20", "9000",
            "0", "LWPOLYLINE", "8", "Rooms", "70", "1",
            "10", "1200", "20", "1200", "10", "5200", "20", "1200", "10", "7200", "20", "1200",
            "10", "7200", "20", "4200", "10", "1200", "20", "4200",
            "0", "LINE", "8", "Doors", "10", "7200", "20", "2000", "11", "8000", "21", "2800",
            "0", "ENDSEC", "0", "EOF",
        ]
        .join("\n");
        cad::read_dxf(text.as_bytes()).unwrap()
    }

    #[test]
    fn takes_the_smallest_closed_outline_and_moves_the_room_to_the_origin() {
        let (u, notes) = Underlay::from_drawing("plan.dxf".into(), &drawing());
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(u.unit, 0.001);
        let (lo, hi) = u.bounds().unwrap();
        assert!(lo.distance(DVec2::ZERO) < 1e-9 && hi.distance(DVec2::new(12.0, 8.0)) < 1e-6);
        // Inside the room outline (drawing 1200–7200 × 1200–4200, i.e. 0.2–6.2 × 0.2–3.2 m).
        let pick = u.closed_outline_at(DVec2::new(1.0, 1.0)).unwrap();
        assert_eq!(pick.len(), 5);
        assert!((area(&pick).abs() - 18.0).abs() < 1e-6);
        // Outside the room but inside the walls: the outer outline.
        assert!((area(&u.closed_outline_at(DVec2::new(10.0, 6.0)).unwrap()).abs() - 96.0).abs() < 1e-6);
        assert!(u.closed_outline_at(DVec2::new(20.0, 20.0)).is_none());

        let mut room = Room { underlay: Some(u), ..Room::default() };
        let msg = use_as_room(&mut room, &pick).unwrap();
        assert!(msg.contains("4 corners") && msg.contains("18.00 m²"), "{msg}");
        assert_eq!(room.shape, RoomShape::Custom);
        assert_eq!(room.outline_text, "0, 0\n6, 0\n6, 3\n0, 3");
        // The plan moved with the room: the room's corner (0.2, 0.2) is now at the origin.
        let u = room.underlay.as_ref().unwrap();
        assert!((u.offset[0] + 0.2).abs() < 1e-9 && (u.offset[1] + 0.2).abs() < 1e-9);
        assert!(u.closed_outline_at(DVec2::new(0.1, 0.1)).is_some());
    }

    #[test]
    fn window_names() {
        for yes in ["A-GLAZ", "WIN1500", "WINDOW-1200", "Windows", "A-GLAS-CURT", "Fenster", "FENÊTRES", "ventana", "Fönster", "Raam_120"] {
            assert!(is_window_name(yes), "{yes}");
        }
        for no in ["A-WALL", "A-DOOR", "TWIN-DESK", "0", ""] {
            assert!(!is_window_name(no), "{no}");
        }
    }

    #[test]
    fn finds_windows_by_layer_or_block_along_the_walls() {
        // Millimetres. An 8 × 6 m room inside a 250 mm wall; window symbols on a glazing
        // layer in the bottom wall, and a block named WINDOW-1200 on the wall layer in the
        // right wall. A glazed partition in the middle of the room and a desk along a wall
        // are not windows of the room.
        let mut text = vec![
            "0", "SECTION", "2", "HEADER", "9", "", "70", "4", "0", "ENDSEC",
            "0", "SECTION", "2", "BLOCKS",
            "0", "BLOCK", "2", "WINDOW-1200", "10", "0", "20", "0",
            "0", "LINE", "8", "0", "10", "0", "20", "0", "11", "1200", "21", "0",
            "0", "LINE", "8", "0", "10", "0", "20", "250", "11", "1200", "21", "250",
            "0", "ENDBLK", "0", "ENDSEC",
            "0", "SECTION", "2", "ENTITIES",
            "0", "LWPOLYLINE", "8", "A-WALL", "70", "1",
            "10", "-250", "20", "-250", "10", "8250", "20", "-250", "10", "8250", "20", "6250", "10", "-250", "20", "6250",
            "0", "INSERT", "8", "A-WALL", "2", "WINDOW-1200", "10", "8250", "20", "2000", "50", "90",
            "0", "LINE", "8", "A-GLAZ", "10", "4000", "20", "3000", "11", "6000", "21", "3000",
            "0", "LINE", "8", "A-FURN", "10", "0", "20", "5800", "11", "1600", "21", "5800",
        ];
        // Two pieces of one window (1.0–1.8 m and 1.8–2.5 m) and a second window (5.0–6.2 m).
        for (x0, x1) in [("1000", "1800"), ("1800", "2500"), ("5000", "6200")] {
            for y in ["0", "-125", "-250"] {
                text.extend(["0", "LINE", "8", "A-GLAZ", "10", x0, "20", y, "11", x1, "21", y]);
            }
        }
        text.extend(["0", "ENDSEC", "0", "EOF"]);
        let d = cad::read_dxf(text.join("\n").as_bytes()).unwrap();
        let (u, _) = Underlay::from_drawing("plan.dxf".into(), &d);
        // The drawing's corner (−250, −250) is at the room origin; the room's inner face is
        // 0.25–8.25 × 0.25–6.25 m.
        let room: Vec<DVec2> = [(0.25, 0.25), (8.25, 0.25), (8.25, 6.25), (0.25, 6.25)].iter().map(|&(x, y)| DVec2::new(x, y)).collect();
        let w = u.find_windows(&room);
        assert_eq!(w.len(), 3, "{w:?}");
        let near = |a: (usize, f64, f64), b: (usize, f64, f64)| a.0 == b.0 && (a.1 - b.1).abs() < 1e-6 && (a.2 - b.2).abs() < 1e-6;
        assert!(near(w[0], (0, 1.0, 2.5)) && near(w[1], (0, 5.0, 6.2)), "{w:?}");
        assert!(near(w[2], (1, 2.0, 3.2)), "{w:?}");
        // Hiding the glazing layer leaves only the block.
        let mut hidden = u.clone();
        let k = hidden.data.0.layers.iter().position(|l| l == "A-GLAZ").unwrap();
        hidden.visible[k] = false;
        assert_eq!(hidden.find_windows(&room).len(), 1);
    }

    #[test]
    fn snaps_to_corners_then_lines() {
        let (u, _) = Underlay::from_drawing("plan.dxf".into(), &drawing());
        let (q, corner) = u.snap(DVec2::new(0.23, 0.18), 0.1).unwrap();
        assert!(corner && q.distance(DVec2::new(0.2, 0.2)) < 1e-6);
        let (q, corner) = u.snap(DVec2::new(3.0, 3.22), 0.1).unwrap();
        assert!(!corner && q.distance(DVec2::new(3.0, 3.2)) < 1e-6);
        assert!(u.snap(DVec2::new(3.0, 2.0), 0.1).is_none());
        // A hidden layer is neither drawn nor snapped to.
        let mut hidden = u.clone();
        let rooms = hidden.data.0.layers.iter().position(|l| l == "Rooms").unwrap();
        hidden.visible[rooms] = false;
        assert!(hidden.snap(DVec2::new(3.0, 3.22), 0.1).is_none());
    }

    #[test]
    fn cleans_outlines_and_shares_the_drawing() {
        let pts = [
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 0.0005),
            DVec2::new(4.0, 0.0),
            DVec2::new(4.0, 3.0),
            DVec2::new(0.0, 3.0),
            DVec2::new(0.0, 0.0),
        ];
        assert_eq!(clean_outline(&pts), vec![DVec2::new(0.0, 0.0), DVec2::new(4.0, 0.0), DVec2::new(4.0, 3.0), DVec2::new(0.0, 3.0)]);
        assert_eq!(round(1.23456), "1.235");
        assert_eq!(round(-0.0001), "0");
        assert_eq!(round(6.0), "6");
        let (u, _) = Underlay::from_drawing("plan.dxf".into(), &drawing());
        let copy = u.clone();
        assert!(Arc::ptr_eq(&u.data.0, &copy.data.0) && u == copy);
        // Saved and read back: the same linework, a separate copy.
        let json = serde_json::to_string(&u).unwrap();
        let back: Underlay = serde_json::from_str(&json).unwrap();
        assert_eq!(back.data.0.paths.len(), 3);
        assert_eq!(back.bounds(), u.bounds());
        assert!(back != u, "a loaded drawing is a different drawing");
    }
}
