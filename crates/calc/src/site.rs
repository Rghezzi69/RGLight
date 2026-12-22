//! Outdoor sites: a ground grid lit by luminaires on poles (direct light only: there is no
//! room to reflect it), luminaires aimed at a point, and the light falling on neighbouring
//! properties across the site's boundary.
//!
//! - **Obtrusive light** (CIE 150): the vertical illuminance on a plane along the property
//!   line, facing into the site, at heights from the ground up, at most a limit set by the
//!   environmental zone, lower after curfew.

use crate::{direct_illuminance_with, LuminaireInstance};
use glam::{DVec2, DVec3};

/// Environmental zones of CIE 150, with the largest vertical illuminance on properties (lx)
/// before and after curfew.
pub const ZONES: [(&str, &str, f64, f64); 4] = [
    ("E1", "intrinsically dark: national parks, protected sites", 2.0, 0.0),
    ("E2", "low district brightness: rural areas", 5.0, 1.0),
    ("E3", "medium district brightness: suburbs, small towns", 10.0, 2.0),
    ("E4", "high district brightness: town and city centres", 25.0, 5.0),
];

/// The largest vertical illuminance on properties (lx) in zone `zone` (0 = E1 … 3 = E4).
pub fn trespass_limit(zone: usize, after_curfew: bool) -> f64 {
    let z = ZONES[zone.min(ZONES.len() - 1)];
    if after_curfew { z.3 } else { z.2 }
}

/// Points on the property line: along each edge of the boundary `outline` (counter-clockwise),
/// at most `step` metres apart, ends included, at each height in `heights`. Each comes with
/// the normal into the site (the plane faces the luminaires) and its edge.
pub fn property_line_points(outline: &[DVec2], step: f64, heights: &[f64]) -> Vec<(DVec3, DVec3, usize)> {
    let n = outline.len();
    let mut out = Vec::new();
    for k in 0..n {
        let (a, b) = (outline[k], outline[(k + 1) % n]);
        let len = a.distance(b);
        if len < 1e-9 {
            continue;
        }
        let d = (b - a) / len;
        // Counter-clockwise: the inside is on the left.
        let inward = d.perp().extend(0.0);
        let along = ((len / step.max(0.05)).ceil() as usize).max(1);
        for i in 0..=along {
            let p = a + d * (len * i as f64 / along as f64);
            for &h in heights {
                out.push((p.extend(h) + inward * 1e-6, inward, k));
            }
        }
    }
    out
}

/// Heights for the property line: from the ground to `top` in steps of at most `step`.
pub fn heights_to(top: f64, step: f64) -> Vec<f64> {
    let top = top.max(0.0);
    let n = ((top / step.max(0.05)).ceil() as usize).max(1);
    (0..=n).map(|i| top * i as f64 / n as f64).collect()
}

/// Vertical illuminance at property line points (lx), direct light only.
pub fn vertical_at(luminaires: &[LuminaireInstance], points: &[(DVec3, DVec3, usize)]) -> Vec<f64> {
    points.iter().map(|&(p, n, _)| direct_illuminance_with(luminaires, p, n, None)).collect()
}

/// The rotation and tilt (degrees) that aim a luminaire at `position` with its downward axis
/// (nadir, γ = 0) through `target`.
pub fn aim(position: DVec3, target: DVec3) -> (f64, f64) {
    let d = target - position;
    let horizontal = d.truncate().length();
    if horizontal < 1e-9 {
        return (0.0, if d.z <= 0.0 { 0.0 } else { 180.0 });
    }
    let tilt = horizontal.atan2(-d.z).to_degrees();
    // Tilting turns the nadir towards −x of the luminaire; the rotation turns that to the target.
    let rotation = (d.y.atan2(d.x).to_degrees() + 180.0).rem_euclid(360.0);
    (rotation, tilt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use photometry::{PhotometricType, Photometry, SourceFormat, Symmetry};
    use std::sync::Arc;

    fn spot() -> Arc<Photometry> {
        // 1000 cd straight down, nothing beyond 10°.
        Arc::new(Photometry {
            format: SourceFormat::Ies,
            manufacturer: String::new(),
            luminaire: "spot".into(),
            catalog_number: String::new(),
            metadata: vec![],
            photometric_type: PhotometricType::C,
            symmetry: Symmetry::Rotational,
            h_angles: vec![0.0],
            v_angles: vec![0.0, 10.0, 20.0, 180.0],
            candela: vec![vec![1000.0, 1000.0, 0.0, 0.0]],
            lamp_lumens: None,
            input_watts: None,
            luminous_width_m: 0.0,
            luminous_length_m: 0.0,
            luminous_height_m: 0.0,
            warnings: vec![],
        })
    }

    #[test]
    fn aiming_puts_the_beam_on_the_target() {
        let at = DVec3::new(1.0, 2.0, 8.0);
        for target in [DVec3::new(6.0, 2.0, 0.0), DVec3::new(-3.0, 5.0, 0.0), DVec3::new(1.0, -4.0, 0.0), DVec3::new(1.0, 2.0, 0.0)] {
            let (rotation, tilt) = aim(at, target);
            let l = LuminaireInstance { rotation_deg: rotation, tilt_deg: tilt, ..LuminaireInstance::new(spot(), at) };
            let axis = l.orientation() * DVec3::NEG_Z;
            assert!(axis.angle_between(target - at) < 1e-6, "{target}: axis {axis}");
            // The spot lights its target and not the point under the pole (unless that is the target).
            let e = |p: DVec3| crate::direct_illuminance_with(std::slice::from_ref(&l), p, DVec3::Z, None);
            assert!(e(target) > 0.0);
            if target.truncate().distance(at.truncate()) > 3.0 {
                assert_eq!(e(DVec3::new(at.x, at.y, 0.0)), 0.0);
            }
        }
    }

    #[test]
    fn the_property_line_faces_into_the_site() {
        let square = [DVec2::ZERO, DVec2::new(10.0, 0.0), DVec2::new(10.0, 10.0), DVec2::new(0.0, 10.0)];
        let pts = property_line_points(&square, 1.0, &[0.0, 1.5]);
        // 4 edges of 11 points at 2 heights.
        assert_eq!(pts.len(), 4 * 11 * 2);
        for &(p, n, k) in &pts {
            let centre = DVec3::new(5.0, 5.0, p.z);
            assert!((centre - p).dot(n) > 0.0, "edge {k} faces out");
        }
        assert_eq!(heights_to(6.0, 2.0), vec![0.0, 2.0, 4.0, 6.0]);
        // A luminaire inside lights the boundary plane facing it: E = I cos θ / d².
        let l = LuminaireInstance::new(Arc::new(Photometry { candela: vec![vec![100.0; 4]], ..(*spot()).clone() }), DVec3::new(5.0, 5.0, 1.5));
        let e = vertical_at(std::slice::from_ref(&l), &[(DVec3::new(5.0, 0.0, 1.5), DVec3::Y, 0)]);
        assert!((e[0] - 100.0 / 25.0).abs() < 1e-6, "{}", e[0]);
    }

    #[test]
    fn zone_limits() {
        assert_eq!(trespass_limit(0, false), 2.0);
        assert_eq!(trespass_limit(3, false), 25.0);
        assert_eq!(trespass_limit(1, true), 1.0);
        assert_eq!(trespass_limit(9, true), 5.0);
    }
}
