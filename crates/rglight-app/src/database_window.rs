//! The "Luminaire database" window: the list with search and filters, and the details of the
//! luminaire picked, with your own label, tag, notes, favourites and collections.

use crate::database::{default_dir, is_photometric, Column, Database, Distribution, Entry, Filter, Show};
use eframe::egui::{self, pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense};
use std::path::PathBuf;

#[derive(Default)]
pub struct DatabaseWindow {
    pub open: bool,
    pub db: Option<Database>,
    /// Why the database could not be opened.
    pub error: Option<String>,
    pub filter: Filter,
    pub selected: Option<String>,
    confirm_remove: Option<String>,
    new_collection: String,
    pub message: Option<(bool, String)>,
    /// Keep copies of files imported into projects (on in the app, off in tests).
    pub mirror: bool,
}

/// What the window asks the app to do.
pub enum Action {
    Use(String),
}

impl DatabaseWindow {
    /// The database, opened from its usual place the first time it is needed.
    pub fn db(&mut self) -> Option<&mut Database> {
        if self.db.is_none() && self.error.is_none() {
            match default_dir().ok_or_else(|| "no folder for app data was found".to_owned()).and_then(Database::open) {
                Ok(db) => self.db = Some(db),
                Err(e) => self.error = Some(e),
            }
        }
        self.db.as_mut()
    }

    /// Adds files and folders, and picks the first one added.
    pub fn add_paths(&mut self, paths: &[PathBuf]) {
        let Some(db) = self.db() else { return };
        let r = db.add_paths(paths);
        for (name, e) in r.failed.iter().take(3) {
            eprintln!("{name}: {e}");
        }
        let mut msg = r.summary();
        if let Some((name, e)) = r.failed.first() {
            msg += &format!(" (first: {name}: {e})");
        }
        if let Some(id) = r.added.first() {
            self.selected = Some(id.clone());
        }
        self.message = Some((r.failed.is_empty(), msg));
    }

    pub fn show(&mut self, ctx: &egui::Context) -> Option<Action> {
        if !self.open {
            return None;
        }
        let mut open = true;
        let mut action = None;
        egui::Window::new("Luminaire database")
            .open(&mut open)
            .default_size([1150.0, 640.0])
            .min_size([700.0, 380.0])
            .resizable(true)
            .collapsible(false)
            .show(ctx, |ui| {
                if self.db().is_none() {
                    ui.colored_label(Color32::from_rgb(220, 80, 60), format!(
                        "The database could not be opened: {}",
                        self.error.as_deref().unwrap_or("unknown reason")
                    ));
                    return;
                }
                action = self.contents(ui);
            });
        if !open {
            self.open = false;
            self.confirm_remove = None;
        }
        action
    }

    fn contents(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let mut action = None;
        egui::Panel::top("db_tools").show(ui, |ui| self.toolbar(ui));
        egui::Panel::bottom("db_status").show(ui, |ui| self.status(ui));
        egui::Panel::right("db_details").default_size(320.0).min_size(260.0).show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("db_details_scroll").show(ui, |ui| {
                if let Some(a) = self.details(ui) {
                    action = Some(a);
                }
            });
        });
        egui::CentralPanel::default().show(ui, |ui| {
            if let Some(a) = self.table(ui) {
                action = Some(a);
            }
        });
        action
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            if ui.button("Add files…").clicked()
                && let Some(files) = rfd::FileDialog::new()
                    .set_title("Add luminaire files to the database")
                    .add_filter("Photometric files (IES, EULUMDAT)", &["ies", "IES", "ldt", "LDT", "eul", "EUL"])
                    .pick_files()
            {
                self.add_paths(&files);
            }
            if ui.button("Add a folder…").on_hover_text("Adds every IES and LDT file in the folder and its subfolders").clicked()
                && let Some(dir) = rfd::FileDialog::new().set_title("Add a folder of luminaire files").pick_folder()
            {
                self.add_paths(&[dir]);
            }
            ui.label(RichText::new("or drop files and folders here").weak());
            ui.separator();
            ui.label("Search");
            ui.add(
                egui::TextEdit::singleline(&mut self.filter.search)
                    .hint_text("manufacturer, name, tag, notes…")
                    .desired_width(240.0),
            );
            if !self.filter.search.is_empty() && ui.small_button("Clear").clicked() {
                self.filter.search.clear();
            }
        });
        let (manufacturers, collections) = match &self.db {
            Some(db) => (db.manufacturers(), db.collections()),
            None => (Vec::new(), Vec::new()),
        };
        let f = &mut self.filter;
        ui.horizontal_wrapped(|ui| {
            ui.label("Show");
            let show_text = match &f.show {
                Show::All => "All luminaires".to_owned(),
                Show::Recent => "Recently used".to_owned(),
                Show::Collection(c) => format!("Collection: {c}"),
            };
            egui::ComboBox::from_id_salt("db_show").selected_text(show_text).show_ui(ui, |ui| {
                ui.selectable_value(&mut f.show, Show::All, "All luminaires");
                ui.selectable_value(&mut f.show, Show::Recent, "Recently used");
                for c in &collections {
                    ui.selectable_value(&mut f.show, Show::Collection(c.clone()), format!("Collection: {c}"));
                }
            });
            ui.label("Manufacturer");
            egui::ComboBox::from_id_salt("db_manufacturer")
                .selected_text(f.manufacturer.clone().unwrap_or_else(|| "Any".into()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut f.manufacturer, None, "Any");
                    for m in &manufacturers {
                        ui.selectable_value(&mut f.manufacturer, Some(m.clone()), m);
                    }
                });
            ui.label("Light");
            egui::ComboBox::from_id_salt("db_light")
                .selected_text(f.distribution.map_or("Any", |d| d.name()))
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut f.distribution, None, "Any");
                    for d in Distribution::ALL {
                        ui.selectable_value(&mut f.distribution, Some(d), d.name());
                    }
                });
            ui.label("Lumens from");
            limit(ui, &mut f.min_lumens);
            ui.label("to");
            limit(ui, &mut f.max_lumens);
            ui.checkbox(&mut f.favourites, "Favourites only");
        });
        ui.add_space(2.0);
    }

    fn status(&mut self, ui: &mut egui::Ui) {
        let Some(db) = self.db.as_mut() else { return };
        ui.horizontal(|ui| {
            let mut keep = db.index.keep_project_imports;
            if ui
                .checkbox(&mut keep, "Also keep files imported into projects")
                .on_hover_text("Every IES or LDT file you import into a project is added to the database too")
                .changed()
            {
                db.index.keep_project_imports = keep;
                let _ = db.save();
            }
            if ui.button("Show the database folder").clicked() {
                let _ = std::fs::create_dir_all(&db.dir);
                open_folder(&db.dir);
            }
            if let Some((ok, m)) = &self.message {
                ui.separator();
                let colour = if *ok { ui.visuals().text_color() } else { Color32::from_rgb(230, 150, 40) };
                ui.colored_label(colour, m);
            }
        });
    }

    fn table(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let db = self.db.as_mut()?;
        let shown = db.shown(&self.filter);
        ui.label(format!("{} of {} luminaires", shown.len(), db.index.entries.len()));
        if db.index.entries.is_empty() {
            ui.add_space(20.0);
            ui.label("The database is empty. Add the IES or LDT files you use, one by one or a whole folder of");
            ui.label("manufacturer downloads at once. They stay here for every project, with your own notes.");
            return None;
        }
        let row_h = 22.0;
        let fixed: f32 = COLUMNS.iter().map(|c| c.2).sum();
        let flexible = (ui.available_width() - fixed - 16.0).max(100.0);
        let width = |w: f32| if w == 0.0 { flexible } else { w };
        let font = FontId::proportional(13.0);
        let visuals = ui.visuals().clone();
        let mut action = None;
        let mut toggle_star = None;
        // Wider than the space: the whole table scrolls sideways.
        egui::ScrollArea::horizontal().id_salt("db_wide").show(ui, |ui| {
        // Header: click a title to sort by it, again to reverse.
        let (head, _) = ui.allocate_exact_size(vec2(fixed + flexible, row_h), Sense::hover());
        ui.painter().rect_filled(head, 0.0, visuals.faint_bg_color);
        let mut x = head.left();
        for &(col, title, w, right) in COLUMNS {
            let r = Rect::from_min_size(pos2(x, head.top()), vec2(width(w), row_h));
            let resp = ui.interact(r, ui.scope_id().with(("db_head", title)), Sense::click());
            if resp.clicked() {
                if self.filter.sort == col {
                    self.filter.ascending = !self.filter.ascending;
                } else {
                    self.filter.sort = col;
                    self.filter.ascending = !matches!(col, Column::Lumens | Column::Efficacy | Column::Favourite);
                }
            }
            let colour = if resp.hovered() { visuals.strong_text_color() } else { visuals.text_color() };
            let text_rect = if self.filter.sort == col {
                // A small triangle at the end shows the sorted column and its direction.
                let c = pos2(r.right() - 9.0, r.center().y);
                let (tip, base) = if self.filter.ascending { (-4.0, 3.0) } else { (4.0, -3.0) };
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![pos2(c.x, c.y + tip), pos2(c.x - 4.0, c.y + base), pos2(c.x + 4.0, c.y + base)],
                    colour,
                    egui::Stroke::NONE,
                ));
                Rect::from_min_max(r.min, pos2(r.right() - 14.0, r.bottom()))
            } else {
                r
            };
            if col == Column::Favourite {
                star(ui.painter(), r.center(), 6.0, None, visuals.text_color());
            } else {
                cell(ui, text_rect, title, right, FontId::proportional(13.0), colour, true);
            }
            x += width(w);
        }

        egui::ScrollArea::vertical().id_salt("db_rows").auto_shrink([false, false]).show_rows(ui, row_h, shown.len(), |ui, range| {
            for k in range {
                let e = &db.index.entries[shown[k]];
                let (rect, resp) = ui.allocate_exact_size(vec2(fixed + flexible, row_h), Sense::click());
                let selected = self.selected.as_deref() == Some(e.id.as_str());
                let bg = if selected {
                    visuals.selection.bg_fill
                } else if resp.hovered() {
                    visuals.widgets.hovered.weak_bg_fill
                } else if k % 2 == 1 {
                    visuals.faint_bg_color
                } else {
                    Color32::TRANSPARENT
                };
                ui.painter().rect_filled(rect, 0.0, bg);
                let text_colour = if selected { visuals.selection.stroke.color } else { visuals.text_color() };
                let mut x = rect.left();
                for &(col, _, w, right) in COLUMNS {
                    let r = Rect::from_min_size(pos2(x, rect.top()), vec2(width(w), row_h));
                    if col == Column::Favourite {
                        if e.favourite {
                            star(ui.painter(), r.center(), 7.0, Some(GOLD), GOLD);
                        } else {
                            star(ui.painter(), r.center(), 6.0, None, visuals.weak_text_color());
                        }
                    } else {
                        cell(ui, r, &value(e, col), right, font.clone(), text_colour, false);
                    }
                    x += width(w);
                }
                if resp.clicked() {
                    let on_star = resp.interact_pointer_pos().is_some_and(|p| p.x < rect.left() + COLUMNS[0].2);
                    if on_star {
                        toggle_star = Some(e.id.clone());
                    } else {
                        self.selected = Some(e.id.clone());
                        self.confirm_remove = None;
                    }
                }
                if resp.double_clicked() {
                    action = Some(Action::Use(e.id.clone()));
                }
                resp.on_hover_text("Double-click to use it in the project");
            }
        });
        });
        if let Some(id) = toggle_star
            && let Some(e) = db.get_mut(&id)
        {
            e.favourite = !e.favourite;
            let _ = db.save();
        }
        action
    }

    fn details(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let id = self.selected.clone()?;
        let db = self.db.as_mut()?;
        let Some(e) = db.get(&id).cloned() else {
            ui.label(RichText::new("Pick a luminaire in the list.").weak());
            return None;
        };
        let mut action = None;
        ui.heading(e.name());
        ui.horizontal(|ui| {
            if ui.button(RichText::new("Use in project").strong()).clicked() {
                action = Some(Action::Use(id.clone()));
            }
            if self.confirm_remove.as_deref() == Some(id.as_str()) {
                ui.label("Remove from the database?");
                if ui.button("Remove").clicked() {
                    match db.remove(&id) {
                        Ok(()) => self.message = Some((true, format!("Removed {}", e.name()))),
                        Err(err) => self.message = Some((false, format!("Could not remove: {err}"))),
                    }
                    self.selected = None;
                    self.confirm_remove = None;
                }
                if ui.button("Keep").clicked() {
                    self.confirm_remove = None;
                }
            } else if ui.button("Remove…").on_hover_text("Projects that use it keep their own copy").clicked() {
                self.confirm_remove = Some(id.clone());
            }
        });
        ui.separator();

        egui::Grid::new("db_facts").num_columns(2).striped(true).show(ui, |ui| {
            let mut row = |k: &str, v: String| {
                if !v.trim().is_empty() {
                    ui.label(k);
                    ui.label(v);
                    ui.end_row();
                }
            };
            row("Manufacturer", e.manufacturer.clone());
            row("Catalogue no.", e.catalog.clone());
            row("Description", e.description.clone());
            row("Luminaire flux", e.lumens.map_or("n/a".into(), |l| format!("{l:.0} lm")));
            row("Power", e.watts.map_or("not given".into(), |w| format!("{w:.1} W")));
            row("Efficacy", e.efficacy().map_or(String::new(), |x| format!("{x:.0} lm/W")));
            row("Peak intensity", format!("{:.0} cd", e.max_cd));
            row("Beam angle", e.beam.map_or("n/a".into(), |b| format!("{b:.0}° (to half the peak)")));
            row("Light", e.distribution().map_or("n/a".into(), |d| {
                format!("{}: {:.0} % down", d.name(), e.down.unwrap_or(0.0) * 100.0)
            }));
            row("Colour temperature", e.cct.map_or(String::new(), |c| format!("{c:.0} K")));
            row("Colour rendering", e.cri.map_or(String::new(), |c| format!("CRI {c:.0}")));
            row("Luminous size", format!("{:.3} × {:.3} × {:.3} m", e.length_m, e.width_m, e.height_m));
            row("File", format!("{} ({})", e.original, e.format));
            row("Added", e.added.clone());
        });
        if e.warnings > 0 {
            ui.colored_label(Color32::from_rgb(230, 170, 40), format!("⚠ {} warning(s) when the file was read", e.warnings));
        }

        ui.add_space(6.0);
        ui.strong("Yours");
        let mut changed = false;
        let mut save_now = false;
        let mut edited = e.clone();
        egui::Grid::new("db_yours").num_columns(2).show(ui, |ui| {
            ui.label("Label");
            let r = ui.add(egui::TextEdit::singleline(&mut edited.label).hint_text("shown in the list instead").desired_width(220.0));
            changed |= r.changed();
            save_now |= r.lost_focus();
            ui.end_row();
            ui.label("Tag");
            let r = ui.add(egui::TextEdit::singleline(&mut edited.tag).hint_text("e.g. L1, Corridor").desired_width(220.0));
            changed |= r.changed();
            save_now |= r.lost_focus();
            ui.end_row();
            ui.label("Notes");
            let r = ui.add(egui::TextEdit::multiline(&mut edited.notes).desired_rows(2).desired_width(220.0));
            changed |= r.changed();
            save_now |= r.lost_focus();
            ui.end_row();
            ui.label("Favourite");
            if ui.checkbox(&mut edited.favourite, "").changed() {
                changed = true;
                save_now = true;
            }
            ui.end_row();
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Collections:");
            if edited.collections.is_empty() {
                ui.label(RichText::new("none").weak());
            }
            let mut drop = None;
            for (k, c) in edited.collections.iter().enumerate() {
                ui.label(RichText::new(c).strong());
                if ui.small_button("Remove").on_hover_text(format!("Take it out of {c}")).clicked() {
                    drop = Some(k);
                }
            }
            if let Some(k) = drop {
                edited.collections.remove(k);
                changed = true;
                save_now = true;
            }
        });
        let existing: Vec<String> = db.collections().into_iter().filter(|c| !edited.collections.contains(c)).collect();
        ui.horizontal(|ui| {
            if !existing.is_empty() {
                egui::ComboBox::from_id_salt("db_add_to").selected_text("Add to…").show_ui(ui, |ui| {
                    for c in &existing {
                        if ui.selectable_label(false, c).clicked() {
                            edited.collections.push(c.clone());
                            changed = true;
                            save_now = true;
                        }
                    }
                });
            }
            ui.add(egui::TextEdit::singleline(&mut self.new_collection).hint_text("new collection").desired_width(130.0));
            let name = self.new_collection.trim().to_owned();
            if ui.add_enabled(!name.is_empty(), egui::Button::new("Add")).clicked() {
                if !edited.collections.contains(&name) {
                    edited.collections.push(name);
                }
                self.new_collection.clear();
                changed = true;
                save_now = true;
            }
        });
        if changed && let Some(entry) = db.get_mut(&id) {
            *entry = edited;
        }
        if save_now && let Err(err) = db.save() {
            self.message = Some((false, format!("Could not save the database: {err}")));
        }

        ui.add_space(6.0);
        match db.photometry(&id) {
            Some(p) => {
                crate::polar::polar_plot(ui, &p);
                egui::CollapsingHeader::new("All file details").id_salt("db_meta").show(ui, |ui| {
                    for (k, v) in &p.metadata {
                        ui.label(format!("{k}: {v}"));
                    }
                    for w in &p.warnings {
                        ui.colored_label(Color32::from_rgb(230, 170, 40), format!("⚠ {w}"));
                    }
                });
            }
            None => {
                ui.colored_label(Color32::from_rgb(220, 80, 60), "The database's copy of this file is missing or cannot be read.");
            }
        }
        action
    }
}

/// Columns: what, title, width (0 = takes the rest), right-aligned.
const COLUMNS: &[(Column, &str, f32, bool)] = &[
    (Column::Favourite, "", 24.0, false),
    (Column::Manufacturer, "Manufacturer", 115.0, false),
    (Column::Name, "Name", 140.0, false),
    (Column::Lumens, "lm", 58.0, true),
    (Column::Watts, "W", 50.0, true),
    (Column::Efficacy, "lm/W", 54.0, true),
    (Column::Beam, "Beam", 54.0, true),
    (Column::Light, "Light", 80.0, false),
    (Column::Cct, "CCT", 58.0, true),
    (Column::Size, "Size (mm)", 86.0, true),
    (Column::Description, "Description", 0.0, false),
];

const GOLD: Color32 = Color32::from_rgb(235, 175, 30);

/// A five-pointed star, filled or as an outline (the font has no star character).
fn star(painter: &egui::Painter, c: egui::Pos2, r: f32, fill: Option<Color32>, line: Color32) {
    let points: Vec<egui::Pos2> = (0..10)
        .map(|k| {
            let a = std::f32::consts::PI * (k as f32 / 5.0) - std::f32::consts::FRAC_PI_2;
            let rr = if k % 2 == 0 { r } else { r * 0.45 };
            pos2(c.x + rr * a.cos(), c.y + rr * a.sin())
        })
        .collect();
    if let Some(colour) = fill {
        // The star is a fan of triangles around its centre.
        let mut mesh = egui::Mesh::default();
        mesh.colored_vertex(c, colour);
        for p in &points {
            mesh.colored_vertex(*p, colour);
        }
        for k in 0..10u32 {
            mesh.add_triangle(0, 1 + k, 1 + (k + 1) % 10);
        }
        painter.add(egui::Shape::mesh(mesh));
    }
    painter.add(egui::Shape::closed_line(points, egui::Stroke::new(1.0, line)));
}

fn value(e: &Entry, col: Column) -> String {
    let n = |o: Option<f64>, d: usize| o.map_or(String::new(), |v| format!("{v:.d$}"));
    match col {
        Column::Favourite => String::new(),
        Column::Manufacturer => e.manufacturer.clone(),
        Column::Name => e.name(),
        Column::Description => e.description.clone(),
        Column::Lumens => n(e.lumens, 0),
        Column::Watts => n(e.watts, 1),
        Column::Efficacy => n(e.efficacy(), 0),
        Column::Beam => e.beam.map_or(String::new(), |b| format!("{b:.0}°")),
        Column::Light => e.distribution().map_or(String::new(), |d| d.short().to_owned()),
        Column::Cct => e.cct.map_or(String::new(), |c| format!("{c:.0} K")),
        Column::Size => {
            let mm = |m: f64| (m * 1000.0).round();
            if e.length_m <= 0.0 && e.width_m <= 0.0 {
                String::new()
            } else {
                format!("{:.0} × {:.0}", mm(e.length_m), mm(e.width_m))
            }
        }
    }
}

/// Text in a cell, cut off at its edge.
fn cell(ui: &egui::Ui, r: Rect, text: &str, right: bool, font: FontId, colour: Color32, strong: bool) {
    let inner = r.shrink2(vec2(4.0, 0.0));
    let painter = ui.painter().with_clip_rect(inner.intersect(ui.clip_rect()));
    let (pos, align) = if right { (inner.right_center(), Align2::RIGHT_CENTER) } else { (inner.left_center(), Align2::LEFT_CENTER) };
    let font = if strong { FontId::proportional(font.size) } else { font };
    painter.text(pos, align, text, font, colour);
}

/// A lumen limit: 0 means none.
fn limit(ui: &mut egui::Ui, v: &mut Option<f64>) {
    let mut x = v.unwrap_or(0.0);
    let r = ui.add(egui::DragValue::new(&mut x).range(0.0..=200_000.0).speed(50.0).max_decimals(0).custom_formatter(|n, _| {
        if n <= 0.0 { "any".into() } else { format!("{n:.0}") }
    }));
    if r.changed() {
        *v = (x > 0.0).then_some(x);
    }
}

fn open_folder(dir: &std::path::Path) {
    let program = if cfg!(windows) {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let _ = std::process::Command::new(program).arg(dir).spawn();
}

/// Paths among those dropped that the database takes.
pub fn photometric(paths: &[PathBuf]) -> Vec<PathBuf> {
    paths.iter().filter(|p| p.is_dir() || is_photometric(p)).cloned().collect()
}
