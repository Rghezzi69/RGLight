//! The sun's position for a place and time, and the daylight outdoors at that moment.
//!
//! Position: the NOAA solar calculator's method (Meeus' low-precision formulas), good to
//! about 0.01° in altitude and azimuth for years 1800–2200. Atmospheric refraction is not
//! added: it lifts the sun by about 0.5° at the horizon and by less than 0.02° above 30°.
//!
//! Outdoor light: the IES Lighting Handbook's daylight availability models (direct normal
//! illuminance from the solar illuminance constant and an extinction coefficient; diffuse
//! horizontal illuminance as A + B·sin^C of the altitude) for clear, partly cloudy and
//! overcast skies. The coefficients were entered from memory and should be checked
//! against the handbook.

use glam::DVec3;

/// Solar illuminance outside the atmosphere (lx).
pub const SOLAR_ILLUMINANCE: f64 = 127_500.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SunPosition {
    /// Above the horizon (degrees; negative at night).
    pub altitude_deg: f64,
    /// Clockwise from north (degrees, 0–360).
    pub azimuth_deg: f64,
    /// Declination (degrees) and equation of time (minutes), for reports and checks.
    pub declination_deg: f64,
    pub equation_of_time_min: f64,
}

/// Julian day number at 0 h UTC of a calendar date (Gregorian).
pub fn julian_day(year: i32, month: u32, day: u32) -> f64 {
    let (mut y, mut m) = (year as f64, month as f64);
    if m <= 2.0 {
        y -= 1.0;
        m += 12.0;
    }
    let a = (y / 100.0).floor();
    let b = 2.0 - a + (a / 4.0).floor();
    (365.25 * (y + 4716.0)).floor() + (30.6001 * (m + 1.0)).floor() + day as f64 + b - 1524.5
}

/// The sun seen from `latitude`, `longitude` (degrees, north and east positive) on a date
/// at `hour_utc` (hours after midnight UTC, may be outside 0–24).
pub fn position(latitude: f64, longitude: f64, year: i32, month: u32, day: u32, hour_utc: f64) -> SunPosition {
    let jd = julian_day(year, month, day) + hour_utc / 24.0;
    let t = (jd - 2_451_545.0) / 36_525.0;
    let rad = f64::to_radians;
    let l0 = (280.46646 + t * (36_000.769_83 + t * 0.0003032)).rem_euclid(360.0);
    let m = 357.52911 + t * (35_999.050_29 - 0.0001537 * t);
    let e = 0.016708634 - t * (0.000042037 + 0.0000001267 * t);
    let c = rad(m).sin() * (1.914602 - t * (0.004817 + 0.000014 * t))
        + rad(2.0 * m).sin() * (0.019993 - 0.000101 * t)
        + rad(3.0 * m).sin() * 0.000289;
    let omega = 125.04 - 1934.136 * t;
    let lambda = l0 + c - 0.00569 - 0.00478 * rad(omega).sin();
    let eps0 = 23.0 + (26.0 + (21.448 - t * (46.815 + t * (0.00059 - t * 0.001813))) / 60.0) / 60.0;
    let eps = eps0 + 0.00256 * rad(omega).cos();
    let decl = (rad(eps).sin() * rad(lambda).sin()).asin();
    let y = (rad(eps) / 2.0).tan().powi(2);
    let (l0r, mr) = (rad(l0), rad(m));
    let eot = 4.0
        * (y * (2.0 * l0r).sin() - 2.0 * e * mr.sin() + 4.0 * e * y * mr.sin() * (2.0 * l0r).cos()
            - 0.5 * y * y * (4.0 * l0r).sin()
            - 1.25 * e * e * (2.0 * mr).sin())
        .to_degrees();
    // True solar time (minutes) and the hour angle (negative in the morning).
    let tst = (hour_utc * 60.0 + eot + 4.0 * longitude).rem_euclid(1440.0);
    let h = rad(tst / 4.0 - 180.0);
    let phi = rad(latitude);
    let sin_alt = (phi.sin() * decl.sin() + phi.cos() * decl.cos() * h.cos()).clamp(-1.0, 1.0);
    let azimuth = (h.sin().atan2(h.cos() * phi.sin() - decl.tan() * phi.cos()).to_degrees() + 180.0).rem_euclid(360.0);
    SunPosition {
        altitude_deg: sin_alt.asin().to_degrees(),
        azimuth_deg: azimuth,
        declination_deg: decl.to_degrees(),
        equation_of_time_min: eot,
    }
}

/// Local clock times (hours) of sunrise and sunset, when the sun's centre crosses the
/// horizon; None in polar day or night. `utc_offset` is the clock's hours ahead of UTC.
pub fn sunrise_sunset(latitude: f64, longitude: f64, year: i32, month: u32, day: u32, utc_offset: f64) -> Option<(f64, f64)> {
    let alt = |local: f64| position(latitude, longitude, year, month, day, local - utc_offset).altitude_deg;
    // Solar noon is the highest point of the day; search each side of it.
    let noon = (0..=288).map(|k| k as f64 / 12.0).max_by(|a, b| alt(*a).total_cmp(&alt(*b)))?;
    if alt(noon) <= 0.0 {
        return None;
    }
    let cross = |mut lo: f64, mut hi: f64| {
        // lo is below the horizon, hi above (or the reverse); bisect.
        let below_at_lo = alt(lo) <= 0.0;
        for _ in 0..50 {
            let mid = (lo + hi) / 2.0;
            if (alt(mid) <= 0.0) == below_at_lo {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        (lo + hi) / 2.0
    };
    let (start, end) = (noon - 12.0, noon + 12.0);
    if alt(start) > 0.0 || alt(end) > 0.0 {
        return None;
    }
    Some((cross(start, noon), cross(noon, end)))
}

/// The sun through a day, for sun-hours: one direction (room coordinates) per step of
/// `step_min` minutes of local clock time, taken at the middle of the step, with the step's
/// length in hours. Only steps with the sun higher than `min_altitude_deg` are kept.
#[allow(clippy::too_many_arguments)]
pub fn day_steps(
    latitude: f64,
    longitude: f64,
    year: i32,
    month: u32,
    day: u32,
    utc_offset: f64,
    north_deg: f64,
    step_min: f64,
    min_altitude_deg: f64,
) -> Vec<(DVec3, f64)> {
    let step = step_min.clamp(0.5, 60.0) / 60.0;
    let n = (24.0 / step).round() as usize;
    (0..n)
        .filter_map(|k| {
            let local = (k as f64 + 0.5) * step;
            let p = position(latitude, longitude, year, month, day, local - utc_offset);
            (p.altitude_deg > min_altitude_deg.max(0.0)).then(|| (direction(&p, north_deg), step))
        })
        .collect()
}

/// Unit vector towards the sun in room coordinates (x right, y up the plan, z up), with
/// north at `north_deg` clockwise from the plan's up direction.
pub fn direction(sun: &SunPosition, north_deg: f64) -> DVec3 {
    let bearing = (sun.azimuth_deg + north_deg).to_radians();
    let alt = sun.altitude_deg.to_radians();
    DVec3::new(bearing.sin() * alt.cos(), bearing.cos() * alt.cos(), alt.sin())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum SkyCondition {
    #[default]
    Clear,
    PartlyCloudy,
    Overcast,
}

impl SkyCondition {
    pub const ALL: [SkyCondition; 3] = [SkyCondition::Clear, SkyCondition::PartlyCloudy, SkyCondition::Overcast];

    pub fn name(self) -> &'static str {
        match self {
            SkyCondition::Clear => "clear",
            SkyCondition::PartlyCloudy => "partly cloudy",
            SkyCondition::Overcast => "overcast",
        }
    }

    /// Direct normal illuminance of the sun and diffuse horizontal illuminance of the sky
    /// (lx) with the sun at `altitude_deg`; both 0 with the sun below the horizon.
    pub fn outdoor(self, altitude_deg: f64) -> (f64, f64) {
        if altitude_deg <= 0.0 {
            return (0.0, 0.0);
        }
        let s = altitude_deg.to_radians().sin();
        // Extinction coefficient; diffuse A + B·sin^C (klx).
        let (extinction, a, b, c) = match self {
            SkyCondition::Clear => (Some(0.21), 0.8, 15.5, 0.5),
            SkyCondition::PartlyCloudy => (Some(0.80), 0.3, 45.0, 1.0),
            SkyCondition::Overcast => (None, 0.3, 21.0, 1.0),
        };
        let direct = extinction.map_or(0.0, |k| SOLAR_ILLUMINANCE * (-k / s).exp());
        (direct, (a + b * s.powf(c)) * 1000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn julian_day_of_known_dates() {
        assert_eq!(julian_day(2000, 1, 1), 2_451_544.5);
        assert_eq!(julian_day(1987, 6, 19), 2_446_965.5);
        assert_eq!(julian_day(2026, 12, 20), 2_461_394.5);
    }

    #[test]
    fn noon_altitude_and_direction_by_hemisphere() {
        // Greenwich at about solar noon in June: the sun is due south, 90 − 51.48 + 23.44 high.
        let p = position(51.48, 0.0, 2026, 6, 21, 12.03);
        assert!((p.azimuth_deg - 180.0).abs() < 0.5, "{p:?}");
        assert!((p.altitude_deg - (90.0 - 51.48 + 23.44)).abs() < 0.05, "{p:?}");
        // Sydney at solar noon in December: due north.
        // Solar noon in UTC: 12 h − longitude/15 − equation of time.
        let eot = position(-33.87, 151.21, 2026, 12, 21, 2.0).equation_of_time_min;
        let p = position(-33.87, 151.21, 2026, 12, 21, 12.0 - 151.21 / 15.0 - eot / 60.0);
        assert!(p.azimuth_deg < 0.5 || p.azimuth_deg > 359.5, "{p:?}");
        assert!((p.altitude_deg - (90.0 - 33.87 + 23.44)).abs() < 0.05, "{p:?}");
        // Morning sun in the east, afternoon in the west.
        assert!(position(0.0, 0.0, 2026, 3, 20, 8.0).azimuth_deg < 180.0);
        assert!(position(0.0, 0.0, 2026, 3, 20, 16.0).azimuth_deg > 180.0);
    }

    #[test]
    fn direction_follows_north() {
        let sun = SunPosition { altitude_deg: 0.0, azimuth_deg: 90.0, declination_deg: 0.0, equation_of_time_min: 0.0 };
        // North up the plan: the east sun lies to the right.
        assert!(direction(&sun, 0.0).distance(DVec3::X) < 1e-12);
        // North pointing right (90° clockwise): east is down the plan.
        assert!(direction(&sun, 90.0).distance(-DVec3::Y) < 1e-12);
    }

    #[test]
    fn day_length_at_the_equinox_and_polar_night() {
        let (rise, set) = sunrise_sunset(0.0, 0.0, 2026, 3, 20, 0.0).unwrap();
        assert!((set - rise - 12.0).abs() < 0.05, "{rise} {set}");
        assert!(sunrise_sunset(80.0, 0.0, 2026, 12, 21, 0.0).is_none());
    }

    #[test]
    fn outdoor_daylight() {
        let (dn, dh) = SkyCondition::Clear.outdoor(90.0);
        assert!((dn - 127_500.0 * (-0.21f64).exp()).abs() < 1e-6);
        assert!((dh - 16_300.0).abs() < 1e-6);
        assert_eq!(SkyCondition::Overcast.outdoor(45.0).0, 0.0);
        assert_eq!(SkyCondition::Clear.outdoor(-1.0), (0.0, 0.0));
    }
}
