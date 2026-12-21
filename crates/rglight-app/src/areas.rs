//! User-defined calculation areas: EN 12464-1 task areas (with their
//! immediate surrounding band) and free calculation grids, horizontal or vertical.

use crate::app::num;
use crate::room::FurnitureItem;
use crate::standards::{self, TASKS};
use calc::radiosity::Furniture;
use calc::{en12464_spacing, geometry, CalcGrid};
use eframe::egui::{self, RichText};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum AreaKind {
    /// Checked against the requirement, with its surrounding band.
    #[default]
    Task,
    /// Results only.
    Grid,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Plane {
    #[default]
    Horizontal,
    /// Standing upright along the area's length, facing its +depth side.
    Vertical,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CalcArea {
    pub name: String,
    pub kind: AreaKind,
    pub plane: Plane,
    /// Centre in plan (m).
    pub x: f64,
    pub y: f64,
    /// Size along the area's own axes (m). For a vertical grid, `depth` is its height.
    pub length: f64,
    pub depth: f64,
    pub rotation_deg: f64,
    /// Height of a horizontal area, or the bottom edge of a vertical one (m).
    pub elevation: f64,
    pub auto_spacing: bool,
    pub spacing: f64,
    /// Task areas: a task id from the standards table; `None` = the room's requirement.
    pub task: Option<String>,
    /// Task areas: also calculate the immediate surrounding band.
    pub surrounding: bool,
    /// A high-risk task area for emergency lighting (EN 1838).
    pub high_risk: bool,
    pub surrounding_width: f64,
}

impl Default for CalcArea {
    fn default() -> Self {
        Self {
            name: "Task area".into(),
            kind: AreaKind::Task,
            plane: Plane::Horizontal,
            x: 0.0,
            y: 0.0,
            length: 1.6,
            depth: 0.8,
            rotation_deg: 0.0,
            elevation: 0.8,
            auto_spacing: true,
            spacing: 0.2,
            task: None,
            surrounding: true,
            surrounding_width: 0.5,
            high_risk: false,
        }
    }
}

/// Points this close above a furniture surface still count as on it (m), so a
/// task area at desk-top height is not taken to be inside the desk.
const ON_SURFACE: f64 = 1e-3;

impl CalcArea {
    fn axes(&self) -> (DVec2, DVec2) {
        let (s, c) = self.rotation_deg.to_radians().sin_cos();
        (DVec2::new(c, s), DVec2::new(-s, c))
    }

    fn centre(&self) -> DVec2 {
        DVec2::new(self.x, self.y)
    }

    /// Rectangle corners in plan, expanded by `grow` on every side (anticlockwise).
    /// A vertical grid is drawn as its base line (zero depth).
    pub fn corners(&self, grow: f64) -> [DVec2; 4] {
        let (ex, ey) = self.axes();
        let hl = self.length / 2.0 + grow;
        let hd = if self.plane == Plane::Vertical { grow } else { self.depth / 2.0 + grow };
        let c = self.centre();
        [c - ex * hl - ey * hd, c + ex * hl - ey * hd, c + ex * hl + ey * hd, c - ex * hl + ey * hd]
    }

    /// Whether a plan point lies inside the (horizontal) area.
    pub fn contains(&self, p: DVec2) -> bool {
        let (ex, ey) = self.axes();
        let d = p - self.centre();
        d.dot(ex).abs() <= self.length / 2.0 && d.dot(ey).abs() <= self.depth / 2.0
    }

    pub fn spacing_used(&self) -> f64 {
        if self.auto_spacing { en12464_spacing(self.length.max(self.depth)) } else { self.spacing.max(0.01) }
    }

    /// The area's calculation grid. Points inside furniture are left out.
    pub fn grid(&self, furniture: &[Furniture]) -> CalcGrid {
        let (ex, ey) = self.axes();
        let sp = self.spacing_used();
        let count = |len: f64| ((len / sp).ceil() as usize).clamp(1, 2000);
        let base = (self.centre() - ex * self.length / 2.0).extend(self.elevation);
        let mut grid = match self.plane {
            Plane::Horizontal => CalcGrid {
                name: self.name.clone(),
                origin: base - (ey * self.depth / 2.0).extend(0.0),
                u: (ex * self.length).extend(0.0),
                v: (ey * self.depth).extend(0.0),
                nu: count(self.length),
                nv: count(self.depth),
                normal: DVec3::Z,
                mask: Vec::new(),
            },
            Plane::Vertical => CalcGrid {
                name: self.name.clone(),
                origin: base,
                u: (ex * self.length).extend(0.0),
                v: DVec3::Z * self.depth,
                nu: count(self.length),
                nv: count(self.depth),
                normal: ey.extend(0.0),
                mask: Vec::new(),
            },
        };
        mask_grid(&mut grid, |p| !furniture.iter().any(|f| f.contains(p + DVec3::Z * ON_SURFACE)));
        grid
    }

    /// The immediate surrounding band of a task area: `surrounding_width` wide,
    /// inside the room, outside the task area and furniture.
    pub fn surrounding_grid(&self, outline: &[DVec2], furniture: &[Furniture]) -> Option<CalcGrid> {
        if self.kind != AreaKind::Task || self.plane != Plane::Horizontal || !self.surrounding {
            return None;
        }
        let w = self.surrounding_width.max(0.05);
        let band = CalcArea {
            name: format!("{} surroundings", self.name),
            length: self.length + 2.0 * w,
            depth: self.depth + 2.0 * w,
            auto_spacing: false,
            spacing: self.spacing_used(),
            ..self.clone()
        };
        let mut grid = band.grid(furniture);
        let keep: Vec<bool> = (0..grid.nu * grid.nv)
            .map(|k| {
                let p = grid.point(k % grid.nu, k / grid.nu);
                grid.is_active(k % grid.nu, k / grid.nu)
                    && geometry::contains(outline, p.truncate())
                    && !self.contains(p.truncate())
            })
            .collect();
        grid.mask = keep;
        grid.mask.iter().any(|&k| k).then_some(grid)
    }

    /// The task requirement for this area, or `room` when it follows the room.
    pub fn requirement(&self, room: standards::Requirement) -> standards::Requirement {
        self.task.as_deref().and_then(standards::task).map_or(room, |t| t.requirement)
    }
}

fn mask_grid(grid: &mut CalcGrid, keep: impl Fn(DVec3) -> bool) {
    grid.mask = (0..grid.nu * grid.nv).map(|k| keep(grid.point(k % grid.nu, k / grid.nu))).collect();
}

/// Desk-like furniture: a thin top raised off the floor.
pub fn is_desk_like(f: &FurnitureItem) -> bool {
    f.height <= 0.1 && f.elevation >= 0.3
}

/// A task area covering a desk top.
pub fn task_area_on(f: &FurnitureItem, number: usize) -> CalcArea {
    CalcArea {
        name: format!("Task area {number} ({})", f.name),
        x: f.x,
        y: f.y,
        length: f.length,
        depth: f.depth,
        rotation_deg: f.rotation_deg,
        elevation: f.elevation + f.height,
        ..CalcArea::default()
    }
}

/// Add a task area on every desk-like item that has none at its centre yet.
/// Returns how many were added.
pub fn add_task_areas_on_desks(areas: &mut Vec<CalcArea>, furniture: &[FurnitureItem]) -> usize {
    let mut added = 0;
    for f in furniture.iter().filter(|f| is_desk_like(f)) {
        let taken = areas.iter().any(|a| a.kind == AreaKind::Task && a.contains(DVec2::new(f.x, f.y)));
        if !taken {
            areas.push(task_area_on(f, areas.len() + 1));
            added += 1;
        }
    }
    added
}

/// The "Task areas and grids" panel.
pub fn areas_panel(
    ui: &mut egui::Ui,
    areas: &mut Vec<CalcArea>,
    open: &mut Option<usize>,
    furniture: &[FurnitureItem],
    centre: DVec2,
    workplane: f64,
) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Add");
        if ui.button("Task area").clicked() {
            areas.push(CalcArea {
                name: format!("Task area {}", areas.len() + 1),
                x: centre.x,
                y: centre.y,
                elevation: workplane,
                ..CalcArea::default()
            });
            *open = Some(areas.len() - 1);
        }
        if ui.button("Grid").on_hover_text("A calculation grid with results only, horizontal or vertical").clicked() {
            areas.push(CalcArea {
                name: format!("Grid {}", areas.len() + 1),
                kind: AreaKind::Grid,
                x: centre.x,
                y: centre.y,
                length: 2.0,
                depth: 1.0,
                elevation: workplane,
                ..CalcArea::default()
            });
            *open = Some(areas.len() - 1);
        }
        let desks = furniture.iter().filter(|f| is_desk_like(f)).count();
        if ui
            .add_enabled(desks > 0, egui::Button::new("On all desks"))
            .on_hover_text("A task area on every desk top that does not have one")
            .clicked()
        {
            add_task_areas_on_desks(areas, furniture);
        }
    });
    if areas.is_empty() {
        ui.label(
            RichText::new("No task areas: the whole workplane is checked. Draw one on the plan or add one here.")
                .weak()
                .small(),
        );
    }
    let mut remove = None;
    let mut duplicate = None;
    for (k, a) in areas.iter_mut().enumerate() {
        let kind = match (a.kind, a.plane) {
            (AreaKind::Task, _) => "task area",
            (AreaKind::Grid, Plane::Horizontal) => "grid",
            (AreaKind::Grid, Plane::Vertical) => "vertical grid",
        };
        let header = egui::CollapsingHeader::new(format!("{} · {kind}", a.name)).id_salt(("area", k));
        let header = if *open == Some(k) { header.open(Some(true)) } else { header };
        header.show(ui, |ui| {
            egui::Grid::new(("area_grid", k)).num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut a.name);
                ui.end_row();
                ui.label("Type");
                ui.horizontal(|ui| {
                    ui.selectable_value(&mut a.kind, AreaKind::Task, "Task area");
                    ui.selectable_value(&mut a.kind, AreaKind::Grid, "Grid");
                });
                ui.end_row();
                if a.kind == AreaKind::Task {
                    a.plane = Plane::Horizontal;
                    ui.label("Requirement");
                    egui::ComboBox::from_id_salt(("area_task", k))
                        .width(200.0)
                        .selected_text(a.task.as_deref().map_or("Same as room".into(), standards::task_label))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut a.task, None, "Same as room");
                            for t in TASKS {
                                ui.selectable_value(&mut a.task, Some(t.id.to_string()), format!("{}: {}", t.area, t.name));
                            }
                        });
                    ui.end_row();
                } else {
                    ui.label("Plane");
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut a.plane, Plane::Horizontal, "Horizontal");
                        ui.selectable_value(&mut a.plane, Plane::Vertical, "Vertical");
                    });
                    ui.end_row();
                }
                num(ui, "Centre x (m)", &mut a.x, -1000.0..=1000.0);
                num(ui, "Centre y (m)", &mut a.y, -1000.0..=1000.0);
                num(ui, "Length (m)", &mut a.length, 0.05..=500.0);
                let (depth, elev) = match a.plane {
                    Plane::Horizontal => ("Depth (m)", "Height (m)"),
                    Plane::Vertical => ("Height of grid (m)", "Bottom edge at (m)"),
                };
                num(ui, depth, &mut a.depth, 0.05..=500.0);
                num(ui, elev, &mut a.elevation, 0.0..=100.0);
                num(ui, "Rotation (°)", &mut a.rotation_deg, -360.0..=360.0);
                ui.label("Grid spacing");
                ui.horizontal(|ui| {
                    ui.checkbox(&mut a.auto_spacing, "EN 12464-1 auto");
                    if a.auto_spacing {
                        ui.label(RichText::new(format!("{:.2} m", a.spacing_used())).monospace());
                    } else {
                        ui.add(egui::DragValue::new(&mut a.spacing).range(0.02..=10.0).speed(0.01).suffix(" m"));
                    }
                });
                ui.end_row();
                if a.kind == AreaKind::Task {
                    ui.label("Surroundings");
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut a.surrounding, "band");
                        ui.add_enabled(
                            a.surrounding,
                            egui::DragValue::new(&mut a.surrounding_width).range(0.1..=5.0).speed(0.05).suffix(" m"),
                        );
                    });
                    ui.end_row();
                    ui.label("Emergency");
                    ui.checkbox(&mut a.high_risk, "High-risk task")
                        .on_hover_text("EN 1838: in an emergency, at least 10 % of the task's illuminance and 15 lx, uniformity 0.1");
                    ui.end_row();
                }
            });
            if a.plane == Plane::Vertical {
                ui.label(RichText::new("Measures light arriving from the side the arrow on the plan points to.").weak().small());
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
        let mut copy = areas[k].clone();
        copy.name = format!("{} copy", copy.name);
        copy.x += 0.3;
        copy.y += 0.3;
        areas.push(copy);
    }
    if let Some(k) = remove {
        areas.remove(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room() -> Vec<DVec2> {
        geometry::normalise(&[DVec2::ZERO, DVec2::new(6.0, 0.0), DVec2::new(6.0, 4.0), DVec2::new(0.0, 4.0)])
    }

    #[test]
    fn desk_task_area_sits_on_the_desk_top_and_is_not_masked() {
        let desk = FurnitureItem::desk(DVec2::new(2.0, 2.0));
        let a = task_area_on(&desk, 1);
        assert!((a.elevation - 0.75).abs() < 1e-12);
        let g = a.grid(&[desk.to_calc()]);
        assert!(g.mask.iter().all(|&k| k), "points on the desk top must be kept");
        // Auto spacing for a 1.6 m area: 0.2 · 5^log10(1.6) ≈ 0.28 m → 6 × 3 points.
        assert_eq!((g.nu, g.nv), (6, 3));
        assert!((g.point(0, 0).z - 0.75).abs() < 1e-12);
    }

    #[test]
    fn surrounding_band_excludes_the_task_area_and_the_outside() {
        // A task area in the corner: part of its band falls outside the room.
        let a = CalcArea { x: 0.9, y: 0.5, length: 1.6, depth: 0.8, ..CalcArea::default() };
        let g = a.surrounding_grid(&room(), &[]).unwrap();
        for k in 0..g.nu * g.nv {
            let p = g.point(k % g.nu, k / g.nu).truncate();
            let inside_room = geometry::contains(&room(), p);
            assert_eq!(g.is_active(k % g.nu, k / g.nu), inside_room && !a.contains(p), "{p}");
        }
        assert!(g.mask.iter().any(|&k| k));
    }

    #[test]
    fn rotated_and_vertical_grids() {
        let a = CalcArea { x: 3.0, y: 2.0, length: 2.0, depth: 1.0, rotation_deg: 90.0, ..CalcArea::default() };
        let g = a.grid(&[]);
        // Rotated 90°: the length runs along +y.
        assert!(g.u.y > 1.99 && g.u.x.abs() < 1e-9);
        assert!(a.contains(DVec2::new(3.0, 2.9)) && !a.contains(DVec2::new(3.6, 2.0)));
        let v = CalcArea { plane: Plane::Vertical, kind: AreaKind::Grid, rotation_deg: 0.0, ..a };
        let g = v.grid(&[]);
        assert!((g.normal - DVec3::Y).length() < 1e-12 && (g.v.z - 1.0).abs() < 1e-12);
        assert!(v.surrounding_grid(&room(), &[]).is_none());
    }

    #[test]
    fn desks_get_one_task_area_each() {
        let furniture = vec![
            FurnitureItem::desk(DVec2::new(1.0, 1.0)),
            FurnitureItem::cabinet(DVec2::new(5.0, 3.5)),
            FurnitureItem::desk(DVec2::new(4.0, 1.0)),
        ];
        let mut areas = Vec::new();
        assert_eq!(add_task_areas_on_desks(&mut areas, &furniture), 2);
        assert_eq!(add_task_areas_on_desks(&mut areas, &furniture), 0);
    }
}
