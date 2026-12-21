//! Windows, rooflights and daylight: the data the user edits, the panel,
//! and the daylight checks of EN 17037.

use crate::app::{num, pct};
use calc::daylight::{DaylightSettings, DaylightSolution, Opening, Placement, Shading, Sky};
use calc::GridResult;
use eframe::egui::{self, RichText};
use glam::DVec2;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum OpeningKind {
    /// In a wall.
    #[default]
    Window,
    /// In the ceiling.
    Rooflight,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OpeningItem {
    pub name: String,
    pub kind: OpeningKind,
    /// Window: wall number from 0 (edge from corner k to corner k + 1 of the outline).
    pub wall: usize,
    /// Window: distance along the wall from its first corner to the window (m).
    pub offset: f64,
    /// Window: width along the wall, sill height and window height (m).
    pub width: f64,
    pub sill: f64,
    pub height: f64,
    /// Rooflight: centre in plan, size along its own axes, rotation (m, °).
    pub x: f64,
    pub y: f64,
    pub length: f64,
    pub depth: f64,
    pub rotation_deg: f64,
    /// Glass (light falls off at oblique angles) rather than an open hole.
    pub glazed: bool,
    /// Light transmittance of the glazing at normal incidence (τv).
    pub transmittance: f64,
    /// Glazed share of the opening (the rest is frame and bars).
    pub frame_factor: f64,
    /// Allowance for dirt on the glass (1 = clean).
    pub dirt_factor: f64,
    /// Depth of the reveal (the wall's thickness) or of a rooflight's well (m).
    /// Missing in projects from before reveals were added, which had none.
    #[serde(default)]
    pub reveal: f64,
    /// A wall opening into another room (a door or internal glazing) rather than a window
    /// to the outside: no daylight comes in; light passes to and from the room on the other
    /// side of the wall (taken from the same floor plan).
    pub internal: bool,
    /// Window: an overhang above it, sticking out from the wall's outer face (m; 0 for
    /// none), its height above the window head and how far it runs past each side (m).
    pub overhang_depth: f64,
    pub overhang_above: f64,
    pub overhang_extend: f64,
    /// Window: fins at both sides, sticking out from the outer face (m; 0 for none).
    pub fin_depth: f64,
    /// Blinds inside, operated against direct sun.
    pub blinds: bool,
    /// Share of the light on the window that passes the closed blinds, diffusely.
    pub blind_transmittance: f64,
}

impl Default for OpeningItem {
    fn default() -> Self {
        Self::window(0, 1.0)
    }
}

impl OpeningItem {
    /// A 1.5 × 1.5 m glazed window with a 0.9 m sill.
    pub fn window(wall: usize, offset: f64) -> Self {
        Self {
            name: "Window".into(),
            kind: OpeningKind::Window,
            wall,
            offset,
            width: 1.5,
            sill: 0.9,
            height: 1.5,
            x: 0.0,
            y: 0.0,
            length: 1.2,
            depth: 1.2,
            rotation_deg: 0.0,
            glazed: true,
            transmittance: 0.70,
            frame_factor: 0.80,
            dirt_factor: 0.90,
            reveal: 0.2,
            internal: false,
            overhang_depth: 0.0,
            overhang_above: 0.0,
            overhang_extend: 0.0,
            fin_depth: 0.0,
            blinds: false,
            blind_transmittance: 0.2,
        }
    }

    /// A 0.9 × 2.1 m open doorway into another room.
    pub fn door(wall: usize, offset: f64) -> Self {
        Self { name: "Door".into(), width: 0.9, sill: 0.0, height: 2.1, glazed: false, reveal: 0.0, internal: true, ..Self::window(wall, offset) }
    }

    /// Whether daylight comes in through it (a window or rooflight, not a door).
    pub fn lets_daylight_in(&self) -> bool {
        !(self.internal && self.kind == OpeningKind::Window)
    }

    /// A 1.2 × 1.2 m glazed rooflight.
    pub fn rooflight(at: DVec2) -> Self {
        Self { name: "Rooflight".into(), kind: OpeningKind::Rooflight, x: at.x, y: at.y, ..Self::window(0, 0.0) }
    }

    /// Transmittance at normal incidence with frame and dirt included.
    pub fn effective_transmittance(&self) -> f64 {
        if self.glazed {
            (self.transmittance * self.frame_factor * self.dirt_factor).clamp(0.0, 1.0)
        } else {
            1.0
        }
    }

    pub fn to_calc(&self) -> Opening {
        let placement = match self.kind {
            OpeningKind::Window => Placement::Wall {
                wall: self.wall,
                start: self.offset,
                end: self.offset + self.width,
                bottom: self.sill,
                top: self.sill + self.height,
            },
            OpeningKind::Rooflight => Placement::Roof {
                centre: DVec2::new(self.x, self.y),
                size: DVec2::new(self.length, self.depth),
                rotation_deg: self.rotation_deg,
            },
        };
        let internal = !self.lets_daylight_in();
        Opening {
            placement,
            transmittance: self.effective_transmittance(),
            glazed: self.glazed,
            depth: if internal { 0.0 } else { self.reveal.max(0.0) },
            internal,
            shading: self.shading(),
        }
    }

    /// Shading and blinds for the calculation: fixed shading on windows to the outside only.
    pub fn shading(&self) -> Shading {
        if !self.lets_daylight_in() {
            return Shading::default();
        }
        let blinds = self.blinds.then_some(self.blind_transmittance.clamp(0.0, 1.0));
        match self.kind {
            OpeningKind::Window => Shading {
                overhang_depth: self.overhang_depth.max(0.0),
                overhang_above: self.overhang_above.max(0.0),
                overhang_extend: self.overhang_extend.max(0.0),
                fin_depth: self.fin_depth.max(0.0),
                blinds,
            },
            OpeningKind::Rooflight => Shading { blinds, ..Shading::default() },
        }
    }

    /// A short description of the shading and blinds, for lists and the report.
    pub fn shading_text(&self) -> String {
        let s = self.shading();
        let mut parts = Vec::new();
        if s.overhang_depth > 0.0 {
            parts.push(format!("overhang {:.2} m", s.overhang_depth));
        }
        if s.fin_depth > 0.0 {
            parts.push(format!("fins {:.2} m", s.fin_depth));
        }
        if let Some(b) = s.blinds {
            parts.push(format!("blinds {:.0} %", b * 100.0));
        }
        if parts.is_empty() { "none".into() } else { parts.join(", ") }
    }

    /// Overhang and fins of a window as rectangles (four corners each) outside its wall,
    /// with the direction from them into the room.
    pub fn shade_quads(&self, outline: &[DVec2]) -> Vec<([glam::DVec3; 4], DVec2)> {
        let s = self.shading();
        if self.kind != OpeningKind::Window || (s.overhang_depth <= 0.0 && s.fin_depth <= 0.0) {
            return Vec::new();
        }
        let Some((a, b)) = self.wall_segment(outline) else { return Vec::new() };
        let d = (b - a).normalize_or_zero();
        // The outline runs anticlockwise, so the outside is on the right.
        let out = DVec2::new(d.y, -d.x);
        let face = out * self.reveal.max(0.0);
        let (z0, z1) = (self.sill, self.sill + self.height);
        let at = |p: DVec2, z: f64| p.extend(z);
        let mut quads = Vec::new();
        if s.overhang_depth > 0.0 {
            let z = z1 + s.overhang_above;
            let (p, q) = (a + face - d * s.overhang_extend, b + face + d * s.overhang_extend);
            let o = out * s.overhang_depth;
            quads.push(([at(p, z), at(q, z), at(q + o, z), at(p + o, z)], -out));
        }
        if s.fin_depth > 0.0 {
            let top = if s.overhang_depth > 0.0 { z1 + s.overhang_above } else { z1 };
            let o = out * s.fin_depth;
            for e in [a, b] {
                let p = e + face;
                quads.push(([at(p, z0), at(p + o, z0), at(p + o, top), at(p, top)], -out));
            }
        }
        quads
    }

    /// Ends of a window along its wall in plan, clamped to the wall.
    pub fn wall_segment(&self, outline: &[DVec2]) -> Option<(DVec2, DVec2)> {
        if self.kind != OpeningKind::Window || self.wall >= outline.len() {
            return None;
        }
        let (a, b) = (outline[self.wall], outline[(self.wall + 1) % outline.len()]);
        let len = a.distance(b);
        let dir = (b - a) / len;
        let (s0, s1) = (self.offset.clamp(0.0, len), (self.offset + self.width).clamp(0.0, len));
        (s1 - s0 > 1e-3).then(|| (a + dir * s0, a + dir * s1))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SkyChoice {
    #[default]
    CieOvercast,
    Uniform,
}

/// EN 17037 daylight provision levels.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Level {
    #[default]
    Minimum,
    Medium,
    High,
}

impl Level {
    /// Target illuminance over half the area and minimum target over 95 % (lx).
    pub fn targets(self) -> (f64, f64) {
        match self {
            Level::Minimum => (300.0, 100.0),
            Level::Medium => (500.0, 300.0),
            Level::High => (750.0, 500.0),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Level::Minimum => "minimum",
            Level::Medium => "medium",
            Level::High => "high",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct DaylightInputs {
    pub sky: SkyChoice,
    pub ground_reflectance: f64,
    /// Median external diffuse illuminance at the site (lx), for EN 17037.
    pub median_external_lx: f64,
    pub level: Level,
}

impl Default for DaylightInputs {
    fn default() -> Self {
        Self { sky: SkyChoice::CieOvercast, ground_reflectance: 0.2, median_external_lx: 14_000.0, level: Level::Minimum }
    }
}

impl DaylightInputs {
    pub fn to_calc(self) -> DaylightSettings {
        let sky = match self.sky {
            SkyChoice::CieOvercast => Sky::CieOvercast,
            SkyChoice::Uniform => Sky::Uniform,
        };
        DaylightSettings { sky, ground_reflectance: self.ground_reflectance }
    }

    pub fn sky_name(&self) -> &'static str {
        match self.sky {
            SkyChoice::CieOvercast => "CIE standard overcast sky",
            SkyChoice::Uniform => "uniform sky",
        }
    }
}

/// The daylight factor in a room.
#[derive(Clone)]
pub struct DaylightResults {
    pub solution: Arc<DaylightSolution>,
    /// Daylight factor (%) on the workplane grid.
    pub grid: GridResult,
    /// Daylight factor reached or exceeded over 50 % and over 95 % of the grid.
    pub over_half: f64,
    pub over_95: f64,
}

impl DaylightResults {
    pub fn new(solution: Arc<DaylightSolution>, grid: GridResult) -> Self {
        let mut v: Vec<f64> = grid.values.iter().copied().filter(|x| x.is_finite()).collect();
        v.sort_by(|a, b| b.total_cmp(a));
        // The value reached by at least `share` of the points (points sorted high to low).
        let reached_by = |share: f64| {
            if v.is_empty() {
                return 0.0;
            }
            let k = ((share * v.len() as f64).ceil() as usize).clamp(1, v.len());
            v[k - 1]
        };
        Self { over_half: reached_by(0.5), over_95: reached_by(0.95), solution, grid }
    }
}

/// One line of the EN 17037 check.
pub struct DaylightCheck {
    pub name: String,
    /// Daylight factor needed (%) and reached (%) over the stated share of the area.
    pub needed: f64,
    pub reached: f64,
}

impl DaylightCheck {
    pub fn met(&self) -> bool {
        self.reached >= self.needed - 1e-9
    }
}

/// EN 17037 daylight provision by the daylight factor method: the target
/// daylight factor is the target illuminance divided by the site's median
/// external diffuse illuminance. With only rooflights the target applies to
/// 95 % of the reference plane instead of half.
pub fn en17037(inputs: &DaylightInputs, res: &DaylightResults, rooflights_only: bool) -> Vec<DaylightCheck> {
    let (et, etm) = inputs.level.targets();
    let to_df = |e: f64| e / inputs.median_external_lx.max(1.0) * 100.0;
    let mut checks = Vec::new();
    if rooflights_only {
        checks.push(DaylightCheck {
            name: format!("D ≥ {:.1} % ({et:.0} lx) over 95 % of the area", to_df(et)),
            needed: to_df(et),
            reached: res.over_95,
        });
    } else {
        checks.push(DaylightCheck {
            name: format!("D ≥ {:.1} % ({et:.0} lx) over 50 % of the area", to_df(et)),
            needed: to_df(et),
            reached: res.over_half,
        });
        checks.push(DaylightCheck {
            name: format!("D ≥ {:.1} % ({etm:.0} lx) over 95 % of the area", to_df(etm)),
            needed: to_df(etm),
            reached: res.over_95,
        });
    }
    checks
}

/// "Wall 2 · 6.00 m · (8.0, 0.0) → (8.0, 6.0)".
pub fn wall_label(outline: &[DVec2], k: usize) -> String {
    if k >= outline.len() {
        return format!("Wall {} (not in this room)", k + 1);
    }
    let (a, b) = (outline[k], outline[(k + 1) % outline.len()]);
    format!("Wall {} · {:.2} m · ({:.1}, {:.1}) → ({:.1}, {:.1})", k + 1, a.distance(b), a.x, a.y, b.x, b.y)
}

/// Windows and rooflights list, and the daylight settings.
pub fn openings_panel(
    ui: &mut egui::Ui,
    room: &mut crate::app::Room,
    outline: &[DVec2],
    open: &mut Option<usize>,
    centre: DVec2,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Add");
        if ui.button("Window").clicked() {
            // On the longest wall, centred.
            let (k, len) = (0..outline.len())
                .map(|k| (k, outline[k].distance(outline[(k + 1) % outline.len()])))
                .fold((0, 0.0), |best, w| if w.1 > best.1 { w } else { best });
            room.openings.push(OpeningItem::window(k, ((len - 1.5) / 2.0).max(0.0)));
            *open = Some(room.openings.len() - 1);
        }
        if ui.button("Rooflight").clicked() {
            room.openings.push(OpeningItem::rooflight(centre));
            *open = Some(room.openings.len() - 1);
        }
        if ui.button("Door").on_hover_text("An opening into the room next door, taken from the same floor plan").clicked() {
            let (k, len) = (0..outline.len())
                .map(|k| (k, outline[k].distance(outline[(k + 1) % outline.len()])))
                .fold((0, 0.0), |best, w| if w.1 > best.1 { w } else { best });
            room.openings.push(OpeningItem::door(k, ((len - 0.9) / 2.0).max(0.0)));
            *open = Some(room.openings.len() - 1);
        }
    });
    if room.openings.is_empty() {
        ui.label(
            RichText::new("No windows. Add one here, or use “Add windows” on the plan: click a wall for a window, the ceiling area for a rooflight.")
                .weak()
                .small(),
        );
    }
    let mut remove = None;
    let mut duplicate = None;
    let ceiling = crate::room::ceiling(room, outline);
    for (k, item) in room.openings.iter_mut().enumerate() {
        let header = egui::CollapsingHeader::new(format!("{} {}", item.name, k + 1)).id_salt(("opening", k));
        let header = if *open == Some(k) { header.open(Some(true)) } else { header };
        header.show(ui, |ui| {
            egui::Grid::new(("opening_grid", k)).num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut item.name);
                ui.end_row();
                ui.label("Type");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut item.kind, OpeningKind::Window, "Window");
                    ui.selectable_value(&mut item.kind, OpeningKind::Rooflight, "Rooflight");
                });
                ui.end_row();
                match item.kind {
                    OpeningKind::Window => {
                        ui.label("Wall");
                        egui::ComboBox::from_id_salt(("opening_wall", k))
                            .width(170.0)
                            .selected_text(format!("Wall {}", item.wall + 1))
                            .show_ui(ui, |ui| {
                                for w in 0..outline.len() {
                                    ui.selectable_value(&mut item.wall, w, wall_label(outline, w));
                                }
                            });
                        ui.end_row();
                        num(ui, "From wall start (m)", &mut item.offset, 0.0..=1000.0);
                        num(ui, "Width (m)", &mut item.width, 0.05..=1000.0);
                        num(ui, "Sill height (m)", &mut item.sill, 0.0..=50.0);
                        num(ui, if item.internal { "Height (m)" } else { "Window height (m)" }, &mut item.height, 0.05..=50.0);
                        ui.label("Leads");
                        ui.horizontal(|ui| {
                            ui.selectable_value(&mut item.internal, false, "Outside");
                            ui.selectable_value(&mut item.internal, true, "Into another room")
                                .on_hover_text("A door or internal glazing: light passes between this room and the one on the other side of the wall");
                        });
                        ui.end_row();
                    }
                    OpeningKind::Rooflight => {
                        num(ui, "Centre x (m)", &mut item.x, -1000.0..=1000.0);
                        num(ui, "Centre y (m)", &mut item.y, -1000.0..=1000.0);
                        num(ui, "Length (m)", &mut item.length, 0.05..=500.0);
                        num(ui, "Width (m)", &mut item.depth, 0.05..=500.0);
                        num(ui, "Rotation (°)", &mut item.rotation_deg, -360.0..=360.0);
                    }
                }
                let reveal = match item.kind {
                    OpeningKind::Window => "Reveal depth (m)",
                    OpeningKind::Rooflight => "Well depth (m)",
                };
                if item.lets_daylight_in() {
                    num(ui, reveal, &mut item.reveal, 0.0..=5.0);
                    if item.kind == OpeningKind::Window {
                        num(ui, "Overhang depth (m)", &mut item.overhang_depth, 0.0..=10.0);
                        if item.overhang_depth > 0.0 {
                            num(ui, "Overhang above head (m)", &mut item.overhang_above, 0.0..=10.0);
                            num(ui, "Overhang past sides (m)", &mut item.overhang_extend, 0.0..=10.0);
                        }
                        num(ui, "Side fin depth (m)", &mut item.fin_depth, 0.0..=10.0);
                    }
                    ui.label("Blinds");
                    ui.checkbox(&mut item.blinds, "Blinds inside")
                        .on_hover_text("Closed against direct sun: in a year by the IES LM-83 rule, at one moment as chosen under Sunlight");
                    ui.end_row();
                    if item.blinds {
                        pct(ui, "Light through closed blinds", &mut item.blind_transmittance);
                    }
                }
                ui.label("Glazing");
                ui.checkbox(&mut item.glazed, "Glazed").on_hover_text("Off: an open, unglazed opening");
                ui.end_row();
                if item.glazed {
                    pct(ui, "Light transmittance τv", &mut item.transmittance);
                    pct(ui, "Glazed share (frame)", &mut item.frame_factor);
                    pct(ui, "Dirt allowance", &mut item.dirt_factor);
                }
            });
            if item.glazed {
                ui.label(
                    RichText::new(format!("Effective transmittance {:.0} % (τv × frame × dirt)", item.effective_transmittance() * 100.0))
                        .weak()
                        .small(),
                );
            }
            if item.kind == OpeningKind::Window {
                if item.wall >= outline.len() {
                    ui.colored_label(egui::Color32::from_rgb(220, 80, 80), "⚠ This wall is not in the room: the window is left out");
                } else {
                    let (a, b) = (outline[item.wall], outline[(item.wall + 1) % outline.len()]);
                    let len = a.distance(b);
                    // The wall's top over the window: lowest at one of its ends (the ceiling is concave).
                    let at = |s: f64| ceiling.at(a + (b - a) / len * s.clamp(0.0, len));
                    let top = at(item.offset).min(at(item.offset + item.width));
                    if item.offset + item.width > len + 1e-9 || item.sill + item.height > top + 1e-9 {
                        ui.colored_label(egui::Color32::from_rgb(230, 170, 40), "⚠ Larger than the wall: cut at its edges");
                    }
                }
            }
            ui.horizontal(|ui| {
                if ui.small_button("Duplicate").clicked() {
                    duplicate = Some(k);
                }
                if ui.small_button("Remove").clicked() {
                    remove = Some(k);
                }
            });
        });
    }
    *open = None;
    if let Some(k) = duplicate {
        let mut copy = room.openings[k].clone();
        match copy.kind {
            OpeningKind::Window => copy.offset += copy.width + 0.5,
            OpeningKind::Rooflight => copy.x += copy.length + 0.5,
        }
        room.openings.push(copy);
    }
    if let Some(k) = remove {
        room.openings.remove(k);
    }

    if room.openings.iter().any(OpeningItem::lets_daylight_in) {
        ui.add_space(4.0);
        egui::Grid::new("daylight_settings").num_columns(2).show(ui, |ui| {
            let d = &mut room.daylight;
            ui.label("Sky");
            egui::ComboBox::from_id_salt("sky")
                .selected_text(d.sky_name())
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut d.sky, SkyChoice::CieOvercast, "CIE standard overcast sky");
                    ui.selectable_value(&mut d.sky, SkyChoice::Uniform, "uniform sky");
                });
            ui.end_row();
            pct(ui, "Ground reflectance", &mut d.ground_reflectance);
            num(ui, "Site median diffuse (lx)", &mut d.median_external_lx, 1000.0..=50_000.0);
            ui.label("EN 17037 level");
            ui.horizontal(|ui| {
                for l in [Level::Minimum, Level::Medium, Level::High] {
                    ui.selectable_value(&mut d.level, l, l.name());
                }
            });
            ui.end_row();
        });
        ui.label(
            RichText::new("Median external diffuse illuminance: see EN 17037 Annex A for your location (14 000 lx ≈ London).")
                .weak()
                .small(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use calc::Stats;

    fn results(values: Vec<f64>) -> DaylightResults {
        let scene = calc::radiosity::Scene::rectangle(4.0, 4.0, 3.0, Default::default());
        let prepared = calc::radiosity::prepare(&scene);
        let sol = calc::daylight::solve(&scene, &prepared, Default::default(), 1e-4);
        let stats = Stats::of(&values);
        DaylightResults::new(Arc::new(sol), GridResult { nu: values.len(), nv: 1, values, stats })
    }

    #[test]
    fn shares_of_the_area_and_en17037() {
        // 20 points: 1, 2, …, 20 %. Half reach 11 % or more; 95 % (19 points) reach 2 %.
        let r = results((1..=20).map(f64::from).chain([f64::NAN]).collect());
        assert_eq!(r.over_half, 11.0);
        assert_eq!(r.over_95, 2.0);
        let inputs = DaylightInputs { median_external_lx: 15_000.0, ..Default::default() };
        let checks = en17037(&inputs, &r, false);
        assert_eq!(checks.len(), 2);
        assert!((checks[0].needed - 2.0).abs() < 1e-12 && checks[0].met());
        assert!((checks[1].needed - 100.0 / 150.0).abs() < 1e-12 && checks[1].met());
        let roof = en17037(&inputs, &r, true);
        assert_eq!(roof.len(), 1);
        assert!(roof[0].met());
        let high = DaylightInputs { level: Level::High, ..inputs };
        // High: 750 lx is 5 % (met by 11 %), 500 lx is 3.33 % (not met by 2 %).
        let high = en17037(&high, &r, false);
        assert!(high[0].met() && !high[1].met());
    }

    #[test]
    fn window_maps_to_its_wall() {
        let outline = vec![DVec2::ZERO, DVec2::new(8.0, 0.0), DVec2::new(8.0, 6.0), DVec2::new(0.0, 6.0)];
        let w = OpeningItem { wall: 1, offset: 2.0, width: 1.5, ..OpeningItem::default() };
        let (a, b) = w.wall_segment(&outline).unwrap();
        assert!(a.distance(DVec2::new(8.0, 2.0)) < 1e-12 && b.distance(DVec2::new(8.0, 3.5)) < 1e-12);
        assert!((w.effective_transmittance() - 0.70 * 0.80 * 0.90).abs() < 1e-12);
        let open = OpeningItem { glazed: false, ..w.clone() };
        assert_eq!(open.to_calc().transmittance, 1.0);
        assert!(OpeningItem { wall: 9, ..w }.wall_segment(&outline).is_none());
    }
}

#[cfg(test)]
mod app_tests {
    use super::*;
    use crate::app::RGLightApp;
    use glam::DVec3;

    #[test]
    fn daylight_without_luminaires_and_kept_while_luminaires_change() {
        let mut app = RGLightApp::with_files(Vec::new());
        app.recalculate_now();
        assert!(app.daylight.is_none());
        app.room.openings.push(OpeningItem::window(0, 3.0));
        app.recalculate_now();
        assert!(app.result.is_none(), "no luminaires, no electric light");
        let first = app.daylight.clone().expect("daylight with a window");
        let avg = first.grid.stats.avg;
        assert!(avg > 0.3 && avg < 20.0, "average daylight factor {avg}");
        // Near the window is brighter than far from it.
        let near = app.daylight_at(DVec3::new(3.75, 0.8, 0.8), DVec3::Z).unwrap();
        let far = app.daylight_at(DVec3::new(3.75, 5.5, 0.8), DVec3::Z).unwrap();
        assert!(near.0 + near.1 > 3.0 * (far.0 + far.1), "near {near:?}, far {far:?}");

        // Changing something that is not daylight keeps the daylight solution.
        app.room.maintenance_factor = 0.7;
        app.recalculate_now();
        assert!(Arc::ptr_eq(&first.solution, &app.daylight.as_ref().unwrap().solution));

        // A larger window lets in more daylight.
        app.room.openings[0].width = 3.0;
        app.recalculate_now();
        assert!(app.daylight.as_ref().unwrap().grid.stats.avg > avg * 1.5);
    }
}
