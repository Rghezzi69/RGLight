//! Buildings and walls outside the room: they hide the sky and the sun from the
//! windows and rooflights, and their faces reflect daylight in.

use crate::app::{num, pct};
use calc::daylight::Obstruction;
use calc::geometry;
use eframe::egui::{self, RichText};
use glam::DVec2;
use serde::{Deserialize, Serialize};

/// A block outside, in the room's plan coordinates, standing on the ground (floor level).
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct ObstructionItem {
    pub name: String,
    /// Centre of the footprint (m).
    pub x: f64,
    pub y: f64,
    /// Size along its own axes (m): length along the rotation, depth across it.
    pub length: f64,
    pub depth: f64,
    pub rotation_deg: f64,
    pub height: f64,
    /// Diffuse reflectance of its faces.
    pub reflectance: f64,
}

impl Default for ObstructionItem {
    fn default() -> Self {
        Self { name: "Building".into(), x: 0.0, y: 0.0, length: 20.0, depth: 10.0, rotation_deg: 0.0, height: 10.0, reflectance: 0.2 }
    }
}

impl ObstructionItem {
    /// A 20 × 10 m building 10 m high, 8 m in front of wall `wall` of `outline`, parallel to it.
    pub fn facing_wall(outline: &[DVec2], wall: usize) -> Self {
        let n = outline.len();
        let mut item = Self::default();
        if n < 3 {
            return item;
        }
        let (a, b) = (outline[wall % n], outline[(wall + 1) % n]);
        let along = (b - a).normalize_or_zero();
        // Outward: to the right of the edge in a counter-clockwise outline.
        let ccw = geometry::signed_area(outline) > 0.0;
        let out = if ccw { DVec2::new(along.y, -along.x) } else { DVec2::new(-along.y, along.x) };
        let c = (a + b) * 0.5 + out * (8.0 + item.depth / 2.0);
        item.x = c.x;
        item.y = c.y;
        item.rotation_deg = along.y.atan2(along.x).to_degrees();
        item
    }

    /// Footprint corners, counter-clockwise.
    pub fn footprint(&self) -> Vec<DVec2> {
        let (s, c) = self.rotation_deg.to_radians().sin_cos();
        let (u, v) = (DVec2::new(c, s) * self.length / 2.0, DVec2::new(-s, c) * self.depth / 2.0);
        let o = DVec2::new(self.x, self.y);
        vec![o - u - v, o + u - v, o + u + v, o - u + v]
    }

    pub fn to_calc(&self) -> Obstruction {
        Obstruction { footprint: self.footprint(), height: self.height.max(0.0), reflectance: self.reflectance.clamp(0.0, 1.0) }
    }

    /// Whether any part of the footprint is inside the room (it should stand outside).
    pub fn overlaps(&self, outline: &[DVec2]) -> bool {
        let f = self.footprint();
        f.iter().any(|&p| geometry::contains(outline, p))
            || outline.iter().any(|&p| geometry::contains(&f, p))
            || geometry::contains(outline, DVec2::new(self.x, self.y))
    }
}

/// The list of obstructions with their inputs. `open` opens one item's section.
pub fn obstructions_panel(ui: &mut egui::Ui, room: &mut crate::app::Room, outline: &[DVec2], open: &mut Option<usize>) {
    if ui.button("Add building").on_hover_text("A 20 × 10 m block, 10 m high, 8 m in front of the first window's wall").clicked() {
        let wall = room
            .openings
            .iter()
            .find(|o| o.kind == crate::openings::OpeningKind::Window && o.lets_daylight_in())
            .map(|o| o.wall)
            .unwrap_or_else(|| {
                (0..outline.len())
                    .max_by(|&i, &j| {
                        let len = |k: usize| outline[k].distance(outline[(k + 1) % outline.len()]);
                        len(i).total_cmp(&len(j))
                    })
                    .unwrap_or(0)
            });
        room.obstructions.push(ObstructionItem::facing_wall(outline, wall));
        *open = Some(room.obstructions.len() - 1);
    }
    if room.obstructions.is_empty() {
        ui.label(RichText::new("None: the sky is open down to the horizon.").weak().small());
        return;
    }
    let mut remove = None;
    let mut duplicate = None;
    for (k, item) in room.obstructions.iter_mut().enumerate() {
        let header = egui::CollapsingHeader::new(format!("{} {}", item.name, k + 1)).id_salt(("obstruction", k));
        let header = if *open == Some(k) { header.open(Some(true)) } else { header };
        header.show(ui, |ui| {
            egui::Grid::new(("obstruction_grid", k)).num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut item.name);
                ui.end_row();
                num(ui, "Centre x (m)", &mut item.x, -10_000.0..=10_000.0);
                num(ui, "Centre y (m)", &mut item.y, -10_000.0..=10_000.0);
                num(ui, "Length (m)", &mut item.length, 0.1..=10_000.0);
                num(ui, "Depth (m)", &mut item.depth, 0.1..=10_000.0);
                num(ui, "Rotation (°)", &mut item.rotation_deg, -360.0..=360.0);
                num(ui, "Height (m)", &mut item.height, 0.1..=1000.0);
                pct(ui, "Reflectance", &mut item.reflectance);
            });
            if item.overlaps(outline) {
                ui.colored_label(egui::Color32::from_rgb(230, 170, 40), "⚠ Overlaps the room: move it outside");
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
        let mut copy = room.obstructions[k].clone();
        let (s, c) = copy.rotation_deg.to_radians().sin_cos();
        copy.x += c * (copy.length + 2.0);
        copy.y += s * (copy.length + 2.0);
        room.obstructions.push(copy);
    }
    if let Some(k) = remove {
        room.obstructions.remove(k);
    }
    ui.label(
        RichText::new("Drag buildings on the plan; zoom out with the mouse wheel to see those further away. Ground level is the floor's level.")
            .weak()
            .small(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_building_stands_outside_in_front_of_the_wall() {
        // 8 × 6 m room, counter-clockwise; wall 0 runs along y = 0, so outside is y < 0.
        let outline = [DVec2::new(0.0, 0.0), DVec2::new(8.0, 0.0), DVec2::new(8.0, 6.0), DVec2::new(0.0, 6.0)];
        let b = ObstructionItem::facing_wall(&outline, 0);
        assert!((b.x - 4.0).abs() < 1e-9 && (b.y + 13.0).abs() < 1e-9, "centre ({}, {})", b.x, b.y);
        assert!(!b.overlaps(&outline));
        let f = b.footprint();
        assert!(f.iter().all(|p| p.y <= -8.0 + 1e-9) && f.iter().any(|p| (p.y + 8.0).abs() < 1e-9));
        // Wall 1 (x = 8): the building is east of it.
        let e = ObstructionItem::facing_wall(&outline, 1);
        assert!((e.x - 21.0).abs() < 1e-9 && (e.y - 3.0).abs() < 1e-9);
        assert!(ObstructionItem { x: 4.0, y: 3.0, ..ObstructionItem::default() }.overlaps(&outline));
    }
}
