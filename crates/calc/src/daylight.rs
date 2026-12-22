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
//!   diffuse plane lit by the whole unobstructed sky, and from the faces of
//!   buildings outside ([`Obstruction`]);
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
//! Obstructions outside are convex blocks standing on the ground. A ray from an
//! opening that meets one sees its face instead of the sky or the ground. A face
//! is diffuse, with luminance ρ·E/π, E being the illuminance on it from the half
//! of the unobstructed sky and ground in front of it (the whole sky for a roof),
//! plus the sun when it shines on the face. Obstructions block the sun. Where the
//! edge of an obstruction crosses a cell of an opening, the cell is split until
//! each piece sees one thing. The ground is lit by the whole sky (obstructions do
//! not shade it), and obstructions do not reflect light onto each other.
//!
//! Fixed shading on a window (an overhang above it, fins at its sides) is black: it
//! blocks the sky, the ground and the sun without reflecting. Blinds, when closed, block
//! the sun and pass a share of the light falling on the outside of the window
//! diffusely: the window then glows evenly with luminance τb·τ·E/π, E being the
//! illuminance on its outer face from the sky, the ground, buildings outside and the sun.
//!
//! Skies: the CIE standard overcast sky, L(γ) = Lz (1 + 2 sin γ) / 3
//! (CIE S 011 / ISO 15469 type 1), and the uniform sky (CIE type 0).
//! Clear glass transmits less at oblique incidence; that is modelled by the
//! Fresnel equations for one pane of refractive index 1.52.

use crate::geometry;
use crate::radiosity::{form_factor_point_to_polygon, seen_through, Occluders, Patch, Prepared, RadiositySolution, Scene, Surface};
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

// A general sky carries its scale and vertical illuminances (about 300 bytes); skies are
// copied once per calculation, not per ray.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Sky {
    /// CIE standard overcast sky: three times brighter at the zenith than at the horizon.
    #[default]
    CieOvercast,
    /// Uniform sky: the same luminance in every direction.
    Uniform,
    /// A CIE standard general sky or a Perez sky (see [`crate::sky`]), scaled to [`OUTDOOR`]:
    /// `scale` turns its relative luminance into cd/m², and `vertical` is the illuminance on a
    /// vertical plane facing every 15° of azimuth from the x axis.
    General { distribution: crate::sky::Distribution, scale: f64, vertical: [f64; 24] },
}

impl Sky {
    /// A sky of the CIE / Perez form, scaled to [`OUTDOOR`] horizontal illuminance.
    pub fn general(distribution: crate::sky::Distribution) -> Sky {
        let f = |d: DVec3| distribution.relative(d);
        let h = crate::sky::integrate(f, DVec3::Z);
        let scale = if h > 0.0 { OUTDOOR / h } else { 0.0 };
        let vertical = std::array::from_fn(|j| {
            let a = (j as f64 * 15.0).to_radians();
            scale * crate::sky::integrate(f, DVec3::new(a.cos(), a.sin(), 0.0))
        });
        Sky::General { distribution, scale, vertical }
    }

    /// CIE standard general sky of type 1–15 with the sun at `sun`.
    pub fn cie(kind: usize, sun: DVec3) -> Sky {
        Sky::general(crate::sky::Distribution::cie(kind, sun))
    }

    /// Perez all-weather sky for the sun at `sun` and the given illuminances (lx).
    pub fn perez(sun: DVec3, direct_normal: f64, diffuse_horizontal: f64) -> Sky {
        Sky::general(crate::sky::Distribution::perez(sun, direct_normal, diffuse_horizontal))
    }

    /// Luminance (cd/m²) toward a direction with sine of altitude `sin_alt`,
    /// scaled so the unobstructed horizontal illuminance is [`OUTDOOR`]. For a general sky,
    /// in the vertical plane through the x axis.
    pub fn luminance(self, sin_alt: f64) -> f64 {
        match self {
            Sky::Uniform => OUTDOOR / PI,
            // E_h = 7π Lz / 9 for the CIE overcast sky.
            Sky::CieOvercast => OUTDOOR * 9.0 / (7.0 * PI) * (1.0 + 2.0 * sin_alt.clamp(0.0, 1.0)) / 3.0,
            Sky::General { .. } => {
                let s = sin_alt.clamp(0.0, 1.0);
                self.luminance_towards(DVec3::new((1.0 - s * s).sqrt(), 0.0, s))
            }
        }
    }

    /// Luminance (cd/m²) toward the unit direction `d` (above the horizon).
    pub fn luminance_towards(self, d: DVec3) -> f64 {
        match self {
            Sky::General { distribution, scale, .. } => scale * distribution.relative(d),
            _ => self.luminance(d.z),
        }
    }

    /// Illuminance from the sky alone on an unobstructed vertical plane facing the
    /// horizontal direction `n`.
    pub fn vertical_illuminance_facing(self, n: DVec3) -> f64 {
        match self {
            Sky::General { vertical, .. } => {
                let a = n.y.atan2(n.x).to_degrees().rem_euclid(360.0) / 15.0;
                let (i, f) = (a.floor() as usize % 24, a - a.floor());
                vertical[i] * (1.0 - f) + vertical[(i + 1) % 24] * f
            }
            _ => self.vertical_illuminance(),
        }
    }

    /// Illuminance on an unobstructed vertical plane from the sky alone (lx, with
    /// [`OUTDOOR`] horizontal): 2 ∫ L(α) cos²α dα over altitude α.
    pub fn vertical_illuminance(self) -> f64 {
        match self {
            Sky::Uniform => OUTDOOR / 2.0,
            // L = C (1 + 2 sin α)/3 with C = 9·OUTDOOR/(7π): 2C/3 · (π/4 + 2/3).
            Sky::CieOvercast => OUTDOOR * (6.0 / 28.0 + 4.0 / (7.0 * PI)),
            Sky::General { vertical, .. } => vertical.iter().sum::<f64>() / 24.0,
        }
    }
}

/// A building or wall outside the room: a convex footprint standing on the ground
/// (z = 0, the floor's level) up to `height`.
#[derive(Clone, Debug, PartialEq)]
pub struct Obstruction {
    /// Footprint corners in plan (m), convex, in either order.
    pub footprint: Vec<DVec2>,
    pub height: f64,
    /// Diffuse reflectance of its faces.
    pub reflectance: f64,
}

impl Obstruction {
    /// Distance along the unit direction `d` from `p` to where the ray enters the block,
    /// and the outward normal of the face it enters. None when it misses, or starts inside.
    pub fn hit(&self, p: DVec3, d: DVec3) -> Option<(f64, DVec3)> {
        let n = self.footprint.len();
        if n < 3 || self.height <= 0.0 {
            return None;
        }
        let ccw = geometry::signed_area(&self.footprint) > 0.0;
        let (mut t0, mut t1, mut entered) = (0.0f64, f64::INFINITY, DVec3::ZERO);
        // Planes through q with outward normal m: inside where (x − q)·m ≤ 0.
        let mut clip = |q: DVec3, m: DVec3| -> bool {
            let (a, b) = ((p - q).dot(m), d.dot(m));
            if b.abs() < 1e-15 {
                return a <= 0.0;
            }
            let t = -a / b;
            if b < 0.0 {
                if t > t0 {
                    t0 = t;
                    entered = m;
                }
            } else if t < t1 {
                t1 = t;
            }
            true
        };
        if !clip(DVec3::Z * self.height, DVec3::Z) || !clip(DVec3::ZERO, -DVec3::Z) {
            return None;
        }
        for k in 0..n {
            let (a, b) = (self.footprint[k], self.footprint[(k + 1) % n]);
            let e = if ccw { b - a } else { a - b };
            let m = DVec3::new(e.y, -e.x, 0.0).normalize_or_zero();
            if m == DVec3::ZERO {
                continue;
            }
            if !clip(a.extend(0.0), m) {
                return None;
            }
        }
        (t0 <= t1 && entered != DVec3::ZERO).then_some((t0, entered))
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
        // Not capped at 1: for a moment with sun, the reflectance is scaled up to carry the
        // sunlit ground (see `Moment::sky_settings`).
        self.ground_reflectance.max(0.0) * OUTDOOR / PI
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
    /// An opening into another room (a door or internal glazing): no daylight comes in
    /// through it; light passes between the rooms instead (see [`crate::floor`]).
    pub internal: bool,
    pub shading: Shading,
}

/// Fixed shading on the outside of a window, and blinds inside any opening.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shading {
    /// Overhang above a window: how far it sticks out from the wall's outer face (m; 0 for
    /// none), its height above the window head (m), and how far it runs past each side (m).
    pub overhang_depth: f64,
    pub overhang_above: f64,
    pub overhang_extend: f64,
    /// Fins at both sides of a window: how far they stick out from the outer face (m; 0 for none).
    pub fin_depth: f64,
    /// Blinds: the share of the light on the outside of the opening that passes, diffusely,
    /// when they are closed (0–1). None: no blinds.
    pub blinds: Option<f64>,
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
    /// Index of the opening in the scene.
    source: usize,
    /// Blinds: share passed when closed.
    blinds: Option<f64>,
    /// Closed blinds: the opening glows evenly with this luminance (sky units).
    closed: Option<f64>,
}

/// A rectangle of fixed shading outside: origin + s·u + t·v, s and t in 0–1.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shade {
    pub origin: DVec3,
    pub u: DVec3,
    pub v: DVec3,
}

impl Shade {
    /// Distance along the unit direction `d` from `p` to the rectangle, if the ray meets it.
    pub fn hit(&self, p: DVec3, d: DVec3) -> Option<f64> {
        let n = self.u.cross(self.v);
        let dn = d.dot(n);
        if dn.abs() < 1e-12 {
            return None;
        }
        let t = (self.origin - p).dot(n) / dn;
        if t <= 1e-9 {
            return None;
        }
        let rel = p + d * t - self.origin;
        let (uu, uv, vv) = (self.u.dot(self.u), self.u.dot(self.v), self.v.dot(self.v));
        let (ru, rv) = (rel.dot(self.u), rel.dot(self.v));
        let det = uu * vv - uv * uv;
        let (s, w) = ((ru * vv - rv * uv) / det, (rv * uu - ru * uv) / det);
        ((0.0..=1.0).contains(&s) && (0.0..=1.0).contains(&w)).then_some(t)
    }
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
    obstructions: Vec<Obstruction>,
    /// Fixed shading outside the windows.
    pub shades: Vec<Shade>,
    /// The sun lighting the obstructions' faces: its direction and its direct normal
    /// illuminance in the same units as the sky (% of the sky's horizontal illuminance).
    pub sun_on_obstructions: Option<(DVec3, f64)>,
}

/// What a ray leaving an opening meets, with a building face's outward normal.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Hit {
    Sky,
    Ground,
    Shade,
    Obstruction(usize, DVec3),
}

/// What a ray leaving an opening meets.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Seen {
    Sky,
    Ground,
    Obstruction(usize),
    Shade,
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
        let mut shades = Vec::new();
        for (source, o) in scene.openings.iter().enumerate().filter(|(_, o)| !o.internal) {
            let t = o.transmittance.clamp(0.0, 1.0);
            let depth = o.depth.max(0.0);
            if let Some((k, s0, s1, z0, z1)) = scene.window_rect(o) {
                let (a, b) = (outline[k], outline[(k + 1) % n]);
                let dir = ((b - a) / a.distance(b)).extend(0.0);
                let normal = DVec3::Z.cross(dir);
                let origin = (a.extend(0.0)) + dir * s0 + DVec3::Z * z0;
                // Shading on the outer face of the wall.
                let out = -normal;
                let face = origin + out * depth;
                let sh = o.shading;
                let above = sh.overhang_above.max(0.0);
                if sh.overhang_depth > 0.0 {
                    let ext = sh.overhang_extend.max(0.0);
                    shades.push(Shade {
                        origin: face - dir * ext + DVec3::Z * (z1 - z0 + above),
                        u: dir * (s1 - s0 + 2.0 * ext),
                        v: out * sh.overhang_depth,
                    });
                }
                if sh.fin_depth > 0.0 {
                    let h = z1 - z0 + if sh.overhang_depth > 0.0 { above } else { 0.0 };
                    for s in [0.0, s1 - s0] {
                        shades.push(Shade { origin: face + dir * s, u: DVec3::Z * h, v: out * sh.fin_depth });
                    }
                }
                apertures.push(Aperture {
                    origin,
                    u: DVec3::Z * (z1 - z0),
                    v: dir * (s1 - s0),
                    normal,
                    transmittance: t,
                    glazed: o.glazed,
                    vertical: true,
                    depth,
                    plane: None,
                    clip: None,
                    source,
                    blinds: o.shading.blinds.map(|b| b.clamp(0.0, 1.0)),
                    closed: None,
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
                    source,
                    blinds: o.shading.blinds.map(|b| b.clamp(0.0, 1.0)),
                    closed: None,
                });
            }
        }
        Self { apertures, settings, obstructions: scene.obstructions.clone(), shades, sun_on_obstructions: None }
    }

    /// The nearest obstruction a ray from `from` along the unit direction `d` meets.
    fn first_obstruction(&self, from: DVec3, d: DVec3) -> Option<(usize, f64, DVec3)> {
        self.obstructions
            .iter()
            .enumerate()
            .filter_map(|(k, o)| o.hit(from, d).map(|(t, n)| (k, t, n)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// What a ray leaving the opening at `from` along the unit direction `d` sees, and its luminance.
    fn outside(&self, from: DVec3, d: DVec3) -> (Seen, f64) {
        let obstruction = self.first_obstruction(from, d);
        if let Some(t) = self.first_shade(from, d)
            && obstruction.is_none_or(|(_, to, _)| t < to)
        {
            return (Seen::Shade, 0.0);
        }
        if let Some((k, t, n)) = obstruction {
            let o = &self.obstructions[k];
            let at = from + d * t;
            let e = if n.z > 0.5 {
                OUTDOOR
            } else {
                self.settings.sky.vertical_illuminance_facing(n) + self.settings.ground_luminance() * PI / 2.0
            };
            let sun = self.sun_on_obstructions.map_or(0.0, |(s, edn)| {
                let c = n.dot(s);
                if c > 0.0 && s.z > 0.0 && self.first_obstruction(at + n * 1e-6, s).is_none() { edn * c } else { 0.0 }
            });
            return (Seen::Obstruction(k), o.reflectance.clamp(0.0, 1.0) * (e + sun) / PI);
        }
        if d.z >= 0.0 { (Seen::Sky, self.settings.sky.luminance_towards(d)) } else { (Seen::Ground, self.settings.ground_luminance()) }
    }

    /// Distance to the nearest shading a ray meets.
    fn first_shade(&self, from: DVec3, d: DVec3) -> Option<f64> {
        self.shades.iter().filter_map(|s| s.hit(from, d)).min_by(f64::total_cmp)
    }

    /// Whether anything outside (shading or a building) blocks the ray.
    fn blocked_outside(&self, from: DVec3, d: DVec3) -> bool {
        self.first_shade(from, d).is_some() || self.first_obstruction(from, d).is_some()
    }

    pub fn has_openings(&self) -> bool {
        !self.apertures.is_empty()
    }

    /// Sky plus externally reflected component (%) at `point` on a surface
    /// facing `normal`, with obstruction by `occluders`.
    pub fn direct_at(&self, point: DVec3, normal: DVec3, occluders: Option<&Occluders>) -> f64 {
        self.direct_via(point, normal, occluders, None)
    }

    /// As [`Self::direct_at`], for a point that sees the openings only through `portal`.
    fn direct_via(&self, point: DVec3, normal: DVec3, occluders: Option<&Occluders>, portal: Option<&Portal>) -> f64 {
        let n = normal.normalize_or_zero();
        let ground = self.settings.ground_luminance();
        let plain = self.obstructions.is_empty() && self.shades.is_empty();
        let mut e = 0.0;
        let mut add = |a: &Aperture, centre: DVec3, dir: DVec3, w: f64| {
            let lum = match a.closed {
                Some(l) => l,
                None if plain => {
                    if dir.z >= 0.0 { self.settings.sky.luminance_towards(dir) } else { ground }
                }
                None => self.outside(centre, dir).1,
            };
            e += w * lum;
        };
        for a in &self.apertures {
            self.through(a, point, n, occluders, portal, &mut add);
        }
        e
    }

    /// The light through the openings at `point` on a surface facing `normal`, split for a
    /// sky made of the nodes of `basis`: per unit luminance of each node, and per unit
    /// luminance of the ground. Buildings outside reflect the sky and the ground evenly;
    /// closed blinds are left out.
    pub fn direct_basis(&self, point: DVec3, normal: DVec3, occluders: Option<&Occluders>, basis: &crate::sky::SkyBasis) -> (Vec<f64>, f64) {
        self.direct_basis_via(point, normal, occluders, basis, None)
    }

    /// [`Self::direct_basis`] seen through an opening into another room.
    fn direct_basis_via(&self, point: DVec3, normal: DVec3, occluders: Option<&Occluders>, basis: &crate::sky::SkyBasis, portal: Option<&Portal>) -> (Vec<f64>, f64) {
        let n = normal.normalize_or_zero();
        let mut nodes = vec![0.0; crate::sky::NODES];
        let mut ground = 0.0;
        let mut add = |a: &Aperture, centre: DVec3, dir: DVec3, w: f64| {
            if a.closed.is_some() {
                return;
            }
            match self.hit_outside(centre, dir) {
                Hit::Shade => {}
                Hit::Sky => {
                    for (k, x) in basis.weights(dir) {
                        nodes[k] += w * x;
                    }
                }
                Hit::Ground => ground += w,
                Hit::Obstruction(k, face) => {
                    // ρ/π times the light on the face: the sky in front of it, and for a wall half of the ground.
                    let rho = self.obstructions[k].reflectance.clamp(0.0, 1.0);
                    let (sky, g) = if face.z > 0.5 { (basis.horizontal().to_vec(), 0.0) } else { (basis.vertical(face), PI / 2.0) };
                    for (node, s) in nodes.iter_mut().zip(sky) {
                        *node += w * rho / PI * s;
                    }
                    ground += w * rho / PI * g;
                }
            }
        };
        for a in &self.apertures {
            self.through(a, point, n, occluders, portal, &mut add);
        }
        (nodes, ground)
    }

    /// What a ray leaving an opening meets first, with the face's normal for a building.
    fn hit_outside(&self, from: DVec3, d: DVec3) -> Hit {
        let obstruction = self.first_obstruction(from, d);
        if let Some(t) = self.first_shade(from, d)
            && obstruction.is_none_or(|(_, to, _)| t < to)
        {
            return Hit::Shade;
        }
        match obstruction {
            Some((k, _, n)) => Hit::Obstruction(k, n),
            None if d.z >= 0.0 => Hit::Sky,
            None => Hit::Ground,
        }
    }

    /// Light on the outer face of opening `source` split as in [`Self::direct_basis`].
    pub fn outside_basis(&self, source: usize, basis: &crate::sky::SkyBasis) -> (Vec<f64>, f64) {
        const NA: usize = 12;
        const NB: usize = 24;
        let mut nodes = vec![0.0; crate::sky::NODES];
        let mut ground = 0.0;
        let Some(a) = self.apertures.iter().find(|a| a.source == source) else { return (nodes, ground) };
        let (pts, out) = Self::outer_points(a);
        let t1 = if out.z.abs() < 0.9 { DVec3::Z.cross(out).normalize() } else { DVec3::X.cross(out).normalize() };
        let t2 = out.cross(t1);
        let w = PI / (pts.len() * NA * NB) as f64;
        for q in &pts {
            for i in 0..NA {
                for j in 0..NB {
                    let (u1, u2) = ((i as f64 + 0.5) / NA as f64, (j as f64 + 0.5) / NB as f64);
                    let (r, phi) = (u1.sqrt(), 2.0 * PI * u2);
                    let d = (t1 * (r * phi.cos()) + t2 * (r * phi.sin()) + out * (1.0 - u1).sqrt()).normalize();
                    match self.hit_outside(*q, d) {
                        Hit::Shade => {}
                        Hit::Sky => {
                            for (k, x) in basis.weights(d) {
                                nodes[k] += w * x;
                            }
                        }
                        Hit::Ground => ground += w,
                        Hit::Obstruction(k, face) => {
                            let rho = self.obstructions[k].reflectance.clamp(0.0, 1.0);
                            let (sky, g) = if face.z > 0.5 { (basis.horizontal().to_vec(), 0.0) } else { (basis.vertical(face), PI / 2.0) };
                            for (node, s) in nodes.iter_mut().zip(sky) {
                                *node += w * rho / PI * s;
                            }
                            ground += w * rho / PI * g;
                        }
                    }
                }
            }
        }
        (nodes, ground)
    }

    #[allow(clippy::too_many_arguments)]
    fn through(&self, a: &Aperture, p: DVec3, n: DVec3, occ: Option<&Occluders>, portal: Option<&Portal>, add: &mut dyn FnMut(&Aperture, DVec3, DVec3, f64)) {
        // Points on or outside the opening's plane see nothing through it.
        if (p - a.origin).dot(a.normal) <= 1e-9 {
            return;
        }
        // The part seen through the outer face too: (s, t) ranges of the inner face.
        let seen = if a.closed.is_some() { Some(((0.0, 1.0), (0.0, 1.0))) } else { a.visible(p) };
        let Some(((su0, su1), (tv0, tv1))) = seen else { return };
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
                                self.cell(a, p, n, &q, occ, portal, add);
                            }
                        }
                        continue;
                    }
                    self.cell(a, p, n, &poly, occ, portal, add);
                }
            }
        }
    }

    /// One cell: `add` gets π·τ·F (π·F through closed blinds), F being its configuration
    /// factor from the point, with the direction to its centre. With obstructions or shading
    /// outside, a cell whose corners see different things is split.
    #[allow(clippy::too_many_arguments)]
    fn cell(&self, a: &Aperture, p: DVec3, n: DVec3, poly: &[DVec3], occ: Option<&Occluders>, portal: Option<&Portal>, add: &mut dyn FnMut(&Aperture, DVec3, DVec3, f64)) {
        if (self.obstructions.is_empty() && self.shades.is_empty()) || a.closed.is_some() {
            return self.cell_once(a, p, n, poly, occ, portal, add);
        }
        self.cell_split(a, p, n, poly, occ, portal, 5, add)
    }

    #[allow(clippy::too_many_arguments)]
    fn cell_split(
        &self,
        a: &Aperture,
        p: DVec3,
        n: DVec3,
        poly: &[DVec3],
        occ: Option<&Occluders>,
        portal: Option<&Portal>,
        depth: u32,
        add: &mut dyn FnMut(&Aperture, DVec3, DVec3, f64),
    ) {
        let centre = poly.iter().copied().sum::<DVec3>() / poly.len() as f64;
        let seen = |q: DVec3| self.outside(q, (q - p).normalize()).0;
        let first = seen(centre);
        // Corners nudged just inside, so a fin standing on the window's edge counts there.
        if depth == 0 || poly.iter().all(|&q| seen(q + (centre - q) * 1e-6) == first) {
            return self.cell_once(a, p, n, poly, occ, portal, add);
        }
        let mid = |x: DVec3, y: DVec3| (x + y) * 0.5;
        let mut pieces: Vec<Vec<DVec3>> = Vec::new();
        if poly.len() == 4 {
            let m: Vec<DVec3> = (0..4).map(|k| mid(poly[k], poly[(k + 1) % 4])).collect();
            for k in 0..4 {
                pieces.push(vec![poly[k], m[k], centre, m[(k + 3) % 4]]);
            }
        } else {
            for k in 0..poly.len() {
                let (x, y) = (poly[k], poly[(k + 1) % poly.len()]);
                let (xy, yc, cx) = (mid(x, y), mid(y, centre), mid(centre, x));
                pieces.extend([vec![x, xy, cx], vec![xy, y, yc], vec![cx, yc, centre], vec![xy, yc, cx]]);
            }
        }
        for q in &pieces {
            self.cell_split(a, p, n, q, occ, portal, depth - 1, add);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn cell_once(&self, a: &Aperture, p: DVec3, n: DVec3, poly: &[DVec3], occ: Option<&Occluders>, portal: Option<&Portal>, add: &mut dyn FnMut(&Aperture, DVec3, DVec3, f64)) {
        if let Some(portal) = portal {
            return self.cell_via(a, p, n, poly, occ, portal, add);
        }
        let f = form_factor_point_to_polygon(p, n, poly);
        if f <= 0.0 {
            return;
        }
        let centre = poly.iter().copied().sum::<DVec3>() / poly.len() as f64;
        if occ.is_some_and(|o| o.blocked(p, centre + a.normal * 1e-6)) {
            return;
        }
        let dir = (centre - p).normalize();
        if a.closed.is_some() {
            return add(a, centre, dir, PI * f);
        }
        let tau = if a.glazed {
            a.transmittance * glazing_angle_factor(dir.dot(-a.normal))
        } else {
            a.transmittance
        };
        add(a, centre, dir, PI * tau * f);
    }

    /// A cell seen from a point of another room through `portal`: the part of the cell seen
    /// through each piece of the portal, by central projection onto its plane.
    #[allow(clippy::too_many_arguments)]
    fn cell_via(&self, a: &Aperture, p: DVec3, n: DVec3, poly: &[DVec3], occ: Option<&Occluders>, portal: &Portal, add: &mut dyn FnMut(&Aperture, DVec3, DVec3, f64)) {
        for piece in portal.pieces {
            let Some(q) = seen_through(p, poly, piece) else { continue };
            let f = form_factor_point_to_polygon(p, n, &q);
            if f <= 0.0 {
                continue;
            }
            // Where the ray to the middle of the part seen crosses the portal and meets the cell.
            let x = q.iter().copied().sum::<DVec3>() / q.len() as f64;
            let dir = (x - p).normalize();
            let dn = dir.dot(a.normal);
            if dn >= -1e-12 {
                continue;
            }
            let centre = p + dir * ((a.origin - p).dot(a.normal) / dn);
            if occ.is_some_and(|o| o.blocked(x + dir * 1e-6, centre + a.normal * 1e-6)) || (portal.blocked_there)(x) {
                continue;
            }
            if a.closed.is_some() {
                add(a, centre, dir, PI * f);
                continue;
            }
            let tau = if a.glazed { a.transmittance * glazing_angle_factor(dir.dot(-a.normal)) } else { a.transmittance };
            add(a, centre, dir, PI * tau * f);
        }
    }
}

/// An opening into another room that the light passes on its way to a point there: its convex
/// pieces in this room's coordinates, and a test of whether something in the other room
/// blocks the line from a crossing point on it to the point.
struct Portal<'a> {
    pieces: &'a [Vec<DVec3>],
    blocked_there: &'a dyn Fn(DVec3) -> bool,
}

/// Where the segment from `a` to `b` crosses a convex planar polygon, if it does.
pub(crate) fn crossing(a: DVec3, b: DVec3, poly: &[DVec3]) -> Option<DVec3> {
    if poly.len() < 3 {
        return None;
    }
    let n = (poly[1] - poly[0]).cross(poly[2] - poly[0]).normalize_or_zero();
    let (da, db) = ((a - poly[0]).dot(n), (b - poly[0]).dot(n));
    if da * db >= 0.0 {
        return None;
    }
    let x = a + (b - a) * (da / (da - db));
    let k = poly.len();
    let mut sign = 0.0;
    for i in 0..k {
        let s = (poly[(i + 1) % k] - poly[i]).cross(x - poly[i]).dot(n);
        if s.abs() < 1e-12 {
            continue;
        }
        if sign == 0.0 {
            sign = s.signum();
        } else if s.signum() != sign {
            return None;
        }
    }
    Some(x)
}

/// Daylight from the openings of another room, seen through an opening between the rooms
/// (a door or internal glazing) by the points of this room.
#[derive(Clone, Debug)]
pub struct Borrowed {
    /// The other room's openings, in its own coordinates.
    pub daylight: Daylight,
    /// What blocks lines of sight in the other room.
    pub occluders: Option<Occluders>,
    /// Add to a point of the other room to get this room's coordinates.
    pub shift: DVec3,
    /// The convex pieces of the opening between the rooms, in the other room's coordinates.
    pub portal: Vec<Vec<DVec3>>,
    /// Share of the light the opening between the rooms passes.
    pub transmittance: f64,
}

impl Borrowed {
    /// The other room's sky, ground and buildings seen through the opening (sky units, like
    /// [`Daylight::direct_at`]) at `point` of this room; `here`: what blocks lines of sight here.
    pub fn sky_at(&self, point: DVec3, normal: DVec3, here: Option<&Occluders>) -> f64 {
        self.via(point, here, |p, portal| self.daylight.direct_via(p, normal, self.occluders.as_ref(), Some(portal)))
    }

    /// Direct sun through the other room's openings and the opening between the rooms, per
    /// lux of direct normal illuminance.
    pub fn sun_at(&self, point: DVec3, normal: DVec3, sun: DVec3, here: Option<&Occluders>) -> f64 {
        self.via(point, here, |p, portal| self.daylight.sun_via(p, normal, sun, self.occluders.as_ref(), Some(portal)))
    }

    /// [`Daylight::direct_basis`] through the opening: per unit luminance of each node of the
    /// sky grid, and per lux on the ground with reflectance 1 (times π), at `point` of this room.
    pub fn sky_basis(&self, point: DVec3, normal: DVec3, here: Option<&Occluders>, basis: &crate::sky::SkyBasis) -> (Vec<f64>, f64) {
        let blocked = |x: DVec3| {
            let x = x + self.shift;
            here.is_some_and(|o| o.blocked(x + (point - x) * 1e-6, point))
        };
        let portal = Portal { pieces: &self.portal, blocked_there: &blocked };
        let (mut nodes, ground) = self.daylight.direct_basis_via(point - self.shift, normal, self.occluders.as_ref(), basis, Some(&portal));
        for x in &mut nodes {
            *x *= self.transmittance;
        }
        (nodes, ground * self.transmittance)
    }

    /// [`Self::sun_at`] averaged over a patch of this room.
    pub fn sun_on_patch(&self, p: &Patch, sun: DVec3, here: Option<&Occluders>) -> f64 {
        if p.normal.dot(sun) <= 0.0 || sun.z <= 0.0 {
            return 0.0;
        }
        patch_average(p, |q| self.sun_at(q, p.normal, sun, here))
    }

    fn via(&self, point: DVec3, here: Option<&Occluders>, f: impl Fn(DVec3, &Portal) -> f64) -> f64 {
        let blocked = |x: DVec3| {
            let x = x + self.shift;
            here.is_some_and(|o| o.blocked(x + (point - x) * 1e-6, point))
        };
        let portal = Portal { pieces: &self.portal, blocked_there: &blocked };
        self.transmittance * f(point - self.shift, &portal)
    }
}

/// Daylight in a room: the inter-reflected solution and the sources.
#[derive(Clone, Debug)]
pub struct DaylightSolution {
    /// Daylight factor (%) on each surface patch, after inter-reflection.
    pub radiosity: RadiositySolution,
    pub daylight: Daylight,
    /// Daylight from the openings of other rooms, through doors and internal glazing.
    pub borrowed: Vec<Borrowed>,
}

impl DaylightSolution {
    /// Sky + externally reflected component at a point (%), with what comes through doors.
    pub fn direct_at(&self, point: DVec3, normal: DVec3) -> f64 {
        let occ = self.radiosity.occluders();
        self.daylight.direct_at(point, normal, occ) + self.borrowed.iter().map(|b| b.sky_at(point, normal, occ)).sum::<f64>()
    }

    /// Daylight factor at a point (%): direct plus internally reflected.
    pub fn df_at(&self, point: DVec3, normal: DVec3) -> f64 {
        self.direct_at(point, normal) + self.radiosity.indirect_at(point, normal)
    }
}

/// Glass transmittance for diffuse light relative to normal incidence: the angle factor
/// averaged over a hemisphere, weighted by the cosine.
pub fn diffuse_glazing_factor() -> f64 {
    const N: usize = 400;
    (0..N)
        .map(|k| {
            let c = (k as f64 + 0.5) / N as f64;
            glazing_angle_factor(c) * 2.0 * c / N as f64
        })
        .sum()
}

/// Direct sunlight above which a point counts as in the sun for blinds (lx), and the share
/// of points that may be (IES LM-83).
pub const BLINDS_SUN_LUX: f64 = 1000.0;
pub const BLINDS_SUN_SHARE: f64 = 0.02;

/// Which blinds to close, the way IES LM-83 operates them: while more than 2 % of the
/// points get over 1000 lx of direct sun, close the blinds that take the most points out of
/// the sun. `base`: direct sun (lx) at each point through openings without blinds; `each`:
/// through each opening with blinds.
pub fn choose_closed(base: &[f64], each: &[Vec<f64>]) -> Vec<bool> {
    let n = base.len();
    let mut closed = vec![false; each.len()];
    if n == 0 {
        return closed;
    }
    let sunny = |cl: &[bool]| -> Vec<bool> {
        (0..n)
            .map(|p| base[p] + each.iter().zip(cl).filter(|(_, c)| !**c).map(|(e, _)| e[p]).sum::<f64>() > BLINDS_SUN_LUX)
            .collect()
    };
    let limit = BLINDS_SUN_SHARE * n as f64;
    loop {
        let now = sunny(&closed);
        let count = now.iter().filter(|&&s| s).count();
        if count as f64 <= limit {
            break;
        }
        let best = (0..each.len())
            .filter(|&w| !closed[w])
            .map(|w| {
                let mut c = closed.clone();
                c[w] = true;
                (w, sunny(&c).iter().filter(|&&s| s).count())
            })
            .min_by_key(|x| x.1);
        match best {
            Some((w, c)) if c < count => closed[w] = true,
            _ => {
                // No one set of blinds helps on its own: close all that let sun onto those points.
                for (w, e) in each.iter().enumerate() {
                    if (0..n).any(|p| now[p] && e[p] > 0.0) {
                        closed[w] = true;
                    }
                }
                break;
            }
        }
    }
    closed
}

impl Daylight {
    /// Openings (scene indices) that have blinds.
    pub fn with_blinds(&self) -> Vec<usize> {
        self.apertures.iter().filter(|a| a.blinds.is_some()).map(|a| a.source).collect()
    }

    /// The same, with only the given openings.
    pub fn only(&self, sources: &[usize]) -> Daylight {
        let mut d = self.clone();
        d.apertures.retain(|a| sources.contains(&a.source));
        d
    }

    /// Points on the outer face of an opening, a little outside it, and its outward normal.
    fn outer_points(a: &Aperture) -> (Vec<DVec3>, DVec3) {
        let out = -a.normal;
        let f = [1.0 / 6.0, 0.5, 5.0 / 6.0];
        let pts = f
            .iter()
            .flat_map(|&s| f.iter().map(move |&t| a.origin + a.u * s + a.v * t + out * (a.depth + 1e-6)))
            .collect();
        (pts, out)
    }

    /// Diffuse illuminance on the outer face of opening `source` from the sky, the ground and
    /// buildings outside (sky units, like [`Self::direct_at`]), with its shading.
    pub fn outside_on(&self, source: usize) -> f64 {
        const NA: usize = 12;
        const NB: usize = 24;
        let Some(a) = self.apertures.iter().find(|a| a.source == source) else { return 0.0 };
        let (pts, out) = Self::outer_points(a);
        let t1 = if out.z.abs() < 0.9 { DVec3::Z.cross(out).normalize() } else { DVec3::X.cross(out).normalize() };
        let t2 = out.cross(t1);
        let mut sum = 0.0;
        for q in &pts {
            for i in 0..NA {
                for j in 0..NB {
                    // Cosine-weighted directions over the half of the sphere in front.
                    let (u1, u2) = ((i as f64 + 0.5) / NA as f64, (j as f64 + 0.5) / NB as f64);
                    let (r, phi) = (u1.sqrt(), 2.0 * PI * u2);
                    let d = (t1 * (r * phi.cos()) + t2 * (r * phi.sin()) + out * (1.0 - u1).sqrt()).normalize();
                    sum += self.outside(*q, d).1;
                }
            }
        }
        PI * sum / (pts.len() * NA * NB) as f64
    }

    /// Direct sun on the outer face of opening `source` per lux of direct normal
    /// illuminance, with its shading and buildings outside.
    pub fn sun_outside_on(&self, source: usize, sun: DVec3) -> f64 {
        let Some(a) = self.apertures.iter().find(|a| a.source == source) else { return 0.0 };
        let (pts, out) = Self::outer_points(a);
        let c = sun.dot(out);
        if c <= 0.0 || sun.z <= 0.0 {
            return 0.0;
        }
        c * pts.iter().filter(|&&q| !self.blocked_outside(q, sun)).count() as f64 / pts.len() as f64
    }

    /// Luminance of opening `source` with its blinds closed, per unit of illuminance on its
    /// outer face: τb·τ·E/π with τ the glass's transmittance for diffuse light.
    pub fn closed_luminance(&self, source: usize) -> f64 {
        let Some(a) = self.apertures.iter().find(|a| a.source == source) else { return 0.0 };
        let glass = if a.glazed { a.transmittance * diffuse_glazing_factor() } else { a.transmittance };
        a.blinds.unwrap_or(0.0) * glass / PI
    }

    /// Close the blinds of opening `source`: it glows with `luminance` instead.
    pub fn set_closed(&mut self, source: usize, luminance: f64) {
        for a in self.apertures.iter_mut().filter(|a| a.source == source && a.blinds.is_some()) {
            a.closed = Some(luminance);
        }
    }

    /// The same, with the blinds of the given openings closed, lit by the sky and ground of
    /// the settings and the sun in `sun_on_obstructions`.
    pub fn with_closed(&self, closed: &[usize]) -> Daylight {
        let mut d = self.clone();
        for &s in closed {
            let e = self.outside_on(s) + self.sun_on_obstructions.map_or(0.0, |(sun, edn)| edn * self.sun_outside_on(s, sun));
            d.set_closed(s, self.closed_luminance(s) * e);
        }
        d
    }
}

/// Solve the daylight of the given openings in a prepared scene.
pub fn solve_daylight(daylight: Daylight, prepared: &Prepared, tolerance: f64) -> DaylightSolution {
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
    DaylightSolution { radiosity: prepared.solve(direct, tolerance), daylight, borrowed: Vec::new() }
}

/// Solve the daylight in a prepared scene. Without openings every value is 0.
pub fn solve(scene: &Scene, prepared: &Prepared, settings: DaylightSettings, tolerance: f64) -> DaylightSolution {
    solve_daylight(Daylight::new(scene, settings), prepared, tolerance)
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
    /// The sky's scale from sky units to lux, and the sun when it shines.
    pub fn outdoor(&self) -> (f64, Option<DVec3>) {
        (self.diffuse_horizontal / OUTDOOR, self.sun.filter(|_| self.direct_normal > 0.0))
    }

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
        self.sun_via(point, normal, sun, occluders, None)
    }

    /// As [`Self::sun_at`], for a point that sees the openings only through `portal`.
    fn sun_via(&self, point: DVec3, normal: DVec3, sun: DVec3, occluders: Option<&Occluders>, portal: Option<&Portal>) -> f64 {
        let cos_e = normal.normalize_or_zero().dot(sun);
        if cos_e <= 0.0 || sun.z <= 0.0 {
            return 0.0;
        }
        let through: f64 = self
            .apertures
            .iter()
            .filter(|a| a.closed.is_none())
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
                // From another room: the ray must pass the portal, unblocked on both sides of it.
                let from = match portal {
                    None => point,
                    Some(portal) => {
                        let Some(x) = portal.pieces.iter().find_map(|q| crossing(point, hit, q)) else { return 0.0 };
                        if (portal.blocked_there)(x) {
                            return 0.0;
                        }
                        x + sun * 1e-6
                    }
                };
                if occluders.is_some_and(|o| o.blocked(from, hit + a.normal * 1e-6)) {
                    return 0.0;
                }
                // Buildings and shading outside cast shadows.
                if self.blocked_outside(hit, sun) {
                    return 0.0;
                }
                if a.glazed { a.transmittance * glazing_angle_factor(c) } else { a.transmittance }
            })
            .sum();
        through * cos_e
    }
}

impl Daylight {
    /// Direct sunlight on a patch per lux of direct normal illuminance, averaged over 16
    /// points in each triangle of it, so a patch partly in the sun gets its share and the
    /// light it reflects changes smoothly as the sun moves.
    pub fn sun_on_patch(&self, p: &Patch, sun: DVec3, occluders: Option<&Occluders>) -> f64 {
        if p.normal.dot(sun) <= 0.0 || sun.z <= 0.0 {
            return 0.0;
        }
        patch_average(p, |q| self.sun_at(q, p.normal, sun, occluders))
    }
}

/// The average of `f` over a patch, from 16 points in each triangle of it.
fn patch_average(p: &Patch, f: impl Fn(DVec3) -> f64) -> f64 {
    const N: f64 = 4.0;
    let a = p.polygon[0] + p.normal * 1e-6;
    let (mut sum, mut area) = (0.0, 0.0);
    for k in 1..p.polygon.len().saturating_sub(1) {
        let (b, c) = (p.polygon[k] + p.normal * 1e-6, p.polygon[k + 1] + p.normal * 1e-6);
        let w = (b - a).cross(c - a).length();
        if w <= 0.0 {
            continue;
        }
        // Centroids of the 16 small triangles of a 4 × 4 subdivision.
        let mut s = 0.0;
        for i in 0..4 {
            for j in 0..4 - i {
                let at = |u: f64, v: f64| f(a + (b - a) * (u / N) + (c - a) * (v / N));
                s += at(i as f64 + 1.0 / 3.0, j as f64 + 1.0 / 3.0);
                if i + j < 3 {
                    s += at(i as f64 + 2.0 / 3.0, j as f64 + 2.0 / 3.0);
                }
            }
        }
        sum += w * s / 16.0;
        area += w;
    }
    if area > 0.0 { sum / area } else { 0.0 }
}

impl Daylight {
    /// Hours of direct sun at `point` on a surface facing `normal`, over the steps of a
    /// day from [`crate::sun::day_steps`].
    pub fn sun_hours_at(&self, point: DVec3, normal: DVec3, steps: &[(DVec3, f64)], occluders: Option<&Occluders>) -> f64 {
        self.sun_hours_with(&[], point, normal, steps, occluders)
    }

    /// [`Self::sun_hours_at`], with the sun also coming through doors from `borrowed`.
    pub fn sun_hours_with(&self, borrowed: &[Borrowed], point: DVec3, normal: DVec3, steps: &[(DVec3, f64)], occluders: Option<&Occluders>) -> f64 {
        // A fold from +0, so a point that never sees the sun shows 0 rather than −0.
        steps.iter().filter(|(s, _)| self.sun_reaches(borrowed, point, normal, *s, occluders)).fold(0.0, |sum, (_, h)| sum + h)
    }

    /// Whether the sun in direction `sun` reaches a point, through this room's openings or
    /// through doors from `borrowed`.
    pub fn sun_reaches(&self, borrowed: &[Borrowed], point: DVec3, normal: DVec3, sun: DVec3, occluders: Option<&Occluders>) -> bool {
        self.sun_at(point, normal, sun, occluders) > 0.0 || borrowed.iter().any(|b| b.sun_at(point, normal, sun, occluders) > 0.0)
    }

    /// EN 17037 reference points of the windows (not rooflights), with the index of the
    /// opening in the scene: on the inner face, at the middle of the width,
    /// at least 1.2 m above the floor and 0.3 m above the sill (and not above the head).
    /// Each comes with the outward normal of the window, the way the sun is looked for.
    pub fn window_reference_points(&self) -> Vec<(usize, DVec3, DVec3)> {
        self.apertures
            .iter()
            .filter(|a| a.vertical)
            .map(|a| {
                let (z0, z1) = (a.origin.z, a.origin.z + a.u.z);
                let z = (z0 + 0.3).max(1.2).min(z1);
                let p = a.origin + a.v * 0.5 + DVec3::Z * (z - z0) + a.normal * 1e-4;
                (a.source, p, -a.normal)
            })
            .collect()
    }
}

/// Hours of direct sun on every point of a grid over a day's steps.
pub fn compute_sun_hours_grid(grid: &CalcGrid, daylight: &Daylight, occluders: Option<&Occluders>, steps: &[(DVec3, f64)]) -> GridResult {
    compute_sun_hours_grid_with(grid, daylight, &[], occluders, steps)
}

/// [`compute_sun_hours_grid`], with the sun also coming through doors from `borrowed`.
pub fn compute_sun_hours_grid_with(grid: &CalcGrid, daylight: &Daylight, borrowed: &[Borrowed], occluders: Option<&Occluders>, steps: &[(DVec3, f64)]) -> GridResult {
    crate::grid_values(grid, |p| daylight.sun_hours_with(borrowed, p, grid.normal, steps, occluders))
}

/// Daylight in a room at one moment (lx), with the sun.
#[derive(Clone, Debug)]
pub struct MomentSolution {
    /// Illuminance (lx) on each surface patch, after inter-reflection.
    pub radiosity: RadiositySolution,
    /// The openings as sources of the sky's diffuse light (in % of its horizontal illuminance).
    pub daylight: Daylight,
    pub moment: Moment,
    /// Daylight from the openings of other rooms, through doors and internal glazing.
    pub borrowed: Vec<Borrowed>,
}

impl MomentSolution {
    /// Direct sunlight at a point (lx).
    pub fn sun_at(&self, point: DVec3, normal: DVec3) -> f64 {
        match self.moment.sun {
            Some(s) if self.moment.direct_normal > 0.0 => {
                let occ = self.radiosity.occluders();
                self.moment.direct_normal
                    * (self.daylight.sun_at(point, normal, s, occ) + self.borrowed.iter().map(|b| b.sun_at(point, normal, s, occ)).sum::<f64>())
            }
            _ => 0.0,
        }
    }

    /// Light from the sky and the ground outside arriving directly (lx).
    pub fn sky_at(&self, point: DVec3, normal: DVec3) -> f64 {
        let occ = self.radiosity.occluders();
        let borrowed: f64 = self.borrowed.iter().map(|b| b.sky_at(point, normal, occ)).sum();
        self.moment.diffuse_horizontal / OUTDOOR * (self.daylight.direct_at(point, normal, occ) + borrowed)
    }

    /// Sun, sky, ground and inter-reflected light at a point (lx).
    pub fn lux_at(&self, point: DVec3, normal: DVec3) -> f64 {
        self.sun_at(point, normal) + self.sky_at(point, normal) + self.radiosity.indirect_at(point, normal)
    }
}

/// Solve the daylight at one moment in a prepared scene, all blinds open.
pub fn solve_moment(scene: &Scene, prepared: &Prepared, moment: Moment, tolerance: f64) -> MomentSolution {
    solve_moment_with(scene, prepared, moment, &[], tolerance)
}

/// Blinds to close at one moment, by the IES LM-83 rule applied at `points`.
pub fn moment_blinds(scene: &Scene, prepared: &Prepared, moment: Moment, points: &[(DVec3, DVec3)]) -> Vec<usize> {
    let Some(sun) = moment.sun.filter(|_| moment.direct_normal > 0.0) else { return Vec::new() };
    let all = Daylight::new(scene, DaylightSettings::default());
    let blinds = all.with_blinds();
    if blinds.is_empty() {
        return Vec::new();
    }
    let occ = prepared.occluders();
    let others: Vec<usize> = all.apertures.iter().map(|a| a.source).filter(|s| !blinds.contains(s)).collect();
    let lux = |d: &Daylight| -> Vec<f64> { points.par_iter().map(|&(p, n)| moment.direct_normal * d.sun_at(p, n, sun, occ)).collect() };
    let base = lux(&all.only(&others));
    let each: Vec<Vec<f64>> = blinds.iter().map(|&s| lux(&all.only(&[s]))).collect();
    choose_closed(&base, &each).iter().zip(&blinds).filter(|(c, _)| **c).map(|(_, &s)| s).collect()
}

/// Solve the daylight at one moment, with the blinds of the openings in `closed` closed.
pub fn solve_moment_with(scene: &Scene, prepared: &Prepared, moment: Moment, closed: &[usize], tolerance: f64) -> MomentSolution {
    let daylight = moment_daylight(scene, moment, closed);
    let occ = prepared.occluders();
    let (scale, sun) = moment.outdoor();
    let direct: Vec<f64> = prepared
        .patches
        .par_iter()
        .map(|p| match p.surface {
            Surface::Opening(_) => 0.0,
            _ => {
                let q = p.centre + p.normal * 1e-6;
                let sky = if scale > 0.0 { scale * daylight.direct_at(q, p.normal, occ) } else { 0.0 };
                sky + sun.map_or(0.0, |s| moment.direct_normal * daylight.sun_on_patch(p, s, occ))
            }
        })
        .collect();
    MomentSolution { radiosity: prepared.solve(direct, tolerance), daylight, moment, borrowed: Vec::new() }
}

/// The openings of a scene as sources at one moment (sky units), with the blinds of the
/// openings in `closed` closed and the sun lighting the buildings outside.
pub fn moment_daylight(scene: &Scene, moment: Moment, closed: &[usize]) -> Daylight {
    let mut daylight = Daylight::new(scene, moment.sky_settings());
    let (scale, sun) = moment.outdoor();
    if scale > 0.0 {
        daylight.sun_on_obstructions = sun.map(|s| (s, moment.direct_normal / scale));
        if !closed.is_empty() {
            daylight = daylight.with_closed(closed);
        }
    }
    daylight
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
    fn a_sunlit_building_face_is_brighter_and_a_shaded_one_is_not() {
        let mut scene = Scene::rectangle(6.0, 5.0, 3.0, crate::radiosity::Reflectances::default());
        scene.openings.push(Opening {
            placement: Placement::Wall { wall: 0, start: 1.0, end: 3.0, bottom: 1.0, top: 2.2 },
            transmittance: 1.0,
            glazed: false,
            depth: 0.0,
            internal: false,
            shading: Default::default(),
        });
        // A long block south of the window; its face towards the room faces north (+y).
        let block = |y0: f64, y1: f64| Obstruction {
            footprint: vec![DVec2::new(-50.0, y0), DVec2::new(56.0, y0), DVec2::new(56.0, y1), DVec2::new(-50.0, y1)],
            height: 10.0,
            reflectance: 0.5,
        };
        scene.obstructions.push(block(-15.0, -8.0));
        let mut d = Daylight::new(&scene, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 });
        let (p, n) = (DVec3::new(2.0, 1.5, 1.6), -DVec3::Y);
        let base = d.direct_at(p, n, None);
        let (alt, az): (f64, f64) = (30f64.to_radians(), 0.0);
        let north = DVec3::new(az.sin() * alt.cos(), az.cos() * alt.cos(), alt.sin());
        d.sun_on_obstructions = Some((north, 100.0));
        let lit = d.direct_at(p, n, None);
        // The face seen is lit at 100·cos 30° on top of the sky's 50 lx: its luminance grows
        // by that ratio, and so does its share of the light at the point.
        // The face's share: the same block painted black leaves only the sky above it.
        let face_share = {
            let mut black = scene.clone();
            black.obstructions[0].reflectance = 0.0;
            base - Daylight::new(&black, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 }).direct_at(p, n, None)
        };
        assert!(face_share > 0.0);
        let expected = base + face_share * 100.0 * 30f64.to_radians().cos() / 50.0;
        assert!((lit - expected).abs() < 1e-9 * expected.max(1.0), "{lit} vs {expected}");
        // Sun from the south lights the far side only.
        d.sun_on_obstructions = Some((DVec3::new(0.0, -north.y, north.z), 100.0));
        assert!((d.direct_at(p, n, None) - base).abs() < 1e-12);
        // A sun low in the east, grazing the face, lights it a little; a second block standing
        // just in front of the face, east of what the window sees (x 20–30 m), shades it.
        let grazing = DVec3::new(1.0, 0.02, 0.1).normalize();
        d.sun_on_obstructions = Some((grazing, 100.0));
        assert!(d.direct_at(p, n, None) - base > 1e-6, "a grazing sun still lights the face");
        let mut shaded = scene.clone();
        shaded.obstructions.push(Obstruction {
            footprint: vec![DVec2::new(20.0, -7.9), DVec2::new(30.0, -7.9), DVec2::new(30.0, -7.5), DVec2::new(20.0, -7.5)],
            height: 10.0,
            reflectance: 0.5,
        });
        let mut d2 = Daylight::new(&shaded, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 });
        assert!((d2.direct_at(p, n, None) - base).abs() < 1e-12, "the second block is out of sight");
        d2.sun_on_obstructions = Some((grazing, 100.0));
        assert!((d2.direct_at(p, n, None) - base).abs() < 1e-12, "the face is in the second block's shadow");
    }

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
            internal: false,
            shading: Default::default(),
        });
        let d = Daylight::new(&scene, DaylightSettings::default());
        // Wall 0 is y = 0 and the window faces +y: a surface facing +y has its back to it.
        assert_eq!(d.direct_at(DVec3::new(2.0, 1.0, 0.8), DVec3::Y, None), 0.0);
        assert!(d.direct_at(DVec3::new(2.0, 1.0, 0.8), -DVec3::Y, None) > 0.0);
    }
}
