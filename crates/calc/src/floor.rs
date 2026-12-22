//! Light passing between the rooms of a floor through doors and internal glazing.
//!
//! Each room is solved on its own, with its internal openings as patches (black when
//! open, glass when glazed). Light crosses an opening in two parts:
//!
//! - **Direct light** from the luminaires of the room on the other side lights a point
//!   when the line from the luminaire to the point passes through the opening (times the
//!   opening's transmittance), with shadows from this room's walls and furniture.
//! - **Reflected light**: the surfaces of the room on the other side, as they were last
//!   solved, light this room through the opening: each patch and each point gets the light of
//!   the part of each surface it sees through it (times the opening's transmittance), so the
//!   light keeps its direction ([`Beyond`]).
//!
//! The rooms are solved in turn until that light settles. Light that crosses two openings in
//! a row without meeting a surface between them reaches the third room only once reflected.
//!
//! Daylight passes the same way: a point sees the sky through a window of the room next door
//! and the opening between the rooms ([`Borrowed`]), the sun shines through both, and the
//! daylight reflected onto the opening is passed on as diffuse light.

use crate::daylight::{crossing, Borrowed, Daylight};
use crate::radiosity::{Beyond, BeyondPatch, Occluders, Prepared, RadiositySolution, Surface};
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
    let prepared: Vec<&Prepared> = rooms.iter().map(|r| r.prepared).collect();
    let origins: Vec<DVec2> = rooms.iter().map(|r| r.origin).collect();
    let (solutions, rounds) = exchange(&prepared, &origins, links, &sides, &direct, tolerance);
    FloorSolution { rooms: solutions, through, rounds }
}

/// Solve the rooms in turn, each lit by the surfaces of its neighbours seen through the
/// openings between them, until that light settles. `direct`: the direct light on each patch.
/// One way through one opening: the room lit, the room seen, its patches seen (as indices
/// in it), the opening and the surfaces beyond it, and per patch of the room lit, the
/// factor to each patch seen.
#[derive(Clone, Debug)]
struct Way {
    to: usize,
    from: usize,
    sources: Vec<usize>,
    beyond: Beyond,
    factors: Vec<Vec<(usize, f64)>>,
}

impl Way {
    /// The way from room `from` into room `to` through the opening made of `side` (patches of
    /// `to`); None when the opening has no patches.
    fn new(rooms: &[&Prepared], origins: &[DVec2], to: usize, from: usize, side: &[usize], transmittance: f64) -> Option<Way> {
        let portal = outline_of(rooms[to], side)?;
        let shift = (origins[from] - origins[to]).extend(0.0);
        let sources: Vec<usize> =
            rooms[from].patches.iter().enumerate().filter(|(_, p)| !matches!(p.surface, Surface::Opening(_))).map(|(k, _)| k).collect();
        let beyond = Beyond {
            patches: sources
                .iter()
                .map(|&k| {
                    let p = &rooms[from].patches[k];
                    BeyondPatch { polygon: p.polygon.iter().map(|&v| v + shift).collect(), normal: p.normal, exitance: 0.0 }
                })
                .collect(),
            portal,
            occluders: rooms[from].occluders().cloned(),
            shift,
            transmittance: transmittance.clamp(0.0, 1.0),
        };
        let here = rooms[to].occluders();
        let factors: Vec<Vec<(usize, f64)>> = rooms[to]
            .patches
            .par_iter()
            .enumerate()
            .map(|(k, p)| {
                if side.contains(&k) {
                    return Vec::new();
                }
                beyond.factors(p.centre + p.normal * 1e-6, p.normal, here)
            })
            .collect();
        Some(Way { to, from, sources, beyond, factors })
    }

    /// The light (lx) the room lit gets on each patch from the room seen, whose patches leave
    /// `exitance`.
    fn incident(&self, exitance: &[f64]) -> Vec<f64> {
        self.factors.iter().map(|row| self.beyond.transmittance * row.iter().map(|&(j, f)| f * exitance[self.sources[j]]).sum::<f64>()).collect()
    }
}

impl Beyond {
    /// The factor from a point of this room to each patch beyond the opening that it sees
    /// (by index, those above 0); `here`: what blocks lines of sight in this room.
    fn factors(&self, point: DVec3, normal: DVec3, here: Option<&Occluders>) -> Vec<(usize, f64)> {
        self.patches.iter().enumerate().map(|(j, s)| (j, self.factor(point, normal, s, here))).filter(|x| x.1 > 0.0).collect()
    }
}

/// Daylight from a room next door, for the year: its windows and rooflights seen through the
/// opening between the rooms (sky, ground and sun), and its surfaces, as its own windows
/// light them, seen through the opening. Light this room sends back next door is left out.
#[derive(Clone, Debug)]
pub struct NextDoor {
    /// The other room's openings seen through the opening between the rooms.
    pub borrowed: Borrowed,
    /// The other room, prepared.
    pub prepared: std::sync::Arc<Prepared>,
    way: Way,
    /// The other way: this room's surfaces seen from the other room.
    back: Way,
}

impl NextDoor {
    /// Light (lx) on each patch of this room from the other room's surfaces leaving `exitance`.
    pub fn incident(&self, exitance: &[f64]) -> Vec<f64> {
        self.way.incident(exitance)
    }

    /// Light (lx) on each patch of the other room from this room's surfaces leaving `exitance`.
    pub fn incident_back(&self, exitance: &[f64]) -> Vec<f64> {
        self.back.incident(exitance)
    }

    /// At each of `points` of this room, the factor to each surface patch of the other room
    /// seen through the opening (by the other room's patch index), times the opening's
    /// transmittance; `here`: what blocks lines of sight in this room.
    pub fn point_factors(&self, points: &[(DVec3, DVec3)], here: Option<&Occluders>) -> Vec<Vec<(usize, f64)>> {
        let b = &self.way.beyond;
        points
            .par_iter()
            .map(|&(p, n)| b.factors(p, n, here).into_iter().map(|(j, f)| (self.way.sources[j], f * b.transmittance)).collect())
            .collect()
    }
}

/// The rooms next door to room `target`, each once per opening between them through `links`.
/// `daylights`: each room's windows and rooflights. Rooms further away are left out.
pub fn next_doors(prepared: &[std::sync::Arc<Prepared>], daylights: &[Daylight], origins: &[DVec2], links: &[Link], target: usize) -> Vec<NextDoor> {
    let rooms: Vec<&Prepared> = prepared.iter().map(|p| p.as_ref()).collect();
    let mut out = Vec::new();
    for l in links {
        for (to, from) in [(l.a, l.b), (l.b, l.a)] {
            if to.0 != target {
                continue;
            }
            let side = opening_patches(rooms[to.0], to.1);
            let portal_there = opening_patches(rooms[from.0], from.1);
            let (Some(way), Some(back), Some(outline)) = (
                Way::new(&rooms, origins, to.0, from.0, &side, l.transmittance),
                Way::new(&rooms, origins, from.0, to.0, &portal_there, l.transmittance),
                outline_of(rooms[from.0], &portal_there),
            ) else {
                continue;
            };
            let borrowed = Borrowed {
                daylight: daylights[from.0].clone(),
                occluders: rooms[from.0].occluders().cloned(),
                shift: (origins[from.0] - origins[to.0]).extend(0.0),
                portal: vec![outline],
                transmittance: l.transmittance.clamp(0.0, 1.0),
            };
            out.push(NextDoor { borrowed, prepared: prepared[from.0].clone(), way, back });
        }
    }
    out
}

fn exchange(rooms: &[&Prepared], origins: &[DVec2], links: &[Link], sides: &[(Vec<usize>, Vec<usize>)], direct: &[Vec<f64>], tolerance: f64) -> (Vec<RadiositySolution>, usize) {
    let mut ways: Vec<Way> = Vec::new();
    for (l, (pa, pb)) in links.iter().zip(sides) {
        for (to, from, side) in [(l.a.0, l.b.0, pa), (l.b.0, l.a.0, pb)] {
            ways.extend(Way::new(rooms, origins, to, from, side, l.transmittance));
        }
    }
    let solve_one = |r: usize, extra: &[f64]| rooms[r].solve(direct[r].iter().zip(extra).map(|(d, e)| d + e).collect(), tolerance);
    let mut extra: Vec<Vec<f64>> = rooms.iter().map(|r| vec![0.0; r.patches.len()]).collect();
    let mut solutions: Vec<RadiositySolution> = (0..rooms.len()).into_par_iter().map(|r| solve_one(r, &extra[r])).collect();
    // Only rooms with an opening to another room change after the first round.
    let linked: Vec<usize> = (0..rooms.len()).filter(|&r| ways.iter().any(|w| w.to == r)).collect();
    let mut rounds = 1;
    // Each round lights every room by its neighbours' surfaces as the last round left them;
    // the light left decays with the rooms' reflectances, so a few dozen rounds is plenty.
    while !ways.is_empty() && rounds < 100 {
        let mut next: Vec<Vec<f64>> = rooms.iter().map(|r| vec![0.0; r.patches.len()]).collect();
        for w in &ways {
            for (x, e) in next[w.to].iter_mut().zip(w.incident(&solutions[w.from].exitance)) {
                *x += e;
            }
        }
        let largest = next.iter().flatten().chain(direct.iter().flatten()).copied().fold(0.0, f64::max).max(1e-12);
        let change = next.iter().flatten().zip(extra.iter().flatten()).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        extra = next;
        let fresh: Vec<(usize, RadiositySolution)> = linked.par_iter().map(|&r| (r, solve_one(r, &extra[r]))).collect();
        for (r, s) in fresh {
            solutions[r] = s;
        }
        rounds += 1;
        if change <= tolerance * largest {
            break;
        }
    }
    // Points of each room see the surfaces beyond its openings as they ended up.
    for w in ways {
        let mut beyond = w.beyond;
        for (p, &k) in beyond.patches.iter_mut().zip(&w.sources) {
            p.exitance = solutions[w.from].exitance[k];
        }
        solutions[w.to].beyond.push(beyond);
    }
    (solutions, rounds)
}

/// The outline of an opening from its patches: the convex hull of their corners, as one
/// convex polygon in their plane. None without patches.
fn outline_of(room: &Prepared, side: &[usize]) -> Option<Vec<DVec3>> {
    let first = &room.patches[*side.first()?];
    let (o, n) = (first.polygon[0], first.normal);
    let e1 = (first.polygon[1] - o).normalize();
    let e2 = n.cross(e1);
    let mut pts: Vec<DVec2> =
        side.iter().flat_map(|&k| room.patches[k].polygon.iter()).map(|&v| DVec2::new((v - o).dot(e1), (v - o).dot(e2))).collect();
    pts.sort_by(|a, b| a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)));
    pts.dedup_by(|a, b| a.distance(*b) < 1e-9);
    // Andrew's monotone chain.
    let cross = |o: DVec2, a: DVec2, b: DVec2| (a - o).perp_dot(b - o);
    let mut hull: Vec<DVec2> = Vec::new();
    for pass in 0..2 {
        let start = hull.len();
        let iter: Box<dyn Iterator<Item = &DVec2>> = if pass == 0 { Box::new(pts.iter()) } else { Box::new(pts.iter().rev()) };
        for &p in iter {
            while hull.len() >= start + 2 && cross(hull[hull.len() - 2], hull[hull.len() - 1], p) <= 1e-12 {
                hull.pop();
            }
            hull.push(p);
        }
        hull.pop();
    }
    (hull.len() >= 3).then(|| hull.iter().map(|v| o + e1 * v.x + e2 * v.y).collect())
}

/// One room of the floor for daylight: its prepared scene, its openings as sources (as for
/// [`crate::daylight::solve_daylight`] or [`crate::daylight::moment_daylight`]), and where its
/// coordinates start on the floor.
pub struct DaylightRoom<'a> {
    pub prepared: &'a Prepared,
    pub daylight: &'a Daylight,
    pub origin: DVec2,
}

/// The light outdoors: the sky's scale from sky units (1 for daylight factors, the diffuse
/// horizontal illuminance / 100 lx at a moment), and the sun with its direct normal
/// illuminance (lx).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Outdoor {
    pub sky: f64,
    pub sun: Option<(DVec3, f64)>,
}

/// The daylight of every room of a floor.
pub struct FloorDaylight {
    /// Inter-reflected solution of each room, in the units of [`Outdoor`].
    pub rooms: Vec<RadiositySolution>,
    /// For each room, the daylight seen through its openings into other rooms.
    pub borrowed: Vec<Vec<Borrowed>>,
    pub rounds: usize,
}

/// For each room, the windows and rooflights of the rooms next door that it sees through the
/// openings between them.
pub fn borrowed_daylight(rooms: &[DaylightRoom], links: &[Link]) -> Vec<Vec<Borrowed>> {
    let sides: Vec<(Vec<usize>, Vec<usize>)> =
        links.iter().map(|l| (opening_patches(rooms[l.a.0].prepared, l.a.1), opening_patches(rooms[l.b.0].prepared, l.b.1))).collect();
    let mut borrowed: Vec<Vec<Borrowed>> = rooms.iter().map(|_| Vec::new()).collect();
    for (l, (pa, pb)) in links.iter().zip(&sides) {
        for (to, from, portal) in [(l.b.0, l.a.0, pa), (l.a.0, l.b.0, pb)] {
            let r = &rooms[from];
            let Some(outline) = outline_of(r.prepared, portal).filter(|_| r.daylight.has_openings()) else { continue };
            borrowed[to].push(Borrowed {
                daylight: r.daylight.clone(),
                occluders: r.prepared.occluders().cloned(),
                shift: (r.origin - rooms[to].origin).extend(0.0),
                portal: vec![outline],
                transmittance: l.transmittance.clamp(0.0, 1.0),
            });
        }
    }
    borrowed
}

/// Solve the daylight of every room with light passing through `links`.
pub fn solve_daylight(rooms: &[DaylightRoom], links: &[Link], outdoor: Outdoor, tolerance: f64) -> FloorDaylight {
    let sides: Vec<(Vec<usize>, Vec<usize>)> =
        links.iter().map(|l| (opening_patches(rooms[l.a.0].prepared, l.a.1), opening_patches(rooms[l.b.0].prepared, l.b.1))).collect();
    let borrowed = borrowed_daylight(rooms, links);
    // Openings into other rooms take light; windows and rooflights are the sources.
    let inner: Vec<Vec<usize>> = (0..rooms.len())
        .map(|r| links.iter().flat_map(|l| [l.a, l.b]).filter(|s| s.0 == r).map(|s| s.1).collect())
        .collect();
    let direct: Vec<Vec<f64>> = rooms
        .iter()
        .enumerate()
        .map(|(r, room)| {
            let occ = room.prepared.occluders();
            let d = room.daylight;
            room.prepared
                .patches
                .par_iter()
                .map(|p| {
                    if matches!(p.surface, Surface::Opening(i) if !inner[r].contains(&i)) {
                        return 0.0;
                    }
                    let q = p.centre + p.normal * 1e-6;
                    let sun = |f: &dyn Fn(DVec3, f64) -> f64| outdoor.sun.map_or(0.0, |(s, e)| f(s, e));
                    let own = outdoor.sky * d.direct_at(q, p.normal, occ) + sun(&|s, e| e * d.sun_on_patch(p, s, occ));
                    let through: f64 = borrowed[r]
                        .iter()
                        .map(|b| outdoor.sky * b.sky_at(q, p.normal, occ) + sun(&|s, e| e * b.sun_on_patch(p, s, occ)))
                        .sum();
                    own + through
                })
                .collect()
        })
        .collect();
    let prepared: Vec<&Prepared> = rooms.iter().map(|r| r.prepared).collect();
    let origins: Vec<DVec2> = rooms.iter().map(|r| r.origin).collect();
    let (solutions, rounds) = exchange(&prepared, &origins, links, &sides, &direct, tolerance);
    FloorDaylight { rooms: solutions, borrowed, rounds }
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
