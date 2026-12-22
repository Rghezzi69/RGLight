//! Plan view: room outline, false-colour illuminance grid, furniture (drag to
//! move) and luminaire markers.

use crate::app::{bounds, DragTarget, RGLightApp, PlanTool};
use crate::areas::{AreaKind, CalcArea, Plane};
use crate::groups::{Arrangement, LuminaireGroup};
use crate::openings::{OpeningItem, OpeningKind};
use crate::snap::{self, Guide};
use calc::geometry;
use eframe::egui::{self, Align2, Color32, CursorIcon, FontId, Key, Painter, PointerButton, Pos2, Rect, Sense, Shape, Stroke, Vec2};
use glam::{DVec2, DVec3};
use std::sync::Arc;

pub fn plan_view(ui: &mut egui::Ui, app: &mut RGLightApp) {
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut app.plan_tool, PlanTool::Select, "Select / move");
        ui.selectable_value(&mut app.plan_tool, PlanTool::Place, "Place luminaires");
        if app.room.outdoor {
            // A site has no task areas, windows or escape routes.
            if matches!(app.plan_tool, PlanTool::Area | PlanTool::Openings | PlanTool::Routes) {
                app.plan_tool = PlanTool::Select;
            }
        } else {
            ui.selectable_value(&mut app.plan_tool, PlanTool::Area, "Draw task area");
            ui.selectable_value(&mut app.plan_tool, PlanTool::Openings, "Add windows");
        }
        if app.room.underlay.is_some() {
            ui.selectable_value(&mut app.plan_tool, PlanTool::Trace, if app.room.outdoor { "Site from plan" } else { "Room from plan" });
        }
        if app.room.emergency.enabled && !app.room.outdoor {
            ui.selectable_value(&mut app.plan_tool, PlanTool::Routes, "Escape routes");
        }
        if (app.plan_zoom != 1.0 || app.plan_centre.is_some()) && ui.button("Fit view").clicked() {
            app.plan_zoom = 1.0;
            app.plan_centre = None;
        }
        let hint = match app.plan_tool {
            PlanTool::Place => match individual_target(app) {
                Some(g) => format!("Click to add to “{}” · right-click a luminaire to delete it · Ctrl+Z to undo", app.groups[g].name),
                None => "Click to place the first luminaire of a new group".to_string(),
            },
            PlanTool::Area => "Drag a rectangle to add a task area at workplane height".to_string(),
            PlanTool::Openings => {
                "Click a wall to add a window · click inside the room to add a rooflight · drag windows along the walls".to_string()
            }
            PlanTool::Trace => "Click inside an outline, or click the room's corners · Enter finishes · wheel zooms, drag pans"
                .to_string(),
            PlanTool::Routes => {
                "Click along the middle of an escape route · Enter or double-click finishes · Esc or right-click drops it".to_string()
            }
            PlanTool::Select => {
                "Click or box-drag on the floor to select luminaires · drag to move · Ctrl+Z to undo"
                    .to_string()
            }
        };
        ui.label(egui::RichText::new(hint).weak());
    });
    if app.plan_tool != PlanTool::Trace && app.layer_grid(app.shown_layer()).is_some() {
        let unit = app.shown_layer().unit();
        app.display.controls(ui, unit);
    }
    if !matches!(app.plan_tool, PlanTool::Area | PlanTool::Trace) {
        ui.horizontal_wrapped(|ui| {
            let s = &mut app.snap;
            ui.checkbox(&mut s.grid, "Snap to");
            egui::ComboBox::from_id_salt("snap_step")
                .width(60.0)
                .selected_text(snap::STEPS.iter().find(|(v, _)| *v == s.step).map_or("?", |(_, n)| *n))
                .show_ui(ui, |ui| {
                    for (v, n) in snap::STEPS {
                        ui.selectable_value(&mut s.step, v, n);
                    }
                });
            ui.checkbox(&mut s.align, "Align with luminaires and room")
                .on_hover_text("Line up with other luminaires, room corners and centre, and desk and task-area centres");
            ui.checkbox(&mut s.distances, "Wall distances");
            ui.label(egui::RichText::new("hold Alt to place freely").weak().small());
        });
    }
    if !ui.ctx().text_edit_focused() && !matches!(app.plan_tool, PlanTool::Trace | PlanTool::Routes) {
        crate::selection::keys(ui.ctx(), app);
    }
    if !matches!(app.plan_tool, PlanTool::Area | PlanTool::Trace | PlanTool::Routes) {
        crate::selection::selection_bar(ui, app);
    }
    let (resp, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
    let full = resp.rect;
    let legend_w = 70.0;
    // The legend keeps its strip; zoomed-in drawing stays left of it.
    let legend_painter = painter.clone();
    let painter = painter.with_clip_rect(Rect::from_min_max(full.min, Pos2::new(full.right() - legend_w, full.bottom())));
    // Left margin leaves room for the width dimension label.
    let area = Rect::from_min_max(full.min + Vec2::new(64.0, 24.0), full.max - Vec2::new(24.0 + legend_w, 36.0));
    if app.outline.len() < 3 {
        return;
    }
    let (min, max) = bounds(&app.outline);
    let span = max - min;
    // The view fits the room, or the whole floor plan while taking the room from it.
    let trace = app.plan_tool == PlanTool::Trace && app.room.underlay.is_some();
    if trace != app.plan_framed_underlay {
        app.plan_framed_underlay = trace;
        app.plan_zoom = 1.0;
        app.plan_centre = None;
    }
    let (fmin, fmax) = match app.room.underlay.as_ref().filter(|_| trace).and_then(|u| u.bounds()) {
        Some((a, b)) => (a.min(min), b.max(max)),
        None => (min, max),
    };
    let fspan = (fmax - fmin).max(DVec2::splat(1e-6));
    let fit = (area.width() as f64 / fspan.x).min(area.height() as f64 / fspan.y);
    if !(fit.is_finite() && fit > 0.0) {
        return;
    }
    let mid = area.center();
    let home = (fmin + fmax) * 0.5;
    // Wheel or pinch zooms about the pointer; the middle button pans (any button with the room tool).
    if let Some(hover) = resp.hover_pos() {
        let (scroll, pinch) = ui.input(|i| (i.smooth_scroll_delta.y as f64, i.zoom_delta() as f64));
        let factor = (scroll * 0.003).exp() * pinch;
        if (factor - 1.0).abs() > 1e-6 {
            let rel = |s: f64| DVec2::new((hover.x - mid.x) as f64 / s, -(hover.y - mid.y) as f64 / s);
            let w = app.plan_centre.unwrap_or(home) + rel(fit * app.plan_zoom);
            app.plan_zoom = (app.plan_zoom * factor).clamp(0.5, 500.0);
            app.plan_centre = Some(w - rel(fit * app.plan_zoom));
        }
    }
    if resp.dragged_by(PointerButton::Middle) || (trace && resp.dragged_by(PointerButton::Primary)) {
        let d = resp.drag_delta();
        let s = fit * app.plan_zoom;
        app.plan_centre = Some(app.plan_centre.unwrap_or(home) - DVec2::new(d.x as f64 / s, -d.y as f64 / s));
    }
    let scale = (fit * app.plan_zoom) as f32;
    let centre = app.plan_centre.unwrap_or(home);
    // World (x right, y up) → screen, and back.
    let to_screen = |x: f64, y: f64| Pos2::new(mid.x + (x - centre.x) as f32 * scale, mid.y - (y - centre.y) as f32 * scale);
    let to_world = |p: Pos2| DVec2::new(centre.x + ((p.x - mid.x) / scale) as f64, centre.y - ((p.y - mid.y) / scale) as f64);
    let screen_poly = |pts: &[DVec2]| pts.iter().map(|p| to_screen(p.x, p.y)).collect::<Vec<_>>();

    for piece in geometry::convex_pieces(&app.outline) {
        painter.add(Shape::convex_polygon(screen_poly(&piece), ui.visuals().extreme_bg_color, Stroke::NONE));
    }
    if trace {
        trace_view(ui, app, &resp, &painter, &to_screen, &to_world, scale, full);
        return;
    }

    // Electric light (lx), daylight factor (%) or sunlight (lx).
    let layer = app.shown_layer();
    let shown = app.layer_grid(layer);
    let max_lux = shown.map_or(0.0, |r| r.stats.max).max(1e-9);
    let (unit, decimals) = (layer.unit(), layer.decimals_up_to(max_lux));
    let has_shown = shown.is_some();
    if let Some(res) = shown {
        let g = app.layer_calc_grid(app.shown_layer());
        let du = g.u / g.nu as f64;
        let dv = g.v / g.nv as f64;
        let cell_px = (du.length() as f32 * scale).min(dv.length() as f32 * scale);
        for j in 0..res.nv {
            for i in 0..res.nu {
                let lux = res.at(i, j);
                let Some(fill) = lux.is_finite().then(|| app.display.cell_fill(lux, max_lux)).flatten() else { continue };
                let corner = g.origin + du * i as f64 + dv * j as f64;
                let a = to_screen(corner.x, corner.y);
                let b = to_screen(corner.x + du.x + dv.x, corner.y + du.y + dv.y);
                painter.rect_filled(Rect::from_two_pos(a, b), 0.0, fill);
            }
        }
        // Point (x, y) of the grid on the screen.
        let at = |x: f64, y: f64| {
            let p = g.origin + du * (x + 0.5) + dv * (y + 0.5);
            to_screen(p.x, p.y)
        };
        let font_size = (cell_px * 0.32).clamp(9.0, 12.0);
        crate::display::draw(&painter, &app.display, res, max_lux, decimals, &at, ui.visuals().text_color(), font_size);
    }

    if let Some(u) = app.room.underlay.as_ref().filter(|u| u.show) {
        let colour = ui.visuals().text_color().gamma_multiply(0.45);
        u.draw(&painter, &to_screen, crate::underlay::visible_world(full, &to_world), colour);
        draw_other_rooms(&painter, app, &to_screen, ui.visuals().text_color().gamma_multiply(0.7));
    }

    // Symbols are drawn at least 6 px thick.
    let min_side = 6.0 / scale as f64;
    // Picking: luminaires (on their symbol, or within 9 px of the centre) take priority over furniture.
    let luminaire_at = |app: &RGLightApp, pos: Pos2| {
        let w = to_world(pos);
        app.luminaires
            .iter()
            .enumerate()
            .map(|(k, l)| {
                let on_symbol = symbol_outline(l, min_side).is_some_and(|o| geometry::contains(&o, w));
                (k, if on_symbol { 0.0 } else { to_screen(l.position.x, l.position.y).distance(pos) })
            })
            .filter(|&(_, d)| d <= 9.0)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(k, _)| k)
    };
    let furniture_at = |app: &RGLightApp, p: DVec2| {
        app.room.furniture.iter().rposition(|f| geometry::contains(&f.to_calc().footprint(), p))
    };
    // Buildings outside, picked anywhere on their footprint outside the room.
    let obstruction_at = |app: &RGLightApp, p: DVec2| {
        if geometry::contains(&app.outline, p) {
            return None;
        }
        app.room.obstructions.iter().rposition(|o| geometry::contains(&o.footprint(), p))
    };
    // An area is picked by its outline (within 6 px), so the desks inside stay draggable.
    let area_edge_at = |app: &RGLightApp, pos: Pos2| {
        app.room.areas.iter().rposition(|a| {
            let pts = a.corners(0.0).map(|p| to_screen(p.x, p.y));
            (0..4).any(|k| distance_to_segment(pos, pts[k], pts[(k + 1) % 4]) <= 6.0)
        })
    };
    // Windows within 7 px of their wall segment; rooflights anywhere inside.
    let opening_at = |app: &RGLightApp, pos: Pos2| {
        app.room.openings.iter().rposition(|o| match o.kind {
            OpeningKind::Window => o
                .wall_segment(&app.outline)
                .is_some_and(|(a, b)| distance_to_segment(pos, to_screen(a.x, a.y), to_screen(b.x, b.y)) <= 7.0),
            OpeningKind::Rooflight => {
                o.to_calc().roof_corners().is_some_and(|c| geometry::contains(&c, to_world(pos)))
            }
        })
    };
    // Nearest wall to a plan point: (wall, distance along it, distance from it).
    let nearest_wall = |app: &RGLightApp, w: DVec2| {
        let n = app.outline.len();
        (0..n)
            .map(|k| {
                let (a, b) = (app.outline[k], app.outline[(k + 1) % n]);
                let len = a.distance(b);
                let s = ((w - a).dot(b - a) / len).clamp(0.0, len);
                (k, s, geometry::distance_to_segment(w, a, b))
            })
            .min_by(|x, y| x.2.total_cmp(&y.2))
    };
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
    let snap = |v: f64| (v / 0.05).round() * 0.05;
    // Luminaire snapping: per axis, to objects within 8 px, otherwise to the step.
    let free = ui.input(|i| i.modifiers.alt);
    let settings = if free { snap::SnapSettings { grid: false, align: false, ..app.snap } } else { app.snap };
    let tol = 8.0 / scale as f64;
    let snap_luminaire = |app: &RGLightApp, raw: DVec2, moving: &[(usize, usize)]| {
        snap::snap(raw, &snap_targets(app, moving), tol, &settings)
    };
    // Ctrl (Cmd) or Shift adds to the selection instead of replacing it.
    let additive = ui.input(|i| i.modifiers.command || i.modifiers.shift);
    // The point being placed or dragged, with its guides, for drawing.
    let mut placing: Option<(DVec2, Vec<Guide>, bool)> = None;

    // Drawing a new task area.
    if app.plan_tool == PlanTool::Area {
        if resp.drag_started_by(PointerButton::Primary)
            && let Some(pos) = pointer
        {
            let w = to_world(pos);
            app.area_draft = Some((w, w));
        }
        if let (Some((start, _)), Some(pos)) = (app.area_draft, pointer) {
            app.area_draft = Some((start, to_world(pos)));
        }
        if resp.drag_stopped_by(PointerButton::Primary)
            && let Some((a, b)) = app.area_draft.take()
        {
            let (lo, hi) = (a.min(b), a.max(b));
            let size = hi - lo;
            if size.x >= 0.1 && size.y >= 0.1 {
                let n = app.room.areas.len() + 1;
                app.room.areas.push(CalcArea {
                    name: format!("Task area {n}"),
                    x: snap((lo.x + hi.x) / 2.0),
                    y: snap((lo.y + hi.y) / 2.0),
                    length: snap(size.x).max(0.1),
                    depth: snap(size.y).max(0.1),
                    elevation: app.room.workplane,
                    ..CalcArea::default()
                });
                app.open_area = Some(n - 1);
            }
        }
    }

    if resp.drag_started_by(PointerButton::Primary)
        && !matches!(app.plan_tool, PlanTool::Area | PlanTool::Routes)
        && let Some(pos) = pointer
    {
        app.dragging = match luminaire_at(app, pos).map(|k| app.luminaire_source[k]) {
            Some((g, Some(p))) => {
                app.active_group = Some(g);
                app.open_group = Some(g);
                // Dragging an unselected luminaire selects it; a selected one moves the whole selection.
                if !app.selection.contains(&(g, p)) {
                    if !additive {
                        app.selection.clear();
                    }
                    app.selection.push((g, p));
                }
                // Keep the grab offset so the luminaire doesn't jump to the pointer.
                if let Some(pt) = app.groups[g].points.get(p) {
                    app.drag_offset = DVec2::new(pt[0], pt[1]) - to_world(pos);
                }
                crate::selection::validate(app);
                app.drag_start = app.selection.iter().map(|&s| (s, app.groups[s.0].points[s.1])).collect();
                Some(DragTarget::Luminaire(g, p))
            }
            Some((_, None)) => None, // part of an array: not movable on its own
            None if opening_at(app, pos).is_some() => {
                let k = opening_at(app, pos).unwrap_or_default();
                app.open_opening = Some(k);
                let w = to_world(pos);
                let o = &app.room.openings[k];
                // Grab offset: along the wall for a window, in plan for a rooflight.
                app.drag_offset = match o.kind {
                    OpeningKind::Window => {
                        let s = nearest_wall(app, w).filter(|h| h.0 == o.wall).map_or(o.offset, |h| h.1);
                        DVec2::new(o.offset - s, 0.0)
                    }
                    OpeningKind::Rooflight => DVec2::new(o.x, o.y) - w,
                };
                Some(DragTarget::Opening(k))
            }
            None => match area_edge_at(app, pos) {
                Some(k) => {
                    app.open_area = Some(k);
                    Some(DragTarget::Area(k))
                }
                None => match furniture_at(app, to_world(pos)) {
                    Some(k) => {
                        app.open_furniture = Some(k);
                        Some(DragTarget::Furniture(k))
                    }
                    None if obstruction_at(app, to_world(pos)).is_some() => {
                        let k = obstruction_at(app, to_world(pos)).unwrap_or_default();
                        app.open_obstruction = Some(k);
                        Some(DragTarget::Obstruction(k))
                    }
                    None => {
                        // Empty floor: drag a box to select luminaires.
                        if app.plan_tool == PlanTool::Select {
                            let w = to_world(pos);
                            app.select_box = Some((w, w));
                        }
                        None
                    }
                },
            },
        };
    }
    if let (Some((start, _)), Some(pos)) = (app.select_box, pointer) {
        app.select_box = Some((start, to_world(pos)));
    }
    if resp.drag_stopped_by(PointerButton::Primary)
        && let Some((a, b)) = app.select_box.take()
    {
        let (lo, hi) = (a.min(b), a.max(b));
        if !additive {
            app.selection.clear();
        }
        for (l, &(g, p)) in app.luminaires.iter().zip(&app.luminaire_source) {
            let q = l.position.truncate();
            if let Some(p) = p
                && q.cmpge(lo).all()
                && q.cmple(hi).all()
                && !app.selection.contains(&(g, p))
            {
                app.selection.push((g, p));
            }
        }
    }
    if let Some(target) = app.dragging {
        let d = resp.drag_delta();
        let (dx, dy) = ((d.x / scale) as f64, -(d.y / scale) as f64);
        match target {
            DragTarget::Furniture(k) => {
                if let Some(item) = app.room.furniture.get_mut(k) {
                    item.x += dx;
                    item.y += dy;
                }
            }
            DragTarget::Area(k) => {
                if let Some(a) = app.room.areas.get_mut(k) {
                    a.x += dx;
                    a.y += dy;
                }
            }
            DragTarget::Obstruction(k) => {
                if let Some(o) = app.room.obstructions.get_mut(k) {
                    o.x += dx;
                    o.y += dy;
                }
            }
            DragTarget::Opening(k) => {
                if let Some(pos) = pointer {
                    let w = to_world(pos);
                    let step = |v: f64| if settings.grid { (v / settings.step).round() * settings.step } else { v };
                    let near = nearest_wall(app, w);
                    if let Some(o) = app.room.openings.get_mut(k) {
                        match o.kind {
                            // A window slides along the nearest wall, so it can move round corners.
                            OpeningKind::Window => {
                                if let Some((wall, s, _)) = near {
                                    let n = app.outline.len();
                                    let len = app.outline[wall].distance(app.outline[(wall + 1) % n]);
                                    o.wall = wall;
                                    o.offset = step(s + app.drag_offset.x).clamp(0.0, (len - o.width).max(0.0));
                                }
                            }
                            OpeningKind::Rooflight => {
                                let c = w + app.drag_offset;
                                o.x = step(c.x);
                                o.y = step(c.y);
                            }
                        }
                    }
                }
            }
            DragTarget::Luminaire(g, p) => {
                if let Some(pos) = pointer {
                    let moving: Vec<(usize, usize)> = app.drag_start.iter().map(|(s, _)| *s).collect();
                    let (q, guides) = snap_luminaire(app, to_world(pos) + app.drag_offset, &moving);
                    // The grabbed luminaire snaps; the rest of the selection keeps its offsets.
                    if let Some((_, s)) = app.drag_start.iter().find(|(s, _)| *s == (g, p)) {
                        let d = q - DVec2::new(s[0], s[1]);
                        for &((gi, pi), s) in &app.drag_start {
                            if let Some(pt) = app.groups.get_mut(gi).and_then(|g| g.points.get_mut(pi)) {
                                *pt = [s[0] + d.x, s[1] + d.y, s[2]];
                            }
                        }
                    }
                    placing = Some((q, guides, false));
                }
            }
        }
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    if resp.drag_stopped_by(PointerButton::Primary) {
        app.dragging = None;
    }
    // Where a click would place a luminaire.
    if app.plan_tool == PlanTool::Place
        && app.dragging.is_none()
        && let Some(pos) = resp.hover_pos()
        && luminaire_at(app, pos).is_none()
    {
        let (q, guides) = snap_luminaire(app, to_world(pos), &[]);
        if geometry::contains(&app.outline, q) {
            placing = Some((q, guides, true));
        }
    }

    if resp.clicked()
        && app.plan_tool == PlanTool::Openings
        && let Some(pos) = pointer
    {
        let w = to_world(pos);
        let step = |v: f64| if settings.grid { (v / settings.step).round() * settings.step } else { v };
        if let Some(k) = opening_at(app, pos) {
            app.open_opening = Some(k);
        } else if let Some((wall, s, d)) = nearest_wall(app, w).filter(|h| h.2 * scale as f64 <= 12.0) {
            // A window centred on the click, kept within the wall.
            let n = app.outline.len();
            let len = app.outline[wall].distance(app.outline[(wall + 1) % n]);
            let mut o = OpeningItem::window(wall, 0.0);
            o.width = o.width.min(len);
            o.offset = step(s - o.width / 2.0).clamp(0.0, len - o.width);
            o.height = o.height.min((app.room.height - o.sill).max(0.1));
            let _ = d;
            app.room.openings.push(o);
            app.open_opening = Some(app.room.openings.len() - 1);
        } else if geometry::contains(&app.outline, w) {
            app.room.openings.push(OpeningItem::rooflight(DVec2::new(step(w.x), step(w.y))));
            app.open_opening = Some(app.room.openings.len() - 1);
        }
    } else if resp.clicked()
        && app.plan_tool != PlanTool::Routes
        && let Some(pos) = pointer
    {
        let w = to_world(pos);
        if let Some((g, point)) = luminaire_at(app, pos).map(|k| app.luminaire_source[k]) {
            app.active_group = Some(g);
            app.open_group = Some(g);
            if let Some(p) = point
                && app.plan_tool == PlanTool::Select
            {
                if !additive {
                    app.selection = vec![(g, p)];
                } else if let Some(i) = app.selection.iter().position(|&s| s == (g, p)) {
                    app.selection.remove(i);
                } else {
                    app.selection.push((g, p));
                }
            }
        } else if app.plan_tool == PlanTool::Place
            && let Some((q, _, true)) = &placing
        {
            let q = *q;
            let g = individual_target(app).unwrap_or_else(|| start_individual_group(app));
            app.groups[g].points.push([q.x, q.y, 0.0]);
            app.groups[g].enabled = true;
        } else if !additive && app.plan_tool == PlanTool::Select && !app.selection.is_empty() {
            // A click on the floor clears the selection first.
            app.selection.clear();
        } else if let Some(k) = opening_at(app, pos) {
            app.open_opening = Some(k);
        } else if let Some(k) = area_edge_at(app, pos) {
            app.open_area = Some(k);
        } else if let Some(k) = furniture_at(app, w) {
            app.open_furniture = Some(k);
        } else if let Some(k) = obstruction_at(app, w) {
            app.open_obstruction = Some(k);
        } else if let Some(k) = app.room.areas.iter().rposition(|a| a.plane == Plane::Horizontal && a.contains(w)) {
            app.open_area = Some(k);
        }
    }
    if resp.secondary_clicked()
        && app.plan_tool != PlanTool::Routes
        && let Some(pos) = pointer
        && let Some((g, Some(p))) = luminaire_at(app, pos).map(|k| app.luminaire_source[k])
    {
        // Right-click on a selected luminaire deletes the whole selection.
        if !app.selection.contains(&(g, p)) {
            app.selection = vec![(g, p)];
        }
        crate::selection::delete(app);
    }

    let hovered_luminaire = if app.dragging.is_none() { resp.hover_pos().and_then(|p| luminaire_at(app, p)) } else { None };
    let hovered_opening =
        if app.dragging.is_none() && hovered_luminaire.is_none() { resp.hover_pos().and_then(|p| opening_at(app, p)) } else { None };
    let hovered_area = if app.dragging.is_none() && hovered_luminaire.is_none() && hovered_opening.is_none() {
        resp.hover_pos().and_then(|p| area_edge_at(app, p))
    } else {
        None
    };
    let hovered_item = if app.dragging.is_none() && hovered_luminaire.is_none() && hovered_area.is_none() && hovered_opening.is_none() {
        resp.hover_pos().map(to_world).and_then(|p| furniture_at(app, p))
    } else {
        None
    };
    let hovered_obstruction = if app.dragging.is_none() && hovered_item.is_none() && hovered_area.is_none() && hovered_opening.is_none() {
        resp.hover_pos().map(to_world).and_then(|p| obstruction_at(app, p))
    } else {
        None
    };
    if app.plan_tool == PlanTool::Area && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    } else if hovered_luminaire.is_some_and(|k| app.luminaire_source[k].1.is_some())
        || hovered_item.is_some()
        || hovered_obstruction.is_some()
        || hovered_area.is_some()
        || hovered_opening.is_some()
    {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    } else if matches!(app.plan_tool, PlanTool::Place | PlanTool::Openings) && resp.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    let text = ui.visuals().text_color();
    // Buildings outside: grey blocks labelled with their height.
    for (k, o) in app.room.obstructions.iter().enumerate() {
        let pts = screen_poly(&o.footprint());
        let active = app.dragging == Some(DragTarget::Obstruction(k)) || hovered_obstruction == Some(k);
        let fill = Color32::from_rgba_unmultiplied(120, 120, 130, if active { 170 } else { 110 });
        let stroke = Stroke::new(if active { 2.0 } else { 1.2 }, Color32::from_gray(60));
        painter.add(Shape::convex_polygon(pts, fill, stroke));
        let c = to_screen(o.x, o.y);
        painter.text(c, Align2::CENTER_CENTER, format!("{} · {:.1} m", o.name, o.height), FontId::proportional(11.0), Color32::WHITE);
    }
    for (k, item) in app.room.furniture.iter().enumerate() {
        let pts = screen_poly(&item.to_calc().footprint());
        let active = app.dragging == Some(DragTarget::Furniture(k)) || hovered_item == Some(k);
        let fill = Color32::from_rgba_unmultiplied(110, 100, 90, if active { 210 } else { 150 });
        let stroke = Stroke::new(if active { 2.0 } else { 1.2 }, Color32::from_gray(30));
        painter.add(Shape::convex_polygon(pts.clone(), fill, stroke));
        let c = to_screen(item.x, item.y);
        let w = item.length.min(item.depth) as f32 * scale;
        if item.length.max(item.depth) as f32 * scale > 40.0 && w > 12.0 {
            painter.text(c, Align2::CENTER_CENTER, &item.name, FontId::proportional(11.0), Color32::WHITE);
        }
    }

    // Task areas and grids, with their average from the last full calculation.
    let area_results = app.more.as_ref().filter(|m| m.areas.len() == app.room.areas.len()).map(|m| &m.areas);
    for (k, a) in app.room.areas.iter().enumerate() {
        let colour = match a.kind {
            AreaKind::Task => Color32::from_rgb(235, 120, 20),
            AreaKind::Grid => Color32::from_rgb(150, 70, 210),
        };
        let active = app.dragging == Some(DragTarget::Area(k)) || hovered_area == Some(k);
        let width = if active { 3.0 } else { 2.0 };
        let closed = |pts: [DVec2; 4]| {
            let mut v: Vec<Pos2> = pts.iter().map(|p| to_screen(p.x, p.y)).collect();
            v.push(v[0]);
            v
        };
        if a.plane == Plane::Vertical {
            let c = a.corners(0.0);
            let (p0, p1) = (to_screen(c[0].x, c[0].y), to_screen(c[1].x, c[1].y));
            painter.line_segment([p0, p1], Stroke::new(width + 1.0, colour));
            // Arrow toward the side the grid measures.
            let mid = p0 + (p1 - p0) * 0.5;
            let (s, co) = a.rotation_deg.to_radians().sin_cos();
            let facing = Vec2::new(-s as f32, -co as f32);
            painter.arrow(mid, facing * 16.0, Stroke::new(2.0, colour));
        } else {
            painter.add(Shape::dashed_line(&closed(a.corners(0.0)), Stroke::new(width, colour), 8.0, 4.0));
            if a.kind == AreaKind::Task && a.surrounding {
                let faint = colour.gamma_multiply(0.6);
                painter.add(Shape::dashed_line(&closed(a.corners(a.surrounding_width)), Stroke::new(1.0, faint), 4.0, 4.0));
            }
        }
        let c = a.corners(0.0);
        let top_left = c.iter().map(|p| to_screen(p.x, p.y)).fold(Pos2::new(f32::MAX, f32::MAX), |m, p| m.min(p));
        let avg = area_results.and_then(|r| r.get(k)).map(|r| r.result.stats.avg);
        let label = match avg {
            Some(e) => format!("{} · {e:.0} lx", a.name),
            None => a.name.clone(),
        };
        let galley = painter.layout_no_wrap(label, FontId::proportional(11.0), Color32::WHITE);
        let bg = Rect::from_min_size(top_left - Vec2::new(0.0, galley.size().y + 3.0), galley.size() + Vec2::new(6.0, 2.0));
        painter.rect_filled(bg, 3.0, colour.gamma_multiply(0.9));
        painter.galley(bg.min + Vec2::new(3.0, 1.0), galley, Color32::WHITE);
    }
    if let Some((a, b)) = app.area_draft {
        let r = Rect::from_two_pos(to_screen(a.x, a.y), to_screen(b.x, b.y));
        painter.rect_stroke(r, 0.0, Stroke::new(2.0, Color32::from_rgb(235, 120, 20)), egui::StrokeKind::Middle);
        painter.text(
            r.right_bottom() + Vec2::new(4.0, 4.0),
            Align2::LEFT_TOP,
            format!("{:.2} × {:.2} m", (b.x - a.x).abs(), (b.y - a.y).abs()),
            FontId::proportional(12.0),
            ui.visuals().text_color(),
        );
    }

    // Hover read-out (not while dragging).
    if app.dragging.is_none()
        && let Some(pos) = resp.hover_pos()
    {
        let w = to_world(pos);
        if geometry::contains(&app.outline, w) {
            let p = DVec3::new(w.x, w.y, app.room.workplane);
            let inside = app.room.furniture.iter().position(|f| f.to_calc().contains(p));
            let reading = app.illuminance_at(p, DVec3::Z);
            let df = app.daylight_at(p, DVec3::Z);
            let sunlight = app.sunlight_at(p, DVec3::Z);
            resp.clone().on_hover_ui_at_pointer(|ui| {
                if let Some(k) = hovered_opening {
                    let o = &app.room.openings[k];
                    ui.strong(format!("{} {}", o.name, k + 1));
                    match o.kind {
                        OpeningKind::Window => ui.label(format!(
                            "wall {} · {:.2} × {:.2} m · sill {:.2} m",
                            o.wall + 1,
                            o.width,
                            o.height,
                            o.sill
                        )),
                        OpeningKind::Rooflight => ui.label(format!("rooflight · {:.2} × {:.2} m", o.length, o.depth)),
                    };
                    ui.label(format!("transmittance {:.0} %", o.effective_transmittance() * 100.0));
                    ui.label(egui::RichText::new("drag to move · click to edit").weak().small());
                    return;
                }
                if let Some(k) = hovered_luminaire {
                    let (g, point) = app.luminaire_source[k];
                    let l = &app.luminaires[k];
                    ui.strong(format!("{} · {}", app.groups[g].name, l.photometry.display_name()));
                    ui.label(format!("x {:.2} m, y {:.2} m, h {:.2} m", l.position.x, l.position.y, l.position.z));
                    ui.label(format!("facing {:.0}°", crate::snap::normalise_deg(l.rotation_deg)));
                    let hint = if point.is_some() {
                        "click to select · Ctrl/Shift+click to add · drag to move · right-click to delete"
                    } else {
                        "part of an array: use “Make individual” to move it"
                    };
                    ui.label(egui::RichText::new(hint).weak().small());
                    return;
                }
                ui.label(format!("x {:.2} m, y {:.2} m", w.x, w.y));
                match (inside, reading) {
                    (Some(k), _) => {
                        ui.label(format!("inside {} at workplane height", app.room.furniture[k].name));
                    }
                    (None, Some((d, r))) => {
                        ui.label(format!("{:.0} lx", d + r));
                    }
                    _ => {}
                }
                if inside.is_none()
                    && let Some((d, r)) = df
                {
                    ui.label(format!("daylight factor {:.2} %", d + r));
                }
                if inside.is_none()
                    && let Some((s, d, r)) = sunlight
                {
                    let shade = if s > 0.0 { format!("{s:.0} lx direct sun") } else { "in shade".into() };
                    ui.label(format!("sunlight {:.0} lx ({shade})", s + d + r));
                }
                // The year at the nearest grid point.
                let layer = app.shown_layer();
                if inside.is_none()
                    && matches!(layer, crate::app::Layer::Autonomy | crate::app::Layer::SunYear)
                    && let Some(r) = app.layer_grid(layer)
                {
                    let g = &app.grid;
                    let (fu, fv) = ((w.x - g.origin.x) / g.u.x, (w.y - g.origin.y) / g.v.y);
                    if (0.0..1.0).contains(&fu) && (0.0..1.0).contains(&fv) {
                        let v = r.at((fu * g.nu as f64) as usize, (fv * g.nv as f64) as usize);
                        if v.is_finite() {
                            let text = if layer == crate::app::Layer::Autonomy { format!("daylight autonomy {v:.0} %") } else { format!("{v:.0} h of direct sun a year") };
                            ui.label(egui::RichText::new(text).strong());
                        }
                    }
                }
                if let Some(e) = app.emergency.as_ref().filter(|_| inside.is_none() && app.shown_layer() == crate::app::Layer::Emergency) {
                    let v = e.at(DVec3::new(w.x, w.y, 1e-6), DVec3::Z);
                    ui.label(egui::RichText::new(format!("emergency {v:.2} lx on the floor")).strong());
                }
                if hovered_item.is_some() {
                    ui.label(egui::RichText::new("drag to move · click to edit").weak().small());
                }
            });
        }
    }

    let outline_pts = screen_poly(&app.outline);
    painter.add(Shape::closed_line(outline_pts, Stroke::new(2.0, ui.visuals().strong_text_color())));
    draw_slope(&painter, app, &to_screen, ui.visuals().strong_text_color().gamma_multiply(0.6));
    let glass = Color32::from_rgb(110, 175, 235);
    for (k, o) in app.room.openings.iter().enumerate() {
        let active = app.dragging == Some(DragTarget::Opening(k)) || hovered_opening == Some(k);
        let edge = if active { Color32::from_rgb(245, 130, 20) } else { Color32::from_rgb(25, 70, 130) };
        match o.kind {
            OpeningKind::Window => {
                let Some((a, b)) = o.wall_segment(&app.outline) else { continue };
                let (p0, p1) = (to_screen(a.x, a.y), to_screen(b.x, b.y));
                // A break in the wall with the glass across it, and the jambs. A door into
                // another room is brown (green-grey when glazed), and thinner when open.
                let (pane, width) = match (o.lets_daylight_in(), o.glazed) {
                    (true, _) => (glass, 3.5),
                    (false, true) => (Color32::from_rgb(120, 175, 150), 3.5),
                    (false, false) => (Color32::from_rgb(175, 120, 65), 2.0),
                };
                painter.line_segment([p0, p1], Stroke::new(9.0, ui.visuals().extreme_bg_color));
                painter.line_segment([p0, p1], Stroke::new(if active { width + 1.5 } else { width }, pane));
                let along = (p1 - p0).normalized();
                let across = Vec2::new(-along.y, along.x) * 6.0;
                for p in [p0, p1] {
                    painter.line_segment([p - across, p + across], Stroke::new(2.0, edge));
                }
                // Overhang (dashed, seen from above) and fins outside the wall.
                for (q, _) in o.shade_quads(&app.outline) {
                    let mut ring: Vec<Pos2> = q.iter().map(|c| to_screen(c.x, c.y)).collect();
                    ring.dedup_by(|x, y| x.distance(*y) < 0.5);
                    if ring.len() > 2 {
                        ring.push(ring[0]);
                        painter.add(Shape::dashed_line(&ring, Stroke::new(1.2, edge.gamma_multiply(0.8)), 4.0, 3.0));
                    } else if ring.len() == 2 {
                        painter.line_segment([ring[0], ring[1]], Stroke::new(2.0, edge.gamma_multiply(0.8)));
                    }
                }
            }
            OpeningKind::Rooflight => {
                let Some(c) = o.to_calc().roof_corners() else { continue };
                let pts = screen_poly(&c);
                painter.add(Shape::convex_polygon(pts.clone(), glass.gamma_multiply(0.35), Stroke::NONE));
                let mut ring = pts.clone();
                ring.push(pts[0]);
                painter.add(Shape::dashed_line(&ring, Stroke::new(if active { 2.5 } else { 1.5 }, edge), 6.0, 4.0));
                painter.line_segment([pts[0], pts[2]], Stroke::new(1.0, edge.gamma_multiply(0.6)));
                painter.line_segment([pts[1], pts[3]], Stroke::new(1.0, edge.gamma_multiply(0.6)));
            }
        }
    }
    // Wall numbers (windows are placed by wall), outside each wall a third of the way along.
    if !app.room.openings.is_empty() || app.plan_tool == PlanTool::Openings {
        let n = app.outline.len();
        for k in 0..n {
            let (a, b) = (app.outline[k], app.outline[(k + 1) % n]);
            let p = a + (b - a) * 0.3;
            let (sa, sb) = (to_screen(a.x, a.y), to_screen(b.x, b.y));
            let along = (sb - sa).normalized();
            // The outline runs anticlockwise in plan, so the outside is on the right (y is flipped on screen).
            let outward = Vec2::new(-along.y, along.x);
            painter.text(
                to_screen(p.x, p.y) + outward * 12.0,
                Align2::CENTER_CENTER,
                format!("W{}", k + 1),
                FontId::proportional(10.5),
                ui.visuals().weak_text_color(),
            );
        }
    }
    // Area of the active array, when it fills only part of the room.
    if let Some(g) = app.active_group.and_then(|g| app.groups.get(g))
        && g.arrangement == Arrangement::Array
        && g.use_region
    {
        let [x0, y0, x1, y1] = g.region;
        let r = Rect::from_two_pos(to_screen(x0, y0), to_screen(x1, y1));
        painter.rect_stroke(r, 0.0, Stroke::new(1.5, Color32::from_rgb(60, 140, 230)), egui::StrokeKind::Middle);
    }
    for (k, l) in app.luminaires.iter().enumerate() {
        let c = to_screen(l.position.x, l.position.y);
        let (g, point) = app.luminaire_source[k];
        let dragged = point.is_some_and(|p| app.dragging == Some(DragTarget::Luminaire(g, p)));
        let fill = if app.active_group == Some(g) { Color32::from_rgb(120, 190, 255) } else { Color32::WHITE };
        let lit = dragged || hovered_luminaire == Some(k);
        let selected = point.is_some_and(|p| app.selection.contains(&(g, p)));
        let orange = Color32::from_rgb(245, 130, 20);
        // Drawn to scale from the luminous opening when that is big enough to see.
        let outline = symbol_outline(l, min_side).map(|o| screen_poly(&o)).filter(|o| {
            let r = Rect::from_points(o);
            r.width().max(r.height()) >= 14.0
        });
        let a = l.rotation_deg.to_radians();
        let along = Vec2::new(a.cos() as f32, -(a.sin() as f32));
        match outline {
            Some(o) => {
                if selected {
                    painter.add(Shape::closed_line(o.clone(), Stroke::new(6.0, orange)));
                }
                let stroke = Stroke::new(if lit { 2.5 } else { 1.5 }, Color32::BLACK);
                for piece in geometry::convex_pieces(&o.iter().map(|p| DVec2::new(p.x as f64, p.y as f64)).collect::<Vec<_>>()) {
                    let pts: Vec<Pos2> = piece.iter().map(|p| Pos2::new(p.x as f32, p.y as f32)).collect();
                    painter.add(Shape::convex_polygon(pts, fill.gamma_multiply(0.85), Stroke::NONE));
                }
                painter.add(Shape::closed_line(o, stroke));
                // C0 direction: from the centre to the end of the long axis.
                let tick = (l.photometry.luminous_length_m.abs() as f32 * scale / 2.0).max(11.0);
                painter.line_segment([c, c + along * tick], Stroke::new(1.5, Color32::BLACK));
                painter.circle_filled(c, 2.5, Color32::BLACK);
            }
            None => {
                let radius = if lit { 8.0 } else { 6.0 };
                if selected {
                    painter.circle_stroke(c, radius + 4.0, Stroke::new(2.5, orange));
                }
                painter.circle(c, radius, fill, Stroke::new(1.5, Color32::BLACK));
                painter.line_segment([c, c + along * 11.0], Stroke::new(1.5, Color32::BLACK));
            }
        }
    }
    if let Some((a, b)) = app.select_box {
        let r = Rect::from_two_pos(to_screen(a.x, a.y), to_screen(b.x, b.y));
        painter.rect(r, 0.0, Color32::from_rgba_unmultiplied(245, 130, 20, 30), Stroke::new(1.5, Color32::from_rgb(245, 130, 20)), egui::StrokeKind::Middle);
    }
    // While placing: the iso-lines the room would have with one more luminaire here.
    if let Some((q, _, true)) = &placing
        && app.display.lines
        && app.display.preview
        && layer == crate::app::Layer::Electric
        && let Some(after) = place_preview(app, *q)
    {
        let g = &app.grid;
        let (du, dv) = (g.u / g.nu as f64, g.v / g.nv as f64);
        let at = |x: f64, y: f64| {
            let p = g.origin + du * (x + 0.5) + dv * (y + 0.5);
            to_screen(p.x, p.y)
        };
        let before = app.result.as_ref().map(|r| r.stats.clone());
        let levels = app.display.levels(after.stats.min, after.stats.max);
        crate::display::draw_preview(&painter, &levels, &after, &at);
        let s = &after.stats;
        let line = match before {
            Some(b) => format!("With one more: Ē {:.0} → {:.0} lx · Emin {:.0} → {:.0} · U₀ {:.2} → {:.2}", b.avg, s.avg, b.min, s.min, b.u0, s.u0),
            None => format!("With this luminaire: Ē {:.0} lx · Emin {:.0} · U₀ {:.2}", s.avg, s.min, s.u0),
        };
        let p = full.left_top() + Vec2::new(6.0, 6.0);
        let galley = painter.layout_no_wrap(line, FontId::proportional(12.0), Color32::WHITE);
        painter.rect_filled(Rect::from_min_size(p, galley.size() + Vec2::new(8.0, 4.0)), 3.0, crate::display::PREVIEW_COLOUR);
        painter.galley(p + Vec2::new(4.0, 2.0), galley, Color32::WHITE);
    }
    if let Some((q, guides, ghost)) = &placing {
        draw_placement(&painter, *q, guides, *ghost, app, &to_screen, text);
    }

    let room_rect = Rect::from_two_pos(to_screen(min.x, min.y), to_screen(max.x, max.y));
    painter.text(
        Pos2::new(room_rect.center().x, room_rect.bottom() + 6.0),
        Align2::CENTER_TOP,
        format!("{:.2} m", span.x),
        FontId::proportional(13.0),
        text,
    );
    painter.text(
        Pos2::new(room_rect.left() - 6.0, room_rect.center().y),
        Align2::RIGHT_CENTER,
        format!("{:.2} m", span.y),
        FontId::proportional(13.0),
        text,
    );

    crate::emergency::draw_plan(&painter, app, &to_screen, scale, text);
    crate::site::draw_plan(&painter, app, &to_screen, text);
    if app.plan_tool == PlanTool::Routes {
        crate::emergency::route_tool(ui, app, &resp, &painter, &to_screen, &to_world);
    } else {
        app.route_draft.clear();
    }

    // North arrow, when sunlight is calculated: plan up is turned by the north angle.
    if app.room.sun.enabled && app.daylight_in {
        let c = Pos2::new(full.right() - legend_w - 30.0, full.top() + 34.0);
        let a = (app.room.sun.north_deg as f32).to_radians();
        let dir = Vec2::new(a.sin(), -a.cos());
        let side = Vec2::new(-dir.y, dir.x);
        painter.circle_stroke(c, 16.0, Stroke::new(1.0, text));
        painter.add(Shape::convex_polygon(vec![c + dir * 14.0, c - dir * 8.0 + side * 6.0, c - dir * 4.0, c - dir * 8.0 - side * 6.0], text, Stroke::NONE));
        painter.text(c + dir * 26.0, Align2::CENTER_CENTER, "N", FontId::proportional(12.0), text);
    }

    if has_shown {
        if app.display.colours {
            let bar = Rect::from_min_size(Pos2::new(full.right() - legend_w + 8.0, area.top()), Vec2::new(16.0, area.height()));
            legend(&legend_painter, bar, max_lux, unit, text);
        }
        let mut bottom = full.left_bottom() + Vec2::new(6.0, -6.0);
        if let Some(k) = crate::display::key(&app.display, unit) {
            painter.text(bottom, Align2::LEFT_BOTTOM, k, FontId::proportional(11.0), text);
            bottom.y -= 16.0;
        }
        crate::display::draw_swatches(&painter, &app.display, unit, bottom, text);
    } else if app.daylight.is_none() {
        painter.text(
            room_rect.center(),
            Align2::CENTER_CENTER,
            "Import a luminaire file (IES or EULUMDAT) to start",
            FontId::proportional(18.0),
            ui.visuals().weak_text_color(),
        );
    }
}
/// The Room-from-plan tool: pick a closed outline from the floor plan, or click corners.
#[allow(clippy::too_many_arguments)]
fn trace_view(
    ui: &egui::Ui,
    app: &mut RGLightApp,
    resp: &egui::Response,
    painter: &Painter,
    to_screen: &dyn Fn(f64, f64) -> Pos2,
    to_world: &dyn Fn(Pos2) -> DVec2,
    scale: f32,
    full: Rect,
) {
    let accent = Color32::from_rgb(235, 120, 20);
    let Some(u) = app.room.underlay.clone() else { return };
    u.draw(painter, to_screen, crate::underlay::visible_world(full, to_world), ui.visuals().text_color().gamma_multiply(0.85));
    draw_other_rooms(painter, app, to_screen, Color32::from_rgb(40, 140, 220));
    let room: Vec<Pos2> = app.outline.iter().map(|p| to_screen(p.x, p.y)).collect();
    painter.add(Shape::closed_line(room, Stroke::new(1.5, ui.visuals().strong_text_color().gamma_multiply(0.35))));

    // Where a click would put the next corner: a drawing corner or line within 10 px, or
    // with Shift straight across or up from the last corner.
    let tol = 10.0 / scale as f64;
    let ortho = ui.input(|i| i.modifiers.shift);
    let hover = resp.hover_pos();
    let target = hover.map(|p| {
        let w = to_world(p);
        match u.snap(w, tol) {
            Some((q, corner)) => (q, Some(corner)),
            None => {
                let mut q = w;
                if ortho && let Some(&last) = app.trace.last() {
                    let d = q - last;
                    if d.x.abs() >= d.y.abs() {
                        q.y = last.y;
                    } else {
                        q.x = last.x;
                    }
                }
                (q, None)
            }
        }
    });
    let closing = app.trace.len() >= 3 && hover.is_some_and(|p| to_screen(app.trace[0].x, app.trace[0].y).distance(p) <= 10.0);
    // Before the first corner, a click away from drawing corners picks the outline around it.
    let picked = if app.trace.is_empty() && !target.is_some_and(|t| t.1 == Some(true)) {
        hover.and_then(|p| u.closed_outline_at(to_world(p)))
    } else {
        None
    };
    let mut finish = None;
    if resp.clicked() {
        if let Some(pts) = &picked {
            finish = Some(pts.clone());
        } else if closing {
            finish = Some(app.trace.clone());
        } else if let Some((q, _)) = target
            && app.trace.last().is_none_or(|l| l.distance(q) > 1e-3)
        {
            app.trace.push(q);
        }
    }
    if !ui.ctx().text_edit_focused() {
        let (enter, esc, back) = ui.input(|i| (i.key_pressed(Key::Enter), i.key_pressed(Key::Escape), i.key_pressed(Key::Backspace)));
        if enter && app.trace.len() >= 3 {
            finish = Some(app.trace.clone());
        }
        if esc {
            app.trace.clear();
        }
        if back {
            app.trace.pop();
        }
    }
    if let Some(pts) = finish {
        match crate::underlay::use_as_room(&mut app.room, &pts) {
            Ok(msg) => {
                app.log.push((true, msg));
                app.trace.clear();
                app.plan_tool = PlanTool::Select;
            }
            Err(e) => app.log.push((false, format!("Room not taken from the plan: {e}"))),
        }
        return;
    }

    if let Some(pts) = &picked {
        crate::underlay::draw_outline_highlight(painter, pts, to_screen, accent);
    }
    let corners: Vec<Pos2> = app.trace.iter().map(|p| to_screen(p.x, p.y)).collect();
    crate::underlay::draw_trace(painter, &corners, target.map(|t| to_screen(t.0.x, t.0.y)), closing, accent);
    if let Some((q, snapped)) = target {
        let s = to_screen(q.x, q.y);
        match snapped {
            Some(true) => {
                painter.rect_stroke(Rect::from_center_size(s, Vec2::splat(10.0)), 0.0, Stroke::new(2.0, accent), egui::StrokeKind::Middle);
            }
            Some(false) => {
                painter.circle_stroke(s, 5.0, Stroke::new(2.0, accent));
            }
            None => {}
        }
        if !resp.dragged() {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            resp.clone().on_hover_ui_at_pointer(|ui| {
                ui.label(format!("x {:.3} m, y {:.3} m", q.x, q.y));
                if let Some(&last) = app.trace.last() {
                    ui.label(format!("length {:.3} m", last.distance(q)));
                }
                if closing {
                    ui.label("click to close the outline");
                } else if picked.is_some() {
                    ui.label("click to use this outline as the room");
                }
            });
        }
    }
}

/// Vertical false-colour scale from 0 to `max` (in `unit`), labelled on the right.
pub fn legend(painter: &Painter, bar: Rect, max: f64, unit: &str, text: Color32) {
    let decimals = if max < 1.0 { 2 } else if max < 20.0 { 1 } else { 0 };
    let steps = 64;
    for s in 0..steps {
        let t0 = s as f32 / steps as f32;
        let r = Rect::from_min_max(
            Pos2::new(bar.left(), bar.bottom() - bar.height() * (t0 + 1.0 / steps as f32)),
            Pos2::new(bar.right(), bar.bottom() - bar.height() * t0),
        );
        painter.rect_filled(r, 0.0, false_colour(t0 as f64 + 0.5 / steps as f64));
    }
    for k in 0..=4 {
        let t = k as f32 / 4.0;
        painter.text(
            Pos2::new(bar.right() + 4.0, bar.bottom() - bar.height() * t),
            Align2::LEFT_CENTER,
            format!("{:.decimals$}", max * t as f64),
            FontId::proportional(11.0),
            text,
        );
    }
    painter.text(Pos2::new(bar.center().x, bar.top() - 4.0), Align2::CENTER_BOTTOM, unit, FontId::proportional(12.0), text);
}

/// Lighting-style false colour: dark blue → cyan → green → yellow → red.
pub fn false_colour(t: f64) -> Color32 {
    const STOPS: [(f64, [u8; 3]); 6] = [
        (0.0, [20, 20, 90]),
        (0.2, [30, 90, 200]),
        (0.4, [40, 190, 210]),
        (0.6, [80, 200, 80]),
        (0.8, [240, 220, 50]),
        (1.0, [230, 50, 40]),
    ];
    let t = t.clamp(0.0, 1.0);
    let k = STOPS.iter().position(|(s, _)| *s >= t).unwrap_or(STOPS.len() - 1).max(1);
    let (t0, c0) = STOPS[k - 1];
    let (t1, c1) = STOPS[k];
    let f = ((t - t0) / (t1 - t0)) as f32;
    let mix = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * f).round() as u8;
    Color32::from_rgb(mix(c0[0], c1[0]), mix(c0[1], c1[1]), mix(c0[2], c1[2]))
}

/// Plan outline of a luminaire's luminous opening, in metres: a rectangle
/// (length along C0, width along C90) or a circle when the file gives a
/// negative size. None when the file gives no size. Sides are at least
/// `min_side` metres so thin battens stay visible and easy to grab.
pub fn symbol_outline(l: &calc::LuminaireInstance, min_side: f64) -> Option<Vec<DVec2>> {
    let ph = &l.photometry;
    let (w, len) = (ph.luminous_width_m, ph.luminous_length_m);
    let c = l.position.truncate();
    let rot = DVec2::from_angle(l.rotation_deg.to_radians());
    if w < 0.0 || len < 0.0 {
        let r = w.abs().max(len.abs()) / 2.0;
        return (r > 0.0).then(|| (0..24).map(|k| c + DVec2::from_angle(k as f64 * std::f64::consts::TAU / 24.0) * r).collect());
    }
    if w <= 0.0 || len <= 0.0 {
        return None;
    }
    let (hx, hy) = (len.max(min_side) / 2.0, w.max(min_side) / 2.0);
    Some([(-hx, -hy), (hx, -hy), (hx, hy), (-hx, hy)].iter().map(|&(x, y)| c + rot.rotate(DVec2::new(x, y))).collect())
}

/// Points a luminaire can line up with: every other luminaire, the room's
/// corners and centre, and the centres of furniture and horizontal areas.
fn snap_targets(app: &RGLightApp, moving: &[(usize, usize)]) -> Vec<DVec2> {
    let mut t: Vec<DVec2> = app
        .luminaires
        .iter()
        .zip(&app.luminaire_source)
        .filter(|(_, (g, p))| !p.is_some_and(|p| moving.contains(&(*g, p))))
        .map(|(l, _)| l.position.truncate())
        .collect();
    t.extend(app.outline.iter().copied());
    let (lo, hi) = bounds(&app.outline);
    t.push((lo + hi) / 2.0);
    t.extend(app.room.furniture.iter().map(|f| DVec2::new(f.x, f.y)));
    t.extend(app.room.areas.iter().filter(|a| a.plane == Plane::Horizontal).map(|a| DVec2::new(a.x, a.y)));
    t
}

/// The luminaire being placed or dragged: alignment guides with the spacing
/// to the object aligned with, distances to the walls, and its position.
fn draw_placement(
    painter: &Painter,
    q: DVec2,
    guides: &[Guide],
    ghost: bool,
    app: &RGLightApp,
    to_screen: &dyn Fn(f64, f64) -> Pos2,
    text: Color32,
) {
    let c = to_screen(q.x, q.y);
    let guide_colour = Color32::from_rgb(220, 40, 160);
    let small = FontId::proportional(11.0);
    let label = |at: Pos2, s: String, colour: Color32| {
        let galley = painter.layout_no_wrap(s, small.clone(), Color32::WHITE);
        let r = Rect::from_center_size(at, galley.size() + Vec2::new(6.0, 2.0));
        painter.rect_filled(r, 3.0, colour);
        painter.galley(r.min + Vec2::new(3.0, 1.0), galley, Color32::WHITE);
    };
    for g in guides {
        let t = to_screen(g.target.x, g.target.y);
        painter.add(Shape::dashed_line(&[t, c], Stroke::new(1.5, guide_colour), 6.0, 4.0));
        let d = (g.target - q).length();
        if d > 1e-6 {
            // Beside the guide, so it doesn't cover the wall distance on the same line.
            let side = if g.vertical { Vec2::new(-34.0, 0.0) } else { Vec2::new(0.0, -14.0) };
            label(t + (c - t) * 0.35 + side, format!("{d:.2} m"), guide_colour);
        }
    }
    if app.snap.distances {
        let wall = Color32::from_rgb(40, 110, 200);
        for hit in snap::wall_hits(q, &app.outline).into_iter().flatten() {
            let h = to_screen(hit.x, hit.y);
            painter.line_segment([c, h], Stroke::new(1.0, wall));
            let d = (hit - q).length();
            if (h - c).length() > 40.0 {
                label(c + (h - c) * 0.5, format!("{d:.2}"), wall);
            }
        }
    }
    if ghost {
        painter.circle(c, 6.0, Color32::from_rgba_unmultiplied(120, 190, 255, 140), Stroke::new(1.5, Color32::BLACK));
    }
    painter.text(c + Vec2::new(10.0, -10.0), Align2::LEFT_BOTTOM, format!("{:.2}, {:.2}", q.x, q.y), small, text);
}

/// The active group, if luminaires can be placed in it one by one.
/// What a placing preview was made for: pointer (mm), calculation and number of groups.
pub type PreviewKey = (i64, i64, u64, usize);

/// The workplane grid with one more luminaire at `q` (its direct light, with shadows from
/// furniture), added to the result as it is. Kept while the pointer stays put.
pub(crate) fn place_preview(app: &mut RGLightApp, q: DVec2) -> Option<Arc<calc::GridResult>> {
    let key = ((q.x * 1000.0).round() as i64, (q.y * 1000.0).round() as i64, app.calc_ms.to_bits(), app.groups.len());
    if let Some((k, r)) = &app.place_preview
        && *k == key
    {
        return Some(r.clone());
    }
    let mut group = match individual_target(app) {
        Some(g) => app.groups[g].clone(),
        None => new_individual_group(app),
    };
    group.points = vec![[q.x, q.y, 0.0]];
    group.enabled = true;
    let lum = crate::floor::luminaires(&app.room, std::slice::from_ref(&group), &app.outline, &app.library).luminaires;
    if lum.is_empty() {
        return None;
    }
    let mf = app.room.maintenance_factor;
    let extra = match &app.solution {
        Some(sol) => calc::compute_grid_direct(&lum, &app.grid, mf, sol),
        None => calc::compute_grid_total(&lum, &app.grid, mf, None),
    };
    let after = Arc::new(crate::display::add_grids(app.result.as_ref(), &extra));
    app.place_preview = Some((key, after.clone()));
    Some(after)
}

fn individual_target(app: &RGLightApp) -> Option<usize> {
    app.active_group.filter(|&g| app.groups.get(g).is_some_and(|g| g.arrangement == Arrangement::Individual))
}

/// Make a new individual group, copying the luminaire type and mounting from
/// the active group (or the selected library entry), and make it active.
fn start_individual_group(app: &mut RGLightApp) -> usize {
    let group = new_individual_group(app);
    app.groups.push(group);
    let g = app.groups.len() - 1;
    app.active_group = Some(g);
    app.open_group = Some(g);
    g
}
/// A new individual group like the active group (or the selected library entry), not yet added.
fn new_individual_group(app: &RGLightApp) -> LuminaireGroup {
    let from = app.active_group.and_then(|g| app.groups.get(g));
    let luminaire = from.and_then(|g| g.luminaire).or(app.selected).or((!app.library.is_empty()).then_some(0));
    let height = from.map_or(app.room.height, |g| g.mounting_height);
    let name = format!("Group {}", app.groups.len() + 1);
    let mut group = LuminaireGroup::individual(&name, luminaire, height);
    if let Some(f) = from {
        group.rotation_deg = f.rotation_deg;
        group.tilt_deg = f.tilt_deg;
    }
    group
}

/// A sloped ceiling on the plan: the ridge of a pitched ceiling as a dashed line, or an
/// arrow up a single slope, each labelled with the highest ceiling.
fn draw_slope(painter: &Painter, app: &RGLightApp, to_screen: &dyn Fn(f64, f64) -> Pos2, colour: Color32) {
    let (room, outline) = (&app.room, &app.outline);
    if room.slope.is_flat(room.height) || outline.len() < 3 {
        return;
    }
    let font = FontId::proportional(12.0);
    let label = |at: Pos2, text: String| {
        let galley = painter.layout_no_wrap(text, font.clone(), Color32::WHITE);
        let rect = Rect::from_center_size(at, galley.size() + egui::vec2(8.0, 4.0));
        painter.rect_filled(rect, 3.0, Color32::from_black_alpha(140));
        painter.galley(rect.min + egui::vec2(4.0, 2.0), galley, Color32::WHITE);
    };
    if let Some((a, b)) = room.slope.ridge(room.height, outline) {
        let (pa, pb) = (to_screen(a.x, a.y), to_screen(b.x, b.y));
        painter.add(Shape::dashed_line(&[pa, pb], Stroke::new(1.5, colour), 10.0, 5.0));
        label(pa + (pb - pa) * 0.25, format!("ridge {:.2} m", room.slope.high));
        return;
    }
    let (lo, hi) = crate::app::bounds(outline);
    let c = (lo + hi) * 0.5;
    let a = room.slope.direction_deg.to_radians();
    let d = DVec2::new(a.cos(), a.sin()) * (hi - lo).min_element() * 0.3;
    let (p0, p1) = (to_screen(c.x - d.x, c.y - d.y), to_screen(c.x + d.x, c.y + d.y));
    painter.arrow(p0, p1 - p0, Stroke::new(2.0, colour));
    label(p1 + (p1 - p0).normalized() * 18.0, format!("rises to {:.2} m", room.slope.high));
}

/// The project's other rooms on the same floor plan: dashed outlines with their names.
fn draw_other_rooms(painter: &Painter, app: &RGLightApp, to_screen: &dyn Fn(f64, f64) -> Pos2, colour: Color32) {
    for (name, outline) in app.other_rooms_on_plan() {
        let mut ring: Vec<Pos2> = outline.iter().map(|p| to_screen(p.x, p.y)).collect();
        ring.push(ring[0]);
        painter.add(Shape::dashed_line(&ring, Stroke::new(1.5, colour), 7.0, 4.0));
        let c = outline.iter().copied().sum::<DVec2>() / outline.len() as f64;
        let c = to_screen(c.x, c.y);
        let galley = painter.layout_no_wrap(name, FontId::proportional(12.0), Color32::WHITE);
        let rect = Rect::from_center_size(c, galley.size() + egui::vec2(8.0, 4.0));
        painter.rect_filled(rect, 3.0, Color32::from_black_alpha(140));
        painter.galley(rect.min + egui::vec2(4.0, 2.0), galley, Color32::WHITE);
    }
}

fn distance_to_segment(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}