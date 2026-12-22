//! Sun and daylight over a year: the weather file kept in the project, the calculation
//! (run in the background, it takes a few seconds), its results and the panel.

use calc::annual::{self, PointYear, Site, Weather, WeatherHour, WeatherYear, YearSettings};
use calc::radiosity::{Prepared, Scene};
use calc::{CalcGrid, GridResult, Stats};
use eframe::egui::{self, Color32, RichText};
use glam::DVec3;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Where free weather files can be found.
pub const WEATHER_SOURCES: &str = "climate.onebuilding.org or energyplus.net/weather";

/// LM-83 recommendations: sDA300/50% of at least 55 % (nominally accepted) or 75 %
/// (preferred), ASE1000,250 of at most 10 %.
pub const SDA_ACCEPTED: f64 = 0.55;
pub const SDA_PREFERRED: f64 = 0.75;
pub const ASE_LIMIT: f64 = 0.10;
/// BRE 209 guide for a main window: 25 % of the year's probable sunlight hours, 5 % of them
/// in winter.
pub const BRE_YEAR: f64 = 0.25;
pub const BRE_WINTER: f64 = 0.05;

/// A weather file kept in the project.
#[derive(Clone, Debug)]
pub struct WeatherFile {
    pub file_name: String,
    pub weather: Arc<Weather>,
}

impl PartialEq for WeatherFile {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.weather, &other.weather) || (self.file_name == other.file_name && *self.weather == *other.weather)
    }
}

/// How a weather file is written in a project: one array per quantity.
#[derive(Serialize, Deserialize)]
struct WeatherOut {
    file_name: String,
    place: String,
    latitude: f64,
    longitude: f64,
    utc_offset: f64,
    #[serde(default)]
    notes: Vec<String>,
    /// month·10000 + day·100 + hour.
    dates: Vec<u32>,
    direct_normal: Vec<f64>,
    diffuse_horizontal: Vec<f64>,
    /// "1" for each hour of sunshine, "0" otherwise.
    sunshine: String,
}

impl Serialize for WeatherFile {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let w = &self.weather;
        WeatherOut {
            file_name: self.file_name.clone(),
            place: w.place.clone(),
            latitude: w.latitude,
            longitude: w.longitude,
            utc_offset: w.utc_offset,
            notes: w.notes.clone(),
            dates: w.hours.iter().map(|h| h.month * 10000 + h.day * 100 + h.hour).collect(),
            direct_normal: w.hours.iter().map(|h| h.direct_normal.round()).collect(),
            diffuse_horizontal: w.hours.iter().map(|h| h.diffuse_horizontal.round()).collect(),
            sunshine: w.hours.iter().map(|h| if h.sunshine { '1' } else { '0' }).collect(),
        }
        .serialize(s)
    }
}

impl<'de> Deserialize<'de> for WeatherFile {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let f = WeatherOut::deserialize(d)?;
        let n = f.dates.len();
        if f.direct_normal.len() != n || f.diffuse_horizontal.len() != n || f.sunshine.len() != n {
            return Err(serde::de::Error::custom("weather data of unequal lengths"));
        }
        let hours = f
            .dates
            .iter()
            .zip(&f.direct_normal)
            .zip(&f.diffuse_horizontal)
            .zip(f.sunshine.chars())
            .map(|(((&date, &dn), &dh), s)| WeatherHour {
                month: (date / 10000).clamp(1, 12),
                day: (date / 100 % 100).clamp(1, 31),
                hour: (date % 100).clamp(1, 24),
                direct_normal: dn.max(0.0),
                diffuse_horizontal: dh.max(0.0),
                sunshine: s == '1',
            })
            .collect();
        let weather = Weather { place: f.place, latitude: f.latitude, longitude: f.longitude, utc_offset: f.utc_offset, hours, notes: f.notes };
        Ok(Self { file_name: f.file_name, weather: Arc::new(weather) })
    }
}

/// Settings of the year in a room's sun settings.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct YearInputs {
    /// Occupied hours, local standard time.
    pub occupied_from: f64,
    pub occupied_to: f64,
    /// Illuminance for daylight autonomy (lx).
    pub target: f64,
}

impl Default for YearInputs {
    fn default() -> Self {
        Self { occupied_from: 8.0, occupied_to: 18.0, target: 300.0 }
    }
}

/// Everything the year's results depend on.
#[derive(Clone, PartialEq, Debug)]
pub struct YearKey {
    pub scene: Scene,
    pub site: Site,
    pub min_altitude_deg: f64,
    pub inputs: YearInputs,
    pub ground_reflectance: f64,
    pub weather: Option<WeatherFile>,
    pub grid: [f64; 3],
    /// The floor around the room, when daylight comes through doors from next door.
    pub floor: Option<crate::floor::FloorKey>,
}

/// Results of a year.
pub struct YearResults {
    pub key: YearKey,
    /// Hours of direct sun over the year on the workplane.
    pub sun_grid: GridResult,
    /// Daylight autonomy (% of occupied hours) on the workplane; with a weather file.
    pub autonomy_grid: Option<GridResult>,
    /// Per surface patch of the room: hours of sun, and daylight autonomy (%).
    pub patch_sun: Vec<f64>,
    pub patch_autonomy: Vec<f64>,
    /// Per window: opening index, hours of sun over the year and in winter.
    pub windows: Vec<(usize, f64, f64)>,
    /// Hours of sun outdoors, unobstructed, over the year and in winter.
    pub total: f64,
    pub winter_total: f64,
    pub weather: Option<WeatherYear>,
    /// sDA300/50% and ASE1000,250 (0–1).
    pub sda: Option<f64>,
    pub ase: Option<f64>,
    pub seconds: f64,
}

/// A calculation of the year running in the background.
pub struct YearJob {
    pub key: YearKey,
    pub started: Instant,
    result: Arc<Mutex<Option<YearResults>>>,
}

impl YearJob {
    /// Start the calculation; `ctx` is asked to repaint when it ends.
    pub fn start(key: YearKey, prepared: Arc<Prepared>, grid: CalcGrid, floor: Option<Arc<crate::floor::YearFloor>>, ctx: Option<egui::Context>) -> Self {
        let result = Arc::new(Mutex::new(None));
        let (out, k) = (result.clone(), key.clone());
        std::thread::spawn(move || {
            let r = compute(k, &prepared, &grid, floor.as_deref());
            *out.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        Self { key, started: Instant::now(), result }
    }

    /// The results once the calculation has finished.
    pub fn take(&self) -> Option<YearResults> {
        self.result.lock().unwrap_or_else(|p| p.into_inner()).take()
    }
}

/// The calculation itself (also used directly by tests). `floor`: the rooms around, when
/// daylight comes through doors from next door.
pub fn compute(key: YearKey, prepared: &Prepared, grid: &CalcGrid, floor: Option<&crate::floor::YearFloor>) -> YearResults {
    let started = Instant::now();
    let weather = key.weather.as_ref().map(|w| w.weather.as_ref());
    // The sun over the year follows the weather file's place and time zone when there is one.
    let site = match weather {
        Some(w) => Site { latitude: w.latitude, longitude: w.longitude, utc_offset: w.utc_offset, north_deg: key.site.north_deg },
        None => key.site,
    };
    let settings = YearSettings {
        site,
        occupied: (key.inputs.occupied_from, key.inputs.occupied_to),
        target: key.inputs.target,
        ground_reflectance: key.ground_reflectance,
        min_altitude_deg: key.min_altitude_deg,
    };
    let mut index = Vec::new();
    let mut points = Vec::new();
    for j in 0..grid.nv {
        for i in 0..grid.nu {
            if grid.is_active(i, j) {
                index.push(j * grid.nu + i);
                points.push((grid.point(i, j), grid.normal));
            }
        }
    }
    let n = points.len();
    let next = floor.map(crate::floor::YearFloor::next_doors).unwrap_or_default();
    let year = annual::compute_with_next_doors(&key.scene, &next, prepared, points, n, true, &settings, weather, 1e-3);
    let to_grid = |f: &dyn Fn(&PointYear) -> f64| {
        let mut values = vec![f64::NAN; grid.nu * grid.nv];
        for (k, p) in index.iter().zip(&year.points[..n]) {
            values[*k] = f(p);
        }
        let stats = Stats::of(&values);
        GridResult { values, nu: grid.nu, nv: grid.nv, stats }
    };
    let sun_grid = to_grid(&|p| p.sun_hours);
    let autonomy_grid = weather.map(|_| to_grid(&|p| p.autonomy * 100.0));
    let patches = &year.points[n..];
    let patch_sun = patches.iter().map(|p| p.sun_hours).collect();
    let patch_autonomy = patches.iter().map(|p| p.autonomy * 100.0).collect();
    // Windows: hours of sun at their EN 17037 reference points.
    let daylight = calc::daylight::Daylight::new(&key.scene, Default::default());
    let refs = daylight.window_reference_points();
    let steps = annual::year_steps(&site, key.min_altitude_deg, weather);
    let at: Vec<(DVec3, DVec3)> = refs.iter().map(|r| (r.1, r.2)).collect();
    let hours = annual::sun_hours(&daylight, prepared.occluders(), &at, &steps);
    let windows = refs.iter().zip(hours).map(|(r, (h, w))| (r.0, h, w)).collect();
    let plane = &year.points[..n];
    let (sda, ase) = match weather {
        Some(_) => (Some(annual::spatial_autonomy(plane, 0.5)), Some(annual::sun_exposure(plane, 250.0))),
        None => (None, None),
    };
    YearResults {
        key,
        sun_grid,
        autonomy_grid,
        patch_sun,
        patch_autonomy,
        windows,
        total: year.sun_hours,
        winter_total: year.winter_sun_hours,
        weather: year.weather,
        sda,
        ase,
        seconds: started.elapsed().as_secs_f64(),
    }
}

fn verdict(ui: &mut egui::Ui, ok: bool, text: String) {
    let colour = if ok { Color32::from_rgb(40, 140, 60) } else { Color32::from_rgb(190, 60, 40) };
    ui.label(RichText::new(text).color(colour));
}

/// EN 17037 hourly method: the highest level met, if any.
pub fn en17037_level(w: &WeatherYear) -> Option<&'static str> {
    annual::EN17037_LEVELS.iter().zip(&w.en17037).rev().find(|(_, (a, b))| *a >= 0.5 && *b >= 0.5).map(|(l, _)| l.0)
}

/// The results in the panel.
pub fn results_panel(ui: &mut egui::Ui, r: &YearResults, openings: &[crate::openings::OpeningItem]) {
    let with_weather = r.weather.is_some();
    egui::Grid::new("year_results").num_columns(2).striped(true).show(ui, |ui| {
        let mut row = |k: &str, v: String| {
            ui.label(k);
            ui.label(RichText::new(v).monospace());
            ui.end_row();
        };
        let what = if with_weather { "Sunshine outdoors (weather file)" } else { "Sun above the horizon" };
        row(what, format!("{:.0} h ({:.0} h in winter)", r.total, r.winter_total));
        row("Hours of sun, workplane average", format!("{:.0} h", r.sun_grid.stats.avg));
        for &(k, h, w) in &r.windows {
            let share = |x: f64, t: f64| if t > 0.0 { format!(" ({:.0} %)", x / t * 100.0) } else { String::new() };
            row(
                &format!("{} (reference point)", crate::sunlight::window_name(openings, k)),
                format!("{h:.0} h{}, winter {w:.0} h{}", share(h, r.total), share(w, r.winter_total)),
            );
        }
        if let (Some(a), Some(sda), Some(ase)) = (&r.autonomy_grid, r.sda, r.ase) {
            row("Daylight autonomy, workplane average", format!("{:.0} %", a.stats.avg));
            row("sDA (300 lx, 50 % of hours)", format!("{:.0} % of the workplane", sda * 100.0));
            row("ASE (1000 lx, 250 h)", format!("{:.0} % of the workplane", ase * 100.0));
        }
        if let Some(w) = &r.weather {
            for &(k, h) in &w.blinds_closed {
                let share = if w.occupied_hours > 0 { h as f64 / w.occupied_hours as f64 * 100.0 } else { 0.0 };
                row(&format!("Blinds closed, {}", crate::sunlight::window_name(openings, k)), format!("{h} h ({share:.0} % of occupied hours)"));
            }
        }
    });
    if let (Some(sda), Some(ase)) = (r.sda, r.ase) {
        let level = if sda >= SDA_PREFERRED {
            "preferred"
        } else if sda >= SDA_ACCEPTED {
            "nominally accepted"
        } else {
            "below the recommendation"
        };
        verdict(ui, sda >= SDA_ACCEPTED, format!("IES LM-83 sDA: {level} ({:.0} %; 55 % accepted, 75 % preferred)", sda * 100.0));
        verdict(ui, ase <= ASE_LIMIT, format!("IES LM-83 ASE: {:.0} % (at most 10 %)", ase * 100.0));
    }
    if let Some(w) = &r.weather {
        let text = match en17037_level(w) {
            Some(l) => format!("EN 17037 daylight provision, hourly method: {l}"),
            None => "EN 17037 daylight provision, hourly method: not met".to_string(),
        };
        verdict(ui, en17037_level(w).is_some(), text);
        egui::Grid::new("en17037_hourly").num_columns(3).striped(true).show(ui, |ui| {
            ui.label(RichText::new("Level").weak());
            ui.label(RichText::new("target, 50 % of plane").weak());
            ui.label(RichText::new("minimum, 95 % of plane").weak());
            ui.end_row();
            for ((name, t, m), (a, b)) in annual::EN17037_LEVELS.iter().zip(&w.en17037) {
                ui.label(*name);
                ui.label(RichText::new(format!("{t:.0} lx: {:.0} % of hours", a * 100.0)).monospace());
                ui.label(RichText::new(format!("{m:.0} lx: {:.0} % of hours", b * 100.0)).monospace());
                ui.end_row();
            }
        });
        ui.label(RichText::new(format!("Each level needs both for at least half of the {} daylight hours.", w.daylight_hours)).weak().small());
    }
    if let Some(&(_, h, w)) = r.windows.iter().max_by(|a, b| a.1.total_cmp(&b.1))
        && with_weather
        && r.total > 0.0
    {
        let ok = h >= BRE_YEAR * r.total && w >= BRE_WINTER * r.total;
        verdict(
            ui,
            ok,
            format!("BRE 209 guide, best window: {:.0} % of the year's sunlight hours, {:.0} % in winter (25 % and 5 %)", h / r.total * 100.0, w / r.total * 100.0),
        );
    }
    ui.label(RichText::new(format!("Calculated in {:.1} s.", r.seconds)).weak().small());
}

/// Description of the weather file for the panel and report.
pub fn weather_text(w: &WeatherFile) -> String {
    let x = &w.weather;
    let ns = if x.latitude >= 0.0 { "N" } else { "S" };
    let ew = if x.longitude >= 0.0 { "E" } else { "W" };
    format!("{} ({}), {:.2}° {ns} {:.2}° {ew}, UTC{:+}", x.place, w.file_name, x.latitude.abs(), x.longitude.abs(), x.utc_offset)
}

/// Import an EPW weather file into the room's sun settings.
pub fn import_weather(app: &mut crate::app::RGLightApp, path: &std::path::Path) {
    let name = path.file_name().map_or_else(|| path.display().to_string(), |n| n.to_string_lossy().into_owned());
    let text = match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            app.log.push((false, format!("{name}: {e}")));
            return;
        }
    };
    match annual::parse_epw(&text) {
        Ok(w) => {
            app.log.push((true, format!("Imported weather file {name}: {}, {} hours", w.place, w.hours.len())));
            for n in &w.notes {
                app.log.push((false, format!("{name}: {n}")));
            }
            app.room.sun.weather = Some(WeatherFile { file_name: name, weather: Arc::new(w) });
        }
        Err(e) => app.log.push((false, format!("{name}: {e}"))),
    }
}

/// The year in the sunlight panel: weather file, settings, calculation and results.
pub fn year_panel(ui: &mut egui::Ui, app: &mut crate::app::RGLightApp) {
    ui.label(RichText::new("Over a year").strong());
    let s = &mut app.room.sun;
    match &s.weather {
        Some(w) => {
            ui.label(RichText::new(format!("Weather: {}", weather_text(w))).small());
            for n in &w.weather.notes {
                ui.label(RichText::new(n).weak().small());
            }
            let (dlat, dlon) = (w.weather.latitude - s.latitude, w.weather.longitude - s.longitude);
            if dlat.abs() > 1.0 || dlon.abs() > 1.0 {
                ui.label(
                    RichText::new("The weather file is for another place than the one chosen for sunlight; the year follows the weather file.")
                        .color(Color32::from_rgb(230, 170, 40))
                        .small(),
                );
            }
        }
        None => {
            ui.label(
                RichText::new(format!(
                    "Without weather, hours of sun follow the sun's path as if every day were clear. For daylight autonomy and the EN 17037 hourly method, import an hourly weather file (EPW, free from {WEATHER_SOURCES})."
                ))
                .weak()
                .small(),
            );
        }
    }
    ui.horizontal(|ui| {
        if ui.button("Import weather file (EPW)…").clicked()
            && let Some(path) = rfd::FileDialog::new().set_title("Import a weather file").add_filter("EnergyPlus weather (EPW)", &["epw", "EPW"]).pick_file()
        {
            import_weather(app, &path);
        }
        if app.room.sun.weather.is_some() && ui.button("Remove weather").clicked() {
            app.room.sun.weather = None;
        }
    });
    let s = &mut app.room.sun;
    if s.weather.is_some() {
        egui::Grid::new("year_settings").num_columns(2).show(ui, |ui| {
            ui.label("Occupied hours");
            ui.horizontal(|ui| {
                let y = &mut s.annual;
                ui.add(egui::DragValue::new(&mut y.occupied_from).range(0.0..=23.0).speed(0.25).suffix(" h"));
                ui.label("to");
                ui.add(egui::DragValue::new(&mut y.occupied_to).range(1.0..=24.0).speed(0.25).suffix(" h"));
                if y.occupied_to <= y.occupied_from {
                    y.occupied_to = (y.occupied_from + 1.0).min(24.0);
                }
            })
            .response
            .on_hover_text("Local standard time, every day of the year (IES LM-83 uses 8 to 18 h)");
            ui.end_row();
            ui.label("Daylight autonomy target");
            ui.add(egui::DragValue::new(&mut s.annual.target).range(10.0..=5000.0).speed(5.0).suffix(" lx"));
            ui.end_row();
        });
    }
    if !app.year_wanted {
        if ui.button("Calculate the year").on_hover_text("Takes a few seconds; afterwards it updates by itself when the room changes").clicked() {
            app.year_wanted = true;
            app.recalculate_now();
        }
        return;
    }
    if let Some(j) = &app.year_job {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(format!("Calculating the year… {:.0} s", j.started.elapsed().as_secs_f64()));
        });
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
    }
    let current = app.year_current();
    let Some(r) = &app.year else { return };
    if !current {
        ui.label(RichText::new("These results are for earlier settings.").color(Color32::from_rgb(230, 170, 40)).small());
    }
    results_panel(ui, r, &app.room.openings);
    let has_autonomy = r.autonomy_grid.is_some();
    ui.horizontal(|ui| {
        if app.layer != crate::app::Layer::SunYear && ui.small_button("Show hours of sun").clicked() {
            app.layer = crate::app::Layer::SunYear;
        }
        if has_autonomy && app.layer != crate::app::Layer::Autonomy && ui.small_button("Show daylight autonomy").clicked() {
            app.layer = crate::app::Layer::Autonomy;
        }
    });
}

/// A year of clear days (sun and sky from the clear-sky model), for tests.
#[cfg(test)]
pub fn clear_weather(latitude: f64, longitude: f64, utc_offset: f64) -> WeatherFile {
    let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let mut hours = Vec::new();
    for (m, &dd) in days.iter().enumerate() {
        for d in 1..=dd {
            for h in 1..=24u32 {
                let p = calc::sun::position(latitude, longitude, 2026, m as u32 + 1, d, h as f64 - 0.5 - utc_offset);
                let (dn, dh) = calc::sun::SkyCondition::Clear.outdoor(p.altitude_deg);
                hours.push(WeatherHour { month: m as u32 + 1, day: d, hour: h, direct_normal: dn.round(), diffuse_horizontal: dh.round(), sunshine: dn > 15000.0 });
            }
        }
    }
    let weather = Weather { place: "Clear town".into(), latitude, longitude, utc_offset, hours, notes: vec![] };
    WeatherFile { file_name: "clear.epw".into(), weather: Arc::new(weather) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_weather_file_survives_saving_and_reading() {
        let hours = (0..8760u32)
            .map(|k| WeatherHour { month: 1 + k / 744 % 12, day: 1 + k / 24 % 28, hour: 1 + k % 24, direct_normal: (k % 7) as f64 * 1000.0, diffuse_horizontal: 500.0, sunshine: k % 3 == 0 })
            .collect();
        let w = WeatherFile {
            file_name: "x.epw".into(),
            weather: Arc::new(Weather { place: "X".into(), latitude: 1.5, longitude: -2.0, utc_offset: 3.0, hours, notes: vec!["n".into()] }),
        };
        let text = serde_json::to_string(&w).unwrap();
        let back: WeatherFile = serde_json::from_str(&text).unwrap();
        assert_eq!(back, w);
        assert!(!Arc::ptr_eq(&back.weather, &w.weather));
    }
}
