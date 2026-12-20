//! Selecting several individually placed luminaires (from any groups) and
//! moving, rotating, arranging, duplicating or deleting them together.
//!
//! Array luminaires are not selectable: their positions come from the array's
//! rows and columns. "Make individual" turns an array into selectable points.

use crate::app::{bounds, RGLightApp};
use crate::groups::{Arrangement, LuminaireGroup, Point};
use crate::snap::{arrange, Arrange};
use eframe::egui::{self, RichText};
use glam::DVec2;

/// A placed luminaire: group index and point index within the group.
pub type Pick = (usize, usize);

/// Drop picks that no longer exist (after a delete, undo or group change).
pub fn validate(app: &mut RGLightApp) {
    let groups = &app.groups;
    app.selection.retain(|&(g, p)| {
        groups.get(g).is_some_and(|g| g.arrangement == crate::groups::Arrangement::Individual && p < g.points.len())
    });
    app.selection.dedup();
}

pub fn positions(app: &RGLightApp) -> Vec<Point> {
    app.selection.iter().map(|&(g, p)| app.groups[g].points[p]).collect()
}

fn write(app: &mut RGLightApp, pts: &[Point]) {
    for (&(g, p), &q) in app.selection.iter().zip(pts) {
        app.groups[g].points[p] = q;
    }
}

pub fn translate(app: &mut RGLightApp, d: DVec2) {
    let pts: Vec<Point> = positions(app).iter().map(|q| [q[0] + d.x, q[1] + d.y, q[2]]).collect();
    write(app, &pts);
}

/// Every individually placed luminaire.
pub fn select_all(app: &mut RGLightApp) {
    app.selection = app
        .groups
        .iter()
        .enumerate()
        .filter(|(_, g)| g.arrangement == crate::groups::Arrangement::Individual)
        .flat_map(|(gi, g)| (0..g.points.len()).map(move |p| (gi, p)))
        .collect();
}

pub fn delete(app: &mut RGLightApp) {
    let mut picks = std::mem::take(&mut app.selection);
    // Highest index first, so earlier indices stay valid.
    picks.sort_by(|a, b| b.cmp(a));
    picks.dedup();
    for (g, p) in picks {
        if let Some(group) = app.groups.get_mut(g)
            && p < group.points.len()
        {
            group.points.remove(p);
        }
    }
}

/// Copies of the selection shifted by `offset`, added to their own groups;
/// the copies become the selection.
pub fn duplicate(app: &mut RGLightApp, offset: DVec2) {
    let mut new = Vec::new();
    for &(g, p) in &app.selection.clone() {
        let q = app.groups[g].points[p];
        app.groups[g].points.push([q[0] + offset.x, q[1] + offset.y, q[2]]);
        new.push((g, app.groups[g].points.len() - 1));
    }
    app.selection = new;
}

/// Rotate the selected positions about the centre of their bounding box.
pub fn rotate(app: &mut RGLightApp, degrees: f64) {
    let mut pts = positions(app);
    crate::snap::rotate_points(&mut pts, degrees);
    write(app, &pts);
}

/// Turn each selected luminaire on the spot (positions stay).
pub fn turn(app: &mut RGLightApp, degrees: f64) {
    let pts: Vec<Point> =
        positions(app).iter().map(|q| [q[0], q[1], crate::snap::normalise_deg(q[2] + degrees)]).collect();
    write(app, &pts);
}

/// Move the selection into group `target` (an individual group), or into a new
/// individual group copied from the first selected luminaire's group. The
/// luminaires keep their position and the direction they face; they take the
/// target group's luminaire type, mounting height, tilt and dimming.
pub fn move_to_group(app: &mut RGLightApp, target: Option<usize>) {
    validate(app);
    let Some(&(first, _)) = app.selection.first() else { return };
    // Position and absolute direction of each selected luminaire.
    let moving: Vec<(f64, f64, f64)> =
        app.selection.iter().map(|&(g, p)| (app.groups[g].points[p][0], app.groups[g].points[p][1], app.groups[g].rotation_of(p))).collect();
    let target = match target {
        Some(t) if app.groups.get(t).is_some_and(|g| g.arrangement == Arrangement::Individual) => t,
        Some(_) => return,
        None => {
            let from = &app.groups[first];
            let group = LuminaireGroup {
                name: format!("Group {}", app.groups.len() + 1),
                points: Vec::new(),
                enabled: true,
                ..LuminaireGroup::individual("", from.luminaire, from.mounting_height)
            };
            let group = LuminaireGroup { rotation_deg: from.rotation_deg, tilt_deg: from.tilt_deg, dimming: from.dimming, ..group };
            app.groups.push(group);
            app.groups.len() - 1
        }
    };
    delete(app); // removes points only; group indices stay valid
    let base = app.groups[target].rotation_deg;
    let mut picks = Vec::new();
    for (x, y, abs) in moving {
        app.groups[target].points.push([x, y, crate::snap::normalise_deg(abs - base)]);
        picks.push((target, app.groups[target].points.len() - 1));
    }
    app.selection = picks;
    app.active_group = Some(target);
    app.open_group = Some(target);
}

/// The bar above the plan while luminaires are selected.
pub fn selection_bar(ui: &mut egui::Ui, app: &mut RGLightApp) {
    validate(app);
    let n = app.selection.len();
    let room = bounds(&app.outline);
    // Always shown (greyed out when empty) so the plan doesn't jump when selecting.
    ui.add_enabled_ui(n > 0, |ui| ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{n} selected")).strong());
        let mut act = |ui: &mut egui::Ui, label: &str, tip: &str, how: Arrange, min: usize| {
            if ui.add_enabled(n >= min, egui::Button::new(label).small()).on_hover_text(tip).clicked() {
                let mut pts = positions(app);
                arrange(&mut pts, how, room);
                write(app, &pts);
            }
        };
        act(ui, "Row", "Give the selected the same y (their average)", Arrange::Row, 2);
        act(ui, "Column", "Give the selected the same x (their average)", Arrange::Column, 2);
        act(ui, "Space x", "Keep the outermost two along x and space the rest evenly", Arrange::DistributeX, 3);
        act(ui, "Space y", "Keep the outermost two along y and space the rest evenly", Arrange::DistributeY, 3);
        act(ui, "Centre", "Move the selection to the middle of the room", Arrange::Centre, 1);
        ui.separator();
        let id = egui::Id::unique("selection_angle");
        let mut angle = ui.data_mut(|d| *d.get_temp_mut_or_insert_with(id, || 90.0f64));
        if ui.small_button("Rotate").on_hover_text("Turn the positions about their centre (anticlockwise)").clicked() {
            rotate(app, angle);
        }
        ui.add(egui::DragValue::new(&mut angle).range(-360.0..=360.0).speed(1.0).suffix("°").max_decimals(1));
        ui.data_mut(|d| d.insert_temp(id, angle));
        if ui.small_button("Turn 90°").on_hover_text("Turn each selected luminaire on the spot (R; Shift+R turns back)").clicked() {
            turn(app, 90.0);
        }
        ui.separator();
        // Move into another individual group, or a new one (to change type or mounting).
        let targets: Vec<(usize, String)> = app
            .groups
            .iter()
            .enumerate()
            .filter(|(_, g)| g.arrangement == Arrangement::Individual)
            .map(|(i, g)| (i, g.name.clone()))
            .collect();
        let mut chosen: Option<Option<usize>> = None;
        egui::ComboBox::from_id_salt("move_to_group").selected_text("Move to group").show_ui(ui, |ui| {
            for (i, name) in &targets {
                if ui.selectable_label(false, name).clicked() {
                    chosen = Some(Some(*i));
                }
            }
            if ui.selectable_label(false, "New group…").on_hover_text("Then pick its luminaire type in the panel").clicked() {
                chosen = Some(None);
            }
        });
        if let Some(t) = chosen {
            move_to_group(app, t);
        }
        ui.separator();
        if ui.small_button("Duplicate").on_hover_text("Copy the selection, shifted by one snap step × 10, and select the copies").clicked() {
            let s = (app.snap.step * 10.0).max(0.5);
            duplicate(app, DVec2::new(s, 0.0));
        }
        if ui.small_button("Delete").on_hover_text("Delete key").clicked() {
            delete(app);
        }
        if ui.small_button("Clear selection").on_hover_text("Esc").clicked() {
            app.selection.clear();
        }
        ui.label(RichText::new("arrows nudge (Shift ×10) · R turns · Ctrl+A all").weak().small());
    }));
}

/// Keyboard: Delete, Esc, Ctrl+A and arrow-key nudges. Call only while the
/// plan is shown and no text field has focus.
pub fn keys(ctx: &egui::Context, app: &mut RGLightApp) {
    use egui::{Key, KeyboardShortcut, Modifiers};
    let (del, esc, all, nudge, turns) = ctx.input_mut(|i| {
        let r = i.num_presses(Key::R) as f64;
        let turns = if i.modifiers.shift { -r } else { r };
        let del = i.consume_key(Modifiers::NONE, Key::Delete) || i.consume_key(Modifiers::NONE, Key::Backspace);
        let esc = i.key_pressed(Key::Escape);
        let all = i.consume_shortcut(&KeyboardShortcut::new(Modifiers::COMMAND, Key::A));
        let mut d = DVec2::ZERO;
        for (key, dir) in [
            (Key::ArrowLeft, DVec2::NEG_X),
            (Key::ArrowRight, DVec2::X),
            (Key::ArrowDown, DVec2::NEG_Y),
            (Key::ArrowUp, DVec2::Y),
        ] {
            // Count every press: several can arrive in one frame.
            d += dir * i.num_presses(key) as f64;
        }
        (del, esc, all, if i.modifiers.shift { d * 10.0 } else { d }, turns)
    });
    if all {
        select_all(app);
    }
    validate(app);
    if app.selection.is_empty() {
        return;
    }
    if del {
        delete(app);
    }
    if esc {
        app.selection.clear();
    }
    if turns != 0.0 {
        turn(app, 90.0 * turns);
    }
    if nudge != DVec2::ZERO {
        let step = if app.snap.grid { app.snap.step } else { 0.01 };
        translate(app, nudge * step);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app_with_two_groups() -> RGLightApp {
        let mut app = RGLightApp::with_files(Vec::new());
        let mut a = LuminaireGroup::individual("A", None, 3.0);
        a.points = vec![[1.0, 1.0, 0.0], [2.0, 1.0, 0.0], [3.0, 1.0, 0.0]];
        let mut b = LuminaireGroup::individual("B", None, 3.0);
        b.points = vec![[1.0, 4.0, 0.0], [2.0, 4.0, 0.0]];
        app.groups = vec![LuminaireGroup::array("Array", None, 3.0), a, b];
        app
    }

    #[test]
    fn select_all_skips_arrays() {
        let mut app = app_with_two_groups();
        select_all(&mut app);
        assert_eq!(app.selection, vec![(1, 0), (1, 1), (1, 2), (2, 0), (2, 1)]);
    }

    #[test]
    fn delete_across_groups_keeps_the_rest() {
        let mut app = app_with_two_groups();
        app.selection = vec![(1, 0), (2, 1), (1, 2)];
        delete(&mut app);
        assert_eq!(app.groups[1].points, vec![[2.0, 1.0, 0.0]]);
        assert_eq!(app.groups[2].points, vec![[1.0, 4.0, 0.0]]);
        assert!(app.selection.is_empty());
    }

    #[test]
    fn duplicate_selects_the_copies_and_move_keeps_offsets() {
        let mut app = app_with_two_groups();
        app.selection = vec![(1, 1), (2, 0)];
        duplicate(&mut app, DVec2::new(0.5, 0.0));
        assert_eq!(app.selection, vec![(1, 3), (2, 2)]);
        assert_eq!(positions(&app), vec![[2.5, 1.0, 0.0], [1.5, 4.0, 0.0]]);
        translate(&mut app, DVec2::new(0.0, -0.5));
        assert_eq!(positions(&app), vec![[2.5, 0.5, 0.0], [1.5, 3.5, 0.0]]);
        assert_eq!(app.groups[1].points[1], [2.0, 1.0, 0.0], "originals untouched");
    }

    #[test]
    fn moving_to_another_group_keeps_position_and_direction() {
        let mut app = app_with_two_groups();
        app.groups[1].rotation_deg = 30.0;
        app.groups[1].points[0][2] = 15.0; // faces 45°
        app.groups[2].rotation_deg = 90.0;
        app.selection = vec![(1, 0), (1, 2)];
        move_to_group(&mut app, Some(2));
        assert_eq!(app.groups[1].points, vec![[2.0, 1.0, 0.0]]);
        assert_eq!(app.groups[2].points.len(), 4);
        assert_eq!(app.groups[2].points[2], [1.0, 1.0, -45.0]);
        assert_eq!(app.groups[2].rotation_of(2), 45.0);
        assert_eq!(app.groups[2].rotation_of(3), 30.0);
        assert_eq!(app.selection, vec![(2, 2), (2, 3)]);
    }

    #[test]
    fn moving_to_a_new_group_copies_the_settings() {
        let mut app = app_with_two_groups();
        app.groups[2].mounting_height = 2.5;
        app.selection = vec![(2, 1)];
        move_to_group(&mut app, None);
        assert_eq!(app.groups.len(), 4);
        let g = &app.groups[3];
        assert_eq!((g.arrangement, g.mounting_height, g.points.clone()), (Arrangement::Individual, 2.5, vec![[2.0, 4.0, 0.0]]));
        assert_eq!(app.groups[2].points.len(), 1);
    }

    #[test]
    fn turning_keeps_positions() {
        let mut app = app_with_two_groups();
        app.selection = vec![(2, 0)];
        turn(&mut app, 90.0);
        turn(&mut app, 180.0);
        assert_eq!(app.groups[2].points[0], [1.0, 4.0, -90.0]);
    }

    #[test]
    fn validate_drops_stale_picks() {
        let mut app = app_with_two_groups();
        app.selection = vec![(0, 0), (1, 5), (2, 1), (9, 0)];
        validate(&mut app);
        assert_eq!(app.selection, vec![(2, 1)]);
    }
}