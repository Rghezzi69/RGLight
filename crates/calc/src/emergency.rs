//! Emergency escape lighting to EN 1838:2024.
//!
//! Only direct light from the emergency luminaires counts; light reflected by the room is
//! left out, as the standard asks. Illuminance on escape routes and open areas is horizontal,
//! on the floor.
//!
//! - **Escape routes**: at least 1 lx across the route, leaving out a quarter of the width
//!   on each side of a route up to 2 m wide, or 0.5 m on each side of a wider one; the
//!   largest illuminance at most 40 times the smallest.
//! - **Open areas** (anti-panic): at least 0.5 lx on the floor, leaving out a 0.5 m band
//!   along the walls; at most 40:1.
//! - **High-risk task areas**: at least 10 % of the task's maintained illuminance and never
//!   less than 15 lx; the smallest at least a tenth of the largest.
//! - **Safety equipment** (first aid points, fire alarm call points, fire-fighting equipment):
//!   at least 5 lx vertical at the equipment, with a luminaire within 2 m of it horizontally.
//! - **Disability glare**: within 60°–90° from the downward vertical, a luminaire's intensity
//!   may not exceed a limit that grows with its mounting height.
//! - **Escape signs**: a sign can be recognised up to a viewing distance of z times the height
//!   of its pictogram, with z = 200 for a sign lit from inside and 100 for one lit from
//!   outside. A sign lit from outside needs a luminaire within 2 m of it, and its green at
//!   least 2 cd/m².
//! - **Two luminaires** (BS 5266-1): an escape route or open area is lit by at least two
//!   emergency luminaires, so that one failing does not leave it in darkness.

use crate::{direct_illuminance_with, LuminaireInstance};
use crate::radiosity::Occluders;
use glam::{DVec2, DVec3};

/// Smallest illuminance on an escape route (lx).
pub const ROUTE_MIN_LX: f64 = 1.0;
/// Smallest illuminance on an open area (lx).
pub const OPEN_AREA_MIN_LX: f64 = 0.5;
/// Largest ratio of the largest to the smallest illuminance on routes and open areas.
pub const MAX_RATIO: f64 = 40.0;
/// Width of the band along the walls left out of an open area (m).
pub const OPEN_AREA_BORDER: f64 = 0.5;
/// High-risk task areas: share of the task's maintained illuminance, at least this many lux,
/// and the smallest uniformity Emin/Emax.
pub const HIGH_RISK_SHARE: f64 = 0.1;
pub const HIGH_RISK_MIN_LX: f64 = 15.0;
pub const HIGH_RISK_UNIFORMITY: f64 = 0.1;
/// Safety equipment: vertical illuminance at it (lx), and the furthest a luminaire may be
/// from it horizontally (m).
pub const EQUIPMENT_MIN_LX: f64 = 5.0;
pub const EQUIPMENT_NEAR_M: f64 = 2.0;
/// Routes are sampled at most this far apart along and across them (m).
pub const ROUTE_STEP: f64 = 0.1;
/// Escape signs: the viewing distance over the pictogram height, for a sign lit from inside
/// and one lit from outside.
pub const SIGN_FACTOR_INTERNAL: f64 = 200.0;
pub const SIGN_FACTOR_EXTERNAL: f64 = 100.0;
/// Smallest luminance of a sign's safety colour (cd/m²), and the furthest a luminaire may be
/// from a sign lit from outside, horizontally (m).
pub const SIGN_MIN_LUMINANCE: f64 = 2.0;
pub const SIGN_NEAR_M: f64 = 2.0;
/// The eye height of someone walking a route (m), for distances to signs.
pub const EYE_HEIGHT: f64 = 1.6;

/// The furthest a sign with a pictogram `size` metres high can be recognised from (m).
pub fn viewing_distance(size: f64, lit_inside: bool) -> f64 {
    size.max(0.0) * if lit_inside { SIGN_FACTOR_INTERNAL } else { SIGN_FACTOR_EXTERNAL }
}

/// The luminance (cd/m²) of a matt colour with luminance factor `factor` under `lux`.
pub fn luminance(lux: f64, factor: f64) -> f64 {
    lux * factor / std::f64::consts::PI
}

/// An escape sign as seen from a route.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SignView {
    /// The middle of its face.
    pub position: DVec3,
    /// The way its face looks (horizontal).
    pub normal: DVec3,
    /// Printed on both faces, as a sign that sticks out from a wall or hangs.
    pub both_sides: bool,
    /// Its viewing distance (m).
    pub distance: f64,
}

impl SignView {
    /// Can someone with their eyes at `eye` recognise the sign? Near enough, in front of a
    /// face, and with no wall of the room `outline` in between.
    pub fn seen_from(&self, eye: DVec3, outline: &[DVec2]) -> bool {
        let to_eye = eye - self.position;
        if to_eye.length() > self.distance {
            return false;
        }
        let facing = to_eye.dot(self.normal);
        if facing <= 1e-9 && !(self.both_sides && facing < -1e-9) {
            return false;
        }
        let (a, b) = (eye.truncate(), self.position.truncate());
        let n = outline.len();
        !(0..n).any(|k| segments_cross(a, b, outline[k], outline[(k + 1) % n]))
    }
}

/// Do two plan segments cross (touching at an end does not count)?
fn segments_cross(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let side = |p: DVec2, q: DVec2, r: DVec2| (q - p).perp_dot(r - p);
    let (d1, d2) = (side(c, d, a), side(c, d, b));
    let (d3, d4) = (side(a, b, c), side(a, b, d));
    d1 * d2 < -1e-12 && d3 * d4 < -1e-12
}

/// Points along the centre line of a route, at most [`ROUTE_STEP`] apart, ends included.
pub fn centre_points(points: &[DVec2]) -> Vec<DVec2> {
    let mut out = Vec::new();
    for (k, w) in points.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        let len = a.distance(b);
        if len < 1e-9 {
            continue;
        }
        let along = ((len / ROUTE_STEP).ceil() as usize).max(1);
        for i in usize::from(k > 0 && !out.is_empty())..=along {
            out.push(a.lerp(b, i as f64 / along as f64));
        }
    }
    out
}

/// For each point of a route's centre line, whether some sign can be recognised from it.
pub fn signs_seen(centre: &[DVec2], signs: &[SignView], outline: &[DVec2]) -> Vec<bool> {
    centre.iter().map(|p| signs.iter().any(|s| s.seen_from(p.extend(EYE_HEIGHT), outline))).collect()
}

/// With any one emergency luminaire failed, the smallest light left at the points (lx), and
/// which luminaire failing leaves the least; None with fewer than two luminaires or no points.
pub fn worst_single_failure(luminaires: &[LuminaireInstance], points: &[(DVec3, DVec3)], occluders: Option<&Occluders>) -> Option<(usize, f64)> {
    if luminaires.len() < 2 || points.is_empty() {
        return None;
    }
    let each: Vec<Vec<f64>> = luminaires
        .iter()
        .map(|l| points.iter().map(|&(p, n)| direct_illuminance_with(std::slice::from_ref(l), p, n, occluders)).collect())
        .collect();
    let total: Vec<f64> = (0..points.len()).map(|i| each.iter().map(|c| c[i]).sum()).collect();
    (0..luminaires.len())
        .map(|k| (k, total.iter().zip(&each[k]).map(|(t, c)| (t - c).max(0.0)).fold(f64::INFINITY, f64::min)))
        .min_by(|a, b| a.1.total_cmp(&b.1))
}

/// The disability glare limits for a luminaire mounted `height` metres above the floor: the
/// largest intensity (cd) within 60°–90° from the downward vertical for escape routes and
/// open areas, and for high-risk task areas.
pub fn glare_limits(height: f64) -> (f64, f64) {
    const TABLE: [(f64, f64, f64); 6] =
        [(2.5, 500.0, 1000.0), (3.0, 900.0, 1800.0), (3.5, 1600.0, 3200.0), (4.0, 2500.0, 5000.0), (4.5, 3500.0, 7000.0), (f64::INFINITY, 5000.0, 10000.0)];
    TABLE.iter().find(|r| height < r.0).map_or((5000.0, 10000.0), |r| (r.1, r.2))
}

/// The largest intensity (cd) of a luminaire within 60°–90° from the downward vertical, at
/// every azimuth (every degree of elevation, every 2° of azimuth).
pub fn max_glare_intensity(l: &LuminaireInstance) -> f64 {
    let mut best: f64 = 0.0;
    for g in 60..=90 {
        let gamma = (g as f64).to_radians();
        for a in 0..180 {
            let az = (2.0 * a as f64).to_radians();
            let d = DVec3::new(gamma.sin() * az.cos(), gamma.sin() * az.sin(), -gamma.cos());
            best = best.max(l.intensity_toward(d));
        }
    }
    best
}

/// The half-width of the part of a route `width` metres wide that is checked.
pub fn checked_half_width(width: f64) -> f64 {
    let w = width.max(0.0);
    if w <= 2.0 { w / 4.0 } else { w / 2.0 - 0.5 }
}

/// Points on the checked part of a route along the centre line `points` (in plan): lines
/// across it at most [`ROUTE_STEP`] apart, each with points at most [`ROUTE_STEP`] apart,
/// edges included.
pub fn route_points(points: &[DVec2], width: f64) -> Vec<DVec2> {
    let half = checked_half_width(width);
    let across = ((2.0 * half / ROUTE_STEP).ceil() as usize).max(1);
    let mut out = Vec::new();
    for (k, w) in points.windows(2).enumerate() {
        let (a, b) = (w[0], w[1]);
        let len = a.distance(b);
        if len < 1e-9 {
            continue;
        }
        let d = (b - a) / len;
        let side = d.perp();
        let along = ((len / ROUTE_STEP).ceil() as usize).max(1);
        // The first segment includes its start; the others start where the last one ended.
        for i in usize::from(k > 0)..=along {
            let c = a + d * (len * i as f64 / along as f64);
            for j in 0..=across {
                out.push(c + side * (-half + 2.0 * half * j as f64 / across as f64));
            }
        }
    }
    out
}

/// Smallest, largest and average of some values.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Range {
    pub min: f64,
    pub max: f64,
    pub avg: f64,
}

impl Range {
    pub fn of(values: impl IntoIterator<Item = f64>) -> Option<Range> {
        let (mut min, mut max, mut sum, mut n) = (f64::INFINITY, f64::NEG_INFINITY, 0.0, 0usize);
        for v in values.into_iter().filter(|v| v.is_finite()) {
            min = min.min(v);
            max = max.max(v);
            sum += v;
            n += 1;
        }
        (n > 0).then(|| Range { min, max, avg: sum / n as f64 })
    }

    /// Largest over smallest (infinite when the smallest is 0 and the largest is not).
    pub fn ratio(&self) -> f64 {
        if self.min > 0.0 {
            self.max / self.min
        } else if self.max > 0.0 {
            f64::INFINITY
        } else {
            1.0
        }
    }

    /// Meets an escape route's or open area's check with smallest illuminance `min_lx`.
    pub fn meets(&self, min_lx: f64) -> bool {
        self.min >= min_lx && self.ratio() <= MAX_RATIO
    }
}

/// Horizontal illuminance on the floor at plan points.
pub fn on_floor(luminaires: &[LuminaireInstance], points: &[DVec2], occluders: Option<&Occluders>) -> Vec<f64> {
    points.iter().map(|p| direct_illuminance_with(luminaires, p.extend(1e-6), DVec3::Z, occluders)).collect()
}

/// The required smallest illuminance on a high-risk task area whose task needs `task_lx`
/// maintained.
pub fn high_risk_min(task_lx: f64) -> f64 {
    (HIGH_RISK_SHARE * task_lx).max(HIGH_RISK_MIN_LX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use photometry::{PhotometricType, Photometry, SourceFormat, Symmetry};
    use std::sync::Arc;

    fn isotropic(cd: f64) -> Arc<Photometry> {
        Arc::new(Photometry {
            format: SourceFormat::Ies,
            manufacturer: String::new(),
            luminaire: "isotropic".into(),
            catalog_number: String::new(),
            metadata: vec![],
            photometric_type: PhotometricType::C,
            symmetry: Symmetry::Rotational,
            h_angles: vec![0.0],
            v_angles: vec![0.0, 90.0, 180.0],
            candela: vec![vec![cd, cd, cd]],
            lamp_lumens: None,
            input_watts: None,
            luminous_width_m: 0.0,
            luminous_length_m: 0.0,
            luminous_height_m: 0.0,
            warnings: vec![],
        })
    }

    #[test]
    fn the_glare_limit_grows_with_mounting_height() {
        assert_eq!(glare_limits(2.4), (500.0, 1000.0));
        assert_eq!(glare_limits(2.5), (900.0, 1800.0));
        assert_eq!(glare_limits(3.2), (1600.0, 3200.0));
        assert_eq!(glare_limits(3.99), (2500.0, 5000.0));
        assert_eq!(glare_limits(4.2), (3500.0, 7000.0));
        assert_eq!(glare_limits(8.0), (5000.0, 10000.0));
    }

    #[test]
    fn a_route_is_checked_across_its_middle() {
        assert!((checked_half_width(1.2) - 0.3).abs() < 1e-12, "a quarter off each side");
        assert!((checked_half_width(2.0) - 0.5).abs() < 1e-12);
        assert!((checked_half_width(3.0) - 1.0).abs() < 1e-12, "0.5 m off each side");
        // A 4 m straight route 1.2 m wide: 41 lines of 7 points, all within 0.3 m of the line.
        let pts = route_points(&[DVec2::ZERO, DVec2::new(4.0, 0.0)], 1.2);
        assert_eq!(pts.len(), 41 * 7);
        assert!(pts.iter().all(|p| p.y.abs() <= 0.3 + 1e-12 && (-1e-12..=4.0 + 1e-12).contains(&p.x)));
        // Around a corner, the shared point is not repeated.
        let bent = route_points(&[DVec2::ZERO, DVec2::new(1.0, 0.0), DVec2::new(1.0, 1.0)], 1.2);
        assert_eq!(bent.len(), (11 + 10) * 7);
    }

    #[test]
    fn floor_illuminance_is_direct_light_only() {
        // 100 cd isotropic at 2.5 m: E = I cos θ / d² straight below and 3 m to the side.
        let l = [LuminaireInstance::new(isotropic(100.0), DVec3::new(0.0, 0.0, 2.5))];
        let e = on_floor(&l, &[DVec2::ZERO, DVec2::new(3.0, 0.0)], None);
        assert!((e[0] - 16.0).abs() < 1e-4, "{}", e[0]);
        let d2: f64 = 2.5 * 2.5 + 9.0;
        assert!((e[1] - 100.0 * (2.5 / d2.sqrt()) / d2).abs() < 1e-4, "{}", e[1]);
        // Its glare intensity is 100 cd in every direction.
        assert!((max_glare_intensity(&l[0]) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn ranges_and_checks() {
        let r = Range::of([2.0, 1.0, 40.0]).unwrap();
        assert_eq!((r.min, r.max), (1.0, 40.0));
        assert!(r.meets(1.0));
        assert!(!Range::of([1.0, 41.0]).unwrap().meets(1.0), "41:1 is too uneven");
        assert!(!Range::of([0.9, 2.0]).unwrap().meets(1.0));
        assert_eq!(Range::of([0.0, 1.0]).unwrap().ratio(), f64::INFINITY);
        assert_eq!(high_risk_min(500.0), 50.0);
        assert_eq!(high_risk_min(100.0), 15.0);
        assert!(Range::of([f64::NAN]).is_none());
    }

    #[test]
    fn signs_are_seen_from_in_front_within_their_distance() {
        assert!((viewing_distance(0.15, true) - 30.0).abs() < 1e-12);
        assert!((viewing_distance(0.15, false) - 15.0).abs() < 1e-12);
        assert!((luminance(62.832, 0.1) - 2.0).abs() < 1e-4);
        // An L-shaped room: a sign on the south wall at x = 1 looking north.
        let room = [DVec2::ZERO, DVec2::new(10.0, 0.0), DVec2::new(10.0, 4.0), DVec2::new(4.0, 4.0), DVec2::new(4.0, 10.0), DVec2::new(0.0, 10.0)];
        let s = SignView { position: DVec3::new(1.0, 1e-4, 2.2), normal: DVec3::Y, both_sides: false, distance: 15.0 };
        let eye = |x, y| DVec3::new(x, y, EYE_HEIGHT);
        assert!(s.seen_from(eye(1.0, 9.0), &room));
        assert!(!s.seen_from(eye(1.0, -1.0), &room), "behind the sign");
        let far = SignView { distance: 5.0, ..s };
        assert!(!far.seen_from(eye(1.0, 9.0), &room), "too far");
        // Round the corner of the L the wall is in the way.
        let s2 = SignView { position: DVec3::new(9.0, 1e-4, 2.2), ..s };
        assert!(!s2.seen_from(eye(2.0, 9.0), &room));
        assert!(s2.seen_from(eye(5.0, 3.0), &room));
        // A sign sticking out from a wall is seen from both sides, but not edge on.
        let p = SignView { position: DVec3::new(5.0, 0.15, 2.2), normal: DVec3::X, both_sides: true, distance: 15.0 };
        assert!(p.seen_from(eye(1.0, 1.0), &room) && p.seen_from(eye(9.0, 1.0), &room));
        assert!(!p.seen_from(eye(5.0, 3.0), &room));
        // The centre line of a bent route: 11 + 10 points.
        let c = centre_points(&[DVec2::ZERO, DVec2::new(1.0, 0.0), DVec2::new(1.0, 1.0)]);
        assert_eq!(c.len(), 21);
        // The first leg runs level with the face; the second leg, going north, is in front of it.
        assert_eq!(signs_seen(&c, &[s], &room).iter().filter(|v| **v).count(), 10);
    }

    #[test]
    fn one_luminaire_failing() {
        let a = LuminaireInstance::new(isotropic(100.0), DVec3::new(0.0, 0.0, 2.5));
        let b = LuminaireInstance::new(isotropic(50.0), DVec3::new(4.0, 0.0, 2.5));
        let pts = [(DVec3::new(0.0, 0.0, 1e-6), DVec3::Z), (DVec3::new(4.0, 0.0, 1e-6), DVec3::Z)];
        assert!(worst_single_failure(std::slice::from_ref(&a), &pts, None).is_none());
        let (k, e) = worst_single_failure(&[a.clone(), b.clone()], &pts, None).unwrap();
        // Losing the brighter one leaves the point under it with b's light only.
        assert_eq!(k, 0);
        let d2: f64 = 2.5 * 2.5 + 16.0;
        assert!((e - 50.0 * (2.5 / d2.sqrt()) / d2).abs() < 1e-6, "{e}");
    }
}
