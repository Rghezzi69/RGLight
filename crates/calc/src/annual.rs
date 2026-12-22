//! A year of daylight. Hours of sun over the year from the sun's path alone, and, with an
//! hourly weather file (EnergyPlus EPW), the illuminance in every hour: daylight autonomy
//! (IES LM-83 sDA and ASE) and the EN 17037 hourly method.
//!
//! Hourly illuminance uses daylight coefficients. Each point has its daylight factor under
//! a uniform and under a CIE overcast sky, and its share of the light from the ground, all
//! with inter-reflection. Direct sun is found exactly for every hour; the sun's light
//! reflected inside the room is found for the sun at the corners of a grid on the sky
//! (every 10° of altitude and 15° of azimuth) and interpolated between them.

use crate::daylight::{self, Daylight, DaylightSettings, Sky, OUTDOOR};
use crate::sky::NODES;
use std::f64::consts::PI;
use crate::floor::NextDoor;
use crate::radiosity::{Prepared, RadiositySolution, Scene, Surface};
use crate::sun;
use glam::DVec3;
use rayon::prelude::*;
use std::collections::HashMap;

/// Luminous efficacy (lm/W) used when a weather file gives irradiance but no illuminance.
pub const DIRECT_EFFICACY: f64 = 93.0;
pub const DIFFUSE_EFFICACY: f64 = 120.0;
/// Direct normal irradiance (W/m²) above which the sun counts as shining (WMO).
pub const SUNSHINE_THRESHOLD: f64 = 120.0;
/// Spacing of the grid on the sky the sun's reflected light is found on.
const BIN_ALTITUDE_DEG: f64 = 10.0;
const BIN_AZIMUTH_DEG: f64 = 15.0;

/// One hour of a weather file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WeatherHour {
    pub month: u32,
    pub day: u32,
    /// Hour ending, 1–24, local standard time.
    pub hour: u32,
    /// Direct normal illuminance of the sun (lx).
    pub direct_normal: f64,
    /// Diffuse horizontal illuminance of the sky (lx).
    pub diffuse_horizontal: f64,
    /// The sun shines (direct normal irradiance of at least 120 W/m²).
    pub sunshine: bool,
}

/// An hourly weather file.
#[derive(Clone, Debug, PartialEq)]
pub struct Weather {
    pub place: String,
    pub latitude: f64,
    pub longitude: f64,
    /// Standard time zone, hours ahead of UTC.
    pub utc_offset: f64,
    pub hours: Vec<WeatherHour>,
    /// Remarks on the file, such as illuminance derived from irradiance.
    pub notes: Vec<String>,
}

/// Read an EnergyPlus weather file (EPW).
pub fn parse_epw(text: &str) -> Result<Weather, String> {
    let text = text.trim_start_matches('\u{feff}');
    let first = text.lines().next().ok_or("the file is empty")?;
    let f: Vec<&str> = first.split(',').map(str::trim).collect();
    if f.first().map(|s| s.to_ascii_uppercase()) != Some("LOCATION".into()) || f.len() < 9 {
        return Err("not an EPW weather file: it does not start with a LOCATION line".into());
    }
    let num = |s: &str, what: &str| s.parse::<f64>().map_err(|_| format!("the LOCATION line has no valid {what}"));
    let latitude = num(f[6], "latitude")?;
    let longitude = num(f[7], "longitude")?;
    let utc_offset = num(f[8], "time zone")?;
    if latitude.abs() > 90.0 || longitude.abs() > 180.0 || utc_offset.abs() > 14.0 {
        return Err("the LOCATION line has a latitude, longitude or time zone out of range".into());
    }
    let place = f[1..4].iter().filter(|s| !s.is_empty() && **s != "-").copied().collect::<Vec<_>>().join(", ");
    let (mut hours, mut derived) = (Vec::new(), 0usize);
    for line in text.lines().skip(8) {
        let v: Vec<&str> = line.split(',').map(str::trim).collect();
        if v.len() < 19 {
            continue;
        }
        let int = |k: usize| v[k].parse::<u32>().ok();
        let (Some(month), Some(day), Some(hour)) = (int(1), int(2), int(3)) else { continue };
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) || !(1..=24).contains(&hour) {
            continue;
        }
        // Missing values are 9999 (radiation) and 999999 (illuminance).
        let value = |k: usize, missing: f64| v[k].parse::<f64>().ok().filter(|x| x.is_finite() && *x >= 0.0 && *x < missing);
        let dn_w = value(14, 9999.0).unwrap_or(0.0);
        let dh_w = value(15, 9999.0).unwrap_or(0.0);
        let mut lux = |k: usize, watts: f64, efficacy: f64| match value(k, 999_900.0) {
            Some(x) if x > 0.0 || watts == 0.0 => x,
            _ => {
                if watts > 0.0 {
                    derived += 1;
                }
                watts * efficacy
            }
        };
        let direct_normal = lux(17, dn_w, DIRECT_EFFICACY);
        let diffuse_horizontal = lux(18, dh_w, DIFFUSE_EFFICACY);
        hours.push(WeatherHour { month, day, hour, direct_normal, diffuse_horizontal, sunshine: dn_w >= SUNSHINE_THRESHOLD });
    }
    if !(8760..=8784).contains(&hours.len()) {
        return Err(format!("expected a year of hourly data (8760 hours), found {} hours", hours.len()));
    }
    let mut notes = Vec::new();
    if derived > 0 {
        notes.push(format!(
            "{derived} hours give irradiance but no illuminance; illuminance was taken as {DIRECT_EFFICACY:.0} lm/W (sun) and {DIFFUSE_EFFICACY:.0} lm/W (sky)"
        ));
    }
    Ok(Weather { place, latitude, longitude, utc_offset, hours, notes })
}

/// Where the sun is, in room coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Site {
    pub latitude: f64,
    pub longitude: f64,
    /// Standard time zone, hours ahead of UTC.
    pub utc_offset: f64,
    /// Direction of north on the plan, clockwise from straight up.
    pub north_deg: f64,
}

/// Settings of the year's calculation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct YearSettings {
    pub site: Site,
    /// Occupied hours, local standard time (from, to), e.g. 8–18.
    pub occupied: (f64, f64),
    /// Illuminance for daylight autonomy (lx).
    pub target: f64,
    pub ground_reflectance: f64,
    /// Sun lower than this is not counted in the hours of sun (degrees).
    pub min_altitude_deg: f64,
}

/// The sky in one hour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HourSky {
    /// Towards the sun at the middle of the hour; None when it is below the horizon.
    pub sun: Option<DVec3>,
    pub direct_normal: f64,
    pub diffuse_horizontal: f64,
    /// A sunny hour (uniform sky); otherwise CIE overcast.
    pub sunshine: bool,
}

/// Day of the year 1–365 (366) for a date.
fn day_of_year(month: u32, day: u32, leap: bool) -> u32 {
    const START: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
    START[(month - 1) as usize] + day + u32::from(leap && month > 2)
}

/// Winter half of the year as BRE 209 has it: 21 September to 21 March in the north,
/// 21 March to 21 September in the south.
fn in_winter(month: u32, day: u32, latitude: f64) -> bool {
    let d = day_of_year(month, day, false);
    let north_winter = d >= 264 || d <= 80;
    if latitude >= 0.0 { north_winter } else { !north_winter }
}

/// Steps of 20 minutes through a year with the sun up: direction, hours, whether the sun
/// shines, and whether it is in winter. Without a weather file the sun always shines.
pub fn year_steps(site: &Site, min_altitude_deg: f64, weather: Option<&Weather>) -> Vec<(DVec3, f64, bool, bool)> {
    const SUB: [f64; 3] = [5.0 / 6.0, 0.5, 1.0 / 6.0];
    let hours: Vec<(u32, u32, u32, bool)> = match weather {
        Some(w) => w.hours.iter().map(|h| (h.month, h.day, h.hour, h.sunshine)).collect(),
        None => (1..=12u32)
            .flat_map(|m| {
                let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][(m - 1) as usize];
                (1..=days).flat_map(move |d| (1..=24u32).map(move |h| (m, d, h, true)))
            })
            .collect(),
    };
    let leap = hours.len() > 8760;
    let year = if leap { 2024 } else { 2026 };
    hours
        .par_iter()
        .flat_map_iter(|&(m, d, h, sunshine)| {
            let winter = in_winter(m, d, site.latitude);
            SUB.iter().filter_map(move |back| {
                let p = sun::position(site.latitude, site.longitude, year, m, d, h as f64 - back - site.utc_offset);
                (p.altitude_deg > min_altitude_deg.max(0.0)).then(|| (sun::direction(&p, site.north_deg), 1.0 / 3.0, sunshine, winter))
            })
        })
        .collect()
}

/// The sky in each hour of a weather file, at the middle of the hour.
pub fn hour_skies(site: &Site, weather: &Weather) -> Vec<HourSky> {
    let year = if weather.hours.len() > 8760 { 2024 } else { 2026 };
    weather
        .hours
        .par_iter()
        .map(|h| {
            let p = sun::position(site.latitude, site.longitude, year, h.month, h.day, h.hour as f64 - 0.5 - site.utc_offset);
            let sun = (p.altitude_deg > 0.0).then(|| sun::direction(&p, site.north_deg));
            HourSky { sun, direct_normal: h.direct_normal, diffuse_horizontal: h.diffuse_horizontal, sunshine: h.sunshine }
        })
        .collect()
}

/// A point to calculate: position and the direction its surface faces.
pub type Point = (DVec3, DVec3);

/// Daylight coefficients of a set of points: how much light each gets from the sky, the
/// ground and the sun.
pub struct Coefficients {
    daylight: Daylight,
    occluders: Option<crate::radiosity::Occluders>,
    points: Vec<Point>,
    /// Per point, then per node of the sky grid: illuminance per unit luminance of the node
    /// (ground black), point after point.
    sky: Vec<f64>,
    /// Per point, per lux of light on the ground with reflectance 1.
    ground: Vec<f64>,
    /// Corners of the grid on the sky around the sun's path: its reflected light per lux of
    /// direct normal illuminance, per point (None when the sun there does not reach in).
    bins: HashMap<(i32, i32), Option<Vec<f64>>>,
    ground_reflectance: f64,
    /// The rooms next door's windows and rooflights, seen through doors, for direct sun.
    next_sun: Vec<daylight::Borrowed>,
}

/// The sky of an hour at the nodes of the sky grid (cd/m²): a Perez all-weather sky for the
/// hour's sun and light; a CIE overcast sky (type 1) when the sun is below the horizon.
pub fn sky_luminances(sky: &HourSky) -> Vec<f64> {
    if sky.diffuse_horizontal <= 0.0 {
        return vec![0.0; NODES];
    }
    let d = match sky.sun {
        Some(s) => crate::sky::Distribution::perez(s, sky.direct_normal, sky.diffuse_horizontal),
        None => crate::sky::Distribution::cie(1, DVec3::Z),
    };
    crate::sky::basis().luminances(&d, sky.diffuse_horizontal)
}

/// Daylight factor per lux outside at the points, then at the patches when asked.
fn per_point(sol: &daylight::DaylightSolution, points: &[Point], prepared: &Prepared, include_patches: bool) -> Vec<f64> {
    let mut v: Vec<f64> = points.par_iter().map(|&(p, n)| sol.df_at(p, n) / OUTDOOR).collect();
    if include_patches {
        v.extend((0..prepared.patches.len()).map(|k| sol.radiosity.illuminance(k) / OUTDOOR));
    }
    v
}

/// An opening with blinds: its light with them open, and with them closed.
struct BlindWindow {
    source: usize,
    open: Coefficients,
    /// Closed: illuminance at each point per lux on the outer face.
    glow: Vec<f64>,
    /// Illuminance on the outer face per unit luminance of each node of the sky grid, and
    /// per lux on the ground with reflectance 1.
    out_sky: Vec<f64>,
    out_ground: f64,
    one: Daylight,
}

impl BlindWindow {
    #[allow(clippy::too_many_arguments)]
    fn new(all: &Daylight, source: usize, prepared: &Prepared, points: &[Point], include_patches: bool, skies: &[HourSky], ground_reflectance: f64, tolerance: f64) -> Self {
        let one = all.only(&[source]);
        let open = Coefficients::for_daylight(&one, prepared, points.to_vec(), include_patches, skies, ground_reflectance, tolerance);
        let mut shut = one.clone();
        shut.set_closed(source, one.closed_luminance(source) * OUTDOOR);
        let glow = per_point(&daylight::solve_daylight(shut, prepared, tolerance), points, prepared, include_patches);
        let (out_sky, g) = one.outside_basis(source, crate::sky::basis());
        Self { source, open, glow, out_sky, out_ground: g / PI, one }
    }

    /// Illuminance on the outer face (lx) in an hour.
    fn outside(&self, sky: &HourSky, lum: &[f64], ground_reflectance: f64) -> f64 {
        let from_sky: f64 = self.out_sky.iter().zip(lum).map(|(a, b)| a * b).sum();
        let sun_on_ground = sky.sun.map_or(0.0, |s| sky.direct_normal * s.z.max(0.0));
        let sun = sky.sun.filter(|_| sky.direct_normal > 0.0).map_or(0.0, |s| sky.direct_normal * self.one.sun_outside_on(self.source, s));
        from_sky + ground_reflectance * (sky.diffuse_horizontal + sun_on_ground) * self.out_ground + sun
    }
}

/// The four grid corners around the sun, with their weights.
fn corners(sun: DVec3) -> [((i32, i32), f64); 4] {
    let a = sun.z.clamp(-1.0, 1.0).asin().to_degrees() / BIN_ALTITUDE_DEG;
    let z = sun.y.atan2(sun.x).to_degrees().rem_euclid(360.0) / BIN_AZIMUTH_DEG;
    let (i, j) = (a.floor(), z.floor());
    let (fa, fz) = (a - i, z - j);
    let (i, j) = (i as i32, j as i32);
    let turn = (360.0 / BIN_AZIMUTH_DEG) as i32;
    let k = |dj: i32| (j + dj).rem_euclid(turn);
    [((i, k(0)), (1.0 - fa) * (1.0 - fz)), ((i, k(1)), (1.0 - fa) * fz), ((i + 1, k(0)), fa * (1.0 - fz)), ((i + 1, k(1)), fa * fz)]
}

/// Direction of a grid corner.
fn corner_direction((i, j): (i32, i32)) -> DVec3 {
    let (alt, az) = ((i as f64 * BIN_ALTITUDE_DEG).to_radians(), (j as f64 * BIN_AZIMUTH_DEG).to_radians());
    DVec3::new(alt.cos() * az.cos(), alt.cos() * az.sin(), alt.sin())
}

impl Coefficients {
    /// `patch_points`: also give the patches of the scene as points (their values follow the
    /// grid points, in patch order); their inter-reflected light comes from the solution
    /// itself rather than gathered at a point.
    pub fn new(scene: &Scene, prepared: &Prepared, points: Vec<Point>, include_patches: bool, skies: &[HourSky], ground_reflectance: f64, tolerance: f64) -> Self {
        let all = Daylight::new(scene, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 });
        Self::for_daylight(&all, prepared, points, include_patches, skies, ground_reflectance, tolerance)
    }

    /// The same for the openings of `base` only.
    pub fn for_daylight(base: &Daylight, prepared: &Prepared, points: Vec<Point>, include_patches: bool, skies: &[HourSky], ground_reflectance: f64, tolerance: f64) -> Self {
        Self::with_next_doors(base, &[], prepared, points, include_patches, skies, ground_reflectance, tolerance)
    }

    /// The same with daylight from the rooms next door, through doors and internal glazing.
    #[allow(clippy::too_many_arguments)]
    pub fn with_next_doors(
        base: &Daylight,
        next: &[NextDoor],
        prepared: &Prepared,
        points: Vec<Point>,
        include_patches: bool,
        skies: &[HourSky],
        ground_reflectance: f64,
        tolerance: f64,
    ) -> Self {
        let n_points = points.len();
        let basis = crate::sky::basis();
        let occ0 = prepared.occluders();
        // Light arriving directly from each node of the sky grid and from the ground, at
        // each patch and each point (through this room's openings and through doors); then,
        // node by node, with inter-reflection.
        let zero = || (vec![0.0; NODES], 0.0);
        let add = |mut a: (Vec<f64>, f64), b: (Vec<f64>, f64)| {
            for (x, y) in a.0.iter_mut().zip(b.0) {
                *x += y;
            }
            (a.0, a.1 + b.1)
        };
        let basis_at = |p: DVec3, n: DVec3| next.iter().fold(base.direct_basis(p, n, occ0, basis), |acc, nd| add(acc, nd.borrowed.sky_basis(p, n, occ0, basis)));
        let patch_direct: Vec<(Vec<f64>, f64)> = prepared
            .patches
            .par_iter()
            .map(|p| match p.surface {
                Surface::Opening(_) => zero(),
                _ => basis_at(p.centre + p.normal * 1e-6, p.normal),
            })
            .collect();
        let point_direct: Vec<(Vec<f64>, f64)> = points.par_iter().map(|&(p, n)| basis_at(p, n)).collect();
        // Next door: light on its surfaces from its own openings, and what each of this room's
        // points sees of them through the door.
        let next_direct: Vec<Vec<(Vec<f64>, f64)>> = next
            .iter()
            .map(|nd| {
                let occ = nd.prepared.occluders();
                nd.prepared
                    .patches
                    .par_iter()
                    .map(|p| match p.surface {
                        Surface::Opening(_) => zero(),
                        _ => nd.borrowed.daylight.direct_basis(p.centre + p.normal * 1e-6, p.normal, occ, basis),
                    })
                    .collect()
            })
            .collect();
        let next_factors: Vec<Vec<Vec<(usize, f64)>>> = next.iter().map(|nd| nd.point_factors(&points, occ0)).collect();
        // This room and the rooms next door, each lit directly as given (light on each patch,
        // None for none), lighting each other through the doors until that light settles; then
        // the reflected light at the points.
        let solve_here = |direct: Vec<f64>, next_direct: &[Option<Vec<f64>>]| -> Option<(RadiositySolution, Vec<f64>)> {
            if direct.iter().all(|&x| x == 0.0) && next_direct.iter().all(Option::is_none) {
                return None;
            }
            if next.is_empty() {
                let sol = prepared.solve(direct, tolerance);
                let at_points = points.iter().map(|&(p, n)| sol.indirect_at(p, n)).collect();
                return Some((sol, at_points));
            }
            // Every room is swept once a round, each with the light its neighbours leave as
            // the round finds them, so the floor settles about as fast as one room would.
            let zeros = |nd: &NextDoor| vec![0.0; nd.prepared.patches.len()];
            let next_d: Vec<Vec<f64>> = next.iter().zip(next_direct).map(|(nd, d)| d.clone().unwrap_or_else(|| zeros(nd))).collect();
            let mut here = vec![0.0; direct.len()];
            let mut there: Vec<Vec<f64>> = next.iter().map(zeros).collect();
            let mut lit = direct.clone();
            let mut rounds = 0;
            loop {
                rounds += 1;
                lit.clone_from(&direct);
                for (nd, m) in next.iter().zip(&there) {
                    for (x, e) in lit.iter_mut().zip(nd.incident(m)) {
                        *x += e;
                    }
                }
                let mut change = prepared.sweep(&lit, &mut here);
                for ((nd, m), d) in next.iter().zip(there.iter_mut()).zip(&next_d) {
                    let mut lit_there = d.clone();
                    for (x, e) in lit_there.iter_mut().zip(nd.incident_back(&here)) {
                        *x += e;
                    }
                    change = change.max(nd.prepared.sweep(&lit_there, m));
                }
                let scale = here.iter().chain(there.iter().flatten()).copied().fold(0.0, f64::max).max(1e-300);
                if change <= tolerance * scale || rounds >= 1000 {
                    break;
                }
            }
            // The light arriving on this room's patches from next door, as it settled.
            lit.clone_from(&direct);
            for (nd, m) in next.iter().zip(&there) {
                for (x, e) in lit.iter_mut().zip(nd.incident(m)) {
                    *x += e;
                }
            }
            let sol = prepared.solution(lit, here, rounds);
            let mut at_points = vec![0.0; n_points];
            for (m, f) in there.iter().zip(&next_factors) {
                for (x, row) in at_points.iter_mut().zip(f) {
                    *x += row.iter().map(|&(j, w)| w * m[j]).sum::<f64>();
                }
            }
            for (x, &(p, n)) in at_points.iter_mut().zip(&points) {
                *x += sol.indirect_at(p, n);
            }
            Some((sol, at_points))
        };
        let n_all = n_points + if include_patches { prepared.patches.len() } else { 0 };
        let columns: Vec<Vec<f64>> = (0..=NODES)
            .into_par_iter()
            .map(|k| {
                let pick = |d: &(Vec<f64>, f64)| if k < NODES { d.0[k] } else { d.1 };
                let direct: Vec<f64> = patch_direct.iter().map(pick).collect();
                let mut v: Vec<f64> = point_direct.iter().map(pick).collect();
                let next_lit: Vec<Option<Vec<f64>>> = next_direct
                    .iter()
                    .map(|d| {
                        let d: Vec<f64> = d.iter().map(pick).collect();
                        (!d.iter().all(|&x| x == 0.0)).then_some(d)
                    })
                    .collect();
                let Some((sol, reflected)) = solve_here(direct, &next_lit) else {
                    v.resize(n_all, 0.0);
                    return v;
                };
                for (x, r) in v.iter_mut().zip(reflected) {
                    *x += r;
                }
                if include_patches {
                    v.extend((0..prepared.patches.len()).map(|j| sol.illuminance(j)));
                }
                v
            })
            .collect();
        let mut sky = vec![0.0; n_all * NODES];
        for (k, col) in columns[..NODES].iter().enumerate() {
            for (i, &x) in col.iter().enumerate() {
                sky[i * NODES + k] = x;
            }
        }
        let ground: Vec<f64> = columns[NODES].iter().map(|g| g / PI).collect();
        let mut daylight = base.clone();
        daylight.settings = DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 };
        let occluders = prepared.occluders().cloned();
        let occ = occluders.as_ref();
        // The grid corners around the sun's path, then the light reflected inside for each.
        let mut needed: Vec<(i32, i32)> = skies
            .iter()
            .filter_map(|s| s.sun.filter(|_| s.direct_normal > 0.0))
            .flat_map(|sun| corners(sun).map(|c| c.0))
            .collect();
        needed.sort_unstable();
        needed.dedup();
        let bins = needed
            .into_par_iter()
            .map(|key| {
                let sun = corner_direction(key);
                let direct: Vec<f64> = prepared
                    .patches
                    .iter()
                    .map(|p| match p.surface {
                        Surface::Opening(_) => 0.0,
                        _ => daylight.sun_on_patch(p, sun, occ) + next.iter().map(|nd| nd.borrowed.sun_on_patch(p, sun, occ)).sum::<f64>(),
                    })
                    .collect();
                let next_lit: Vec<Option<Vec<f64>>> = next
                    .iter()
                    .map(|nd| {
                        let there = nd.prepared.occluders();
                        let d: Vec<f64> = nd
                            .prepared
                            .patches
                            .iter()
                            .map(|p| match p.surface {
                                Surface::Opening(_) => 0.0,
                                _ => nd.borrowed.daylight.sun_on_patch(p, sun, there),
                            })
                            .collect();
                        (!d.iter().all(|&x| x == 0.0)).then_some(d)
                    })
                    .collect();
                let Some((sol, mut v)) = solve_here(direct.clone(), &next_lit) else {
                    return (key, None);
                };
                if include_patches {
                    v.extend((0..prepared.patches.len()).map(|k| (sol.illuminance(k) - direct[k]).max(0.0)));
                }
                (key, Some(v))
            })
            .collect();
        let mut all_points = points;
        if include_patches {
            all_points.extend(prepared.patches.iter().map(|p| (p.centre + p.normal * 1e-6, p.normal)));
        }
        debug_assert_eq!(all_points.len(), n_all);
        let next_sun = next.iter().map(|nd| nd.borrowed.clone()).collect();
        Self { daylight, occluders, points: all_points, sky, ground, bins, ground_reflectance, next_sun }
    }

    pub fn len(&self) -> usize {
        self.points.len()
    }

    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Direct sunlight at point `i` (lx) in an hour.
    pub fn sun_at(&self, i: usize, sky: &HourSky) -> f64 {
        match sky.sun {
            Some(s) if sky.direct_normal > 0.0 => {
                let (p, n) = self.points[i];
                let occ = self.occluders.as_ref();
                sky.direct_normal * (self.daylight.sun_at(p, n, s, occ) + self.next_sun.iter().map(|b| b.sun_at(p, n, s, occ)).sum::<f64>())
            }
            _ => 0.0,
        }
    }

    /// Illuminance at point `i` (lx) in an hour, and the direct sunlight part of it.
    pub fn lux(&self, i: usize, sky: &HourSky) -> (f64, f64) {
        self.lux_nodes(i, sky, &sky_luminances(sky))
    }

    /// The same with the hour's sky at the nodes of the sky grid, from [`sky_luminances`].
    pub fn lux_nodes(&self, i: usize, sky: &HourSky, lum: &[f64]) -> (f64, f64) {
        let from_sky: f64 = self.sky[i * NODES..(i + 1) * NODES].iter().zip(lum).map(|(a, b)| a * b).sum();
        let sun_on_ground = sky.sun.map_or(0.0, |s| sky.direct_normal * s.z.max(0.0));
        let mut e = from_sky + self.ground_reflectance * (sky.diffuse_horizontal + sun_on_ground) * self.ground[i];
        let direct = self.sun_at(i, sky);
        if let Some(s) = sky.sun.filter(|_| sky.direct_normal > 0.0) {
            for (key, w) in corners(s) {
                if let Some(Some(r)) = self.bins.get(&key) {
                    e += sky.direct_normal * w * r[i];
                }
            }
        }
        (e + direct, direct)
    }

    /// Directions on the sky the sun's reflected light was calculated for.
    pub fn sun_bins(&self) -> usize {
        self.bins.values().filter(|b| b.is_some()).count()
    }
}

/// Daylight coefficients of a set of points for every opening, with blinds operated: the
/// openings without blinds together, and each one with blinds on its own.
pub struct Model {
    coeffs: Coefficients,
    windows: Vec<BlindWindow>,
    ground_reflectance: f64,
}

impl Model {
    pub fn new(scene: &Scene, prepared: &Prepared, points: Vec<Point>, include_patches: bool, skies: &[HourSky], ground_reflectance: f64, tolerance: f64) -> Self {
        Self::with_next_doors(scene, &[], prepared, points, include_patches, skies, ground_reflectance, tolerance)
    }

    /// The same with daylight from the rooms next door (their blinds open).
    #[allow(clippy::too_many_arguments)]
    pub fn with_next_doors(
        scene: &Scene,
        next: &[NextDoor],
        prepared: &Prepared,
        points: Vec<Point>,
        include_patches: bool,
        skies: &[HourSky],
        ground_reflectance: f64,
        tolerance: f64,
    ) -> Self {
        let all = Daylight::new(scene, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 });
        let blinds = all.with_blinds();
        let others: Vec<usize> = (0..scene.openings.len()).filter(|s| !blinds.contains(s)).collect();
        let coeffs = Coefficients::with_next_doors(&all.only(&others), next, prepared, points.clone(), include_patches, skies, ground_reflectance, tolerance);
        let windows = blinds.iter().map(|&s| BlindWindow::new(&all, s, prepared, &points, include_patches, skies, ground_reflectance, tolerance)).collect();
        Self { coeffs, windows, ground_reflectance }
    }

    /// Openings with blinds (scene indices), in the order of [`Self::blinds`].
    pub fn openings_with_blinds(&self) -> Vec<usize> {
        self.windows.iter().map(|w| w.source).collect()
    }

    /// Which blinds the IES LM-83 rule closes in an hour, judged at the first `plane` points.
    pub fn blinds(&self, plane: usize, sky: &HourSky) -> Vec<bool> {
        if self.windows.is_empty() || sky.sun.is_none() || sky.direct_normal <= 0.0 {
            return Vec::new();
        }
        let base: Vec<f64> = (0..plane).map(|i| self.coeffs.sun_at(i, sky)).collect();
        let each: Vec<Vec<f64>> = self.windows.iter().map(|w| (0..plane).map(|i| w.open.sun_at(i, sky)).collect()).collect();
        daylight::choose_closed(&base, &each)
    }

    /// Illuminance at point `i` (lx) in an hour with the blinds `closed` (by the order of
    /// [`Self::openings_with_blinds`]; missing ones open), and the direct sun with all blinds open.
    pub fn lux(&self, i: usize, sky: &HourSky, closed: &[bool]) -> (f64, f64) {
        let lum = sky_luminances(sky);
        let outside: Vec<f64> = self.windows.iter().map(|w| w.outside(sky, &lum, self.ground_reflectance)).collect();
        self.lux_with(i, sky, &lum, closed, &outside)
    }

    fn lux_with(&self, i: usize, sky: &HourSky, lum: &[f64], closed: &[bool], outside: &[f64]) -> (f64, f64) {
        let (mut e, mut direct) = self.coeffs.lux_nodes(i, sky, lum);
        for (k, w) in self.windows.iter().enumerate() {
            if closed.get(k) == Some(&true) {
                e += outside[k] * w.glow[i];
                direct += w.open.sun_at(i, sky);
            } else {
                let (a, b) = w.open.lux_nodes(i, sky, lum);
                e += a;
                direct += b;
            }
        }
        (e, direct)
    }
}

/// The year at one point.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PointYear {
    /// Hours of direct sun over the year (with a weather file: only when the sun shines).
    pub sun_hours: f64,
    /// Of which in the winter half of the year.
    pub winter_sun_hours: f64,
    /// Daylight autonomy: share of occupied hours with at least the target illuminance (0–1).
    pub autonomy: f64,
    /// Occupied hours with more than 1000 lx of direct sun.
    pub sun_exposure_hours: f64,
}

/// EN 17037 levels for the hourly method: (target illuminance over half of the plane,
/// minimum target illuminance over 95 % of it).
pub const EN17037_LEVELS: [(&str, f64, f64); 3] = [("minimum", 300.0, 100.0), ("medium", 500.0, 300.0), ("high", 750.0, 500.0)];

/// Results of a year.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct YearResult {
    pub points: Vec<PointYear>,
    /// Hours with the sun up (above the minimum altitude) over the year, and in winter;
    /// with a weather file, only those when it shines.
    pub sun_hours: f64,
    pub winter_sun_hours: f64,
    /// With a weather file:
    pub weather: Option<WeatherYear>,
}

/// Results that need a weather file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WeatherYear {
    pub occupied_hours: usize,
    /// Hours with the sun above the horizon (EN 17037's daylight hours).
    pub daylight_hours: usize,
    /// For each EN 17037 level: the share of daylight hours (0–1) in which the target and
    /// the minimum target illuminance are reached over 50 % and 95 % of the plane.
    pub en17037: [(f64, f64); 3],
    pub sun_bins: usize,
    /// Occupied hours each opening with blinds has them closed (opening index, hours).
    pub blinds_closed: Vec<(usize, usize)>,
}

/// Hours of sun at the points, from [`year_steps`].
pub fn sun_hours(daylight: &Daylight, occluders: Option<&crate::radiosity::Occluders>, points: &[Point], steps: &[(DVec3, f64, bool, bool)]) -> Vec<(f64, f64)> {
    sun_hours_with(daylight, &[], occluders, points, steps)
}

/// [`sun_hours`], with the sun also coming through doors from `borrowed`.
pub fn sun_hours_with(daylight: &Daylight, borrowed: &[daylight::Borrowed], occluders: Option<&crate::radiosity::Occluders>, points: &[Point], steps: &[(DVec3, f64, bool, bool)]) -> Vec<(f64, f64)> {
    points
        .par_iter()
        .map(|&(p, n)| {
            steps.iter().filter(|s| s.2 && daylight.sun_reaches(borrowed, p, n, s.0, occluders)).fold((0.0, 0.0), |(all, winter), s| {
                (all + s.1, if s.3 { winter + s.1 } else { winter })
            })
        })
        .collect()
}

/// The year at a set of points. The first `plane` points are the reference plane for
/// EN 17037. Without a weather file only the hours of sun are found.
#[allow(clippy::too_many_arguments)]
pub fn compute(
    scene: &Scene,
    prepared: &Prepared,
    points: Vec<Point>,
    plane: usize,
    include_patches: bool,
    settings: &YearSettings,
    weather: Option<&Weather>,
    tolerance: f64,
) -> YearResult {
    compute_with_next_doors(scene, &[], prepared, points, plane, include_patches, settings, weather, tolerance)
}

/// [`compute`] with daylight and sun from the rooms next door, through doors and internal
/// glazing (their blinds open).
#[allow(clippy::too_many_arguments)]
pub fn compute_with_next_doors(
    scene: &Scene,
    next: &[NextDoor],
    prepared: &Prepared,
    points: Vec<Point>,
    plane: usize,
    include_patches: bool,
    settings: &YearSettings,
    weather: Option<&Weather>,
    tolerance: f64,
) -> YearResult {
    let site = settings.site;
    let steps = year_steps(&site, settings.min_altitude_deg, weather);
    let (sun_hours_total, winter_total) = steps.iter().filter(|s| s.2).fold((0.0, 0.0), |(a, w), s| (a + s.1, if s.3 { w + s.1 } else { w }));
    let daylight = Daylight::new(scene, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 });
    let occluders = prepared.occluders().cloned();
    let mut all_points = points.clone();
    if include_patches {
        all_points.extend(prepared.patches.iter().map(|p| (p.centre + p.normal * 1e-6, p.normal)));
    }
    let borrowed: Vec<daylight::Borrowed> = next.iter().map(|nd| nd.borrowed.clone()).collect();
    let hours = sun_hours_with(&daylight, &borrowed, occluders.as_ref(), &all_points, &steps);
    // Openings get no values of their own.
    let is_opening = |i: usize| include_patches && i >= points.len() && matches!(prepared.patches[i - points.len()].surface, Surface::Opening(_));
    let mut result: Vec<PointYear> = hours
        .iter()
        .enumerate()
        .map(|(i, &(s, w))| if is_opening(i) { PointYear::default() } else { PointYear { sun_hours: s, winter_sun_hours: w, ..Default::default() } })
        .collect();
    let weather_year = weather.map(|w| {
        let skies = hour_skies(&site, w);
        let occupied: Vec<bool> = w
            .hours
            .iter()
            .map(|h| {
                let mid = h.hour as f64 - 0.5;
                mid >= settings.occupied.0 && mid < settings.occupied.1
            })
            .collect();
        let rho = settings.ground_reflectance;
        let model = Model::with_next_doors(scene, next, prepared, points.clone(), include_patches, &skies, rho, tolerance);
        let plane = plane.min(points.len());
        // The sky of each hour at the nodes of the sky grid.
        let lums: Vec<Vec<f64>> = skies.par_iter().map(sky_luminances).collect();
        // In each occupied hour with sun, the blinds closed by the LM-83 rule on the plane,
        // and the light on the outside of each window.
        let closed: Vec<Vec<bool>> = skies
            .par_iter()
            .zip(&occupied)
            .map(|(sky, &occ)| {
                if occ { model.blinds(plane, sky) } else { Vec::new() }
            })
            .collect();
        let outside: Vec<Vec<f64>> = skies
            .par_iter()
            .zip(&closed)
            .zip(&lums)
            .map(|((sky, c), lum)| if c.iter().any(|&x| x) { model.windows.iter().map(|w| w.outside(sky, lum, rho)).collect() } else { Vec::new() })
            .collect();
        let blinds_closed = model.windows.iter().enumerate().map(|(k, w)| (w.source, closed.iter().filter(|c| c.get(k) == Some(&true)).count())).collect();
        // Illuminance at point i in hour h (blinds as operated when `operated`), and the
        // direct sun with all blinds open.
        let lux = |i: usize, h: usize, operated: bool| -> (f64, f64) {
            let none: &[bool] = &[];
            model.lux_with(i, &skies[h], &lums[h], if operated { &closed[h] } else { none }, if operated { &outside[h] } else { &[] })
        };
        let coeffs = &model.coeffs;
        let n_occupied = occupied.iter().filter(|&&o| o).count();
        let daylight_hours: Vec<usize> = (0..skies.len()).filter(|&h| skies[h].sun.is_some()).collect();
        // Per point: autonomy and sun exposure over the occupied hours.
        let per_point: Vec<(f64, f64)> = (0..coeffs.len())
            .into_par_iter()
            .map(|i| {
                if is_opening(i) {
                    return (0.0, 0.0);
                }
                let (mut met, mut exposed) = (0usize, 0usize);
                for h in (0..skies.len()).filter(|&h| occupied[h]) {
                    let (e, direct) = lux(i, h, true);
                    met += usize::from(e >= settings.target);
                    exposed += usize::from(direct > 1000.0);
                }
                (met as f64 / n_occupied.max(1) as f64, exposed as f64)
            })
            .collect();
        for (r, (a, x)) in result.iter_mut().zip(per_point) {
            r.autonomy = a;
            r.sun_exposure_hours = x;
        }
        // EN 17037 (blinds open): in each daylight hour, the share of the plane reaching each level.
        let thresholds = [100.0, 300.0, 500.0, 750.0];
        let shares: Vec<[f64; 4]> = daylight_hours
            .par_iter()
            .map(|&h| {
                let mut counts = [0usize; 4];
                for i in 0..plane {
                    let e = lux(i, h, false).0;
                    for (c, t) in counts.iter_mut().zip(thresholds) {
                        *c += usize::from(e >= t);
                    }
                }
                counts.map(|c| c as f64 / plane.max(1) as f64)
            })
            .collect();
        let share_of = |t: f64| thresholds.iter().position(|&x| x == t).unwrap_or(0);
        let en17037 = EN17037_LEVELS.map(|(_, target, minimum)| {
            let n = shares.len().max(1) as f64;
            let a = shares.iter().filter(|s| s[share_of(target)] >= 0.5).count() as f64 / n;
            let b = shares.iter().filter(|s| s[share_of(minimum)] >= 0.95).count() as f64 / n;
            (a, b)
        });
        WeatherYear { occupied_hours: n_occupied, daylight_hours: daylight_hours.len(), en17037, sun_bins: coeffs.sun_bins() + model.windows.iter().map(|w| w.open.sun_bins()).sum::<usize>(), blinds_closed }
    });
    YearResult { points: result, sun_hours: sun_hours_total, winter_sun_hours: winter_total, weather: weather_year }
}

/// Spatial daylight autonomy: share of the points (0–1) with daylight autonomy of at least
/// `share` (LM-83 uses 50 %).
pub fn spatial_autonomy(points: &[PointYear], share: f64) -> f64 {
    let n = points.len().max(1) as f64;
    points.iter().filter(|p| p.autonomy >= share).count() as f64 / n
}

/// Annual sunlight exposure: share of the points (0–1) with more than `hours` occupied
/// hours of over 1000 lx of direct sun (LM-83 uses 250 h).
pub fn sun_exposure(points: &[PointYear], hours: f64) -> f64 {
    let n = points.len().max(1) as f64;
    points.iter().filter(|p| p.sun_exposure_hours > hours).count() as f64 / n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn epw(hours: usize, row: impl Fn(u32, u32, u32) -> String) -> String {
        let mut s = String::from("LOCATION,Testville,-,Nowhere,TMY,000000,51.50,-0.10,0.0,10.0\n");
        for _ in 0..7 {
            s.push_str("HEADER\n");
        }
        let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        let mut n = 0;
        'all: for (m, &dd) in days.iter().enumerate() {
            for d in 1..=dd {
                for h in 1..=24 {
                    if n == hours {
                        break 'all;
                    }
                    s.push_str(&row(m as u32 + 1, d, h));
                    s.push('\n');
                    n += 1;
                }
            }
        }
        s
    }

    fn row(m: u32, d: u32, h: u32, dn_w: f64, dh_w: f64, dn_lx: &str, dh_lx: &str) -> String {
        format!("1999,{m},{d},{h},60,flags,10,5,80,101325,0,0,300,0,{dn_w},{dh_w},0,{dn_lx},{dh_lx},0,0,0")
    }

    #[test]
    fn an_epw_file_is_read_with_its_location_and_illuminance() {
        let text = epw(8760, |m, d, h| if h == 12 { row(m, d, h, 500.0, 100.0, "50000", "15000") } else { row(m, d, h, 50.0, 20.0, "999999", "999999") });
        let w = parse_epw(&text).unwrap();
        assert_eq!(w.hours.len(), 8760);
        assert_eq!((w.latitude, w.longitude, w.utc_offset), (51.5, -0.1, 0.0));
        assert_eq!(w.place, "Testville, Nowhere");
        let noon = w.hours[11];
        assert_eq!((noon.hour, noon.direct_normal, noon.diffuse_horizontal, noon.sunshine), (12, 50000.0, 15000.0, true));
        // Missing illuminance comes from irradiance.
        let other = w.hours[10];
        assert_eq!((other.direct_normal, other.diffuse_horizontal, other.sunshine), (50.0 * DIRECT_EFFICACY, 20.0 * DIFFUSE_EFFICACY, false));
        assert_eq!(w.notes.len(), 1);
        assert!(parse_epw("hello").is_err());
        assert!(parse_epw(&epw(100, |m, d, h| row(m, d, h, 0.0, 0.0, "0", "0"))).unwrap_err().contains("100 hours"));
    }

    #[test]
    fn winter_is_the_half_year_around_the_shortest_day() {
        assert!(in_winter(12, 21, 51.0) && !in_winter(6, 21, 51.0));
        assert!(in_winter(6, 21, -33.0) && !in_winter(12, 21, -33.0));
        assert_eq!(day_of_year(3, 1, true), 61);
    }
}
