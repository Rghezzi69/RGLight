//! Room shape and furniture: the data the user edits, and their panels.

use crate::app::{num, pct, Room};
use calc::geometry;
use calc::radiosity::Furniture;
use eframe::egui::{self, RichText};
use glam::{DVec2, DVec3};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum RoomShape {
    #[default]
    Rectangle,
    /// A rectangle with a rectangular notch cut from the corner at (length, width).
    LShape,
    /// Any outline typed as a list of corners.
    Custom,
}

pub const EXAMPLE_OUTLINE: &str = "0, 0\n10, 0\n10, 4\n6, 4\n6, 8\n0, 8";

/// The floor outline (anticlockwise, metres) for the room's current shape.
pub fn outline(room: &Room) -> Result<Vec<DVec2>, String> {
    let (l, w) = (room.length, room.width);
    let pts: Vec<DVec2> = match room.shape {
        RoomShape::Rectangle => vec![DVec2::ZERO, DVec2::new(l, 0.0), DVec2::new(l, w), DVec2::new(0.0, w)],
        RoomShape::LShape => {
            let (a, b) = (room.notch_length, room.notch_width);
            if a <= 0.0 || b <= 0.0 || a >= l || b >= w {
                return Err("the notch must be smaller than the room in both directions".into());
            }
            vec![
                DVec2::ZERO,
                DVec2::new(l, 0.0),
                DVec2::new(l, w - b),
                DVec2::new(l - a, w - b),
                DVec2::new(l - a, w),
                DVec2::new(0.0, w),
            ]
        }
        RoomShape::Custom => parse_outline(&room.outline_text)?,
    };
    geometry::validate_outline(&pts)
}

/// One corner per line: "x, y" (commas, semicolons or spaces between the numbers).
pub fn parse_outline(text: &str) -> Result<Vec<DVec2>, String> {
    let mut pts = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let nums: Vec<f64> = line
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse::<f64>())
            .collect::<Result<_, _>>()
            .map_err(|_| format!("line {}: expected two numbers, “x, y”", n + 1))?;
        match nums[..] {
            [x, y] if x.is_finite() && y.is_finite() => pts.push(DVec2::new(x, y)),
            _ => return Err(format!("line {}: expected two numbers, “x, y”", n + 1)),
        }
    }
    Ok(pts)
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct FurnitureItem {
    pub name: String,
    /// Centre of the footprint (m).
    pub x: f64,
    pub y: f64,
    /// Size along its own axes (m).
    pub length: f64,
    pub depth: f64,
    pub height: f64,
    /// Underside above the floor (m); a desk top is a thin box raised to desk height.
    pub elevation: f64,
    pub rotation_deg: f64,
    pub reflectance: f64,
}

impl Default for FurnitureItem {
    fn default() -> Self {
        Self::desk(DVec2::ZERO)
    }
}

impl FurnitureItem {
    /// A 1.6 × 0.8 m desk top at 0.72–0.75 m (legs are ignored).
    pub fn desk(at: DVec2) -> Self {
        Self {
            name: "Desk".into(),
            x: at.x,
            y: at.y,
            length: 1.6,
            depth: 0.8,
            height: 0.03,
            elevation: 0.72,
            rotation_deg: 0.0,
            reflectance: 0.5,
        }
    }

    pub fn cabinet(at: DVec2) -> Self {
        Self { name: "Cabinet".into(), length: 1.2, depth: 0.45, height: 2.0, elevation: 0.0, ..Self::desk(at) }
    }

    pub fn partition(at: DVec2) -> Self {
        Self {
            name: "Partition".into(),
            length: 1.6,
            depth: 0.05,
            height: 1.5,
            elevation: 0.0,
            reflectance: 0.4,
            ..Self::desk(at)
        }
    }

    pub fn to_calc(&self) -> Furniture {
        Furniture {
            centre: DVec2::new(self.x, self.y),
            size: DVec3::new(self.length, self.depth, self.height),
            elevation: self.elevation,
            rotation_deg: self.rotation_deg,
            reflectance: self.reflectance,
        }
    }
}

/// Room shape inputs. Returns nothing; the outline is recomputed from `room`.
pub fn shape_inputs(ui: &mut egui::Ui, room: &mut Room) {
    ui.horizontal(|ui| {
        ui.label("Shape");
        ui.selectable_value(&mut room.shape, RoomShape::Rectangle, "Rectangle");
        ui.selectable_value(&mut room.shape, RoomShape::LShape, "L-shaped");
        ui.selectable_value(&mut room.shape, RoomShape::Custom, "Custom");
    });
    egui::Grid::new("room_shape").num_columns(2).show(ui, |ui| match room.shape {
        RoomShape::Rectangle => {
            num(ui, "Length (m)", &mut room.length, 0.5..=500.0);
            num(ui, "Width (m)", &mut room.width, 0.5..=500.0);
        }
        RoomShape::LShape => {
            num(ui, "Length (m)", &mut room.length, 0.5..=500.0);
            num(ui, "Width (m)", &mut room.width, 0.5..=500.0);
            num(ui, "Notch length (m)", &mut room.notch_length, 0.1..=500.0);
            num(ui, "Notch width (m)", &mut room.notch_width, 0.1..=500.0);
        }
        RoomShape::Custom => {}
    });
    if room.shape == RoomShape::Custom {
        ui.label(RichText::new("Corners in order, one per line: x, y (metres)").small().weak());
        ui.add(
            egui::TextEdit::multiline(&mut room.outline_text)
                .font(egui::TextStyle::Monospace)
                .desired_rows(6)
                .desired_width(f32::INFINITY),
        );
    }
}

/// Furniture list with add, edit and remove. `centre` is where new items go.
pub fn furniture_panel(ui: &mut egui::Ui, items: &mut Vec<FurnitureItem>, open: &mut Option<usize>, centre: DVec2) {
    ui.horizontal_wrapped(|ui| {
        ui.label("Add");
        let mut add = |item: FurnitureItem| {
            items.push(item);
            *open = Some(items.len() - 1);
        };
        if ui.button("Desk").clicked() {
            add(FurnitureItem::desk(centre));
        }
        if ui.button("Cabinet").clicked() {
            add(FurnitureItem::cabinet(centre));
        }
        if ui.button("Partition").clicked() {
            add(FurnitureItem::partition(centre));
        }
    });
    if items.is_empty() {
        ui.label(RichText::new("No furniture. Items block and reflect light; drag them on the plan.").weak().small());
    }
    let mut remove = None;
    let mut duplicate = None;
    for (k, item) in items.iter_mut().enumerate() {
        let header = egui::CollapsingHeader::new(format!("{} {}", item.name, k + 1)).id_salt(("furniture", k));
        let header = if *open == Some(k) { header.open(Some(true)) } else { header };
        header.show(ui, |ui| {
            egui::Grid::new(("furniture_grid", k)).num_columns(2).show(ui, |ui| {
                ui.label("Name");
                ui.text_edit_singleline(&mut item.name);
                ui.end_row();
                num(ui, "x (m)", &mut item.x, -1000.0..=1000.0);
                num(ui, "y (m)", &mut item.y, -1000.0..=1000.0);
                num(ui, "Length (m)", &mut item.length, 0.01..=100.0);
                num(ui, "Depth (m)", &mut item.depth, 0.01..=100.0);
                num(ui, "Height (m)", &mut item.height, 0.01..=50.0);
                num(ui, "Raised by (m)", &mut item.elevation, 0.0..=50.0);
                num(ui, "Rotation (°)", &mut item.rotation_deg, -360.0..=360.0);
                pct(ui, "Reflectance", &mut item.reflectance);
            });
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
    // Opening is forced for one frame only, so the user can close it again.
    *open = None;
    if let Some(k) = duplicate {
        let mut copy = items[k].clone();
        copy.x += 0.3;
        copy.y += 0.3;
        items.push(copy);
    }
    if let Some(k) = remove {
        items.remove(k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outlines_for_each_shape() {
        let mut room = Room::default();
        assert_eq!(outline(&room).unwrap().len(), 4);
        room.shape = RoomShape::LShape;
        room.notch_length = 3.0;
        room.notch_width = 2.0;
        let l = outline(&room).unwrap();
        assert!((geometry::signed_area(&l) - (8.0 * 6.0 - 6.0)).abs() < 1e-9);
        room.notch_length = 9.0;
        assert!(outline(&room).is_err());
        room.shape = RoomShape::Custom;
        room.outline_text = EXAMPLE_OUTLINE.into();
        assert!((geometry::signed_area(&outline(&room).unwrap()) - 64.0).abs() < 1e-9);
        room.outline_text = "0 0\n1;0\nabc".into();
        assert!(outline(&room).unwrap_err().contains("line 3"));
    }
}
