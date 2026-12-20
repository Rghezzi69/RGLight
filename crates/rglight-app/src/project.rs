//! The RGLight project file (`.rglight`): plain, versioned JSON.
//!
//! The original text of every photometric file is embedded, so a project can
//! be shared on its own and opened anywhere, with no catalogue or plug-in.

use crate::app::Room;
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
const VERSION: u32 = 6;

#[derive(Serialize, Deserialize)]
pub struct ProjectFile {
    pub format: String,
    pub version: u32,
    pub app_version: String,
    pub room: Room,
    /// Luminaires placed in the room (version 2).
    #[serde(default)]
    pub groups: Vec<LuminaireGroup>,
    /// Version 1's single layout; read for old files, never written.
    #[serde(default, skip_serializing)]
    pub layout: Option<LegacyLayout>,
    pub luminaires: Vec<EmbeddedPhotometry>,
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
    pub fn new(room: Room, groups: Vec<LuminaireGroup>, luminaires: Vec<EmbeddedPhotometry>) -> Self {
        Self {
            format: FORMAT_TAG.into(),
            version: VERSION,
            app_version: env!("CARGO_PKG_VERSION").into(),
            room,
            groups,
            layout: None,
            luminaires,
        }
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
            room.clone(),
            groups.clone(),
            vec![EmbeddedPhotometry::new("d.ies".into(), SourceFormat::Ies, text)],
        );
        let dir = std::env::temp_dir().join(format!("rglight-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.rglight");
        project.save(&path).unwrap();
        let back = ProjectFile::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert!(back.room == room && back.groups == groups);
        let p = back.luminaires[0].parse().unwrap();
        assert!(p.max_candela() > 0.0);
    }

    #[test]
    fn missing_fields_take_defaults() {
        let json = r#"{"format":"rglight-project","version":2,"app_version":"0","room":{"length":9},"luminaires":[]}"#;
        let p: ProjectFile = serde_json::from_str(json).unwrap();
        assert_eq!(p.room.length, 9.0);
        assert_eq!(p.room.height, Room::default().height);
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
        let p = ProjectFile::load(&path).unwrap();
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(p.groups.len(), 1);
        assert_eq!((p.groups[0].rows, p.groups[0].cols, p.groups[0].luminaire), (3, 4, Some(0)));
    }
}