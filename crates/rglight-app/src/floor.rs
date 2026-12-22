//! The rooms of a floor: the rooms taken from one CAD floor plan, where each sits, the doors
//! and internal glazing between them, and the scene and luminaires of each room.
//!
//! A door belongs to the room it was added to. The room on the other side of the wall gets
//! a matching opening in its calculation without it being entered twice: the wall facing
//! the door's wall, within a wall's thickness, is found from the plan.

use crate::app::{LibraryEntry, RGLightApp, Room};
use crate::groups::{Arrangement, LuminaireGroup};
use crate::room::FurnitureItem;
use calc::daylight::{Opening, Placement};
use calc::floor::Link;
use calc::radiosity::{Prepared, RadiositySolution, Reflectances, Scene};
use calc::LuminaireInstance;
use glam::{DVec2, DVec3};
use std::sync::Arc;

/// Thickest wall between two rooms whose faces are taken as the two sides of one wall (m).
pub const MAX_WALL_THICKNESS: f64 = 0.6;

/// The luminaires of a room, with the group (and point, if placed individually) of each,
/// and how many were lowered to the ceiling.
pub struct RoomLuminaires {
    pub luminaires: Vec<LuminaireInstance>,
    pub sources: Vec<(usize, Option<usize>)>,
    pub lowered: usize,
}

/// The luminaires of the enabled groups, never above the ceiling.
pub fn luminaires(room: &Room, groups: &[LuminaireGroup], outline: &[DVec2], library: &[Arc<LibraryEntry>]) -> RoomLuminaires {
    let ceiling = crate::room::ceiling(room, outline);
    let outdoor = room.outdoor;
    let mut out = RoomLuminaires { luminaires: Vec::new(), sources: Vec::new(), lowered: 0 };
    for (gi, g) in groups.iter().enumerate() {
        let Some(entry) = g.luminaire.and_then(|i| library.get(i)) else { continue };
        if !g.enabled {
            continue;
        }
        for (pi, p) in g.positions(outline).into_iter().enumerate() {
            // Outdoors there is no ceiling: luminaires stand on poles of the mounting height.
            let on_ceiling = g.on_ceiling && !outdoor;
            let top = if outdoor { f64::INFINITY } else { ceiling.at(p) };
            let z = if on_ceiling { top } else { g.mounting_height.min(top) };
            if !on_ceiling && g.mounting_height > top + 1e-6 {
                out.lowered += 1;
            }
            let (rotation_deg, tilt_deg) =
                if g.aim { calc::site::aim(p.extend(z), DVec3::from(g.aim_point)) } else { (g.rotation_of(pi), g.tilt_deg) };
            out.luminaires.push(LuminaireInstance {
                rotation_deg,
                tilt_deg,
                // Non-maintained emergency luminaires are dark in normal use.
                dimming: if g.emergency == crate::emergency::EmergencyMode::NonMaintained { 0.0 } else { g.dimming },
                // On the ceiling: square to it, so a slope tilts the luminaire with it.
                mount: if on_ceiling && !g.aim { glam::DQuat::from_rotation_arc(DVec3::NEG_Z, ceiling.normal_at(p)) } else { glam::DQuat::IDENTITY },
                ..LuminaireInstance::new(entry.photometry.clone(), p.extend(z))
            });
            out.sources.push((gi, (g.arrangement == Arrangement::Individual).then_some(pi)));
        }
    }
    out
}

/// Reflectances used in the calculation (none when reflected light is off).
pub fn reflectances(room: &Room) -> Reflectances {
    if room.interreflections {
        Reflectances { ceiling: room.ceiling_reflectance, walls: room.wall_reflectance, floor: room.floor_reflectance }
    } else {
        Reflectances { ceiling: 0.0, walls: 0.0, floor: 0.0 }
    }
}

/// The room's scene for the calculation: surfaces, ceiling, furniture and its own openings
/// (not the outside obstructions, which matter only to daylight).
pub fn scene(room: &Room, outline: &[DVec2], coarse: bool) -> Scene {
    let mut scene = Scene::new(outline.to_vec(), room.height, reflectances(room));
    scene.ceiling = room.slope.planes(room.height, outline);
    if coarse {
        scene.max_patches = 500;
    }
    scene.furniture = room
        .furniture
        .iter()
        .map(FurnitureItem::to_calc)
        .map(|mut f| {
            if !room.interreflections {
                f.reflectance = 0.0;
            }
            f
        })
        .collect();
    scene.openings = room.openings.iter().map(crate::openings::OpeningItem::to_calc).collect();
    scene
}

/// Where the room's coordinates start on its floor plan; None without a plan.
pub fn origin(room: &Room) -> Option<DVec2> {
    room.underlay.as_ref().map(|u| DVec2::new(-u.offset[0], -u.offset[1]))
}

/// Whether two rooms were taken from the same floor plan (and so can be placed together).
pub fn same_plan(a: &Room, b: &Room) -> bool {
    match (&a.underlay, &b.underlay) {
        (Some(u), Some(v)) => u.data == v.data && u.unit == v.unit,
        _ => false,
    }
}

/// A room of the floor, as the door matching sees it.
pub struct Member<'a> {
    pub room: &'a Room,
    /// Anticlockwise outline in the room's own coordinates.
    pub outline: &'a [DVec2],
    pub origin: DVec2,
}

/// The doors of a floor: openings each room gets from its neighbours' doors, and the links.
#[derive(Default, Debug)]
pub struct Doors {
    /// Per room, openings to add after its own (in the order of their links).
    pub extra: Vec<Vec<Opening>>,
    /// Links between (room, opening index in the room's scene) on each side.
    pub links: Vec<Link>,
    /// Doors with no room on the other side of their wall: (room, opening index).
    pub unmatched: Vec<(usize, usize)>,
}

/// Match each door to the wall of another room facing it, and pair or add the openings.
pub fn doors(members: &[Member]) -> Doors {
    let mut out = Doors { extra: members.iter().map(|_| Vec::new()).collect(), ..Default::default() };
    // Doors already paired with one entered on the other side.
    let mut paired: Vec<(usize, usize)> = Vec::new();
    for (i, m) in members.iter().enumerate() {
        let n = m.outline.len();
        for (oi, o) in m.room.openings.iter().enumerate() {
            if o.lets_daylight_in() || paired.contains(&(i, oi)) || o.wall >= n {
                continue;
            }
            let calc_o = o.to_calc();
            let Placement::Wall { start, end, bottom, top, .. } = calc_o.placement else { continue };
            let (a, b) = (m.outline[o.wall] + m.origin, m.outline[(o.wall + 1) % n] + m.origin);
            let len = a.distance(b);
            if len < 1e-6 {
                continue;
            }
            let d = (b - a) / len;
            let outward = DVec2::new(d.y, -d.x);
            let (s0, s1) = (start.min(end).clamp(0.0, len), start.max(end).clamp(0.0, len));
            let (p0, p1) = (a + d * s0, a + d * s1);
            // The facing wall: opposite direction, just outside this wall, overlapping the door.
            let mut best: Option<(f64, usize, usize, f64, f64)> = None;
            for (j, other) in members.iter().enumerate().filter(|(j, _)| *j != i) {
                let k = other.outline.len();
                for w in 0..k {
                    let (c, e) = (other.outline[w] + other.origin, other.outline[(w + 1) % k] + other.origin);
                    let wl = c.distance(e);
                    if wl < 1e-6 {
                        continue;
                    }
                    let dir = (e - c) / wl;
                    let gap = (c - a).dot(outward);
                    if d.dot(dir) > -0.999 || !(-0.01..=MAX_WALL_THICKNESS).contains(&gap) {
                        continue;
                    }
                    let (t0, t1) = ((p0 - c).dot(dir), (p1 - c).dot(dir));
                    let (lo, hi) = (t0.min(t1).clamp(0.0, wl), t0.max(t1).clamp(0.0, wl));
                    if hi - lo < 0.05 {
                        continue;
                    }
                    if best.is_none_or(|b| gap < b.0) {
                        best = Some((gap, j, w, lo, hi));
                    }
                }
            }
            let Some((_, j, w, lo, hi)) = best else {
                out.unmatched.push((i, oi));
                continue;
            };
            let link = |b: (usize, usize)| Link { a: (i, oi), b, transmittance: calc_o.transmittance };
            // A door entered in the other room too, on that wall and overlapping: pair them.
            let other = &members[j].room;
            let twin = other.openings.iter().enumerate().find(|(k, q)| {
                !q.lets_daylight_in() && q.wall == w && !paired.contains(&(j, *k)) && q.offset < hi - 1e-3 && q.offset + q.width > lo + 1e-3
            });
            if let Some((k, _)) = twin {
                paired.push((j, k));
                out.links.push(link((j, k)));
                continue;
            }
            let index = other.openings.len() + out.extra[j].len();
            out.extra[j].push(Opening {
                placement: Placement::Wall { wall: w, start: lo, end: hi, bottom, top },
                transmittance: calc_o.transmittance,
                glazed: calc_o.glazed,
                depth: 0.0,
                internal: true,
                shading: Default::default(),
            });
            out.links.push(link((j, index)));
        }
    }
    out
}

/// A room of the floor, copied out of the project for the calculation.
pub struct Entry {
    /// Index in the project's rooms.
    pub index: usize,
    pub name: String,
    pub room: Room,
    pub groups: Vec<LuminaireGroup>,
    pub outline: Vec<DVec2>,
    pub origin: DVec2,
}

/// The floor around the room on screen: the rooms from its plan and the doors between them.
pub struct FloorPlan {
    pub entries: Vec<Entry>,
    /// Position of the room on screen in `entries`.
    pub active: usize,
    pub doors: Doors,
}

impl FloorPlan {
    /// Whether light passes between the room on screen and another room.
    pub fn active_linked(&self) -> bool {
        self.doors.links.iter().any(|l| l.a.0 == self.active || l.b.0 == self.active)
    }
}

/// The floor of the room on screen (given as `room` with its `outline`, as it may differ from
/// what is stored while the sun is played), or None when no other room shares its plan.
pub fn plan(app: &RGLightApp, room: &Room, outline: &[DVec2]) -> Option<FloorPlan> {
    let origin = origin(room)?;
    let mut entries = Vec::new();
    let mut active = 0;
    for (k, e) in app.rooms.iter().enumerate() {
        if k == app.active_room {
            active = entries.len();
            entries.push(Entry { index: k, name: e.name.clone(), room: room.clone(), groups: app.groups.clone(), outline: outline.to_vec(), origin });
        } else if same_plan(room, &e.room)
            && let (Ok(o), Some(at)) = (crate::room::outline(&e.room), self::origin(&e.room))
        {
            entries.push(Entry { index: k, name: e.name.clone(), room: e.room.clone(), groups: e.groups.clone(), outline: o, origin: at });
        }
    }
    if entries.len() < 2 {
        return None;
    }
    let members: Vec<Member> = entries.iter().map(|e| Member { room: &e.room, outline: &e.outline, origin: e.origin }).collect();
    let doors = doors(&members);
    Some(FloorPlan { entries, active, doors })
}

/// Another room of the floor as the 3D view shows it, in the coordinates of the room on screen.
pub struct OtherRoom {
    pub name: String,
    /// Add to the room's own coordinates to get those of the room on screen.
    pub shift: DVec2,
    pub solution: RadiositySolution,
    pub luminaires: Vec<LuminaireInstance>,
    pub ceiling: calc::ceiling::Ceiling,
    pub maintenance_factor: f64,
    pub reflectances: Reflectances,
    /// Outline in the room's own coordinates.
    pub outline: Vec<DVec2>,
    /// For each opening of the room's scene: whether it leads into another room.
    pub doors: Vec<bool>,
}

impl OtherRoom {
    /// Reflectance to show a patch with (the room's values, even when reflected light is off).
    pub fn display_reflectance(&self, p: &calc::radiosity::Patch) -> f64 {
        use calc::radiosity::Surface;
        match p.surface {
            Surface::Floor => self.reflectances.floor,
            Surface::Ceiling => self.reflectances.ceiling,
            Surface::Wall(_) => self.reflectances.walls,
            Surface::Furniture(_) | Surface::Opening(_) => p.reflectance,
        }
    }

    /// Name of a surface, for the 3D read-out.
    pub fn surface_name(&self, s: calc::radiosity::Surface) -> String {
        use calc::radiosity::Surface;
        let what = match s {
            Surface::Floor => "floor".to_string(),
            Surface::Ceiling => "ceiling".to_string(),
            Surface::Wall(k) => format!("wall {}", k + 1),
            Surface::Furniture(_) => "furniture".to_string(),
            Surface::Opening(_) => "opening".to_string(),
        };
        format!("{} · {what}", self.name)
    }
}

/// The light of the whole floor, for the room on screen and the others.
pub struct FloorResult {
    pub solution: calc::floor::FloorSolution,
    pub active: usize,
    pub others: Vec<OtherRoom>,
}

/// The rooms of a floor ready for the calculation: the scene of each (with the openings its
/// neighbours' doors add, without the outside obstructions) and its prepared patches.
pub struct FloorRooms {
    pub scenes: Vec<Scene>,
    pub prepared: Vec<Arc<Prepared>>,
}

/// Prepare every room of the floor. The room on screen comes as `active` (its scene and
/// prepared patches); the others are prepared here, reusing `cache` (by room index) when their
/// scene has not changed.
pub fn prepare_rooms(plan: &FloorPlan, active: (&Scene, &Arc<Prepared>), cache: &mut std::collections::HashMap<usize, (Scene, Arc<Prepared>)>) -> FloorRooms {
    let mut out = FloorRooms { scenes: Vec::new(), prepared: Vec::new() };
    for (k, e) in plan.entries.iter().enumerate() {
        if k == plan.active {
            out.scenes.push(active.0.clone());
            out.prepared.push(active.1.clone());
            continue;
        }
        let mut scene = scene(&e.room, &e.outline, false);
        scene.openings.extend(plan.doors.extra[k].iter().cloned());
        let p = match cache.get(&e.index) {
            Some((s, p)) if *s == scene => p.clone(),
            _ => {
                let p = Arc::new(calc::radiosity::prepare(&scene));
                cache.insert(e.index, (scene.clone(), p.clone()));
                p
            }
        };
        out.scenes.push(scene);
        out.prepared.push(p);
    }
    out
}

/// Whether daylight reaches the room on screen through doors from a room with windows or
/// rooflights.
pub fn daylight_reaches(plan: &FloorPlan) -> bool {
    let mut seen = vec![false; plan.entries.len()];
    seen[plan.active] = true;
    let mut stack = vec![plan.active];
    while let Some(r) = stack.pop() {
        for l in &plan.doors.links {
            for (x, y) in [(l.a.0, l.b.0), (l.b.0, l.a.0)] {
                if x == r && !seen[y] {
                    seen[y] = true;
                    stack.push(y);
                }
            }
        }
    }
    plan.entries.iter().enumerate().any(|(k, e)| k != plan.active && seen[k] && e.room.daylight_openings())
}

/// What decides the daylight of a floor, to know when it must be calculated again: each
/// room's scene with its outside obstructions, where it sits and its workplane grid, and the
/// links between the rooms.
pub type FloorKey = (Vec<(Scene, DVec2, [f64; 3])>, Vec<Link>);

/// The scene of room `k` of the floor for daylight: with its outside obstructions.
fn daylight_scene(plan: &FloorPlan, rooms: &FloorRooms, k: usize) -> Scene {
    let mut s = rooms.scenes[k].clone();
    s.obstructions = plan.entries[k].room.obstructions.iter().map(crate::obstructions::ObstructionItem::to_calc).collect();
    s
}

/// The inputs the daylight of the floor depends on, besides the sky and the sun.
pub fn daylight_key(plan: &FloorPlan, rooms: &FloorRooms) -> FloorKey {
    let per_room = plan
        .entries
        .iter()
        .enumerate()
        .map(|(k, e)| {
            let (_, margin, spacing) = crate::app::workplane_grid(&e.room, &e.outline);
            (daylight_scene(plan, rooms, k), e.origin, [e.room.workplane, margin, spacing])
        })
        .collect();
    (per_room, plan.doors.links.clone())
}

/// What the year of the room on screen needs of the floor: every room prepared, its scene
/// for daylight, where it sits, and the doors between them.
pub struct YearFloor {
    pub prepared: Vec<Arc<Prepared>>,
    pub scenes: Vec<Scene>,
    pub origins: Vec<DVec2>,
    pub links: Vec<Link>,
    pub active: usize,
}

impl YearFloor {
    pub fn new(plan: &FloorPlan, rooms: &FloorRooms) -> Self {
        Self {
            prepared: rooms.prepared.clone(),
            scenes: (0..plan.entries.len()).map(|k| daylight_scene(plan, rooms, k)).collect(),
            origins: plan.entries.iter().map(|e| e.origin).collect(),
            links: plan.doors.links.clone(),
            active: plan.active,
        }
    }

    /// The rooms next door to the room on screen, for the year.
    pub fn next_doors(&self) -> Vec<calc::floor::NextDoor> {
        let uniform = calc::daylight::DaylightSettings { sky: calc::daylight::Sky::Uniform, ground_reflectance: 0.0 };
        let daylights: Vec<calc::daylight::Daylight> = self.scenes.iter().map(|s| calc::daylight::Daylight::new(s, uniform)).collect();
        calc::floor::next_doors(&self.prepared, &daylights, &self.origins, &self.links, self.active)
    }
}

/// The windows and rooflights of the rooms next door that the room on screen sees through
/// doors and internal glazing, for the sun.
pub fn borrowed_sun(plan: &FloorPlan, rooms: &FloorRooms) -> Vec<calc::daylight::Borrowed> {
    let daylights: Vec<calc::daylight::Daylight> = (0..plan.entries.len()).map(|k| calc::daylight::Daylight::new(&daylight_scene(plan, rooms, k), Default::default())).collect();
    let list: Vec<calc::floor::DaylightRoom> = plan
        .entries
        .iter()
        .enumerate()
        .map(|(k, e)| calc::floor::DaylightRoom { prepared: &rooms.prepared[k], daylight: &daylights[k], origin: e.origin })
        .collect();
    calc::floor::borrowed_daylight(&list, &plan.doors.links).swap_remove(plan.active)
}

/// Daylight factors on the whole floor, with each room's openings as sources.
pub fn daylight_factor(plan: &FloorPlan, rooms: &FloorRooms, settings: calc::daylight::DaylightSettings) -> (calc::floor::FloorDaylight, Vec<calc::daylight::Daylight>) {
    let daylights: Vec<calc::daylight::Daylight> = (0..plan.entries.len()).map(|k| calc::daylight::Daylight::new(&daylight_scene(plan, rooms, k), settings)).collect();
    let sol = solve_floor_daylight(plan, rooms, &daylights, calc::floor::Outdoor { sky: 1.0, sun: None });
    (sol, daylights)
}

/// Daylight on the whole floor at one moment. The blinds of the room on screen are those in
/// `active_closed`; the other rooms' follow `blinds` (by the LM-83 rule on their own
/// workplane when automatic). Also gives each room's openings as sources and the blinds closed.
pub fn moment(
    plan: &FloorPlan,
    rooms: &FloorRooms,
    moment: calc::daylight::Moment,
    blinds: crate::sunlight::BlindMode,
    active_closed: &[usize],
) -> (calc::floor::FloorDaylight, Vec<calc::daylight::Daylight>) {
    use crate::sunlight::BlindMode;
    let daylights: Vec<calc::daylight::Daylight> = (0..plan.entries.len())
        .map(|k| {
            let scene = daylight_scene(plan, rooms, k);
            let closed = if k == plan.active {
                active_closed.to_vec()
            } else {
                match blinds {
                    BlindMode::Open => Vec::new(),
                    BlindMode::Closed => calc::daylight::Daylight::new(&scene, Default::default()).with_blinds(),
                    BlindMode::Automatic => {
                        let e = &plan.entries[k];
                        let (g, _, _) = crate::app::workplane_grid(&e.room, &e.outline);
                        let points: Vec<(DVec3, DVec3)> =
                            (0..g.nv).flat_map(|j| (0..g.nu).map(move |i| (i, j))).filter(|&(i, j)| g.is_active(i, j)).map(|(i, j)| (g.point(i, j), g.normal)).collect();
                        calc::daylight::moment_blinds(&scene, &rooms.prepared[k], moment, &points)
                    }
                }
            };
            calc::daylight::moment_daylight(&scene, moment, &closed)
        })
        .collect();
    let (sky, sun) = moment.outdoor();
    let sol = solve_floor_daylight(plan, rooms, &daylights, calc::floor::Outdoor { sky, sun: sun.map(|s| (s, moment.direct_normal)) });
    (sol, daylights)
}

fn solve_floor_daylight(plan: &FloorPlan, rooms: &FloorRooms, daylights: &[calc::daylight::Daylight], outdoor: calc::floor::Outdoor) -> calc::floor::FloorDaylight {
    let list: Vec<calc::floor::DaylightRoom> = plan
        .entries
        .iter()
        .enumerate()
        .map(|(k, e)| calc::floor::DaylightRoom { prepared: &rooms.prepared[k], daylight: &daylights[k], origin: e.origin })
        .collect();
    calc::floor::solve_daylight(&list, &plan.doors.links, outdoor, 1e-4)
}

/// Solve the electric light of the whole floor; `active_luminaires` are those of the room on
/// screen.
pub fn solve(plan: &FloorPlan, rooms: &FloorRooms, active_luminaires: &[LuminaireInstance], library: &[Arc<LibraryEntry>]) -> FloorResult {
    let prepared = &rooms.prepared;
    let lums: Vec<Vec<LuminaireInstance>> = plan
        .entries
        .iter()
        .enumerate()
        .map(|(k, e)| if k == plan.active { active_luminaires.to_vec() } else { luminaires(&e.room, &e.groups, &e.outline, library).luminaires })
        .collect();
    let rooms: Vec<calc::floor::FloorRoom> =
        plan.entries.iter().enumerate().map(|(k, e)| calc::floor::FloorRoom { prepared: &prepared[k], luminaires: &lums[k], origin: e.origin }).collect();
    let solution = calc::floor::solve(&rooms, &plan.doors.links, 1e-4);
    let me = &plan.entries[plan.active];
    let others = plan
        .entries
        .iter()
        .enumerate()
        .filter(|(k, _)| *k != plan.active)
        .map(|(k, e)| OtherRoom {
            name: e.name.clone(),
            shift: e.origin - me.origin,
            solution: solution.rooms[k].clone(),
            luminaires: lums[k].clone(),
            ceiling: crate::room::ceiling(&e.room, &e.outline),
            maintenance_factor: e.room.maintenance_factor,
            reflectances: Reflectances { ceiling: e.room.ceiling_reflectance, walls: e.room.wall_reflectance, floor: e.room.floor_reflectance },
            outline: e.outline.clone(),
            doors: e.room.openings.iter().map(|o| !o.lets_daylight_in()).chain(plan.doors.extra[k].iter().map(|_| true)).collect(),
        })
        .collect();
    FloorResult { solution, active: plan.active, others }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::openings::OpeningItem;

    fn rect(w: f64, d: f64) -> Vec<DVec2> {
        vec![DVec2::ZERO, DVec2::new(w, 0.0), DVec2::new(w, d), DVec2::new(0.0, d)]
    }

    #[test]
    fn a_door_finds_the_room_behind_its_wall() {
        // Two 4 × 4 m rooms side by side with a 0.15 m wall between them.
        let (oa, ob) = (rect(4.0, 4.0), rect(4.0, 4.0));
        let mut a = Room::default();
        a.openings.push(OpeningItem::door(1, 1.0));
        let b = Room::default();
        let members = [
            Member { room: &a, outline: &oa, origin: DVec2::ZERO },
            Member { room: &b, outline: &ob, origin: DVec2::new(4.15, 0.0) },
        ];
        let d = doors(&members);
        assert!(d.unmatched.is_empty());
        assert_eq!(d.links, vec![Link { a: (0, 0), b: (1, 0), transmittance: 1.0 }]);
        // In room B the door is on wall 3 (x = 0, running from y = 4 down to y = 0): from
        // 4 − 1.9 = 2.1 m to 3.0 m along it, 0–2.1 m high.
        let Placement::Wall { wall, start, end, bottom, top } = d.extra[1][0].placement else { panic!() };
        assert_eq!(wall, 3);
        assert!((start - 2.1).abs() < 1e-9 && (end - 3.0).abs() < 1e-9, "{start} {end}");
        assert!(bottom.abs() < 1e-9 && (top - 2.1).abs() < 1e-9);
        assert!(d.extra[1][0].internal);
    }

    #[test]
    fn a_door_entered_on_both_sides_is_one_door() {
        let (oa, ob) = (rect(4.0, 4.0), rect(4.0, 4.0));
        let mut a = Room::default();
        a.openings.push(OpeningItem::door(1, 1.0));
        let mut b = Room::default();
        b.openings.push(OpeningItem::window(0, 1.0));
        b.openings.push(OpeningItem::door(3, 2.0));
        let members = [Member { room: &a, outline: &oa, origin: DVec2::ZERO }, Member { room: &b, outline: &ob, origin: DVec2::new(4.2, 0.0) }];
        let d = doors(&members);
        assert_eq!(d.links.len(), 1);
        assert_eq!(d.links[0].b, (1, 1));
        assert!(d.extra.iter().all(Vec::is_empty));
    }

    #[test]
    fn a_door_in_an_outside_wall_has_no_room_behind_it() {
        let (oa, ob) = (rect(4.0, 4.0), rect(4.0, 4.0));
        let mut a = Room::default();
        a.openings.push(OpeningItem::door(3, 1.0));
        let b = Room::default();
        let members = [Member { room: &a, outline: &oa, origin: DVec2::ZERO }, Member { room: &b, outline: &ob, origin: DVec2::new(4.15, 0.0) }];
        let d = doors(&members);
        assert!(d.links.is_empty());
        assert_eq!(d.unmatched, vec![(0, 0)]);
    }
}
