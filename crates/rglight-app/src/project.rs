//! The RGLight project file (`.rglight`): plain, versioned JSON.
//!
//! The original text of every photometric file is embedded, so a project can
//! be shared on its own and opened anywhere, with no catalogue or plug-in.

use crate::app::{Room, RoomEntry};
use crate::groups::{LegacyLayout, LuminaireGroup};
use photometry::{parse_eulumdat, parse_ies, Photometry, SourceFormat};
use serde::{Deserialize, Serialize};
use std::path::Path;

pub const EXTENSION: &str = "rglight";
const FORMAT_TAG: &str = "rglight-project";
/// Extension and format tag used before the app was renamed; still opened.
pub const OLD_EXTENSION: &str = "lightplan";
const OLD_FORMAT_TAG: &str = "lightplan-project";
/// 1: one rows × columns layout. 2: any number of luminaire groups.
/// 3: individually placed luminaires carry their own turn ([x, y, turn]).
/// 4: windows, rooflights and daylight settings.
/// 5: a DXF floor plan behind the room.
/// 6: place, date and time for sunlight.
/// 7: several rooms, each with its own luminaire groups.
/// 8: sloped ceilings, window reveals, luminaires on the ceiling.
/// 9: buildings outside (obstructions).
/// 10: doors and internal openings.
/// 11: weather files and the year's settings.
/// 12: overhangs, side fins and blinds.
/// 13: the sky model for sunlight (Perez or a CIE standard general sky).
/// 14: emergency lighting (escape routes, safety equipment, emergency luminaires).
const VERSION: u32 = 16;

#[derive(Serialize, Deserialize)]
pub struct ProjectFile {
    pub format: String,
    pub version: u32,
    pub app_version: String,
    /// The rooms (version 7).
    #[serde(default)]
    pub rooms: Vec<RoomFile>,
    /// The room that was being edited.
    #[serde(default)]
    pub active: usize,
    /// Versions 1–6: the one room and its luminaires; read for old files, never written.
    #[serde(default, skip_serializing)]
    pub room: Option<Room>,
    #[serde(default, skip_serializing)]
    pub groups: Vec<LuminaireGroup>,
    /// Version 1's single layout; read for old files, never written.
    #[serde(default, skip_serializing)]
    pub layout: Option<LegacyLayout>,
    pub luminaires: Vec<EmbeddedPhotometry>,
    /// How result grids are shown. Older files have none and get the defaults.
    #[serde(default)]
    pub display: crate::display::Display,
}

/// A room in the file. A floor plan shared with an earlier room is written once: the later
/// room leaves its drawing out and names that room in `plan_from`.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RoomFile {
    pub name: String,
    pub room: Room,
    pub groups: Vec<LuminaireGroup>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan_from: Option<usize>,
    /// A weather file shared with an earlier room is written once, like the floor plan.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weather_from: Option<usize>,
}

#[derive(Serialize, Deserialize)]
pub struct EmbeddedPhotometry {
    /// File name it was imported from (for display only).
    pub file_name: String,
    /// "ies" or "eulumdat".
    pub format: String,
    /// The file's complete original text.
    pub text: String,
}

impl EmbeddedPhotometry {
    pub fn new(file_name: String, format: SourceFormat, text: String) -> Self {
        let format = match format {
            SourceFormat::Ies => "ies",
            SourceFormat::Eulumdat => "eulumdat",
        };
        Self { file_name, format: format.into(), text }
    }

    pub fn parse(&self) -> Result<Photometry, String> {
        match self.format.as_str() {
            "ies" => parse_ies(&self.text),
            "eulumdat" => parse_eulumdat(&self.text),
            _ => Photometry::from_text(&self.text),
        }
        .map_err(|e| format!("{}: {e}", self.file_name))
    }
}

impl ProjectFile {
    pub fn new(rooms: Vec<RoomEntry>, active: usize, luminaires: Vec<EmbeddedPhotometry>) -> Self {
        let mut files: Vec<RoomFile> = Vec::with_capacity(rooms.len());
        for e in rooms {
            let mut f = RoomFile { name: e.name, room: e.room, groups: e.groups, plan_from: None, weather_from: None };
            if let Some(w) = &f.room.sun.weather
                && let Some(j) = files.iter().position(|g| g.weather_from.is_none() && g.room.sun.weather.as_ref() == Some(w))
            {
                f.room.sun.weather = None;
                f.weather_from = Some(j);
            }
            if let Some(u) = &mut f.room.underlay {
                let shared = files.iter().position(|g| g.plan_from.is_none() && g.room.underlay.as_ref().is_some_and(|v| v.data == u.data));
                if let Some(j) = shared {
                    u.data = Default::default();
                    f.plan_from = Some(j);
                }
            }
            files.push(f);
        }
        Self {
            format: FORMAT_TAG.into(),
            version: VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            rooms: files,
            active,
            room: None,
            groups: Vec::new(),
            layout: None,
            luminaires,
            display: Default::default(),
        }
    }

    /// The rooms, with shared floor plans put back.
    pub fn take_rooms(&mut self) -> Vec<RoomEntry> {
        let files = std::mem::take(&mut self.rooms);
        let mut out: Vec<RoomEntry> = Vec::with_capacity(files.len());
        for (k, f) in files.into_iter().enumerate() {
            let mut room = f.room;
            if let (Some(j), Some(u)) = (f.plan_from.filter(|&j| j < k), room.underlay.as_mut())
                && let Some(src) = out[j].room.underlay.as_ref()
            {
                u.data = src.data.clone();
            }
            if let Some(j) = f.weather_from.filter(|&j| j < k) {
                room.sun.weather = out[j].room.sun.weather.clone();
            }
            let name = if f.name.trim().is_empty() { format!("Room {}", k + 1) } else { f.name };
            out.push(RoomEntry { name, room, groups: f.groups });
        }
        out
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        // Write to a temporary file first so a failed save never truncates the old project.
        let tmp = path.with_extension("rglight.tmp");
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let project: Self = serde_json::from_str(&text).map_err(|e| format!("not a valid project file: {e}"))?;
        if project.format != FORMAT_TAG && project.format != OLD_FORMAT_TAG {
            return Err("not an RGLight project file".into());
        }
        if project.version > VERSION {
            return Err(format!(
                "made by a newer RGLight (project version {}); please update",
                project.version
            ));
        }
        let mut project = project;
        if let Some(old) = project.layout.take()
            && project.groups.is_empty()
            && old.luminaire.is_some()
        {
            project.groups.push(old.into());
        }
        // Versions 1–6 hold one room.
        if project.rooms.is_empty() {
            let room = project.room.take().unwrap_or_default();
            project.rooms.push(RoomFile { name: "Room 1".into(), room, groups: std::mem::take(&mut project.groups), plan_from: None, weather_from: None });
            project.active = 0;
        }
        Ok(project)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_keeps_inputs_and_photometry() {
        let text = std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../examples/LP-DL150_downlight.ies"
        ))
        .unwrap();
        let room = Room { length: 12.5, ..Room::default() };
        let groups = vec![LuminaireGroup { luminaire: Some(0), rows: 4, ..LuminaireGroup::default() }];
        let project = ProjectFile::new(
            vec![RoomEntry { name: "Office".into(), room: room.clone(), groups: groups.clone() }],
            0,
            vec![EmbeddedPhotometry::new("d.ies".into(), SourceFormat::Ies, text)],
        );
        let dir = std::env::temp_dir().join(format!("rglight-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.rglight");
        project.save(&path).unwrap();
        let mut back = ProjectFile::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let rooms = back.take_rooms();
        assert_eq!(rooms.len(), 1);
        assert!(rooms[0].name == "Office" && rooms[0].room == room && rooms[0].groups == groups);
        let p = back.luminaires[0].parse().unwrap();
        assert!(p.max_candela() > 0.0);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let json = r#"{"format":"rglight-project","version":2,"app_version":"0","room":{"length":9},"luminaires":[]}"#;
        let p: ProjectFile = serde_json::from_str(json).unwrap();
        let room = p.room.unwrap();
        assert_eq!(room.length, 9.0);
        assert_eq!(room.height, Room::default().height);
    }

    fn save_and_load(project: &ProjectFile, tag: &str) -> ProjectFile {
        let dir = std::env::temp_dir().join(format!("rglight-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.rglight");
        project.save(&path).unwrap();
        let back = ProjectFile::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        back
    }

    #[test]
    fn several_rooms_round_trip_and_share_one_floor_plan() {
        use crate::underlay::{PlanData, Shared, Underlay};
        let data = Shared(std::sync::Arc::new(PlanData { layers: vec!["A-WALL".into()], ..PlanData::default() }));
        let plan = |offset: [f64; 2]| Some(Underlay { file_name: "f.dxf".into(), data: data.clone(), offset, visible: vec![true], ..Underlay::default() });
        let weather = crate::year::clear_weather(51.5, 0.0, 0.0);
        let sun = crate::sunlight::SunInputs { weather: Some(weather.clone()), ..Default::default() };
        let rooms = vec![
            RoomEntry { name: "Office 1".into(), room: Room { length: 5.0, underlay: plan([0.0, 0.0]), sun: sun.clone(), ..Room::default() }, groups: vec![LuminaireGroup::default()] },
            RoomEntry { name: "Office 2".into(), room: Room { length: 7.0, underlay: plan([-6.0, 0.0]), sun, ..Room::default() }, groups: Vec::new() },
            RoomEntry { name: "Store".into(), room: Room { length: 3.0, ..Room::default() }, groups: Vec::new() },
        ];
        let project = ProjectFile::new(rooms.clone(), 1, Vec::new());
        let json = serde_json::to_string(&project).unwrap();
        assert_eq!(json.matches("A-WALL").count(), 1, "the drawing is written once");
        assert_eq!(json.matches("Clear town").count(), 1, "the weather is written once");
        assert_eq!(project.rooms[1].plan_from, Some(0));

        let mut back = save_and_load(&project, "rooms");
        assert_eq!(back.active, 1);
        let got = back.take_rooms();
        assert_eq!(got.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Office 1", "Office 2", "Store"]);
        assert_eq!(got[0].groups.len(), 1);
        assert_eq!((got[1].room.length, got[2].room.length), (7.0, 3.0));
        let (u0, u1) = (got[0].room.underlay.as_ref().unwrap(), got[1].room.underlay.as_ref().unwrap());
        assert_eq!(u1.data.0.layers, ["A-WALL"], "the shared drawing is put back");
        assert_eq!(u0.data, u1.data, "and shared again, not copied");
        assert_eq!(u1.offset, [-6.0, 0.0]);
        assert!(got[2].room.underlay.is_none());
        let (w0, w1) = (got[0].room.sun.weather.as_ref().unwrap(), got[1].room.sun.weather.as_ref().unwrap());
        assert!(std::sync::Arc::ptr_eq(&w0.weather, &w1.weather), "the weather is shared again");
        assert_eq!(*w0, weather);
        assert!(got[2].room.sun.weather.is_none());
    }

    #[test]
    fn a_one_room_file_opens_as_one_room() {
        let json = r#"{"format":"rglight-project","version":6,"app_version":"0.1.0","room":{"length":11},
            "groups":[{"name":"Array 1","rows":2}],"luminaires":[]}"#;
        let dir = std::env::temp_dir().join(format!("rglight-v6-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.rglight");
        std::fs::write(&path, json).unwrap();
        let mut p = ProjectFile::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let rooms = p.take_rooms();
        assert_eq!(rooms.len(), 1);
        assert_eq!((rooms[0].name.as_str(), rooms[0].room.length, rooms[0].groups.len()), ("Room 1", 11.0, 1));
    }
}

#[cfg(test)]
mod legacy_tests {
    use super::*;

    #[test]
    fn version_1_layout_is_converted_to_a_group() {
        let json = r#"{"format":"lightplan-project","version":1,"app_version":"0.1.0","room":{},
            "layout":{"luminaire":0,"rows":3,"cols":4},"luminaires":[]}"#;
        let dir = std::env::temp_dir().join(format!("rglight-legacy-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("old.rglight");
        std::fs::write(&path, json).unwrap();
        let mut p = ProjectFile::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        let g = &p.take_rooms()[0].groups;
        assert_eq!(g.len(), 1);
        assert_eq!((g[0].rows, g[0].cols, g[0].luminaire), (3, 4, Some(0)));
    }
}