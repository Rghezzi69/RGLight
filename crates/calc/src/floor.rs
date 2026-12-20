//! Light passing between the rooms of a floor through doors and internal glazing.
//!
//! Each room is solved on its own, with its internal openings as patches (black when
//! open, glass when glazed). Light crosses an opening in two parts:
//!
//! - **Direct light** from the luminaires of the room on the other side lights a point
//!   when the line from the luminaire to the point passes through the opening (times the
//!   opening's transmittance), with shadows from this room's walls and furniture.
//! - **Reflected light**: the light reflected onto the opening on the other side (its
//!   illuminance less the direct light of that room's own luminaires) is passed on as
//!   diffuse light, leaving the opening on this side with exitance τ·E (averaged over it).
//!
//! The rooms are solved in turn until the light passed on settles. No light is lost at an
//! open doorway, so the flux balance of the whole floor holds; reflected light through an
//! opening keeps its amount but not its direction.

use crate::radiosity::{Occluders, Prepared, RadiositySolution, Surface};
use crate::{direct_illuminance_with, LuminaireInstance};
use glam::{DVec2, DVec3};
use rayon::prelude::*;

/// One room of the floor: its prepared scene, its luminaires, and where its coordinates
/// start on the floor (rooms are placed by moving them; they are not turned).
pub struct FloorRoom<'a> {
    pub prepared: &'a Prepared,
    pub luminaires: &'a [LuminaireInstance],
    pub origin: DVec2,
}

/// An opening shared by two rooms: (room, index of the opening in that room's scene)
/// on each side.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Link {
    pub a: (usize, usize),
    pub b: (usize, usize),
    /// Share of the light passed through (1 for an open doorway).
    pub transmittance: f64,
}

/// A luminaire of a neighbouring room, in this room's coordinates, seen only through
/// one opening.
#[derive(Clone, Debug)]
pub struct ThroughLight {
    pub luminaire: LuminaireInstance,
    /// The opening's patches in this room (convex polygons).
    pub opening: Vec<Vec<DVec3>>,
    pub transmittance: f64,
}

impl ThroughLight {
    /// Direct illuminance at a point of this room through the opening.
    pub fn at(&self, point: DVec3, normal: DVec3, occluders: Option<&Occluders>) -> f64 {
        let from = self.luminaire.position;
        let Some(cross) = self.opening.iter().find_map(|poly| crossing(from, point, poly)) else { return 0.0 };
        // Inside the room, from the opening to the point.
        if occluders.is_some_and(|o| o.blocked(cross + (point - cross) * 1e-6, point)) {
            return 0.0;
        }
        self.transmittance * direct_illuminance_with(std::slice::from_ref(&self.luminaire), point, normal, None)
    }
}

/// Where the segment from `a` to `b` crosses a convex planar polygon, if it does.
fn crossing(a: DVec3, b: DVec3, poly: &[DVec3]) -> Option<DVec3> {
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

/// The solutions of every room, with the light passed through the links.
pub struct FloorSolution {
    pub rooms: Vec<RadiositySolution>,
    /// For each room, the neighbours' luminaires that light it directly through openings.
    pub through: Vec<Vec<ThroughLight>>,
    /// Rounds of solving every room.
    pub rounds: usize,
}

impl FloorSolution {
    /// Direct light at a point of room `r` from the luminaires of other rooms.
    pub fn through_at(&self, r: usize, point: DVec3, normal: DVec3) -> f64 {
        let occ = self.rooms[r].occluders();
        self.through[r].iter().map(|t| t.at(point, normal, occ)).sum()
    }
}

/// Illuminance on a grid of room `r`: its own luminaires, the luminaires next door seen
/// through openings, and reflected light (including what came through openings).
/// With `direct_only`, the reflected part is left out.
pub fn compute_grid(
    floor: &FloorSolution,
    r: usize,
    luminaires: &[LuminaireInstance],
    grid: &crate::CalcGrid,
    maintenance_factor: f64,
    direct_only: bool,
) -> crate::GridResult {
    let sol = &floor.rooms[r];
    crate::grid_values(grid, |p| {
        let direct = sol.direct_at(luminaires, p, grid.normal) + floor.through_at(r, p, grid.normal);
        let reflected = if direct_only { 0.0 } else { sol.indirect_at(p, grid.normal) };
        (direct + reflected) * maintenance_factor
    })
}

/// The patches of opening `opening` in a prepared room.
fn opening_patches(prepared: &Prepared, opening: usize) -> Vec<usize> {
    prepared.patches.iter().enumerate().filter(|(_, p)| p.surface == Surface::Opening(opening)).map(|(k, _)| k).collect()
}

/// Solve every room with light passing through `links`. `tolerance` is as in
/// [`Prepared::solve`]; it also bounds the change in the light passed on between rounds.
pub fn solve(rooms: &[FloorRoom], links: &[Link], tolerance: f64) -> FloorSolution {
    let sides: Vec<(Vec<usize>, Vec<usize>)> =
        links.iter().map(|l| (opening_patches(rooms[l.a.0].prepared, l.a.1), opening_patches(rooms[l.b.0].prepared, l.b.1))).collect();
    // Luminaires seen through each opening, moved into the room they light.
    let mut through: Vec<Vec<ThroughLight>> = rooms.iter().map(|_| Vec::new()).collect();
    for (l, (pa, pb)) in links.iter().zip(&sides) {
        for (to, from, patches) in [(l.a.0, l.b.0, pa), (l.b.0, l.a.0, pb)] {
            let shift = (rooms[from].origin - rooms[to].origin).extend(0.0);
            let opening: Vec<Vec<DVec3>> = patches.iter().map(|&k| rooms[to].prepared.patches[k].polygon.clone()).collect();
            for lum in rooms[from].luminaires {
                let mut moved = lum.clone();
                moved.position += shift;
                through[to].push(ThroughLight { luminaire: moved, opening: opening.clone(), transmittance: l.transmittance.clamp(0.0, 1.0) });
            }
        }
    }
    // Direct light on each patch: from the room's own luminaires, and through openings.
    let own: Vec<Vec<f64>> = rooms
        .iter()
        .map(|r| {
            let occ = r.prepared.occluders();
            r.prepared.patches.par_iter().map(|p| direct_illuminance_with(r.luminaires, p.centre + p.normal * 1e-6, p.normal, occ)).collect()
        })
        .collect();
    let direct: Vec<Vec<f64>> = rooms
        .iter()
        .zip(&own)
        .zip(&through)
        .map(|((r, own), th)| {
            let occ = r.prepared.occluders();
            r.prepared
                .patches
                .par_iter()
                .zip(own)
                .map(|(p, &e)| e + th.iter().map(|t| t.at(p.centre + p.normal * 1e-6, p.normal, occ)).sum::<f64>())
                .collect()
        })
        .collect();
    // Each opening patch faces the patch of the other side nearest to it on the floor.
    let partner = |to: usize, k: usize, from: usize, candidates: &[usize]| -> usize {
        let c = rooms[to].prepared.patches[k].centre + (rooms[to].origin - rooms[from].origin).extend(0.0);
        *candidates
            .iter()
            .min_by(|&&i, &&j| {
                let (pi, pj) = (&rooms[from].prepared.patches[i], &rooms[from].prepared.patches[j]);
                pi.centre.distance_squared(c).total_cmp(&pj.centre.distance_squared(c))
            })
            .expect("an opening has patches")
    };
    let pairs: Vec<(Vec<usize>, Vec<usize>)> = links
        .iter()
        .zip(&sides)
        .map(|(l, (pa, pb))| {
            let for_b = if pa.is_empty() { Vec::new() } else { pb.iter().map(|&k| partner(l.b.0, k, l.a.0, pa)).collect() };
            let for_a = if pb.is_empty() { Vec::new() } else { pa.iter().map(|&k| partner(l.a.0, k, l.b.0, pb)).collect() };
            (for_a, for_b)
        })
        .collect();
    let mut emitted: Vec<Vec<f64>> = rooms.iter().map(|r| vec![0.0; r.prepared.patches.len()]).collect();
    let solve_one = |r: usize, emitted: &[f64]| rooms[r].prepared.solve_emitting(direct[r].clone(), emitted, tolerance);
    let mut solutions: Vec<RadiositySolution> = (0..rooms.len()).into_par_iter().map(|r| solve_one(r, &emitted[r])).collect();
    // Only rooms with an opening to another room change after the first round.
    let linked: Vec<usize> = (0..rooms.len()).filter(|&r| links.iter().any(|l| l.a.0 == r || l.b.0 == r)).collect();
    let mut rounds = 1;
    // Each round passes on what the last one received; the light left decays with the
    // rooms' reflectances, so a few dozen rounds is plenty.
    while !links.is_empty() && rounds < 100 {
        // Light reflected onto an opening patch (its illuminance less the direct light of
        // the room's own luminaires, which crosses as direct light), scaled so the flux
        // through each opening is kept when the two sides are cut into different patches.
        let reflected = |room: usize, k: usize| (rooms[room].prepared.irradiance(&solutions[room], k) - own[room][k]).max(0.0);
        let mut next: Vec<Vec<f64>> = rooms.iter().map(|r| vec![0.0; r.prepared.patches.len()]).collect();
        for ((l, (pa, pb)), (for_a, for_b)) in links.iter().zip(&sides).zip(&pairs) {
            let t = l.transmittance.clamp(0.0, 1.0);
            for (to, from, patches, partners) in [(l.b.0, l.a.0, pb, for_b), (l.a.0, l.b.0, pa, for_a)] {
                let source: Vec<usize> = if to == l.b.0 { pa.clone() } else { pb.clone() };
                let flux_in: f64 = source.iter().map(|&k| reflected(from, k) * rooms[from].prepared.patches[k].area).sum();
                let values: Vec<f64> = partners.iter().map(|&j| reflected(from, j)).collect();
                let flux_out: f64 = patches.iter().zip(&values).map(|(&k, v)| v * rooms[to].prepared.patches[k].area).sum();
                let scale = if flux_out > 0.0 { flux_in / flux_out } else { 0.0 };
                for (&k, v) in patches.iter().zip(&values) {
                    next[to][k] += t * v * scale;
                }
            }
        }
        let largest = next.iter().flatten().copied().fold(0.0, f64::max).max(1e-12);
        let change = next.iter().flatten().zip(emitted.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        emitted = next;
        let fresh: Vec<(usize, RadiositySolution)> = linked.par_iter().map(|&r| (r, solve_one(r, &emitted[r]))).collect();
        for (r, s) in fresh {
            solutions[r] = s;
        }
        rounds += 1;
        if change <= tolerance * largest {
            break;
        }
    }
    FloorSolution { rooms: solutions, through, rounds }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_segment_crosses_a_square_only_inside_it() {
        let sq = [DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.0, 0.0), DVec3::new(1.0, 1.0, 0.0), DVec3::new(0.0, 1.0, 0.0)];
        let x = crossing(DVec3::new(0.5, 0.5, 1.0), DVec3::new(0.5, 0.5, -1.0), &sq).unwrap();
        assert!(x.distance(DVec3::new(0.5, 0.5, 0.0)) < 1e-12);
        assert!(crossing(DVec3::new(1.5, 0.5, 1.0), DVec3::new(1.5, 0.5, -1.0), &sq).is_none());
        assert!(crossing(DVec3::new(0.5, 0.5, 1.0), DVec3::new(0.5, 0.5, 0.5), &sq).is_none());
    }
}
