//! EN 12464-1 (light and lighting of indoor work places) requirements and
//! the checks of a design against them.
//!
//! The values below are the commonly quoted figures from EN 12464-1:2021 for a
//! few frequent room types. They were entered by hand, not copied from the
//! standard, so check them against your own copy; every value can be changed
//! by choosing "Custom".

use serde::{Deserialize, Serialize};

/// What a room or task must achieve. Illuminances are maintained values (lx).
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Requirement {
    /// Maintained average illuminance on the task area, Ēm.
    pub em: f64,
    /// Minimum uniformity on the task area, U₀ = Emin / Ē.
    pub u0: f64,
    /// Highest Unified Glare Rating allowed, UGR_L.
    pub ugr_l: f64,
    /// Lowest colour rendering index of the light sources, Ra.
    pub ra: f64,
    /// Average cylindrical illuminance, Ēz (0 = no requirement).
    pub ez: f64,
    /// Average illuminance on the walls.
    pub walls: f64,
    /// Average illuminance on the ceiling.
    pub ceiling: f64,
}

impl Default for Requirement {
    fn default() -> Self {
        TASKS[1].requirement
    }
}

pub struct Task {
    pub id: &'static str,
    pub area: &'static str,
    pub name: &'static str,
    pub requirement: Requirement,
}

/// Offices, education and healthcare ask more of walls and ceilings (75 / 50 lx)
/// and of cylindrical illuminance (150 lx) than other places (50 / 30 lx, 50 lx).
const fn req(em: f64, u0: f64, ugr_l: f64, ra: f64, demanding: bool, ez: f64) -> Requirement {
    let (walls, ceiling) = if demanding { (75.0, 50.0) } else { (50.0, 30.0) };
    Requirement { em, u0, ugr_l, ra, ez, walls, ceiling }
}

pub static TASKS: &[Task] = &[
    Task { id: "office-filing", area: "Offices", name: "Filing, copying", requirement: req(300.0, 0.40, 19.0, 80.0, true, 50.0) },
    Task { id: "office-writing", area: "Offices", name: "Writing, typing, reading, data processing", requirement: req(500.0, 0.60, 19.0, 80.0, true, 150.0) },
    Task { id: "office-drawing", area: "Offices", name: "Technical drawing", requirement: req(750.0, 0.70, 16.0, 80.0, true, 150.0) },
    Task { id: "office-cad", area: "Offices", name: "CAD work stations", requirement: req(500.0, 0.60, 19.0, 80.0, true, 150.0) },
    Task { id: "office-meeting", area: "Offices", name: "Conference and meeting rooms", requirement: req(500.0, 0.60, 19.0, 80.0, true, 150.0) },
    Task { id: "office-reception", area: "Offices", name: "Reception desk", requirement: req(300.0, 0.60, 22.0, 80.0, true, 150.0) },
    Task { id: "office-archive", area: "Offices", name: "Archives", requirement: req(200.0, 0.40, 25.0, 80.0, true, 0.0) },
    Task { id: "education-classroom", area: "Education", name: "Classrooms, tutorial rooms", requirement: req(500.0, 0.60, 19.0, 80.0, true, 150.0) },
    Task { id: "education-lecture", area: "Education", name: "Lecture halls", requirement: req(500.0, 0.60, 19.0, 80.0, true, 150.0) },
    Task { id: "circulation-corridor", area: "Circulation", name: "Corridors and circulation areas", requirement: req(100.0, 0.40, 28.0, 40.0, false, 50.0) },
    Task { id: "circulation-stairs", area: "Circulation", name: "Stairs, escalators", requirement: req(150.0, 0.40, 25.0, 40.0, false, 50.0) },
    Task { id: "rest-canteen", area: "Rest and sanitary", name: "Canteens, pantries", requirement: req(200.0, 0.40, 22.0, 80.0, false, 50.0) },
    Task { id: "rest-room", area: "Rest and sanitary", name: "Rest rooms", requirement: req(100.0, 0.40, 22.0, 80.0, false, 50.0) },
    Task { id: "rest-toilets", area: "Rest and sanitary", name: "Toilets, washrooms", requirement: req(200.0, 0.40, 25.0, 80.0, false, 50.0) },
];

pub const CUSTOM: &str = "custom";

pub fn task(id: &str) -> Option<&'static Task> {
    TASKS.iter().find(|t| t.id == id)
}

pub fn task_label(id: &str) -> String {
    match task(id) {
        Some(t) => format!("{}: {}", t.area, t.name),
        None => "Custom requirements".into(),
    }
}

/// Uniformity EN 12464-1 asks for on walls, ceiling and cylindrical illuminance.
pub const SURFACE_U0: f64 = 0.10;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Outcome {
    Pass,
    Fail,
    /// Not calculated (for example reflected light switched off).
    Unknown,
}

pub struct Check {
    pub name: String,
    pub required: String,
    pub achieved: String,
    pub outcome: Outcome,
    pub note: &'static str,
}

/// Results of one task area: Ē and U₀ on it, and on its surrounding band.
pub struct TaskAchieved {
    pub name: String,
    pub requirement: Requirement,
    pub em: Option<f64>,
    pub u0: Option<f64>,
    pub surrounding: Option<(f64, f64)>,
}

/// The design's results, as the checks need them. `None` = not calculated.
pub struct Achieved {
    /// Task areas; when empty the whole workplane (`em`, `u0`) is checked instead.
    pub tasks: Vec<TaskAchieved>,
    pub em: Option<f64>,
    pub u0: Option<f64>,
    pub ugr: Option<f64>,
    pub ra: f64,
    pub ez: Option<(f64, f64)>,
    pub walls: Option<(f64, f64)>,
    pub ceiling: Option<(f64, f64)>,
}

/// Uniformity EN 12464-1 asks for in the immediate surrounding area.
pub const SURROUNDING_U0: f64 = 0.40;

/// Illuminance EN 12464-1 asks for in the immediate surrounding area of a task
/// with maintained illuminance `task_em` (the long-standing relation of
/// EN 12464-1; check it against your edition).
pub fn surrounding_em(task_em: f64) -> f64 {
    if task_em >= 750.0 {
        500.0
    } else if task_em >= 500.0 {
        300.0
    } else if task_em >= 300.0 {
        200.0
    } else {
        task_em
    }
}
fn at_least(v: Option<f64>, min: f64) -> Outcome {
    match v {
        Some(v) if v >= min - 1e-9 => Outcome::Pass,
        Some(_) => Outcome::Fail,
        None => Outcome::Unknown,
    }
}

fn both(a: Outcome, b: Outcome) -> Outcome {
    match (a, b) {
        (Outcome::Fail, _) | (_, Outcome::Fail) => Outcome::Fail,
        (Outcome::Pass, Outcome::Pass) => Outcome::Pass,
        _ => Outcome::Unknown,
    }
}

fn lux(v: Option<f64>) -> String {
    v.map_or("—".into(), |v| format!("{v:.0} lx"))
}

fn lux_u0(v: Option<(f64, f64)>) -> String {
    v.map_or("—".into(), |(e, u)| format!("{e:.0} lx, U₀ {u:.2}"))
}

/// Compare a design with a requirement. `r` is the room's requirement; each
/// task area may have its own.
pub fn check(r: &Requirement, a: &Achieved) -> Vec<Check> {
    let surface = |name: &str, min: f64, u0: f64, v: Option<(f64, f64)>, note| Check {
        name: name.into(),
        required: format!("≥ {min:.0} lx, U₀ ≥ {u0:.2}"),
        achieved: lux_u0(v),
        outcome: both(at_least(v.map(|x| x.0), min), at_least(v.map(|x| x.1), u0)),
        note,
    };
    let task_rows = |name: &str, req: &Requirement, em: Option<f64>, u0: Option<f64>, note_em, note_u0| {
        [
            Check {
                name: format!("Ēm {name}"),
                required: format!("≥ {:.0} lx", req.em),
                achieved: lux(em),
                outcome: at_least(em, req.em),
                note: note_em,
            },
            Check {
                name: format!("U₀ {name}"),
                required: format!("≥ {:.2}", req.u0),
                achieved: u0.map_or("—".into(), |u| format!("{u:.2}")),
                outcome: at_least(u0, req.u0),
                note: note_u0,
            },
        ]
    };
    let mut checks = Vec::new();
    if a.tasks.is_empty() {
        checks.extend(task_rows(
            "workplane",
            r,
            a.em,
            a.u0,
            "No task areas are defined, so the whole workplane grid (inside the border) is checked. Maintained.",
            "Emin / Ē on the workplane grid.",
        ));
    }
    for t in &a.tasks {
        checks.extend(task_rows(&t.name, &t.requirement, t.em, t.u0, "Average over the task area, maintained.", "Emin / Ē on the task area."));
        if let Some(s) = t.surrounding {
            checks.push(surface(
                &format!("Surroundings of {}", t.name),
                surrounding_em(t.requirement.em),
                SURROUNDING_U0,
                Some(s),
                "The immediate surrounding band (usually 0.5 m wide) around the task area, maintained.",
            ));
        }
    }
    checks.push(Check {
        name: "UGR".into(),
        required: format!("≤ {:.0}", r.ugr_l),
        achieved: a.ugr.map_or("—".into(), |u| if u < 10.0 { "< 10".into() } else { format!("{u:.1}") }),
        outcome: match a.ugr {
            // UGR is quoted in steps; EN 12464-1 compares the rounded value.
            Some(u) if u.round() <= r.ugr_l => Outcome::Pass,
            Some(_) => Outcome::Fail,
            None => Outcome::Unknown,
        },
        note: "Highest UGR over the observer positions and the four viewing directions (CIE 117 formula). \
               EN 12464-1 uses the tabular UGR of CIE 190 at standard conditions, which is usually lower.",
    });
    checks.push(Check {
        name: "Ra".into(),
        required: format!("≥ {:.0}", r.ra),
        achieved: format!("{:.0}", a.ra),
        outcome: at_least(Some(a.ra), r.ra),
        note: "Entered from the luminaire data sheet; photometric files do not contain it.",
    });
    if r.ez > 0.0 {
        checks.push(surface("Ēz cylindrical", r.ez, SURFACE_U0, a.ez, "At eye height over the room inside the border, maintained."));
    }
    checks.push(surface("Ē walls", r.walls, SURFACE_U0, a.walls, "Over all walls, maintained."));
    checks.push(surface("Ē ceiling", r.ceiling, SURFACE_U0, a.ceiling, "Maintained."));
    checks
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_found() {
        for (k, t) in TASKS.iter().enumerate() {
            assert!(TASKS[k + 1..].iter().all(|o| o.id != t.id), "{}", t.id);
            assert!(std::ptr::eq(task(t.id).unwrap(), t));
        }
        assert!(task(CUSTOM).is_none());
    }

    #[test]
    fn checks_pass_fail_and_unknown() {
        let r = task("office-writing").unwrap().requirement;
        let a = Achieved {
            tasks: Vec::new(),
            em: Some(520.0),
            u0: Some(0.55),
            ugr: Some(19.4),
            ra: 80.0,
            ez: None,
            walls: Some((90.0, 0.3)),
            ceiling: Some((40.0, 0.5)),
        };
        let c = check(&r, &a);
        let get = |n: &str| c.iter().find(|x| x.name == n).unwrap().outcome;
        assert_eq!(get("Ēm workplane"), Outcome::Pass);
        assert_eq!(get("U₀ workplane"), Outcome::Fail);
        assert_eq!(get("UGR"), Outcome::Pass); // 19.4 rounds to 19
        assert_eq!(get("Ēz cylindrical"), Outcome::Unknown);
        assert_eq!(get("Ē walls"), Outcome::Pass);
        assert_eq!(get("Ē ceiling"), Outcome::Fail);
    }

    #[test]
    fn task_areas_replace_the_workplane_and_check_their_surroundings() {
        let r = task("office-writing").unwrap().requirement;
        let drawing = task("office-drawing").unwrap().requirement;
        let a = Achieved {
            tasks: vec![TaskAchieved {
                name: "Desk".into(),
                requirement: drawing,
                em: Some(760.0),
                u0: Some(0.72),
                surrounding: Some((480.0, 0.5)),
            }],
            em: Some(100.0),
            u0: Some(0.1),
            ugr: None,
            ra: 80.0,
            ez: None,
            walls: None,
            ceiling: None,
        };
        let c = check(&r, &a);
        assert!(c.iter().all(|x| !x.name.contains("workplane")));
        let get = |n: &str| c.iter().find(|x| x.name == n).unwrap().outcome;
        assert_eq!(get("Ēm Desk"), Outcome::Pass);
        // 750 lx task → 500 lx surroundings: 480 lx fails.
        assert_eq!(get("Surroundings of Desk"), Outcome::Fail);
        assert_eq!(surrounding_em(500.0), 300.0);
        assert_eq!(surrounding_em(150.0), 150.0);
    }
}