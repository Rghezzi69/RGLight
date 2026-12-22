//! Outdoor sites: the ground lit by luminaires on poles (direct light only), and the light
//! falling on neighbouring properties across the site boundary (CIE 150 obtrusive light).

use crate::app::{RGLightApp, Room};
use crate::groups::LuminaireGroup;
use calc::site::{heights_to, property_line_points, trespass_limit, vertical_at, ZONES};
use calc::LuminaireInstance;
use eframe::egui::{self, Color32, RichText};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SiteInputs {
    /// CIE 150 environmental zone: 0 = E1 … 3 = E4.
    pub zone: usize,
    /// Check the vertical light on the property line (the site boundary).
    pub check_line: bool,
    /// The property line is checked from the ground up to this height (m).
    pub line_height: f64,
    /// Spacing of the points along and up the property line (m).
    pub line_step: f64,
}

impl Default for SiteInputs {
    fn default() -> Self {
        Self { zone: 2, check_line: true, line_height: 6.0, line_step: 1.0 }
    }
}

/// Vertical illuminance on the property line, facing into the site.
#[derive(Clone, Debug)]
pub struct SiteResults {
    /// Point, normal (into the site) and boundary edge.
    pub points: Vec<(DVec3, DVec3, usize)>,
    /// With every luminaire lit (lx).
    pub before: Vec<f64>,
    /// With only the groups still lit after curfew (lx).
    pub after: Vec<f64>,
    pub edges: usize,
}

impl SiteResults {
    /// The highest value and where it is.
    pub fn worst(&self, after_curfew: bool) -> (f64, DVec3) {
        let v = if after_curfew { &self.after } else { &self.before };
        v.iter().zip(&self.points).fold((0.0, DVec3::ZERO), |best, (&e, p)| if e > best.0 { (e, p.0) } else { best })
    }

    /// The highest value on edge `edge` (lx).
    pub fn edge_max(&self, edge: usize, after_curfew: bool) -> f64 {
        let v = if after_curfew { &self.after } else { &self.before };
        v.iter().zip(&self.points).filter(|(_, p)| p.2 == edge).map(|(&e, _)| e).fold(0.0, f64::max)
    }
}

/// The property line check, for an outdoor site that asks for it. Values are initial (no
/// maintenance factor), as CIE 150 judges a new installation, and include dimming.
pub fn compute(room: &Room, outline: &[DVec2], luminaires: &[LuminaireInstance], sources: &[(usize, Option<usize>)], groups: &[LuminaireGroup]) -> Option<SiteResults> {
    let s = &room.site;
    if !room.outdoor || !s.check_line || outline.len() < 3 {
        return None;
    }
    let step = s.line_step.max(0.1);
    let points = property_line_points(outline, step, &heights_to(s.line_height, step));
    let before = vertical_at(luminaires, &points);
    let late: Vec<LuminaireInstance> =
        luminaires.iter().zip(sources).filter(|(_, (g, _))| groups.get(*g).is_some_and(|g| g.after_curfew)).map(|(l, _)| l.clone()).collect();
    let after = vertical_at(&late, &points);
    Some(SiteResults { points, before, after, edges: outline.len() })
}

/// One obtrusive light check.
pub struct Check {
    pub name: &'static str,
    pub value: f64,
    pub limit: f64,
}

impl Check {
    pub fn met(&self) -> bool {
        self.value <= self.limit + 1e-9
    }
}

/// Before and after curfew, against the zone's limits.
pub fn checks(inputs: &SiteInputs, r: &SiteResults) -> [Check; 2] {
    [
        Check { name: "Before curfew", value: r.worst(false).0, limit: trespass_limit(inputs.zone, false) },
        Check { name: "After curfew", value: r.worst(true).0, limit: trespass_limit(inputs.zone, true) },
    ]
}

pub fn zone_name(zone: usize) -> String {
    let z = ZONES[zone.min(ZONES.len() - 1)];
    format!("{}: {}", z.0, z.1)
}

pub const PASS: Color32 = Color32::from_rgb(40, 150, 70);
pub const FAIL: Color32 = Color32::from_rgb(210, 60, 50);

/// The "Outdoor site" settings and results.
pub fn panel(ui: &mut egui::Ui, app: &mut RGLightApp) {
    if let Some(res) = &app.result {
        let st = &res.stats;
        egui::Grid::new("site_ground").num_columns(2).striped(true).show(ui, |ui| {
            for (k, v) in [
                ("Ground Ē", format!("{:.1} lx", st.avg)),
                ("Emin / Emax", format!("{:.1} / {:.1} lx", st.min, st.max)),
                ("U₀ = Emin/Ē", format!("{:.2}", st.u0)),
                ("Emin/Emax", format!("{:.2}", if st.max > 0.0 { st.min / st.max } else { 0.0 })),
            ] {
                ui.label(k);
                ui.label(RichText::new(v).monospace());
                ui.end_row();
            }
        });
    }
    ui.add_space(4.0);
    ui.strong("Obtrusive light (CIE 150)");
    let s = &mut app.room.site;
    egui::Grid::new("site_inputs").num_columns(2).show(ui, |ui| {
        ui.label("Environmental zone");
        egui::ComboBox::from_id_salt("site_zone").width(230.0).selected_text(zone_name(s.zone)).show_ui(ui, |ui| {
            for z in 0..ZONES.len() {
                ui.selectable_value(&mut s.zone, z, zone_name(z));
            }
        });
        ui.end_row();
        ui.label("Property line");
        ui.checkbox(&mut s.check_line, "check the site boundary")
            .on_hover_text("Vertical illuminance on the boundary, facing into the site, from the ground up");
        ui.end_row();
        if s.check_line {
            crate::app::num(ui, "Up to height (m)", &mut s.line_height, 0.0..=100.0);
            crate::app::num(ui, "Point spacing (m)", &mut s.line_step, 0.1..=20.0);
        }
    });
    let Some(r) = &app.site else { return };
    for c in checks(&app.room.site, r) {
        let (word, colour) = if c.met() { ("met", PASS) } else { ("NOT met", FAIL) };
        ui.horizontal_wrapped(|ui| {
            ui.label(format!("{}: highest {:.2} lx, limit {:.0} lx", c.name, c.value, c.limit));
            ui.label(RichText::new(word).color(colour).strong());
        });
    }
    ui.label(
        RichText::new("Initial light, without the maintenance factor. After curfew counts only the groups marked “still lit”. Limits from CIE 150's table of the largest vertical illuminance on properties.")
            .weak()
            .small(),
    );
}

/// On the plan: the property line coloured by its check before curfew, with each edge's
/// highest value, and a dashed line from each aimed luminaire to its aiming point.
pub fn draw_plan(painter: &egui::Painter, app: &RGLightApp, to_screen: &dyn Fn(f64, f64) -> egui::Pos2, text: Color32) {
    use egui::{Align2, FontId, Shape, Stroke, Vec2};
    let aim = Color32::from_rgb(200, 90, 200);
    for (l, &(g, _)) in app.luminaires.iter().zip(&app.luminaire_source) {
        if let Some(gr) = app.groups.get(g).filter(|gr| gr.aim) {
            let (a, b) = (to_screen(l.position.x, l.position.y), to_screen(gr.aim_point[0], gr.aim_point[1]));
            painter.add(Shape::dashed_line(&[a, b], Stroke::new(1.0, aim), 5.0, 3.0));
        }
    }
    for gr in app.groups.iter().filter(|g| g.aim && g.enabled) {
        let c = to_screen(gr.aim_point[0], gr.aim_point[1]);
        painter.circle_stroke(c, 5.0, Stroke::new(1.5, aim));
        painter.line_segment([c - Vec2::X * 8.0, c + Vec2::X * 8.0], Stroke::new(1.0, aim));
        painter.line_segment([c - Vec2::Y * 8.0, c + Vec2::Y * 8.0], Stroke::new(1.0, aim));
    }
    let Some(r) = app.site.as_ref().filter(|_| app.room.outdoor) else { return };
    let limit = trespass_limit(app.room.site.zone, false);
    let n = app.outline.len().min(r.edges);
    for k in 0..n {
        let (a, b) = (app.outline[k], app.outline[(k + 1) % n]);
        let e = r.edge_max(k, false);
        let colour = if e <= limit + 1e-9 { PASS } else { FAIL };
        let (sa, sb) = (to_screen(a.x, a.y), to_screen(b.x, b.y));
        painter.line_segment([sa, sb], Stroke::new(4.0, colour.gamma_multiply(0.75)));
        let along = (sb - sa).normalized();
        // Anticlockwise in plan with y flipped on screen: the outside is on the right.
        let outward = Vec2::new(-along.y, along.x);
        painter.text(sa + (sb - sa) * 0.5 - outward * 14.0, Align2::CENTER_CENTER, format!("{e:.1} lx"), FontId::proportional(11.0), colour);
    }
    let (e, p) = r.worst(false);
    if e > 0.0 {
        let c = to_screen(p.x, p.y);
        painter.circle_stroke(c, 7.0, Stroke::new(2.0, if e <= limit + 1e-9 { PASS } else { FAIL }));
        painter.text(c + Vec2::new(-10.0, -10.0), Align2::RIGHT_BOTTOM, format!("highest {e:.1} lx at {:.1} m", p.z), FontId::proportional(11.0), text);
    }
}
