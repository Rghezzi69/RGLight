//! The Results tab: wall, ceiling and cylindrical illuminance, glare (UGR),
//! the EN 12464-1 check, and the daylight factor with the EN 17037 check.

use crate::app::{num, RGLightApp};
use crate::areas::{AreaKind, CalcArea, Plane};
use crate::standards::{self, Achieved, Outcome, Requirement, TaskAchieved, CUSTOM, TASKS};
use calc::metrics::{self, Ugr, UgrPoint};
use calc::radiosity::{Furniture, RadiositySolution};
use calc::{compute_grid_total, CalcGrid, GridResult, LuminaireInstance, Stats};
use eframe::egui::{self, Color32, Rect, RichText, Sense, Stroke, Vec2};
use glam::DVec2;

/// Results calculated in addition to the workplane grid (maintained values,
/// except UGR, which is for new luminaires).
/// A user-defined area's results, in the same order as the room's areas.
pub struct AreaResult {
    pub result: GridResult,
    /// The immediate surrounding band of a task area.
    pub surrounding: Option<GridResult>,
}

pub struct MoreResults {
    pub areas: Vec<AreaResult>,
    pub walls: Vec<(CalcGrid, GridResult)>,
    /// All wall points together.
    pub walls_all: Stats,
    pub ceiling: GridResult,
    pub cylindrical: GridResult,
    pub eye_height: f64,
    pub ugr: Vec<UgrPoint>,
    pub worst_ugr: Option<UgrPoint>,
    pub calc_ms: f64,
}

pub struct Inputs<'a> {
    pub luminaires: &'a [LuminaireInstance],
    pub solution: &'a RadiositySolution,
    pub outline: &'a [DVec2],
    pub ceiling: &'a calc::ceiling::Ceiling,
    pub margin: f64,
    pub spacing: f64,
    pub furniture: &'a [Furniture],
    pub maintenance_factor: f64,
    pub eye_height: f64,
    pub areas: &'a [CalcArea],
}

pub fn compute(i: Inputs) -> MoreResults {
    let started = std::time::Instant::now();
    let (lums, sol, mf) = (i.luminaires, Some(i.solution), i.maintenance_factor);
    let areas = i
        .areas
        .iter()
        .map(|a| {
            let grid = a.grid(i.furniture);
            let result = compute_grid_total(lums, &grid, mf, sol);
            let surrounding = a.surrounding_grid(i.outline, i.furniture).map(|g| compute_grid_total(lums, &g, mf, sol));
            AreaResult { result, surrounding }
        })
        .collect();
    let walls = metrics::wall_grids_under(i.outline, i.ceiling, None, i.furniture);
    let walls: Vec<(CalcGrid, GridResult)> = walls
        .into_iter()
        .map(|g| {
            let r = compute_grid_total(lums, &g, mf, sol);
            (g, r)
        })
        .collect();
    let all: Vec<f64> = walls.iter().flat_map(|(_, r)| r.values.iter().copied()).collect();
    // One grid per ceiling plane; the ceiling result takes all their points together.
    let ceiling_values: Vec<f64> = metrics::ceiling_grids(i.outline, i.ceiling, i.spacing, i.furniture)
        .iter()
        .flat_map(|g| compute_grid_total(lums, g, mf, sol).values)
        .collect();
    let ceiling = GridResult { nu: ceiling_values.len(), nv: 1, stats: Stats::of(&ceiling_values), values: ceiling_values };
    let cyl_grid = metrics::cylindrical_grid(i.outline, i.eye_height, i.margin, i.spacing, i.furniture);
    let cylindrical = metrics::compute_cylindrical(lums, &cyl_grid, mf, sol);
    let observers =
        metrics::observer_grid(i.outline, i.eye_height, i.margin.max(0.5), i.spacing.max(1.0), i.furniture);
    let ugr = metrics::ugr_survey(lums, sol, &observers);
    let worst_ugr = metrics::worst_ugr(&ugr);
    MoreResults {
        areas,
        walls,
        walls_all: Stats::of(&all),
        ceiling,
        cylindrical,
        eye_height: i.eye_height,
        ugr,
        worst_ugr,
        calc_ms: started.elapsed().as_secs_f64() * 1000.0,
    }
}

/// The requirement chosen for the room.
pub fn requirement(app: &RGLightApp) -> Requirement {
    standards::task(&app.room.task).map_or(app.room.custom_requirement, |t| t.requirement)
}

/// Results in the form the EN 12464-1 check needs.
pub fn achieved(app: &RGLightApp) -> Achieved {
    let more = app.more.as_ref();
    let pair = |s: &Stats| (s.count > 0).then_some((s.avg, s.u0));
    let room_req = requirement(app);
    let tasks = match more {
        Some(m) if m.areas.len() == app.room.areas.len() => app
            .room
            .areas
            .iter()
            .zip(&m.areas)
            .filter(|(a, _)| a.kind == AreaKind::Task)
            .map(|(a, r)| TaskAchieved {
                name: a.name.clone(),
                requirement: a.requirement(room_req),
                em: (r.result.stats.count > 0).then_some(r.result.stats.avg),
                u0: (r.result.stats.count > 0).then_some(r.result.stats.u0),
                surrounding: r.surrounding.as_ref().and_then(|s| pair(&s.stats)),
            })
            .collect(),
        _ => Vec::new(),
    };
    Achieved {
        tasks,
        em: app.result.as_ref().map(|r| r.stats.avg),
        u0: app.result.as_ref().map(|r| r.stats.u0),
        ugr: more.and_then(|m| m.worst_ugr).and_then(|p| p.ugr.value()),
        ra: app.room.ra,
        ez: more.and_then(|m| pair(&m.cylindrical.stats)),
        walls: more.and_then(|m| pair(&m.walls_all)),
        ceiling: more.and_then(|m| pair(&m.ceiling.stats)),
    }
}

/// (checks met, checks made) for the summary in the side panel.
pub fn compliance_summary(app: &RGLightApp) -> Option<(usize, usize)> {
    app.result.as_ref()?;
    let checks = standards::check(&requirement(app), &achieved(app));
    let met = checks.iter().filter(|c| c.outcome == Outcome::Pass).count();
    let made = checks.iter().filter(|c| c.outcome != Outcome::Unknown).count();
    Some((met, made))
}

fn outcome_label(ui: &mut egui::Ui, o: Outcome) -> egui::Response {
    let (text, colour) = match o {
        Outcome::Pass => ("Pass", Color32::from_rgb(40, 150, 70)),
        Outcome::Fail => ("Fail", Color32::from_rgb(210, 60, 50)),
        Outcome::Unknown => ("—", ui.visuals().weak_text_color()),
    };
    ui.label(RichText::new(text).strong().color(colour))
}

fn view_name(deg: f64) -> &'static str {
    match deg.round() as i32 {
        0 => "+x",
        90 => "+y",
        180 => "−x",
        _ => "−y",
    }
}

pub fn results_view(ui: &mut egui::Ui, app: &mut RGLightApp) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        requirements_section(ui, app);
        ui.add_space(8.0);
        daylight_section(ui, app);
        if app.result.is_none() {
            ui.label(RichText::new("Import a luminaire and place it to see results.").weak());
            return;
        }
        checks_section(ui, app);
        ui.add_space(8.0);
        surfaces_section(ui, app);
        ui.add_space(8.0);
        ugr_section(ui, app);
        ui.add_space(8.0);
        // The grids below follow the same display settings as the plan.
        app.display.controls(ui, "lx");
        if let Some(k) = crate::display::key(&app.display, "lx") {
            ui.label(RichText::new(k).weak().small());
        }
        ui.horizontal_wrapped(|ui| {
            for (c, what) in crate::display::swatches(&app.display, "lx") {
                ui.label(RichText::new("■").color(c));
                ui.label(RichText::new(what).small());
            }
        });
        areas_section(ui, app);
        ui.add_space(8.0);
        walls_section(ui, app);
    });
}

fn requirements_section(ui: &mut egui::Ui, app: &mut RGLightApp) {
    ui.heading("Requirements (EN 12464-1)");
    ui.horizontal(|ui| {
        ui.label("Room or task");
        egui::ComboBox::from_id_salt("task")
            .width(360.0)
            .selected_text(standards::task_label(&app.room.task))
            .show_ui(ui, |ui| {
                let mut area = "";
                for t in TASKS {
                    if t.area != area {
                        area = t.area;
                        ui.label(RichText::new(area).strong());
                    }
                    ui.selectable_value(&mut app.room.task, t.id.to_string(), format!("   {}", t.name));
                }
                ui.separator();
                if ui.selectable_label(app.room.task == CUSTOM, "Custom requirements").clicked() {
                    // Start from the values of the current choice.
                    app.room.custom_requirement = requirement(app);
                    app.room.task = CUSTOM.into();
                }
            });
    });
    let custom = app.room.task == CUSTOM;
    let mut r = requirement(app);
    egui::Grid::new("requirement").num_columns(4).spacing([16.0, 4.0]).show(ui, |ui| {
        ui.add_enabled_ui(custom, |ui| {
            ui.horizontal(|ui| {
                ui.label("Ēm (lx)");
                ui.add(egui::DragValue::new(&mut r.em).range(0.0..=10000.0).speed(5.0));
                ui.label("U₀");
                ui.add(egui::DragValue::new(&mut r.u0).range(0.0..=1.0).speed(0.01).max_decimals(2));
                ui.label("UGR_L");
                ui.add(egui::DragValue::new(&mut r.ugr_l).range(10.0..=34.0).speed(0.2).max_decimals(0));
                ui.label("Ra");
                ui.add(egui::DragValue::new(&mut r.ra).range(0.0..=100.0).max_decimals(0));
            });
        });
        ui.end_row();
        ui.add_enabled_ui(custom, |ui| {
            ui.horizontal(|ui| {
                ui.label("Ēz (lx)");
                ui.add(egui::DragValue::new(&mut r.ez).range(0.0..=2000.0).speed(5.0))
                    .on_hover_text("0 = no requirement");
                ui.label("Walls (lx)");
                ui.add(egui::DragValue::new(&mut r.walls).range(0.0..=2000.0).speed(5.0));
                ui.label("Ceiling (lx)");
                ui.add(egui::DragValue::new(&mut r.ceiling).range(0.0..=2000.0).speed(5.0));
            });
        });
        ui.end_row();
    });
    if custom && r != app.room.custom_requirement {
        app.room.custom_requirement = r;
    }
    egui::Grid::new("design_inputs").num_columns(2).show(ui, |ui| {
        num(ui, "Ra of the light sources", &mut app.room.ra, 0.0..=100.0);
        ui.label("Observers");
        ui.horizontal(|ui| {
            ui.radio_value(&mut app.room.standing, false, "Seated (eye 1.2 m)");
            ui.radio_value(&mut app.room.standing, true, "Standing (eye 1.6 m)");
        });
        ui.end_row();
    });
    ui.label(
        RichText::new(
            "Values entered by hand from EN 12464-1:2021; check them against your copy of the standard. \
             Choose “Custom requirements” to change them.",
        )
        .weak()
        .small(),
    );
}

fn checks_section(ui: &mut egui::Ui, app: &RGLightApp) {
    let checks = standards::check(&requirement(app), &achieved(app));
    let met = checks.iter().filter(|c| c.outcome == Outcome::Pass).count();
    let failed = checks.iter().filter(|c| c.outcome == Outcome::Fail).count();
    ui.heading("Check");
    let summary = if failed == 0 && met == checks.len() {
        RichText::new(format!("All {} requirements met.", checks.len())).color(Color32::from_rgb(40, 150, 70))
    } else {
        RichText::new(format!("{met} of {} requirements met, {failed} not met.", checks.len()))
            .color(if failed > 0 { Color32::from_rgb(210, 60, 50) } else { ui.visuals().text_color() })
    };
    ui.label(summary.strong());
    egui::Grid::new("checks").num_columns(4).striped(true).spacing([20.0, 4.0]).show(ui, |ui| {
        for h in ["", "Required", "Achieved", "Result"] {
            ui.label(RichText::new(h).strong());
        }
        ui.end_row();
        for c in &checks {
            ui.label(&c.name).on_hover_text(c.note);
            ui.label(RichText::new(&c.required).monospace());
            ui.label(RichText::new(&c.achieved).monospace());
            outcome_label(ui, c.outcome).on_hover_text(c.note);
            ui.end_row();
        }
    });
    if !app.room.interreflections {
        ui.label(
            RichText::new("Reflected light is off: wall and ceiling values are direct light only, and UGR needs reflected light.")
                .weak()
                .small(),
        );
    }
}

/// Daylight factor on the workplane and the EN 17037 check.
fn daylight_section(ui: &mut egui::Ui, app: &RGLightApp) {
    use crate::openings::{en17037, OpeningKind};
    let Some(d) = &app.daylight else { return };
    let inputs = &app.room.daylight;
    ui.heading("Daylight");
    let windows = app.room.openings.iter().filter(|o| o.kind == OpeningKind::Window && o.lets_daylight_in()).count();
    let roofs = app.room.openings.iter().filter(|o| o.kind == OpeningKind::Rooflight).count();
    ui.label(
        RichText::new(format!(
            "Daylight factor under the {} (ground reflectance {:.0} %), {windows} window(s), {roofs} rooflight(s). Direct sunlight is not included.",
            inputs.sky_name(),
            inputs.ground_reflectance * 100.0
        ))
        .weak(),
    );
    let s = &d.grid.stats;
    egui::Grid::new("daylight_stats").num_columns(2).striped(true).spacing([20.0, 4.0]).show(ui, |ui| {
        for (k, v) in [
            ("Average daylight factor", format!("{:.2} %", s.avg)),
            ("Minimum", format!("{:.2} %", s.min)),
            ("Maximum", format!("{:.2} %", s.max)),
            ("Reached over 50 % of the area", format!("{:.2} %", d.over_half)),
            ("Reached over 95 % of the area", format!("{:.2} %", d.over_95)),
            ("Uniformity U₀ = Dmin/Davg", format!("{:.2}", s.u0)),
            ("Points", s.count.to_string()),
        ] {
            ui.label(k);
            ui.label(RichText::new(v).monospace());
            ui.end_row();
        }
    });
    ui.add_space(6.0);
    let rooflights_only = roofs > 0 && windows == 0;
    let checks = en17037(inputs, d, rooflights_only);
    ui.label(
        RichText::new(format!(
            "EN 17037 daylight provision, {} level (site median diffuse illuminance {:.0} lx)",
            inputs.level.name(),
            inputs.median_external_lx
        ))
        .strong(),
    );
    egui::Grid::new("daylight_checks").num_columns(4).striped(true).spacing([20.0, 4.0]).show(ui, |ui| {
        for h in ["", "Required", "Achieved", "Result"] {
            ui.label(RichText::new(h).strong());
        }
        ui.end_row();
        for c in &checks {
            ui.label(&c.name);
            ui.label(RichText::new(format!("{:.2} %", c.needed)).monospace());
            ui.label(RichText::new(format!("{:.2} %", c.reached)).monospace());
            outcome_label(ui, if c.met() { Outcome::Pass } else { Outcome::Fail });
            ui.end_row();
        }
    });
    ui.label(
        RichText::new(
            "Target = illuminance ÷ site median external diffuse illuminance. The targets (300/100, 500/300, 750/500 lx) \
             and the 95 % rule for rooflights were entered by hand: check them against your copy of EN 17037. \
             The reference plane here is the workplane grid; EN 17037 uses 0.85 m and a 0.5 m border.",
        )
        .weak()
        .small(),
    );
    ui.add_space(6.0);
    let g = &app.grid;
    let (w, h) = (g.u.length(), g.v.length());
    if w > 0.0 && h > 0.0 {
        let width = (ui.available_width() - 90.0).max(200.0);
        let scale = (width / w as f32).min(70.0);
        let max = s.max.max(1e-9);
        grid_map(ui, &app.display, &d.grid, w as f32 * scale, h as f32 * scale, max, false, 1);
        ui.label(RichText::new(format!("Daylight factor on the workplane, colour scale 0 – {max:.1} %. Grey: outside the room or inside furniture.")).weak().small());
    }
    ui.add_space(8.0);
}

fn stats_row(ui: &mut egui::Ui, name: &str, s: &Stats) {
    ui.label(name);
    for v in [format!("{:.0}", s.avg), format!("{:.0}", s.min), format!("{:.0}", s.max), format!("{:.2}", s.u0)] {
        ui.label(RichText::new(v).monospace());
    }
    ui.label(RichText::new(s.count.to_string()).monospace().weak());
    ui.end_row();
}

fn surfaces_section(ui: &mut egui::Ui, app: &RGLightApp) {
    ui.heading("Surfaces and grids");
    let Some(more) = &app.more else {
        ui.label(RichText::new("Calculating…").weak());
        return;
    };
    egui::Grid::new("surfaces").num_columns(6).striped(true).spacing([20.0, 4.0]).show(ui, |ui| {
        for h in ["", "Ē (lx)", "Emin", "Emax", "U₀", "Points"] {
            ui.label(RichText::new(h).strong());
        }
        ui.end_row();
        if let Some(r) = &app.result {
            stats_row(ui, &format!("Workplane ({:.2} m)", app.room.workplane), &r.stats);
        }
        if more.areas.len() == app.room.areas.len() {
            for (a, r) in app.room.areas.iter().zip(&more.areas) {
                stats_row(ui, &format!("{} ({:.2} m)", a.name, a.elevation), &r.result.stats);
                if let Some(s) = &r.surrounding {
                    stats_row(ui, "   surroundings", &s.stats);
                }
            }
        }
        stats_row(ui, &format!("Cylindrical ({:.1} m)", more.eye_height), &more.cylindrical.stats);
        stats_row(ui, "Ceiling", &more.ceiling.stats);
        stats_row(ui, "All walls", &more.walls_all);
        for (g, r) in &more.walls {
            stats_row(ui, &format!("   {} ({:.2} m)", g.name, g.u.length()), &r.stats);
        }
    });
    ui.label(
        RichText::new(format!(
            "Maintained values (maintenance factor {:.2}). Extra results calculated in {:.0} ms.",
            app.room.maintenance_factor, more.calc_ms
        ))
        .weak()
        .small(),
    );
}

fn ugr_section(ui: &mut egui::Ui, app: &RGLightApp) {
    ui.heading("Glare (UGR)");
    let Some(more) = &app.more else { return };
    let limit = requirement(app).ugr_l;
    let values: Vec<f64> = more.ugr.iter().filter_map(|p| p.ugr.value()).collect();
    match more.worst_ugr {
        Some(w) => {
            let v = w.ugr.value().unwrap_or_default();
            ui.label(
                RichText::new(format!(
                    "Highest UGR {:.1}, at x {:.1} m, y {:.1} m looking {}",
                    v,
                    w.eye.x,
                    w.eye.y,
                    view_name(w.view_deg)
                ))
                .strong(),
            );
            let over = values.iter().filter(|u| u.round() > limit).count();
            ui.label(format!(
                "{} observer positions × 4 directions: {} with a value, {} above UGR_L {:.0}.",
                more.ugr.len() / 4,
                values.len(),
                over,
                limit
            ));
        }
        None if more.ugr.iter().any(|p| p.ugr == Ugr::NoBackground) => {
            ui.label("UGR needs reflected light (the background luminance). Switch on “Include reflected light”.");
        }
        None => {
            ui.label("No luminaire is above eye level in front of any observer, so there is no discomfort glare to rate.");
        }
    }
    ui.label(
        RichText::new(
            "Calculated with the CIE 117 formula at each observer position, at eye height, looking along the room axes, \
             with new luminaires. Luminaires behind the observer or below eye level are not counted.",
        )
        .weak()
        .small(),
    );
}

/// Each wall unfolded as a false-colour elevation, on a common scale.
fn walls_section(ui: &mut egui::Ui, app: &RGLightApp) {
    let Some(more) = &app.more else { return };
    ui.heading("Wall elevations");
    // Scale to the 98th percentile so one bright spot next to a luminaire does not
    // wash out the rest; brighter cells show as the top colour.
    let mut sorted: Vec<f64> = more.walls.iter().flat_map(|(_, r)| r.values.iter().copied()).filter(|v| v.is_finite()).collect();
    sorted.sort_by(f64::total_cmp);
    let max = sorted.get(((sorted.len() as f64 * 0.98) as usize).min(sorted.len().saturating_sub(1))).copied().unwrap_or(1.0).max(1.0);
    let longest = more.walls.iter().map(|(g, _)| g.u.length()).fold(0.0, f64::max).max(0.1);
    let width = (ui.available_width() - 90.0).max(200.0);
    let scale = (width as f64 / longest).min(120.0) as f32;
    for (g, r) in &more.walls {
        ui.label(format!(
            "{} · {:.2} m · Ē {:.0} lx · U₀ {:.2} (seen from inside the room)",
            g.name,
            g.u.length(),
            r.stats.avg,
            r.stats.u0
        ));
        grid_map(ui, &app.display, r, g.u.length() as f32 * scale, g.v.length() as f32 * scale, max, true, 0);
        ui.add_space(6.0);
    }
    ui.label(RichText::new(format!("Colour scale 0 – {max:.0} lx; brighter cells show as the top colour. Grey: hidden behind furniture.")).weak().small());
}

/// Draw a grid result as false-colour cells, `w` × `h` points on screen. Row 0
/// is at the bottom. With `mirror`, columns run right to left.
#[allow(clippy::too_many_arguments)]
fn grid_map(ui: &mut egui::Ui, display: &crate::display::Display, r: &GridResult, w: f32, h: f32, max: f64, mirror: bool, decimals: usize) {
    let size = Vec2::new(w.max(4.0), h.max(4.0));
    let (resp, painter) = ui.allocate_painter(size + Vec2::new(0.0, 4.0), Sense::hover());
    let origin = resp.rect.min;
    let (cw, ch) = (size.x / r.nu as f32, size.y / r.nv as f32);
    for j in 0..r.nv {
        for i in 0..r.nu {
            let col = if mirror { r.nu - 1 - i } else { i };
            let min = origin + Vec2::new(col as f32 * cw, size.y - (j + 1) as f32 * ch);
            let cell = Rect::from_min_size(min, Vec2::new(cw, ch));
            let v = r.at(i, j);
            if !v.is_finite() {
                painter.rect_filled(cell, 0.0, Color32::from_gray(120));
                continue;
            }
            if let Some(fill) = display.cell_fill(v, max) {
                painter.rect_filled(cell, 0.0, fill);
            }
        }
    }
    let text = ui.visuals().text_color();
    // Point (x, y) of the grid on the screen.
    let at = |x: f64, y: f64| {
        let col = if mirror { (r.nu - 1) as f64 - x } else { x };
        origin + Vec2::new((col as f32 + 0.5) * cw, size.y - (y as f32 + 0.5) * ch)
    };
    let painter = painter.with_clip_rect(Rect::from_min_size(origin, size));
    crate::display::draw(&painter, display, r, max, decimals, &at, text, 10.0);
    painter.rect_stroke(Rect::from_min_size(origin, size), 0.0, Stroke::new(1.0, text), egui::StrokeKind::Middle);
}

/// Each task area and grid as a false-colour map in its own axes.
fn areas_section(ui: &mut egui::Ui, app: &RGLightApp) {
    let Some(more) = &app.more else { return };
    if app.room.areas.is_empty() || more.areas.len() != app.room.areas.len() {
        return;
    }
    ui.heading("Task areas and grids");
    let max = more
        .areas
        .iter()
        .map(|r| r.result.stats.max)
        .fold(0.0, f64::max)
        .max(1.0);
    let width = (ui.available_width() - 90.0).max(200.0);
    let room_req = requirement(app);
    for (a, r) in app.room.areas.iter().zip(&more.areas) {
        let s = &r.result.stats;
        let mut line = format!("{} · {:.2} × {:.2} m · Ē {:.0} lx · U₀ {:.2}", a.name, a.length, a.depth, s.avg, s.u0);
        if a.kind == AreaKind::Task {
            let req = a.requirement(room_req);
            line += &format!(" (needs {:.0} lx, U₀ {:.2})", req.em, req.u0);
        }
        if a.plane == Plane::Vertical {
            line += " · vertical";
        }
        ui.label(line);
        // Fit the width, at most 140 px per metre so small desks stay readable.
        let scale = (width / a.length as f32).min(140.0);
        grid_map(ui, &app.display, &r.result, a.length as f32 * scale, a.depth as f32 * scale, max, false, 0);
        ui.add_space(6.0);
    }
    ui.label(RichText::new(format!("Colour scale 0 – {max:.0} lx. Grey: inside furniture.")).weak().small());
}