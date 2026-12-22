//! Sunlight at a chosen place, date and time: the settings the user edits, the panel,
//! and the results of the calculation.

use calc::daylight::{Daylight, Moment, MomentSolution, Sky};
use calc::radiosity::{Occluders, Prepared};
use calc::CalcGrid;
use glam::DVec3;
use rayon::prelude::*;
use calc::sun::{self, SkyCondition, SunPosition};
use calc::GridResult;
use eframe::egui::{self, RichText};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Sky outdoors at the chosen moment.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SunSky {
    #[default]
    Clear,
    PartlyCloudy,
    Overcast,
}

impl SunSky {
    pub const ALL: [SunSky; 3] = [SunSky::Clear, SunSky::PartlyCloudy, SunSky::Overcast];

    fn condition(self) -> SkyCondition {
        match self {
            SunSky::Clear => SkyCondition::Clear,
            SunSky::PartlyCloudy => SkyCondition::PartlyCloudy,
            SunSky::Overcast => SkyCondition::Overcast,
        }
    }

    pub fn name(self) -> &'static str {
        self.condition().name()
    }
}

/// How the sky's light is spread over the sky at the chosen moment.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum SkyModel {
    /// Perez all-weather sky, from the sun's position and the sky's light: the glow round
    /// the sun and the bright horizon change with how clear the sky is.
    #[default]
    Perez,
    /// One of the 15 CIE standard general skies (ISO 15469), by type.
    Cie(u8),
    /// Before version 0.4: a uniform sky, or the CIE overcast sky when overcast.
    Simple,
}

impl SkyModel {
    pub fn all() -> Vec<SkyModel> {
        let mut v = vec![SkyModel::Perez];
        v.extend((1..=15).map(SkyModel::Cie));
        v.push(SkyModel::Simple);
        v
    }

    pub fn name(self) -> String {
        match self {
            SkyModel::Perez => "Perez all-weather sky".into(),
            SkyModel::Cie(k) => format!("CIE standard sky {k}: {}", calc::sky::CIE_NAMES[(k.clamp(1, 15) - 1) as usize]),
            SkyModel::Simple => "Uniform sky (CIE overcast when overcast)".into(),
        }
    }

    pub fn short_name(self) -> String {
        match self {
            SkyModel::Perez => "Perez all-weather sky".into(),
            SkyModel::Cie(k) => format!("CIE standard sky type {k}"),
            SkyModel::Simple => "Uniform sky".into(),
        }
    }

    /// The sky for the calculation.
    pub fn sky(self, sun: Option<DVec3>, overcast: bool, direct_normal: f64, diffuse_horizontal: f64) -> Sky {
        match (self, sun) {
            (SkyModel::Simple, _) | (_, None) => {
                if overcast { Sky::CieOvercast } else { Sky::Uniform }
            }
            (SkyModel::Perez, Some(s)) => Sky::perez(s, direct_normal, diffuse_horizontal),
            (SkyModel::Cie(k), Some(s)) => Sky::cie(k.clamp(1, 15) as usize, s),
        }
    }
}

/// A city with its standard time zone (hours ahead of UTC, without daylight saving).
pub struct Place {
    pub name: &'static str,
    pub latitude: f64,
    pub longitude: f64,
    pub utc_offset: f64,
}

const fn place(name: &'static str, latitude: f64, longitude: f64, utc_offset: f64) -> Place {
    Place { name, latitude, longitude, utc_offset }
}

pub const PLACES: &[Place] = &[
    place("Adelaide", -34.93, 138.60, 9.5),
    place("Auckland", -36.85, 174.76, 12.0),
    place("Brisbane", -27.47, 153.03, 10.0),
    place("Darwin", -12.46, 130.84, 9.5),
    place("Hobart", -42.88, 147.33, 10.0),
    place("Melbourne", -37.81, 144.96, 10.0),
    place("Perth", -31.95, 115.86, 8.0),
    place("Sydney", -33.87, 151.21, 10.0),
    place("Wellington", -41.29, 174.78, 12.0),
    place("Singapore", 1.35, 103.82, 8.0),
    place("Hong Kong", 22.32, 114.17, 8.0),
    place("Tokyo", 35.68, 139.69, 9.0),
    place("Dubai", 25.20, 55.27, 4.0),
    place("Johannesburg", -26.20, 28.05, 2.0),
    place("London", 51.51, -0.13, 0.0),
    place("Paris", 48.86, 2.35, 1.0),
    place("Berlin", 52.52, 13.40, 1.0),
    place("Rome", 41.90, 12.50, 1.0),
    place("Stockholm", 59.33, 18.07, 1.0),
    place("New York", 40.71, -74.01, -5.0),
    place("Chicago", 41.88, -87.63, -6.0),
    place("Los Angeles", 34.05, -118.24, -8.0),
    place("Vancouver", 49.28, -123.12, -8.0),
    place("São Paulo", -23.55, -46.63, -3.0),
];

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct SunInputs {
    /// Calculate sunlight (it costs about as much as the daylight factor).
    pub enabled: bool,
    /// Name of the place, for display; "" when the coordinates were typed in.
    pub place: String,
    /// Degrees, north and east positive.
    pub latitude: f64,
    pub longitude: f64,
    /// Clock time zone, hours ahead of UTC (add 1 for daylight saving).
    pub utc_offset: f64,
    pub year: i32,
    pub month: u32,
    pub day: u32,
    /// Local clock time, hours after midnight.
    pub hour: f64,
    /// Direction of north on the plan, clockwise from straight up.
    pub north_deg: f64,
    pub sky: SunSky,
    /// How the sky's light is spread over the sky.
    pub sky_model: SkyModel,
    /// Sun lower than this is not counted in the hours of sun (degrees). EN 17037 sets a
    /// minimum altitude that depends on the latitude.
    pub min_altitude_deg: f64,
    /// Settings of the year's calculation.
    pub annual: crate::year::YearInputs,
    /// Hourly weather for the year (daylight autonomy).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather: Option<crate::year::WeatherFile>,
    /// Blinds at the chosen moment.
    pub blinds: BlindMode,
}

/// How the blinds are at the chosen moment.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum BlindMode {
    #[default]
    Open,
    Closed,
    /// Closed by the IES LM-83 rule: while more than 2 % of the workplane gets over 1000 lx of direct sun.
    Automatic,
}

impl BlindMode {
    pub fn name(self) -> &'static str {
        match self {
            BlindMode::Open => "Open",
            BlindMode::Closed => "Closed",
            BlindMode::Automatic => "Automatic",
        }
    }
}

impl Default for SunInputs {
    fn default() -> Self {
        Self {
            enabled: false,
            place: "Sydney".into(),
            latitude: -33.87,
            longitude: 151.21,
            utc_offset: 10.0,
            year: 2026,
            month: 6,
            day: 21,
            hour: 12.0,
            north_deg: 0.0,
            sky: SunSky::Clear,
            sky_model: SkyModel::Perez,
            min_altitude_deg: 0.0,
            annual: Default::default(),
            weather: None,
            blinds: BlindMode::Open,
        }
    }
}

impl SunInputs {
    pub fn position(&self) -> SunPosition {
        sun::position(self.latitude, self.longitude, self.year, self.month, self.day, self.hour - self.utc_offset)
    }

    pub fn sunrise_sunset(&self) -> Option<(f64, f64)> {
        sun::sunrise_sunset(self.latitude, self.longitude, self.year, self.month, self.day, self.utc_offset)
    }

    /// The moment for the calculation: the light from the chosen sky, spread over the sky by
    /// the chosen sky model.
    pub fn moment(&self, ground_reflectance: f64) -> Moment {
        let p = self.position();
        let (direct_normal, diffuse_horizontal) = self.sky.condition().outdoor(p.altitude_deg);
        let sun = (p.altitude_deg > 0.0).then(|| sun::direction(&p, self.north_deg));
        Moment {
            sun,
            direct_normal,
            diffuse_horizontal,
            sky: self.sky_model.sky(sun, self.sky == SunSky::Overcast, direct_normal, diffuse_horizontal),
            ground_reflectance,
        }
    }

    /// The sun through the chosen day, every 5 minutes, for the hours of sun.
    pub fn day_steps(&self) -> Vec<(glam::DVec3, f64)> {
        sun::day_steps(
            self.latitude,
            self.longitude,
            self.year,
            self.month,
            self.day,
            self.utc_offset,
            self.north_deg,
            SUN_HOURS_STEP_MIN,
            self.min_altitude_deg,
        )
    }

    /// Whether the date is in the period EN 17037 assesses exposure to sunlight in:
    /// 1 February to 21 March, or 1 August to 21 September south of the equator.
    pub fn in_exposure_period(&self) -> bool {
        let (m0, m1) = if self.latitude >= 0.0 { (2, 3) } else { (8, 9) };
        self.month == m0 || (self.month == m1 && self.day <= 21)
    }

    pub fn date_text(&self) -> String {
        format!("{} {} {}", self.day, MONTHS[(self.month.clamp(1, 12) - 1) as usize], self.year)
    }

    pub fn place_text(&self) -> String {
        let ns = if self.latitude >= 0.0 { "N" } else { "S" };
        let ew = if self.longitude >= 0.0 { "E" } else { "W" };
        let coords = format!("{:.2}° {ns}, {:.2}° {ew}", self.latitude.abs(), self.longitude.abs());
        if self.place.is_empty() { coords } else { format!("{} ({coords})", self.place) }
    }
}

/// Clock time as h:mm.
pub fn clock(hour: f64) -> String {
    let m = (hour.rem_euclid(24.0) * 60.0).round() as i64 % 1440;
    format!("{}:{:02}", m / 60, m % 60)
}

/// "UTC+10", "UTC−3:30".
pub fn zone(offset: f64) -> String {
    let sign = if offset < 0.0 { "−" } else { "+" };
    let m = (offset.abs() * 60.0).round() as i64;
    if m % 60 == 0 { format!("UTC{sign}{}", m / 60) } else { format!("UTC{sign}{}:{:02}", m / 60, m % 60) }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Step of the hours-of-sun count (minutes).
pub const SUN_HOURS_STEP_MIN: f64 = 5.0;

/// EN 17037 exposure to sunlight: hours of sun at a window's reference point on the
/// chosen day for the minimum, medium and high levels. Entered from memory: check them.
pub const EXPOSURE_TARGETS: [(&str, f64); 3] = [("minimum", 1.5), ("medium", 3.0), ("high", 4.0)];

/// Hours of direct sun over the chosen day.
pub struct SunHours {
    /// Hours of sun on the workplane grid.
    pub grid: GridResult,
    /// Hours of sun on each surface patch of the room (in the order of the prepared patches).
    pub patches: Vec<f64>,
    /// Each window's hours of sun at its EN 17037 reference point, by opening index.
    pub windows: Vec<(usize, f64)>,
    /// Hours with the sun above the minimum altitude (outdoors, unobstructed).
    pub day_hours: f64,
    daylight: Daylight,
    /// The rooms next door's windows and rooflights, seen through doors.
    borrowed: Vec<calc::daylight::Borrowed>,
    steps: Vec<(DVec3, f64)>,
    occluders: Option<Occluders>,
}

impl SunHours {
    pub fn new(daylight: Daylight, borrowed: Vec<calc::daylight::Borrowed>, prepared: &Prepared, grid: &CalcGrid, s: &SunInputs) -> Self {
        let steps = s.day_steps();
        let occluders = prepared.occluders().cloned();
        let occ = occluders.as_ref();
        let grid_result = calc::daylight::compute_sun_hours_grid_with(grid, &daylight, &borrowed, occ, &steps);
        let patches = prepared
            .patches
            .par_iter()
            .map(|p| {
                if matches!(p.surface, calc::radiosity::Surface::Opening(_)) { 0.0 } else { daylight.sun_hours_with(&borrowed, p.centre + p.normal * 1e-6, p.normal, &steps, occ) }
            })
            .collect();
        let windows = daylight.window_reference_points().into_iter().map(|(k, p, n)| (k, daylight.sun_hours_at(p, n, &steps, occ))).collect();
        let day_hours = steps.iter().fold(0.0, |sum, x| sum + x.1);
        Self { grid: grid_result, patches, windows, day_hours, daylight, borrowed, steps, occluders }
    }

    /// Hours of sun at a point on a surface facing `normal`.
    pub fn at(&self, point: DVec3, normal: DVec3) -> f64 {
        self.daylight.sun_hours_with(&self.borrowed, point, normal, &self.steps, self.occluders.as_ref())
    }

    /// The best window's hours: EN 17037 asks that at least one window reaches the target.
    pub fn best_window(&self) -> Option<f64> {
        self.windows.iter().map(|w| w.1).reduce(f64::max)
    }
}

/// Sunlight results at the chosen moment.
pub struct SunResults {
    pub solution: Arc<MomentSolution>,
    /// Sun, sky and reflected light (lx) on the workplane grid.
    pub grid: GridResult,
    /// Share of the workplane points in direct sun (0–1).
    pub sunlit: f64,
    pub max_sun: f64,
    pub position: SunPosition,
    /// Openings (scene indices) with their blinds closed.
    pub closed: Vec<usize>,
}

impl SunResults {
    pub fn new(solution: Arc<MomentSolution>, grid: GridResult, sun_grid: &GridResult, position: SunPosition, closed: Vec<usize>) -> Self {
        let v: Vec<f64> = sun_grid.values.iter().copied().filter(|x| x.is_finite()).collect();
        let sunlit = if v.is_empty() { 0.0 } else { v.iter().filter(|&&x| x > 1e-6).count() as f64 / v.len() as f64 };
        let max_sun = v.iter().copied().fold(0.0, f64::max);
        Self { solution, grid, sunlit, max_sun, position, closed }
    }
}

/// The hours-of-sun results under the sunlight settings: the workplane, each window's
/// reference point and the EN 17037 exposure to sunlight.
pub fn sun_hours_panel(ui: &mut egui::Ui, h: &SunHours, openings: &[crate::openings::OpeningItem], s: &SunInputs) {
    let st = &h.grid.stats;
    egui::Grid::new("sun_hours").num_columns(2).striped(true).show(ui, |ui| {
        let mut row = |k: &str, v: String| {
            ui.label(k);
            ui.label(RichText::new(v).monospace());
            ui.end_row();
        };
        row("Sun above the horizon", format!("{:.1} h", h.day_hours));
        row("Workplane average", format!("{:.1} h", st.avg));
        row("Workplane maximum", format!("{:.1} h", st.max));
        for &(k, hours) in &h.windows {
            row(&format!("{} (reference point)", window_name(openings, k)), format!("{hours:.1} h"));
        }
    });
    let Some(best) = h.best_window() else {
        ui.label(RichText::new("No windows: EN 17037 exposure to sunlight is assessed at windows.").weak().small());
        return;
    };
    let level = EXPOSURE_TARGETS.iter().rev().find(|t| best + 1e-9 >= t.1).map(|t| t.0);
    let text = match level {
        Some(l) => format!("EN 17037 exposure to sunlight: {l} ({best:.1} h at the best window)"),
        None => format!("EN 17037 exposure to sunlight: not met ({best:.1} h; the minimum is 1.5 h)"),
    };
    let colour = if level.is_some() { egui::Color32::from_rgb(40, 140, 60) } else { egui::Color32::from_rgb(190, 60, 40) };
    ui.label(RichText::new(text).color(colour));
    if !s.in_exposure_period() {
        let period = if s.latitude >= 0.0 { "1 February to 21 March" } else { "1 August to 21 September" };
        ui.label(RichText::new(format!("EN 17037 uses a day from {period}: choose one for the check.")).weak().small());
    }
}

/// A window as the openings list names it ("Window 2").
pub fn window_name(openings: &[crate::openings::OpeningItem], k: usize) -> String {
    format!("{} {}", openings.get(k).map_or("Window", |o| o.name.as_str()), k + 1)
}

/// The sun settings in the project panel.
pub fn sun_panel(ui: &mut egui::Ui, s: &mut SunInputs, has_blinds: bool) {
    ui.checkbox(&mut s.enabled, "Calculate sunlight");
    if !s.enabled {
        return;
    }
    egui::Grid::new("sun_settings").num_columns(2).show(ui, |ui| {
        ui.label("Place");
        egui::ComboBox::from_id_salt("sun_place")
            .selected_text(if s.place.is_empty() { "Custom" } else { s.place.as_str() })
            .height(320.0)
            .show_ui(ui, |ui| {
                for p in PLACES {
                    if ui.selectable_label(s.place == p.name, p.name).clicked() {
                        s.place = p.name.into();
                        s.latitude = p.latitude;
                        s.longitude = p.longitude;
                        s.utc_offset = p.utc_offset;
                    }
                }
            });
        ui.end_row();
        let coord = |ui: &mut egui::Ui, label: &str, v: &mut f64, max: f64| {
            ui.label(label);
            ui.add(egui::DragValue::new(v).range(-max..=max).speed(0.05).max_decimals(2).suffix("°"));
            ui.end_row();
        };
        let (mut lat, mut lon) = (s.latitude, s.longitude);
        coord(ui, "Latitude (+N)", &mut lat, 89.9);
        coord(ui, "Longitude (+E)", &mut lon, 180.0);
        if lat != s.latitude || lon != s.longitude {
            s.latitude = lat;
            s.longitude = lon;
            s.place.clear();
        }
        ui.label("Time zone");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut s.utc_offset).range(-12.0..=14.0).speed(0.05).fixed_decimals(1).prefix("UTC "));
            ui.label(RichText::new("+1 h in daylight saving").weak().small());
        });
        ui.end_row();
        ui.label("Date");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut s.day).range(1..=days_in_month(s.year, s.month)));
            egui::ComboBox::from_id_salt("sun_month").width(60.0).selected_text(MONTHS[(s.month.clamp(1, 12) - 1) as usize]).show_ui(ui, |ui| {
                for (k, m) in MONTHS.iter().enumerate() {
                    ui.selectable_value(&mut s.month, k as u32 + 1, *m);
                }
            });
            ui.add(egui::DragValue::new(&mut s.year).range(1900..=2100));
        });
        s.day = s.day.min(days_in_month(s.year, s.month));
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            let north = s.latitude >= 0.0;
            for (name, m, d) in [("Mar eq.", 3, 20), (if north { "Summer" } else { "Winter" }, 6, 21), ("Sep eq.", 9, 22), (if north { "Winter" } else { "Summer" }, 12, 21)] {
                if ui.small_button(name).on_hover_text(format!("{d} {}", MONTHS[m as usize - 1])).clicked() {
                    s.month = m;
                    s.day = d;
                }
            }
        });
        ui.end_row();
        ui.label("Time");
        ui.horizontal(|ui| {
            let mut minutes = (s.hour * 60.0).round();
            let r = ui.add(egui::Slider::new(&mut minutes, 0.0..=1435.0).step_by(5.0).show_value(false));
            if r.changed() {
                s.hour = minutes / 60.0;
            }
            ui.label(RichText::new(clock(s.hour)).monospace());
        });
        ui.end_row();
        ui.label("North");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut s.north_deg).range(-360.0..=360.0).speed(0.5).suffix("°").max_decimals(1));
            ui.label(RichText::new("clockwise from plan up").weak().small());
        });
        ui.end_row();
        ui.label("Ignore sun below");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut s.min_altitude_deg).range(0.0..=45.0).speed(0.1).suffix("°").max_decimals(1));
            ui.label(RichText::new("for the hours of sun; EN 17037 gives a value for your latitude").weak().small());
        });
        ui.end_row();
        ui.label("Sky");
        egui::ComboBox::from_id_salt("sun_sky").selected_text(s.sky.name()).show_ui(ui, |ui| {
            for k in SunSky::ALL {
                ui.selectable_value(&mut s.sky, k, k.name());
            }
        });
        ui.end_row();
        ui.label("Sky model");
        egui::ComboBox::from_id_salt("sun_sky_model").width(220.0).selected_text(s.sky_model.short_name()).show_ui(ui, |ui| {
            for m in SkyModel::all() {
                ui.selectable_value(&mut s.sky_model, m, m.name());
            }
        })
        .response
        .on_hover_text("How the sky's light is spread over the sky. Perez follows the sky above from how clear it is; a CIE standard sky is one of 15 fixed types, from overcast to clear. The year's calculation always uses Perez.");
        ui.end_row();
        if has_blinds {
            ui.label("Blinds");
            ui.horizontal(|ui| {
                for m in [BlindMode::Open, BlindMode::Closed, BlindMode::Automatic] {
                    let r = ui.selectable_value(&mut s.blinds, m, m.name());
                    if m == BlindMode::Automatic {
                        r.on_hover_text("Closed while more than 2 % of the workplane gets over 1000 lx of direct sun (IES LM-83)");
                    }
                }
            });
            ui.end_row();
        }
    });
    let p = s.position();
    let mut line = if p.altitude_deg > 0.0 {
        format!("Sun {:.1}° high, bearing {:.0}° from north", p.altitude_deg, p.azimuth_deg)
    } else {
        "The sun is below the horizon".to_string()
    };
    match s.sunrise_sunset() {
        Some((rise, set)) => line += &format!(" · sunrise {} · sunset {}", clock(rise), clock(set)),
        None if p.altitude_deg > 0.0 => line += " · no sunset today",
        None => line += " · no sunrise today",
    }
    ui.label(RichText::new(line).small());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_and_zone_text() {
        assert_eq!(clock(13.5), "13:30");
        assert_eq!(clock(23.999), "0:00");
        assert_eq!(zone(10.0), "UTC+10");
        assert_eq!(zone(-3.5), "UTC−3:30");
    }

    #[test]
    fn moment_at_night_has_no_light() {
        let s = SunInputs { hour: 0.0, ..Default::default() };
        let m = s.moment(0.2);
        assert!(m.sun.is_none());
        assert_eq!((m.direct_normal, m.diffuse_horizontal), (0.0, 0.0));
    }

    #[test]
    fn winter_noon_in_sydney_is_low_in_the_north() {
        let s = SunInputs::default();
        let p = s.position();
        // 90 − 33.87 − 23.44 ≈ 32.7° at solar noon, which is near 12:00 in Sydney.
        assert!((p.altitude_deg - 32.7).abs() < 0.3, "{p:?}");
        assert!(p.azimuth_deg < 5.0 || p.azimuth_deg > 355.0, "{p:?}");
        let m = s.moment(0.2);
        let d = m.sun.unwrap();
        assert!(d.y > 0.8 && d.z > 0.5, "{d:?}");
        assert!(m.direct_normal > 50_000.0);
    }

    #[test]
    fn exposure_period_follows_the_hemisphere() {
        let mut s = SunInputs { latitude: 51.5, month: 3, day: 21, ..Default::default() };
        assert!(s.in_exposure_period());
        s.day = 22;
        assert!(!s.in_exposure_period());
        s.latitude = -33.9;
        assert!(!s.in_exposure_period());
        s.month = 8;
        s.day = 15;
        assert!(s.in_exposure_period());
    }

    #[test]
    fn day_limits_follow_the_month() {
        assert_eq!(days_in_month(2028, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
    }
}
