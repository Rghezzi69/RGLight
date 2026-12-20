//! Daylight through windows and rooflights: the daylight factor.
//!
//! The daylight factor (DF) at a point is the illuminance there as a
//! percentage of the illuminance on an unobstructed horizontal plane outdoors
//! under the same sky (direct sunlight excluded). Here the outdoor horizontal
//! illuminance is fixed at [`OUTDOOR`] = 100 lx, so an illuminance computed
//! inside is the daylight factor in per cent.
//!
//! The DF is the sum of three parts:
//! - the sky component: light from the sky seen through an opening;
//! - the externally reflected component: light from the ground outside, a
//!   diffuse plane lit by the whole unobstructed sky (no outside buildings);
//! - the internally reflected component: that light after reflection in the
//!   room, found with the same radiosity solution as electric light.
//!
//! An opening is split into cells; each cell contributes its exact
//! configuration factor (Lambert's contour integral) times the luminance seen
//! through its centre and the glazing's transmittance in that direction.
//! Vertical openings are split at the point's eye level so the sky/ground
//! boundary (the horizon) is exact.
//!
//! An opening can have depth: the reveal of a window in a thick wall, or the
//! well of a rooflight. Light then has to pass both the inner and the outer
//! face of the opening. Seen from a point, the outer face projects onto the
//! inner one as a smaller rectangle with the same sides, so the part of the
//! opening through which the point sees outside is found exactly. Reveals
//! block light but do not reflect it.
//!
//! Skies: the CIE standard overcast sky, L(γ) = Lz (1 + 2 sin γ) / 3
//! (CIE S 011 / ISO 15469 type 1), and the uniform sky (CIE type 0).
//! Clear glass transmits less at oblique incidence; that is modelled by the
//! Fresnel equations for one pane of refractive index 1.52.

use crate::geometry;
use crate::radiosity::{form_factor_point_to_polygon, Occluders, Prepared, RadiositySolution, Scene, Surface};
use crate::{CalcGrid, GridResult};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::f64::consts::PI;

/// Unobstructed outdoor horizontal illuminance the sky is scaled to (lx):
/// with 100 lx outside, an illuminance inside equals the daylight factor in %.
pub const OUTDOOR: f64 = 100.0;

/// Refractive index of ordinary float glass.
pub const GLASS_INDEX: f64 = 1.52;

/// Diffuse reflectance given to glazing when it reflects light back into the room.
pub const GLASS_REFLECTANCE: f64 = 0.08;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sky {
    /// CIE standard overcast sky: three times brighter at the zenith than at the horizon.
    #[default]
    CieOvercast,
    /// Uniform sky: the same luminance in every direction.
    Uniform,
}

impl Sky {
    /// Luminance (cd/m²) toward a direction with sine of altitude `sin_alt`,
    /// scaled so the unobstructed horizontal illuminance is [`OUTDOOR`].
    pub fn luminance(self, sin_alt: f64) -> f64 {
        match self {
            Sky::Uniform => OUTDOOR / PI,
            // E_h = 7π Lz / 9 for the CIE overcast sky.
            Sky::CieOvercast => OUTDOOR * 9.0 / (7.0 * PI) * (1.0 + 2.0 * sin_alt.clamp(0.0, 1.0)) / 3.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DaylightSettings {
    pub sky: Sky,
    /// Diffuse reflectance of the ground outside (0.2 is the usual assumption).
    pub ground_reflectance: f64,
}

impl Default for DaylightSettings {
    fn default() -> Self {
        Self { sky: Sky::CieOvercast, ground_reflectance: 0.2 }
    }
}

impl DaylightSettings {
    /// Luminance of the ground outside: a diffuse plane under the unobstructed sky.
    pub fn ground_luminance(&self) -> f64 {
        self.ground_reflectance.clamp(0.0, 1.0) * OUTDOOR / PI
    }
}

/// Where an opening is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Placement {
    /// A window in the wall along outline edge `wall` (corner `wall` to `wall + 1`
    /// of the anticlockwise outline): from `start` to `end` metres along the
    /// wall, from `bottom` (sill) to `top` (head) metres above the floor.
    Wall { wall: usize, start: f64, end: f64, bottom: f64, top: f64 },
    /// A rooflight: a rectangle in the ceiling, centred at `centre` in plan,
    /// `size` along its own axes, turned `rotation_deg` anticlockwise.
    Roof { centre: DVec2, size: DVec2, rotation_deg: f64 },
}

/// A window or rooflight.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Opening {
    pub placement: Placement,
    /// Light transmittance at normal incidence (0–1), including any
    /// allowance for frames and dirt; 1 for an open, unglazed hole.
    pub transmittance: f64,
    /// Glass: transmittance falls at oblique incidence. Unglazed openings transmit equally at all angles.
    pub glazed: bool,
    /// Depth of the reveal (wall thickness) or rooflight well, from the inner face outwards (m).
    pub depth: f64,
}

impl Opening {
    /// Diffuse reflectance of the opening seen from inside.
    pub fn reflectance(&self) -> f64 {
        if self.glazed { GLASS_REFLECTANCE } else { 0.0 }
    }

    /// Wall opening clamped to its wall: (wall, start, end, bottom, top), or None.
    pub fn wall_rect(&self, outline: &[DVec2], height: f64) -> Option<(usize, f64, f64, f64, f64)> {
        let Placement::Wall { wall, start, end, bottom, top } = self.placement else { return None };
        let n = outline.len();
        if wall >= n {
            return None;
        }
        let len = outline[wall].distance(outline[(wall + 1) % n]);
        let (s0, s1) = (start.min(end).clamp(0.0, len), start.max(end).clamp(0.0, len));
        let (z0, z1) = (bottom.min(top).clamp(0.0, height), bottom.max(top).clamp(0.0, height));
        (s1 - s0 > 1e-3 && z1 - z0 > 1e-3).then_some((wall, s0, s1, z0, z1))
    }

    /// Rooflight corners in plan, anticlockwise.
    pub fn roof_corners(&self) -> Option<[DVec2; 4]> {
        let Placement::Roof { centre, size, rotation_deg } = self.placement else { return None };
        let a = rotation_deg.to_radians();
        let (ex, ey) = (DVec2::new(a.cos(), a.sin()), DVec2::new(-a.sin(), a.cos()));
        let (hx, hy) = (ex * size.x.abs() * 0.5, ey * size.y.abs() * 0.5);
        (size.x.abs() > 1e-3 && size.y.abs() > 1e-3).then_some([
            centre - hx - hy,
            centre + hx - hy,
            centre + hx + hy,
            centre - hx + hy,
        ])
    }
}

/// Transmittance of one non-absorbing pane of refractive index `n` at an
/// angle of incidence with cosine `cos_i` (Fresnel equations, unpolarised
/// light, multiple reflections between the faces added incoherently).
pub fn pane_transmittance(n: f64, cos_i: f64) -> f64 {
    let ci = cos_i.clamp(0.0, 1.0);
    if ci <= 0.0 {
        return 0.0;
    }
    let si = (1.0 - ci * ci).sqrt();
    let ct = (1.0 - (si / n).powi(2)).sqrt();
    let rs = ((ci - n * ct) / (ci + n * ct)).powi(2);
    let rp = ((n * ci - ct) / (n * ci + ct)).powi(2);
    0.5 * ((1.0 - rs) / (1.0 + rs) + (1.0 - rp) / (1.0 + rp))
}

/// Glass transmittance at incidence `cos_i` relative to normal incidence.
pub fn glazing_angle_factor(cos_i: f64) -> f64 {
    pane_transmittance(GLASS_INDEX, cos_i) / pane_transmittance(GLASS_INDEX, 1.0)
}

/// An opening as a light source: a rectangle origin + s·u + t·v (s, t in 0–1)
/// in the room, facing into it, clipped in plan to `clip` when given.
#[derive(Clone, Debug)]
struct Aperture {
    origin: DVec3,
    u: DVec3,
    v: DVec3,
    /// Unit normal pointing into the room.
    normal: DVec3,
    transmittance: f64,
    glazed: bool,
    /// u is vertical (a wall opening): split at the horizon.
    vertical: bool,
    /// Reveal depth: the outer face is this far outside the inner one (m).
    depth: f64,
    /// Plane a rooflight lies in, for lifting plan points onto it.
    plane: Option<crate::ceiling::CeilingPlane>,
    /// Convex plan pieces the rectangle is cut to (rooflights reaching outside the room).
    clip: Option<Vec<Vec<DVec2>>>,
}

impl Aperture {
    /// Coordinates (s, t) of the in-plane vector `rel` along u and v (u and v need not be square).
    fn param(&self, rel: DVec3) -> (f64, f64) {
        let (uu, uv, vv) = (self.u.dot(self.u), self.u.dot(self.v), self.v.dot(self.v));
        let (ru, rv) = (rel.dot(self.u), rel.dot(self.v));
        let det = uu * vv - uv * uv;
        if det.abs() < 1e-18 {
            return (0.0, 0.0);
        }
        ((ru * vv - rv * uv) / det, (rv * uu - ru * uv) / det)
    }

    /// The (s, t) ranges of the inner face through which `p` also sees through the outer
    /// face, which is the same rectangle `depth` further out. None when nothing is seen.
    fn visible(&self, p: DVec3) -> Option<((f64, f64), (f64, f64))> {
        if self.depth <= 0.0 {
            return Some(((0.0, 1.0), (0.0, 1.0)));
        }
        let d = (p - self.origin).dot(self.normal);
        let (sp, tp) = self.param(p - self.normal * d - self.origin);
        // The outer face seen from p, projected onto the inner one: scaled by k about p's foot.
        let k = d / (d + self.depth);
        let range = |c: f64| {
            let (lo, hi) = ((c * (1.0 - k)).max(0.0), (c * (1.0 - k) + k).min(1.0));
            (hi - lo > 1e-9).then_some((lo, hi))
        };
        Some((range(sp)?, range(tp)?))
    }
}

/// The openings of a scene as daylight sources.
#[derive(Clone, Debug)]
pub struct Daylight {
    apertures: Vec<Aperture>,
    pub settings: DaylightSettings,
}

/// Cells across an opening side per unit of (side length / distance).
const CELLS_PER_RATIO: f64 = 8.0;
const MAX_CELLS: usize = 24;

impl Daylight {
    pub fn new(scene: &Scene, settings: DaylightSettings) -> Self {
        let outline = geometry::normalise(&scene.outline);
        let n = outline.len();
        let ceiling = scene.ceiling();
        let pieces = geometry::convex_pieces(&outline);
        let mut apertures = Vec::new();
        for o in &scene.openings {
            let t = o.transmittance.clamp(0.0, 1.0);
            let depth = o.depth.max(0.0);
            if let Some((k, s0, s1, z0, z1)) = scene.window_rect(o) {
                let (a, b) = (outline[k], outline[(k + 1) % n]);
                let dir = ((b - a) / a.distance(b)).extend(0.0);
                apertures.push(Aperture {
                    origin: (a.extend(0.0)) + dir * s0 + DVec3::Z * z0,
                    u: DVec3::Z * (z1 - z0),
                    v: dir * (s1 - s0),
                    normal: DVec3::Z.cross(dir),
                    transmittance: t,
                    glazed: o.glazed,
                    vertical: true,
                    depth,
                    plane: None,
                    clip: None,
                });
            } else if let Some(c) = o.roof_corners() {
                let inside = c.iter().all(|&p| geometry::contains(&outline, p) || geometry::distance_to_boundary(&outline, p) < 1e-9)
                    && pieces.len() == 1;
                let clip = if inside {
                    None
                } else {
                    let parts: Vec<Vec<DVec2>> = pieces
                        .iter()
                        .map(|piece| geometry::clip_convex(&c, piece))
                        .filter(|p| p.len() >= 3 && geometry::signed_area(p) > 1e-8)
                        .collect();
                    if parts.is_empty() {
                        continue;
                    }
                    Some(parts)
                };
                // In the ceiling plane at its centre. Origin at corner 0; u along the
                // first edge, v along the last, so u × v points down.
                let centre = (c[0] + c[2]) * 0.5;
                let plane = ceiling.planes[ceiling.plane_at(centre)];
                let lift = |p: DVec2| p.extend(plane.at(p));
                apertures.push(Aperture {
                    origin: lift(c[0]),
                    u: lift(c[3]) - lift(c[0]),
                    v: lift(c[1]) - lift(c[0]),
                    normal: plane.normal(),
                    transmittance: t,
                    glazed: o.glazed,
                    vertical: false,
                    depth,
                    plane: Some(plane),
                    clip,
                });
            }
        }
        Self { apertures, settings }
    }

    pub fn has_openings(&self) -> bool {
        !self.apertures.is_empty()
    }

    /// Sky plus externally reflected component (%) at `point` on a surface
    /// facing `normal`, with obstruction by `occluders`.
    pub fn direct_at(&self, point: DVec3, normal: DVec3, occluders: Option<&Occluders>) -> f64 {
        let n = normal.normalize_or_zero();
        self.apertures.iter().map(|a| self.through(a, point, n, occluders)).sum()
    }

    fn through(&self, a: &Aperture, p: DVec3, n: DVec3, occ: Option<&Occluders>) -> f64 {
        // Points on or outside the opening's plane see nothing through it.
        if (p - a.origin).dot(a.normal) <= 1e-9 {
            return 0.0;
        }
        // The part seen through the outer face too: (s, t) ranges of the inner face.
        let Some(((su0, su1), (tv0, tv1))) = a.visible(p) else { return 0.0 };
        // Distance to the rectangle, for choosing the cell size.
        let (s, t) = a.param(p - a.origin);
        let (s, t) = (s.clamp(su0, su1), t.clamp(tv0, tv1));
        let dist = p.distance(a.origin + a.u * s + a.v * t).max(1e-6);
        let cells = |len: f64| ((CELLS_PER_RATIO * len / dist).ceil() as usize).clamp(4, MAX_CELLS);
        let nv = cells(a.v.length() * (tv1 - tv0));
        // Ranges along u: split at the point's height for a vertical opening.
        let mut ranges = vec![(su0, su1)];
        if a.vertical {
            let h = (p.z - a.origin.z) / a.u.z;
            if h > su0 + 1e-9 && h < su1 - 1e-9 {
                ranges = vec![(su0, h), (h, su1)];
            }
        }
        let ground = self.settings.ground_luminance();
        let mut e = 0.0;
        for (u0, u1) in ranges {
            let nu = cells(a.u.length() * (u1 - u0));
            for i in 0..nu {
                let (s0, s1) = (u0 + (u1 - u0) * i as f64 / nu as f64, u0 + (u1 - u0) * (i + 1) as f64 / nu as f64);
                for j in 0..nv {
                    let (t0, t1) = (tv0 + (tv1 - tv0) * j as f64 / nv as f64, tv0 + (tv1 - tv0) * (j + 1) as f64 / nv as f64);
                    let at = |s: f64, t: f64| a.origin + a.u * s + a.v * t;
                    let poly = vec![at(s0, t0), at(s1, t0), at(s1, t1), at(s0, t1)];
                    if let Some(parts) = &a.clip {
                        // Rooflight partly outside the room: keep the parts inside, one by one.
                        let lift = |v: DVec2| v.extend(a.plane.map_or(a.origin.z, |pl| pl.at(v)));
                        let cell: Vec<DVec2> = poly.iter().map(|q| q.truncate()).collect();
                        let ccw = if geometry::signed_area(&cell) < 0.0 { cell.iter().rev().copied().collect() } else { cell };
                        for part in parts {
                            let c = geometry::clip_convex(&ccw, part);
                            if c.len() >= 3 {
                                let q: Vec<DVec3> = c.iter().map(|&v| lift(v)).collect();
                                e += self.cell(a, p, n, &q, ground, occ);
                            }
                        }
                        continue;
                    }
                    e += self.cell(a, p, n, &poly, ground, occ);
                }
            }
        }
        e
    }

    /// π · L · τ · F for one cell, F its configuration factor from the point.
    fn cell(&self, a: &Aperture, p: DVec3, n: DVec3, poly: &[DVec3], ground: f64, occ: Option<&Occluders>) -> f64 {
        let f = form_factor_point_to_polygon(p, n, poly);
        if f <= 0.0 {
            return 0.0;
        }
        let centre = poly.iter().copied().sum::<DVec3>() / poly.len() as f64;
        if occ.is_some_and(|o| o.blocked(p, centre + a.normal * 1e-6)) {
            return 0.0;
        }
        let dir = (centre - p).normalize();
        let lum = if dir.z >= 0.0 { self.settings.sky.luminance(dir.z) } else { ground };
        let tau = if a.glazed {
            a.transmittance * glazing_angle_factor(dir.dot(-a.normal))
        } else {
            a.transmittance
        };
        PI * lum * tau * f
    }
}

/// Daylight in a room: the inter-reflected solution and the sources.
#[derive(Clone, Debug)]
pub struct DaylightSolution {
    /// Daylight factor (%) on each surface patch, after inter-reflection.
    pub radiosity: RadiositySolution,
    pub daylight: Daylight,
}

impl DaylightSolution {
    /// Sky + externally reflected component at a point (%).
    pub fn direct_at(&self, point: DVec3, normal: DVec3) -> f64 {
        self.daylight.direct_at(point, normal, self.radiosity.occluders())
    }

    /// Daylight factor at a point (%): direct plus internally reflected.
    pub fn df_at(&self, point: DVec3, normal: DVec3) -> f64 {
        self.direct_at(point, normal) + self.radiosity.indirect_at(point, normal)
    }
}

/// Solve the daylight in a prepared scene. Without openings every value is 0.
pub fn solve(scene: &Scene, prepared: &Prepared, settings: DaylightSettings, tolerance: f64) -> DaylightSolution {
    let daylight = Daylight::new(scene, settings);
    let occ = prepared.occluders();
    let direct: Vec<f64> = prepared
        .patches
        .par_iter()
        .map(|p| match p.surface {
            // Light arriving at an opening from outside is the source, not illuminance on it.
            Surface::Opening(_) => 0.0,
            _ => daylight.direct_at(p.centre + p.normal * 1e-6, p.normal, occ),
        })
        .collect();
    DaylightSolution { radiosity: prepared.solve(direct, tolerance), daylight }
}

/// Daylight factor (%) on every point of a grid.
pub fn compute_grid(grid: &CalcGrid, solution: &DaylightSolution) -> GridResult {
    crate::grid_values(grid, |p| solution.df_at(p, grid.normal))
}

/// Daylight at one moment: the sun and the sky outdoors, in lux.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Moment {
    /// Unit vector towards the sun in room coordinates; None when it is below the horizon.
    pub sun: Option<DVec3>,
    /// Direct normal illuminance of the sun (lx).
    pub direct_normal: f64,
    /// Diffuse horizontal illuminance of the sky (lx).
    pub diffuse_horizontal: f64,
    /// Luminance distribution of the sky's diffuse light.
    pub sky: Sky,
    pub ground_reflectance: f64,
}

impl Moment {
    /// Sky settings for the diffuse part, as a percentage of the sky's horizontal
    /// illuminance; the ground outside is lit by the sky and the sun.
    fn sky_settings(&self) -> DaylightSettings {
        let sun_on_ground = self.sun.map_or(0.0, |s| self.direct_normal * s.z.max(0.0));
        let k = if self.diffuse_horizontal > 0.0 { (self.diffuse_horizontal + sun_on_ground) / self.diffuse_horizontal } else { 1.0 };
        DaylightSettings { sky: self.sky, ground_reflectance: self.ground_reflectance * k }
    }
}

impl Daylight {
    /// Direct sunlight at `point` on a surface facing `normal`, per lux of direct normal
    /// illuminance: τ(θ)·cos ε when the ray towards the sun leaves through an opening
    /// without being blocked, 0 otherwise.
    pub fn sun_at(&self, point: DVec3, normal: DVec3, sun: DVec3, occluders: Option<&Occluders>) -> f64 {
        let cos_e = normal.normalize_or_zero().dot(sun);
        if cos_e <= 0.0 || sun.z <= 0.0 {
            return 0.0;
        }
        let through: f64 = self
            .apertures
            .iter()
            .map(|a| {
                // Cosine of the angle of incidence on the opening (the sun is outside).
                let c = -sun.dot(a.normal);
                let d = (point - a.origin).dot(a.normal);
                if c <= 1e-9 || d <= 1e-9 {
                    return 0.0;
                }
                let hit = point + sun * (d / c);
                let (s, t) = a.param(hit - a.origin);
                if !(0.0..=1.0).contains(&s) || !(0.0..=1.0).contains(&t) {
                    return 0.0;
                }
                // Through the outer face of the reveal as well.
                if a.depth > 0.0 {
                    let (so, to) = a.param(point + sun * ((d + a.depth) / c) + a.normal * a.depth - a.origin);
                    if !(0.0..=1.0).contains(&so) || !(0.0..=1.0).contains(&to) {
                        return 0.0;
                    }
                }
                if let Some(parts) = &a.clip
                    && !parts.iter().any(|q| geometry::contains(q, hit.truncate()))
                {
                    return 0.0;
                }
                if occluders.is_some_and(|o| o.blocked(point, hit + a.normal * 1e-6)) {
                    return 0.0;
                }
                if a.glazed { a.transmittance * glazing_angle_factor(c) } else { a.transmittance }
            })
            .sum();
        through * cos_e
    }
}

/// Daylight in a room at one moment (lx), with the sun.
#[derive(Clone, Debug)]
pub struct MomentSolution {
    /// Illuminance (lx) on each surface patch, after inter-reflection.
    pub radiosity: RadiositySolution,
    /// The openings as sources of the sky's diffuse light (in % of its horizontal illuminance).
    pub daylight: Daylight,
    pub moment: Moment,
}

impl MomentSolution {
    /// Direct sunlight at a point (lx).
    pub fn sun_at(&self, point: DVec3, normal: DVec3) -> f64 {
        match self.moment.sun {
            Some(s) if self.moment.direct_normal > 0.0 => {
                self.moment.direct_normal * self.daylight.sun_at(point, normal, s, self.radiosity.occluders())
            }
            _ => 0.0,
        }
    }

    /// Light from the sky and the ground outside arriving directly (lx).
    pub fn sky_at(&self, point: DVec3, normal: DVec3) -> f64 {
        self.moment.diffuse_horizontal / OUTDOOR * self.daylight.direct_at(point, normal, self.radiosity.occluders())
    }

    /// Sun, sky, ground and inter-reflected light at a point (lx).
    pub fn lux_at(&self, point: DVec3, normal: DVec3) -> f64 {
        self.sun_at(point, normal) + self.sky_at(point, normal) + self.radiosity.indirect_at(point, normal)
    }
}

/// Solve the daylight at one moment in a prepared scene.
pub fn solve_moment(scene: &Scene, prepared: &Prepared, moment: Moment, tolerance: f64) -> MomentSolution {
    let daylight = Daylight::new(scene, moment.sky_settings());
    let occ = prepared.occluders();
    let scale = moment.diffuse_horizontal / OUTDOOR;
    let sun = moment.sun.filter(|_| moment.direct_normal > 0.0);
    let direct: Vec<f64> = prepared
        .patches
        .par_iter()
        .map(|p| match p.surface {
            Surface::Opening(_) => 0.0,
            _ => {
                let q = p.centre + p.normal * 1e-6;
                let sky = if scale > 0.0 { scale * daylight.direct_at(q, p.normal, occ) } else { 0.0 };
                sky + sun.map_or(0.0, |s| moment.direct_normal * daylight.sun_at(q, p.normal, s, occ))
            }
        })
        .collect();
    MomentSolution { radiosity: prepared.solve(direct, tolerance), daylight, moment }
}

/// Illuminance (lx) at one moment on every point of a grid.
pub fn compute_moment_grid(grid: &CalcGrid, solution: &MomentSolution) -> GridResult {
    crate::grid_values(grid, |p| solution.lux_at(p, grid.normal))
}

/// Direct sunlight (lx) on every point of a grid: 0 where the point is in shade.
pub fn compute_sun_grid(grid: &CalcGrid, solution: &MomentSolution) -> GridResult {
    crate::grid_values(grid, |p| solution.sun_at(p, grid.normal))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sky_luminance_integrates_to_the_outdoor_illuminance() {
        for sky in [Sky::Uniform, Sky::CieOvercast] {
            // E_h = ∫ L(γ) sin γ cos γ dγ dφ over the hemisphere.
            let k = 20_000;
            let mut e = 0.0;
            for i in 0..k {
                let g = (i as f64 + 0.5) / k as f64 * PI / 2.0;
                e += sky.luminance(g.sin()) * g.sin() * g.cos() * (PI / 2.0 / k as f64) * 2.0 * PI;
            }
            assert!((e - OUTDOOR).abs() < 1e-6 * OUTDOOR, "{sky:?}: {e}");
        }
    }

    #[test]
    fn glazing_transmits_less_at_grazing_angles() {
        assert!((glazing_angle_factor(1.0) - 1.0).abs() < 1e-12);
        let mut last = 1.0;
        for deg in (5..=90).step_by(5) {
            let f = glazing_angle_factor((deg as f64).to_radians().cos());
            assert!(f <= last + 1e-12, "{deg}°");
            last = f;
        }
        assert!(last.abs() < 1e-9);
    }

    #[test]
    fn opening_behind_the_point_gives_nothing() {
        let mut scene = Scene::rectangle(4.0, 3.0, 3.0, Default::default());
        scene.openings.push(Opening {
            placement: Placement::Wall { wall: 0, start: 1.0, end: 3.0, bottom: 1.0, top: 2.0 },
            transmittance: 1.0,
            glazed: false,
            depth: 0.0,
        });
        let d = Daylight::new(&scene, DaylightSettings::default());
        // Wall 0 is y = 0 and the window faces +y: a surface facing +y has its back to it.
        assert_eq!(d.direct_at(DVec3::new(2.0, 1.0, 0.8), DVec3::Y, None), 0.0);
        assert!(d.direct_at(DVec3::new(2.0, 1.0, 0.8), -DVec3::Y, None) > 0.0);
    }
}
