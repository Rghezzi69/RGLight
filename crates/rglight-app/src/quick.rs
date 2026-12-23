//! Quick Calculator: how many luminaires a rectangular room needs, worked out with RGLight's
//! own calculation (direct and reflected light), not estimated from tables.
//!
//! A layout is a rows × columns array with half a spacing at the walls. The calculator first
//! calculates one layout to learn the light each luminaire gives, then calculates the layouts
//! around the count that suggests until it finds the one that meets the target as asked.

use crate::app::{LibraryEntry, RGLightApp, Room};
use crate::groups::LuminaireGroup;
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, RichText, Sense, Stroke};
use photometry::Photometry;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};

/// Most rows or columns tried.
const MAX: usize = 60;
/// Most layouts calculated for one answer.
const MAX_TRIES: usize = 10;

#[derive(Clone, Debug, PartialEq)]
pub struct QuickRoom {
    pub length: f64,
    pub width: f64,
    pub height: f64,
    pub workplane: f64,
    /// From the ceiling down to the luminaire.
    pub suspension: f64,
    pub ceiling: f64,
    pub wall: f64,
    pub floor: f64,
    pub maintenance_factor: f64,
}

impl Default for QuickRoom {
    fn default() -> Self {
        let r = Room::default();
        Self {
            length: 10.0,
            width: 6.0,
            height: r.height,
            workplane: r.workplane,
            suspension: 0.0,
            ceiling: r.ceiling_reflectance,
            wall: r.wall_reflectance,
            floor: r.floor_reflectance,
            maintenance_factor: r.maintenance_factor,
        }
    }
}

impl QuickRoom {
    pub fn mounting_height(&self) -> f64 {
        self.height - self.suspension
    }

    /// A project room with these sizes and surfaces (everything else as a new room).
    pub fn to_room(&self) -> Room {
        Room {
            length: self.length,
            width: self.width,
            height: self.height,
            workplane: self.workplane,
            ceiling_reflectance: self.ceiling,
            wall_reflectance: self.wall,
            floor_reflectance: self.floor,
            maintenance_factor: self.maintenance_factor,
            ..Room::default()
        }
    }
}

/// A luminaire picked for a layout.
#[derive(Clone)]
pub struct Lum {
    pub name: String,
    pub id: String,
    pub path: PathBuf,
    pub photometry: Arc<Photometry>,
    pub text: String,
}

impl PartialEq for Lum {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl std::fmt::Debug for Lum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.name)
    }
}

impl Lum {
    pub fn new(name: String, path: PathBuf, photometry: Arc<Photometry>, text: String) -> Self {
        Self { id: crate::database::fingerprint(&text), name, path, photometry, text }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    /// The fewest luminaires that give at least the target.
    AtLeast,
    /// The layout whose average is nearest the target.
    Nearest,
    /// The most luminaires that stay at or under the target.
    AtMost,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QuickLayout {
    pub luminaire: Option<Lum>,
    /// Average illuminance wanted on the workplane, lx.
    pub target: f64,
    pub rule: Rule,
    /// Fixed numbers of rows (across the width) and columns (along the length).
    pub rows: Option<usize>,
    pub cols: Option<usize>,
}

impl Default for QuickLayout {
    fn default() -> Self {
        Self { luminaire: None, target: 500.0, rule: Rule::AtLeast, rows: None, cols: None }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    pub rows: usize,
    pub cols: usize,
    pub avg: f64,
    pub min: f64,
    pub u0: f64,
    /// Along the length and across the width, m.
    pub spacing_x: f64,
    pub spacing_y: f64,
    /// Total input power, W (when the file gives it).
    pub watts: Option<f64>,
    /// Power per floor area, W/m².
    pub power_density: Option<f64>,
    /// Largest spacing over the height above the workplane.
    pub spacing_to_height: f64,
    /// Said when the target could not be met as asked.
    pub note: Option<String>,
}

impl Outcome {
    pub fn count(&self) -> usize {
        self.rows * self.cols
    }
}

/// Average, minimum and uniformity on the workplane for one array.
pub fn evaluate(room: &QuickRoom, lum: &Lum, rows: usize, cols: usize) -> Option<(f64, f64, f64)> {
    let mut app = RGLightApp::with_files(vec![]);
    app.room = room.to_room();
    app.library.push(Arc::new(LibraryEntry { path: lum.path.clone(), photometry: lum.photometry.clone(), text: lum.text.clone() }));
    let mut g = LuminaireGroup::array("Quick", Some(0), room.mounting_height());
    (g.rows, g.cols) = (rows, cols);
    app.groups = vec![g];
    app.recalculate_now();
    let s = &app.result.as_ref()?.stats;
    Some((s.avg, s.min, if s.avg > 0.0 { s.min / s.avg } else { 0.0 }))
}

/// The arrays to choose from, fewest luminaires first: with nothing fixed, spacings about equal
/// both ways; with rows or columns fixed, the other one free.
fn family(room: &QuickRoom, layout: &QuickLayout) -> Vec<(usize, usize)> {
    let mut f: Vec<(usize, usize)> = match (layout.rows, layout.cols) {
        (Some(r), Some(c)) => vec![(r.max(1), c.max(1))],
        (Some(r), None) => (1..=MAX).map(|c| (r.max(1), c)).collect(),
        (None, Some(c)) => (1..=MAX).map(|r| (r, c.max(1))).collect(),
        (None, None) => {
            let mut v = Vec::new();
            for r in 1..=MAX {
                let c = ((room.length / room.width) * r as f64).round().clamp(1.0, MAX as f64) as usize;
                v.push((r, c));
            }
            for c in 1..=MAX {
                let r = ((room.width / room.length) * c as f64).round().clamp(1.0, MAX as f64) as usize;
                v.push((r, c));
            }
            v
        }
    };
    f.sort_by_key(|&(r, c)| (r * c, r.abs_diff(c)));
    f.dedup_by_key(|&mut (r, c)| r * c);
    f
}

/// Finds the layout for one luminaire and target.
pub fn solve(room: &QuickRoom, layout: &QuickLayout) -> Result<Outcome, String> {
    let lum = layout.luminaire.as_ref().ok_or("Pick a luminaire")?;
    if room.length <= 0.0 || room.width <= 0.0 {
        return Err("The room needs a length and a width".into());
    }
    let above = room.mounting_height() - room.workplane;
    if above < 0.1 {
        return Err("The luminaires must hang above the workplane".into());
    }
    let fam = family(room, layout);
    let mut done: HashMap<(usize, usize), (f64, f64, f64)> = HashMap::new();
    let mut calc = |k: usize| -> Option<f64> {
        let key = fam[k];
        if let Some(v) = done.get(&key) {
            return Some(v.0);
        }
        if done.len() >= MAX_TRIES {
            return None;
        }
        let v = evaluate(room, lum, key.0, key.1)?;
        done.insert(key, v);
        Some(v.0)
    };
    let target = layout.target.max(0.0);
    // One layout with spacing about the height above the workplane tells the light per luminaire.
    let start = fam
        .iter()
        .position(|&(r, c)| (room.length / c as f64).max(room.width / r as f64) <= above)
        .unwrap_or(fam.len() - 1);
    let per = calc(start).ok_or("The calculation failed")? / (fam[start].0 * fam[start].1) as f64;
    let estimate = |k: usize| per * (fam[k].0 * fam[k].1) as f64;
    let last = fam.len() - 1;
    let mut note = None;
    let pick = match layout.rule {
        Rule::AtLeast => {
            let mut k = (0..=last).find(|&k| estimate(k) >= target).unwrap_or(last);
            // Up while short of the target, then down while one fewer is still enough.
            while k < last && calc(k).is_some_and(|e| e < target) {
                k += 1;
            }
            while k > 0 && calc(k - 1).is_some_and(|e| e >= target) {
                k -= 1;
            }
            if calc(k).is_some_and(|e| e < target) {
                note = Some(format!("Even {} luminaires do not reach {target:.0} lx", fam[k].0 * fam[k].1));
            }
            k
        }
        Rule::AtMost => {
            let mut k = (0..=last).rev().find(|&k| estimate(k) <= target).unwrap_or(0);
            while k > 0 && calc(k).is_some_and(|e| e > target) {
                k -= 1;
            }
            while k < last && calc(k + 1).is_some_and(|e| e <= target) {
                k += 1;
            }
            if calc(k).is_some_and(|e| e > target) {
                note = Some(format!("Even {} luminaire(s) give more than {target:.0} lx", fam[k].0 * fam[k].1));
            }
            k
        }
        Rule::Nearest => {
            let mut k = (0..=last)
                .min_by(|&a, &b| (estimate(a) - target).abs().total_cmp(&(estimate(b) - target).abs()))
                .unwrap_or(0);
            // Move while a neighbour is nearer.
            loop {
                let here = calc(k).map(|e| (e - target).abs());
                let down = (k > 0).then(|| calc(k - 1).map(|e| (e - target).abs())).flatten();
                let up = (k < last).then(|| calc(k + 1).map(|e| (e - target).abs())).flatten();
                match (here, down, up) {
                    (Some(h), Some(d), _) if d < h => k -= 1,
                    (Some(h), _, Some(u)) if u < h => k += 1,
                    _ => break,
                }
            }
            k
        }
    };
    calc(pick);
    let (rows, cols) = fam[pick];
    let &(avg, min, u0) = done.get(&(rows, cols)).ok_or("The calculation failed")?;
    let (sx, sy) = (room.length / cols as f64, room.width / rows as f64);
    let watts = lum.photometry.input_watts.filter(|w| *w > 0.0).map(|w| w * (rows * cols) as f64);
    Ok(Outcome {
        rows,
        cols,
        avg,
        min,
        u0,
        spacing_x: sx,
        spacing_y: sy,
        watts,
        power_density: watts.map(|w| w / (room.length * room.width)),
        spacing_to_height: sx.max(sy) / above,
        note,
    })
}

type Answers = [Option<Result<Outcome, String>>; 3];
type Inputs = (QuickRoom, [QuickLayout; 3]);

/// The Quick Calculator window.
#[derive(Default)]
pub struct QuickWindow {
    pub open: bool,
    pub room: QuickRoom,
    pub layouts: [QuickLayout; 3],
    pub current: usize,
    pub answers: Answers,
    /// Inputs the answers belong to.
    answered: Option<Inputs>,
    /// Inputs being calculated, and where the answers will come.
    job: Option<(Inputs, mpsc::Receiver<Answers>)>,
    /// When the inputs last changed (calculation waits until typing pauses).
    changed: Option<(std::time::Instant, Inputs)>,
    search: String,
}

/// What the window asks the app to do.
pub enum QuickAction {
    CreateRoom(usize),
}

impl QuickWindow {
    /// Starts with the room being edited and the luminaire picked in the project.
    pub fn open_from(&mut self, app: &RGLightApp) {
        if !self.open && self.layouts.iter().all(|l| l.luminaire.is_none()) {
            let r = &app.room;
            if !r.outdoor {
                self.room = QuickRoom {
                    length: r.length,
                    width: r.width,
                    height: r.height,
                    workplane: r.workplane,
                    suspension: 0.0,
                    ceiling: r.ceiling_reflectance,
                    wall: r.wall_reflectance,
                    floor: r.floor_reflectance,
                    maintenance_factor: r.maintenance_factor,
                };
            }
            if let Some(e) = app.selected.and_then(|i| app.library.get(i)) {
                self.layouts[0].luminaire =
                    Some(Lum::new(e.photometry.display_name(), e.path.clone(), e.photometry.clone(), e.text.clone()));
            }
        }
        self.open = true;
    }

    /// Starts a calculation when the inputs have settled, and takes in finished ones.
    fn run(&mut self, ctx: &egui::Context) {
        let inputs = (self.room.clone(), self.layouts.clone());
        if let Some((want, rx)) = &self.job
            && let Ok(answers) = rx.try_recv()
        {
            if *want == inputs {
                self.answers = answers;
                self.answered = Some(want.clone());
            }
            self.job = None;
        }
        if self.answered.as_ref() == Some(&inputs) || self.job.as_ref().is_some_and(|(w, _)| *w == inputs) {
            return;
        }
        let now = std::time::Instant::now();
        match &self.changed {
            Some((t, seen)) if *seen == inputs => {
                if now.duration_since(*t).as_secs_f64() < 0.4 {
                    ctx.request_repaint_after(std::time::Duration::from_millis(100));
                    return;
                }
            }
            _ => {
                self.changed = Some((now, inputs));
                ctx.request_repaint_after(std::time::Duration::from_millis(450));
                return;
            }
        }
        if self.job.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let (room, layouts) = inputs.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let answers: Answers = std::array::from_fn(|k| layouts[k].luminaire.as_ref().map(|_| solve(&room, &layouts[k])));
            let _ = tx.send(answers);
            ctx.request_repaint();
        });
        self.job = Some((inputs, rx));
    }

    pub fn busy(&self) -> bool {
        self.job.is_some() || self.changed.as_ref().is_some_and(|(_, seen)| Some(seen) != self.answered.as_ref())
    }

    pub fn show(&mut self, ctx: &egui::Context, app: &mut RGLightApp) -> Option<QuickAction> {
        if !self.open {
            return None;
        }
        self.run(ctx);
        let mut open = true;
        let mut action = None;
        egui::Window::new("Quick Calculator")
            .open(&mut open)
            .default_size([1000.0, 640.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                egui::Panel::left("quick_inputs").default_size(340.0).min_size(300.0).show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("quick_inputs_scroll").show(ui, |ui| self.inputs(ui, app));
                });
                egui::Panel::bottom("quick_compare").show(ui, |ui| {
                    if let Some(a) = self.compare(ui) {
                        action = Some(a);
                    }
                });
                egui::CentralPanel::default().show(ui, |ui| {
                    if let Some(a) = self.answer(ui) {
                        action = Some(a);
                    }
                });
            });
        if !open {
            self.open = false;
        }
        action
    }

    fn inputs(&mut self, ui: &mut egui::Ui, app: &mut RGLightApp) {
        ui.heading("Room");
        let r = &mut self.room;
        egui::Grid::new("quick_room").num_columns(2).show(ui, |ui| {
            metres(ui, "Length", &mut r.length, 0.5..=500.0);
            metres(ui, "Width", &mut r.width, 0.5..=500.0);
            metres(ui, "Height", &mut r.height, 1.0..=50.0);
            metres(ui, "Workplane height", &mut r.workplane, 0.0..=10.0);
            metres(ui, "Suspension (ceiling to luminaire)", &mut r.suspension, 0.0..=20.0);
            percent(ui, "Ceiling reflectance", &mut r.ceiling);
            percent(ui, "Wall reflectance", &mut r.wall);
            percent(ui, "Floor reflectance", &mut r.floor);
            ui.label("Maintenance factor");
            ui.add(egui::DragValue::new(&mut r.maintenance_factor).range(0.3..=1.0).speed(0.01).max_decimals(2));
            ui.end_row();
        });
        let above = r.mounting_height() - r.workplane;
        ui.label(RichText::new(format!("Luminaires at {:.2} m, {above:.2} m above the workplane", r.mounting_height())).weak());

        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.heading("Layout");
            for (k, name) in ["A", "B", "C"].into_iter().enumerate() {
                ui.selectable_value(&mut self.current, k, name);
            }
        });
        let k = self.current;
        ui.label(RichText::new("Up to three layouts, compared below. Each can use its own luminaire.").weak());
        self.luminaire_picker(ui, app, k);
        let l = &mut self.layouts[k];
        egui::Grid::new("quick_layout").num_columns(2).show(ui, |ui| {
            ui.label("Average wanted");
            ui.add(egui::DragValue::new(&mut l.target).range(1.0..=100_000.0).speed(5.0).suffix(" lx").max_decimals(0));
            ui.end_row();
            ui.label("The average should be");
            ui.vertical(|ui| {
                ui.radio_value(&mut l.rule, Rule::AtLeast, "at least that (fewest luminaires)");
                ui.radio_value(&mut l.rule, Rule::Nearest, "as near as possible");
                ui.radio_value(&mut l.rule, Rule::AtMost, "at most that");
            });
            ui.end_row();
            fixed(ui, "Rows (across the width)", &mut l.rows);
            fixed(ui, "Columns (along the length)", &mut l.cols);
        });
    }

    fn luminaire_picker(&mut self, ui: &mut egui::Ui, app: &mut RGLightApp, k: usize) {
        let current = self.layouts[k].luminaire.as_ref().map_or("Pick a luminaire…".to_owned(), |l| l.name.clone());
        let mut picked = None;
        ui.horizontal(|ui| {
            ui.label("Luminaire");
            egui::ComboBox::from_id_salt(("quick_lum", k)).width(230.0).selected_text(current).height(420.0).show_ui(ui, |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.search).hint_text("search").desired_width(220.0));
                let words: Vec<String> = self.search.split_whitespace().map(str::to_lowercase).collect();
                let fits = |s: &str| {
                    let s = s.to_lowercase();
                    words.iter().all(|w| s.contains(w.as_str()))
                };
                if !app.library.is_empty() {
                    ui.label(RichText::new("In this project").strong());
                }
                for e in &app.library {
                    let name = e.photometry.display_name();
                    if fits(&format!("{name} {} {}", e.photometry.manufacturer, e.photometry.luminaire))
                        && ui.selectable_label(false, &name).clicked()
                    {
                        picked = Some(Lum::new(name, e.path.clone(), e.photometry.clone(), e.text.clone()));
                    }
                }
                let Some(db) = app.database.db() else { return };
                let mut entries: Vec<(String, String, bool)> = db
                    .index
                    .entries
                    .iter()
                    .filter(|e| fits(&format!("{} {} {} {} {}", e.name(), e.manufacturer, e.description, e.tag, e.notes)))
                    .map(|e| (e.id.clone(), format!("{}  {}", e.name(), e.manufacturer), e.favourite))
                    .collect();
                entries.sort_by(|a, b| b.2.cmp(&a.2).then(a.1.to_lowercase().cmp(&b.1.to_lowercase())));
                if !entries.is_empty() {
                    ui.label(RichText::new("From the database").strong());
                }
                for (id, label, fav) in entries {
                    let label = if fav { format!("{label}  (favourite)") } else { label };
                    if ui.selectable_label(false, label).clicked()
                        && let Ok((p, text, path)) = db.load(&id)
                    {
                        let name = db.get(&id).map(|e| e.name()).unwrap_or_default();
                        picked = Some(Lum::new(name, path, p, text));
                    }
                }
            });
        });
        if let Some(l) = picked {
            self.layouts[k].luminaire = Some(l);
        }
    }

    fn answer(&mut self, ui: &mut egui::Ui) -> Option<QuickAction> {
        let k = self.current;
        ui.horizontal(|ui| {
            ui.heading(format!("Layout {}", ["A", "B", "C"][k]));
            if self.busy() {
                ui.spinner();
                ui.label(RichText::new("calculating…").weak());
            }
        });
        let Some(answer) = self.answers[k].clone() else {
            ui.label(RichText::new("Pick a luminaire on the left.").weak());
            return None;
        };
        let o = match answer {
            Ok(o) => o,
            Err(e) => {
                ui.colored_label(Color32::from_rgb(220, 80, 60), e);
                return None;
            }
        };
        let mut action = None;
        if let Some(n) = &o.note {
            ui.colored_label(Color32::from_rgb(230, 150, 40), n);
        }
        ui.horizontal(|ui| {
            big(ui, &format!("{}", o.count()), "luminaires");
            big(ui, &format!("{} × {}", o.rows, o.cols), "rows × columns");
            big(ui, &format!("{:.0} lx", o.avg), "average Ē");
            big(ui, &format!("{:.0} lx", o.min), "minimum");
            big(ui, &format!("{:.2}", o.u0), "uniformity U₀");
            if let Some(p) = o.power_density {
                big(ui, &format!("{p:.1} W/m²"), "power density");
            }
        });
        egui::Grid::new("quick_facts").num_columns(2).show(ui, |ui| {
            ui.label("Spacing");
            ui.label(format!("{:.2} m along the length, {:.2} m across the width", o.spacing_x, o.spacing_y));
            ui.end_row();
            ui.label("From the walls");
            ui.label(format!("{:.2} m at the ends, {:.2} m at the sides", o.spacing_x / 2.0, o.spacing_y / 2.0));
            ui.end_row();
            ui.label("Spacing ÷ height");
            ui.label(format!("{:.2} (largest spacing over the height above the workplane)", o.spacing_to_height));
            ui.end_row();
            if let Some(w) = o.watts {
                ui.label("Total power");
                ui.label(format!("{w:.0} W"));
                ui.end_row();
            }
        });
        ui.label(RichText::new("Ē, minimum and U₀ on the workplane, leaving out a 0.5 m band at the walls; direct and reflected light, with the maintenance factor.").weak().small());
        if ui.button(RichText::new("Create this room in the project").strong()).clicked() {
            action = Some(QuickAction::CreateRoom(k));
        }
        plan(ui, &self.room, &o);
        action
    }

    fn compare(&mut self, ui: &mut egui::Ui) -> Option<QuickAction> {
        ui.add_space(4.0);
        ui.strong("Compare");
        let mut action = None;
        egui::Grid::new("quick_compare_grid").num_columns(9).striped(true).show(ui, |ui| {
            for h in ["", "Luminaire", "Count", "Rows × cols", "Ē", "Emin", "U₀", "W/m²", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for k in 0..3 {
                if ui.selectable_label(self.current == k, ["A", "B", "C"][k]).clicked() {
                    self.current = k;
                }
                ui.label(self.layouts[k].luminaire.as_ref().map_or("—".into(), |l| l.name.clone()));
                match &self.answers[k] {
                    Some(Ok(o)) => {
                        ui.label(o.count().to_string());
                        ui.label(format!("{} × {}", o.rows, o.cols));
                        ui.label(format!("{:.0} lx", o.avg));
                        ui.label(format!("{:.0} lx", o.min));
                        ui.label(format!("{:.2}", o.u0));
                        ui.label(o.power_density.map_or("—".into(), |p| format!("{p:.1}")));
                        if ui.small_button("Create room").clicked() {
                            action = Some(QuickAction::CreateRoom(k));
                        }
                    }
                    Some(Err(e)) => {
                        ui.label(e);
                        for _ in 0..6 {
                            ui.label("");
                        }
                    }
                    None => {
                        for _ in 0..7 {
                            ui.label("");
                        }
                    }
                }
                ui.end_row();
            }
        });
        ui.add_space(4.0);
        action
    }
}

fn metres(ui: &mut egui::Ui, label: &str, v: &mut f64, range: std::ops::RangeInclusive<f64>) {
    ui.label(label);
    ui.add(egui::DragValue::new(v).range(range).speed(0.05).suffix(" m").max_decimals(2));
    ui.end_row();
}

fn percent(ui: &mut egui::Ui, label: &str, v: &mut f64) {
    ui.label(label);
    let mut p = *v * 100.0;
    if ui.add(egui::DragValue::new(&mut p).range(0.0..=95.0).speed(0.5).suffix(" %").max_decimals(0)).changed() {
        *v = p / 100.0;
    }
    ui.end_row();
}

fn fixed(ui: &mut egui::Ui, label: &str, v: &mut Option<usize>) {
    ui.label(label);
    ui.horizontal(|ui| {
        let mut on = v.is_some();
        if ui.checkbox(&mut on, "fixed").changed() {
            *v = on.then_some(v.unwrap_or(2));
        }
        if let Some(n) = v {
            ui.add(egui::DragValue::new(n).range(1..=MAX));
        } else {
            ui.label(RichText::new("worked out").weak());
        }
    });
    ui.end_row();
}

fn big(ui: &mut egui::Ui, value: &str, what: &str) {
    ui.vertical(|ui| {
        ui.label(RichText::new(value).size(22.0).strong());
        ui.label(RichText::new(what).weak());
    });
    ui.add_space(14.0);
}

/// The room from above with the luminaires and the spacings.
fn plan(ui: &mut egui::Ui, room: &QuickRoom, o: &Outcome) {
    let avail = ui.available_size() - vec2(20.0, 10.0);
    if avail.x < 80.0 || avail.y < 80.0 {
        return;
    }
    let scale = ((avail.x - 60.0) / room.length as f32).min((avail.y - 50.0) / room.width as f32).max(1.0);
    let size = vec2(room.length as f32 * scale, room.width as f32 * scale);
    let (rect, _) = ui.allocate_exact_size(size + vec2(60.0, 50.0), Sense::hover());
    let r = egui::Rect::from_min_size(rect.min + vec2(40.0, 10.0), size);
    let p = ui.painter();
    let text = ui.visuals().text_color();
    let weak = ui.visuals().weak_text_color();
    p.rect_stroke(r, 0.0, Stroke::new(1.5, text), egui::StrokeKind::Middle);
    let (sx, sy) = (o.spacing_x as f32 * scale, o.spacing_y as f32 * scale);
    let dot = (3.0f32).max((sx.min(sy) * 0.12).min(7.0));
    for row in 0..o.rows {
        for col in 0..o.cols {
            let c = pos2(r.left() + sx * (col as f32 + 0.5), r.top() + sy * (row as f32 + 0.5));
            p.circle_filled(c, dot, Color32::from_rgb(240, 170, 40));
            p.circle_stroke(c, dot, Stroke::new(1.0, Color32::from_rgb(150, 100, 20)));
        }
    }
    let font = FontId::proportional(12.0);
    // Overall sizes.
    p.text(pos2(r.center().x, r.bottom() + 6.0), Align2::CENTER_TOP, format!("{:.2} m", room.length), font.clone(), text);
    p.text(pos2(r.left() - 6.0, r.center().y), Align2::RIGHT_CENTER, format!("{:.2} m", room.width), font.clone(), text);
    // One spacing and the wall distance, along the first row and the first column.
    if o.cols > 1 {
        let y = r.top() + sy * 0.5 - dot - 4.0;
        let (a, b) = (r.left() + sx * 0.5, r.left() + sx * 1.5);
        p.line_segment([pos2(a, y), pos2(b, y)], Stroke::new(1.0, weak));
        p.text(pos2((a + b) / 2.0, y - 1.0), Align2::CENTER_BOTTOM, format!("{:.2}", o.spacing_x), font.clone(), weak);
    }
    if o.rows > 1 {
        let x = r.left() + sx * 0.5 + dot + 4.0;
        let (a, b) = (r.top() + sy * 0.5, r.top() + sy * 1.5);
        p.line_segment([pos2(x, a), pos2(x, b)], Stroke::new(1.0, weak));
        p.text(pos2(x + 3.0, (a + b) / 2.0), Align2::LEFT_CENTER, format!("{:.2}", o.spacing_y), font.clone(), weak);
    }
}

impl RGLightApp {
    /// Puts a Quick Calculator layout in the project: in the empty starting room, or as a new room.
    pub fn create_room_from_quick(&mut self, room: &QuickRoom, layout: &QuickLayout, o: &Outcome) {
        let Some(lum) = &layout.luminaire else { return };
        let print = &lum.id;
        let idx = match self.library.iter().position(|e| &crate::database::fingerprint(&e.text) == print) {
            Some(i) => i,
            None => {
                self.library.push(Arc::new(LibraryEntry { path: lum.path.clone(), photometry: lum.photometry.clone(), text: lum.text.clone() }));
                self.library.len() - 1
            }
        };
        self.selected = Some(idx);
        let mut g = LuminaireGroup::array("Array 1", Some(idx), room.mounting_height());
        (g.rows, g.cols) = (o.rows, o.cols);
        let mut new_room = room.to_room();
        // Keep the project's requirements and place for the new room.
        new_room.task = self.room.task.clone();
        new_room.custom_requirement = self.room.custom_requirement;
        new_room.sun = self.room.sun.clone();
        let empty = self.rooms.len() == 1
            && self.groups.is_empty()
            && self.room.openings.is_empty()
            && self.room.furniture.is_empty()
            && self.room.areas.is_empty()
            && self.room.underlay.is_none();
        let name = if empty {
            self.room = new_room;
            self.groups = vec![g];
            self.active_group = Some(0);
            self.rooms[self.active_room].name.clone()
        } else {
            let name = self.new_quick_room_name();
            self.rooms.push(crate::app::RoomEntry { name: name.clone(), room: new_room, groups: vec![g] });
            self.switch_room(self.rooms.len() - 1);
            name
        };
        self.tab = crate::app::Tab::Plan;
        self.log.push((true, format!("{name}: {} × {} {} from the Quick Calculator", o.rows, o.cols, lum.name)));
    }

    fn new_quick_room_name(&self) -> String {
        (1..).map(|n| format!("Room {n}")).find(|name| self.rooms.iter().all(|e| &e.name != name)).unwrap()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn downlight() -> Lum {
        let path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/LP-DL150_downlight.ies"));
        let (p, text) = crate::database::read_file(&path).unwrap();
        Lum::new("LP-DL150".into(), path, Arc::new(p), text)
    }

    fn room() -> QuickRoom {
        QuickRoom { length: 12.0, width: 6.0, height: 3.0, ..Default::default() }
    }

    #[test]
    fn at_least_finds_the_fewest_that_reach_the_target() {
        let room = room();
        let layout = QuickLayout { luminaire: Some(downlight()), target: 500.0, ..Default::default() };
        let o = solve(&room, &layout).unwrap();
        assert!(o.avg >= 500.0, "{o:?}");
        assert!(o.note.is_none());
        // The next smaller layout of the same kind falls short.
        let fam = family(&room, &layout);
        let k = fam.iter().position(|&rc| rc == (o.rows, o.cols)).unwrap();
        assert!(k > 0);
        let (r, c) = fam[k - 1];
        let (smaller, _, _) = evaluate(&room, layout.luminaire.as_ref().unwrap(), r, c).unwrap();
        assert!(smaller < 500.0, "{r}×{c} gives {smaller}");
        // Spacings about equal both ways, and the numbers add up.
        assert!((o.spacing_x / o.spacing_y - 1.0).abs() < 0.5, "{o:?}");
        assert!((o.spacing_x - 12.0 / o.cols as f64).abs() < 1e-9);
        let w = o.watts.unwrap();
        assert!((o.power_density.unwrap() - w / 72.0).abs() < 1e-9);
    }

    #[test]
    fn at_most_and_nearest_and_fixed_rows() {
        let room = room();
        let lum = Some(downlight());
        let at_most = solve(&room, &QuickLayout { luminaire: lum.clone(), target: 500.0, rule: Rule::AtMost, ..Default::default() }).unwrap();
        assert!(at_most.avg <= 500.0, "{at_most:?}");
        let at_least = solve(&room, &QuickLayout { luminaire: lum.clone(), target: 500.0, ..Default::default() }).unwrap();
        let nearest = solve(&room, &QuickLayout { luminaire: lum.clone(), target: 500.0, rule: Rule::Nearest, ..Default::default() }).unwrap();
        let off = |o: &Outcome| (o.avg - 500.0).abs();
        assert!(off(&nearest) <= off(&at_most) + 1e-9 && off(&nearest) <= off(&at_least) + 1e-9);
        // Two rows fixed: only the columns change.
        let fixed = solve(&room, &QuickLayout { luminaire: lum, target: 500.0, rows: Some(2), ..Default::default() }).unwrap();
        assert_eq!(fixed.rows, 2);
        assert!(fixed.avg >= 500.0, "{fixed:?}");
    }

    #[test]
    fn unreachable_targets_and_bad_rooms_are_said() {
        let room = room();
        let lum = Some(downlight());
        let o = solve(&room, &QuickLayout { luminaire: lum.clone(), target: 1.0e6, rows: Some(1), cols: Some(1), ..Default::default() }).unwrap();
        assert!(o.note.is_some());
        let low = QuickRoom { suspension: 2.5, ..room };
        assert!(solve(&low, &QuickLayout { luminaire: lum, ..Default::default() }).is_err());
        assert!(solve(&room, &QuickLayout::default()).is_err(), "no luminaire");
    }

    #[test]
    fn creating_the_room_fills_the_empty_project_then_adds_rooms() {
        let room = room();
        let layout = QuickLayout { luminaire: Some(downlight()), target: 300.0, ..Default::default() };
        let o = solve(&room, &layout).unwrap();
        let mut app = RGLightApp::with_files(vec![]);
        app.create_room_from_quick(&room, &layout, &o);
        assert_eq!(app.rooms.len(), 1, "the empty starting room is used");
        assert_eq!((app.room.length, app.room.width), (12.0, 6.0));
        assert_eq!((app.groups[0].rows, app.groups[0].cols), (o.rows, o.cols));
        app.recalculate_now();
        assert!((app.result.as_ref().unwrap().stats.avg - o.avg).abs() < 1e-6, "the project gives the same answer");
        app.create_room_from_quick(&room, &layout, &o);
        assert_eq!(app.rooms.len(), 2, "then a new room is added");
        assert_eq!(app.library.len(), 1, "the luminaire is not added twice");
    }
}
