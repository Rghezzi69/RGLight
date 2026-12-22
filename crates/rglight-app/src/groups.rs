//! Luminaire groups: arrays and individually placed luminaires, each with its
//! own luminaire type, mounting height, aiming and dimming.

use crate::app::{bounds, num};
use calc::{array_layout, geometry};
use eframe::egui::{self, Color32, RichText};
use glam::DVec2;
use serde::{Deserialize, Serialize};

/// A placed luminaire: x, y (metres) and its own turn (degrees).
pub type Point = [f64; 3];

fn points_xy_or_xyt<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<Point>, D::Error> {
    let raw: Vec<Vec<f64>> = Vec::deserialize(d)?;
    raw.into_iter()
        .map(|v| match v.as_slice() {
            [x, y] => Ok([*x, *y, 0.0]),
            [x, y, t, ..] => Ok([*x, *y, *t]),
            _ => Err(serde::de::Error::custom("a luminaire point needs x and y")),
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Arrangement {
    /// A regular grid of rows × columns.
    #[default]
    Array,
    /// Luminaires placed one by one.
    Individual,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LuminaireGroup {
    pub name: String,
    /// Index into the project's luminaire library.
    pub luminaire: Option<usize>,
    pub enabled: bool,
    pub arrangement: Arrangement,
    pub rows: usize,
    pub cols: usize,
    /// Array only: fill `region` instead of the whole room.
    pub use_region: bool,
    /// x0, y0, x1, y1 in metres.
    pub region: [f64; 4],
    /// Individual only: x, y in plan (metres) and each luminaire's own turn
    /// (degrees, added to the group's rotation). Files from before the turn
    /// was added hold [x, y] and load with no turn.
    #[serde(deserialize_with = "points_xy_or_xyt")]
    pub points: Vec<Point>,
    pub mounting_height: f64,
    /// Mounted on the ceiling: each luminaire at the ceiling's height above it, following a slope.
    pub on_ceiling: bool,
    pub rotation_deg: f64,
    pub tilt_deg: f64,
    /// Aim each luminaire's downward axis at `aim_point` (x, y, z in metres), in place of
    /// the rotation and tilt.
    pub aim: bool,
    pub aim_point: [f64; 3],
    /// Outdoor sites: still lit after curfew, for the obtrusive light check.
    pub after_curfew: bool,
    /// Light output multiplier, 0–1 (power is assumed to scale with it).
    pub dimming: f64,
    /// Whether the luminaires light in an emergency (non-maintained: only then).
    pub emergency: crate::emergency::EmergencyMode,
    /// Share of the normal light output given in emergency operation, 0–1.
    pub emergency_output: f64,
}

impl Default for LuminaireGroup {
    fn default() -> Self {
        Self {
            name: "Group".into(),
            luminaire: None,
            enabled: true,
            arrangement: Arrangement::Array,
            rows: 2,
            cols: 3,
            use_region: false,
            region: [0.0, 0.0, 4.0, 3.0],
            points: Vec::new(),
            mounting_height: 3.0,
            on_ceiling: false,
            rotation_deg: 0.0,
            tilt_deg: 0.0,
            aim: false,
            aim_point: [0.0; 3],
            after_curfew: true,
            dimming: 1.0,
            emergency: crate::emergency::EmergencyMode::None,
            emergency_output: 1.0,
        }
    }
}

impl LuminaireGroup {
    pub fn array(name: &str, luminaire: Option<usize>, mounting_height: f64) -> Self {
        Self { name: name.into(), luminaire, mounting_height, ..Self::default() }
    }

    pub fn individual(name: &str, luminaire: Option<usize>, mounting_height: f64) -> Self {
        Self { arrangement: Arrangement::Individual, ..Self::array(name, luminaire, mounting_height) }
    }

    /// Plan positions of this group's luminaires inside `outline`.
    pub fn positions(&self, outline: &[DVec2]) -> Vec<DVec2> {
        match self.arrangement {
            Arrangement::Individual => self.points.iter().map(|&[x, y, _]| DVec2::new(x, y)).collect(),
            Arrangement::Array => {
                let (min, max) = if self.use_region {
                    let [x0, y0, x1, y1] = self.region;
                    (DVec2::new(x0.min(x1), y0.min(y1)), DVec2::new(x0.max(x1), y0.max(y1)))
                } else {
                    bounds(outline)
                };
                let span = max - min;
                array_layout(span.x, span.y, self.rows, self.cols, 0.0)
                    .into_iter()
                    .map(|p| p.truncate() + min)
                    .filter(|p| geometry::contains(outline, *p))
                    .collect()
            }
        }
    }

    /// Rotation of luminaire i (as listed by positions): the group's plus its own turn.
    pub fn rotation_of(&self, i: usize) -> f64 {
        let own = match self.arrangement {
            Arrangement::Individual => self.points.get(i).map_or(0.0, |p| p[2]),
            Arrangement::Array => 0.0,
        };
        self.rotation_deg + own
    }
}

/// The single rows × columns layout of project files before version 2.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct LegacyLayout {
    pub luminaire: Option<usize>,
    pub rows: usize,
    pub cols: usize,
    pub mounting_height: f64,
    pub rotation_deg: f64,
    pub tilt_deg: f64,
}

impl Default for LegacyLayout {
    fn default() -> Self {
        Self { luminaire: None, rows: 2, cols: 3, mounting_height: 3.0, rotation_deg: 0.0, tilt_deg: 0.0 }
    }
}

impl From<LegacyLayout> for LuminaireGroup {
    fn from(l: LegacyLayout) -> Self {
        Self {
            name: "Array".into(),
            luminaire: l.luminaire,
            rows: l.rows,
            cols: l.cols,
            mounting_height: l.mounting_height,
            rotation_deg: l.rotation_deg,
            tilt_deg: l.tilt_deg,
            ..Self::default()
        }
    }
}

/// What the groups panel asks the app to do.
pub struct PanelContext<'a> {
    pub names: &'a [String],
    pub outline: &'a [DVec2],
    pub room_height: f64,
    /// The highest point of the ceiling (the same as `room_height` when it is flat).
    pub ceiling_top: f64,
    pub default_luminaire: Option<usize>,
    /// An outdoor site: no ceiling, and groups can stay on after curfew.
    pub outdoor: bool,
}

/// The "Luminaires in the room" panel: add, edit, convert and remove groups.
pub fn groups_panel(
    ui: &mut egui::Ui,
    groups: &mut Vec<LuminaireGroup>,
    active: &mut Option<usize>,
    open: &mut Option<usize>,
    cx: PanelContext,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Add");
        if ui.button("Array").on_hover_text("Rows × columns over the room or an area").clicked() {
            groups.push(LuminaireGroup::array(&format!("Array {}", groups.len() + 1), cx.default_luminaire, cx.room_height));
            *active = Some(groups.len() - 1);
            *open = *active;
        }
        if ui.button("Individual").on_hover_text("Place luminaires one by one on the plan").clicked() {
            groups.push(LuminaireGroup::individual(
                &format!("Group {}", groups.len() + 1),
                cx.default_luminaire,
                cx.room_height,
            ));
            *active = Some(groups.len() - 1);
            *open = *active;
        }
    });
    if groups.is_empty() {
        ui.label(RichText::new("No luminaires placed. Add a group, or import a luminaire file.").weak().small());
    }

    let mut remove = None;
    let mut duplicate = None;
    for (k, g) in groups.iter_mut().enumerate() {
        let count = g.positions(cx.outline).len();
        let kind = match g.arrangement {
            Arrangement::Array => "array",
            Arrangement::Individual => "individual",
        };
        let marker = if *active == Some(k) { " (active)" } else { "" };
        let off = if g.enabled { "" } else { " (off)" };
        let header = egui::CollapsingHeader::new(format!("{} · {count} × {kind}{off}{marker}", g.name)).id_salt(("group", k));
        let header = if *open == Some(k) { header.open(Some(true)) } else { header };
        header.show(ui, |ui| {
            ui.radio_value(active, Some(k), "Active: new luminaires on the plan go here");
            egui::Grid::new(("group_grid", k)).num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut g.name);
                ui.end_row();
                ui.label("Luminaire");
                egui::ComboBox::from_id_salt(("group_lum", k))
                    .selected_text(g.luminaire.and_then(|i| cx.names.get(i).cloned()).unwrap_or("— none —".into()))
                    .show_ui(ui, |ui| {
                        for (i, n) in cx.names.iter().enumerate() {
                            ui.selectable_value(&mut g.luminaire, Some(i), n);
                        }
                    });
                ui.end_row();
                ui.label("Switched on");
                ui.checkbox(&mut g.enabled, "");
                ui.end_row();
                ui.label("Arrangement");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut g.arrangement, Arrangement::Array, "Array");
                    ui.selectable_value(&mut g.arrangement, Arrangement::Individual, "Individual");
                });
                ui.end_row();
                match g.arrangement {
                    Arrangement::Array => {
                        ui.label("Rows × columns");
                        ui.horizontal(|ui| {
                            ui.add(egui::DragValue::new(&mut g.rows).range(1..=100));
                            ui.label("×");
                            ui.add(egui::DragValue::new(&mut g.cols).range(1..=100));
                        });
                        ui.end_row();
                        ui.label("Area");
                        ui.checkbox(&mut g.use_region, "only part of the room");
                        ui.end_row();
                        if g.use_region {
                            num(ui, "From x (m)", &mut g.region[0], -1000.0..=1000.0);
                            num(ui, "From y (m)", &mut g.region[1], -1000.0..=1000.0);
                            num(ui, "To x (m)", &mut g.region[2], -1000.0..=1000.0);
                            num(ui, "To y (m)", &mut g.region[3], -1000.0..=1000.0);
                        }
                    }
                    Arrangement::Individual => {
                        ui.label("Placed");
                        ui.horizontal(|ui| {
                            ui.label(format!("{}", g.points.len()));
                            if !g.points.is_empty() && ui.small_button("Clear all").clicked() {
                                g.points.clear();
                            }
                        });
                        ui.end_row();
                    }
                }
                if cx.outdoor {
                    num(ui, "Pole height (m)", &mut g.mounting_height, 0.1..=100.0);
                } else {
                    ui.label("Mounting");
                    ui.checkbox(&mut g.on_ceiling, "On the ceiling")
                        .on_hover_text("Each luminaire at the ceiling above it, following a sloped ceiling");
                    ui.end_row();
                    if !g.on_ceiling {
                        num(ui, "Mounting height (m)", &mut g.mounting_height, 0.1..=100.0);
                    }
                }
                ui.label("Aiming");
                ui.checkbox(&mut g.aim, "Aim at a point")
                    .on_hover_text("Turn and tilt every luminaire of the group so its downward axis points at one spot, as floodlights on poles are aimed");
                ui.end_row();
                if g.aim {
                    num(ui, "Aim x (m)", &mut g.aim_point[0], -10000.0..=10000.0);
                    num(ui, "Aim y (m)", &mut g.aim_point[1], -10000.0..=10000.0);
                    num(ui, "Aim height (m)", &mut g.aim_point[2], -100.0..=1000.0);
                } else {
                    num(ui, "Rotation (°)", &mut g.rotation_deg, -360.0..=360.0);
                    num(ui, "Tilt (°)", &mut g.tilt_deg, -180.0..=180.0);
                }
                if cx.outdoor {
                    ui.label("After curfew");
                    ui.checkbox(&mut g.after_curfew, "still lit").on_hover_text("For the obtrusive light check after curfew");
                    ui.end_row();
                }
                ui.label("Dimming");
                let mut percent = g.dimming * 100.0;
                if ui
                    .add(egui::DragValue::new(&mut percent).range(0.0..=100.0).speed(0.5).suffix(" %").max_decimals(0))
                    .changed()
                {
                    g.dimming = percent / 100.0;
                }
                ui.end_row();
                ui.label("Emergency");
                egui::ComboBox::from_id_salt(("emergency_mode", k)).selected_text(g.emergency.name()).show_ui(ui, |ui| {
                    for m in crate::emergency::EmergencyMode::ALL {
                        ui.selectable_value(&mut g.emergency, m, m.name());
                    }
                });
                ui.end_row();
                if g.emergency != crate::emergency::EmergencyMode::None {
                    ui.label("Emergency output");
                    let mut percent = g.emergency_output * 100.0;
                    if ui
                        .add(egui::DragValue::new(&mut percent).range(1.0..=100.0).speed(0.5).suffix(" %").max_decimals(0))
                        .on_hover_text("Share of the luminaire's normal light given on its battery or central supply")
                        .changed()
                    {
                        g.emergency_output = percent / 100.0;
                    }
                    ui.end_row();
                }
            });
            if !g.on_ceiling && g.mounting_height > cx.ceiling_top + 1e-9 {
                ui.colored_label(Color32::from_rgb(230, 170, 40), "⚠ Above the ceiling: luminaires are placed at it");
            } else if !g.on_ceiling && g.mounting_height > cx.room_height + 1e-9 {
                ui.colored_label(
                    Color32::from_rgb(230, 170, 40),
                    "⚠ Above the sloped ceiling in places: luminaires there are placed at it",
                );
            }
            if g.arrangement == Arrangement::Individual && g.points.is_empty() {
                ui.label(RichText::new("Choose “Place luminaires” above the plan and click to add.").weak().small());
            }
            if g.arrangement == Arrangement::Individual && !g.points.is_empty() {
                arrange_section(ui, g, k, bounds(cx.outline));
            }
            ui.horizontal(|ui| {
                if g.arrangement == Arrangement::Array
                    && ui
                        .small_button("Make individual")
                        .on_hover_text("Keep these positions but let each luminaire be moved or deleted on its own")
                        .clicked()
                {
                    g.points = g.positions(cx.outline).iter().map(|p| [p.x, p.y, 0.0]).collect();
                    g.arrangement = Arrangement::Individual;
                }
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
        let mut copy = groups[k].clone();
        copy.name = format!("{} copy", copy.name);
        groups.push(copy);
    }
    if let Some(k) = remove {
        groups.remove(k);
        *active = match *active {
            Some(a) if a == k => None,
            Some(a) if a > k => Some(a - 1),
            other => other,
        };
    }
}

/// Line up, space out, centre and copy an individual group's luminaires.
fn arrange_section(ui: &mut egui::Ui, g: &mut LuminaireGroup, k: usize, room: (DVec2, DVec2)) {
    use crate::snap::{arrange, copies_with_offset, Arrange};
    egui::CollapsingHeader::new("Arrange").id_salt(("arrange", k)).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            let mut act = |ui: &mut egui::Ui, label: &str, tip: &str, how: Arrange, min: usize| {
                if ui.add_enabled(g.points.len() >= min, egui::Button::new(label).small()).on_hover_text(tip).clicked() {
                    arrange(&mut g.points, how, room);
                }
            };
            act(ui, "Row", "Give all the same y (their average)", Arrange::Row, 2);
            act(ui, "Column", "Give all the same x (their average)", Arrange::Column, 2);
            act(ui, "Space evenly in x", "Keep the outermost two along x and space the rest evenly", Arrange::DistributeX, 3);
            act(ui, "Space evenly in y", "Keep the outermost two along y and space the rest evenly", Arrange::DistributeY, 3);
            act(ui, "Centre in room", "Move them all together so they sit in the middle of the room", Arrange::Centre, 1);
        });
        // Copy settings live in egui's memory, per group.
        let id = egui::Id::unique(("copy_offset", k));
        let (mut n, mut dx, mut dy) = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || (1usize, 0.0f64, 1.0f64)));
        ui.horizontal_wrapped(|ui| {
            ui.label("Copy");
            ui.add(egui::DragValue::new(&mut n).range(1..=50).suffix(" ×"));
            ui.label("offset x");
            ui.add(egui::DragValue::new(&mut dx).speed(0.05).max_decimals(2).suffix(" m"));
            ui.label("y");
            ui.add(egui::DragValue::new(&mut dy).speed(0.05).max_decimals(2).suffix(" m"));
            if ui.small_button("Add copies").on_hover_text("Repeat all of this group's luminaires, each copy shifted by the offset").clicked() {
                let extra = copies_with_offset(&g.points, n, DVec2::new(dx, dy));
                g.points.extend(extra);
            }
        });
        ui.data_mut(|d| d.insert_temp(id, (n, dx, dy)));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l_outline() -> Vec<DVec2> {
        [(0.0, 0.0), (8.0, 0.0), (8.0, 3.0), (4.0, 3.0), (4.0, 6.0), (0.0, 6.0)]
            .map(|(x, y)| DVec2::new(x, y))
            .to_vec()
    }

    #[test]
    fn arrays_skip_positions_outside_the_room_and_respect_regions() {
        let o = l_outline();
        let g = LuminaireGroup { rows: 2, cols: 2, ..LuminaireGroup::default() };
        // 2 × 2 over the 8 × 6 bounding box: the one in the notch is dropped.
        assert_eq!(g.positions(&o).len(), 3);
        let r = LuminaireGroup { use_region: true, region: [0.0, 0.0, 4.0, 6.0], rows: 3, cols: 1, ..g };
        let p = r.positions(&o);
        assert_eq!(p.len(), 3);
        assert!(p.iter().all(|q| (q.x - 2.0).abs() < 1e-9));
    }

    #[test]
    fn legacy_layout_becomes_an_array_group() {
        let g: LuminaireGroup = LegacyLayout { luminaire: Some(0), rows: 4, ..LegacyLayout::default() }.into();
        assert_eq!((g.arrangement, g.rows, g.luminaire), (Arrangement::Array, 4, Some(0)));
    }
}
