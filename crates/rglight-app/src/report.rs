//! PDF report: cover with key results, project data and luminaire schedule,
//! the plan with false-colour illuminance, result tables with the EN 12464-1
//! check, a data sheet per luminaire type, and the calculation notes.
//!
//! Pages are first laid out as a list of simple drawing operations (text and
//! paths, in points from the top-left corner of an A4 page), which keeps the
//! layout testable, then written with krilla. Everything is vector: the plan
//! and polar curves stay sharp at any zoom. Text uses the Ubuntu font that egui
//! already ships (Ubuntu Font Licence, which allows embedding).

use crate::app::{bounds, Layer, RGLightApp};
use crate::areas::{AreaKind, Plane};
use crate::groups::Arrangement;
use crate::openings::{en17037, OpeningKind};
use crate::standards::{self, Outcome};
use calc::metrics::Ugr;
use glam::DVec2;
use photometry::Photometry;

const W: f32 = 595.28;
const H: f32 = 841.89;
const MARGIN: f32 = 50.0;
const BOTTOM: f32 = H - 60.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rgb(pub u8, pub u8, pub u8);

const BLACK: Rgb = Rgb(20, 20, 20);
const GREY: Rgb = Rgb(110, 110, 110);
const LIGHT: Rgb = Rgb(235, 235, 235);
const ACCENT: Rgb = Rgb(30, 90, 160);
const PASS: Rgb = Rgb(30, 130, 60);
const FAIL: Rgb = Rgb(190, 40, 40);

#[derive(Clone, Debug)]
pub enum Op {
    Text { x: f32, y: f32, size: f32, text: String, colour: Rgb },
    Path { pts: Vec<(f32, f32)>, closed: bool, fill: Option<Rgb>, stroke: Option<(Rgb, f32, bool)> },
}

/// Text widths from the font's advance widths.
struct Metrics {
    face: ttf_parser::Face<'static>,
}

impl Metrics {
    fn new() -> Self {
        Self { face: ttf_parser::Face::parse(epaint_default_fonts::UBUNTU_LIGHT, 0).expect("bundled font") }
    }

    fn width(&self, s: &str, size: f32) -> f32 {
        let upem = self.face.units_per_em() as f32;
        s.chars()
            .map(|c| self.face.glyph_index(c).and_then(|g| self.face.glyph_hor_advance(g)).unwrap_or(500) as f32)
            .sum::<f32>()
            * size
            / upem
    }

    /// Replace characters the font lacks with plain equivalents.
    fn clean(&self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for c in s.chars() {
            if self.face.glyph_index(c).is_some() || c == ' ' {
                out.push(c);
                continue;
            }
            out.push_str(match c {
                '₀' => "0",
                '≥' => ">=",
                '≤' => "<=",
                '✓' | '✔' => "OK",
                '✗' | '✘' => "X",
                '—' | '–' => "-",
                '⚠' => "!",
                _ => "?",
            });
        }
        out
    }
}

/// A report being laid out, page by page.
pub struct Report {
    pub pages: Vec<Vec<Op>>,
    y: f32,
    m: Metrics,
    title: String,
    /// Name of the room whose pages are being laid out, put before each heading.
    room: Option<String>,
}

#[derive(Clone, Copy, PartialEq)]
enum Align {
    Left,
    Right,
}

struct Col {
    header: &'static str,
    width: f32,
    align: Align,
}

fn col(header: &'static str, width: f32, align: Align) -> Col {
    Col { header, width, align }
}

/// A table cell: text and optional colour.
type Cell = (String, Option<Rgb>);

fn cell(s: impl Into<String>) -> Cell {
    (s.into(), None)
}

impl Report {
    fn new(title: &str) -> Self {
        Self { pages: Vec::new(), y: MARGIN, m: Metrics::new(), title: title.to_string(), room: None }
    }

    fn page(&mut self) {
        self.pages.push(Vec::new());
        self.y = MARGIN;
    }

    fn ops(&mut self) -> &mut Vec<Op> {
        if self.pages.is_empty() {
            self.pages.push(Vec::new());
        }
        self.pages.last_mut().unwrap()
    }

    /// Start a new page unless `h` more points fit on this one.
    fn ensure(&mut self, h: f32) {
        if self.pages.is_empty() || self.y + h > BOTTOM {
            self.page();
        }
    }

    fn text(&mut self, x: f32, y: f32, size: f32, s: &str, colour: Rgb) {
        let text = self.m.clean(s);
        self.ops().push(Op::Text { x, y, size, text, colour });
    }

    fn text_right(&mut self, right: f32, y: f32, size: f32, s: &str, colour: Rgb) {
        let w = self.m.width(&self.m.clean(s), size);
        self.text(right - w, y, size, s, colour);
    }

    fn path(&mut self, pts: Vec<(f32, f32)>, closed: bool, fill: Option<Rgb>, stroke: Option<(Rgb, f32, bool)>) {
        if pts.len() >= 2 {
            self.ops().push(Op::Path { pts, closed, fill, stroke });
        }
    }

    fn rect(&mut self, x: f32, y: f32, w: f32, h: f32, fill: Option<Rgb>, stroke: Option<(Rgb, f32, bool)>) {
        self.path(vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)], true, fill, stroke);
    }

    fn heading(&mut self, s: &str) {
        self.ensure(60.0);
        self.y += 8.0;
        let s = match &self.room {
            Some(room) => format!("{room} · {s}"),
            None => s.to_string(),
        };
        self.text(MARGIN, self.y + 16.0, 16.0, &s, ACCENT);
        self.y += 24.0;
        self.path(vec![(MARGIN, self.y), (W - MARGIN, self.y)], false, None, Some((ACCENT, 0.8, false)));
        self.y += 12.0;
    }

    fn subheading(&mut self, s: &str) {
        self.ensure(40.0);
        self.y += 4.0;
        self.text(MARGIN, self.y + 11.0, 11.5, s, BLACK);
        self.y += 18.0;
    }

    /// Wrapped paragraph across the text width.
    fn para(&mut self, s: &str, size: f32, colour: Rgb) {
        let width = W - 2.0 * MARGIN;
        let line_h = size * 1.35;
        let mut line = String::new();
        let mut lines = Vec::new();
        for word in s.split_whitespace() {
            let candidate = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if self.m.width(&candidate, size) > width && !line.is_empty() {
                lines.push(std::mem::replace(&mut line, word.to_string()));
            } else {
                line = candidate;
            }
        }
        if !line.is_empty() {
            lines.push(line);
        }
        for l in lines {
            self.ensure(line_h);
            self.text(MARGIN, self.y + size, size, &l, colour);
            self.y += line_h;
        }
        self.y += size * 0.5;
    }

    /// A table with a shaded header row; it continues on the next page if needed.
    fn table(&mut self, cols: &[Col], rows: &[Vec<Cell>]) {
        let size = 8.5;
        let row_h = 15.0;
        let header = |r: &mut Report| {
            r.rect(MARGIN, r.y, cols.iter().map(|c| c.width).sum(), row_h, Some(LIGHT), None);
            let mut x = MARGIN;
            for c in cols {
                match c.align {
                    Align::Left => r.text(x + 4.0, r.y + 10.5, size, c.header, GREY),
                    Align::Right => r.text_right(x + c.width - 4.0, r.y + 10.5, size, c.header, GREY),
                }
                x += c.width;
            }
            r.y += row_h;
        };
        self.ensure(row_h * 3.0);
        header(self);
        for row in rows {
            if self.y + row_h > BOTTOM {
                self.page();
                header(self);
            }
            let mut x = MARGIN;
            for (c, (text, colour)) in cols.iter().zip(row) {
                let colour = colour.unwrap_or(BLACK);
                // Shorten text that would run into the next column.
                let mut t = self.m.clean(text);
                while t.chars().count() > 1 && self.m.width(&t, size) > c.width - 8.0 {
                    t.pop();
                }
                match c.align {
                    Align::Left => self.text(x + 4.0, self.y + 10.5, size, &t, colour),
                    Align::Right => self.text_right(x + c.width - 4.0, self.y + 10.5, size, &t, colour),
                }
                x += c.width;
            }
            self.y += row_h;
            let total: f32 = cols.iter().map(|c| c.width).sum();
            self.path(vec![(MARGIN, self.y), (MARGIN + total, self.y)], false, None, Some((LIGHT, 0.5, false)));
        }
        self.y += 10.0;
    }

    /// Label / value pairs in two columns.
    fn pairs(&mut self, rows: &[(&str, String)]) {
        let rows: Vec<Vec<Cell>> = rows.iter().map(|(k, v)| vec![(k.to_string(), Some(GREY)), cell(v.clone())]).collect();
        let size = 9.0;
        for row in &rows {
            self.ensure(14.0);
            self.text(MARGIN, self.y + 10.0, size, &row[0].0, GREY);
            self.text(MARGIN + 170.0, self.y + 10.0, size, &row[1].0, BLACK);
            self.y += 14.0;
        }
        self.y += 6.0;
    }

    /// Page footers ("title · page n of N") once all pages exist.
    fn footers(&mut self) {
        let n = self.pages.len();
        for k in 0..n {
            let left = format!("{} · RGLight {}", self.title, env!("CARGO_PKG_VERSION"));
            let right = format!("Page {} of {n}", k + 1);
            let lw = self.m.clean(&left);
            let rw = self.m.width(&self.m.clean(&right), 8.0);
            let page = &mut self.pages[k];
            page.push(Op::Path { pts: vec![(MARGIN, H - 40.0), (W - MARGIN, H - 40.0)], closed: false, fill: None, stroke: Some((LIGHT, 0.6, false)) });
            page.push(Op::Text { x: MARGIN, y: H - 28.0, size: 8.0, text: lw, colour: GREY });
            page.push(Op::Text { x: W - MARGIN - rw, y: H - 28.0, size: 8.0, text: self.m.clean(&right), colour: GREY });
        }
    }
}

/// Lay out the whole report for the room on screen and its results.
pub fn layout(app: &RGLightApp, project_name: &str, date: &str) -> Report {
    let mut b = Builder::new(project_name);
    b.add_room(app, None);
    b.finish(app, project_name, date)
}

/// Write the report for the room on screen as PDF bytes.
pub fn build(app: &RGLightApp, project_name: &str, date: &str) -> Result<Vec<u8>, String> {
    to_pdf(&layout(app, project_name, date), project_name)
}

/// Write a laid-out report as PDF bytes.
pub fn to_pdf_bytes(r: &Report, project_name: &str) -> Result<Vec<u8>, String> {
    to_pdf(r, project_name)
}

/// What the cover says about one room.
struct RoomPart {
    name: Option<String>,
    rows: Vec<(&'static str, String)>,
    area: f64,
    luminaires: usize,
    watts: Option<f64>,
    avg: Option<(f64, f64)>,
    /// EN 12464-1 requirements met and checked.
    checks: Option<(usize, usize)>,
}

/// Builds a report room by room: each room's pages are added with its results on
/// screen, then `finish` puts the cover first and adds the data sheets and notes.
pub struct Builder {
    r: Report,
    parts: Vec<RoomPart>,
    used: Vec<usize>,
    reflected: (bool, bool),
    daylight: bool,
    sun: bool,
    /// Some room is joined to another by a door or internal opening.
    doors: bool,
    /// Some room is an outdoor site.
    outdoor: bool,
}

impl Builder {
    pub fn new(project_name: &str) -> Self {
        Self {
            r: Report::new(project_name),
            parts: Vec::new(),
            used: Vec::new(),
            reflected: (false, false),
            daylight: false,
            sun: false,
            doors: false,
            outdoor: false,
        }
    }

    /// Add the pages of the room the app is showing; `name` labels them when the
    /// project has several rooms.
    pub fn add_room(&mut self, app: &RGLightApp, name: Option<&str>) {
        let r = &mut self.r;
        r.room = name.map(str::to_string);
        project_data(r, app);
        if app.result.is_some() {
            plan_page(r, app, Layer::Electric);
            if app.room.outdoor {
                site_results(r, app);
            } else {
                results(r, app);
            }
        }
        if app.daylight.is_some() {
            plan_page(r, app, Layer::DaylightFactor);
            daylight_results(r, app);
        }
        if app.sun.is_some() {
            plan_page(r, app, Layer::Sunlight);
            sun_results(r, app);
        }
        if app.sun_hours.is_some() {
            plan_page(r, app, Layer::SunHours);
            sun_hours_results(r, app);
        }
        if app.year_current() {
            if app.year.as_ref().is_some_and(|y| y.autonomy_grid.is_some()) {
                plan_page(r, app, Layer::Autonomy);
            }
            plan_page(r, app, Layer::SunYear);
            year_results(r, app);
        }
        if app.emergency.is_some() {
            plan_page(r, app, Layer::Emergency);
            emergency_results(r, app);
        }
        r.room = None;
        self.used.extend(app.groups.iter().filter(|g| g.enabled).filter_map(|g| g.luminaire));
        if app.room.outdoor {
            // Direct light only: the site notes say so.
        } else if app.room.interreflections {
            self.reflected.0 = true;
        } else {
            self.reflected.1 = true;
        }
        self.daylight |= app.daylight.is_some();
        self.sun |= app.sun.is_some();
        self.doors |= app.joined_doors > 0;
        self.outdoor |= app.room.outdoor;
        self.parts.push(room_part(app, name));
    }

    /// The cover first, then the luminaire data sheets and the calculation notes.
    pub fn finish(mut self, app: &RGLightApp, project_name: &str, date: &str) -> Report {
        let mut front = Report::new(project_name);
        cover(&mut front, app, &self.parts, project_name, date);
        self.r.pages.splice(0..0, front.pages);
        self.used.sort_unstable();
        self.used.dedup();
        datasheets(&mut self.r, app, &self.used);
        notes(&mut self.r, self.reflected, self.daylight, self.sun, self.doors);
        if self.outdoor {
            site_notes(&mut self.r);
        }
        self.r.footers();
        self.r
    }
}

fn room_part(app: &RGLightApp, name: Option<&str>) -> RoomPart {
    let lum_count = app.luminaires.len();
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    let high = if app.room.slope.is_flat(app.room.height) { String::new() } else { format!(" to {:.2} m", app.room.slope.high) };
    if app.room.outdoor {
        rows.push(("Site", format!("{:.1} m², outdoors", app.floor_area)));
    } else {
        rows.push(("Room", format!("{:.1} m² floor, {:.2} m{high} high", app.floor_area, app.room.height)));
    }
    rows.push(("Luminaires", format!("{lum_count} in {} group(s)", app.groups.iter().filter(|g| g.enabled).count())));
    if let Some(res) = &app.result {
        let what = if app.room.outdoor { "Ground Ē" } else { "Workplane Ē" };
        rows.push((what, format!("{:.1} lx (U₀ {:.2}, Emin {:.1} lx)", res.stats.avg, res.stats.u0, res.stats.min)));
    }
    if let Some(s) = &app.site {
        let [before, after] = crate::site::checks(&app.room.site, s);
        let word = |c: &crate::site::Check| if c.met() { "met" } else { "NOT met" };
        rows.push((
            "Obtrusive light",
            format!(
                "{}: {:.2} lx before curfew ({}), {:.2} lx after ({})",
                calc::site::ZONES[app.room.site.zone.min(3)].0,
                before.value,
                word(&before),
                after.value,
                word(&after)
            ),
        ));
    }
    let w = watts(app);
    if let Some(w) = w {
        rows.push(("Power", format!("{w:.0} W, {:.2} W/m²", w / app.floor_area.max(1e-9))));
    }
    if let Some(u) = app.more.as_ref().and_then(|m| m.worst_ugr.as_ref()).and_then(|u| u.ugr.value()) {
        rows.push(("Highest UGR", format!("{u:.1}")));
    }
    if let Some(d) = &app.daylight {
        rows.push(("Daylight factor", format!("average {:.2} %, {:.2} % over half the area", d.grid.stats.avg, d.over_half)));
    }
    if let Some(s) = &app.sun {
        let i = &app.room.sun;
        rows.push(("Sunlight", format!("{} {}: average {:.0} lx, {:.0} % in direct sun", i.date_text(), crate::sunlight::clock(i.hour), s.grid.stats.avg, s.sunlit * 100.0)));
    }
    if let Some(h) = &app.sun_hours {
        let best = h.best_window().map_or(String::new(), |b| format!(", best window {b:.1} h"));
        rows.push(("Hours of sun", format!("{}: workplane average {:.1} h{best}", app.room.sun.date_text(), h.grid.stats.avg)));
    }
    if let Some(y) = app.year.as_ref().filter(|_| app.year_current()) {
        let mut text = format!("workplane average {:.0} h of sun a year", y.sun_grid.stats.avg);
        if let (Some(sda), Some(ase), Some(w)) = (y.sda, y.ase, &y.weather) {
            let level = crate::year::en17037_level(w).unwrap_or("not met");
            text = format!("sDA {:.0} %, ASE {:.0} %, EN 17037 hourly method {level}; {text}", sda * 100.0, ase * 100.0);
        }
        rows.push(("Over a year", text));
    }
    let checks = (app.result.is_some() && !app.room.outdoor).then(|| {
        let checks = standards::check(&crate::results::requirement(app), &crate::results::achieved(app));
        let met = checks.iter().filter(|c| c.outcome == Outcome::Pass).count();
        let made = checks.iter().filter(|c| c.outcome != Outcome::Unknown).count();
        (met, made)
    });
    RoomPart {
        name: name.map(str::to_string),
        rows,
        area: app.floor_area,
        luminaires: lum_count,
        watts: w,
        avg: app.result.as_ref().map(|res| (res.stats.avg, res.stats.u0)),
        checks,
    }
}

fn to_pdf(r: &Report, title: &str) -> Result<Vec<u8>, String> {
    use krilla::color::rgb;
    use krilla::geom::{PathBuilder, Point};
    use krilla::page::PageSettings;
    use krilla::paint::{Fill, Stroke, StrokeDash};
    use krilla::text::{Font, TextDirection};
    let font = Font::new(krilla::Data::from(epaint_default_fonts::UBUNTU_LIGHT), 0).ok_or("could not load the report font")?;
    let mut doc = krilla::Document::new();
    doc.set_metadata(
        krilla::metadata::Metadata::new()
            .title(title.to_string())
            .creator(format!("RGLight {}", env!("CARGO_PKG_VERSION"))),
    );
    let paint = |c: Rgb| -> krilla::paint::Paint { rgb::Color::new(c.0, c.1, c.2).into() };
    for ops in &r.pages {
        let mut page = doc.start_page_with(PageSettings::from_wh(W, H).ok_or("bad page size")?);
        let mut s = page.surface();
        for op in ops {
            match op {
                Op::Text { x, y, size, text, colour } => {
                    s.set_stroke(None);
                    s.set_fill(Some(Fill { paint: paint(*colour), ..Fill::default() }));
                    s.draw_text(Point::from_xy(*x, *y), font.clone(), *size, text, false, TextDirection::Auto);
                }
                Op::Path { pts, closed, fill, stroke } => {
                    let mut pb = PathBuilder::new();
                    pb.move_to(pts[0].0, pts[0].1);
                    for p in &pts[1..] {
                        pb.line_to(p.0, p.1);
                    }
                    if *closed {
                        pb.close();
                    }
                    let Some(path) = pb.finish() else { continue };
                    s.set_fill(fill.map(|c| Fill { paint: paint(c), ..Fill::default() }));
                    s.set_stroke(stroke.map(|(c, w, dashed)| Stroke {
                        paint: paint(c),
                        width: w,
                        dash: dashed.then(|| StrokeDash { array: vec![3.0, 2.0], offset: 0.0 }),
                        ..Stroke::default()
                    }));
                    s.draw_path(&path);
                }
            }
        }
        s.finish();
        page.finish();
    }
    doc.finish().map_err(|e| format!("could not write the PDF: {e:?}"))
}

// ---------------------------------------------------------------- sections

fn cover(r: &mut Report, app: &RGLightApp, parts: &[RoomPart], name: &str, date: &str) {
    r.page();
    r.rect(0.0, 0.0, W, 8.0, Some(ACCENT), None);
    r.text(MARGIN, 150.0, 12.0, "LIGHTING DESIGN REPORT", ACCENT);
    r.text(MARGIN, 185.0, 26.0, name, BLACK);
    let what = if parts.len() > 1 { format!("{} rooms", parts.len()) } else { standards::task_label(&app.room.task) };
    r.text(MARGIN, 210.0, 11.0, &format!("{what} · {date}"), GREY);
    r.y = 250.0;
    if parts.len() > 1 {
        rooms_summary(r, parts);
    } else if let Some(part) = parts.first() {
        room_summary(r, part);
    }
    r.para(
        "Calculated with RGLight, free and open-source lighting design software. Results are maintained \
         values (including the maintenance factor) unless stated otherwise.",
        8.5,
        GREY,
    );
}

/// The cover of a project with several rooms: a table of rooms and the totals.
fn rooms_summary(r: &mut Report, parts: &[RoomPart]) {
    r.subheading("Rooms");
    let rows: Vec<Vec<Cell>> = parts
        .iter()
        .map(|p| {
            let verdict = match p.checks {
                Some((met, made)) if met == made => (format!("met ({met}/{made})"), Some(PASS)),
                Some((met, made)) => (format!("NOT met ({met}/{made})"), Some(FAIL)),
                None => ("–".into(), None),
            };
            vec![
                cell(p.name.clone().unwrap_or_default()),
                cell(format!("{:.1}", p.area)),
                cell(p.luminaires.to_string()),
                cell(p.avg.map_or("–".into(), |(e, _)| format!("{e:.0}"))),
                cell(p.avg.map_or("–".into(), |(_, u)| format!("{u:.2}"))),
                cell(p.watts.map_or("–".into(), |w| format!("{:.2}", w / p.area.max(1e-9)))),
                verdict,
            ]
        })
        .collect();
    r.table(
        &[
            col("Room", 130.0, Align::Left),
            col("Area m²", 55.0, Align::Right),
            col("Luminaires", 60.0, Align::Right),
            col("Ē lx", 45.0, Align::Right),
            col("U₀", 40.0, Align::Right),
            col("W/m²", 45.0, Align::Right),
            col("EN 12464-1", 120.0, Align::Left),
        ],
        &rows,
    );
    let area: f64 = parts.iter().map(|p| p.area).sum();
    let count: usize = parts.iter().map(|p| p.luminaires).sum();
    let mut totals: Vec<(&str, String)> = vec![("Total floor area", format!("{area:.1} m²")), ("Total luminaires", count.to_string())];
    let w: f64 = parts.iter().filter_map(|p| p.watts).sum();
    if w > 0.0 {
        totals.push(("Total power", format!("{w:.0} W, {:.2} W/m²", w / area.max(1e-9))));
    }
    r.y += 6.0;
    r.pairs(&totals);
    let checked: Vec<_> = parts.iter().filter_map(|p| p.checks).collect();
    if !checked.is_empty() {
        let ok = checked.iter().filter(|(met, made)| met == made).count();
        let all = ok == checked.len();
        let colour = if all { PASS } else { FAIL };
        r.y += 6.0;
        r.rect(MARGIN, r.y, W - 2.0 * MARGIN, 40.0, None, Some((colour, 1.2, false)));
        let verdict = if all { "All EN 12464-1 checks met in every room".to_string() } else { "Not all EN 12464-1 checks are met".to_string() };
        r.text(MARGIN + 12.0, r.y + 17.0, 12.0, &verdict, colour);
        r.text(MARGIN + 12.0, r.y + 32.0, 9.0, &format!("{ok} of {} rooms meet every requirement · details on each room's results page", checked.len()), GREY);
        r.y += 52.0;
    }
}

/// The cover of a one-room project: its key results and the EN 12464-1 verdict.
fn room_summary(r: &mut Report, part: &RoomPart) {
    let rows = &part.rows;
    r.subheading("Summary");
    r.pairs(rows);
    if let Some((met, made)) = part.checks {
        let ok = met == made;
        let colour = if ok { PASS } else { FAIL };
        r.y += 6.0;
        r.rect(MARGIN, r.y, W - 2.0 * MARGIN, 40.0, None, Some((colour, 1.2, false)));
        let verdict = if ok { "All EN 12464-1 checks met" } else { "Not all EN 12464-1 checks are met" };
        r.text(MARGIN + 12.0, r.y + 17.0, 12.0, verdict, colour);
        r.text(MARGIN + 12.0, r.y + 32.0, 9.0, &format!("{met} of {made} requirements met · details on the results page"), GREY);
        r.y += 52.0;
    }
}

fn project_data(r: &mut Report, app: &RGLightApp) {
    r.page();
    r.heading("Project data");
    let room = &app.room;
    let (lo, hi) = bounds(&app.outline);
    let shape = match room.shape {
        crate::room::RoomShape::Rectangle => "Rectangular",
        crate::room::RoomShape::LShape => "L-shaped",
        crate::room::RoomShape::Custom => "Custom outline",
    };
    if room.outdoor {
        r.subheading("Site");
        r.pairs(&[
            ("Shape", format!("{shape}, {:.2} × {:.2} m overall", hi.x - lo.x, hi.y - lo.y)),
            ("Area", format!("{:.1} m²", app.floor_area)),
            ("Calculation height", format!("{:.2} m, {:.2} m border", room.workplane, room.margin)),
            ("Maintenance factor", format!("{:.2}", room.maintenance_factor)),
            ("Light", "direct light only (no reflections outdoors)".into()),
            ("Environmental zone", crate::site::zone_name(room.site.zone)),
        ]);
    } else {
        r.subheading("Room");
        r.pairs(&[
            ("Shape", format!("{shape}, {:.2} × {:.2} m overall", hi.x - lo.x, hi.y - lo.y)),
            ("Floor area", format!("{:.1} m²", app.floor_area)),
            ("Ceiling", ceiling_text(room)),
            ("Workplane height", format!("{:.2} m, {:.2} m border", room.workplane, room.margin)),
            ("Reflectances", format!(
                "ceiling {:.0} %, walls {:.0} %, floor {:.0} %",
                room.ceiling_reflectance * 100.0,
                room.wall_reflectance * 100.0,
                room.floor_reflectance * 100.0
            )),
            ("Maintenance factor", format!("{:.2}", room.maintenance_factor)),
            ("Reflected light", if room.interreflections { "included (radiosity)".into() } else { "not included (direct light only)".into() }),
            ("Room type / task", standards::task_label(&room.task)),
            ("Furniture", format!("{} item(s)", room.furniture.len())),
        ]);
    }

    if !room.openings.is_empty() && !room.outdoor {
        r.subheading("Windows and rooflights");
        let rows: Vec<Vec<Cell>> = room
            .openings
            .iter()
            .enumerate()
            .map(|(k, o)| {
                let (place, size) = match o.kind {
                    OpeningKind::Window => (
                        format!("wall {}, {:.2} m from its start", o.wall + 1, o.offset),
                        format!("{:.2} × {:.2} m, sill {:.2} m", o.width, o.height, o.sill),
                    ),
                    OpeningKind::Rooflight => (
                        format!("ceiling at ({:.2}, {:.2})", o.x, o.y),
                        format!("{:.2} × {:.2} m", o.length, o.depth),
                    ),
                };
                let reveal = if o.reveal > 0.0 { format!("{:.2} m", o.reveal) } else { "none".into() };
                let glazing = if o.glazed {
                    format!("τv {:.0} % × frame {:.0} % × dirt {:.0} %", o.transmittance * 100.0, o.frame_factor * 100.0, o.dirt_factor * 100.0)
                } else {
                    "unglazed".into()
                };
                vec![cell(format!("{} {}", o.name, k + 1)), cell(place), cell(size), cell(reveal), cell(glazing), cell(o.shading_text())]
            })
            .collect();
        r.table(
            &[
                col("Opening", 60.0, Align::Left),
                col("Where", 95.0, Align::Left),
                col("Size", 95.0, Align::Left),
                col("Reveal", 40.0, Align::Left),
                col("Glazing", 115.0, Align::Left),
                col("Shading", 90.0, Align::Left),
            ],
            &rows,
        );
    }

    if !room.obstructions.is_empty() && !room.outdoor {
        r.subheading("Outside obstructions");
        let rows: Vec<Vec<Cell>> = room
            .obstructions
            .iter()
            .enumerate()
            .map(|(k, o)| {
                vec![
                    cell(format!("{} {}", o.name, k + 1)),
                    cell(format!("({:.1}, {:.1}) m, {:.0}°", o.x, o.y, o.rotation_deg)),
                    cell(format!("{:.1} × {:.1} m, {:.1} m high", o.length, o.depth, o.height)),
                    cell(format!("{:.0} %", o.reflectance * 100.0)),
                ]
            })
            .collect();
        r.table(
            &[
                col("Obstruction", 90.0, Align::Left),
                col("Centre, rotation", 140.0, Align::Left),
                col("Size", 175.0, Align::Left),
                col("Reflectance", 90.0, Align::Right),
            ],
            &rows,
        );
    }

    r.subheading("Luminaire schedule");
    let mut rows = Vec::new();
    let mut total_w = 0.0;
    for (gi, g) in app.groups.iter().enumerate() {
        let count = app.luminaire_source.iter().filter(|(s, _)| *s == gi).count();
        let ph = g.luminaire.and_then(|i| app.library.get(i)).map(|e| &e.photometry);
        let name = ph.map_or("— none —".into(), |p| p.display_name());
        let flux = ph.map(|p| p.integrated_flux() * g.dimming);
        let power = ph.and_then(|p| p.input_watts).map(|w| w * g.dimming);
        total_w += power.unwrap_or(0.0) * count as f64;
        let kind = match g.arrangement {
            Arrangement::Array => format!("{} × {} array", g.rows, g.cols),
            Arrangement::Individual => "placed".into(),
        };
        let state = if g.enabled { String::new() } else { " (off)".into() };
        rows.push(vec![
            cell(format!("{}{state}", g.name)),
            cell(name),
            cell(kind),
            cell(count.to_string()),
            cell(flux.map_or("–".into(), |f| format!("{f:.0}"))),
            cell(power.map_or("–".into(), |w| format!("{w:.1}"))),
            cell(if g.on_ceiling && !app.room.outdoor { "ceiling".into() } else { format!("{:.2}", g.mounting_height) }),
        ]);
    }
    r.table(
        &[
            col("Group", 85.0, Align::Left),
            col("Luminaire", 130.0, Align::Left),
            col("Layout", 70.0, Align::Left),
            col("Qty", 35.0, Align::Right),
            col("lm each", 55.0, Align::Right),
            col("W each", 55.0, Align::Right),
            col("Height m", 65.0, Align::Right),
        ],
        &rows,
    );
    let aimed: Vec<String> = app
        .groups
        .iter()
        .filter(|g| g.aim)
        .map(|g| format!("{} aimed at ({:.1}, {:.1}, {:.1}) m", g.name, g.aim_point[0], g.aim_point[1], g.aim_point[2]))
        .collect();
    if !aimed.is_empty() {
        r.para(&format!("{}.", aimed.join("; ")), 9.0, BLACK);
    }
    if total_w > 0.0 {
        r.para(
            &format!(
                "Total installed power {total_w:.0} W over {:.1} m² = {:.2} W/m². Flux and power include dimming.",
                app.floor_area,
                total_w / app.floor_area.max(1e-9)
            ),
            9.0,
            BLACK,
        );
    }
}

/// The plan with false colours: maintained illuminance, daylight factor or sunlight.
fn plan_page(r: &mut Report, app: &RGLightApp, layer: Layer) {
    r.page();
    let daylight = layer != Layer::Electric;
    r.heading(match layer {
        Layer::Electric => "Plan: illuminance on the workplane",
        Layer::DaylightFactor => "Plan: daylight factor on the workplane",
        Layer::Sunlight => "Plan: sunlight on the workplane",
        Layer::SunHours => "Plan: hours of direct sun on the workplane",
        Layer::Autonomy => "Plan: daylight autonomy on the workplane",
        Layer::SunYear => "Plan: hours of direct sun over a year",
        Layer::Emergency => "Plan: emergency lighting on the floor",
    });
    let shown = app.layer_grid(layer);
    let (unit, decimals) = (layer.unit(), layer.decimals_up_to(shown.map_or(0.0, |r| r.stats.max)));
    if app.outline.len() < 3 {
        r.para("No room outline.", 9.0, GREY);
        return;
    }
    let (min, max) = bounds(&app.outline);
    let span = max - min;
    let (box_x, box_y, box_w, box_h) = (MARGIN + 20.0, r.y + 10.0, W - 2.0 * MARGIN - 90.0, 430.0);
    let s = ((box_w as f64 / span.x).min(box_h as f64 / span.y)) as f32;
    let (pw, ph) = (span.x as f32 * s, span.y as f32 * s);
    let ox = box_x + (box_w - pw) / 2.0;
    let oy = box_y + (box_h - ph) / 2.0;
    let to = |p: DVec2| (ox + (p.x - min.x) as f32 * s, oy + ph - (p.y - min.y) as f32 * s);
    let poly = |pts: &[DVec2]| pts.iter().map(|&p| to(p)).collect::<Vec<_>>();

    r.path(poly(&app.outline), true, Some(Rgb(250, 250, 250)), None);
    let max_lux = shown.map_or(1.0, |res| res.stats.max.max(1e-9));
    if let Some(res) = shown {
        let g = app.layer_calc_grid(layer);
        let (du, dv) = (g.u / g.nu as f64, g.v / g.nv as f64);
        let cell_pt = (du.length() as f32 * s).min(dv.length() as f32 * s);
        for j in 0..res.nv {
            for i in 0..res.nu {
                let lux = res.at(i, j);
                let Some(fc) = lux.is_finite().then(|| app.display.cell_fill(lux, max_lux)).flatten() else { continue };
                let c = g.origin + du * i as f64 + dv * j as f64;
                let corners = [c, c + du, c + du + dv, c + dv].map(|p| p.truncate());
                r.path(poly(&corners), true, Some(Rgb(fc.r(), fc.g(), fc.b())), None);
            }
        }
        let at = |x: f64, y: f64| to((g.origin + du * (x + 0.5) + dv * (y + 0.5)).truncate());
        grid_overlay(r, &app.display, res, max_lux, decimals, &at, (cell_pt * 0.3).clamp(5.0, 7.0));
    }
    // The CAD floor plan over the colours, cut to the plan box.
    if let Some(u) = app.room.underlay.as_ref().filter(|u| u.show) {
        let world = |x: f32, y: f32| DVec2::new(min.x + ((x - ox) / s) as f64, min.y + ((oy + ph - y) / s) as f64);
        let view = (world(box_x, box_y + box_h), world(box_x + box_w, box_y));
        let clip = (box_x, box_y, box_x + box_w, box_y + box_h);
        for (closed, pts) in u.paths_in(view) {
            let mut page: Vec<(f32, f32)> = pts.iter().map(|&p| to(p)).collect();
            if closed && let Some(&first) = page.first() {
                page.push(first);
            }
            for piece in clip_polyline(&page, clip) {
                r.path(piece, false, None, Some((UNDERLAY, 0.4, false)));
            }
        }
    }
    for f in &app.room.furniture {
        r.path(poly(&f.to_calc().footprint()), true, Some(Rgb(150, 140, 130)), Some((Rgb(60, 60, 60), 0.6, false)));
    }
    let areas = app.more.as_ref().filter(|m| m.areas.len() == app.room.areas.len()).map(|m| &m.areas);
    for (k, a) in app.room.areas.iter().enumerate() {
        let colour = if a.kind == AreaKind::Task { Rgb(225, 110, 15) } else { Rgb(140, 60, 200) };
        let c = a.corners(0.0);
        if a.plane == Plane::Vertical {
            r.path(vec![to(c[0]), to(c[1])], false, None, Some((colour, 1.5, false)));
        } else {
            r.path(poly(&c), true, None, Some((colour, 1.0, true)));
        }
        let top_left = c.iter().map(|&p| to(p)).fold((f32::MAX, f32::MAX), |m, p| (m.0.min(p.0), m.1.min(p.1)));
        let label = match areas.and_then(|v| v.get(k)).filter(|_| !daylight) {
            Some(ar) => format!("{} · {:.0} lx", a.name, ar.result.stats.avg),
            None => a.name.clone(),
        };
        let lw = r.m.width(&r.m.clean(&label), 7.0);
        r.rect(top_left.0, top_left.1 - 10.0, lw + 4.0, 9.0, Some(Rgb(255, 255, 255)), Some((colour, 0.5, false)));
        r.text(top_left.0 + 2.0, top_left.1 - 3.0, 7.0, &label, BLACK);
    }
    r.path(poly(&app.outline), true, None, Some((BLACK, 1.4, false)));
    let glass = Rgb(90, 160, 225);
    for o in &app.room.openings {
        if let Some((a, b)) = o.wall_segment(&app.outline) {
            r.path(vec![to(a), to(b)], false, None, Some((Rgb(255, 255, 255), 4.0, false)));
            r.path(vec![to(a), to(b)], false, None, Some((glass, 2.2, false)));
        } else if let Some(c) = o.to_calc().roof_corners() {
            r.path(poly(&c), true, None, Some((glass, 1.0, true)));
            r.path(vec![to(c[0]), to(c[2])], false, None, Some((glass, 0.5, false)));
            r.path(vec![to(c[1]), to(c[3])], false, None, Some((glass, 0.5, false)));
        }
    }
    let emergency_lit: Vec<calc::LuminaireInstance> = match &app.emergency {
        Some(e) if layer == Layer::Emergency => e.luminaires.clone(),
        _ => Vec::new(),
    };
    let symbols: &[calc::LuminaireInstance] = if layer == Layer::Emergency { &emergency_lit } else if daylight { &[] } else { &app.luminaires };
    if layer == Layer::Emergency {
        let green = Rgb(40, 160, 80);
        for route in &app.room.emergency.routes {
            let line: Vec<(f32, f32)> = route.line().iter().map(|&p| to(p)).collect();
            if line.len() >= 2 {
                r.path(line.clone(), false, None, Some((green, 1.6, false)));
                r.text(line[0].0 + 3.0, line[0].1 - 3.0, 7.0, &route.name, green);
            }
        }
        for sp in &app.room.emergency.points {
            if let Some((p, n)) = sp.place(&app.outline) {
                let c = to(p.truncate() + n.truncate() * (4.0 / s as f64));
                r.rect(c.0 - 3.0, c.1 - 3.0, 6.0, 6.0, Some(green), None);
            }
        }
        for (k, sign) in app.room.emergency.signs.iter().enumerate() {
            if let Some((v, n)) = sign.place(&app.outline) {
                let c = to(v.position.truncate());
                let w = if v.both_sides { 2.0 } else { 7.0 };
                let h = if v.both_sides { 7.0 } else { 2.0 };
                let (w, h) = if n.x.abs() > n.y.abs() { (h, w) } else { (w, h) };
                r.rect(c.0 - w / 2.0, c.1 - h / 2.0, w, h, Some(green), None);
                let t = to(v.position.truncate() + n.truncate() * (9.0 / s as f64));
                r.text(t.0 - 4.0, t.1 + 2.5, 6.5, &format!("S{}", k + 1), green);
            }
        }
    }
    for l in symbols {
        match crate::plan::symbol_outline(l, 2.5 / s as f64) {
            Some(o) if (o.iter().map(|p| (*p - l.position.truncate()).length()).fold(0.0, f64::max) as f32 * s) > 3.0 => {
                r.path(poly(&o), true, Some(Rgb(255, 255, 255)), Some((BLACK, 0.6, false)));
            }
            _ => {
                let c = l.position.truncate();
                let ring: Vec<DVec2> = (0..16).map(|k| c + DVec2::from_angle(k as f64 * std::f64::consts::TAU / 16.0) * (3.0 / s as f64)).collect();
                r.path(poly(&ring), true, Some(Rgb(255, 255, 255)), Some((BLACK, 0.6, false)));
            }
        }
    }
    // Overall dimensions, on white so floor-plan lines behind them do not cross the text.
    for (x, y, t) in [
        (ox + pw / 2.0 - 15.0, oy + ph + 18.0, format!("{:.2} m", span.x)),
        (ox - 42.0, oy + ph / 2.0, format!("{:.2} m", span.y)),
    ] {
        let w = r.m.width(&t, 8.0);
        r.path(vec![(x - 2.0, y - 8.0), (x + w + 2.0, y - 8.0), (x + w + 2.0, y + 2.5), (x - 2.0, y + 2.5)], true, Some(Rgb(255, 255, 255)), None);
        r.text(x, y, 8.0, &t, GREY);
    }
    // Legend.
    if shown.is_some() && app.display.colours {
        let (lx, ly, lh) = (W - MARGIN - 40.0, box_y, box_h);
        let steps = 40;
        for k in 0..steps {
            let t0 = k as f32 / steps as f32;
            let fc = crate::plan::false_colour(t0 as f64 + 0.5 / steps as f64);
            let y1 = ly + lh * (1.0 - t0);
            let y0 = ly + lh * (1.0 - t0 - 1.0 / steps as f32);
            r.rect(lx, y0, 10.0, y1 - y0 + 0.3, Some(Rgb(fc.r(), fc.g(), fc.b())), None);
        }
        for k in 0..=4 {
            let t = k as f32 / 4.0;
            r.text(lx + 14.0, ly + lh * (1.0 - t) + 3.0, 7.0, &format!("{:.decimals$}", max_lux * t as f64), GREY);
        }
        r.text(lx, ly - 6.0, 7.5, unit, GREY);
    }
    r.y = box_y + box_h + 30.0;
    if let Some(k) = crate::display::key(&app.display, unit).filter(|_| shown.is_some()) {
        r.y -= 8.0;
        r.para(&k, 7.5, GREY);
        r.y += 4.0;
    }
    // The highlights, as coloured squares with what each picks out.
    let swatches = crate::display::swatches(&app.display, unit);
    if shown.is_some() && !swatches.is_empty() {
        let mut x = MARGIN;
        for (c, what) in swatches {
            let w = r.m.width(&r.m.clean(&what), 7.5);
            if x + w + 14.0 > W - MARGIN {
                x = MARGIN;
                r.y += 11.0;
            }
            r.rect(x, r.y - 6.5, 7.0, 7.0, Some(Rgb(c.r(), c.g(), c.b())), None);
            r.text(x + 10.0, r.y, 7.5, &what, GREY);
            x += w + 22.0;
        }
        r.y += 10.0;
    }
    if let Some(res) = app.result.as_ref().filter(|_| !daylight) {
        let st = &res.stats;
        r.table(
            &[col("Workplane", 135.0, Align::Left), col("Ē lx", 65.0, Align::Right), col("Emin lx", 65.0, Align::Right), col("Emax lx", 65.0, Align::Right), col("U₀", 55.0, Align::Right), col("Emin/Emax", 70.0, Align::Right), col("Points", 40.0, Align::Right)],
            &[vec![
                cell(format!("{:.2} m, {:.2} m border", app.room.workplane, app.room.margin)),
                cell(format!("{:.0}", st.avg)),
                cell(format!("{:.0}", st.min)),
                cell(format!("{:.0}", st.max)),
                cell(format!("{:.2}", st.u0)),
                cell(format!("{:.2}", st.ud)),
                cell(st.count.to_string()),
            ]],
        );
    }
}

/// Iso-lines, values and the lowest/highest marks over a grid on the page, as on the
/// plan. `at(x, y)` takes grid point coordinates to the page.
fn grid_overlay(
    r: &mut Report,
    d: &crate::display::Display,
    res: &calc::GridResult,
    max: f64,
    decimals: usize,
    at: &dyn Fn(f64, f64) -> (f32, f32),
    size: f32,
) {
    use crate::display::{contours, label, min_max_points, MAX_COLOUR, MIN_COLOUR};
    let rgb = |c: eframe::egui::Color32| Rgb(c.r(), c.g(), c.b());
    let white = Rgb(255, 255, 255);
    // Boxes already used, as (left, top, right, bottom).
    let mut placed: Vec<(f32, f32, f32, f32)> = Vec::new();
    let free = |placed: &[(f32, f32, f32, f32)], b: (f32, f32, f32, f32)| {
        placed.iter().all(|p| b.2 < p.0 || b.0 > p.2 || b.3 < p.1 || b.1 > p.3)
    };
    let marks = if d.min_max { min_max_points(res) } else { None };
    if let Some((lo, hi)) = marks {
        for ((i, j), colour) in [(lo, MIN_COLOUR), (hi, MAX_COLOUR)] {
            let (x, y) = at(i as f64, j as f64);
            let t = format!("{:.decimals$}", res.at(i, j));
            let w = r.m.width(&t, size + 0.5);
            let b = (x - w / 2.0 - 2.0, y - size * 0.75, x + w / 2.0 + 2.0, y + size * 0.6);
            r.rect(b.0, b.1, b.2 - b.0, b.3 - b.1, Some(white), Some((rgb(colour), 1.2, false)));
            r.text(x - w / 2.0, y + size * 0.35, size + 0.5, &t, BLACK);
            placed.push((b.0 - 1.0, b.1 - 1.0, b.2 + 1.0, b.3 + 1.0));
        }
    }
    if d.lines {
        for level in d.levels(res.stats.min, res.stats.max) {
            let colour = if d.colours || d.black_lines { BLACK } else { rgb(crate::plan::false_colour((level / max.max(1e-9)).min(1.0))) };
            for line in contours(res, level) {
                let pts: Vec<(f32, f32)> = line.iter().map(|&(x, y)| at(x, y)).collect();
                if pts.len() < 2 {
                    continue;
                }
                let lengths: Vec<f32> = pts.windows(2).map(|w| ((w[1].0 - w[0].0).powi(2) + (w[1].1 - w[0].1).powi(2)).sqrt()).collect();
                let total: f32 = lengths.iter().sum();
                r.path(pts.clone(), false, None, Some((colour, if d.colours { 0.6 } else { 0.9 }, false)));
                if total < 50.0 {
                    continue;
                }
                let (mut left, mut spot) = (total / 2.0, pts[0]);
                for (k, l) in lengths.iter().enumerate() {
                    if left <= *l {
                        let t = left / l.max(1e-6);
                        spot = (pts[k].0 + (pts[k + 1].0 - pts[k].0) * t, pts[k].1 + (pts[k + 1].1 - pts[k].1) * t);
                        break;
                    }
                    left -= l;
                }
                let t = label(level);
                let w = r.m.width(&t, size);
                let b = (spot.0 - w / 2.0 - 1.5, spot.1 - size * 0.7, spot.0 + w / 2.0 + 1.5, spot.1 + size * 0.5);
                if !free(&placed, b) {
                    continue;
                }
                r.rect(b.0, b.1, b.2 - b.0, b.3 - b.1, Some(white), None);
                r.text(spot.0 - w / 2.0, spot.1 + size * 0.35, size, &t, BLACK);
                placed.push((b.0 - 1.5, b.1 - 1.5, b.2 + 1.5, b.3 + 1.5));
            }
        }
    }
    if d.values {
        let o = at(0.0, 0.0);
        let dist = |p: (f32, f32)| ((p.0 - o.0).powi(2) + (p.1 - o.1).powi(2)).sqrt();
        let (du, dv) = (dist(at(1.0, 0.0)), dist(at(0.0, 1.0)));
        let w = r.m.width(&format!("{:.decimals$}", res.stats.max), size);
        let step = |d: f32| if d <= 0.0 { usize::MAX } else { ((w.max(size * 2.0) + 4.0) / d).ceil().max(1.0) as usize };
        let (su, sv) = (step(du), step(dv));
        if su < res.nu.max(2) * 4 && sv < res.nv.max(2) * 4 {
            let (off_u, off_v) = ((res.nu - 1) % su / 2, (res.nv - 1) % sv / 2);
            for j in (off_v..res.nv).step_by(sv) {
                for i in (off_u..res.nu).step_by(su) {
                    let v = res.at(i, j);
                    if !v.is_finite() || marks.is_some_and(|(lo, hi)| (i, j) == lo || (i, j) == hi) {
                        continue;
                    }
                    let (x, y) = at(i as f64, j as f64);
                    let t = format!("{v:.decimals$}");
                    let tw = r.m.width(&t, size);
                    let b = (x - tw / 2.0, y - size * 0.7, x + tw / 2.0, y + size * 0.4);
                    if !free(&placed, b) {
                        continue;
                    }
                    let colour = rgb(d.value_ink(v, max, eframe::egui::Color32::from_rgb(BLACK.0, BLACK.1, BLACK.2)));
                    r.text(x - tw / 2.0, y + size * 0.35, size, &t, colour);
                }
            }
        }
    }
}

/// Daylight factor statistics and the EN 17037 check, below the daylight plan.
fn daylight_results(r: &mut Report, app: &RGLightApp) {
    let Some(d) = &app.daylight else { return };
    let inputs = &app.room.daylight;
    let s = &d.grid.stats;
    r.table(
        &[
            col("Workplane", 120.0, Align::Left),
            col("Davg %", 55.0, Align::Right),
            col("Dmin %", 55.0, Align::Right),
            col("Dmax %", 55.0, Align::Right),
            col("over 50 %", 65.0, Align::Right),
            col("over 95 %", 65.0, Align::Right),
            col("U₀", 45.0, Align::Right),
        ],
        &[vec![
            cell(format!("{:.2} m, {:.2} m border", app.room.workplane, app.room.margin)),
            cell(format!("{:.2}", s.avg)),
            cell(format!("{:.2}", s.min)),
            cell(format!("{:.2}", s.max)),
            cell(format!("{:.2}", d.over_half)),
            cell(format!("{:.2}", d.over_95)),
            cell(format!("{:.2}", s.u0)),
        ]],
    );
    r.para(
        &format!(
            "{}, ground reflectance {:.0} %. Direct sunlight is not included. \"over 50 %\": the daylight factor reached or exceeded over half of the points.",
            inputs.sky_name(),
            inputs.ground_reflectance * 100.0
        ),
        8.5,
        GREY,
    );
    let windows = app.room.openings.iter().filter(|o| o.kind == OpeningKind::Window && o.lets_daylight_in()).count();
    let checks = en17037(inputs, d, windows == 0);
    r.ensure(90.0);
    r.subheading(&format!(
        "EN 17037 daylight provision, {} level (site median diffuse illuminance {:.0} lx)",
        inputs.level.name(),
        inputs.median_external_lx
    ));
    let rows: Vec<Vec<Cell>> = checks
        .iter()
        .map(|c| {
            vec![
                cell(c.name.clone()),
                cell(format!("{:.2} %", c.needed)),
                cell(format!("{:.2} %", c.reached)),
                if c.met() { ("met".into(), Some(PASS)) } else { ("NOT met".into(), Some(FAIL)) },
            ]
        })
        .collect();
    r.table(
        &[col("Requirement", 250.0, Align::Left), col("Required", 75.0, Align::Right), col("Achieved", 75.0, Align::Right), col("Result", 70.0, Align::Right)],
        &rows,
    );
}

/// Colour of CAD floor-plan lines in the report.
const UNDERLAY: Rgb = Rgb(95, 95, 95);

/// The parts of a polyline inside the rectangle (x0, y0, x1, y1), each as its own polyline.
fn clip_polyline(pts: &[(f32, f32)], (x0, y0, x1, y1): (f32, f32, f32, f32)) -> Vec<Vec<(f32, f32)>> {
    let mut out: Vec<Vec<(f32, f32)>> = Vec::new();
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        // Liang–Barsky: keep the part of a→b with every edge's inequality met.
        let (mut t0, mut t1) = (0.0f32, 1.0f32);
        let mut inside = true;
        for (p, q) in [(-dx, a.0 - x0), (dx, x1 - a.0), (-dy, a.1 - y0), (dy, y1 - a.1)] {
            if p == 0.0 {
                if q < 0.0 {
                    inside = false;
                }
            } else {
                let t = q / p;
                if p < 0.0 {
                    t0 = t0.max(t);
                } else {
                    t1 = t1.min(t);
                }
            }
        }
        if !inside || t0 > t1 {
            continue;
        }
        let (c, d) = ((a.0 + dx * t0, a.1 + dy * t0), (a.0 + dx * t1, a.1 + dy * t1));
        match out.last_mut() {
            // Join onto the previous piece when this segment carries on from it.
            Some(last) if t0 == 0.0 && last.last() == Some(&c) => last.push(d),
            _ => out.push(vec![c, d]),
        }
    }
    out
}

/// Sunlight statistics, below the sunlight plan.
fn sun_results(r: &mut Report, app: &RGLightApp) {
    let Some(s) = &app.sun else { return };
    let i = &app.room.sun;
    let st = &s.grid.stats;
    r.table(
        &[
            col("Workplane", 135.0, Align::Left),
            col("Ē lx", 65.0, Align::Right),
            col("Emin lx", 65.0, Align::Right),
            col("Emax lx", 65.0, Align::Right),
            col("Direct sun max lx", 90.0, Align::Right),
            col("In direct sun", 80.0, Align::Right),
        ],
        &[vec![
            cell(format!("{:.2} m, {:.2} m border", app.room.workplane, app.room.margin)),
            cell(format!("{:.0}", st.avg)),
            cell(format!("{:.0}", st.min)),
            cell(format!("{:.0}", st.max)),
            cell(format!("{:.0}", s.max_sun)),
            cell(format!("{:.0} %", s.sunlit * 100.0)),
        ]],
    );
    let p = &s.position;
    let (dn, dh) = (s.solution.moment.direct_normal, s.solution.moment.diffuse_horizontal);
    let sun_text = if p.altitude_deg > 0.0 {
        format!("the sun {:.1}° above the horizon at a bearing of {:.0}° from north", p.altitude_deg, p.azimuth_deg)
    } else {
        "the sun below the horizon".to_string()
    };
    r.para(
        &format!(
            "{}, {} at {} ({}): {sun_text}. {} sky: direct normal {:.0} lx, diffuse horizontal {:.0} lx. North is {:.0}° clockwise \
             from the top of the plan. Sky model: {}. Ground reflectance {:.0} %.{}",
            i.place_text(),
            i.date_text(),
            crate::sunlight::clock(i.hour),
            crate::sunlight::zone(i.utc_offset),
            capitalise(i.sky.name()),
            dn,
            dh,
            i.north_deg,
            i.sky_model.short_name(),
            app.room.daylight.ground_reflectance * 100.0,
            match i.blinds {
                crate::sunlight::BlindMode::Open => String::new(),
                mode => {
                    let names: Vec<String> = s.closed.iter().map(|&k| crate::sunlight::window_name(&app.room.openings, k)).collect();
                    let how = if mode == crate::sunlight::BlindMode::Automatic { " (IES LM-83 rule)" } else { "" };
                    format!(" Blinds closed{how}: {}.", if names.is_empty() { "none".to_string() } else { names.join(", ") })
                }
            }
        ),
        8.5,
        GREY,
    );
}

/// Hours of sun statistics and the EN 17037 exposure check, below the hours-of-sun plan.
fn year_results(r: &mut Report, app: &RGLightApp) {
    let Some(y) = &app.year else { return };
    r.heading("Sun and daylight over a year");
    let source = match &app.room.sun.weather {
        Some(w) => format!("Weather: {}.", crate::year::weather_text(w)),
        None => "No weather file: hours of sun follow the sun's path as if every day were clear.".to_string(),
    };
    r.para(&source, 9.0, BLACK);
    let st = &y.sun_grid.stats;
    let outdoor = if y.weather.is_some() { "Sunshine outdoors h" } else { "Sun up outdoors h" };
    r.table(
        &[col("Hours of direct sun", 150.0, Align::Left), col("Average h", 70.0, Align::Right), col("Minimum h", 70.0, Align::Right), col("Maximum h", 70.0, Align::Right), col(outdoor, 100.0, Align::Right)],
        &[vec![
            cell(format!("Workplane, {:.2} m", app.room.workplane)),
            cell(format!("{:.0}", st.avg)),
            cell(format!("{:.0}", st.min)),
            cell(format!("{:.0}", st.max)),
            cell(format!("{:.0} ({:.0} winter)", y.total, y.winter_total)),
        ]],
    );
    if !y.windows.is_empty() {
        let pct = |x: f64, t: f64| if t > 0.0 { format!("{:.0} %", x / t * 100.0) } else { "-".into() };
        let rows: Vec<Vec<_>> = y
            .windows
            .iter()
            .map(|&(k, h, w)| vec![cell(crate::sunlight::window_name(&app.room.openings, k)), cell(format!("{h:.0}")), cell(pct(h, y.total)), cell(format!("{w:.0}")), cell(pct(w, y.total))])
            .collect();
        r.table(
            &[col("Window (reference point)", 170.0, Align::Left), col("Year h", 60.0, Align::Right), col("of the year", 70.0, Align::Right), col("Winter h", 60.0, Align::Right), col("of the year", 70.0, Align::Right)],
            &rows,
        );
    }
    if let (Some(a), Some(sda), Some(ase), Some(w)) = (&y.autonomy_grid, y.sda, y.ase, &y.weather) {
        let t = app.room.sun.annual;
        let rows = vec![
            vec![cell(format!("Daylight autonomy ({:.0} lx), workplane average", t.target)), cell(format!("{:.0} %", a.stats.avg)), cell(String::new())],
            vec![cell("sDA: workplane with daylight autonomy of 50 % or more".to_string()), cell(format!("{:.0} %", sda * 100.0)), cell("55 % accepted, 75 % preferred".to_string())],
            vec![cell("ASE: workplane with over 1000 lx of sun for over 250 h".to_string()), cell(format!("{:.0} %", ase * 100.0)), cell("at most 10 %".to_string())],
        ];
        r.table(&[col("Climate-based daylight", 270.0, Align::Left), col("Result", 60.0, Align::Right), col("IES LM-83", 150.0, Align::Left)], &rows);
        let rows: Vec<Vec<_>> = calc::annual::EN17037_LEVELS
            .iter()
            .zip(&w.en17037)
            .map(|((name, tgt, min), (p, q))| {
                let met = if *p >= 0.5 && *q >= 0.5 { "met" } else { "not met" };
                vec![cell(name.to_string()), cell(format!("{tgt:.0} lx: {:.0} %", p * 100.0)), cell(format!("{min:.0} lx: {:.0} %", q * 100.0)), cell(met.to_string())]
            })
            .collect();
        r.table(
            &[col("EN 17037 level", 90.0, Align::Left), col("50 % of plane, hours", 120.0, Align::Right), col("95 % of plane, hours", 120.0, Align::Right), col("", 70.0, Align::Left)],
            &rows,
        );
        r.para(
            &format!(
                "Occupied hours {:.0} to {:.0} h local standard time, every day ({} hours). EN 17037's hourly method counts the {} hours with the sun above \
                 the horizon; each level needs its target over half of the workplane and its minimum over 95 % of it, both in at least half of those hours.",
                t.occupied_from, t.occupied_to, w.occupied_hours, w.daylight_hours
            ),
            9.0,
            BLACK,
        );
        if !w.blinds_closed.is_empty() {
            let rows: Vec<Vec<_>> = w
                .blinds_closed
                .iter()
                .map(|&(k, h)| {
                    let share = if w.occupied_hours > 0 { h as f64 / w.occupied_hours as f64 * 100.0 } else { 0.0 };
                    vec![cell(crate::sunlight::window_name(&app.room.openings, k)), cell(format!("{h}")), cell(format!("{share:.0} %"))]
                })
                .collect();
            r.table(&[col("Blinds closed (IES LM-83 rule)", 170.0, Align::Left), col("Occupied h", 70.0, Align::Right), col("of occupied", 70.0, Align::Right)], &rows);
        }
    }
    let method = "Illuminance in each hour uses daylight coefficients: each point's light from each of 217 points on the sky (every 10° of \
                  altitude and 15° of azimuth, and the zenith), from the ground, and from the sun, all with light reflected inside the room. The \
                  sky in each hour is the Perez all-weather sky for the hour's sun and light, interpolated between those points. Direct sun is found \
                  exactly for each hour; the sun's reflected light is interpolated from the sun on a grid over the sky every 10° of altitude and \
                  15° of azimuth (TC20 in VALIDATION.md: within 3 % of the full calculation of an hour under the same sky, 2 % for the sun's reflected light at any moment). Blinds, where a \
                  window has them, close by the IES LM-83 rule: in an occupied hour in which more than 2 % of the workplane gets over 1000 lx of \
                  direct sun, those that take the most of it out of the sun close until no more than 2 % does; closed, they pass their share \
                  of the light on the window diffusely. Daylight autonomy and sDA count the blinds; ASE and the EN 17037 hourly method have them \
                  open. Sunlit faces of buildings outside are not included. \
                  BRE 209 asks that a main window get 25 % of the year's probable sunlight hours, 5 % of them in winter.";
    r.para(method, 8.0, GREY);
}

/// The EN 1838 checks, below the emergency plan.
fn emergency_results(r: &mut Report, app: &RGLightApp) {
    let Some(e) = &app.emergency else { return };
    let rows: Vec<Vec<_>> = e
        .checks
        .iter()
        .map(|c| vec![cell(c.what.clone()), cell(c.value.clone()), cell(c.required.clone()), cell(if c.ok { "met" } else { "not met" })])
        .collect();
    r.table(
        &[col("EN 1838 check", 190.0, Align::Left), col("Achieved", 140.0, Align::Left), col("Required", 110.0, Align::Left), col("", 45.0, Align::Left)],
        &rows,
    );
    let met = e.checks.iter().filter(|c| c.ok).count();
    r.para(&format!("EN 1838: {met} of {} checks met.", e.checks.len()), 9.0, BLACK);
    r.para(
        &format!(
            "Direct light from the emergency luminaires only, as EN 1838:2024 asks: light reflected by the room is left out. \
             Each emergency luminaire gives its group's emergency output, times an emergency maintenance factor of {:.2}. \
             Escape routes are checked on the floor across the middle of the route (a quarter of the width off each side up to \
             2 m wide, 0.5 m off each side when wider), the open area on the floor 0.5 m clear of the walls, and safety \
             equipment by the vertical illuminance at it. Glare is the largest intensity 60°–90° from the downward vertical, \
             against the EN 1838 limit for the mounting height; the limits above 3 m were taken from secondary sources. \
             An escape sign is taken to be recognised up to 200 times its pictogram height when lit from inside and 100 times \
             when lit from outside, from eyes 1.6 m above the route's centre line, in front of a face and with no wall in between. \
             A sign lit from outside needs an emergency luminaire within 2 m and at least 2 cd/m² on its green, taken as \
             luminance factor {:.3} × lux ÷ π. The two-luminaire check (BS 5266-1) asks for at least two emergency luminaires, \
             and some light left on every route and the open area with any one of them failed. \
             Not checked: the minimum duration, the time to reach full light, colour rendering, the luminance of signs lit \
             from inside (a property of the product), and whether the signs point the right way.",
            app.room.emergency.maintenance_factor,
            app.room.emergency.sign_green_factor
        ),
        8.5,
        GREY,
    );
}

fn sun_hours_results(r: &mut Report, app: &RGLightApp) {
    let Some(h) = &app.sun_hours else { return };
    let i = &app.room.sun;
    let st = &h.grid.stats;
    r.table(
        &[
            col("Workplane", 150.0, Align::Left),
            col("Average h", 70.0, Align::Right),
            col("Minimum h", 70.0, Align::Right),
            col("Maximum h", 70.0, Align::Right),
            col("Sun up h", 70.0, Align::Right),
        ],
        &[vec![
            cell(format!("{:.2} m, {:.2} m border", app.room.workplane, app.room.margin)),
            cell(format!("{:.1}", st.avg)),
            cell(format!("{:.1}", st.min)),
            cell(format!("{:.1}", st.max)),
            cell(format!("{:.1}", h.day_hours)),
        ]],
    );
    if !h.windows.is_empty() {
        let rows: Vec<Vec<_>> = h
            .windows
            .iter()
            .map(|&(k, hours)| {
                let name = crate::sunlight::window_name(&app.room.openings, k);
                let level = crate::sunlight::EXPOSURE_TARGETS.iter().rev().find(|t| hours + 1e-9 >= t.1).map_or("not met", |t| t.0);
                vec![cell(name), cell(format!("{hours:.1}")), cell(level.to_string())]
            })
            .collect();
        r.table(&[col("Window (reference point)", 200.0, Align::Left), col("Hours of sun", 90.0, Align::Right), col("EN 17037 level", 120.0, Align::Left)], &rows);
    }
    let best = h.best_window();
    let verdict = match best {
        Some(b) => match crate::sunlight::EXPOSURE_TARGETS.iter().rev().find(|t| b + 1e-9 >= t.1) {
            Some(t) => format!("EN 17037 exposure to sunlight: {} ({b:.1} h at the best window; minimum 1.5 h, medium 3 h, high 4 h).", t.0),
            None => format!("EN 17037 exposure to sunlight: not met ({b:.1} h at the best window; the minimum is 1.5 h)."),
        },
        None => "There are no windows, so EN 17037 exposure to sunlight is not assessed.".to_string(),
    };
    r.para(&verdict, 9.0, BLACK);
    let period = if i.latitude >= 0.0 { "1 February to 21 March" } else { "1 August to 21 September" };
    let date_note = if i.in_exposure_period() { String::new() } else { format!(" EN 17037 uses a day from {period}; this one is outside it.") };
    r.para(
        &format!(
            "{}, {}. Hours of direct sun counted every {:.0} minutes through the day, with sun lower than {:.1}° left out. \
             Each window's reference point is on its inner face, at the middle of its width, at least 1.2 m above the floor \
             and 0.3 m above the sill.{date_note}",
            i.place_text(),
            i.date_text(),
            crate::sunlight::SUN_HOURS_STEP_MIN,
            i.min_altitude_deg,
        ),
        8.5,
        GREY,
    );
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map_or(String::new(), |f| f.to_uppercase().collect::<String>() + c.as_str())
}

fn results(r: &mut Report, app: &RGLightApp) {
    r.page();
    r.heading("Results");
    let Some(more) = app.more.as_ref() else {
        r.para("Detailed results are not available yet: let the calculation finish, then export again.", 9.0, GREY);
        return;
    };
    let stat_row = |name: String, st: &calc::Stats| {
        vec![cell(name), cell(format!("{:.0}", st.avg)), cell(format!("{:.0}", st.min)), cell(format!("{:.0}", st.max)), cell(format!("{:.2}", st.u0))]
    };
    let cols = [col("Surface or area", 215.0, Align::Left), col("Ē lx", 70.0, Align::Right), col("Emin lx", 70.0, Align::Right), col("Emax lx", 70.0, Align::Right), col("U₀", 70.0, Align::Right)];
    let mut rows = Vec::new();
    if let Some(res) = &app.result {
        rows.push(stat_row("Workplane".into(), &res.stats));
    }
    rows.push(stat_row("Walls (all)".into(), &more.walls_all));
    rows.push(stat_row("Ceiling".into(), &more.ceiling.stats));
    rows.push(stat_row(format!("Cylindrical, {:.2} m", more.eye_height), &more.cylindrical.stats));
    for (a, ar) in app.room.areas.iter().zip(&more.areas) {
        let kind = if a.kind == AreaKind::Task { "task area" } else { "grid" };
        rows.push(stat_row(format!("{} ({kind})", a.name), &ar.result.stats));
        if let Some(sur) = &ar.surrounding {
            rows.push(stat_row(format!("   surroundings of {}", a.name), &sur.stats));
        }
    }
    r.subheading("Illuminance (maintained)");
    r.table(&cols, &rows);

    r.subheading("Glare (UGR)");
    match more.worst_ugr.as_ref() {
        Some(u) => {
            let text = match u.ugr {
                Ugr::Value(v) => format!(
                    "Highest UGR {v:.1}, for an observer at x {:.2} m, y {:.2} m (eye {:.2} m) looking {:.0}° (0° = along +x). \
                     {} observer positions and 4 viewing directions were checked (CIE 117 formula).",
                    u.eye.x, u.eye.y, u.eye.z, u.view_deg, more.ugr.len() / 4
                ),
                Ugr::NoGlareSource => "No luminaire is in the field of view of any observer.".into(),
                Ugr::NoBackground => "UGR could not be calculated (no background luminance).".into(),
            };
            r.para(&text, 9.0, BLACK);
        }
        None => r.para("No UGR result.", 9.0, GREY),
    }

    r.subheading(&format!("EN 12464-1 check: {}", standards::task_label(&app.room.task)));
    let checks = standards::check(&crate::results::requirement(app), &crate::results::achieved(app));
    let rows: Vec<Vec<Cell>> = checks
        .iter()
        .map(|c| {
            let (word, colour) = match c.outcome {
                Outcome::Pass => ("met", PASS),
                Outcome::Fail => ("NOT met", FAIL),
                Outcome::Unknown => ("not checked", GREY),
            };
            vec![cell(c.name.clone()), cell(c.required.clone()), cell(c.achieved.clone()), (word.into(), Some(colour))]
        })
        .collect();
    r.table(&[col("Requirement", 205.0, Align::Left), col("Required", 95.0, Align::Right), col("Achieved", 95.0, Align::Right), col("Result", 100.0, Align::Right)], &rows);
}

/// An outdoor site's results: the ground, and the obtrusive light check edge by edge.
fn site_results(r: &mut Report, app: &RGLightApp) {
    r.page();
    r.heading("Results");
    if let Some(res) = &app.result {
        let st = &res.stats;
        let ratio = if st.max > 0.0 { st.min / st.max } else { 0.0 };
        r.subheading("Illuminance on the ground (maintained)");
        r.table(
            &[col("Area", 175.0, Align::Left), col("Ē lx", 64.0, Align::Right), col("Emin lx", 64.0, Align::Right), col("Emax lx", 64.0, Align::Right), col("U₀", 64.0, Align::Right), col("Emin/Emax", 64.0, Align::Right)],
            &[vec![
                cell(format!("Ground, {:.2} m", app.room.workplane)),
                cell(format!("{:.1}", st.avg)),
                cell(format!("{:.1}", st.min)),
                cell(format!("{:.1}", st.max)),
                cell(format!("{:.2}", st.u0)),
                cell(format!("{ratio:.2}")),
            ]],
        );
    }
    let Some(s) = &app.site else { return };
    let site = &app.room.site;
    r.subheading(&format!("Obtrusive light on the property line (CIE 150, zone {})", calc::site::ZONES[site.zone.min(3)].0));
    r.para(
        &format!(
            "Vertical illuminance on the site boundary, facing into the site, from the ground up to {:.1} m at points {:.1} m apart. \
             Initial values (no maintenance factor). After curfew counts only the groups marked as still lit then.",
            site.line_height, site.line_step
        ),
        9.0,
        BLACK,
    );
    let n = app.outline.len().min(s.edges);
    let limits = (calc::site::trespass_limit(site.zone, false), calc::site::trespass_limit(site.zone, true));
    let mut rows: Vec<Vec<Cell>> = (0..n)
        .map(|k| {
            let (b, a) = (s.edge_max(k, false), s.edge_max(k, true));
            vec![
                cell(format!("Edge {}", k + 1)),
                (format!("{b:.2}"), Some(if b <= limits.0 + 1e-9 { PASS } else { FAIL })),
                (format!("{a:.2}"), Some(if a <= limits.1 + 1e-9 { PASS } else { FAIL })),
            ]
        })
        .collect();
    rows.push(vec![cell("Limit"), cell(format!("{:.0}", limits.0)), cell(format!("{:.0}", limits.1))]);
    r.table(&[col("Property line", 215.0, Align::Left), col("Before curfew, highest lx", 140.0, Align::Right), col("After curfew, highest lx", 140.0, Align::Right)], &rows);
    for c in crate::site::checks(site, s) {
        let (word, colour) = if c.met() { ("met", PASS) } else { ("NOT met", FAIL) };
        r.para(&format!("{}: highest {:.2} lx against at most {:.0} lx: {word}.", c.name, c.value, c.limit), 9.0, colour);
    }
}

fn site_notes(r: &mut Report) {
    let s = "Outdoor sites have direct light only, with no light reflected from the ground or buildings. The ground grid follows \
             the EN 12464-1 spacing rule, which EN 12464-2 shares. Aimed luminaires are turned and tilted so that their downward axis \
             points at the aiming point. The limits on light falling on neighbouring properties are those of CIE 150's table \
             for each environmental zone, before and after curfew; they were taken from a summary of the 2003 edition, so \
             check them against the current edition.";
    r.para(s, 9.0, BLACK);
}

/// A data sheet for each luminaire type in `used` (indices into the library).
fn datasheets(r: &mut Report, app: &RGLightApp, used: &[usize]) {
    for &i in used {
        let Some(entry) = app.library.get(i) else { continue };
        let p = &entry.photometry;
        r.page();
        r.heading(&format!("Luminaire data: {}", p.display_name()));
        let flux = p.integrated_flux();
        let mut rows: Vec<(&str, String)> = vec![
            ("Manufacturer", p.manufacturer.clone()),
            ("Catalogue number", p.catalog_number.clone()),
            ("Description", p.luminaire.clone()),
            ("Photometric file", entry.path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()),
            ("Luminaire flux", format!("{flux:.0} lm")),
            ("Peak intensity", format!("{:.0} cd", p.max_candela())),
        ];
        if let Some(w) = p.input_watts {
            rows.push(("Input power", format!("{w:.1} W")));
            if w > 0.0 {
                rows.push(("Efficacy", format!("{:.0} lm/W", flux / w)));
            }
        }
        rows.push(("Luminous opening", format!("{:.3} × {:.3} m (length × width)", p.luminous_length_m.abs(), p.luminous_width_m.abs())));
        rows.retain(|(_, v)| !v.trim().is_empty());
        r.pairs(&rows);
        r.subheading("Light distribution (cd)");
        let cy = r.y + 150.0;
        polar(r, MARGIN + 160.0, cy, 140.0, p);
        r.y = cy + 165.0;
    }
}

/// Polar curve: C0-C180 solid, C90-C270 dashed, nadir down.
fn polar(r: &mut Report, cx: f32, cy: f32, radius: f32, p: &Photometry) {
    let max = nice_ceiling(p.max_candela());
    for k in 1..=4 {
        let rr = radius * k as f32 / 4.0;
        let ring: Vec<(f32, f32)> = (0..72).map(|i| {
            let a = i as f32 * std::f32::consts::TAU / 72.0;
            (cx + a.cos() * rr, cy + a.sin() * rr)
        }).collect();
        r.path(ring, true, None, Some((LIGHT, 0.6, false)));
        r.text(cx + 3.0, cy - rr - 2.0, 6.5, &format!("{:.0}", max * k as f64 / 4.0), GREY);
    }
    for deg in (0..180).step_by(30) {
        let a = (deg as f32).to_radians();
        let (dx, dy) = (a.sin() * radius, a.cos() * radius);
        r.path(vec![(cx - dx, cy - dy), (cx + dx, cy + dy)], false, None, Some((LIGHT, 0.6, false)));
    }
    let curve = |right: f64, left: f64| -> Vec<(f32, f32)> {
        let mut pts = Vec::with_capacity(362);
        let mut push = |c: f64, g: f64, sign: f64| {
            let frac = (p.intensity(c, g) / max).clamp(0.0, 1.2) as f32;
            let a = (g * sign).to_radians() as f32;
            pts.push((cx + a.sin() * radius * frac, cy + a.cos() * radius * frac));
        };
        for g in (0..=180).rev() {
            push(left, g as f64, -1.0);
        }
        for g in 0..=180 {
            push(right, g as f64, 1.0);
        }
        pts
    };
    r.path(curve(0.0, 180.0), false, None, Some((Rgb(200, 50, 50), 1.4, false)));
    r.path(curve(90.0, 270.0), false, None, Some((Rgb(50, 100, 210), 1.4, true)));
    r.text(cx + radius + 30.0, cy - radius + 10.0, 8.5, "C0 / C180 (solid)", Rgb(200, 50, 50));
    r.text(cx + radius + 30.0, cy - radius + 24.0, 8.5, "C90 / C270 (dashed)", Rgb(50, 100, 210));
}

/// `reflected`: whether some rooms include reflected light, and whether some do not.
fn notes(r: &mut Report, reflected: (bool, bool), daylight: bool, sun: bool, doors: bool) {
    r.ensure(200.0);
    r.heading("Calculation notes");
    if reflected.0 {
        let s = "Illuminance is the sum of direct light from each luminaire (from its photometric file) and light reflected \
                 between the room surfaces, furniture included, found with the radiosity method on diffuse surfaces.";
        r.para(s, 9.0, BLACK);
    }
    if doors {
        let s = "Rooms joined by a door or internal glazing are calculated together. Direct light from the luminaires of the \
                 next room reaches a point when its line of sight passes through the opening, and each point gets the light \
                 reflected by the surfaces of the next room that it sees through the opening (checked against one long room \
                 cut in two: within 1 %, see VALIDATION.md, TC19). Daylight passes the same way: the sky and the sun seen \
                 through a window of the next room and the opening, and the daylight reflected there (TC23). Light crossing \
                 two openings in a row reaches the third room only once reflected. Wall and ceiling grids and glare leave \
                 out the direct light of the next room's luminaires through the opening. Hours of sun and the year count the sun and daylight \
                 through the opening too (TC24), from the rooms next door only, with their blinds open.";
        r.para(s, 9.0, BLACK);
    }
    if reflected.1 {
        let s = if reflected.0 {
            "In rooms where reflected light is switched off (see each room's project data), illuminance is direct light only, \
             so results there are lower than in practice."
        } else {
            "Illuminance is direct light only: light reflected from the room surfaces is not included, so results are lower than in practice."
        };
        r.para(s, 9.0, BLACK);
    }
    for s in [
        "Each luminaire is a point source with its measured intensity distribution when the point is more than five times its \
         luminous size away; nearer, its luminous opening is split into small cells so that light close to large luminaires is correct.",
        "Values are maintained illuminance: initial values multiplied by the maintenance factor given on the project data page.",
        "The calculation core is checked against analytical test cases modelled on CIE 171:2006 (see VALIDATION.md in the source code).",
        "Calculation grids use the EN 12464-1 point spacing formula unless a spacing was set by hand. \
         Points inside furniture are left out.",
        "UGR uses the CIE 117 formula at observer positions across the room, looking in four directions, for new \
         luminaires. EN 12464-1 formally uses the tabular UGR method (CIE 190), which can give different values.",
        "The EN 12464-1 requirement values in RGLight were entered by hand. Check them against your edition of the \
         standard before relying on this report.",
    ] {
        r.para(s, 9.0, BLACK);
    }
    if daylight {
        for s in [
            "The daylight factor is the illuminance indoors as a percentage of that on an unobstructed horizontal plane \
             outdoors under the same overcast sky, without sunlight. It adds light from the sky seen through the openings, \
             light from the ground outside (a diffuse plane lit by the sky), and light reflected inside the room.",
            "Light through a window with a reveal, or a rooflight with a well, has to pass both the inner and the outer face \
             of the opening; the reveal itself does not reflect light. Overhangs and side fins block the sky, the ground and the \
             sun without reflecting light. Buildings outside, when given, hide the sky and the sun; \
             their faces are diffuse, lit by the half of the sky and ground in front of them and by the sun, and do not \
             shade the ground or each other. Clear glass \
             transmits less at oblique angles (Fresnel equations); frame and dirt allowances multiply the transmittance.",
            "The EN 17037 targets in RGLight were entered by hand, and the site median external diffuse illuminance is \
             an input: check both against the standard before relying on this report.",
        ] {
            r.para(s, 9.0, BLACK);
        }
    }
    if sun {
        for s in [
            "Sunlight is calculated for one moment. The sun's position follows the NOAA solar calculator (accurate to about \
             0.01°; atmospheric refraction is not added). Outdoor light follows the IES daylight availability model for the \
             chosen sky; those model coefficients were entered by hand: check them before relying on absolute values. The sky's \
             light is spread over the sky by the chosen sky model: the Perez all-weather sky (from the sun's position and the \
             direct and diffuse light), one of the 15 CIE standard general skies (ISO 15469), or a uniform sky (the CIE overcast \
             sky when overcast). Each is scaled to give the diffuse horizontal illuminance (TC22).",
            "Direct sun reaches a point when the ray towards the sun leaves through an opening without crossing a wall, the \
             ceiling or furniture. Window reveals, overhangs, fins and outside buildings block it, and so do closed \
             blinds, which instead pass a share of the light on the window evenly. The ground outside is lit by the sun and the sky.",
        ] {
            r.para(s, 9.0, BLACK);
        }
    }
}

/// The ceiling's height and shape, for the project data.
fn ceiling_text(room: &crate::app::Room) -> String {
    use crate::room::SlopeKind;
    if room.slope.is_flat(room.height) {
        return format!("flat, {:.2} m high", room.height);
    }
    match room.slope.kind {
        SlopeKind::Mono => format!(
            "one slope, from {:.2} m rising to {:.2} m towards {:.0}°",
            room.height, room.slope.high, room.slope.direction_deg
        ),
        _ => format!(
            "pitched, {:.2} m at the sides and {:.2} m at a ridge running at {:.0}°",
            room.height, room.slope.high, room.slope.direction_deg
        ),
    }
}

fn watts(app: &RGLightApp) -> Option<f64> {
    let w: f64 = app.luminaires.iter().filter_map(|l| l.photometry.input_watts.map(|w| w * l.dimming)).sum();
    (w > 0.0).then_some(w)
}

fn nice_ceiling(v: f64) -> f64 {
    if v <= 0.0 {
        return 1.0;
    }
    let mag = 10f64.powf(v.log10().floor());
    let f = v / mag;
    [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|n| *n >= f).unwrap_or(10.0) * mag
}

/// Today's local date as YYYY-MM-DD.
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_glyphs_are_replaced() {
        let m = Metrics::new();
        let s = m.clean("U₀ ≥ 0.60 ✓");
        assert!(s.chars().all(|c| c == ' ' || m.face.glyph_index(c).is_some()), "{s}");
        assert!(m.width("Illuminance", 10.0) > 30.0);
    }

    fn sample_app() -> RGLightApp {
        let ies = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/LP-DL150_downlight.ies");
        let mut app = RGLightApp::with_files(vec![ies.into()]);
        app.room.furniture.push(crate::room::FurnitureItem::default());
        let furniture = app.room.furniture.clone();
        crate::areas::add_task_areas_on_desks(&mut app.room.areas, &furniture);
        app.recalculate_now();
        app
    }

    #[test]
    fn the_plan_shows_iso_lines_values_and_the_lowest_and_highest() {
        let mut app = sample_app();
        let res = app.result.clone().expect("result");
        let texts = |r: &Report| -> Vec<String> {
            r.pages.iter().flatten().filter_map(|op| match op { Op::Text { text, .. } => Some(text.clone()), _ => None }).collect()
        };
        let lines_drawn = |r: &Report| r.pages.iter().flatten().filter(|op| matches!(op, Op::Path { closed: false, stroke: Some(_), fill: None, .. })).count();
        app.display = crate::display::Display { lines: false, ..Default::default() };
        let plain = layout(&app, "Test", "2026-12-22");
        app.display = crate::display::Display { lines: true, ..Default::default() };
        let with_lines = layout(&app, "Test", "2026-12-22");
        assert!(lines_drawn(&with_lines) > lines_drawn(&plain), "iso-lines are drawn");
        let levels = crate::display::Display { auto_levels: true, ..Default::default() }.levels(res.stats.min, res.stats.max);
        assert!(!levels.is_empty() && levels.iter().all(|&l| l > res.stats.min && l < res.stats.max));
        // The lowest and highest values are written, and the key says what the boxes mean.
        let t = texts(&with_lines);
        assert!(t.iter().any(|s| *s == format!("{:.0}", res.stats.min)), "lowest value written");
        assert!(t.iter().any(|s| *s == format!("{:.0}", res.stats.max)), "highest value written");
        assert!(t.iter().any(|s| s.contains("blue box: lowest")));
        // Lines only, no colours: no coloured cells in the plan.
        app.display = crate::display::Display { colours: false, lines: true, ..Default::default() };
        let bare = layout(&app, "Test", "2026-12-22");
        let filled = |r: &Report| r.pages.iter().flatten().filter(|op| matches!(op, Op::Path { fill: Some(_), .. })).count();
        assert!(filled(&bare) + res.stats.count / 2 < filled(&with_lines), "cells are not filled without false colours");
    }

    #[test]
    fn the_placing_preview_adds_one_luminaire_to_the_room() {
        let mut app = sample_app();
        let placed: usize = app.groups.iter().map(|g| g.points.len()).sum();
        let before = app.result.clone().expect("result");
        let q = glam::DVec2::new(1.0, 1.0);
        let after = crate::plan::place_preview(&mut app, q).expect("preview");
        assert_eq!((after.nu, after.nv), (before.nu, before.nv));
        assert!(after.stats.avg > before.stats.avg, "one more luminaire adds light");
        // The most is added under the new luminaire.
        let gains: Vec<f64> = after.values.iter().zip(&before.values).map(|(a, b)| a - b).collect();
        let k = (0..gains.len()).filter(|&k| gains[k].is_finite()).max_by(|&a, &b| gains[a].total_cmp(&gains[b])).unwrap();
        let p = app.grid.point(k % after.nu, k / after.nu);
        assert!(p.truncate().distance(q) < 1.0, "most light added at {p:?}");
        // It is kept while the pointer stays put, and nothing is added to the project.
        let again = crate::plan::place_preview(&mut app, q).expect("preview");
        assert!(std::sync::Arc::ptr_eq(&after, &again));
        assert_eq!(app.result.as_ref().unwrap().values, before.values);
        assert_eq!(placed, app.groups.iter().map(|g| g.points.len()).sum::<usize>());
    }

    #[test]
    fn highlights_colour_the_report_plan() {
        let mut app = sample_app();
        let res = app.result.clone().expect("result");
        let level = (res.stats.min + res.stats.max) / 2.0;
        app.display.highlights = vec![crate::display::Highlight { rule: crate::display::Rule::Above, a: level, colour: [0, 200, 0], ..Default::default() }];
        app.display.fill_cells = true;
        let r = layout(&app, "Test", "2026-12-22");
        let green = r.pages.iter().flatten().filter(|op| matches!(op, Op::Path { fill: Some(Rgb(0, 200, 0)), .. })).count();
        let above = res.values.iter().filter(|v| v.is_finite() && **v >= level).count();
        // Every cell at or above the level, plus the swatch in the key.
        assert_eq!(green, above + 1);
        let texts: Vec<String> = r.pages.iter().flatten().filter_map(|op| match op { Op::Text { text, .. } => Some(text.clone()), _ => None }).collect();
        let what = format!("{} lx or more", crate::display::label(level));
        assert!(texts.contains(&what), "key names the highlight");
    }

    #[test]
    fn an_outdoor_site_lights_the_ground_and_checks_the_property_line() {
        // A 20 × 20 m yard with one luminaire on a 6 m pole in the middle.
        let mut app = sample_app();
        app.room.furniture.clear();
        app.room.areas.clear();
        app.room.outdoor = true;
        app.room.workplane = 0.0;
        app.room.margin = 0.0;
        app.room.length = 20.0;
        app.room.width = 20.0;
        app.groups = vec![crate::groups::LuminaireGroup {
            arrangement: Arrangement::Individual,
            points: vec![[10.0, 10.0, 0.0]],
            mounting_height: 6.0,
            ..crate::groups::LuminaireGroup::individual("Pole", Some(0), 6.0)
        }];
        app.recalculate_now();
        assert!(app.solution.is_none() && app.more.is_none() && app.emergency.is_none(), "outdoors: direct light on the ground only");
        let res = app.result.as_ref().expect("the ground is lit");
        // Under the pole: E = I(0) / h², maintained.
        let l = &app.luminaires[0];
        assert_eq!(l.position, glam::DVec3::new(10.0, 10.0, 6.0), "a pole is not cut by a ceiling");
        let expected = l.intensity_toward(glam::DVec3::NEG_Z) / 36.0 * app.room.maintenance_factor;
        let (under, reflected) = app.illuminance_at(glam::DVec3::new(10.0, 10.0, 0.0), glam::DVec3::Z).unwrap();
        assert!((under - expected).abs() < 1e-9 * expected.max(1.0) && reflected == 0.0, "{under} vs {expected}");
        assert!(res.stats.max <= expected * 1.0001 && res.stats.avg > 0.0);
        // The property line: lit before and after curfew alike, then dark after curfew.
        let s = app.site.as_ref().expect("the property line is checked");
        let (before, after) = (s.worst(false).0, s.worst(true).0);
        assert!(before > 0.0 && (after - before).abs() < 1e-12);
        app.groups[0].after_curfew = false;
        app.recalculate_now();
        let [b, a] = crate::site::checks(&app.room.site, app.site.as_ref().unwrap());
        assert_eq!(a.value, 0.0);
        assert!(a.met() && (b.value - before).abs() < 1e-12);
        // Aimed at the middle of the east edge: that edge gets more light than the west one.
        app.groups[0].aim = true;
        app.groups[0].aim_point = [18.0, 10.0, 0.0];
        app.recalculate_now();
        let axis = app.luminaires[0].orientation() * glam::DVec3::NEG_Z;
        assert!(axis.angle_between(glam::DVec3::new(8.0, 0.0, -6.0)) < 1e-6, "aimed: {axis}");
        let s = app.site.as_ref().unwrap();
        // The outline runs anticlockwise from (0, 0): edge 2 is x = 20, edge 4 is x = 0.
        assert!(s.edge_max(1, false) > 2.0 * s.edge_max(3, false), "{} vs {}", s.edge_max(1, false), s.edge_max(3, false));
        let near = app.illuminance_at(glam::DVec3::new(18.0, 10.0, 0.0), glam::DVec3::Z).unwrap().0;
        let far = app.illuminance_at(glam::DVec3::new(2.0, 10.0, 0.0), glam::DVec3::Z).unwrap().0;
        assert!(near > far, "{near} vs {far}");
        // The report: a site page with the property line, and no indoor check.
        let all = texts(&layout(&app, "Yard", "2026-12-22"));
        assert!(all.iter().any(|t| t.contains("Obtrusive light on the property line")));
        assert!(all.iter().any(|t| t.contains("Pole aimed at (18.0, 10.0, 0.0) m")));
        assert!(!all.iter().any(|t| t.contains("EN 12464-1 check")));
        // Saved and opened again: the site, its zone and the aiming are kept.
        app.room.site.zone = 1;
        let path = std::env::var_os("RGLIGHT_SITE_PROJECT").map_or_else(|| std::env::temp_dir().join("rglight-site-test.rglight"), Into::into);
        app.write_project(&path).unwrap();
        let p = crate::project::ProjectFile::load(&path).unwrap();
        let (room, groups) = (&p.rooms[0].room, &p.rooms[0].groups);
        assert!(room.outdoor && room.site.zone == 1 && groups[0].aim && !groups[0].after_curfew);
        assert_eq!(groups[0].aim_point, [18.0, 10.0, 0.0]);
        // Back indoors: a 3 m room puts the pole luminaire at its ceiling again.
        app.room.outdoor = false;
        app.room.height = 3.0;
        app.recalculate_now();
        assert!(app.site.is_none() && app.solution.is_some());
        assert_eq!(app.luminaires[0].position.z, 3.0);
    }

    #[test]
    fn light_passes_through_a_door_into_the_room_next_door() {
        // Two 4 × 4 m rooms from one plan, a 0.15 m wall between them; luminaires in room 1 only.
        let mut app = sample_app();
        app.room.furniture.clear();
        app.room.areas.clear();
        app.room.length = 4.0;
        app.room.width = 4.0;
        let (plan, _) = crate::underlay::Underlay::from_drawing("floor.dxf".into(), &cad::Drawing::default());
        app.room.underlay = Some(plan.clone());
        app.add_room();
        app.groups.clear();
        app.room.length = 4.0;
        app.room.width = 4.0;
        app.room.underlay = Some(crate::underlay::Underlay { offset: [-4.15, 0.0], ..plan });
        app.recalculate_now();
        assert!(app.result.is_none(), "no luminaires and no door: no light");
        // A door in room 1's wall towards room 2: room 2 gets light.
        app.switch_room(0);
        app.room.openings.push(crate::openings::OpeningItem::door(1, 1.5));
        app.recalculate_now();
        assert_eq!((app.joined_doors, app.unmatched_doors.len()), (1, 0));
        let lit_side = app.result.as_ref().unwrap().stats.avg;
        app.switch_room(1);
        app.recalculate_now();
        assert_eq!(app.joined_doors, 1, "the door is found from room 2 too");
        let r = app.result.as_ref().expect("room 2 is lit through the door");
        assert!(r.stats.avg > 1.0 && r.stats.avg < lit_side * 0.5, "room 2 {} vs room 1 {lit_side}", r.stats.avg);
        // Highest just inside the door, where the luminaires next door shine through.
        assert!(r.stats.max > 3.0 * r.stats.min, "{:?}", r.stats);
        // The whole floor in 3D: room 1 around room 2.
        app.view3d.whole_floor = true;
        app.recalculate_now();
        let f = app.floor.as_ref().unwrap();
        assert_eq!(f.others.len(), 1);
        assert!((f.others[0].shift - glam::DVec2::new(-4.15, 0.0)).length() < 1e-9);
        // A door in an outside wall is reported.
        app.room.openings.push(crate::openings::OpeningItem::door(0, 1.0));
        app.recalculate_now();
        assert_eq!(app.unmatched_doors, vec![0]);
        // No windows on the floor: no daylight results.
        assert!(app.daylight.is_none() && !app.daylight_in);
        let all = texts(&layout(&app, "Floor", "2026-12-20"));
        assert!(all.iter().any(|t| t.contains("calculated together")), "the report explains light between rooms");
        // A window in room 1's far wall: daylight reaches room 2 through the door.
        app.switch_room(0);
        app.room.openings.push(crate::openings::OpeningItem::window(3, 1.0));
        app.recalculate_now();
        let own = app.daylight.as_ref().expect("room 1 has daylight").grid.stats.avg;
        app.switch_room(1);
        app.room.sun.enabled = true;
        app.recalculate_now();
        assert!(app.daylight_in);
        let d = &app.daylight.as_ref().expect("daylight through the door").grid.stats;
        assert!(d.avg > 0.0 && d.avg < own * 0.5, "room 2 {} vs room 1 {own}", d.avg);
        assert!(d.max > 2.0 * d.min, "brightest by the door: {d:?}");
        assert!(app.sun.as_ref().expect("sunlight through the door").grid.stats.avg > 0.0);
        // Hours of sun over the day and the year come through the door too: a wide west
        // window and a wide door let the low afternoon sun through both.
        app.switch_room(0);
        for o in app.room.openings.iter_mut() {
            if o.lets_daylight_in() {
                (o.offset, o.width, o.sill, o.height) = (0.25, 3.5, 0.1, 2.5);
            } else if o.wall == 1 {
                (o.offset, o.width, o.height) = (0.5, 3.0, 2.5);
            }
        }
        app.switch_room(1);
        app.recalculate_now();
        let day = app.sun_hours.as_ref().expect("hours of sun in a room with no windows");
        assert!(day.patches.iter().any(|&h| h > 0.0), "some surface sees the sun through the window and the door");
        assert!(day.windows.is_empty(), "no windows of its own");
        app.room.sun.weather = Some(crate::year::clear_weather(51.5, -0.1, 0.0));
        app.room.sun.annual.target = 5.0;
        app.calculate_year_now();
        let y = app.year.as_ref().expect("the year of a room lit through a door");
        assert!(y.key.floor.is_some());
        assert!(y.patch_sun.iter().any(|&h| h > 0.0));
        let a = y.autonomy_grid.as_ref().unwrap();
        assert!(a.stats.max > 0.0, "daylight through the door over the year: {:?}", a.stats);
        // Closing the door off (removing it) leaves the room dark over the year.
        app.switch_room(0);
        let door = app.room.openings.iter().position(|o| !o.lets_daylight_in()).unwrap();
        let saved = app.room.openings.remove(door);
        app.switch_room(1);
        app.recalculate_now();
        assert!(!app.daylight_in && app.year_key.is_none() && app.sun_hours.is_none());
        app.switch_room(0);
        app.room.openings.insert(door, saved);
    }

    #[test]
    fn a_year_with_weather_gives_autonomy_and_a_report_section() {
        let mut app = sample_app();
        app.room.furniture.clear();
        app.room.openings.push(crate::openings::OpeningItem::window(0, 1.0));
        app.room.openings.push(crate::openings::OpeningItem::window(0, 4.0));
        app.room.sun.enabled = true;
        app.room.sun.place = "London".into();
        (app.room.sun.latitude, app.room.sun.longitude, app.room.sun.utc_offset) = (51.5, -0.1, 0.0);
        // Without weather: hours of sun only.
        app.calculate_year_now();
        let y = app.year.as_ref().expect("year");
        assert!(y.autonomy_grid.is_none() && y.sda.is_none());
        assert!(y.total > 4300.0 && y.total < 4500.0, "sun up {} h", y.total);
        assert_eq!(y.windows.len(), 2);
        assert!(y.patch_sun.len() > 100);
        // With weather: daylight autonomy and the hourly EN 17037 method.
        app.room.sun.weather = Some(crate::year::clear_weather(51.5, -0.1, 0.0));
        assert!(!app.year_current() || app.year_key.as_ref().is_some_and(|k| k.weather.is_none()));
        app.calculate_year_now();
        assert!(app.year_current());
        let y = app.year.as_ref().unwrap();
        let (a, sda, ase) = (y.autonomy_grid.as_ref().unwrap(), y.sda.unwrap(), y.ase.unwrap());
        assert!(a.stats.max <= 100.0 && a.stats.min >= 0.0 && a.stats.max > a.stats.min, "{:?}", a.stats);
        assert!((0.0..=1.0).contains(&sda) && (0.0..=1.0).contains(&ase));
        let w = y.weather.as_ref().unwrap();
        assert_eq!(w.occupied_hours, 3650);
        assert!(w.daylight_hours > 4300 && w.daylight_hours < 4500);
        // Near the windows gets much more daylight than the far side (winter mornings are dark).
        assert!(a.stats.max > 80.0 && a.stats.min < 0.3 * a.stats.max, "{:?}", a.stats);
        app.layer = Layer::Autonomy;
        assert_eq!(app.shown_layer(), Layer::Autonomy);
        let all = texts(&layout(&app, "Year", "2026-12-21"));
        for needle in ["Sun and daylight over a year", "Plan: daylight autonomy on the workplane", "Plan: hours of direct sun over a year", "EN 17037 level", "Over a year"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
        // A change to the room: the results are for earlier settings until calculated again.
        app.room.openings.pop();
        app.recalculate_now();
        assert!(!app.year_current());
    }

    #[test]
    fn shading_and_blinds_cut_daylight_and_sun() {
        use crate::sunlight::BlindMode;
        let mut app = sample_app();
        app.room.furniture.clear();
        app.room.openings.push(crate::openings::OpeningItem::window(0, 1.0));
        app.room.openings.push(crate::openings::OpeningItem::window(0, 4.0));
        app.room.sun.enabled = true;
        (app.room.sun.latitude, app.room.sun.longitude, app.room.sun.utc_offset) = (51.5, -0.1, 0.0);
        (app.room.sun.month, app.room.sun.day, app.room.sun.hour) = (3, 21, 12.0);
        app.recalculate_now();
        let df = |app: &RGLightApp| app.daylight.as_ref().unwrap().grid.stats.avg;
        let sunlit = |app: &RGLightApp| app.sun.as_ref().unwrap().sunlit;
        let (df0, sun0) = (df(&app), sunlit(&app));
        assert!(sun0 > 0.05, "the March noon sun reaches in: {sun0}");
        // Overhangs and fins: less daylight and less sun.
        for o in &mut app.room.openings {
            (o.overhang_depth, o.overhang_extend, o.fin_depth) = (1.0, 0.3, 0.5);
        }
        assert_eq!(app.room.openings[0].shade_quads(&app.outline).len(), 3);
        app.recalculate_now();
        let (df1, sun1) = (df(&app), sunlit(&app));
        assert!(df1 < 0.95 * df0 && sun1 < sun0, "daylight {df0} → {df1}, sun {sun0} → {sun1}");
        // Blinds: closed by the LM-83 rule at this moment, the sun is kept out.
        for o in &mut app.room.openings {
            (o.overhang_depth, o.fin_depth, o.blinds) = (0.0, 0.0, true);
        }
        app.room.sun.blinds = BlindMode::Automatic;
        app.recalculate_now();
        let s = app.sun.as_ref().unwrap();
        assert!(!s.closed.is_empty(), "the blinds close");
        assert!(s.sunlit <= 0.02 + 1e-9, "at most 2 % in the sun: {}", s.sunlit);
        assert!((df(&app) - df0).abs() < 1e-9, "the daylight factor is with blinds open");
        app.room.sun.blinds = BlindMode::Open;
        app.recalculate_now();
        assert!(app.sun.as_ref().unwrap().closed.is_empty() && (sunlit(&app) - sun0).abs() < 1e-9);
        // A year: the blinds close in sunny hours and daylight autonomy falls.
        app.room.sun.weather = Some(crate::year::clear_weather(51.5, -0.1, 0.0));
        app.calculate_year_now();
        let y = app.year.as_ref().unwrap();
        let w = y.weather.as_ref().unwrap();
        assert_eq!(w.blinds_closed.len(), 2);
        assert!(w.blinds_closed.iter().all(|&(_, h)| h > 100 && h < w.occupied_hours), "{:?}", w.blinds_closed);
        let (sda_blinds, ase_blinds) = (y.sda.unwrap(), y.ase.unwrap());
        app.room.sun.blinds = BlindMode::Automatic;
        let all = texts(&layout(&app, "Blinds", "2026-12-21"));
        for needle in ["Shading", "blinds 20 %", "Blinds closed (IES LM-83 rule)"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
        for o in &mut app.room.openings {
            o.blinds = false;
        }
        app.calculate_year_now();
        let y = app.year.as_ref().unwrap();
        assert!(y.weather.as_ref().unwrap().blinds_closed.is_empty());
        assert!(sda_blinds <= y.sda.unwrap(), "sDA with blinds {sda_blinds} vs without {}", y.sda.unwrap());
        assert!((ase_blinds - y.ase.unwrap()).abs() < 1e-9, "ASE is with blinds open");
    }

    #[test]
    fn escape_signs_and_one_luminaire_failing() {
        use crate::emergency::{EmergencyMode, EscapeRoute, EscapeSign, SignLighting, SignMounting};
        let mut app = sample_app();
        let e = &mut app.room.emergency;
        e.enabled = true;
        e.open_area = false;
        e.routes.push(EscapeRoute { points: vec![[0.5, 3.0], [7.5, 3.0]], ..Default::default() });
        // On the first wall, facing the route: seen from all of it, 30 m.
        e.signs.push(EscapeSign { offset: 4.0, ..Default::default() });
        app.groups[0].emergency = EmergencyMode::Maintained;
        app.groups[0].emergency_output = 0.1;
        app.recalculate_now();
        let r = app.emergency.as_ref().unwrap();
        let c = r.checks.iter().find(|c| c.what.contains("an escape sign in view")).expect("sign check");
        assert!(c.ok && c.value == "100 % of the route", "{c:?}");
        // A tiny sign lit from outside, sticking out: seen from only part of the route, and
        // its green checked against the light on its darker face.
        let s = &mut app.room.emergency.signs[0];
        (s.size, s.lighting, s.mounting) = (0.04, SignLighting::Outside, SignMounting::Projecting);
        app.recalculate_now();
        let r = app.emergency.as_ref().unwrap();
        let c = r.checks.iter().find(|c| c.what.contains("an escape sign in view")).unwrap();
        assert!(!c.ok, "{c:?}");
        let seen = r.seen[0].iter().filter(|(_, v)| *v).count();
        assert!(seen > 0 && seen < r.seen[0].len());
        let (l, _) = r.signs[0].unwrap().outside.expect("lit from outside");
        let (v, _) = app.room.emergency.signs[0].place(&app.outline).unwrap();
        let ev = r.at(v.position + v.normal * 1e-4, v.normal).min(r.at(v.position - v.normal * 1e-4, -v.normal));
        assert!((l - ev * 0.1 / std::f64::consts::PI).abs() < 1e-9);
        assert!(r.checks.iter().any(|c| c.what.contains("lit from outside")));
        // One luminaire failing leaves some light on the route.
        let f = r.checks.iter().find(|c| c.what == "One luminaire failed").expect("failure check");
        assert!(f.ok, "{f:?}");
        // Saved with the project.
        let json = serde_json::to_string(&app.room).unwrap();
        assert!(json.contains("Projecting") && json.contains("sign_green_factor"));
        let rep = layout(&app, "Test project", "2026-12-22");
        let all: Vec<String> = rep.pages.iter().flatten().filter_map(|op| match op { Op::Text { text, .. } => Some(text.clone()), _ => None }).collect();
        assert!(all.iter().any(|t| t == "S1"));
    }

    #[test]
    fn emergency_lighting_is_checked_and_reported() {
        use crate::emergency::{EmergencyMode, EscapeRoute, SafetyPoint};
        use glam::DVec3;
        let mut app = sample_app();
        assert!(app.emergency.is_none(), "off until asked for");
        app.room.emergency.enabled = true;
        app.room.emergency.routes.push(EscapeRoute { points: vec![[0.5, 3.0], [7.5, 3.0]], ..Default::default() });
        app.room.emergency.points.push(SafetyPoint { offset: 2.0, ..Default::default() });
        app.room.areas[0].high_risk = true;
        app.groups[0].emergency = EmergencyMode::Maintained;
        app.groups[0].emergency_output = 0.1;
        app.recalculate_now();
        let e = app.emergency.as_ref().expect("emergency results");
        // Open area, route, high-risk area, first aid point, two luminaires, one failed, glare.
        assert_eq!(e.checks.len(), 7, "{:?}", e.checks);
        assert!(e.checks.iter().any(|c| c.what.contains("BS 5266-1") && c.ok));
        assert_eq!(e.luminaires.len(), app.luminaires.len());
        // Direct light at 10 % output and the 0.8 emergency maintenance factor, with the same shadows.
        let sol = app.solution.as_ref().unwrap();
        for p in [DVec3::new(4.0, 3.0, 1e-6), DVec3::new(1.0, 1.0, 1e-6)] {
            let want = sol.direct_at(&app.luminaires, p, DVec3::Z) * 0.08;
            assert!((e.at(p, DVec3::Z) - want).abs() <= 1e-9 * want.max(1.0), "{} vs {want}", e.at(p, DVec3::Z));
        }
        let route = e.routes[0].expect("route values");
        assert!(route.min > 0.0 && route.max >= route.min);
        let normal = app.result.as_ref().unwrap().stats.avg;
        assert!(normal > 100.0);
        // Non-maintained: dark in normal use, the same in an emergency.
        app.groups[0].emergency = EmergencyMode::NonMaintained;
        app.recalculate_now();
        assert!(app.result.as_ref().unwrap().stats.avg < 1e-9, "normal lighting has no light left");
        let e2 = app.emergency.as_ref().unwrap();
        assert!((e2.routes[0].unwrap().min - route.min).abs() < 1e-9);
        // A shown emergency layer uses the floor grid.
        app.layer = Layer::Emergency;
        assert_eq!(app.shown_layer(), Layer::Emergency);
        assert!(app.layer_calc_grid(Layer::Emergency).origin.z.abs() < 1e-12);
        let r = layout(&app, "Test project", "2026-12-21");
        let all: Vec<String> = r.pages.iter().flatten().filter_map(|op| match op { Op::Text { text, .. } => Some(text.clone()), _ => None }).collect();
        for needle in ["Plan: emergency lighting on the floor", "EN 1838 check", "Escape route: 7.0 m"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
        // Saved and opened again with the project.
        let entry = crate::app::RoomEntry { name: "Room 1".into(), room: app.room.clone(), groups: app.groups.clone() };
        let json = serde_json::to_string(&entry).unwrap();
        assert!(json.contains("NonMaintained") && json.contains("high_risk"));
        let back: crate::app::RoomEntry = serde_json::from_str(&json).unwrap();
        assert!(back == entry);
    }

    #[test]
    fn report_has_all_sections_and_writes_a_pdf() {

        let app = sample_app();
        assert!(app.result.is_some() && app.more.is_some());
        let r = layout(&app, "Test project", "2026-12-20");
        let all: Vec<String> = r
            .pages
            .iter()
            .flatten()
            .filter_map(|op| match op {
                Op::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        for needle in ["LIGHTING DESIGN REPORT", "Project data", "Luminaire schedule", "Plan: illuminance", "Results", "EN 12464-1 check", "Luminaire data", "Calculation notes", "Page 1 of"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
        // Nothing drawn outside the page.
        for op in r.pages.iter().flatten() {
            if let Op::Text { x, y, .. } = op {
                assert!((0.0..=W).contains(x) && (0.0..=H).contains(y), "text off the page at {x}, {y}");
            }
        }
        let pdf = to_pdf(&r, "Test project").unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert!(pdf.len() > 10_000);
    }

    #[test]
    fn plan_page_draws_the_floor_plan_inside_the_plan_box() {
        let mut app = sample_app();
        // A drawing much bigger than the 8 × 6 m room: a 40 m line across it and a closed box.
        let text = [
            "0", "SECTION", "2", "HEADER", "9", "", "70", "6", "0", "ENDSEC",
            "0", "SECTION", "2", "ENTITIES",
            "0", "LINE", "8", "A", "10", "-20", "20", "3", "11", "20", "21", "3",
            "0", "LWPOLYLINE", "8", "A", "70", "1", "10", "1", "20", "1", "10", "2", "20", "1", "10", "2", "20", "2",
            "0", "ENDSEC", "0", "EOF",
        ]
        .join("\n");
        let d = cad::read_dxf(text.as_bytes()).unwrap();
        let (mut u, _) = crate::underlay::Underlay::from_drawing("plan.dxf".into(), &d);
        // Put the drawing back at its own coordinates: its lower-left corner is (−20, 1).
        u.offset = [-20.0, 1.0];
        app.room.underlay = Some(u);
        let r = layout(&app, "Test project", "2026-12-20");
        let lines: Vec<&Vec<(f32, f32)>> = r
            .pages
            .iter()
            .flatten()
            .filter_map(|op| match op {
                Op::Path { pts, stroke: Some((c, _, _)), .. } if *c == UNDERLAY => Some(pts),
                _ => None,
            })
            .collect();
        // The long line (cut at the box) and the triangle, closed by repeating its start.
        assert_eq!(lines.len(), 2, "{lines:?}");
        let box_x = (MARGIN + 20.0, W - MARGIN - 70.0);
        assert!(lines.iter().flat_map(|l| l.iter()).all(|p| p.0 >= box_x.0 - 1e-3 && p.0 <= box_x.1 + 1e-3), "{lines:?}");
        assert_eq!(lines[1].len(), 4, "{lines:?}");
        assert_eq!(lines[1][0], lines[1][3]);
    }

    #[test]
    fn floor_plan_lines_are_cut_to_the_plan_box() {
        let b = (0.0, 0.0, 10.0, 10.0);
        // Inside: one piece, unchanged.
        assert_eq!(clip_polyline(&[(1.0, 1.0), (5.0, 1.0), (5.0, 5.0)], b), vec![vec![(1.0, 1.0), (5.0, 1.0), (5.0, 5.0)]]);
        // Leaving and coming back: two pieces, cut at the edge.
        let p = clip_polyline(&[(5.0, 5.0), (15.0, 5.0), (15.0, 8.0), (5.0, 8.0)], b);
        assert_eq!(p, vec![vec![(5.0, 5.0), (10.0, 5.0)], vec![(10.0, 8.0), (5.0, 8.0)]]);
        // Wholly outside, and crossing from outside to outside.
        assert!(clip_polyline(&[(-5.0, -5.0), (-1.0, 20.0)], b).is_empty());
        assert_eq!(clip_polyline(&[(-5.0, 5.0), (15.0, 5.0)], b), vec![vec![(0.0, 5.0), (10.0, 5.0)]]);
    }

    #[test]
    fn report_with_sunlight_has_a_sunlight_page() {
        let mut app = sample_app();
        // A north window in Sydney at winter noon lets the sun in.
        app.room.openings.push(crate::openings::OpeningItem::window(2, 2.0));
        app.room.sun.enabled = true;
        app.recalculate_now();
        let s = app.sun.as_ref().expect("sunlight results");
        assert!(s.sunlit > 0.02 && s.max_sun > 1000.0, "sunlit {} max {}", s.sunlit, s.max_sun);
        let r = layout(&app, "Test project", "2026-12-20");
        let all: Vec<String> = r
            .pages
            .iter()
            .flatten()
            .filter_map(|op| match op {
                Op::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        for needle in ["Plan: sunlight", "In direct sun", "Sydney", "NOAA solar calculator"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
        // Midnight: no sun and no sky.
        app.room.sun.hour = 0.0;
        app.recalculate_now();
        assert_eq!(app.sun.as_ref().unwrap().grid.stats.max, 0.0);
    }

    #[test]
    fn hours_of_sun_at_north_and_south_windows_in_a_sydney_winter() {
        let mut app = sample_app();
        // Wall 0 is the south wall (plan up is north), wall 2 the north wall.
        app.room.openings.push(crate::openings::OpeningItem::window(0, 2.0));
        app.room.openings.push(crate::openings::OpeningItem::window(2, 2.0));
        app.room.openings[1].name = "North window".into();
        app.room.sun.enabled = true;
        app.recalculate_now();
        let h = app.sun_hours.as_ref().expect("hours of sun");
        assert!((9.5..10.5).contains(&h.day_hours), "Sydney in June has about 10 h of sun: {}", h.day_hours);
        let at = |k: usize| h.windows.iter().find(|w| w.0 == k).unwrap().1;
        assert_eq!(at(0), 0.0, "the winter sun never reaches a south window in Sydney");
        assert!(at(1) > 4.0, "a north window gets most of the day: {}", at(1));
        assert_eq!(h.best_window(), Some(at(1)));
        assert!(h.grid.stats.max > 0.5 && h.grid.stats.max <= h.day_hours + 1e-9);
        // Playing the day changes what is shown, not the project.
        let noon = app.sun.as_ref().unwrap().position.altitude_deg;
        let electric = app.result.as_ref().unwrap().stats.avg;
        app.sun_play = Some(9.0);
        app.recalculate_now();
        assert_eq!(app.result.as_ref().unwrap().stats.avg, electric, "the electric light is kept");
        assert!(app.sun.as_ref().unwrap().position.altitude_deg < noon - 5.0);
        assert_eq!(app.room.sun.hour, 12.0);
        app.sun_play = None;
        // In the report.
        let all = texts(&layout(&app, "Sun", "2026-12-20"));
        for needle in ["Plan: hours of direct sun", "North window 2", "EN 17037 exposure to sunlight: high", "this one is outside it"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
    }

    #[test]
    fn report_with_windows_has_a_daylight_page() {
        let mut app = sample_app();
        app.room.openings.push(crate::openings::OpeningItem::window(0, 2.0));
        app.room.openings.push(crate::openings::OpeningItem::rooflight(DVec2::new(4.0, 3.0)));
        app.recalculate_now();
        let r = layout(&app, "Test project", "2026-12-20");
        let all: Vec<String> = r
            .pages
            .iter()
            .flatten()
            .filter_map(|op| match op {
                Op::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        for needle in ["Windows and rooflights", "Plan: illuminance", "Plan: daylight factor", "EN 17037 daylight provision", "Daylight factor", "daylight factor is the illuminance"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
        assert!(to_pdf(&r, "Test project").unwrap().starts_with(b"%PDF-"));
    }

    fn texts(r: &Report) -> Vec<String> {
        r.pages
            .iter()
            .flatten()
            .filter_map(|op| match op {
                Op::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn rooms_are_kept_apart_and_undo_covers_every_room() {
        let mut app = sample_app();
        let first_len = app.room.length;
        app.add_room();
        assert_eq!((app.rooms.len(), app.active_room, app.room_name()), (2, 1, "Room 2"));
        app.track_history(false);
        assert_eq!(app.history.undo_label(), Some("add room"));
        assert_eq!(app.groups.len(), 1, "a new room starts with an array of the current luminaire");
        app.room.length = 4.0;
        app.track_history(false);
        app.switch_room(0);
        assert_eq!(app.room.length, first_len, "each room keeps its own size");
        app.track_history(false);
        assert!(app.history.undo_label() == Some("edit room"), "switching rooms is not an undo step");
        app.switch_room(1);
        assert_eq!(app.room.length, 4.0);
        app.undo();
        assert_eq!(app.room.length, crate::app::Room::default().length, "undo puts back the edit in room 2");
        app.undo();
        assert_eq!(app.rooms.len(), 1, "and then removes the added room");
        assert_eq!(app.room.length, first_len);
        app.redo();
        app.redo();
        assert_eq!((app.rooms.len(), app.active_room, app.room.length), (2, 1, 4.0));
    }

    #[test]
    fn other_rooms_on_the_same_plan_are_placed_in_this_room_s_coordinates() {
        use crate::underlay::{PlanData, Shared, Underlay};
        let mut app = sample_app();
        app.room.underlay = Some(Underlay { data: Shared(std::sync::Arc::new(PlanData::default())), ..Underlay::default() });
        let (l, w) = (app.room.length, app.room.width);
        app.add_room();
        assert!(app.room.underlay.is_some(), "a new room keeps the floor plan");
        assert_eq!(app.plan_tool, crate::app::PlanTool::Trace, "and starts picking it from the plan");
        // This room's corner is 12 m right of the first room's corner on the drawing.
        app.room.underlay.as_mut().unwrap().offset = [-12.0, 0.0];
        let others = app.other_rooms_on_plan();
        assert_eq!(others.len(), 1);
        let (lo, hi) = crate::app::bounds(&others[0].1);
        assert!((lo - DVec2::new(-12.0, 0.0)).length() < 1e-9 && (hi - DVec2::new(l - 12.0, w)).length() < 1e-9, "{lo} {hi}");
        // A room with another drawing is not shown.
        app.room.underlay = Some(Underlay { data: Shared(std::sync::Arc::new(PlanData::default())), ..Underlay::default() });
        assert!(app.other_rooms_on_plan().is_empty());
    }

    #[test]
    fn sloped_ceilings_rise_where_set_and_luminaires_stay_under_them() {
        use crate::room::SlopeKind;
        let mut app = sample_app();
        // 8 × 6 m room: pitched from 3 m at y = 0 and y = 6 to 5 m at a ridge along x.
        app.room.slope.kind = SlopeKind::Pitched;
        app.room.slope.high = 5.0;
        app.room.slope.direction_deg = 0.0;
        app.recalculate_now();
        let c = crate::room::ceiling(&app.room, &app.outline);
        let at = |x: f64, y: f64| c.at(DVec2::new(x, y));
        assert!((at(1.0, 0.0) - 3.0).abs() < 1e-9 && (at(4.0, 3.0) - 5.0).abs() < 1e-9 && (at(7.0, 4.5) - 4.0).abs() < 1e-9);
        assert_eq!(app.lowered, 0);
        // Luminaires at 4.5 m are above the ceiling near the sides: they are put at it.
        app.groups[0].mounting_height = 4.5;
        app.recalculate_now();
        assert!(app.lowered > 0);
        assert!(app.luminaires.iter().all(|l| l.position.z <= at(l.position.x, l.position.y) + 1e-9));
        // On the ceiling: each follows the slope.
        app.groups[0].on_ceiling = true;
        app.recalculate_now();
        assert!(app.luminaires.iter().all(|l| (l.position.z - at(l.position.x, l.position.y)).abs() < 1e-9));
        // ... and is square to it: no direct light on the ceiling it sits in.
        let l = &app.luminaires[0];
        let n = c.normal_at(l.position.truncate());
        assert!((l.orientation() * glam::DVec3::NEG_Z - n).length() < 1e-9, "aimed square to the ceiling");
        let along = n.cross(glam::DVec3::X).normalize();
        assert_eq!(l.intensity_toward(along), 0.0, "a downlight sends nothing along the ceiling");
        assert!(app.result.is_some() && app.more.as_ref().is_some_and(|m| m.ceiling.stats.count > 0));
        // Mono-pitch rising along y: 3 m at y = 0, 5 m at y = 6.
        app.room.slope.kind = SlopeKind::Mono;
        app.room.slope.direction_deg = 90.0;
        let c = crate::room::ceiling(&app.room, &app.outline);
        assert!((c.at(DVec2::new(2.0, 0.0)) - 3.0).abs() < 1e-9 && (c.at(DVec2::new(2.0, 6.0)) - 5.0).abs() < 1e-9);
        let all = texts(&layout(&app, "Slope", "2026-12-20"));
        assert!(all.iter().any(|t| t.contains("one slope, from 3.00 m rising to 5.00 m")));
    }

    #[test]
    fn new_windows_have_a_reveal_and_old_projects_keep_none() {
        assert_eq!(crate::openings::OpeningItem::window(0, 1.0).reveal, 0.2);
        let old: crate::openings::OpeningItem = serde_json::from_str(r#"{"name":"Window","width":2.0}"#).unwrap();
        assert_eq!((old.width, old.reveal), (2.0, 0.0));
        let mut app = sample_app();
        app.room.openings.push(crate::openings::OpeningItem::window(0, 2.0));
        app.recalculate_now();
        let with = app.daylight.as_ref().unwrap().grid.stats.avg;
        app.room.openings[0].reveal = 0.0;
        app.recalculate_now();
        let without = app.daylight.as_ref().unwrap().grid.stats.avg;
        assert!(with < without, "a reveal lets in less daylight: {with} vs {without}");
    }

    #[test]
    fn a_building_outside_takes_daylight_away() {
        let mut app = sample_app();
        app.room.openings.push(crate::openings::OpeningItem::window(0, 2.0));
        app.recalculate_now();
        let open = app.daylight.as_ref().unwrap().grid.stats.avg;
        let building = crate::obstructions::ObstructionItem::facing_wall(&app.outline, 0);
        assert!(!building.overlaps(&app.outline));
        app.room.obstructions.push(building);
        app.recalculate_now();
        let blocked = app.daylight.as_ref().unwrap().grid.stats.avg;
        assert!(blocked < open * 0.9, "a building 8 m away, 10 m high, takes light away: {blocked} vs {open}");
        // Saved and opened again, it is the same.
        let json = serde_json::to_string(&app.room).unwrap();
        let back: crate::app::Room = serde_json::from_str(&json).unwrap();
        assert_eq!(back.obstructions, app.room.obstructions);
        // In the report.
        let all = texts(&layout(&app, "Site", "2026-12-20"));
        assert!(all.iter().any(|t| t.contains("20.0 × 10.0 m, 10.0 m high")));
    }

    #[test]
    fn removing_a_luminaire_type_updates_every_room() {
        let mut app = sample_app();
        app.add_room();
        app.switch_room(0);
        assert_eq!(app.rooms[1].groups[0].luminaire, Some(0));
        app.remove_library_entry(0);
        assert_eq!(app.rooms[1].groups[0].luminaire, None);
    }

    #[test]
    fn report_of_several_rooms_has_a_room_table_and_each_room_s_pages() {
        let mut app = sample_app();
        app.rooms[0].name = "Office".into();
        app.add_room();
        app.rooms[1].name = "Meeting room".into();
        app.room.length = 5.0;
        app.room.width = 4.0;
        app.switch_room(0);
        let pdf = app.report_pdf("Two rooms", "2026-12-20").unwrap();
        assert!(pdf.starts_with(b"%PDF-"));
        assert_eq!(app.active_room, 0, "the room being edited is put back");

        let mut b = Builder::new("Two rooms");
        for k in 0..2 {
            app.swap_room(k);
            app.recalculate_now();
            let name = app.rooms[k].name.clone();
            b.add_room(&app, Some(&name));
        }
        let all = texts(&b.finish(&app, "Two rooms", "2026-12-20"));
        for needle in ["2 rooms", "Total floor area", "Office · Project data", "Office · Results", "Meeting room · Project data", "Meeting room · Plan: illuminance", "Meeting room · Results", "Calculation notes"] {
            assert!(all.iter().any(|t| t.contains(needle)), "missing {needle}");
        }
        assert_eq!(all.iter().filter(|t| t.starts_with("Luminaire data")).count(), 1, "one data sheet per luminaire type");
        assert!(all.iter().any(|t| t == "20.0"), "the meeting room's area is in the room table");
    }

    /// Manual check of a room taken from a DXF floor plan, with its windows found:
    /// `RGLIGHT_REPORT_DXF=plan.dxf RGLIGHT_REPORT_AT=14,3 RGLIGHT_REPORT_OUT=x.pdf cargo test -p rglight-app export_floor_plan -- --ignored`
    /// (RGLIGHT_REPORT_AT: a point inside the room's outline, in metres from the drawing's lower-left corner).
    #[test]
    #[ignore]
    fn export_floor_plan() {
        let dxf = std::env::var("RGLIGHT_REPORT_DXF").expect("RGLIGHT_REPORT_DXF");
        let out = std::env::var("RGLIGHT_REPORT_OUT").expect("RGLIGHT_REPORT_OUT");
        let ies = concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples/LP-DL150_downlight.ies");
        let mut app = RGLightApp::with_files(vec![ies.into(), dxf.into()]);
        let points = std::env::var("RGLIGHT_REPORT_AT").expect("RGLIGHT_REPORT_AT");
        for (k, at) in points.split(';').enumerate() {
            let at: Vec<f64> = at.split(',').map(|v| v.trim().parse().unwrap()).collect();
            if k > 0 {
                app.add_room();
            }
            let u = app.room.underlay.clone().expect("floor plan imported");
            // Points are in metres from the drawing's lower-left corner; the room may have moved it.
            let at = DVec2::new(at[0] + u.offset[0], at[1] + u.offset[1]);
            let outline = u.closed_outline_at(at).expect("a closed outline at that point");
            eprintln!("{}", crate::underlay::use_as_room(&mut app.room, &outline).unwrap());
            app.recalculate_now();
            app.find_windows_in_plan();
            eprintln!("{:?}", app.log.last());
        }
        app.recalculate_now();
        if let Ok(project) = std::env::var("RGLIGHT_PROJECT_OUT") {
            app.write_project(std::path::Path::new(&project)).unwrap();
        }
        std::fs::write(out, app.report_pdf("Floor plan test", &today()).unwrap()).unwrap();
    }

    /// Manual check: `RGLIGHT_REPORT_PROJECT=x.rglight RGLIGHT_REPORT_OUT=x.pdf cargo test -p rglight-app export_project -- --ignored`
    #[test]
    #[ignore]
    fn export_project() {
        let project = std::env::var("RGLIGHT_REPORT_PROJECT").expect("RGLIGHT_REPORT_PROJECT");
        let out = std::env::var("RGLIGHT_REPORT_OUT").expect("RGLIGHT_REPORT_OUT");
        let mut app = RGLightApp::with_files(vec![project.into()]);
        app.recalculate_now();
        eprintln!("calculated in {:.0} ms ({} luminaires, {} openings)", app.calc_ms, app.luminaires.len(), app.room.openings.len());
        // Only the luminaires change: the room's form factors and the daylight are reused.
        if let Some(g) = app.groups.first_mut() {
            g.mounting_height += 0.01;
        }
        app.recalculate_now();
        eprintln!("luminaires moved: recalculated in {:.0} ms", app.calc_ms);
        // One frame of dragging a luminaire (no UGR or other extra results).
        app.dragging = Some(crate::app::DragTarget::Luminaire(0, 0));
        if let Some(g) = app.groups.first_mut() {
            g.mounting_height -= 0.01;
        }
        app.recalculate_now();
        eprintln!("while dragging a luminaire: {:.0} ms", app.calc_ms);
        app.dragging = None;
        app.recalculate_now();
        std::fs::write(out, build(&app, &app.project_name(), &today()).unwrap()).unwrap();
    }
}
