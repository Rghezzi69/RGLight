//! Inter-reflections in a room by the radiosity method.
//!
//! The room is a floor outline (any simple polygon, so L-shaped and other
//! non-rectangular rooms work) with walls up to the ceiling, which is flat or
//! sloped (see [`crate::ceiling`]), plus box-shaped furniture. Every surface is split into convex patches. Each patch is a
//! diffuse (Lambertian) reflector with exitance M = ρ · (E_direct + Σ F·M_other).
//!
//! Form factors from a patch centre to each other patch use Lambert's contour
//! integral (exact for an unobstructed patch), after clipping the patch to the
//! hemisphere in front of the receiver. Obstruction by furniture and by the
//! walls of a non-convex room is tested with one ray between patch centres,
//! the usual approximation that becomes exact as patches get smaller.
//!
//! The method follows Goral, Torrance, Greenberg and Battaile (1984) and the
//! IES Lighting Handbook; nothing here is taken from another program.

use crate::geometry;
use crate::{direct_illuminance_with, LuminaireInstance};
use glam::{DVec2, DVec3};
use rayon::prelude::*;
use std::f64::consts::PI;

/// Diffuse reflectances (0–1) of the room surfaces.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reflectances {
    pub ceiling: f64,
    pub walls: f64,
    pub floor: f64,
}

impl Default for Reflectances {
    /// The usual office assumptions of EN 12464-1: 0.7 / 0.5 / 0.2.
    fn default() -> Self {
        Self { ceiling: 0.7, walls: 0.5, floor: 0.2 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Surface {
    Floor,
    Ceiling,
    /// Wall along outline edge k (from corner k to corner k + 1).
    Wall(usize),
    /// Furniture item k.
    Furniture(usize),
    /// Window or rooflight k (see [`crate::daylight`]).
    Opening(usize),
}

impl Surface {
    pub fn is_wall(self) -> bool {
        matches!(self, Surface::Wall(_))
    }
}

/// A box standing in the room (desk, cabinet, partition, …).
#[derive(Clone, Debug, PartialEq)]
pub struct Furniture {
    /// Centre of the footprint in plan (metres).
    pub centre: DVec2,
    /// Size along its own x (length), y (depth) and z (height), metres.
    pub size: DVec3,
    /// Height of the underside above the floor (0 = standing on the floor).
    pub elevation: f64,
    /// Rotation about the vertical axis, degrees (anticlockwise seen from above).
    pub rotation_deg: f64,
    pub reflectance: f64,
}

impl Furniture {
    fn frame(&self) -> (DVec3, DVec3, DVec3, DVec3) {
        let a = self.rotation_deg.to_radians();
        let ex = DVec3::new(a.cos(), a.sin(), 0.0);
        let ey = DVec3::new(-a.sin(), a.cos(), 0.0);
        let half = self.size.abs() * 0.5;
        let centre = self.centre.extend(self.elevation + half.z);
        (centre, ex * half.x, ey * half.y, DVec3::Z * half.z)
    }

    /// Footprint corners in plan, anticlockwise.
    pub fn footprint(&self) -> [DVec2; 4] {
        let (c, hx, hy, _) = self.frame();
        let c = c.truncate();
        let (hx, hy) = (hx.truncate(), hy.truncate());
        [c - hx - hy, c + hx - hy, c + hx + hy, c - hx + hy]
    }

    /// Whether a point is inside the box.
    pub fn contains(&self, p: DVec3) -> bool {
        self.as_box(0.0).contains(p)
    }

    fn as_box(&self, shrink: f64) -> OrientedBox {
        let a = self.rotation_deg.to_radians();
        let half = (self.size.abs() * 0.5 - DVec3::splat(shrink)).max(DVec3::ZERO);
        OrientedBox {
            centre: self.centre.extend(self.elevation + self.size.z.abs() * 0.5),
            half,
            cos: a.cos(),
            sin: a.sin(),
        }
    }
}

#[derive(Clone, Debug)]
struct OrientedBox {
    centre: DVec3,
    half: DVec3,
    cos: f64,
    sin: f64,
}

impl OrientedBox {
    fn local(&self, p: DVec3) -> DVec3 {
        let d = p - self.centre;
        DVec3::new(d.x * self.cos + d.y * self.sin, -d.x * self.sin + d.y * self.cos, d.z)
    }

    fn contains(&self, p: DVec3) -> bool {
        let l = self.local(p).abs();
        l.x <= self.half.x && l.y <= self.half.y && l.z <= self.half.z
    }

    /// Does the open segment a–b pass through the box?
    fn hits(&self, a: DVec3, b: DVec3) -> bool {
        let o = self.local(a);
        let w = b - a;
        let d = DVec3::new(w.x * self.cos + w.y * self.sin, -w.x * self.sin + w.y * self.cos, w.z);
        let (mut t0, mut t1) = (1e-9, 1.0 - 1e-9);
        for k in 0..3 {
            if d[k].abs() < 1e-15 {
                if o[k].abs() > self.half[k] {
                    return false;
                }
            } else {
                let (mut ta, mut tb) = ((-self.half[k] - o[k]) / d[k], (self.half[k] - o[k]) / d[k]);
                if ta > tb {
                    std::mem::swap(&mut ta, &mut tb);
                }
                t0 = f64::max(t0, ta);
                t1 = f64::min(t1, tb);
                if t0 > t1 {
                    return false;
                }
            }
        }
        true
    }
}

/// Everything that can block a line of sight inside the room.
#[derive(Clone, Debug, Default)]
pub struct Occluders {
    /// Wall segments in plan; only needed when the outline is not convex.
    walls: Vec<(DVec2, DVec2)>,
    boxes: Vec<OrientedBox>,
}

impl Occluders {
    pub fn is_empty(&self) -> bool {
        self.walls.is_empty() && self.boxes.is_empty()
    }

    /// True when something blocks the straight line from `a` to `b`.
    pub fn blocked(&self, a: DVec3, b: DVec3) -> bool {
        let (a2, b2) = (a.truncate(), b.truncate());
        self.walls.iter().any(|&(c, d)| geometry::segments_cross(a2, b2, c, d))
            || self.boxes.iter().any(|bx| bx.hits(a, b))
    }
}

#[derive(Clone, Debug)]
pub struct Patch {
    pub surface: Surface,
    /// Index of the flat face this patch lies on (patches on one face cannot see each other).
    pub face: usize,
    /// Convex polygon, anticlockwise seen from the side the normal points to.
    pub polygon: Vec<DVec3>,
    pub centre: DVec3,
    /// Unit normal on the visible side (into the room, or out of furniture).
    pub normal: DVec3,
    pub area: f64,
    pub reflectance: f64,
}

impl Patch {
    fn new(surface: Surface, face: usize, polygon: Vec<DVec3>, reflectance: f64) -> Option<Self> {
        // Area and centroid by a triangle fan.
        let (mut twice_area, mut centroid) = (DVec3::ZERO, DVec3::ZERO);
        for k in 1..polygon.len().saturating_sub(1) {
            let c = (polygon[k] - polygon[0]).cross(polygon[k + 1] - polygon[0]);
            twice_area += c;
            centroid += c.length() * (polygon[0] + polygon[k] + polygon[k + 1]) / 3.0;
        }
        let area = twice_area.length() * 0.5;
        if area < 1e-8 {
            return None;
        }
        Some(Self {
            surface,
            face,
            centre: centroid / (2.0 * area),
            normal: twice_area.normalize(),
            polygon,
            area,
            reflectance: reflectance.clamp(0.0, 0.99),
        })
    }
}

/// A room: floor outline with walls up to the ceiling, with furniture and openings.
#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    /// Floor outline in plan, metres; any simple polygon.
    pub outline: Vec<DVec2>,
    /// Height of a flat ceiling; used when `ceiling` is empty.
    pub height: f64,
    /// Sloped ceiling: the lowest of these planes. Empty for a flat ceiling at `height`.
    pub ceiling: Vec<crate::ceiling::CeilingPlane>,
    pub reflectances: Reflectances,
    pub furniture: Vec<Furniture>,
    /// Windows and rooflights; they reflect little and let daylight in.
    pub openings: Vec<crate::daylight::Opening>,
    /// Buildings and walls outside, which hide the sky and the sun from the openings.
    pub obstructions: Vec<crate::daylight::Obstruction>,
    /// Upper bound on the number of patches (more = finer, slower).
    pub max_patches: usize,
}

impl Scene {
    pub fn new(outline: Vec<DVec2>, height: f64, reflectances: Reflectances) -> Self {
        Self {
            outline: geometry::normalise(&outline),
            height,
            ceiling: Vec::new(),
            reflectances,
            furniture: Vec::new(),
            openings: Vec::new(),
            obstructions: Vec::new(),
            max_patches: 1800,
        }
    }

    /// The ceiling as planes (one level plane when it is flat).
    pub fn ceiling(&self) -> crate::ceiling::Ceiling {
        if self.ceiling.is_empty() {
            crate::ceiling::Ceiling::flat(self.height.max(0.01))
        } else {
            crate::ceiling::Ceiling { planes: self.ceiling.clone() }
        }
    }

    /// A window's place in its wall, (wall, start, end, sill, head), cut to the wall's
    /// length and kept under the ceiling; None for a rooflight or a window with no area.
    pub fn window_rect(&self, o: &crate::daylight::Opening) -> Option<(usize, f64, f64, f64, f64)> {
        let outline = geometry::normalise(&self.outline);
        let (k, s0, s1, z0, z1) = o.wall_rect(&outline, f64::INFINITY)?;
        let n = outline.len();
        let (a, b) = (outline[k], outline[(k + 1) % n]);
        let dir = (b - a) / a.distance(b);
        // The ceiling is lowest along a wall at one of the window's ends (it is concave).
        let c = self.ceiling();
        let top = c.at(a + dir * s0).min(c.at(a + dir * s1));
        let z1 = z1.min(top);
        (z1 - z0 > 1e-3).then_some((k, s0, s1, z0, z1))
    }

    /// A rectangular room with its corner at the origin.
    pub fn rectangle(length: f64, width: f64, height: f64, reflectances: Reflectances) -> Self {
        let o = vec![
            DVec2::ZERO,
            DVec2::new(length, 0.0),
            DVec2::new(length, width),
            DVec2::new(0.0, width),
        ];
        Self::new(o, height, reflectances)
    }

    pub fn occluders(&self) -> Occluders {
        let o = &self.outline;
        let n = o.len();
        let walls = if geometry::is_convex(o) { Vec::new() } else { (0..n).map(|k| (o[k], o[(k + 1) % n])).collect() };
        Occluders { walls, boxes: self.furniture.iter().map(|f| f.as_box(1e-7)).collect() }
    }

    /// Split every surface into convex patches of about the same size.
    pub fn patches(&self) -> Vec<Patch> {
        let outline = geometry::normalise(&self.outline);
        let ceiling = self.ceiling();
        let h = ceiling.range_over(&outline).1.max(0.01);
        let n = outline.len();
        let floor_area = geometry::signed_area(&outline).abs();
        let perimeter: f64 = (0..n).map(|k| outline[k].distance(outline[(k + 1) % n])).sum();
        let furniture_area: f64 = self
            .furniture
            .iter()
            .map(|f| {
                let s = f.size.abs();
                2.0 * (s.x * s.y + s.x * s.z + s.y * s.z)
            })
            .sum();
        let total = 2.0 * floor_area + perimeter * h + furniture_area;
        let size = (total / self.max_patches.max(6) as f64).sqrt().max(1e-3);
        let r = self.reflectances;
        let mut patches = Vec::new();
        let mut face = 0;

        // Floor and ceiling: grid cells clipped to convex pieces of the outline.
        let pieces = geometry::convex_pieces(&outline);
        let (min, max) = outline.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        let span = max - min;
        let (nx, ny) = (((span.x / size).round() as usize).max(1), ((span.y / size).round() as usize).max(1));
        let cell = DVec2::new(span.x / nx as f64, span.y / ny as f64);
        let mut floor_polys = Vec::new();
        for j in 0..ny {
            for i in 0..nx {
                let c0 = min + cell * DVec2::new(i as f64, j as f64);
                let square = [c0, c0 + DVec2::new(cell.x, 0.0), c0 + cell, c0 + DVec2::new(0.0, cell.y)];
                for piece in &pieces {
                    let clipped = geometry::clip_convex(&square, piece);
                    if clipped.len() >= 3 && geometry::signed_area(&clipped) > 1e-4 * cell.x * cell.y {
                        floor_polys.push(clipped);
                    }
                }
            }
        }
        for poly in &floor_polys {
            let p: Vec<DVec3> = poly.iter().map(|v| v.extend(0.0)).collect();
            patches.extend(Patch::new(Surface::Floor, face, p, r.floor));
        }
        face += 1;
        // Ceiling, one face per plane, with rooflights cut out of the cells they cover.
        let roofs: Vec<(usize, [DVec2; 4])> =
            self.openings.iter().enumerate().filter_map(|(i, o)| o.roof_corners().map(|c| (i, c))).collect();
        for (k, plane) in ceiling.planes.iter().enumerate() {
        for cell in &floor_polys {
            let poly = ceiling.region(k, cell);
            if poly.len() < 3 || geometry::signed_area(&poly) < 1e-9 {
                continue;
            }
            let mut parts: Vec<(Surface, Vec<DVec2>)> = vec![(Surface::Ceiling, poly)];
            for &(i, corners) in &roofs {
                let mut next = Vec::new();
                for (s, part) in parts {
                    if s != Surface::Ceiling {
                        next.push((s, part));
                        continue;
                    }
                    let inside = geometry::clip_convex(&part, &corners);
                    if inside.len() >= 3 && geometry::signed_area(&inside) > 1e-8 {
                        next.push((Surface::Opening(i), inside));
                    }
                    next.extend(subtract_convex(&part, &corners).into_iter().map(|p| (Surface::Ceiling, p)));
                }
                parts = next;
            }
            for (s, part) in parts {
                let rho = match s {
                    Surface::Opening(i) => self.openings[i].reflectance(),
                    _ => r.ceiling,
                };
                let p: Vec<DVec3> = part.iter().rev().map(|v| v.extend(plane.at(*v))).collect();
                patches.extend(Patch::new(s, face, p, rho));
            }
        }
        face += 1;
        }

        // Walls: u × v points into the room for an anticlockwise outline.
        // A wall with windows is cut into rectangles at the window edges; under a
        // sloped ceiling, cells are cut to the wall's top, a straight line between breaks.
        for k in 0..n {
            let (a, b) = (outline[k], outline[(k + 1) % n]);
            let len = a.distance(b);
            let dir2 = (b - a) / len;
            let dir = dir2.extend(0.0);
            let top = |s: f64| ceiling.at(a + dir2 * s);
            let holes: Vec<(usize, f64, f64, f64, f64)> = self
                .openings
                .iter()
                .enumerate()
                .filter_map(|(i, o)| self.window_rect(o).filter(|w| w.0 == k).map(|w| (i, w.1, w.2, w.3, w.4)))
                .collect();
            let mut ss = vec![0.0, len];
            ss.extend(ceiling.breaks_along(a, b));
            for &(_, s0, s1, _, _) in &holes {
                ss.extend([s0, s1]);
            }
            ss.sort_by(f64::total_cmp);
            ss.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
            for sw in ss.windows(2) {
                let (t0, t1) = (top(sw[0]), top(sw[1]));
                let mut zs = vec![0.0, t0.max(t1)];
                for &(_, s0, s1, z0, z1) in &holes {
                    if s0 < sw[1] - 1e-9 && s1 > sw[0] + 1e-9 {
                        zs.extend([z0, z1]);
                    }
                }
                zs.sort_by(f64::total_cmp);
                zs.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
                // Points above the wall's top in this stretch: z − top(s) > 0.
                let above = |q: DVec2| q.y - (t0 + (t1 - t0) * (q.x - sw[0]) / (sw[1] - sw[0]));
                let level = (t1 - t0).abs() < 1e-9;
                for zw in zs.windows(2) {
                    if zw[0] >= t0.max(t1) - 1e-9 {
                        continue;
                    }
                    let (sm, zm) = ((sw[0] + sw[1]) / 2.0, (zw[0] + zw[1]) / 2.0);
                    let (surface, rho) = match holes.iter().find(|w| sm > w.1 && sm < w.2 && zm > w.3 && zm < w.4) {
                        Some(w) => (Surface::Opening(w.0), self.openings[w.0].reflectance()),
                        None => (Surface::Wall(k), r.walls),
                    };
                    let origin = a.extend(0.0) + dir * sw[0] + DVec3::Z * zw[0];
                    for poly in subdivide(origin, DVec3::Z * (zw[1] - zw[0]), dir * (sw[1] - sw[0]), size) {
                        if level || zw[1] <= t0.min(t1) + 1e-9 {
                            patches.extend(Patch::new(surface, face, poly, rho));
                            continue;
                        }
                        // In (s, z) coordinates along the wall, cut to the top.
                        let sz: Vec<DVec2> = poly.iter().map(|q| DVec2::new((q.truncate() - a).dot(dir2), q.z)).collect();
                        let cut = crate::ceiling::clip_linear(&sz, above);
                        if cut.len() >= 3 {
                            let p: Vec<DVec3> = cut.iter().map(|q| a.extend(0.0) + dir * q.x + DVec3::Z * q.y).collect();
                            patches.extend(Patch::new(surface, face, p, rho));
                        }
                    }
                }
            }
            face += 1;
        }

        // Furniture boxes: six faces with outward normals; skip faces against the floor or ceiling.
        for (k, f) in self.furniture.iter().enumerate() {
            let (c, hx, hy, hz) = f.frame();
            let mut faces = vec![
                (c + hx - hy - hz, hy * 2.0, hz * 2.0),
                (c - hx - hy - hz, hz * 2.0, hy * 2.0),
                (c - hx + hy - hz, hz * 2.0, hx * 2.0),
                (c - hx - hy - hz, hx * 2.0, hz * 2.0),
            ];
            if c.z + hz.z < ceiling.at(c.truncate()) - 1e-6 {
                faces.push((c - hx - hy + hz, hx * 2.0, hy * 2.0));
            }
            if f.elevation > 1e-6 {
                faces.push((c - hx - hy - hz, hy * 2.0, hx * 2.0));
            }
            for (origin, u, v) in faces {
                for poly in subdivide(origin, u, v, size) {
                    patches.extend(Patch::new(Surface::Furniture(k), face, poly, f.reflectance));
                }
                face += 1;
            }
        }
        patches
    }
}

/// Split the parallelogram origin + s·u + t·v into near-square quads.
fn subdivide(origin: DVec3, u: DVec3, v: DVec3, size: f64) -> Vec<Vec<DVec3>> {
    let nu = ((u.length() / size).round() as usize).max(1);
    let nv = ((v.length() / size).round() as usize).max(1);
    let (du, dv) = (u / nu as f64, v / nv as f64);
    let mut out = Vec::with_capacity(nu * nv);
    for j in 0..nv {
        for i in 0..nu {
            let p0 = origin + du * i as f64 + dv * j as f64;
            out.push(vec![p0, p0 + du, p0 + du + dv, p0 + dv]);
        }
    }
    out
}

/// Convex pieces of `poly` outside the convex polygon `hole` (both anticlockwise).
fn subtract_convex(poly: &[DVec2], hole: &[DVec2]) -> Vec<Vec<DVec2>> {
    let mut rest = poly.to_vec();
    let mut out = Vec::new();
    let n = hole.len();
    for k in 0..n {
        let (a, b) = (hole[k], hole[(k + 1) % n]);
        let outside = geometry::clip_left(&rest, b, a);
        if outside.len() >= 3 && geometry::signed_area(&outside) > 1e-8 {
            out.push(outside);
        }
        rest = geometry::clip_left(&rest, a, b);
        if rest.len() < 3 {
            break;
        }
    }
    out
}

/// The converged radiosity solution for one scene and luminaire set.
/// Values are for new luminaires (maintenance factor 1).
#[derive(Clone, Debug)]
pub struct RadiositySolution {
    pub patches: Vec<Patch>,
    /// Direct illuminance on each patch (lx).
    pub direct: Vec<f64>,
    /// Exitance leaving each patch (lm/m²).
    pub exitance: Vec<f64>,
    pub occluders: Occluders,
    pub iterations: usize,
    /// Surfaces of other rooms seen through openings into them, lighting this room.
    pub beyond: Vec<Beyond>,
}

/// A patch of another room seen through an opening, in this room's coordinates.
#[derive(Clone, Debug)]
pub struct BeyondPatch {
    pub polygon: Vec<DVec3>,
    pub normal: DVec3,
    /// Light leaving it (lm/m²).
    pub exitance: f64,
}

/// The surfaces of a room next door, seen through an opening between the rooms. Their light
/// keeps its direction: a point gets the light of each surface it sees through the opening.
#[derive(Clone, Debug, Default)]
pub struct Beyond {
    pub patches: Vec<BeyondPatch>,
    /// The opening: a convex planar polygon in this room's coordinates.
    pub portal: Vec<DVec3>,
    /// What blocks lines of sight in the other room, in its own coordinates.
    pub occluders: Option<Occluders>,
    /// Add to a point of the other room to get this room's coordinates.
    pub shift: DVec3,
    /// Share of the light the opening passes.
    pub transmittance: f64,
}

impl Beyond {
    /// Illuminance at `point` of this room facing `normal` from the surfaces beyond the
    /// opening; `here`: what blocks lines of sight in this room.
    pub fn at(&self, point: DVec3, normal: DVec3, here: Option<&Occluders>) -> f64 {
        let n = normal.normalize_or_zero();
        self.transmittance
            * self.patches.iter().filter(|p| p.exitance > 0.0).map(|p| p.exitance * self.factor(point, n, p, here)).sum::<f64>()
    }

    /// Configuration factor from `point` to the part of patch `p` seen through the opening.
    pub fn factor(&self, point: DVec3, n: DVec3, p: &BeyondPatch, here: Option<&Occluders>) -> f64 {
        let Some(q) = seen_through(point, &p.polygon, &self.portal) else { return 0.0 };
        let f = form_factor_point_to_polygon(point, n, &q);
        if f <= 0.0 {
            return 0.0;
        }
        // The ray to the middle of the part seen: where it crosses the opening, and where it
        // meets the patch.
        let x = q.iter().copied().sum::<DVec3>() / q.len() as f64;
        let dir = (x - point).normalize();
        let dn = dir.dot(p.normal);
        if dn >= -1e-12 {
            return 0.0;
        }
        let hit = point + dir * ((p.polygon[0] - point).dot(p.normal) / dn);
        if here.is_some_and(|o| o.blocked(point, x - dir * 1e-6)) {
            return 0.0;
        }
        if self.occluders.as_ref().is_some_and(|o| o.blocked(x + dir * 1e-6 - self.shift, hit + p.normal * 1e-6 - self.shift)) {
            return 0.0;
        }
        f
    }
}

/// The part of the convex polygon `poly` that `p` sees through the convex planar polygon
/// `piece` lying between them, on the plane of `piece`; None when nothing is seen.
pub(crate) fn seen_through(p: DVec3, poly: &[DVec3], piece: &[DVec3]) -> Option<Vec<DVec3>> {
    if piece.len() < 3 {
        return None;
    }
    let o = piece[0];
    let m = (piece[1] - o).cross(piece[2] - o).normalize_or_zero();
    let sp = (p - o).dot(m);
    if sp.abs() < 1e-9 {
        return None;
    }
    // Keep the part of the polygon beyond the plane of the piece, seen from p.
    let beyond = |q: DVec3| -(q - o).dot(m) * sp.signum();
    let k = poly.len();
    let mut kept: Vec<DVec3> = Vec::with_capacity(k + 2);
    for i in 0..k {
        let (a, b) = (poly[i], poly[(i + 1) % k]);
        let (da, db) = (beyond(a), beyond(b));
        if da >= 0.0 {
            kept.push(a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            kept.push(a + (b - a) * (da / (da - db)));
        }
    }
    if kept.len() < 3 {
        return None;
    }
    // Central projection from p onto the plane, then into its 2D coordinates.
    let e1 = (piece[1] - o).normalize();
    let e2 = m.cross(e1);
    let flat = |q: DVec3| DVec2::new((q - o).dot(e1), (q - o).dot(e2));
    let ccw = |v: Vec<DVec2>| if geometry::signed_area(&v) < 0.0 { v.into_iter().rev().collect() } else { v };
    let projected: Vec<DVec2> = kept
        .iter()
        .map(|&q| {
            let dq = (q - o).dot(m);
            flat(p + (q - p) * (sp / (sp - dq)))
        })
        .collect();
    let clipped = geometry::clip_convex(&ccw(projected), &ccw(piece.iter().map(|&q| flat(q)).collect()));
    (clipped.len() >= 3 && geometry::signed_area(&clipped).abs() > 1e-12).then(|| clipped.iter().map(|v| o + e1 * v.x + e2 * v.y).collect())
}

impl RadiositySolution {
    /// Total illuminance on a patch (lx): exitance / reflectance, or direct if black.
    pub fn illuminance(&self, k: usize) -> f64 {
        let p = &self.patches[k];
        if p.reflectance > 0.0 { self.exitance[k] / p.reflectance } else { self.direct[k] }
    }

    /// Area-weighted average total illuminance on the surfaces that match.
    pub fn average_illuminance(&self, pick: impl Fn(Surface) -> bool) -> f64 {
        let (mut sum, mut area) = (0.0, 0.0);
        for (k, p) in self.patches.iter().enumerate() {
            if pick(p.surface) {
                sum += self.illuminance(k) * p.area;
                area += p.area;
            }
        }
        if area > 0.0 { sum / area } else { 0.0 }
    }

    pub fn occluders(&self) -> Option<&Occluders> {
        (!self.occluders.is_empty()).then_some(&self.occluders)
    }

    /// Direct illuminance at a point, with shadows from this scene's obstructions.
    pub fn direct_at(&self, luminaires: &[LuminaireInstance], point: DVec3, normal: DVec3) -> f64 {
        direct_illuminance_with(luminaires, point, normal, self.occluders())
    }

    /// Reflected (indirect) illuminance at `point` on a surface facing `normal`.
    pub fn indirect_at(&self, point: DVec3, normal: DVec3) -> f64 {
        let n = normal.normalize_or_zero();
        let occ = self.occluders();
        self.patches
            .iter()
            .zip(&self.exitance)
            .filter(|&(_, &m)| m > 0.0)
            .map(|(p, &m)| {
                let f = form_factor_point_to_polygon(point, n, &p.polygon);
                if f > 0.0 && occ.is_some_and(|o| o.blocked(point, p.centre + p.normal * 1e-6)) {
                    0.0
                } else {
                    m * f
                }
            })
            .sum::<f64>()
            + self.beyond.iter().map(|b| b.at(point, n, occ)).sum::<f64>()
    }
}

/// Solve the inter-reflections. `tolerance` is the largest change in exitance
/// allowed between the last two iterations, as a fraction of the largest exitance.
pub fn solve(scene: &Scene, luminaires: &[LuminaireInstance], tolerance: f64) -> RadiositySolution {
    solve_prepared(&prepare(scene), luminaires, tolerance)
}

/// Solve for luminaires in a scene already prepared (form factors computed).
pub fn solve_prepared(prepared: &Prepared, luminaires: &[LuminaireInstance], tolerance: f64) -> RadiositySolution {
    let occ = prepared.occluders();
    let direct: Vec<f64> = prepared
        .patches
        .par_iter()
        .map(|p| direct_illuminance_with(luminaires, p.centre + p.normal * 1e-6, p.normal, occ))
        .collect();
    prepared.solve(direct, tolerance)
}

/// A scene's patches and form factors, ready to solve for any light source.
/// The form factors are the slow part, so one preparation can serve both
/// electric light and daylight, and repeated solves while luminaires move.
#[derive(Clone, Debug)]
pub struct Prepared {
    pub patches: Vec<Patch>,
    pub occluders: Occluders,
    /// Row-major form factors (f32 to halve memory); None when nothing reflects.
    ff: Option<Vec<f32>>,
}

impl Prepared {
    pub fn occluders(&self) -> Option<&Occluders> {
        (!self.occluders.is_empty()).then_some(&self.occluders)
    }

    /// Inter-reflect the given direct illuminance on each patch (Gauss–Seidel;
    /// converges because every reflectance is below 1).
    pub fn solve(&self, direct: Vec<f64>, tolerance: f64) -> RadiositySolution {
        let emitted = vec![0.0; direct.len()];
        self.solve_emitting(direct, &emitted, tolerance)
    }

    /// As [`Prepared::solve`], with light also leaving some patches on its own (lm/m²),
    /// such as an opening into another room passing on the light that reaches it there.
    pub fn solve_emitting(&self, direct: Vec<f64>, emitted: &[f64], tolerance: f64) -> RadiositySolution {
        let patches = self.patches.clone();
        let occluders = self.occluders.clone();
        let n = patches.len();
        let emitted: Vec<f64> = (0..n).map(|k| emitted.get(k).copied().unwrap_or(0.0)).collect();
        let Some(ff) = &self.ff else {
            // Nothing reflects: the emitting patches light the others directly, once.
            let mut direct = direct;
            if emitted.iter().any(|&e| e > 0.0) {
                for (i, d) in direct.iter_mut().enumerate() {
                    *d += self.received(i, &emitted);
                }
            }
            return RadiositySolution { patches, direct, exitance: emitted, occluders, iterations: 0, beyond: Vec::new() };
        };
        let mut m: Vec<f64> = patches.iter().zip(&direct).zip(&emitted).map(|((p, e), s)| s + p.reflectance * e).collect();
        let mut iterations = 0;
        for _ in 0..500 {
            iterations += 1;
            let mut max_change: f64 = 0.0;
            for i in 0..n {
                let row = &ff[i * n..(i + 1) * n];
                let incoming: f64 = row.iter().zip(&m).map(|(&f, &mj)| f as f64 * mj).sum();
                let new = emitted[i] + patches[i].reflectance * (direct[i] + incoming);
                max_change = max_change.max((new - m[i]).abs());
                m[i] = new;
            }
            let scale = m.iter().copied().fold(0.0, f64::max).max(1e-12);
            if max_change <= tolerance * scale {
                break;
            }
        }
        RadiositySolution { patches, direct, exitance: m, occluders, iterations, beyond: Vec::new() }
    }
}

impl Prepared {
    /// One Gauss–Seidel sweep of the inter-reflections: each patch's exitance `m` from the
    /// light arriving directly (`direct`) and from the other patches as they are. Returns the
    /// largest change.
    pub fn sweep(&self, direct: &[f64], m: &mut [f64]) -> f64 {
        let n = self.patches.len();
        let mut max_change: f64 = 0.0;
        for i in 0..n {
            let incoming: f64 = match &self.ff {
                Some(ff) => ff[i * n..(i + 1) * n].iter().zip(m.iter()).map(|(&f, &mj)| f as f64 * mj).sum(),
                None => 0.0,
            };
            let new = self.patches[i].reflectance * (direct[i] + incoming);
            max_change = max_change.max((new - m[i]).abs());
            m[i] = new;
        }
        max_change
    }

    /// The solution of patches leaving `exitance` with `direct` arriving on them.
    pub fn solution(&self, direct: Vec<f64>, exitance: Vec<f64>, iterations: usize) -> RadiositySolution {
        RadiositySolution { patches: self.patches.clone(), direct, exitance, occluders: self.occluders.clone(), iterations, beyond: Vec::new() }
    }

    /// Illuminance arriving on patch `i` from patches leaving `exitance` (lm/m²).
    pub fn received(&self, i: usize, exitance: &[f64]) -> f64 {
        let n = self.patches.len();
        match &self.ff {
            Some(ff) => ff[i * n..(i + 1) * n].iter().zip(exitance).map(|(&f, &m)| f as f64 * m).sum(),
            None => {
                // No form factors were kept (nothing reflects): compute this row.
                let pi = &self.patches[i];
                let occ = self.occluders();
                let from = pi.centre + pi.normal * 1e-6;
                self.patches
                    .iter()
                    .zip(exitance)
                    .filter(|&(pj, &m)| m > 0.0 && pj.face != pi.face)
                    .map(|(pj, &m)| {
                        let f = form_factor_point_to_polygon(pi.centre, pi.normal, &pj.polygon);
                        if f > 0.0 && occ.is_some_and(|o| o.blocked(from, pj.centre + pj.normal * 1e-6)) { 0.0 } else { m * f }
                    })
                    .sum()
            }
        }
    }

    /// Total illuminance on patch `i` of a solution of this scene: direct light plus the
    /// light from every other patch (also for black patches, such as open doorways).
    pub fn irradiance(&self, solution: &RadiositySolution, i: usize) -> f64 {
        if self.ff.is_none() {
            return solution.direct[i];
        }
        solution.direct[i] + self.received(i, &solution.exitance)
    }
}

/// Patches, obstructions and form factors of a scene.
pub fn prepare(scene: &Scene) -> Prepared {
    let patches = scene.patches();
    let occluders = scene.occluders();
    let occ = (!occluders.is_empty()).then_some(&occluders);
    let n = patches.len();
    if patches.iter().all(|p| p.reflectance == 0.0) {
        return Prepared { patches, occluders, ff: None };
    }

    // Form factors from each patch centre to every other patch.
    let ff: Vec<f32> = (0..n)
        .into_par_iter()
        .flat_map_iter(|i| {
            let pi = &patches[i];
            let from = pi.centre + pi.normal * 1e-6;
            patches.iter().map(move |pj| {
                if pj.face == pi.face {
                    return 0.0;
                }
                let f = form_factor_point_to_polygon(pi.centre, pi.normal, &pj.polygon);
                if f > 0.0 && occ.is_some_and(|o| o.blocked(from, pj.centre + pj.normal * 1e-6)) {
                    0.0
                } else {
                    f as f32
                }
            })
        })
        .collect();
    Prepared { patches, occluders, ff: Some(ff) }
}

/// Form factor from a differential area at `p` with unit normal `n` to a
/// planar convex polygon (Lambert's formula, exact). The part of the polygon
/// behind the receiver is clipped away first.
pub fn form_factor_point_to_polygon(p: DVec3, n: DVec3, polygon: &[DVec3]) -> f64 {
    const EPS: f64 = 1e-9;
    // Sutherland–Hodgman against the plane through p: keep (q − p)·n > EPS.
    let mut clipped = [DVec3::ZERO; 16];
    let mut count = 0;
    let len = polygon.len();
    for k in 0..len {
        let (a, b) = (polygon[k], polygon[(k + 1) % len]);
        let (da, db) = ((a - p).dot(n), (b - p).dot(n));
        if da > EPS && count < clipped.len() {
            clipped[count] = a - p;
            count += 1;
        }
        if (da > EPS) != (db > EPS) && count < clipped.len() {
            let t = (EPS - da) / (db - da);
            clipped[count] = a + (b - a) * t - p;
            count += 1;
        }
    }
    if count < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for k in 0..count {
        let (r0, r1) = (clipped[k], clipped[(k + 1) % count]);
        let c = r0.cross(r1);
        let cl = c.length();
        if cl < 1e-15 {
            continue;
        }
        let gamma = cl.atan2(r0.dot(r1));
        sum += gamma * n.dot(c) / cl;
    }
    (sum / (2.0 * PI)).abs()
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

    fn uniform(rho: f64) -> Reflectances {
        Reflectances { ceiling: rho, walls: rho, floor: rho }
    }

    fn l_room(rho: f64) -> Scene {
        let o = [(0.0, 0.0), (8.0, 0.0), (8.0, 3.0), (4.0, 3.0), (4.0, 6.0), (0.0, 6.0)]
            .map(|(x, y)| DVec2::new(x, y))
            .to_vec();
        Scene::new(o, 3.0, uniform(rho))
    }

    fn table() -> Furniture {
        Furniture {
            centre: DVec2::new(3.0, 2.0),
            size: DVec3::new(1.6, 0.8, 0.05),
            elevation: 0.7,
            rotation_deg: 0.0,
            reflectance: 0.5,
        }
    }

    /// Rectangle a × b parallel to the receiver at distance c, receiver
    /// under one corner: the standard closed-form result.
    #[test]
    fn form_factor_matches_closed_form() {
        let (a, b, c) = (2.0, 3.0, 1.5);
        let poly = [
            DVec3::new(0.0, 0.0, c),
            DVec3::new(a, 0.0, c),
            DVec3::new(a, b, c),
            DVec3::new(0.0, b, c),
        ];
        let f = form_factor_point_to_polygon(DVec3::ZERO, DVec3::Z, &poly);
        let (x, y) = (a / c, b / c);
        let (sx, sy) = ((1.0 + x * x).sqrt(), (1.0 + y * y).sqrt());
        let expect = (x / sx * (y / sx).atan() + y / sy * (x / sy).atan()) / (2.0 * PI);
        assert!((f - expect).abs() < 1e-12, "{f} vs {expect}");
    }

    #[test]
    fn huge_plane_fills_hemisphere_and_back_side_is_clipped() {
        let s = 1e6;
        let above = [
            DVec3::new(-s, -s, 1.0),
            DVec3::new(s, -s, 1.0),
            DVec3::new(s, s, 1.0),
            DVec3::new(-s, s, 1.0),
        ];
        assert!((form_factor_point_to_polygon(DVec3::ZERO, DVec3::Z, &above) - 1.0).abs() < 1e-5);
        assert_eq!(form_factor_point_to_polygon(DVec3::ZERO, -DVec3::Z, &above), 0.0);
        // A wall straddling the receiver's plane counts only its upper half.
        let wall = [
            DVec3::new(1.0, -1.0, -1.0),
            DVec3::new(1.0, 1.0, -1.0),
            DVec3::new(1.0, 1.0, 1.0),
            DVec3::new(1.0, -1.0, 1.0),
        ];
        let upper = [
            DVec3::new(1.0, -1.0, 0.0),
            DVec3::new(1.0, 1.0, 0.0),
            DVec3::new(1.0, 1.0, 1.0),
            DVec3::new(1.0, -1.0, 1.0),
        ];
        let a = form_factor_point_to_polygon(DVec3::ZERO, DVec3::Z, &wall);
        let b = form_factor_point_to_polygon(DVec3::ZERO, DVec3::Z, &upper);
        assert!((a - b).abs() < 1e-6);
    }

    /// From any point inside a closed convex room, the surfaces fill the whole hemisphere.
    #[test]
    fn form_factors_from_a_patch_sum_to_one() {
        let scene = Scene::rectangle(5.0, 4.0, 3.0, Reflectances::default());
        let patches = scene.patches();
        for i in [0, patches.len() / 2, patches.len() - 1] {
            let pi = &patches[i];
            let sum: f64 = patches
                .iter()
                .filter(|pj| pj.face != pi.face)
                .map(|pj| form_factor_point_to_polygon(pi.centre, pi.normal, &pj.polygon))
                .sum();
            assert!((sum - 1.0).abs() < 1e-6, "patch {i}: {sum}");
        }
    }

    #[test]
    fn patches_cover_every_surface_exactly() {
        let mut scene = l_room(0.5);
        scene.furniture.push(table());
        let patches = scene.patches();
        let area = |s: fn(Surface) -> bool| patches.iter().filter(|p| s(p.surface)).map(|p| p.area).sum::<f64>();
        assert!((area(|s| s == Surface::Floor) - 36.0).abs() < 1e-6);
        assert!((area(|s| s == Surface::Ceiling) - 36.0).abs() < 1e-6);
        assert!((area(Surface::is_wall) - 28.0 * 3.0).abs() < 1e-6);
        let t = table();
        let box_area = 2.0 * (1.6 * 0.8 + 1.6 * 0.05 + 0.8 * 0.05);
        assert!((area(|s| matches!(s, Surface::Furniture(_))) - box_area).abs() < 1e-6);
        // Every patch normal faces into the room (or out of the table).
        for p in &patches {
            let probe = p.centre + p.normal * 0.01;
            let inside_room = geometry::contains(&scene.outline, probe.truncate()) && probe.z > 0.0 && probe.z < 3.0;
            assert!(inside_room && !t.contains(probe), "{:?}", p.surface);
        }
    }

    #[test]
    fn openings_are_cut_out_of_walls_and_ceiling_exactly() {
        use crate::daylight::{Daylight, DaylightSettings, Opening, Placement, Sky};
        let mut scene = l_room(0.5);
        let wall = |wall, start, end, bottom, top| Opening {
            placement: Placement::Wall { wall, start, end, bottom, top },
            transmittance: 1.0,
            glazed: false,
            depth: 0.0,
            internal: false,
            shading: Default::default(),
        };
        scene.openings = vec![
            wall(0, 1.0, 3.0, 1.0, 2.2),
            // Full height, like a glazed door, on the inner wall of the L.
            wall(3, 0.5, 2.5, 0.0, 3.0),
            // Not a wall of this room: ignored.
            wall(99, 0.0, 1.0, 0.0, 1.0),
            // Rooflight over the inner corner, partly outside the room (3 m² inside).
            Opening {
                placement: Placement::Roof { centre: DVec2::new(4.0, 3.0), size: DVec2::new(2.0, 2.0), rotation_deg: 0.0 },
                transmittance: 1.0,
                glazed: false,
                depth: 0.0,
                internal: false,
                shading: Default::default(),
            },
        ];
        let patches = scene.patches();
        let area = |s: &dyn Fn(Surface) -> bool| patches.iter().filter(|p| s(p.surface)).map(|p| p.area).sum::<f64>();
        assert!((area(&|s| s == Surface::Ceiling) - 33.0).abs() < 1e-6);
        assert!((area(&Surface::is_wall) - (84.0 - 2.4 - 6.0)).abs() < 1e-6);
        assert!((area(&|s| s == Surface::Opening(0)) - 2.4).abs() < 1e-6);
        assert!((area(&|s| s == Surface::Opening(1)) - 6.0).abs() < 1e-6);
        assert!((area(&|s| s == Surface::Opening(3)) - 3.0).abs() < 1e-6);
        assert_eq!(area(&|s| s == Surface::Opening(2)), 0.0);

        // Uniform sky through the clipped rooflight equals 100 × the
        // configuration factor of the two pieces inside the room.
        let only_roof = Scene { openings: vec![scene.openings[3]], ..scene.clone() };
        let d = Daylight::new(&only_roof, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 });
        let p = DVec3::new(2.5, 1.5, 0.8);
        let rect = |x0: f64, x1: f64, y0: f64, y1: f64| {
            let q = [DVec3::new(x0, y0, 3.0), DVec3::new(x1, y0, 3.0), DVec3::new(x1, y1, 3.0), DVec3::new(x0, y1, 3.0)];
            form_factor_point_to_polygon(p, DVec3::Z, &q)
        };
        let exact = 100.0 * (rect(3.0, 5.0, 2.0, 3.0) + rect(3.0, 4.0, 3.0, 4.0));
        let got = d.direct_at(p, DVec3::Z, Some(&scene.occluders()));
        assert!((got - exact).abs() < 1e-6 * exact, "{got} vs {exact}");
    }

    /// Flux balance for a closed room with one reflectance ρ: everything that
    /// is emitted is finally absorbed, so Σ A·E·(1 − ρ) = Φ.
    #[test]
    fn closed_room_conserves_energy() {
        let rho = 0.6;
        let scene = Scene::rectangle(6.0, 4.0, 3.0, uniform(rho));
        let lum = LuminaireInstance::new(isotropic(100.0), DVec3::new(3.0, 2.0, 1.5));
        let flux = 4.0 * PI * 100.0;
        let sol = solve(&scene, &[lum], 1e-9);
        let direct_flux: f64 = sol.patches.iter().zip(&sol.direct).map(|(p, e)| p.area * e).sum();
        let absorbed: f64 = (0..sol.patches.len())
            .map(|k| sol.patches[k].area * sol.illuminance(k) * (1.0 - rho))
            .sum();
        assert!((direct_flux / flux - 1.0).abs() < 0.01, "direct {direct_flux} vs {flux}");
        assert!((absorbed / flux - 1.0).abs() < 0.02, "absorbed {absorbed} vs {flux}");
    }

    /// The same balance must hold in an L-shaped room with furniture, where
    /// walls and the table block some lines of sight.
    #[test]
    fn l_shaped_room_with_furniture_conserves_energy() {
        let rho = 0.6;
        let mut scene = l_room(rho);
        scene.furniture.push(Furniture { reflectance: rho, ..table() });
        let lum = LuminaireInstance::new(isotropic(100.0), DVec3::new(2.0, 1.5, 2.5));
        let flux = 4.0 * PI * 100.0;
        let sol = solve(&scene, &[lum], 1e-9);
        let direct_flux: f64 = sol.patches.iter().zip(&sol.direct).map(|(p, e)| p.area * e).sum();
        let absorbed: f64 = (0..sol.patches.len())
            .map(|k| sol.patches[k].area * sol.illuminance(k) * (1.0 - rho))
            .sum();
        assert!((direct_flux / flux - 1.0).abs() < 0.03, "direct {direct_flux} vs {flux}");
        assert!((absorbed / flux - 1.0).abs() < 0.05, "absorbed {absorbed} vs {flux}");
    }

    #[test]
    fn furniture_and_walls_cast_shadows() {
        let mut scene = l_room(0.0);
        scene.furniture.push(table());
        let occ = scene.occluders();
        let lum = [LuminaireInstance::new(isotropic(1000.0), DVec3::new(3.0, 2.0, 2.9))];
        // Under the table: dark. Beside it: lit.
        assert_eq!(direct_illuminance_with(&lum, DVec3::new(3.0, 2.0, 0.0), DVec3::Z, Some(&occ)), 0.0);
        assert!(direct_illuminance_with(&lum, DVec3::new(1.0, 2.0, 0.0), DVec3::Z, Some(&occ)) > 0.0);
        // Round the corner of the L, out of sight of a luminaire in the other arm.
        let far = [LuminaireInstance::new(isotropic(1000.0), DVec3::new(7.5, 0.5, 2.9))];
        // A point on the far wall of the other arm: the line to it crosses the notch.
        let wall_point = DVec3::new(3.5, 6.0, 1.0);
        assert_eq!(direct_illuminance_with(&far, wall_point, -DVec3::Y, Some(&occ)), 0.0);
        assert!(direct_illuminance_with(&far, wall_point, -DVec3::Y, None) > 0.0);
    }

    /// Timing check: `cargo test --release -p calc -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn timing_l_room_with_furniture() {
        let mut scene = l_room(0.5);
        for k in 0..6 {
            scene.furniture.push(Furniture { centre: DVec2::new(1.5 + k as f64, 1.5), ..table() });
        }
        let lums: Vec<_> = (0..12)
            .map(|k| LuminaireInstance::new(isotropic(500.0), DVec3::new(1.0 + (k % 4) as f64 * 2.0, 1.0 + (k / 4) as f64 * 2.0, 2.9)))
            .collect();
        let t = std::time::Instant::now();
        let sol = solve(&scene, &lums, 1e-4);
        println!("{} patches, {} iterations, {:.0} ms", sol.patches.len(), sol.iterations, t.elapsed().as_secs_f64() * 1e3);
    }

    #[test]
    fn black_room_has_no_indirect_light() {
        let scene = Scene::rectangle(4.0, 4.0, 3.0, uniform(0.0));
        let lum = LuminaireInstance::new(isotropic(500.0), DVec3::new(2.0, 2.0, 2.9));
        let sol = solve(&scene, &[lum], 1e-6);
        assert_eq!(sol.indirect_at(DVec3::new(2.0, 2.0, 0.8), DVec3::Z), 0.0);
    }

    /// In a nearly closed white cube, light inter-reflects many times, so the
    /// average surface illuminance approaches Φ / (A · (1 − ρ)).
    #[test]
    fn high_reflectance_amplifies_as_expected() {
        let rho = 0.9;
        let scene = Scene::rectangle(3.0, 3.0, 3.0, uniform(rho));
        let lum = LuminaireInstance::new(isotropic(100.0), DVec3::new(1.5, 1.5, 1.5));
        let sol = solve(&scene, &[lum], 1e-9);
        let area = 6.0 * 9.0;
        let expect = 4.0 * PI * 100.0 / (area * (1.0 - rho));
        let avg = sol.average_illuminance(|_| true);
        assert!((avg / expect - 1.0).abs() < 0.02, "{avg} vs {expect}");
    }
}
