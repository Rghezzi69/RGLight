//! Sloped ceilings.
//!
//! The ceiling is the lowest of one or more planes z = z0 + slope · p, with p
//! a point in plan. One level plane is a flat ceiling, one tilted plane a
//! mono-pitch (lean-to) ceiling, two planes meeting at a ridge a duo-pitch
//! (gable) ceiling, and more planes a hipped one. Because the ceiling is the
//! lowest of the planes, the space under it is convex in height: a ceiling
//! never hides one point of the room from another.

use glam::{DVec2, DVec3};

/// A plane z = z0 + slope · p over the plan.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CeilingPlane {
    pub z0: f64,
    /// Rise per metre along x and y.
    pub slope: DVec2,
}

impl CeilingPlane {
    pub fn flat(height: f64) -> Self {
        Self { z0: height, slope: DVec2::ZERO }
    }

    /// The plane through `at` with height `z` there, rising `rise` per metre along `towards`.
    pub fn through(at: DVec2, z: f64, towards: DVec2, rise: f64) -> Self {
        let slope = towards.normalize_or_zero() * rise;
        Self { z0: z - slope.dot(at), slope }
    }

    pub fn at(&self, p: DVec2) -> f64 {
        self.z0 + self.slope.dot(p)
    }

    /// Unit normal facing down into the room.
    pub fn normal(&self) -> DVec3 {
        DVec3::new(self.slope.x, self.slope.y, -1.0).normalize()
    }
}

/// The ceiling: the lowest of its planes at every point.
#[derive(Clone, Debug, PartialEq)]
pub struct Ceiling {
    pub planes: Vec<CeilingPlane>,
}

impl Ceiling {
    pub fn flat(height: f64) -> Self {
        Self { planes: vec![CeilingPlane::flat(height)] }
    }

    pub fn is_flat(&self) -> bool {
        self.planes.len() == 1 && self.planes[0].slope == DVec2::ZERO
    }

    /// Height of the ceiling above plan point `p`.
    pub fn at(&self, p: DVec2) -> f64 {
        self.planes.iter().map(|q| q.at(p)).fold(f64::INFINITY, f64::min)
    }

    /// The plane that is lowest at `p`.
    pub fn plane_at(&self, p: DVec2) -> usize {
        (0..self.planes.len()).min_by(|&a, &b| self.planes[a].at(p).total_cmp(&self.planes[b].at(p))).unwrap_or(0)
    }

    /// Unit normal of the ceiling above `p`, facing down.
    pub fn normal_at(&self, p: DVec2) -> DVec3 {
        self.planes.get(self.plane_at(p)).map_or(-DVec3::Z, CeilingPlane::normal)
    }

    /// The part of the convex polygon `poly` where plane `k` is the ceiling.
    pub fn region(&self, k: usize, poly: &[DVec2]) -> Vec<DVec2> {
        let pk = self.planes[k];
        let mut out = poly.to_vec();
        for (j, pj) in self.planes.iter().enumerate() {
            if j == k || out.len() < 3 {
                continue;
            }
            // Keep where plane k is no higher than plane j; ties go to the lower index.
            let bias = if j < k { 1e-12 } else { -1e-12 };
            let (c, g) = (pk.z0 - pj.z0 + bias, pk.slope - pj.slope);
            out = clip_linear(&out, |p| c + g.dot(p));
        }
        out
    }

    /// Lowest and highest ceiling over the polygon `outline` (any simple polygon).
    pub fn range_over(&self, outline: &[DVec2]) -> (f64, f64) {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for piece in crate::geometry::convex_pieces(outline) {
            for k in 0..self.planes.len() {
                for p in self.region(k, &piece) {
                    let z = self.planes[k].at(p);
                    lo = lo.min(z);
                    hi = hi.max(z);
                }
            }
        }
        if lo > hi { (0.0, 0.0) } else { (lo, hi) }
    }

    /// Distances along the segment a → b (0 to its length) where the ceiling
    /// changes from one plane to another, in order.
    pub fn breaks_along(&self, a: DVec2, b: DVec2) -> Vec<f64> {
        let len = a.distance(b);
        if len < 1e-12 {
            return Vec::new();
        }
        let d = (b - a) / len;
        let mut out = Vec::new();
        for i in 0..self.planes.len() {
            for j in i + 1..self.planes.len() {
                let (pi, pj) = (self.planes[i], self.planes[j]);
                let (c, g) = (pi.at(a) - pj.at(a), (pi.slope - pj.slope).dot(d));
                if g.abs() < 1e-12 {
                    continue;
                }
                let s = -c / g;
                if s > 1e-9 && s < len - 1e-9 && (self.at(a + d * s) - pi.at(a + d * s)).abs() < 1e-9 {
                    out.push(s);
                }
            }
        }
        out.sort_by(f64::total_cmp);
        out.dedup_by(|x, y| (*x - *y).abs() < 1e-9);
        out
    }
}

/// Clip a convex polygon to where the linear function `f` is ≤ 0 (Sutherland–Hodgman).
pub fn clip_linear(poly: &[DVec2], f: impl Fn(DVec2) -> f64) -> Vec<DVec2> {
    let n = poly.len();
    let mut out = Vec::with_capacity(n + 1);
    for k in 0..n {
        let (p, q) = (poly[k], poly[(k + 1) % n]);
        let (fp, fq) = (f(p), f(q));
        if fp <= 0.0 {
            out.push(p);
        }
        if (fp < 0.0 && fq > 0.0) || (fp > 0.0 && fq < 0.0) {
            out.push(p + (q - p) * (fp / (fp - fq)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gable() -> Ceiling {
        // 6 m wide room along y: eaves 2.5 m at y = 0 and y = 6, ridge 4 m at y = 3.
        Ceiling {
            planes: vec![
                CeilingPlane::through(DVec2::new(0.0, 0.0), 2.5, DVec2::Y, 0.5),
                CeilingPlane::through(DVec2::new(0.0, 6.0), 2.5, -DVec2::Y, 0.5),
            ],
        }
    }

    #[test]
    fn a_gable_is_the_lower_of_two_planes() {
        let c = gable();
        assert!((c.at(DVec2::new(1.0, 0.0)) - 2.5).abs() < 1e-12);
        assert!((c.at(DVec2::new(1.0, 3.0)) - 4.0).abs() < 1e-12);
        assert!((c.at(DVec2::new(1.0, 5.0)) - 3.0).abs() < 1e-12);
        assert_eq!((c.plane_at(DVec2::new(0.0, 1.0)), c.plane_at(DVec2::new(0.0, 5.0))), (0, 1));
        let n = c.normal_at(DVec2::new(0.0, 1.0));
        assert!(n.z < 0.0 && n.y > 0.0, "facing down and away from the low side: {n}");
        let room = [DVec2::ZERO, DVec2::new(8.0, 0.0), DVec2::new(8.0, 6.0), DVec2::new(0.0, 6.0)];
        let (lo, hi) = c.range_over(&room);
        assert!((lo - 2.5).abs() < 1e-9 && (hi - 4.0).abs() < 1e-9);
        let r0 = c.region(0, &room);
        let area = crate::geometry::signed_area(&r0);
        assert!((area - 24.0).abs() < 1e-9, "each slope covers half the room: {area}");
        assert_eq!(c.breaks_along(DVec2::new(0.0, 0.0), DVec2::new(0.0, 6.0)), vec![3.0]);
        assert!(c.breaks_along(DVec2::ZERO, DVec2::new(8.0, 0.0)).is_empty());
    }
}
