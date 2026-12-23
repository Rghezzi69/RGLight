//! The luminaire database: photometric files kept once, for every project.
//!
//! Files are copied into the database folder (`files/<id>.ies` or `.ldt`), so the database
//! keeps working when the originals are moved or deleted. `index.json` holds the figures shown
//! in the list, worked out once when a file is added, and your own label, tag, notes,
//! favourites and collections. A project still embeds the text of every luminaire it uses.

use photometry::{decode_text, parse_eulumdat, parse_ies, Photometry, SourceFormat};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Where the database lives: `RGLIGHT_DATA_DIR` if set, else the system's place for app data
/// (`%APPDATA%` on Windows, `~/Library/Application Support` on a Mac, `~/.local/share` on Linux).
pub fn default_dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("RGLIGHT_DATA_DIR") {
        return Some(PathBuf::from(d).join("Luminaires"));
    }
    let base = if cfg!(windows) {
        std::env::var_os("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Application Support"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    }?;
    Some(base.join("RGLight").join("Luminaires"))
}

/// How the light leaves the luminaire, from the share going downwards (CIE classes).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Distribution {
    Direct,
    SemiDirect,
    Diffuse,
    SemiIndirect,
    Indirect,
}

impl Distribution {
    pub const ALL: [Distribution; 5] =
        [Self::Direct, Self::SemiDirect, Self::Diffuse, Self::SemiIndirect, Self::Indirect];

    pub fn from_down(down: f64) -> Self {
        match down {
            d if d >= 0.9 => Self::Direct,
            d if d >= 0.6 => Self::SemiDirect,
            d if d >= 0.4 => Self::Diffuse,
            d if d >= 0.1 => Self::SemiIndirect,
            _ => Self::Indirect,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Direct => "Direct (down)",
            Self::SemiDirect => "Mostly down",
            Self::Diffuse => "Up and down",
            Self::SemiIndirect => "Mostly up",
            Self::Indirect => "Indirect (up)",
        }
    }

    pub fn short(self) -> &'static str {
        match self {
            Self::Direct => "Down",
            Self::SemiDirect => "Mostly down",
            Self::Diffuse => "Up + down",
            Self::SemiIndirect => "Mostly up",
            Self::Indirect => "Up",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Entry {
    /// Fingerprint of the file's text; the same file added twice has the same id.
    pub id: String,
    /// The copy's name inside `files/`.
    pub file: String,
    /// The name the file had when it was added.
    pub original: String,
    pub added: String,
    pub format: String,
    pub manufacturer: String,
    pub catalog: String,
    pub description: String,
    /// Luminaire flux, lm.
    pub lumens: Option<f64>,
    pub watts: Option<f64>,
    pub max_cd: f64,
    /// Beam angle (50 % of peak), degrees.
    pub beam: Option<f64>,
    /// Share of the light going downwards, 0 to 1.
    pub down: Option<f64>,
    /// Luminous opening, m.
    pub length_m: f64,
    pub width_m: f64,
    pub height_m: f64,
    pub cct: Option<f64>,
    pub cri: Option<f64>,
    pub warnings: usize,
    // Yours.
    pub label: String,
    pub tag: String,
    pub notes: String,
    pub favourite: bool,
    pub collections: Vec<String>,
    /// When it was last put in a project (seconds since 1970).
    pub last_used: Option<i64>,
}

impl Entry {
    /// What the list calls it: your label, else the catalogue number, else the description.
    pub fn name(&self) -> String {
        [&self.label, &self.catalog, &self.description, &self.original]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| "Unnamed luminaire".into())
    }

    pub fn efficacy(&self) -> Option<f64> {
        match (self.lumens, self.watts) {
            (Some(l), Some(w)) if w > 0.0 => Some(l / w),
            _ => None,
        }
    }

    pub fn distribution(&self) -> Option<Distribution> {
        self.down.map(Distribution::from_down)
    }

    /// Figures and identity worked out from the photometry.
    fn from_photometry(id: String, original: &str, p: &Photometry) -> Self {
        let flux = p.integrated_flux();
        let text: Vec<&str> = p.metadata.iter().map(|(_, v)| v.as_str()).collect();
        Entry {
            file: format!("{id}.{}", if p.format == SourceFormat::Eulumdat { "ldt" } else { "ies" }),
            id,
            original: original.to_owned(),
            added: chrono::Local::now().format("%Y-%m-%d").to_string(),
            format: match p.format {
                SourceFormat::Ies => "IES".into(),
                SourceFormat::Eulumdat => "LDT".into(),
            },
            manufacturer: p.manufacturer.trim().to_owned(),
            catalog: p.catalog_number.trim().to_owned(),
            description: p.luminaire.trim().to_owned(),
            lumens: (flux.is_finite() && flux > 0.0).then_some(round(flux, 1.0)),
            watts: p.input_watts.filter(|w| *w > 0.0),
            max_cd: round(p.max_candela(), 1.0),
            beam: p.beam_angle().map(|b| round(b, 10.0)),
            down: p.downward_fraction().map(|d| round(d, 1000.0)),
            length_m: p.luminous_length_m,
            width_m: p.luminous_width_m,
            height_m: p.luminous_height_m,
            cct: text.iter().find_map(|t| find_cct(t)),
            cri: text.iter().find_map(|t| find_cri(t)),
            warnings: p.warnings.len(),
            ..Default::default()
        }
    }

    /// Every word of the search must appear in one of these.
    fn matches(&self, words: &[String]) -> bool {
        let hay = format!(
            "{} {} {} {} {} {} {} {}",
            self.manufacturer, self.catalog, self.description, self.label, self.tag, self.notes, self.original,
            self.collections.join(" ")
        )
        .to_lowercase();
        words.iter().all(|w| hay.contains(w.as_str()))
    }
}

/// Rounds to 1/`per` (stored figures read back exactly).
fn round(v: f64, per: f64) -> f64 {
    (v * per).round() / per
}

/// A colour temperature such as "4000K" or "3000 K" (1500 to 10000 K).
fn find_cct(text: &str) -> Option<f64> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i].is_ascii_digit() && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let start = i;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let mut j = i;
            while j < b.len() && b[j] == b' ' {
                j += 1;
            }
            if j < b.len()
                && (b[j] == b'K' || b[j] == b'k')
                && (j + 1 == b.len() || !b[j + 1].is_ascii_alphabetic())
                && let Ok(v) = text[start..i].parse::<f64>()
                && (1500.0..=10000.0).contains(&v)
            {
                return Some(v);
            }
        } else {
            i += 1;
        }
    }
    None
}

/// A colour rendering index after "CRI" or "Ra", such as "CRI 80", "CRI>90" or "Ra80".
fn find_cri(text: &str) -> Option<f64> {
    let upper = text.to_uppercase();
    for key in ["CRI", "RA"] {
        let mut from = 0;
        while let Some(k) = upper[from..].find(key) {
            let at = from + k;
            from = at + key.len();
            if at > 0 && upper.as_bytes()[at - 1].is_ascii_alphabetic() {
                continue;
            }
            let rest = upper[from..].trim_start_matches([' ', ':', '=', '>', '≥']);
            let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if let Ok(v) = digits.parse::<f64>()
                && (50.0..=100.0).contains(&v)
            {
                return Some(v);
            }
        }
    }
    None
}

/// FNV-1a fingerprint of the text, ignoring line-ending style and outer white space.
pub fn fingerprint(text: &str) -> String {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.trim().bytes().filter(|&b| b != b'\r') {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{h:016x}")
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Index {
    pub version: u32,
    /// Also keep every file imported into a project.
    pub keep_project_imports: bool,
    pub entries: Vec<Entry>,
}

impl Default for Index {
    fn default() -> Self {
        Self { version: 1, keep_project_imports: true, entries: Vec::new() }
    }
}

/// What adding files did.
#[derive(Default, Debug)]
pub struct Added {
    pub added: Vec<String>,
    pub already: usize,
    pub failed: Vec<(String, String)>,
}

impl Added {
    pub fn summary(&self) -> String {
        let mut s = match self.added.len() {
            1 => "Added 1 luminaire".to_owned(),
            n => format!("Added {n} luminaires"),
        };
        if self.already > 0 {
            s += &format!(", {} already in the database", self.already);
        }
        if !self.failed.is_empty() {
            s += &format!(", {} could not be read", self.failed.len());
        }
        s
    }
}

pub struct Database {
    pub dir: PathBuf,
    pub index: Index,
    parsed: HashMap<String, Arc<Photometry>>,
}

impl Database {
    /// Opens the database in `dir`, starting an empty one if there is none yet.
    pub fn open(dir: PathBuf) -> Result<Self, String> {
        let path = dir.join("index.json");
        let index = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Index::default(),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        Ok(Self { dir, index, parsed: HashMap::new() })
    }

    /// Writes the index (to a temporary file first, so a crash cannot leave half a file).
    pub fn save(&self) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| e.to_string())?;
        let text = serde_json::to_string_pretty(&self.index).map_err(|e| e.to_string())?;
        let tmp = self.dir.join("index.json.tmp");
        std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, self.dir.join("index.json")).map_err(|e| e.to_string())
    }

    pub fn file_path(&self, e: &Entry) -> PathBuf {
        self.dir.join("files").join(&e.file)
    }

    pub fn get(&self, id: &str) -> Option<&Entry> {
        self.index.entries.iter().find(|e| e.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Entry> {
        self.index.entries.iter_mut().find(|e| e.id == id)
    }

    /// Adds files and folders (with their subfolders). Files already in the database are skipped.
    pub fn add_paths(&mut self, paths: &[PathBuf]) -> Added {
        let mut files = Vec::new();
        for p in paths {
            collect(p, &mut files);
        }
        let read: Vec<(PathBuf, Read)> =
            files.into_par_iter().map(|p| { let r = read_file(&p); (p, r) }).collect();
        let mut out = Added::default();
        for (path, r) in read {
            let name = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
            match r {
                Ok((p, text)) => match self.add_parsed(&name, &text, p) {
                    Ok(Some(id)) => out.added.push(id),
                    Ok(None) => out.already += 1,
                    Err(e) => out.failed.push((name, e)),
                },
                Err(e) => out.failed.push((name, e)),
            }
        }
        if let Err(e) = self.save() {
            out.failed.push(("index.json".into(), e));
        }
        out
    }

    /// Adds one file's text. `Ok(None)` if it is already in the database. Does not save the index.
    pub fn add_parsed(&mut self, original: &str, text: &str, p: Photometry) -> Result<Option<String>, String> {
        let id = fingerprint(text);
        if self.get(&id).is_some() {
            return Ok(None);
        }
        let entry = Entry::from_photometry(id.clone(), original, &p);
        let dir = self.dir.join("files");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(dir.join(&entry.file), text).map_err(|e| e.to_string())?;
        self.parsed.insert(id.clone(), Arc::new(p));
        self.index.entries.push(entry);
        Ok(Some(id))
    }

    /// The stored file's text and photometry (read once, then kept).
    pub fn load(&mut self, id: &str) -> Result<(Arc<Photometry>, String, PathBuf), String> {
        let e = self.get(id).ok_or("not in the database")?;
        let path = self.file_path(e);
        let (p, text) = read_file(&path)?;
        let p = self.parsed.entry(id.to_owned()).or_insert_with(|| Arc::new(p)).clone();
        Ok((p, text, path))
    }

    /// The photometry of an entry, for the details panel (read once, then kept).
    pub fn photometry(&mut self, id: &str) -> Option<Arc<Photometry>> {
        if let Some(p) = self.parsed.get(id) {
            return Some(p.clone());
        }
        self.load(id).ok().map(|(p, _, _)| p)
    }

    /// Takes an entry and its copied file out of the database.
    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        let Some(k) = self.index.entries.iter().position(|e| e.id == id) else { return Ok(()) };
        let e = self.index.entries.remove(k);
        self.parsed.remove(id);
        let _ = std::fs::remove_file(self.dir.join("files").join(&e.file));
        self.save()
    }

    pub fn manufacturers(&self) -> Vec<String> {
        let mut m: Vec<String> =
            self.index.entries.iter().map(|e| e.manufacturer.clone()).filter(|m| !m.is_empty()).collect();
        m.sort_by_key(|s| s.to_lowercase());
        m.dedup();
        m
    }

    pub fn collections(&self) -> Vec<String> {
        let mut c: Vec<String> = self.index.entries.iter().flat_map(|e| e.collections.iter().cloned()).collect();
        c.sort_by_key(|s| s.to_lowercase());
        c.dedup();
        c
    }

    /// Indices of the entries the filter lets through, in the filter's order.
    pub fn shown(&self, f: &Filter) -> Vec<usize> {
        let words: Vec<String> = f.search.split_whitespace().map(str::to_lowercase).collect();
        let mut v: Vec<usize> = self
            .index
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                e.matches(&words)
                    && f.manufacturer.as_ref().is_none_or(|m| &e.manufacturer == m)
                    && f.distribution.is_none_or(|d| e.distribution() == Some(d))
                    && (!f.favourites || e.favourite)
                    && match &f.show {
                        Show::All => true,
                        Show::Recent => e.last_used.is_some(),
                        Show::Collection(c) => e.collections.contains(c),
                    }
                    && f.min_lumens.is_none_or(|m| e.lumens.is_some_and(|l| l >= m))
                    && f.max_lumens.is_none_or(|m| e.lumens.is_some_and(|l| l <= m))
            })
            .map(|(i, _)| i)
            .collect();
        let es = &self.index.entries;
        let num = |o: Option<f64>| o.unwrap_or(f64::NEG_INFINITY);
        v.sort_by(|&a, &b| {
            let (a, b) = (&es[a], &es[b]);
            let o = match f.sort {
                Column::Favourite => b.favourite.cmp(&a.favourite),
                Column::Manufacturer => a.manufacturer.to_lowercase().cmp(&b.manufacturer.to_lowercase()),
                Column::Name => a.name().to_lowercase().cmp(&b.name().to_lowercase()),
                Column::Description => a.description.to_lowercase().cmp(&b.description.to_lowercase()),
                Column::Lumens => num(a.lumens).total_cmp(&num(b.lumens)),
                Column::Watts => num(a.watts).total_cmp(&num(b.watts)),
                Column::Efficacy => num(a.efficacy()).total_cmp(&num(b.efficacy())),
                Column::Beam => num(a.beam).total_cmp(&num(b.beam)),
                Column::Light => num(b.down).total_cmp(&num(a.down)),
                Column::Cct => num(a.cct).total_cmp(&num(b.cct)),
                Column::Size => (a.length_m * a.width_m).total_cmp(&(b.length_m * b.width_m)),
            };
            let o = if matches!(f.show, Show::Recent) && f.sort == Column::Name && f.ascending {
                b.last_used.cmp(&a.last_used)
            } else if f.ascending {
                o
            } else {
                o.reverse()
            };
            o.then_with(|| a.name().cmp(&b.name()))
        });
        v
    }
}

fn collect(p: &Path, out: &mut Vec<PathBuf>) {
    if p.is_dir() {
        let mut items: Vec<PathBuf> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect();
        items.sort();
        for i in items {
            collect(&i, out);
        }
    } else if is_photometric(p) {
        out.push(p.to_path_buf());
    }
}

pub fn is_photometric(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("ies" | "ldt" | "eul")
    )
}

type Read = Result<(Photometry, String), String>;

pub fn read_file(path: &Path) -> Read {
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    let text = decode_text(&bytes);
    let ext = path.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase());
    let parsed = match ext.as_deref() {
        Some("ies") => parse_ies(&text),
        Some("ldt" | "eul") => parse_eulumdat(&text),
        _ => Photometry::from_text(&text),
    };
    parsed.map(|p| (p, text)).map_err(|e| e.to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    Favourite,
    Manufacturer,
    Name,
    Description,
    Lumens,
    Watts,
    Efficacy,
    Beam,
    Light,
    Cct,
    Size,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Show {
    #[default]
    All,
    Recent,
    Collection(String),
}

#[derive(Clone, Debug)]
pub struct Filter {
    pub search: String,
    pub manufacturer: Option<String>,
    pub distribution: Option<Distribution>,
    pub favourites: bool,
    pub show: Show,
    pub min_lumens: Option<f64>,
    pub max_lumens: Option<f64>,
    pub sort: Column,
    pub ascending: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            search: String::new(),
            manufacturer: None,
            distribution: None,
            favourites: false,
            show: Show::All,
            min_lumens: None,
            max_lumens: None,
            sort: Column::Manufacturer,
            ascending: true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn examples() -> PathBuf {
        PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../../examples"))
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rglight-db-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_folder_is_added_once_and_kept_after_reopening() {
        let dir = temp("add");
        let mut db = Database::open(dir.clone()).unwrap();
        let first = db.add_paths(&[examples()]);
        assert_eq!(first.added.len(), 2, "{first:?}");
        assert!(first.failed.is_empty(), "{first:?}");
        // The same folder again, and one of its files on its own: nothing new.
        let again = db.add_paths(&[examples(), examples().join("LP-DL150_downlight.ies")]);
        assert!(again.added.is_empty());
        assert_eq!(again.already, 3);
        // The copies are in the database folder and the index reopens with the same entries.
        for e in &db.index.entries {
            assert!(db.file_path(e).exists());
        }
        let reopened = Database::open(dir.clone()).unwrap();
        assert_eq!(reopened.index.entries, db.index.entries);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn figures_are_worked_out_when_added() {
        let dir = temp("figures");
        let mut db = Database::open(dir.clone()).unwrap();
        db.add_paths(&[examples().join("LP-DL150_downlight.ies")]);
        let e = &db.index.entries[0];
        assert!(e.lumens.unwrap() > 100.0);
        assert!(e.watts.unwrap() > 0.0);
        assert!(e.efficacy().unwrap() > 10.0);
        assert!(e.beam.is_some_and(|b| b > 10.0 && b < 180.0), "{:?}", e.beam);
        assert_eq!(e.distribution(), Some(Distribution::Direct));
        // The file can be read back from the database's copy.
        let id = e.id.clone();
        let (p, text, _) = db.load(&id).unwrap();
        assert_eq!(fingerprint(&text), id);
        assert!(p.max_candela() > 0.0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn search_filters_and_sorting() {
        let dir = temp("filter");
        let mut db = Database::open(dir.clone()).unwrap();
        db.add_paths(&[examples()]);
        let batten = db.index.entries.iter().position(|e| e.original.contains("batten")).unwrap();
        db.index.entries[batten].tag = "Corridor".into();
        db.index.entries[batten].favourite = true;
        db.index.entries[batten].collections.push("Job 12".into());
        let only = |f: Filter| db.shown(&f);
        assert_eq!(only(Filter { search: "corridor".into(), ..Default::default() }), vec![batten]);
        assert_eq!(only(Filter { favourites: true, ..Default::default() }), vec![batten]);
        assert_eq!(only(Filter { show: Show::Collection("Job 12".into()), ..Default::default() }), vec![batten]);
        assert!(only(Filter { search: "no such thing".into(), ..Default::default() }).is_empty());
        assert!(only(Filter { show: Show::Recent, ..Default::default() }).is_empty());
        // Sorting by lumens, both ways.
        let up = only(Filter { sort: Column::Lumens, ascending: true, ..Default::default() });
        let down = only(Filter { sort: Column::Lumens, ascending: false, ..Default::default() });
        assert_eq!(up.len(), 2);
        assert_eq!(up, down.into_iter().rev().collect::<Vec<_>>());
        let l = |i: usize| db.index.entries[i].lumens.unwrap();
        assert!(l(up[0]) <= l(up[1]));
        assert_eq!(db.collections(), vec!["Job 12".to_owned()]);
        // Removing takes the copy away too.
        let id = db.index.entries[batten].id.clone();
        let file = db.file_path(&db.index.entries[batten]);
        db.remove(&id).unwrap();
        assert!(!file.exists());
        assert_eq!(Database::open(dir.clone()).unwrap().index.entries.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_app_uses_database_luminaires_and_keeps_project_imports() {
        let dir = temp("app");
        let mut db = Database::open(dir.clone()).unwrap();
        db.add_paths(&[examples().join("LP-DL150_downlight.ies")]);
        let id = db.index.entries[0].id.clone();
        let mut app = crate::app::RGLightApp::with_files(vec![]);
        app.database.db = Some(db);
        // Using it puts it in the project with a starting array, once.
        app.use_from_database(&id);
        assert_eq!(app.library.len(), 1);
        assert_eq!(app.groups.len(), 1);
        assert_eq!(app.groups[0].luminaire, Some(0));
        app.use_from_database(&id);
        assert_eq!(app.library.len(), 1, "the same file is not added twice");
        let db = app.database.db.as_ref().unwrap();
        assert!(db.get(&id).unwrap().last_used.is_some());
        assert_eq!(db.shown(&Filter { show: Show::Recent, ..Default::default() }).len(), 1);
        // Importing a file into the project keeps a copy in the database, when that is on.
        app.database.mirror = true;
        app.import([examples().join("LP-LB1200_batten.ies")]);
        assert_eq!(app.library.len(), 2);
        assert_eq!(app.database.db.as_ref().unwrap().index.entries.len(), 2);
        app.database.db.as_mut().unwrap().index.keep_project_imports = false;
        app.database.db.as_mut().unwrap().remove(&fingerprint(&app.library[1].text)).unwrap();
        app.import([examples().join("LP-LB1200_batten.ies")]);
        assert_eq!(app.database.db.as_ref().unwrap().index.entries.len(), 1, "not kept when switched off");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn colour_temperature_and_rendering_are_found_in_the_text() {
        assert_eq!(find_cct("LED 4000K CRI80"), Some(4000.0));
        assert_eq!(find_cct("3000 K"), Some(3000.0));
        assert_eq!(find_cct("1 × LED, 3500 lm, 830, 40 W"), None);
        assert_eq!(find_cct("2700Kelvin"), None);
        assert_eq!(find_cri("LED 4000K CRI80"), Some(80.0));
        assert_eq!(find_cri("CRI > 90"), Some(90.0));
        assert_eq!(find_cri("Ra 85"), Some(85.0));
        assert_eq!(find_cri("FRAME 80"), None);
        assert_eq!(fingerprint("a\r\nb\n"), fingerprint("a\nb"));
    }
}
