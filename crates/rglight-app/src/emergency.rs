//! Emergency escape lighting to EN 1838:2024: which luminaires light in an emergency, the
//! escape routes and safety equipment of a room, and the checks (see `calc::emergency`).

use crate::app::{num, LibraryEntry, Layer, RGLightApp, Room};
use crate::groups::LuminaireGroup;
use calc::emergency::{self as em, Range};
use calc::radiosity::{Furniture, Occluders, Patch, Surface};
use calc::{direct_illuminance_with, CalcGrid, GridResult, LuminaireInstance};
use eframe::egui::{self, Align2, Color32, FontId, Painter, Pos2, RichText, Shape, Stroke};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// How a luminaire group takes part in emergency lighting.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum EmergencyMode {
    /// Normal lighting only.
    #[default]
    None,
    /// Lit in normal use and in an emergency.
    Maintained,
    /// Lit only in an emergency: left out of the normal lighting.
    NonMaintained,
}

impl EmergencyMode {
    pub const ALL: [EmergencyMode; 3] = [EmergencyMode::None, EmergencyMode::Maintained, EmergencyMode::NonMaintained];

    pub fn name(self) -> &'static str {
        match self {
            EmergencyMode::None => "No",
            EmergencyMode::Maintained => "Maintained (also in normal use)",
            EmergencyMode::NonMaintained => "Non-maintained (emergency only)",
        }
    }
}

/// An escape route: its centre line in plan and its width.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EscapeRoute {
    pub name: String,
    pub points: Vec<[f64; 2]>,
    pub width: f64,
}

impl Default for EscapeRoute {
    fn default() -> Self {
        Self { name: "Escape route".into(), points: Vec::new(), width: 1.2 }
    }
}

impl EscapeRoute {
    pub fn line(&self) -> Vec<DVec2> {
        self.points.iter().map(|&[x, y]| DVec2::new(x, y)).collect()
    }

    pub fn length(&self) -> f64 {
        self.line().windows(2).map(|w| w[0].distance(w[1])).sum()
    }
}

/// What a piece of safety equipment is.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SafetyKind {
    #[default]
    FirstAid,
    CallPoint,
    FireEquipment,
    Other,
}

impl SafetyKind {
    pub const ALL: [SafetyKind; 4] = [SafetyKind::FirstAid, SafetyKind::CallPoint, SafetyKind::FireEquipment, SafetyKind::Other];

    pub fn name(self) -> &'static str {
        match self {
            SafetyKind::FirstAid => "First aid point",
            SafetyKind::CallPoint => "Fire alarm call point",
            SafetyKind::FireEquipment => "Fire-fighting equipment",
            SafetyKind::Other => "Other safety equipment",
        }
    }
}

/// Safety equipment on a wall: the wall, how far along it (m) and how high (m).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SafetyPoint {
    pub kind: SafetyKind,
    pub wall: usize,
    pub offset: f64,
    pub height: f64,
}

impl Default for SafetyPoint {
    fn default() -> Self {
        Self { kind: SafetyKind::FirstAid, wall: 0, offset: 1.0, height: 1.2 }
    }
}

impl SafetyPoint {
    /// The point on the wall and the wall's normal into the room.
    pub fn place(&self, outline: &[DVec2]) -> Option<(DVec3, DVec3)> {
        let n = outline.len();
        if self.wall >= n {
            return None;
        }
        let (a, b) = (outline[self.wall], outline[(self.wall + 1) % n]);
        let len = a.distance(b);
        if len < 1e-9 {
            return None;
        }
        let d = (b - a) / len;
        let normal = d.perp().extend(0.0);
        Some(((a + d * self.offset.clamp(0.0, len)).extend(self.height) + normal * 1e-4, normal))
    }
}

/// A room's emergency lighting inputs.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct EmergencyInputs {
    /// Check the room's emergency lighting.
    pub enabled: bool,
    /// Check the floor as an open (anti-panic) area.
    pub open_area: bool,
    /// Light the emergency luminaires keep at the end of their rated duration, with dirt.
    pub maintenance_factor: f64,
    pub routes: Vec<EscapeRoute>,
    pub points: Vec<SafetyPoint>,
}

impl Default for EmergencyInputs {
    fn default() -> Self {
        Self { enabled: false, open_area: true, maintenance_factor: 0.8, routes: Vec::new(), points: Vec::new() }
    }
}

/// The emergency luminaires of a room, each with its group: their light in an emergency is
/// the group's emergency output times the emergency maintenance factor.
pub fn luminaires(room: &Room, groups: &[LuminaireGroup], outline: &[DVec2], library: &[Arc<LibraryEntry>]) -> Vec<(usize, LuminaireInstance)> {
    let built = crate::floor::luminaires(room, groups, outline, library);
    built
        .luminaires
        .into_iter()
        .zip(built.sources)
        .filter(|(_, (g, _))| groups[*g].emergency != EmergencyMode::None)
        .map(|(mut l, (g, _))| {
            l.dimming = groups[g].emergency_output.clamp(0.0, 1.0) * room.emergency.maintenance_factor.clamp(0.0, 1.0);
            (g, l)
        })
        .collect()
}

/// One line of the emergency lighting check.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub what: String,
    pub value: String,
    pub required: String,
    pub ok: bool,
}

/// The emergency lighting of a room.
pub struct EmergencyResults {
    /// The floor, leaving out the band along the walls, and the light on it (lx).
    pub grid: CalcGrid,
    pub floor: GridResult,
    /// Direct emergency light on each patch of the room (lx), for the 3D view.
    pub patches: Vec<f64>,
    pub routes: Vec<Option<Range>>,
    /// Vertical illuminance at each safety point and its nearest emergency luminaire (m).
    pub points: Vec<Option<(f64, f64)>>,
    pub checks: Vec<Check>,
    pub luminaires: Vec<LuminaireInstance>,
    occluders: Option<Occluders>,
}

impl EmergencyResults {
    /// Direct emergency light at a point (lx).
    pub fn at(&self, point: DVec3, normal: DVec3) -> f64 {
        direct_illuminance_with(&self.luminaires, point, normal, self.occluders.as_ref())
    }

    pub fn all_met(&self) -> bool {
        self.checks.iter().all(|c| c.ok)
    }
}

/// What the emergency check needs from the room.
pub struct Inputs<'a> {
    pub room: &'a Room,
    pub outline: &'a [DVec2],
    pub groups: &'a [LuminaireGroup],
    pub library: &'a [Arc<LibraryEntry>],
    pub furniture: &'a [Furniture],
    pub occluders: Option<&'a Occluders>,
    pub patches: Option<&'a [Patch]>,
    /// The room's EN 12464-1 requirement, for high-risk task areas that follow it.
    pub requirement: crate::standards::Requirement,
    pub spacing: f64,
}

fn ratio_text(r: &Range) -> String {
    let q = r.ratio();
    if q.is_finite() { format!("{q:.0}:1") } else { "∞".into() }
}

/// Check the room's emergency lighting; None when it is not asked for.
pub fn compute(i: Inputs) -> Option<EmergencyResults> {
    let e = &i.room.emergency;
    if !e.enabled {
        return None;
    }
    let with_groups = luminaires(i.room, i.groups, i.outline, i.library);
    let lums: Vec<LuminaireInstance> = with_groups.iter().map(|(_, l)| l.clone()).collect();
    let occ = i.occluders;
    let mut checks = Vec::new();
    if lums.is_empty() {
        checks.push(Check {
            what: "Emergency luminaires".into(),
            value: "none".into(),
            required: "set a luminaire group's Emergency".into(),
            ok: false,
        });
    }
    // The floor, leaving out 0.5 m along the walls.
    let grid = CalcGrid::horizontal_in(i.outline, 0.0, em::OPEN_AREA_BORDER, i.spacing, i.furniture);
    let floor = calc::grid_values(&grid, |p| direct_illuminance_with(&lums, p + DVec3::Z * 1e-6, DVec3::Z, occ));
    let floor_range = Range::of((0..grid.nv).flat_map(|j| (0..grid.nu).map(move |u| (u, j))).filter(|&(u, j)| grid.is_active(u, j)).map(|(u, j)| floor.at(u, j)));
    if e.open_area
        && let Some(r) = floor_range
    {
        checks.push(Check {
            what: "Open area: floor, 0.5 m from the walls".into(),
            value: format!("min {:.2} lx · {}", r.min, ratio_text(&r)),
            required: format!("≥ {} lx · ≤ 40:1", em::OPEN_AREA_MIN_LX),
            ok: r.meets(em::OPEN_AREA_MIN_LX),
        });
    }
    let routes: Vec<Option<Range>> = e
        .routes
        .iter()
        .map(|route| {
            let pts = em::route_points(&route.line(), route.width);
            Range::of(em::on_floor(&lums, &pts, occ))
        })
        .collect();
    for (route, r) in e.routes.iter().zip(&routes) {
        let Some(r) = r else { continue };
        checks.push(Check {
            what: format!("{}: {:.1} m, {:.2} m wide", route.name, route.length(), route.width),
            value: format!("min {:.2} lx · {}", r.min, ratio_text(r)),
            required: format!("≥ {} lx · ≤ 40:1", em::ROUTE_MIN_LX),
            ok: r.meets(em::ROUTE_MIN_LX),
        });
    }
    for (k, a) in i.room.areas.iter().enumerate().filter(|(_, a)| a.high_risk && a.kind == crate::areas::AreaKind::Task) {
        let g = a.grid(i.furniture);
        let values = calc::grid_values(&g, |p| direct_illuminance_with(&lums, p, g.normal, occ));
        let Some(r) = Range::of((0..g.nv).flat_map(|j| (0..g.nu).map(move |u| (u, j))).filter(|&(u, j)| g.is_active(u, j)).map(|(u, j)| values.at(u, j))) else {
            continue;
        };
        let need = em::high_risk_min(a.requirement(i.requirement).em);
        let u = if r.max > 0.0 { r.min / r.max } else { 0.0 };
        checks.push(Check {
            what: format!("High-risk task area: {} {}", a.name, k + 1),
            value: format!("min {:.1} lx · U {:.2}", r.min, u),
            required: format!("≥ {need:.0} lx · U ≥ 0.1"),
            ok: r.min >= need && u >= em::HIGH_RISK_UNIFORMITY,
        });
    }
    let points: Vec<Option<(f64, f64)>> = e
        .points
        .iter()
        .map(|s| {
            let (p, n) = s.place(i.outline)?;
            let ev = direct_illuminance_with(&lums, p, n, occ);
            let near = lums.iter().map(|l| l.position.truncate().distance(p.truncate())).fold(f64::INFINITY, f64::min);
            Some((ev, near))
        })
        .collect();
    for (k, (s, v)) in e.points.iter().zip(&points).enumerate() {
        let Some((ev, near)) = v else { continue };
        let near_text = if near.is_finite() { format!("{near:.1} m") } else { "–".into() };
        checks.push(Check {
            what: format!("{} {} (wall {})", s.kind.name(), k + 1, s.wall + 1),
            value: format!("{ev:.1} lx vertical · luminaire {near_text} away"),
            required: format!("≥ {} lx · luminaire ≤ {} m", em::EQUIPMENT_MIN_LX, em::EQUIPMENT_NEAR_M),
            ok: *ev >= em::EQUIPMENT_MIN_LX && *near <= em::EQUIPMENT_NEAR_M,
        });
    }
    // Disability glare, per group: its brightest luminaire at its own emergency output.
    let mut by_group: Vec<usize> = with_groups.iter().map(|(g, _)| *g).collect();
    by_group.dedup();
    for g in by_group {
        let group = &i.groups[g];
        let (worst, limit) = with_groups
            .iter()
            .filter(|(k, _)| *k == g)
            .map(|(_, l)| {
                let mut at_output = l.clone();
                at_output.dimming = group.emergency_output.clamp(0.0, 1.0);
                (em::max_glare_intensity(&at_output), em::glare_limits(l.position.z).0)
            })
            .fold((0.0f64, f64::INFINITY), |(w, lim), (v, l)| (w.max(v), lim.min(l)));
        checks.push(Check {
            what: format!("Glare: {}", group.name),
            value: format!("{worst:.0} cd at 60°–90°"),
            required: format!("≤ {limit:.0} cd"),
            ok: worst <= limit,
        });
    }
    let patches = i
        .patches
        .map(|ps| {
            ps.iter()
                .map(|p| if matches!(p.surface, Surface::Opening(_)) { 0.0 } else { direct_illuminance_with(&lums, p.centre + p.normal * 1e-6, p.normal, occ) })
                .collect()
        })
        .unwrap_or_default();
    Some(EmergencyResults { grid, floor, patches, routes, points, checks, luminaires: lums, occluders: occ.cloned() })
}

/// The emergency lighting section of the project panel.
pub fn panel(ui: &mut egui::Ui, app: &mut RGLightApp) {
    let n_walls = app.outline.len().max(1);
    let e = &mut app.room.emergency;
    ui.checkbox(&mut e.enabled, "Check emergency lighting (EN 1838)")
        .on_hover_text("Escape routes, the open area, high-risk task areas and safety equipment, with direct light from the emergency luminaires only");
    if !e.enabled {
        return;
    }
    egui::Grid::new("emergency_inputs").num_columns(2).show(ui, |ui| {
        num(ui, "Maintenance factor", &mut e.maintenance_factor, 0.1..=1.0);
        ui.label("Open area");
        ui.checkbox(&mut e.open_area, "Check the floor (anti-panic)")
            .on_hover_text("Needed in areas over 60 m², or smaller ones with particular hazards");
        ui.end_row();
    });
    if !app.groups.iter().any(|g| g.emergency != EmergencyMode::None) {
        ui.label(RichText::new("No emergency luminaires yet: open a luminaire group and set Emergency to maintained or non-maintained.").weak().small());
    }
    // Escape routes.
    ui.label(RichText::new("Escape routes").strong());
    if e.routes.is_empty() {
        ui.label(RichText::new("Draw them with “Escape routes” above the plan: click along the middle of the route, Enter to finish.").weak().small());
    }
    let mut remove = None;
    for (k, r) in e.routes.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut r.name).desired_width(110.0));
            ui.label("width");
            ui.add(egui::DragValue::new(&mut r.width).range(0.3..=10.0).speed(0.05).suffix(" m").max_decimals(2));
            ui.label(RichText::new(format!("{:.1} m", r.length())).weak());
            if ui.small_button("Remove").clicked() {
                remove = Some(k);
            }
        });
    }
    if let Some(k) = remove {
        e.routes.remove(k);
    }
    // Safety equipment.
    ui.horizontal(|ui| {
        ui.label(RichText::new("Safety equipment").strong());
        egui::ComboBox::from_id_salt("add_safety").selected_text("Add").width(60.0).show_ui(ui, |ui| {
            for kind in SafetyKind::ALL {
                if ui.selectable_label(false, kind.name()).clicked() {
                    e.points.push(SafetyPoint { kind, ..Default::default() });
                }
            }
        });
    });
    let mut remove = None;
    for (k, s) in e.points.iter_mut().enumerate() {
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt(("safety_kind", k)).selected_text(s.kind.name()).width(150.0).show_ui(ui, |ui| {
                for kind in SafetyKind::ALL {
                    ui.selectable_value(&mut s.kind, kind, kind.name());
                }
            });
            let mut wall = s.wall + 1;
            ui.label("wall");
            if ui.add(egui::DragValue::new(&mut wall).range(1..=n_walls)).changed() {
                s.wall = wall - 1;
            }
            if ui.small_button("Remove").clicked() {
                remove = Some(k);
            }
        });
        ui.horizontal(|ui| {
            ui.label("   along the wall");
            ui.add(egui::DragValue::new(&mut s.offset).range(0.0..=1000.0).speed(0.05).suffix(" m").max_decimals(2));
            ui.label("height");
            ui.add(egui::DragValue::new(&mut s.height).range(0.0..=10.0).speed(0.05).suffix(" m").max_decimals(2));
        });
    }
    if let Some(k) = remove {
        e.points.remove(k);
    }
    // Results.
    let Some(r) = &app.emergency else { return };
    egui::Grid::new("emergency_checks").num_columns(3).striped(true).show(ui, |ui| {
        for c in &r.checks {
            let colour = if c.ok { Color32::from_rgb(60, 150, 70) } else { Color32::from_rgb(200, 60, 50) };
            ui.label(RichText::new(if c.ok { "Met" } else { "Not met" }).color(colour).strong());
            ui.label(&c.what).on_hover_text(format!("required {}", c.required));
            ui.label(RichText::new(&c.value).monospace().color(colour));
            ui.end_row();
        }
    });
    let met = r.checks.iter().filter(|c| c.ok).count();
    let colour = if r.all_met() { Color32::from_rgb(60, 150, 70) } else { Color32::from_rgb(200, 60, 50) };
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("EN 1838: {met} of {} met", r.checks.len())).color(colour).strong());
        if app.layer != Layer::Emergency && ui.small_button("Show on plan").clicked() {
            app.layer = Layer::Emergency;
        }
    });
}

/// Draw the escape routes and safety equipment on the plan.
pub fn draw_plan(painter: &Painter, app: &RGLightApp, to_screen: &dyn Fn(f64, f64) -> Pos2, scale: f32, text: Color32) {
    let e = &app.room.emergency;
    if !e.enabled {
        return;
    }
    let results = app.emergency.as_ref();
    for (k, route) in e.routes.iter().enumerate() {
        let line: Vec<Pos2> = route.line().iter().map(|p| to_screen(p.x, p.y)).collect();
        if line.len() < 2 {
            continue;
        }
        let range = results.and_then(|r| r.routes.get(k).copied().flatten());
        let ok = range.map(|r| r.meets(em::ROUTE_MIN_LX));
        let colour = match ok {
            Some(true) => Color32::from_rgb(40, 160, 80),
            Some(false) => Color32::from_rgb(210, 60, 50),
            None => Color32::from_rgb(40, 160, 80),
        };
        painter.add(Shape::line(line.clone(), Stroke::new((route.width as f32 * scale).max(3.0), colour.gamma_multiply(0.25))));
        painter.add(Shape::line(line.clone(), Stroke::new(2.0, colour)));
        // Arrow heads along the route, pointing the way out.
        for w in line.windows(2) {
            let (a, b) = (w[0], w[1]);
            let d = (b - a).normalized();
            let m = a + (b - a) * 0.5;
            let side = egui::vec2(-d.y, d.x);
            painter.add(Shape::convex_polygon(vec![m + d * 7.0, m - d * 5.0 + side * 6.0, m - d * 5.0 - side * 6.0], colour, Stroke::NONE));
        }
        let label = match range {
            Some(r) => format!("{} · min {:.2} lx", route.name, r.min),
            None => route.name.clone(),
        };
        painter.text(line[0] + egui::vec2(6.0, -6.0), Align2::LEFT_BOTTOM, label, FontId::proportional(12.0), text);
    }
    for (k, s) in e.points.iter().enumerate() {
        let Some((p, n)) = s.place(&app.outline) else { continue };
        let c = to_screen(p.x, p.y) + egui::vec2(n.x as f32, -n.y as f32) * 8.0;
        let value = results.and_then(|r| r.points.get(k).copied().flatten());
        let ok = value.map(|(ev, near)| ev >= em::EQUIPMENT_MIN_LX && near <= em::EQUIPMENT_NEAR_M);
        let colour = if ok == Some(false) { Color32::from_rgb(210, 60, 50) } else { Color32::from_rgb(40, 160, 80) };
        painter.rect_filled(egui::Rect::from_center_size(c, egui::vec2(12.0, 12.0)), 2.0, colour);
        painter.text(c, Align2::CENTER_CENTER, "+", FontId::proportional(12.0), Color32::WHITE);
        if let Some((ev, _)) = value {
            painter.text(c + egui::vec2(9.0, 0.0), Align2::LEFT_CENTER, format!("{ev:.1} lx"), FontId::proportional(11.0), text);
        }
    }
}

/// The escape route being drawn: click to add points, Enter or a double click to finish,
/// Escape or a right-click to drop it.
pub fn route_tool(ui: &egui::Ui, app: &mut RGLightApp, resp: &egui::Response, painter: &Painter, to_screen: &dyn Fn(f64, f64) -> Pos2, to_world: &dyn Fn(Pos2) -> DVec2) {
    let snap = |v: f64| if app.snap.grid { (v / app.snap.step).round() * app.snap.step } else { v };
    let (enter, escape) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.key_pressed(egui::Key::Escape)));
    if resp.clicked()
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let w = to_world(pos);
        let q = DVec2::new(snap(w.x), snap(w.y));
        if app.route_draft.last().is_none_or(|l| l.distance(q) > 1e-3) {
            app.route_draft.push(q);
        }
    }
    let finish = enter || resp.double_clicked();
    if finish && app.route_draft.len() >= 2 {
        let n = app.room.emergency.routes.len() + 1;
        let points = app.route_draft.drain(..).map(|p| [p.x, p.y]).collect();
        app.room.emergency.routes.push(EscapeRoute { name: format!("Escape route {n}"), points, ..Default::default() });
    }
    if escape || resp.secondary_clicked() {
        app.route_draft.clear();
    }
    let mut pts: Vec<Pos2> = app.route_draft.iter().map(|p| to_screen(p.x, p.y)).collect();
    if let Some(h) = resp.hover_pos()
        && !pts.is_empty()
    {
        let w = to_world(h);
        pts.push(to_screen(snap(w.x), snap(w.y)));
    }
    let colour = Color32::from_rgb(40, 160, 80);
    if pts.len() >= 2 {
        painter.add(Shape::line(pts.clone(), Stroke::new(2.0, colour)));
    }
    for p in &pts {
        painter.circle_filled(*p, 3.5, colour);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
    }
}
