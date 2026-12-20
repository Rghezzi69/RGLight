//! Snapping and alignment aids for placing luminaires on the plan, and the
//! "Arrange" tools for individually placed luminaires.
//!
//! Snapping works per axis: a coordinate first lines up with a nearby object
//! (another luminaire, a room corner, the room centre, a desk or task-area
//! centre) and otherwise rounds to the snap step.

use crate::groups::Point;
use glam::DVec2;

/// How positions snap while placing or dragging (a view setting, not saved).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapSettings {
    /// Round to `step` when nothing to align with is near.
    pub grid: bool,
    /// Step in metres.
    pub step: f64,
    /// Line up with other luminaires and room features.
    pub align: bool,
    /// Show distances to the walls while placing or dragging.
    pub distances: bool,
}

impl Default for SnapSettings {
    fn default() -> Self {
        Self { grid: true, step: 0.05, align: true, distances: true }
    }
}

pub const STEPS: [(f64, &str); 6] =
    [(0.01, "1 cm"), (0.05, "5 cm"), (0.1, "10 cm"), (0.25, "25 cm"), (0.5, "50 cm"), (1.0, "1 m")];

/// A line the snapped point was aligned with: it shares `point`'s x (vertical
/// guide) or y (horizontal guide).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Guide {
    pub vertical: bool,
    /// The object aligned with.
    pub target: DVec2,
}

/// Snap `raw` per axis. `targets` are the points to align with, `tol` the
/// capture distance in metres (a few pixels at the current zoom).
pub fn snap(raw: DVec2, targets: &[DVec2], tol: f64, s: &SnapSettings) -> (DVec2, Vec<Guide>) {
    let mut out = raw;
    let mut guides = Vec::new();
    for vertical in [true, false] {
        let coord = |p: DVec2| if vertical { p.x } else { p.y };
        let other = |p: DVec2| if vertical { p.y } else { p.x };
        let best = if s.align {
            targets
                .iter()
                .filter(|t| (coord(**t) - coord(raw)).abs() <= tol)
                // Closest in this axis; among equals, the nearest along the guide.
                .min_by(|a, b| {
                    let ka = ((coord(**a) - coord(raw)).abs(), (other(**a) - other(raw)).abs());
                    let kb = ((coord(**b) - coord(raw)).abs(), (other(**b) - other(raw)).abs());
                    ka.partial_cmp(&kb).unwrap_or(std::cmp::Ordering::Equal)
                })
                .copied()
        } else {
            None
        };
        let v = match best {
            Some(t) => {
                guides.push(Guide { vertical, target: t });
                coord(t)
            }
            None if s.grid && s.step > 0.0 => (coord(raw) / s.step).round() * s.step,
            None => coord(raw),
        };
        if vertical {
            out.x = v;
        } else {
            out.y = v;
        }
    }
    (out, guides)
}

/// Where rays from `p` along −x, +x, −y and +y first meet the room outline.
pub fn wall_hits(p: DVec2, outline: &[DVec2]) -> [Option<DVec2>; 4] {
    let dirs = [DVec2::NEG_X, DVec2::X, DVec2::NEG_Y, DVec2::Y];
    dirs.map(|d| {
        let n = outline.len();
        (0..n)
            .filter_map(|k| {
                let (a, b) = (outline[k], outline[(k + 1) % n]);
                let e = b - a;
                let denom = d.perp_dot(e);
                if denom.abs() < 1e-12 {
                    return None;
                }
                let t = (a - p).perp_dot(e) / denom; // along the ray
                let u = (a - p).perp_dot(d) / denom; // along the edge
                (t > 1e-9 && (-1e-9..=1.0 + 1e-9).contains(&u)).then_some(t)
            })
            .min_by(f64::total_cmp)
            .map(|t| p + d * t)
    })
}

/// Arrange tools for a list of points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arrange {
    /// Same y for all (the average): one row.
    Row,
    /// Same x for all: one column.
    Column,
    /// Keep the two outermost along x and space the rest evenly between them.
    DistributeX,
    DistributeY,
    /// Move all together so their bounding box is centred in the room's.
    Centre,
}

pub fn arrange(points: &mut [Point], how: Arrange, room: (DVec2, DVec2)) {
    if points.is_empty() {
        return;
    }
    let n = points.len() as f64;
    match how {
        Arrange::Row => {
            let y = points.iter().map(|p| p[1]).sum::<f64>() / n;
            points.iter_mut().for_each(|p| p[1] = y);
        }
        Arrange::Column => {
            let x = points.iter().map(|p| p[0]).sum::<f64>() / n;
            points.iter_mut().for_each(|p| p[0] = x);
        }
        Arrange::DistributeX | Arrange::DistributeY => {
            let axis = usize::from(how == Arrange::DistributeY);
            if points.len() < 3 {
                return;
            }
            let mut order: Vec<usize> = (0..points.len()).collect();
            order.sort_by(|&a, &b| points[a][axis].total_cmp(&points[b][axis]));
            let (lo, hi) = (points[order[0]][axis], points[order[order.len() - 1]][axis]);
            let gap = (hi - lo) / (order.len() - 1) as f64;
            for (rank, &i) in order.iter().enumerate() {
                points[i][axis] = lo + gap * rank as f64;
            }
        }
        Arrange::Centre => {
            let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
            for p in points.iter() {
                lo = lo.min(DVec2::new(p[0], p[1]));
                hi = hi.max(DVec2::new(p[0], p[1]));
            }
            let shift = (room.0 + room.1) / 2.0 - (lo + hi) / 2.0;
            points.iter_mut().for_each(|p| {
                p[0] += shift.x;
                p[1] += shift.y;
            });
        }
    }
}

/// Turn points anticlockwise by `degrees` about the centre of their bounding
/// box; each luminaire turns with the layout.
pub fn rotate_points(points: &mut [Point], degrees: f64) {
    if points.is_empty() {
        return;
    }
    let (mut lo, mut hi) = (DVec2::INFINITY, DVec2::NEG_INFINITY);
    for p in points.iter() {
        lo = lo.min(DVec2::new(p[0], p[1]));
        hi = hi.max(DVec2::new(p[0], p[1]));
    }
    let c = (lo + hi) / 2.0;
    let r = DVec2::from_angle(degrees.to_radians());
    for p in points.iter_mut() {
        let q = c + r.rotate(DVec2::new(p[0], p[1]) - c);
        // Clean up rounding so 90° turns of tidy positions stay tidy.
        *p = [(q.x * 1e9).round() / 1e9, (q.y * 1e9).round() / 1e9, normalise_deg(p[2] + degrees)];
    }
}

/// An angle in (−180°, 180°].
pub fn normalise_deg(a: f64) -> f64 {
    let r = a.rem_euclid(360.0);
    if r > 180.0 { r - 360.0 } else { r }
}

/// `copies` further copies of `points`, each shifted by `offset` from the last.
pub fn copies_with_offset(points: &[Point], copies: usize, offset: DVec2) -> Vec<Point> {
    (1..=copies)
        .flat_map(|k| {
            let d = offset * k as f64;
            points.iter().map(move |p| [p[0] + d.x, p[1] + d.y, p[2]])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s() -> SnapSettings {
        SnapSettings::default()
    }

    #[test]
    fn rounds_to_the_step_when_nothing_is_near() {
        let (p, g) = snap(DVec2::new(1.234, 2.071), &[], 0.1, &s());
        assert!((p - DVec2::new(1.25, 2.05)).length() < 1e-9);
        assert!(g.is_empty());
        let coarse = SnapSettings { step: 0.5, ..s() };
        let (p, _) = snap(DVec2::new(1.234, 2.071), &[], 0.1, &coarse);
        assert!((p - DVec2::new(1.0, 2.0)).length() < 1e-9);
    }

    #[test]
    fn lines_up_with_a_nearby_luminaire_per_axis() {
        // A luminaire at (2.03, 5): x is within reach, y is not.
        let (p, g) = snap(DVec2::new(2.07, 1.234), &[DVec2::new(2.03, 5.0)], 0.1, &s());
        assert!((p.x - 2.03).abs() < 1e-9, "x aligned, off the grid");
        assert!((p.y - 1.25).abs() < 1e-9, "y still on the grid");
        assert_eq!(g, vec![Guide { vertical: true, target: DVec2::new(2.03, 5.0) }]);
    }

    #[test]
    fn nearest_target_wins_and_snapping_can_be_off() {
        let t = [DVec2::new(1.0, 9.0), DVec2::new(1.08, 9.0)];
        let (p, _) = snap(DVec2::new(1.06, 0.0), &t, 0.1, &s());
        assert!((p.x - 1.08).abs() < 1e-9);
        let off = SnapSettings { grid: false, align: false, ..s() };
        let (p, g) = snap(DVec2::new(1.06, 0.333), &t, 0.1, &off);
        assert_eq!((p, g.len()), (DVec2::new(1.06, 0.333), 0));
    }

    #[test]
    fn wall_hits_in_an_l_shaped_room() {
        let l = [(0.0, 0.0), (8.0, 0.0), (8.0, 3.0), (4.0, 3.0), (4.0, 6.0), (0.0, 6.0)].map(|(x, y)| DVec2::new(x, y));
        let h = wall_hits(DVec2::new(2.0, 4.0), &l);
        assert_eq!(h[0], Some(DVec2::new(0.0, 4.0)));
        assert_eq!(h[1], Some(DVec2::new(4.0, 4.0)), "the inner corner wall, not the far one");
        assert_eq!(h[2], Some(DVec2::new(2.0, 0.0)));
        assert_eq!(h[3], Some(DVec2::new(2.0, 6.0)));
    }

    #[test]
    fn arrange_row_distribute_and_centre() {
        let room = (DVec2::ZERO, DVec2::new(10.0, 6.0));
        let mut p = [[1.0, 1.2, 0.0], [7.0, 1.4, 0.0], [2.0, 1.6, 0.0]];
        arrange(&mut p, Arrange::Row, room);
        assert!(p.iter().all(|q| (q[1] - 1.4).abs() < 1e-9));
        arrange(&mut p, Arrange::DistributeX, room);
        let mut xs: Vec<f64> = p.iter().map(|q| q[0]).collect();
        xs.sort_by(f64::total_cmp);
        assert_eq!(xs, vec![1.0, 4.0, 7.0]);
        arrange(&mut p, Arrange::Centre, room);
        let (lo, hi) = (p.iter().map(|q| q[0]).fold(f64::MAX, f64::min), p.iter().map(|q| q[0]).fold(f64::MIN, f64::max));
        assert!(((lo + hi) / 2.0 - 5.0).abs() < 1e-9);
        assert!((p[0][1] - 3.0).abs() < 1e-9);
    }

    #[test]
    fn rotating_a_row_by_90_degrees_makes_a_column() {
        let mut p = [[1.0, 2.0, 0.0], [3.0, 2.0, 0.0], [5.0, 2.0, 135.0]];
        rotate_points(&mut p, 90.0);
        // Each luminaire turns with the layout (135° + 90° wraps to −135°).
        assert_eq!(p, [[3.0, 0.0, 90.0], [3.0, 2.0, 90.0], [3.0, 4.0, -135.0]]);
    }

    #[test]
    fn copies_step_by_the_offset() {
        let c = copies_with_offset(&[[1.0, 1.0, 0.0], [2.0, 1.0, 30.0]], 2, DVec2::new(0.0, 1.5));
        assert_eq!(c, vec![[1.0, 2.5, 0.0], [2.0, 2.5, 30.0], [1.0, 4.0, 0.0], [2.0, 4.0, 30.0]]);
    }
}
