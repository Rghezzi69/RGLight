//! Results beyond the horizontal workplane: wall and ceiling grids,
//! cylindrical illuminance, and the Unified Glare Rating (UGR, CIE 117:1995).
//!
//! All functions take a radiosity solution for reflected light and shadows;
//! with `None` they give direct light only, without shadows.

use crate::ceiling::Ceiling;
use crate::radiosity::{Furniture, RadiositySolution};
use crate::{grid_values, CalcGrid, GridResult, LuminaireInstance};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::f64::consts::PI;

/// How far in front of a surface its grid points sit (m), so that they are
/// clearly on the room side of it.
const SURFACE_OFFSET: f64 = 0.01;

/// Wall points with furniture this close in front of them (m) count as covered.
pub const HIDDEN_BEHIND: f64 = 0.15;

/// One grid per wall, covering the whole wall from floor to ceiling, with
/// points at cell centres facing into the room. `outline` must be
/// counter-clockwise, as [`geometry::normalise`] returns it. Points covered
/// by furniture within [`HIDDEN_BEHIND`] of the wall are left out. With spacing None, each
/// wall gets the EN 12464-1 spacing for its own size.
pub fn wall_grids(outline: &[DVec2], height: f64, spacing: Option<f64>, furniture: &[Furniture]) -> Vec<CalcGrid> {
    wall_grids_under(outline, &Ceiling::flat(height), spacing, furniture)
}

/// Wall grids up to a flat or sloped ceiling: each grid reaches the wall's highest
/// point, and points above the wall's top are left out.
pub fn wall_grids_under(outline: &[DVec2], ceiling: &Ceiling, spacing: Option<f64>, furniture: &[Furniture]) -> Vec<CalcGrid> {
    let n = outline.len();
    (0..n)
        .map(|k| {
            let (a, b) = (outline[k], outline[(k + 1) % n]);
            let along = b - a;
            let tops: Vec<f64> = [0.0, along.length()]
                .into_iter()
                .chain(ceiling.breaks_along(a, b))
                .map(|s| ceiling.at(a + along.normalize_or_zero() * s))
                .collect();
            let height = tops.iter().copied().fold(0.0, f64::max);
            let sloped = tops.iter().any(|t| (t - height).abs() > 1e-9);
            let sp = spacing.unwrap_or_else(|| crate::en12464_spacing(along.length().max(height))).max(0.01);
            let inward = DVec2::new(-along.y, along.x).normalize_or_zero();
            let mut grid = CalcGrid {
                name: format!("Wall {}", k + 1),
                origin: (a + inward * SURFACE_OFFSET).extend(0.0),
                u: along.extend(0.0),
                v: DVec3::Z * height,
                nu: ((along.length() / sp).ceil() as usize).clamp(1, 2000),
                nv: ((height / sp).ceil() as usize).clamp(1, 2000),
                normal: inward.extend(0.0),
                mask: Vec::new(),
            };
            if !furniture.is_empty() || sloped {
                grid.mask = (0..grid.nu * grid.nv)
                    .map(|i| {
                        // Leave out wall hidden behind furniture standing against it, and above the top.
                        let p = grid.point(i % grid.nu, i / grid.nu);
                        let front = p + grid.normal * HIDDEN_BEHIND;
                        !furniture.iter().any(|f| f.contains(p) || f.contains(front)) && p.z < ceiling.at(p.truncate())
                    })
                    .collect();
            }
            grid
        })
        .collect()
}

/// A grid just below the ceiling, measuring the light falling on it.
pub fn ceiling_grid(outline: &[DVec2], height: f64, spacing: f64, furniture: &[Furniture]) -> CalcGrid {
    let mut grid = CalcGrid::horizontal_in(outline, height - SURFACE_OFFSET, 0.0, spacing, furniture);
    grid.name = "Ceiling".into();
    grid.normal = -DVec3::Z;
    grid
}

/// Grids just under a flat or sloped ceiling: one per ceiling plane, in that plane,
/// each with the points where that plane is the ceiling.
pub fn ceiling_grids(outline: &[DVec2], ceiling: &Ceiling, spacing: f64, furniture: &[Furniture]) -> Vec<CalcGrid> {
    if ceiling.is_flat() {
        return vec![ceiling_grid(outline, ceiling.planes[0].z0, spacing, furniture)];
    }
    let plan = CalcGrid::horizontal_in(outline, 0.0, 0.0, spacing, &[]);
    (0..ceiling.planes.len())
        .map(|k| {
            let plane = ceiling.planes[k];
            let normal = plane.normal();
            let lift = |p: DVec2| p.extend(plane.at(p));
            let o = plan.origin.truncate();
            let (u, v) = (plan.u.truncate(), plan.v.truncate());
            let mut grid = CalcGrid {
                name: if ceiling.planes.len() > 1 { format!("Ceiling {}", k + 1) } else { "Ceiling".into() },
                origin: lift(o) + normal * SURFACE_OFFSET,
                u: lift(o + u) - lift(o),
                v: lift(o + v) - lift(o),
                nu: plan.nu,
                nv: plan.nv,
                normal,
                mask: Vec::new(),
            };
            grid.mask = (0..grid.nu * grid.nv)
                .map(|i| {
                    let p = grid.point(i % grid.nu, i / grid.nu);
                    plan.is_active(i % grid.nu, i / grid.nu)
                        && ceiling.plane_at(p.truncate()) == k
                        && !furniture.iter().any(|f| f.contains(p))
                })
                .collect();
            grid
        })
        .collect()
}

/// A horizontal grid of points for cylindrical illuminance at `height`
/// (EN 12464-1: 1.2 m for seated people, 1.6 m standing).
pub fn cylindrical_grid(
    outline: &[DVec2],
    height: f64,
    margin: f64,
    spacing: f64,
    furniture: &[Furniture],
) -> CalcGrid {
    let mut grid = CalcGrid::horizontal_in(outline, height, margin, spacing, furniture);
    grid.name = "Cylindrical".into();
    grid
}

/// Cylindrical illuminance (lx) at a point: the average illuminance on the
/// curved surface of a very small vertical cylinder there. A source at angle
/// ε from the vertical, intensity I, distance d gives I·sin ε / (π d²).
pub fn cylindrical_illuminance(
    luminaires: &[LuminaireInstance],
    solution: Option<&RadiositySolution>,
    point: DVec3,
) -> f64 {
    let occ = solution.and_then(|s| s.occluders());
    let source = |from: DVec3, intensity: &dyn Fn(DVec3) -> f64| {
        let w = point - from;
        let d2 = w.length_squared();
        if d2 < 1e-12 {
            return 0.0;
        }
        let sin_e = w.truncate().length() / d2.sqrt();
        intensity(w / d2.sqrt()) * sin_e / (PI * d2)
    };
    let direct: f64 = luminaires
        .iter()
        .filter(|l| !occ.is_some_and(|o| o.blocked(l.position, point)))
        .map(|l| source(l.position, &|dir| l.intensity_toward(dir)))
        .sum();
    let Some(sol) = solution else { return direct };
    // Reflected light: each patch is treated as a Lambertian source with
    // intensity M·A·cos θ / π, which holds when the point is a few patch
    // sizes away (true at 1.2 m with the usual 0.5 m border).
    let reflected: f64 = sol
        .patches
        .iter()
        .zip(&sol.exitance)
        .filter(|&(_, &m)| m > 0.0)
        .map(|(p, &m)| {
            let from = p.centre + p.normal * 1e-6;
            if occ.is_some_and(|o| o.blocked(point, from)) {
                return 0.0;
            }
            source(from, &|dir| (m * p.area * p.normal.dot(dir)).max(0.0) / PI)
        })
        .sum();
    direct + reflected
}

/// Cylindrical illuminance on every grid point, times the maintenance factor.
pub fn compute_cylindrical(
    luminaires: &[LuminaireInstance],
    grid: &CalcGrid,
    maintenance_factor: f64,
    solution: Option<&RadiositySolution>,
) -> GridResult {
    grid_values(grid, |p| cylindrical_illuminance(luminaires, solution, p) * maintenance_factor)
}

/// Guth position index p (CIE 117:1995). `tau_deg` is the angle between the
/// vertical plane through the line of sight and the plane through the line of
/// sight and the source; `sigma_deg` is the angle between the line of sight
/// and the direction of the source.
pub fn guth_position_index(tau_deg: f64, sigma_deg: f64) -> f64 {
    let (t, s) = (tau_deg, sigma_deg);
    let ln_p = (35.2 - 0.31889 * t - 1.22 * (-2.0 * t / 9.0).exp()) * 1e-3 * s
        + (21.0 + 0.26667 * t - 0.002963 * t * t) * 1e-5 * s * s;
    ln_p.exp()
}

/// Luminous areas below this size use the small-source form of the UGR
/// formula (CIE 147:2002), m².
const SMALL_SOURCE_AREA: f64 = 0.005;

/// Area of a luminaire's luminous opening as seen from direction `toward`
/// (unit vector from the luminaire, in the room), m². A negative width or
/// length in the file means a circular opening of that diameter (IES LM-63).
pub fn projected_luminous_area(lum: &LuminaireInstance, toward: DVec3) -> f64 {
    let ph = &lum.photometry;
    let local = lum.orientation().inverse() * toward;
    let h = ph.luminous_height_m.abs();
    if ph.luminous_width_m < 0.0 || ph.luminous_length_m < 0.0 {
        let d = ph.luminous_width_m.abs().max(ph.luminous_length_m.abs());
        PI * d * d / 4.0 * local.z.abs() + d * h * local.truncate().length()
    } else {
        // Length along C0 (local x), width along C90 (local y).
        let (l, w) = (ph.luminous_length_m, ph.luminous_width_m);
        l * w * local.z.abs() + w * h * local.x.abs() + l * h * local.y.abs()
    }
}

/// Area of the luminous opening seen from straight below, m².
fn luminous_area(lum: &LuminaireInstance) -> f64 {
    let ph = &lum.photometry;
    if ph.luminous_width_m < 0.0 || ph.luminous_length_m < 0.0 {
        let d = ph.luminous_width_m.abs().max(ph.luminous_length_m.abs());
        PI * d * d / 4.0
    } else {
        ph.luminous_width_m * ph.luminous_length_m
    }
}

/// The outcome of a UGR calculation for one observer and viewing direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ugr {
    /// No luminaire above eye level in the field of view.
    NoGlareSource,
    /// No reflected light reaches the eye, so the background luminance is
    /// zero and the formula has no finite value.
    NoBackground,
    Value(f64),
}

impl Ugr {
    pub fn value(self) -> Option<f64> {
        match self {
            Ugr::Value(v) => Some(v),
            _ => None,
        }
    }
}

/// Unified Glare Rating (CIE 117:1995) for an observer at `eye` looking
/// horizontally along `view`:
///
/// UGR = 8 log₁₀( 0.25 / L_b · Σ L² ω / p² )
///
/// L is each luminaire's average luminance toward the eye, ω the solid angle of
/// its luminous area, p the Guth position index, and L_b the background
/// luminance, taken as the reflected (indirect) illuminance at the eye on a
/// vertical plane facing `view`, divided by π. Only luminaires in front of
/// the observer and above eye level count, as in CIE 117. Values are for new
/// luminaires (maintenance factor 1).
pub fn ugr(luminaires: &[LuminaireInstance], solution: Option<&RadiositySolution>, eye: DVec3, view: DVec3) -> Ugr {
    let view = DVec3::new(view.x, view.y, 0.0).normalize_or_zero();
    let side = view.cross(DVec3::Z);
    let occ = solution.and_then(|s| s.occluders());
    let mut sum = 0.0;
    for lum in luminaires {
        let r = lum.position - eye;
        let d = r.length();
        let (ahead, up, lateral) = (r.dot(view), r.z, r.dot(side));
        if d < 1e-6 || ahead <= 0.0 || up <= 0.0 || occ.is_some_and(|o| o.blocked(eye, lum.position)) {
            continue;
        }
        let tau = lateral.abs().atan2(up).to_degrees();
        let sigma = (ahead / d).clamp(-1.0, 1.0).acos().to_degrees();
        let p = guth_position_index(tau, sigma);
        let to_eye = -r / d;
        let intensity = lum.intensity_toward(to_eye);
        if intensity <= 0.0 {
            continue;
        }
        let area = projected_luminous_area(lum, to_eye);
        sum += if luminous_area(lum) < SMALL_SOURCE_AREA || area < 1e-9 {
            // Small sources: L²ω is replaced by 200 I² / r² (CIE 147).
            200.0 * intensity * intensity / (d * d) / (p * p)
        } else {
            let luminance = intensity / area;
            let omega = area / (d * d);
            luminance * luminance * omega / (p * p)
        };
    }
    if sum <= 0.0 {
        return Ugr::NoGlareSource;
    }
    let background = solution.map_or(0.0, |s| s.indirect_at(eye, view)) / PI;
    if background <= 1e-9 {
        return Ugr::NoBackground;
    }
    Ugr::Value(8.0 * (0.25 / background * sum).log10())
}

/// One observer position and direction in a UGR survey.
#[derive(Clone, Copy, Debug)]
pub struct UgrPoint {
    pub eye: DVec3,
    /// Viewing direction, degrees anticlockwise from +X (0, 90, 180, 270).
    pub view_deg: f64,
    pub ugr: Ugr,
}

/// UGR at observer positions on a grid at eye height, each looking along the
/// four room axes. Positions inside furniture are skipped.
pub fn ugr_survey(
    luminaires: &[LuminaireInstance],
    solution: Option<&RadiositySolution>,
    observers: &CalcGrid,
) -> Vec<UgrPoint> {
    let eyes: Vec<DVec3> = (0..observers.nu * observers.nv)
        .filter(|&k| observers.is_active(k % observers.nu, k / observers.nu))
        .map(|k| observers.point(k % observers.nu, k / observers.nu))
        .collect();
    eyes.par_iter()
        .flat_map_iter(|&eye| {
            [0.0_f64, 90.0, 180.0, 270.0].into_iter().map(move |deg| {
                let r = deg.to_radians();
                UgrPoint { eye, view_deg: deg, ugr: ugr(luminaires, solution, eye, DVec3::new(r.cos(), r.sin(), 0.0)) }
            })
        })
        .collect()
}

/// The highest UGR value in a survey, if any point has one.
pub fn worst_ugr(points: &[UgrPoint]) -> Option<UgrPoint> {
    points
        .iter()
        .filter(|p| p.ugr.value().is_some())
        .max_by(|a, b| a.ugr.value().unwrap().total_cmp(&b.ugr.value().unwrap()))
        .copied()
}

/// Observer grid for a UGR survey: eye `height`, `margin` from the walls,
/// about `spacing` apart, not inside furniture.
pub fn observer_grid(outline: &[DVec2], height: f64, margin: f64, spacing: f64, furniture: &[Furniture]) -> CalcGrid {
    let mut grid = CalcGrid::horizontal_in(outline, height, margin, spacing, furniture);
    grid.name = "UGR observers".into();
    grid
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::radiosity::{solve, Reflectances, Scene};
    use photometry::{PhotometricType, Photometry, SourceFormat, Symmetry};
    use std::sync::Arc;

    fn isotropic(cd: f64, size: f64) -> Arc<Photometry> {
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
            luminous_width_m: size,
            luminous_length_m: size,
            luminous_height_m: 0.0,
            warnings: vec![],
        })
    }

    use crate::geometry;

    fn square(side: f64) -> Vec<DVec2> {
        geometry::normalise(&[DVec2::ZERO, DVec2::new(side, 0.0), DVec2::new(side, side), DVec2::new(0.0, side)])
    }

    #[test]
    fn wall_grids_cover_each_wall_facing_inward() {
        let o = square(4.0);
        let grids = wall_grids(&o, 3.0, Some(0.5), &[]);
        assert_eq!(grids.len(), 4);
        let centre = DVec3::new(2.0, 2.0, 1.5);
        for g in &grids {
            assert_eq!((g.nu, g.nv), (8, 6));
            // The normal points from the wall toward the room centre.
            let p = g.point(g.nu / 2, g.nv / 2);
            assert!(g.normal.dot(centre - p) > 0.0, "{}", g.name);
            assert!((g.u.length() - 4.0).abs() < 1e-9 && (g.v.z - 3.0).abs() < 1e-9);
        }
    }

    #[test]
    fn cylindrical_illuminance_of_a_point_source() {
        let i = 1000.0;
        // Straight overhead: no light on a vertical cylinder.
        let above = [LuminaireInstance::new(isotropic(i, 0.0), DVec3::new(0.0, 0.0, 2.0))];
        assert!(cylindrical_illuminance(&above, None, DVec3::ZERO).abs() < 1e-9);
        // Level with the point, 2 m away: I / (π d²).
        let level = [LuminaireInstance::new(isotropic(i, 0.0), DVec3::new(2.0, 0.0, 0.0))];
        let e = cylindrical_illuminance(&level, None, DVec3::ZERO);
        assert!((e - i / (PI * 4.0)).abs() < 1e-9);
        // Equals the average over azimuth of vertical illuminance (checked numerically).
        let lum = [LuminaireInstance::new(isotropic(i, 0.0), DVec3::new(1.0, 0.5, 1.5))];
        let n = 3600;
        let avg: f64 = (0..n)
            .map(|k| {
                let a = 2.0 * PI * k as f64 / n as f64;
                crate::direct_illuminance(&lum, DVec3::ZERO, DVec3::new(a.cos(), a.sin(), 0.0))
            })
            .sum::<f64>()
            / n as f64;
        let e = cylindrical_illuminance(&lum, None, DVec3::ZERO);
        assert!((e - avg).abs() / avg < 1e-3, "{e} vs {avg}");
    }

    #[test]
    fn guth_index_is_one_on_the_line_of_sight_and_grows_away_from_it() {
        assert!((guth_position_index(0.0, 0.0) - 1.0).abs() < 1e-12);
        let p = [10.0, 30.0, 50.0, 70.0].map(|s| guth_position_index(0.0, s));
        assert!(p.windows(2).all(|w| w[1] > w[0]));
        // Directly above the line of sight (T/R = 0): the Guth tables give about
        // 2.9 at H/R = 0.5 and about 7 at H/R = 1.
        let half = guth_position_index(0.0, 0.5f64.atan().to_degrees());
        assert!((2.7..3.0).contains(&half), "{half}");
        let one = guth_position_index(0.0, 45.0);
        assert!((6.5..7.5).contains(&one), "{one}");
    }

    #[test]
    fn ugr_matches_a_hand_calculation() {
        // One 0.6 × 0.6 m luminaire, isotropic 1000 cd, 2 m ahead and 1 m up.
        let lum = [LuminaireInstance::new(isotropic(1000.0, 0.6), DVec3::new(2.0, 0.0, 2.2))];
        let eye = DVec3::new(0.0, 0.0, 1.2);
        let scene = Scene::new(square(6.0), 3.0, Reflectances { ceiling: 0.7, walls: 0.5, floor: 0.2 });
        let sol = solve(&scene, &lum, 1e-5);
        let got = ugr(&lum, Some(&sol), eye, DVec3::X).value().unwrap();

        let d: f64 = 5f64.sqrt();
        let area = 0.36 * (1.0 / d); // seen 1/√5 off the vertical axis of the opening
        let l = 1000.0 / area;
        let omega = area / (d * d);
        let sigma = (2.0 / d).acos().to_degrees();
        let p = guth_position_index(0.0, sigma);
        let lb = sol.indirect_at(eye, DVec3::X) / PI;
        let expected = 8.0 * (0.25 / lb * l * l * omega / (p * p)).log10();
        assert!((got - expected).abs() < 1e-9, "{got} vs {expected}");
    }

    #[test]
    fn ugr_ignores_luminaires_behind_or_below_the_eye() {
        let behind = [LuminaireInstance::new(isotropic(1000.0, 0.6), DVec3::new(-2.0, 0.0, 2.5))];
        assert_eq!(ugr(&behind, None, DVec3::new(0.0, 0.0, 1.2), DVec3::X), Ugr::NoGlareSource);
        let below = [LuminaireInstance::new(isotropic(1000.0, 0.6), DVec3::new(2.0, 0.0, 1.0))];
        assert_eq!(ugr(&below, None, DVec3::new(0.0, 0.0, 1.2), DVec3::X), Ugr::NoGlareSource);
        let ahead = [LuminaireInstance::new(isotropic(1000.0, 0.6), DVec3::new(2.0, 0.0, 2.5))];
        assert_eq!(ugr(&ahead, None, DVec3::new(0.0, 0.0, 1.2), DVec3::X), Ugr::NoBackground);
    }

    #[test]
    fn more_light_from_the_same_luminaires_means_more_glare() {
        // Doubling intensity doubles L² ω (×4 in L², same ω) and doubles L_b: UGR rises by 8·log10(2).
        let scene = Scene::new(square(6.0), 3.0, Reflectances { ceiling: 0.7, walls: 0.5, floor: 0.2 });
        let eye = DVec3::new(0.5, 3.0, 1.2);
        let at = |cd: f64| {
            let lums: Vec<_> = (0..4)
                .map(|k| LuminaireInstance::new(isotropic(cd, 0.6), DVec3::new(1.5 + k as f64, 3.0, 2.9)))
                .collect();
            let sol = solve(&scene, &lums, 1e-6);
            ugr(&lums, Some(&sol), eye, DVec3::X).value().unwrap()
        };
        let (a, b) = (at(500.0), at(1000.0));
        assert!((b - a - 8.0 * 2f64.log10()).abs() < 1e-3, "{a} → {b}");
    }
}
