use crate::groups::{LuminaireGroup, PanelContext};
use crate::history::{History, Live, Snapshot};
use crate::project::{EmbeddedPhotometry, ProjectFile, EXTENSION, OLD_EXTENSION};
use crate::room::{FurnitureItem, RoomShape, EXAMPLE_OUTLINE};
use crate::view3d::View3d;
use calc::radiosity::{self, Prepared, RadiositySolution, Reflectances, Scene};
use calc::{
    compute_grid_direct, compute_grid_total, en12464_spacing, geometry, CalcGrid, GridResult,
    LuminaireInstance,
};
use glam::{DVec2, DVec3};
use eframe::egui::{self, Color32, RichText};
use photometry::{decode_text, parse_eulumdat, parse_ies, PhotometricType, Photometry, SourceFormat, Symmetry};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The project as on screen, borrowing only the fields it needs (so `self.history` stays free).
macro_rules! live {
    ($s:expr) => {
        Live { room: &$s.room, groups: &$s.groups, library: &$s.library, rooms: &$s.rooms, active: $s.active_room }
    };
}

pub struct LibraryEntry {
    pub path: PathBuf,
    pub photometry: Arc<Photometry>,
    /// Original file text, embedded when the project is saved.
    pub text: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Room {
    pub shape: RoomShape,
    pub length: f64,
    pub width: f64,
    /// L-shape: size of the notch cut from the corner at (length, width).
    pub notch_length: f64,
    pub notch_width: f64,
    /// Custom shape: one corner per line, x, y.
    pub outline_text: String,
    pub height: f64,
    pub workplane: f64,
    pub margin: f64,
    pub auto_spacing: bool,
    pub spacing: f64,
    pub maintenance_factor: f64,
    pub ceiling_reflectance: f64,
    pub wall_reflectance: f64,
    pub floor_reflectance: f64,
    pub interreflections: bool,
    pub furniture: Vec<FurnitureItem>,
    /// EN 12464-1 room or task type (an id from `standards::TASKS`, or `custom`).
    pub task: String,
    /// Requirements used when `task` is `custom`.
    pub custom_requirement: crate::standards::Requirement,
    /// Colour rendering index of the light sources, from the data sheet.
    pub ra: f64,
    /// Observers stand (eye height 1.6 m) rather than sit (1.2 m).
    pub standing: bool,
    /// Task areas and calculation grids.
    pub areas: Vec<crate::areas::CalcArea>,
    /// Windows and rooflights.
    pub openings: Vec<crate::openings::OpeningItem>,
    /// Buildings and walls outside, hiding the sky and the sun.
    pub obstructions: Vec<crate::obstructions::ObstructionItem>,
    /// Emergency escape lighting: routes, safety equipment and the checks wanted.
    pub emergency: crate::emergency::EmergencyInputs,
    pub daylight: crate::openings::DaylightInputs,
    /// Place, date and time for sunlight.
    pub sun: crate::sunlight::SunInputs,
    /// Sloped ceiling; `height` is its lowest point.
    pub slope: crate::room::CeilingSlope,
    /// CAD floor plan shown behind the plan view.
    pub underlay: Option<crate::underlay::Underlay>,
    /// An outdoor site: the outline is the site boundary, the ground is lit by luminaires on
    /// poles with direct light only, and there are no walls or ceiling.
    pub outdoor: bool,
    pub site: crate::site::SiteInputs,
}

impl Room {
    /// Whether any window or rooflight lets daylight in (doors into other rooms do not).
    pub fn daylight_openings(&self) -> bool {
        self.openings.iter().any(crate::openings::OpeningItem::lets_daylight_in)
    }
}

impl Default for Room {
    fn default() -> Self {
        let r = Reflectances::default();
        Self {
            shape: RoomShape::Rectangle,
            length: 8.0,
            width: 6.0,
            notch_length: 3.0,
            notch_width: 2.5,
            outline_text: EXAMPLE_OUTLINE.into(),
            height: 3.0,
            workplane: 0.8,
            margin: 0.5,
            auto_spacing: true,
            spacing: 0.5,
            maintenance_factor: 0.8,
            ceiling_reflectance: r.ceiling,
            wall_reflectance: r.walls,
            floor_reflectance: r.floor,
            interreflections: true,
            furniture: Vec::new(),
            task: "office-writing".into(),
            custom_requirement: crate::standards::Requirement::default(),
            ra: 80.0,
            standing: false,
            areas: Vec::new(),
            openings: Vec::new(),
            obstructions: Vec::new(),
            emergency: crate::emergency::EmergencyInputs::default(),
            daylight: crate::openings::DaylightInputs::default(),
            sun: crate::sunlight::SunInputs::default(),
            slope: crate::room::CeilingSlope::default(),
            underlay: None,
            outdoor: false,
            site: crate::site::SiteInputs::default(),
        }
    }
}

/// One room of a project: its shape and settings, and the luminaires in it.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoomEntry {
    pub name: String,
    pub room: Room,
    pub groups: Vec<LuminaireGroup>,
}

impl Default for RoomEntry {
    fn default() -> Self {
        Self { name: "Room 1".into(), room: Room::default(), groups: Vec::new() }
    }
}

/// What the plan and 3D views colour the surfaces by.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Layer {
    /// Maintained illuminance from the luminaires (lx).
    #[default]
    Electric,
    /// Daylight factor (%).
    DaylightFactor,
    /// Sun, sky and reflected daylight at the chosen moment (lx).
    Sunlight,
    /// Hours of direct sun over the chosen day (h).
    SunHours,
    /// Daylight autonomy over a year (% of occupied hours).
    Autonomy,
    /// Hours of direct sun over a year (h).
    SunYear,
    /// Direct light from the emergency luminaires on the floor (lx).
    Emergency,
}

impl Layer {
    pub fn unit(self) -> &'static str {
        match self {
            Layer::DaylightFactor | Layer::Autonomy => "%",
            Layer::SunHours | Layer::SunYear => "h",
            _ => "lx",
        }
    }

    pub fn decimals(self) -> usize {
        if matches!(self, Layer::DaylightFactor | Layer::SunHours | Layer::Emergency) { 1 } else { 0 }
    }

    /// Decimal places for values up to `max`: two more for small values (such as the daylight
    /// factor in a room lit only through a door).
    pub fn decimals_up_to(self, max: f64) -> usize {
        if max < 1.0 { self.decimals().max(2) } else { self.decimals() }
    }
}

/// Something being dragged on the plan.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DragTarget {
    Furniture(usize),
    /// Group, and point index within an individual group.
    Luminaire(usize, usize),
    /// A task area or grid, by index.
    Area(usize),
    /// A window (slides along its wall) or rooflight, by index.
    Opening(usize),
    /// A building outside, by index.
    Obstruction(usize),
}

/// What a click on the plan does.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PlanTool {
    /// Select, and drag furniture and individually placed luminaires.
    Select,
    /// Click to add a luminaire to the active group.
    Place,
    /// Drag a rectangle to add a task area.
    Area,
    /// Click a wall to add a window, or the ceiling area to add a rooflight.
    Openings,
    /// Take the room outline from the floor plan: click inside an outline, or click corners.
    Trace,
    /// Draw escape routes: click along the middle of the route, Enter to finish.
    Routes,
}

/// Averages over the room surfaces, maintained (lux).
#[derive(Clone, Copy, Default)]
pub struct SurfaceAverages {
    pub ceiling: f64,
    pub walls: f64,
    pub floor: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Plan,
    View3d,
    Results,
}

pub struct RGLightApp {
    pub library: Vec<Arc<LibraryEntry>>,
    pub selected: Option<usize>,
    /// The luminaire database window (shared by every project).
    pub database: crate::database_window::DatabaseWindow,
    /// The Quick Calculator window.
    pub quick: crate::quick::QuickWindow,
    pub room: Room,
    pub groups: Vec<LuminaireGroup>,
    /// Every room of the project. The one being edited is `rooms[active_room]`, whose live
    /// copy is `room` and `groups` (its own room and groups are out of date meanwhile).
    pub rooms: Vec<RoomEntry>,
    pub active_room: usize,
    /// Group that receives luminaires placed on the plan.
    pub active_group: Option<usize>,
    /// Group whose editor should open (set by clicking a luminaire on the plan).
    pub open_group: Option<usize>,
    /// For each calculated luminaire: its group, and its point index if placed individually.
    pub luminaire_source: Vec<(usize, Option<usize>)>,
    pub plan_tool: PlanTool,
    pub luminaires: Vec<LuminaireInstance>,
    pub grid: CalcGrid,
    pub result: Option<GridResult>,
    pub direct_avg: f64,
    pub surfaces: Option<SurfaceAverages>,
    /// Wall, ceiling and cylindrical grids and UGR (kept from the last full calculation while dragging).
    pub more: Option<crate::results::MoreResults>,
    /// Light on the room surfaces (direct only when reflected light is off).
    pub solution: Option<Arc<RadiositySolution>>,
    /// Daylight factor, when the room has windows or rooflights.
    pub daylight: Option<crate::openings::DaylightResults>,
    /// Sunlight at the chosen moment, when it is switched on and the room has openings.
    pub sun: Option<crate::sunlight::SunResults>,
    /// Hours of sun over the chosen day, with sunlight.
    pub sun_hours: Option<crate::sunlight::SunHours>,
    /// Sun and daylight over a year, once asked for (it takes a few seconds), and the
    /// calculation running in the background.
    pub year: Option<crate::year::YearResults>,
    pub year_job: Option<crate::year::YearJob>,
    pub year_wanted: bool,
    /// Inputs the year's results should have now (None when the room has no sunlight).
    pub year_key: Option<crate::year::YearKey>,
    /// For repainting when a background calculation ends.
    egui_ctx: Option<egui::Context>,
    /// Electric light of the whole floor, when the room has doors to other rooms or the
    /// 3D view shows the whole floor.
    pub floor: Option<crate::floor::FloorResult>,
    /// Doors of the room on screen with no room found behind their wall (opening indices),
    /// and how many doors join it to another room.
    pub unmatched_doors: Vec<usize>,
    pub joined_doors: usize,
    /// Daylight reaches the room: through its own windows or rooflights, or through doors
    /// from other rooms' windows.
    pub daylight_in: bool,
    /// The emergency lighting check, when the room asks for it.
    pub emergency: Option<crate::emergency::EmergencyResults>,
    /// The obtrusive light check of an outdoor site.
    pub site: Option<crate::site::SiteResults>,
    /// The escape route being drawn on the plan.
    pub route_draft: Vec<DVec2>,
    /// Prepared scenes of the other rooms of the floor, by room index.
    floor_cache: std::collections::HashMap<usize, (Scene, Arc<Prepared>)>,
    /// Clock time while the sun is played through the day (not saved, not undone).
    pub sun_play: Option<f64>,
    sun_play_last: f64,
    /// What the plan and 3D views show.
    pub layer: Layer,
    /// Window or rooflight whose editor should open.
    pub open_opening: Option<usize>,
    pub open_obstruction: Option<usize>,
    /// Patches and form factors of the last scene, reused while only luminaires change.
    prepared: Option<(Scene, Arc<Prepared>)>,
    /// Inputs of the last daylight calculation.
    daylight_key: Option<(Scene, calc::daylight::DaylightSettings, [f64; 3], Option<crate::floor::FloorKey>)>,
    /// Inputs of the last sunlight calculation.
    sun_key: Option<SunKey>,
    /// Inputs of the last hours-of-sun calculation (the sun settings without the time and sky).
    sun_hours_key: Option<(Scene, crate::sunlight::SunInputs, [f64; 3], Option<crate::floor::FloorKey>)>,
    /// The floor around the room for the year, when daylight comes through doors.
    year_floor: Option<Arc<crate::floor::YearFloor>>,
    pub view3d: View3d,
    pub tab: Tab,
    pub calc_ms: f64,
    /// How result grids are shown (false colours, iso-lines, values); saved with the project.
    pub display: crate::display::Display,
    /// The grid with one more luminaire under the pointer, while placing (see plan::place_preview).
    pub place_preview: Option<(crate::plan::PreviewKey, Arc<calc::GridResult>)>,
    /// Floor outline actually used for the calculation (anticlockwise).
    pub outline: Vec<DVec2>,
    pub floor_area: f64,
    pub outline_error: Option<String>,
    /// Furniture item whose editor should open (set by clicking it on the plan).
    pub open_furniture: Option<usize>,
    /// Furniture item being dragged on the plan.
    pub dragging: Option<DragTarget>,
    /// Task area or grid whose editor should open.
    pub open_area: Option<usize>,
    /// Corners of a task area being drawn on the plan.
    pub area_draft: Option<(DVec2, DVec2)>,
    /// Snapping and alignment while placing luminaires.
    pub snap: crate::snap::SnapSettings,
    /// Luminaire position minus pointer position when a drag started.
    pub drag_offset: DVec2,
    /// Selected individually placed luminaires (group, point).
    pub selection: Vec<crate::selection::Pick>,
    /// Start positions of the selection when a drag began.
    pub drag_start: Vec<(crate::selection::Pick, crate::groups::Point)>,
    /// Corners of the selection box being dragged on the plan.
    pub select_box: Option<(DVec2, DVec2)>,
    /// Room corners clicked so far with the Room-from-plan tool.
    pub trace: Vec<DVec2>,
    /// Plan view zoom (1 = fit) and the world point at the view's centre (None = fit).
    pub plan_zoom: f64,
    pub plan_centre: Option<DVec2>,
    /// The plan view was framed on the whole floor plan (Room-from-plan tool) last frame.
    pub plan_framed_underlay: bool,
    /// Luminaires set above the ceiling and placed at it, in the last calculation.
    pub lowered: usize,
    project_path: Option<PathBuf>,
    title: String,
    pub(crate) log: Vec<(bool, String)>,
    /// Inputs of the last calculation, and whether it was a quick draft (while dragging).
    last_inputs: Option<(Room, Vec<LuminaireGroup>, bool)>,
    show_about: bool,
    pub history: History,
    /// An action waiting on the "Save changes?" dialog.
    leaving: Option<Leave>,
    /// Why the last save from that dialog failed.
    unsaved_error: Option<String>,
    /// The user has agreed to close (saved or discarded changes).
    close_confirmed: bool,
}

/// Actions that replace or close the current project.
#[derive(Clone, Debug)]
enum Leave {
    New,
    Open(PathBuf),
    OpenDialog,
    Close,
}

impl RGLightApp {
    pub fn with_files(files: Vec<PathBuf>) -> Self {
        let room = Room::default();
        let mut app = Self {
            library: Vec::new(),
            selected: None,
            database: Default::default(),
            quick: Default::default(),
            grid: CalcGrid::horizontal(room.length, room.width, room.workplane, room.margin, room.spacing),
            room,
            groups: Vec::new(),
            rooms: vec![RoomEntry::default()],
            active_room: 0,
            active_group: None,
            open_group: None,
            luminaire_source: Vec::new(),
            more: None,
            open_area: None,
            area_draft: None,
            snap: crate::snap::SnapSettings::default(),
            drag_offset: DVec2::ZERO,
            selection: Vec::new(),
            drag_start: Vec::new(),
            select_box: None,
            trace: Vec::new(),
            plan_zoom: 1.0,
            plan_centre: None,
            plan_framed_underlay: false,
            lowered: 0,
            plan_tool: PlanTool::Select,
            luminaires: Vec::new(),
            result: None,
            direct_avg: 0.0,
            surfaces: None,
            solution: None,
            daylight: None,
            sun: None,
            sun_hours: None,
            year: None,
            year_job: None,
            year_wanted: false,
            year_key: None,
            egui_ctx: None,
            floor: None,
            floor_cache: Default::default(),
            unmatched_doors: Vec::new(),
            joined_doors: 0,
            daylight_in: false,
            emergency: None,
            site: None,
            route_draft: Vec::new(),
            sun_play: None,
            sun_play_last: 0.0,
            layer: Layer::Electric,
            open_opening: None,
            open_obstruction: None,
            prepared: None,
            daylight_key: None,
            sun_key: None,
            sun_hours_key: None,
            year_floor: None,
            view3d: View3d::default(),
            tab: Tab::Plan,
            calc_ms: 0.0,
            display: Default::default(),
            place_preview: None,
            outline: Vec::new(),
            floor_area: 0.0,
            outline_error: None,
            open_furniture: None,
            dragging: None,
            project_path: None,
            title: String::new(),
            log: Vec::new(),
            last_inputs: None,
            show_about: false,
            history: History::default(),
            leaving: None,
            unsaved_error: None,
            close_confirmed: false,
        };
        let (projects, files): (Vec<_>, Vec<_>) = files.into_iter().partition(|p| is_project(p));
        if let Some(p) = projects.into_iter().next() {
            app.open_project(&p);
        }
        app.import(files);
        // Unsaved only if luminaire files were imported into a new project.
        let saved = app.project_path.is_some() || app.library.is_empty();
        app.history.reset(app.snapshot(), saved);
        app
    }

    fn new_project(&mut self) {
        self.library.clear();
        self.selected = None;
        self.room = Room::default();
        self.groups.clear();
        self.rooms = vec![RoomEntry::default()];
        self.active_room = 0;
        self.active_group = None;
        self.plan_tool = PlanTool::Select;
        self.project_path = None;
        self.last_inputs = None;
        self.dragging = None;
        self.area_draft = None;
        self.selection.clear();
        self.select_box = None;
        self.trace.clear();
        self.plan_zoom = 1.0;
        self.plan_centre = None;
        self.open_group = None;
        self.open_furniture = None;
        self.open_area = None;
        self.open_opening = None;
        self.open_obstruction = None;
        self.layer = Layer::Electric;
        // An empty new project has nothing to save.
        self.history.reset(self.snapshot(), true);
        self.log.push((true, "New project".into()));
    }

    /// The project as on screen, for the undo history.
    pub fn live(&self) -> Live<'_> {
        live!(self)
    }

    pub fn snapshot(&self) -> Snapshot {
        self.live().snapshot()
    }

    /// Every room with the one being edited brought up to date.
    pub fn rooms_synced(&self) -> Vec<RoomEntry> {
        let mut rooms = self.rooms.clone();
        if let Some(e) = rooms.get_mut(self.active_room) {
            e.room = self.room.clone();
            e.groups = self.groups.clone();
        }
        rooms
    }

    /// Remove luminaire type `i` from the library; groups in every room that used it
    /// are left without a type.
    pub fn remove_library_entry(&mut self, i: usize) {
        if i >= self.library.len() {
            return;
        }
        self.library.remove(i);
        let fix = |sel: &mut Option<usize>| {
            *sel = match *sel {
                Some(s) if s == i => None,
                Some(s) if s > i => Some(s - 1),
                other => other,
            }
        };
        fix(&mut self.selected);
        for g in self.groups.iter_mut().chain(self.rooms.iter_mut().flat_map(|e| e.groups.iter_mut())) {
            fix(&mut g.luminaire);
        }
    }

    /// The other rooms taken from the same floor plan, as (name, outline) in this
    /// room's coordinates, so the plan can show them around this one.
    pub fn other_rooms_on_plan(&self) -> Vec<(String, Vec<DVec2>)> {
        let Some(u) = &self.room.underlay else { return Vec::new() };
        self.rooms
            .iter()
            .enumerate()
            .filter(|(k, _)| *k != self.active_room)
            .filter_map(|(_, e)| {
                let v = e.room.underlay.as_ref().filter(|v| v.data == u.data && v.unit == u.unit)?;
                let shift = DVec2::new(u.offset[0] - v.offset[0], u.offset[1] - v.offset[1]);
                let outline = crate::room::outline(&e.room).ok()?;
                Some((e.name.clone(), outline.into_iter().map(|p| p + shift).collect()))
            })
            .collect()
    }

    pub fn room_name(&self) -> &str {
        self.rooms.get(self.active_room).map_or("Room", |e| e.name.as_str())
    }

    /// Edit room `k` instead of the current one.
    pub fn switch_room(&mut self, k: usize) {
        if k == self.active_room || k >= self.rooms.len() {
            return;
        }
        self.swap_room(k);
        self.room_changed();
    }

    /// Clear what belongs to the room that was on screen.
    fn room_changed(&mut self) {
        self.active_group = (!self.groups.is_empty()).then_some(0);
        self.open_group = None;
        self.open_furniture = None;
        self.open_area = None;
        self.open_opening = None;
        self.open_obstruction = None;
        self.dragging = None;
        self.area_draft = None;
        self.selection.clear();
        self.select_box = None;
        self.trace.clear();
        self.plan_zoom = 1.0;
        self.plan_centre = None;
        if self.plan_tool == PlanTool::Trace && self.room.underlay.is_none() {
            self.plan_tool = PlanTool::Select;
        }
    }

    /// A name not used by any room yet: "Room 2", "Room 3", …
    fn new_room_name(&self, base: &str) -> String {
        (1..).map(|n| if n == 1 && base != "Room" { base.to_string() } else { format!("{base} {n}") })
            .find(|name| self.rooms.iter().all(|e| &e.name != name))
            .unwrap()
    }

    /// Add a room with the current room's height, surfaces, requirements and floor plan,
    /// and one array of the current luminaire type, then edit it. With a floor plan, the
    /// Room-from-plan tool starts so the room can be picked from the drawing.
    pub fn add_room(&mut self) {
        let r = &self.room;
        let room = Room {
            height: r.height,
            workplane: r.workplane,
            margin: r.margin,
            auto_spacing: r.auto_spacing,
            spacing: r.spacing,
            maintenance_factor: r.maintenance_factor,
            ceiling_reflectance: r.ceiling_reflectance,
            wall_reflectance: r.wall_reflectance,
            floor_reflectance: r.floor_reflectance,
            interreflections: r.interreflections,
            task: r.task.clone(),
            custom_requirement: r.custom_requirement,
            ra: r.ra,
            standing: r.standing,
            daylight: r.daylight,
            sun: r.sun.clone(),
            underlay: r.underlay.clone(),
            ..Room::default()
        };
        let luminaire = self.active_group.and_then(|g| self.groups.get(g)).and_then(|g| g.luminaire).or(self.selected);
        let groups = match luminaire {
            Some(l) => vec![LuminaireGroup::array("Array 1", Some(l), room.height)],
            None => Vec::new(),
        };
        let name = self.new_room_name("Room");
        self.rooms.push(RoomEntry { name: name.clone(), room, groups });
        self.switch_room(self.rooms.len() - 1);
        if self.room.underlay.is_some() {
            self.tab = Tab::Plan;
            self.plan_tool = PlanTool::Trace;
            self.log.push((true, format!("Added {name}: click inside its outline on the floor plan, or click its corners")));
        } else {
            self.log.push((true, format!("Added {name}")));
        }
    }

    pub fn duplicate_room(&mut self) {
        let name = self.new_room_name(&format!("{} copy", self.room_name()));
        self.rooms.push(RoomEntry { name: name.clone(), room: self.room.clone(), groups: self.groups.clone() });
        self.switch_room(self.rooms.len() - 1);
        self.log.push((true, format!("Added {name}, a copy of the room")));
    }

    /// Remove the room being edited (not the last one) and edit its neighbour.
    pub fn delete_room(&mut self) {
        if self.rooms.len() < 2 {
            return;
        }
        let a = self.active_room;
        let name = self.rooms.remove(a).name;
        let k = a.min(self.rooms.len() - 1);
        self.room = self.rooms[k].room.clone();
        self.groups = self.rooms[k].groups.clone();
        self.active_room = k;
        self.room_changed();
        self.log.push((true, format!("Removed {name}")));
    }

    /// Put back a state from the undo history.
    fn restore(&mut self, s: Snapshot) {
        let other_room = s.active != self.active_room;
        self.room = s.room;
        self.groups = s.groups;
        self.library = s.library;
        self.rooms = s.rooms;
        self.active_room = s.active.min(self.rooms.len().saturating_sub(1));
        if other_room {
            self.trace.clear();
            self.plan_zoom = 1.0;
            self.plan_centre = None;
        }
        let clamp = |v: Option<usize>, n: usize| v.filter(|&i| i < n);
        self.selected = clamp(self.selected, self.library.len()).or((!self.library.is_empty()).then_some(0));
        self.active_group = clamp(self.active_group, self.groups.len()).or((!self.groups.is_empty()).then_some(0));
        self.open_group = None;
        self.open_furniture = None;
        self.open_area = None;
        self.open_opening = None;
        self.open_obstruction = None;
        self.dragging = None;
        self.area_draft = None;
        self.selection.clear();
        self.select_box = None;
    }

    pub fn undo(&mut self) {
        if let Some(s) = self.history.undo(&live!(self)) {
            self.restore(s);
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.history.redo(&live!(self)) {
            self.restore(s);
        }
    }

    /// Record the state on screen in the undo history (see `History::track`).
    pub fn track_history(&mut self, busy: bool) {
        self.history.track(&live!(self), busy);
    }

    pub fn is_modified(&self) -> bool {
        self.history.is_modified(&self.live())
    }

    fn open_project(&mut self, path: &Path) {
        let project = match ProjectFile::load(path) {
            Ok(p) => p,
            Err(e) => {
                self.log.push((false, format!("{}: {e}", file_name(path))));
                return;
            }
        };
        self.new_project();
        self.log.pop();
        for emb in &project.luminaires {
            match emb.parse() {
                Ok(p) => self.library.push(Arc::new(LibraryEntry {
                    path: PathBuf::from(&emb.file_name),
                    photometry: Arc::new(p),
                    text: emb.text.clone(),
                })),
                Err(e) => self.log.push((false, e)),
            }
        }
        let mut project = project;
        self.rooms = project.take_rooms();
        for g in self.rooms.iter_mut().flat_map(|e| e.groups.iter_mut()) {
            if g.luminaire.is_some_and(|i| i >= self.library.len()) {
                g.luminaire = None;
            }
        }
        if self.rooms.is_empty() {
            self.rooms.push(RoomEntry::default());
        }
        self.active_room = project.active.min(self.rooms.len() - 1);
        self.display = project.display.clone();
        self.room = self.rooms[self.active_room].room.clone();
        self.groups = self.rooms[self.active_room].groups.clone();
        self.active_group = (!self.groups.is_empty()).then_some(0);
        self.selected = self.groups.iter().find_map(|g| g.luminaire).or((!self.library.is_empty()).then_some(0));
        self.project_path = Some(path.to_path_buf());
        self.history.reset(self.snapshot(), true);
        self.log.push((true, format!("Opened {}", file_name(path))));
    }

    /// Save, asking for a file name when needed. True when the project was written.
    fn save_project(&mut self, save_as: bool) -> bool {
        let path = match (&self.project_path, save_as) {
            (Some(p), false) => p.clone(),
            _ => {
                let Some(mut p) = rfd::FileDialog::new()
                    .set_title("Save project")
                    .add_filter("RGLight project", &[EXTENSION])
                    .set_file_name(format!("project.{EXTENSION}"))
                    .save_file()
                else {
                    return false;
                };
                if p.extension().is_none() {
                    p.set_extension(EXTENSION);
                }
                p
            }
        };
        match self.write_project(&path) {
            Ok(()) => {
                self.history.mark_saved(&live!(self));
                self.log.push((true, format!("Saved {}", file_name(&path))));
                self.project_path = Some(path);
                self.unsaved_error = None;
                true
            }
            Err(e) => {
                let msg = format!("Could not save {}: {e}", file_name(&path));
                self.unsaved_error = Some(msg.clone());
                self.log.push((false, msg));
                false
            }
        }
    }

    /// Write the whole project, every room included, to `path`.
    pub fn write_project(&self, path: &Path) -> Result<(), String> {
        let luminaires = self
            .library
            .iter()
            .map(|e| EmbeddedPhotometry::new(file_name(&e.path), e.photometry.format, e.text.clone()))
            .collect();
        let mut project = ProjectFile::new(self.rooms_synced(), self.active_room, luminaires);
        project.display = self.display.clone();
        project.save(path)
    }

    /// Do something that replaces or closes the project, first asking about
    /// unsaved changes if there are any.
    fn request(&mut self, action: Leave) {
        if self.is_modified() {
            self.unsaved_error = None;
            self.leaving = Some(action);
        } else {
            self.leave(action);
        }
    }

    fn leave(&mut self, action: Leave) {
        match action {
            Leave::New => self.new_project(),
            Leave::Open(p) => self.open_project(&p),
            Leave::OpenDialog => {
                if let Some(p) = rfd::FileDialog::new().add_filter("RGLight project", &[EXTENSION, OLD_EXTENSION]).pick_file() {
                    self.open_project(&p);
                }
            }
            Leave::Close => self.close_confirmed = true,
        }
    }

    /// The "Save changes?" dialog shown while an action waits on unsaved changes.
    fn unsaved_dialog(&mut self, ctx: &egui::Context) {
        let Some(action) = self.leaving.clone() else {
            return;
        };
        let name = self.project_path.as_deref().map(file_name).unwrap_or_else(|| "Untitled".into());
        let what = match action {
            Leave::Close => "before closing",
            Leave::New => "before starting a new project",
            Leave::Open(_) | Leave::OpenDialog => "before opening another project",
        };
        let mut choice = None;
        let modal = egui::Modal::new(egui::Id::unique("unsaved_changes")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading("Unsaved changes");
            ui.label(format!("Do you want to save the changes to {name} {what}?"));
            ui.label(RichText::new("If you don't save, your changes will be lost.").weak());
            if let Some(e) = &self.unsaved_error {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button("Save").clicked() {
                    choice = Some(1);
                }
                if ui.button("Don't save").clicked() {
                    choice = Some(2);
                }
                if ui.button("Cancel").clicked() {
                    choice = Some(0);
                }
            });
        });
        if modal.should_close() && choice.is_none() {
            choice = Some(0); // Escape or a click outside
        }
        match choice {
            Some(1) => {
                if self.save_project(false) {
                    self.leaving = None;
                    self.leave(action);
                }
            }
            Some(2) => {
                self.leaving = None;
                self.leave(action);
            }
            Some(_) => self.leaving = None,
            None => {}
        }
    }

    /// Import any number of photometric files. Every file the parser can read
    /// is accepted; problems are reported, never silently dropped.
    pub fn import(&mut self, paths: impl IntoIterator<Item = PathBuf>) {
        for path in paths {
            if path.is_dir() {
                let mut found: Vec<PathBuf> = std::fs::read_dir(&path)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| is_photometric(p))
                    .collect();
                found.sort();
                self.import(found);
                continue;
            }
            if is_project(&path) {
                self.request(Leave::Open(path));
                continue;
            }
            if is_dxf(&path) {
                self.import_dxf(&path);
                continue;
            }
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("epw")) {
                crate::year::import_weather(self, &path);
                continue;
            }
            match read_photometry(&path) {
                Ok((p, text)) => {
                    let name = file_name(&path);
                    let msg = if p.warnings.is_empty() {
                        format!("Imported {name}")
                    } else {
                        format!("Imported {name} with {} warning(s)", p.warnings.len())
                    };
                    self.log.push((true, msg));
                    if self.database.mirror
                        && let Some(db) = self.database.db()
                        && db.index.keep_project_imports
                        && let Ok(Some(_)) = db.add_parsed(&name, &text, p.clone())
                    {
                        let _ = db.save();
                    }
                    self.add_to_library(path, Arc::new(p), text);
                }
                Err(e) => self.log.push((false, format!("{}: {e}", file_name(&path)))),
            }
        }
    }

    /// Puts a luminaire in the project (or picks it, if the same file is already there).
    /// The first one gets a starting array; groups without a luminaire take it too.
    fn add_to_library(&mut self, path: PathBuf, photometry: Arc<Photometry>, text: String) -> usize {
        let print = crate::database::fingerprint(&text);
        let idx = match self.library.iter().position(|e| crate::database::fingerprint(&e.text) == print) {
            Some(i) => i,
            None => {
                self.library.push(Arc::new(LibraryEntry { path, photometry, text }));
                self.library.len() - 1
            }
        };
        self.selected = Some(idx);
        if self.groups.is_empty() {
            self.groups.push(LuminaireGroup::array("Array 1", Some(idx), self.room.height));
            self.active_group = Some(0);
        } else {
            for g in self.groups.iter_mut().filter(|g| g.luminaire.is_none()) {
                g.luminaire = Some(idx);
            }
        }
        idx
    }

    /// Puts a luminaire from the database in the project.
    pub fn use_from_database(&mut self, id: &str) {
        let Some(db) = self.database.db() else { return };
        let loaded = db.load(id);
        let name = db.get(id).map(|e| e.name()).unwrap_or_default();
        match loaded {
            Ok((p, text, path)) => {
                if let Some(e) = db.get_mut(id) {
                    e.last_used = Some(chrono::Utc::now().timestamp());
                }
                let _ = db.save();
                let before = self.library.len();
                self.add_to_library(path, p, text);
                let msg = if self.library.len() > before {
                    format!("Added {name} from the database")
                } else {
                    format!("{name} is already in the project")
                };
                self.database.message = Some((true, msg.clone()));
                self.log.push((true, msg));
            }
            Err(e) => self.database.message = Some((false, format!("{name}: {e}"))),
        }
    }

    /// Run the full calculation now, whatever changed (used before exporting and in tests).
    pub fn recalculate_now(&mut self) {
        self.last_inputs = None;
        self.recalculate_if_needed();
    }

    /// The project's name: its file name without extension, or "Untitled project".
    pub fn project_name(&self) -> String {
        self.project_path
            .as_deref()
            .and_then(|p| p.file_stem())
            .map_or("Untitled project".into(), |s| s.to_string_lossy().into_owned())
    }

    /// Ask where to save, then write the PDF report.
    fn export_report(&mut self) {
        self.recalculate_now();
        if self.year_wanted {
            self.calculate_year_now();
        }
        let name = self.project_name();
        let Some(mut path) = rfd::FileDialog::new()
            .set_title("Export PDF report")
            .add_filter("PDF", &["pdf"])
            .set_file_name(format!("{name}.pdf"))
            .save_file()
        else {
            return;
        };
        if path.extension().is_none() {
            path.set_extension("pdf");
        }
        let result = self.report_pdf(&name, &crate::report::today())
            .and_then(|bytes| std::fs::write(&path, bytes).map_err(|e| e.to_string()));
        match result {
            Ok(()) => self.log.push((true, format!("Saved report {}", file_name(&path)))),
            Err(e) => self.log.push((false, format!("Could not save the report: {e}"))),
        }
    }

    /// The PDF report of every room. With several rooms, each one is calculated in turn
    /// and the room being edited is put back afterwards, view and selection included.
    pub fn report_pdf(&mut self, name: &str, date: &str) -> Result<Vec<u8>, String> {
        if self.rooms.len() < 2 {
            return crate::report::build(self, name, date);
        }
        let keep = self.active_room;
        let view = (self.plan_zoom, self.plan_centre, self.active_group, self.selection.clone());
        let mut b = crate::report::Builder::new(name);
        for k in 0..self.rooms.len() {
            self.swap_room(k);
            self.recalculate_now();
            if self.year_wanted {
                self.calculate_year_now();
            }
            let room_name = self.rooms[k].name.clone();
            b.add_room(self, Some(&room_name));
        }
        self.swap_room(keep);
        self.recalculate_now();
        (self.plan_zoom, self.plan_centre, self.active_group, self.selection) = view;
        crate::report::to_pdf_bytes(&b.finish(self, name, date), name)
    }

    /// Put room `k` on screen without resetting the view (for the report).
    pub(crate) fn swap_room(&mut self, k: usize) {
        if k == self.active_room || k >= self.rooms.len() {
            return;
        }
        let a = self.active_room;
        self.rooms[a].room = std::mem::take(&mut self.room);
        self.rooms[a].groups = std::mem::take(&mut self.groups);
        self.room = self.rooms[k].room.clone();
        self.groups = self.rooms[k].groups.clone();
        self.active_room = k;
    }

    /// Play and stop buttons that move the sun through the day on the views. Playing
    /// changes only what is shown: the project keeps its time.
    fn sun_play_controls(&mut self, ui: &mut egui::Ui) {
        let Some((rise, set)) = self.room.sun.sunrise_sunset() else {
            self.sun_play = None;
            return;
        };
        ui.horizontal(|ui| {
            match self.sun_play {
                None => {
                    if ui.button("Play the day").on_hover_text("Move the sun from sunrise to sunset on the plan and in 3D").clicked() {
                        self.sun_play = Some(rise);
                        self.layer = Layer::Sunlight;
                    }
                }
                Some(h) => {
                    if ui.button("Stop").clicked() {
                        self.sun_play = None;
                    }
                    ui.label(RichText::new(crate::sunlight::clock(h)).monospace().strong());
                    if ui.small_button("Keep this time").on_hover_text("Set the project's time to this one").clicked() {
                        self.room.sun.hour = (h * 12.0).round() / 12.0;
                        self.sun_play = None;
                    }
                }
            }
        });
        // Advance by 10 minutes once the last frame's calculation is shown, at most 8 times a second.
        if let Some(h) = self.sun_play {
            let now = ui.input(|i| i.time);
            if now - self.sun_play_last >= 0.12 {
                self.sun_play_last = now;
                let next = h + 10.0 / 60.0;
                self.sun_play = Some(if next > set { rise } else { next });
            }
            ui.ctx().request_repaint();
        }
    }

    fn recalculate_if_needed(&mut self) {
        // While furniture is being dragged, a coarser draft keeps the view responsive;
        // the full calculation runs when the drag ends.
        // Moving furniture or openings changes the room, so it uses fewer patches;
        // moving luminaires reuses the room's form factors at full resolution.
        let draft = self.dragging.is_some();
        let coarse = matches!(self.dragging, Some(DragTarget::Furniture(_) | DragTarget::Opening(_) | DragTarget::Obstruction(_)));
        // While the sun is played through the day, its time replaces the room's.
        let mut shown_room = self.room.clone();
        if let Some(h) = self.sun_play {
            shown_room.sun.hour = h;
        }
        let inputs = (shown_room, self.groups.clone(), draft);
        if self.last_inputs.as_ref() == Some(&inputs) {
            return;
        }
        let room = &inputs.0;
        let outline = match crate::room::outline(room) {
            Ok(o) => {
                self.outline_error = None;
                o
            }
            Err(e) => {
                self.outline_error = Some(e);
                // Keep the last good outline (or a plain rectangle) so the view stays useful.
                if self.outline.len() >= 3 {
                    self.outline.clone()
                } else {
                    geometry::normalise(&[
                        DVec2::ZERO,
                        DVec2::new(room.length, 0.0),
                        DVec2::new(room.length, room.width),
                        DVec2::new(0.0, room.width),
                    ])
                }
            }
        };
        let (grid, margin, spacing) = workplane_grid(room, &outline);
        self.grid = grid;
        // Luminaires are never above the ceiling; those set higher are put at it.
        let ceiling = crate::room::ceiling(room, &outline);
        let built = crate::floor::luminaires(room, &self.groups, &outline, &self.library);
        (self.luminaires, self.luminaire_source, self.lowered) = (built.luminaires, built.sources, built.lowered);
        // An outdoor site: direct light on the ground and the property line, nothing else.
        if room.outdoor {
            let started = std::time::Instant::now();
            self.floor_area = geometry::signed_area(&outline).abs();
            let result = compute_grid_total(&self.luminaires, &self.grid, room.maintenance_factor, None);
            self.direct_avg = result.stats.avg;
            self.result = Some(result);
            self.site = crate::site::compute(room, &outline, &self.luminaires, &self.luminaire_source, &self.groups);
            self.clear_indoor_results();
            self.outline = outline;
            self.calc_ms = started.elapsed().as_secs_f64() * 1000.0;
            self.last_inputs = Some(inputs);
            return;
        }
        self.site = None;
        // The other rooms of the floor plan, and the doors between them.
        let floor_plan = crate::floor::plan(self, room, &outline);
        let doors: Vec<usize> = (0..room.openings.len()).filter(|&k| !room.openings[k].lets_daylight_in()).collect();
        (self.unmatched_doors, self.joined_doors) = match &floor_plan {
            Some(f) => (
                f.doors.unmatched.iter().filter(|u| u.0 == f.active).map(|u| u.1).collect(),
                f.doors.links.iter().filter(|l| l.a.0 == f.active || l.b.0 == f.active).count(),
            ),
            None => (doors, 0),
        };
        self.floor_area = geometry::signed_area(&outline).abs();
        let started = std::time::Instant::now();
        let mf = room.maintenance_factor;
        // Only the time of day changed (the sun being played): the electric light stays.
        let only_time = self.last_inputs.as_ref().is_some_and(|(r, g, d)| {
            let mut same = r.clone();
            same.sun.hour = room.sun.hour;
            *d == draft && g == &self.groups && same == *room && self.result.is_some()
        });
        if !only_time {
            self.result = None;
            self.surfaces = None;
            if !draft {
                self.more = None;
            }
            self.solution = None;
        }
        let mut scene = crate::floor::scene(room, &outline, coarse);
        // Doors entered in the rooms next door open into this room too.
        if let Some(f) = &floor_plan {
            scene.openings.extend(f.doors.extra[f.active].iter().cloned());
        }
        // Daylight from other rooms' windows through doors.
        let borrowed = floor_plan.as_ref().is_some_and(|f| f.active_linked() && crate::floor::daylight_reaches(f));
        let daylight_in = room.daylight_openings() || borrowed;
        self.daylight_in = daylight_in;
        // The whole floor is calculated when light passes to or from another room, or the
        // 3D view shows the whole floor (not while dragging: the room alone keeps it quick).
        let floor_plan = floor_plan.filter(|f| !draft && (f.active_linked() || self.view3d.whole_floor));
        let prepared = if self.luminaires.is_empty() && room.openings.is_empty() && floor_plan.is_none() {
            None
        } else {
            match &self.prepared {
                Some((s, p)) if *s == scene => Some(p.clone()),
                _ => {
                    let p = Arc::new(radiosity::prepare(&scene));
                    self.prepared = Some((scene.clone(), p.clone()));
                    Some(p)
                }
            }
        };
        let floor_rooms = match (&floor_plan, &prepared) {
            (Some(f), Some(p)) => Some(crate::floor::prepare_rooms(f, (&scene, p), &mut self.floor_cache)),
            _ => None,
        };
        // Daylight through doors, with the whole floor: (plan, rooms, what it depends on).
        let floor_daylight = match (&floor_plan, &floor_rooms) {
            (Some(f), Some(r)) if borrowed => Some((f, r, crate::floor::daylight_key(f, r))),
            _ => None,
        };
        // While dragging, daylight that comes through doors is not recalculated.
        let keep_daylight = borrowed && floor_daylight.is_none();
        // Outside obstructions matter only to daylight: added after the room's preparation.
        scene.obstructions = room.obstructions.iter().map(crate::obstructions::ObstructionItem::to_calc).collect();
        // Daylight does not depend on the luminaires: keep it while only they change.
        if !daylight_in {
            self.daylight = None;
            self.daylight_key = None;
        } else if let Some(prepared) = prepared.as_ref().filter(|_| !keep_daylight) {
            let settings = room.daylight.to_calc();
            let key = (scene.clone(), settings, [room.workplane, margin, spacing], floor_daylight.as_ref().map(|d| d.2.clone()));
            if self.daylight.is_none() || self.daylight_key.as_ref() != Some(&key) {
                let sol = Arc::new(match &floor_daylight {
                    Some((f, r, _)) => {
                        let (fd, mut daylights) = crate::floor::daylight_factor(f, r, settings);
                        let a = f.active;
                        calc::daylight::DaylightSolution { radiosity: fd.rooms[a].clone(), daylight: daylights.swap_remove(a), borrowed: fd.borrowed[a].clone() }
                    }
                    None => calc::daylight::solve(&scene, prepared, settings, 1e-4),
                });
                let grid = calc::daylight::compute_grid(&self.grid, &sol);
                self.daylight = Some(crate::openings::DaylightResults::new(sol, grid));
                self.daylight_key = Some(key);
            }
        }
        // Sunlight at one moment: also independent of the luminaires.
        let moment = room.sun.moment(room.daylight.ground_reflectance);
        match &prepared {
            _ if keep_daylight && room.sun.enabled => {}
            Some(prepared) if room.sun.enabled && daylight_in => {
                let key = (scene.clone(), moment, room.sun.blinds, [room.workplane, margin, spacing], floor_daylight.as_ref().map(|d| d.2.clone()));
                if self.sun.is_none() || self.sun_key.as_ref() != Some(&key) {
                    let closed = match room.sun.blinds {
                        crate::sunlight::BlindMode::Open => Vec::new(),
                        crate::sunlight::BlindMode::Closed => calc::daylight::Daylight::new(&scene, Default::default()).with_blinds(),
                        crate::sunlight::BlindMode::Automatic => {
                            let g = &self.grid;
                            let points: Vec<(glam::DVec3, glam::DVec3)> =
                                (0..g.nv).flat_map(|j| (0..g.nu).map(move |i| (i, j))).filter(|&(i, j)| g.is_active(i, j)).map(|(i, j)| (g.point(i, j), g.normal)).collect();
                            calc::daylight::moment_blinds(&scene, prepared, moment, &points)
                        }
                    };
                    let sol = Arc::new(match &floor_daylight {
                        Some((f, r, _)) => {
                            let (fd, mut daylights) = crate::floor::moment(f, r, moment, room.sun.blinds, &closed);
                            let a = f.active;
                            calc::daylight::MomentSolution { radiosity: fd.rooms[a].clone(), daylight: daylights.swap_remove(a), moment, borrowed: fd.borrowed[a].clone() }
                        }
                        None => calc::daylight::solve_moment_with(&scene, prepared, moment, &closed, 1e-4),
                    });
                    let grid = calc::daylight::compute_moment_grid(&self.grid, &sol);
                    let sun_grid = calc::daylight::compute_sun_grid(&self.grid, &sol);
                    self.sun = Some(crate::sunlight::SunResults::new(sol, grid, &sun_grid, room.sun.position(), closed));
                    self.sun_key = Some(key);
                }
            }
            _ => {
                self.sun = None;
                self.sun_key = None;
            }
        }
        // Hours of sun over the day: independent of the time of day and the sky. The sun
        // through doors from the rooms next door counts too.
        let floor_key = floor_daylight.as_ref().map(|d| d.2.clone());
        match &prepared {
            Some(_) if keep_daylight && self.sun_hours.is_some() => {}
            Some(prepared) if room.sun.enabled && daylight_in => {
                let day = crate::sunlight::SunInputs { hour: 0.0, sky: Default::default(), sky_model: Default::default(), blinds: Default::default(), ..room.sun.clone() };
                let key = (scene.clone(), day, [room.workplane, margin, spacing], floor_key.clone());
                if self.sun_hours.is_none() || self.sun_hours_key.as_ref() != Some(&key) {
                    let daylight = calc::daylight::Daylight::new(&scene, room.daylight.to_calc());
                    let borrowed = floor_daylight.as_ref().map(|(f, r, _)| crate::floor::borrowed_sun(f, r)).unwrap_or_default();
                    self.sun_hours = Some(crate::sunlight::SunHours::new(daylight, borrowed, prepared, &self.grid, &room.sun));
                    self.sun_hours_key = Some(key);
                }
            }
            _ => {
                self.sun_hours = None;
                self.sun_hours_key = None;
            }
        }
        // The year: in the background once asked for, again whenever its inputs change. While
        // dragging, the floor is not prepared: the year's inputs stay as they were.
        if !(keep_daylight && self.year_key.is_some()) {
            self.year_key = match &prepared {
                Some(_) if room.sun.enabled && daylight_in => Some(crate::year::YearKey {
                    scene: scene.clone(),
                    site: calc::annual::Site { latitude: room.sun.latitude, longitude: room.sun.longitude, utc_offset: room.sun.utc_offset, north_deg: room.sun.north_deg },
                    min_altitude_deg: room.sun.min_altitude_deg,
                    inputs: room.sun.annual,
                    ground_reflectance: room.daylight.ground_reflectance,
                    weather: room.sun.weather.clone(),
                    grid: [room.workplane, margin, spacing],
                    floor: floor_key,
                }),
                _ => None,
            };
            self.year_floor = floor_daylight.as_ref().map(|(f, r, _)| Arc::new(crate::floor::YearFloor::new(f, r)));
        }
        match (&prepared, &self.year_key) {
            (Some(prepared), Some(key)) if self.year_wanted && !draft => {
                let done = self.year.as_ref().is_some_and(|y| y.key == *key);
                let running = self.year_job.as_ref().is_some_and(|j| j.key == *key);
                if !done && !running {
                    self.year_job = Some(crate::year::YearJob::start(key.clone(), prepared.clone(), self.grid.clone(), self.year_floor.clone(), self.egui_ctx.clone()));
                }
            }
            (_, None) => {
                self.year = None;
                self.year_job = None;
            }
            _ => {}
        }
        if !only_time {
            self.floor = None;
        }
        let lit = !self.luminaires.is_empty() || floor_plan.as_ref().is_some_and(|f| f.active_linked());
        if !only_time && let (true, Some(prepared)) = (lit, &prepared) {
            let (sol, direct) = match (&floor_plan, &floor_rooms) {
                (Some(f), Some(r)) => {
                    let floor = crate::floor::solve(f, r, &self.luminaires, &self.library);
                    let sol = Arc::new(floor.solution.rooms[floor.active].clone());
                    let direct = calc::floor::compute_grid(&floor.solution, floor.active, &self.luminaires, &self.grid, mf, true);
                    self.floor = Some(floor);
                    (sol, direct)
                }
                _ => {
                    let sol = Arc::new(radiosity::solve_prepared(prepared, &self.luminaires, 1e-4));
                    let direct = compute_grid_direct(&self.luminaires, &self.grid, mf, &sol);
                    (sol, direct)
                }
            };
            self.direct_avg = direct.stats.avg;
            self.solution = Some(sol.clone());
            if !draft {
                self.more = Some(crate::results::compute(crate::results::Inputs {
                    luminaires: &self.luminaires,
                    solution: &sol,
                    outline: &outline,
                    ceiling: &ceiling,
                    margin,
                    spacing,
                    furniture: &scene.furniture,
                    maintenance_factor: mf,
                    eye_height: if room.standing { 1.6 } else { 1.2 },
                    areas: &room.areas,
                }));
            }
            self.result = Some(if room.interreflections {
                self.surfaces = Some(SurfaceAverages {
                    ceiling: sol.average_illuminance(|s| s == radiosity::Surface::Ceiling) * mf,
                    walls: sol.average_illuminance(radiosity::Surface::is_wall) * mf,
                    floor: sol.average_illuminance(|s| s == radiosity::Surface::Floor) * mf,
                });
                match &self.floor {
                    Some(f) => calc::floor::compute_grid(&f.solution, f.active, &self.luminaires, &self.grid, mf, false),
                    None => compute_grid_total(&self.luminaires, &self.grid, mf, Some(&sol)),
                }
            } else {
                direct
            });
        }
        // Emergency lighting: direct light only, so it needs no solve of its own.
        if !only_time {
            let occluders = scene.occluders();
            self.emergency = crate::emergency::compute(crate::emergency::Inputs {
                room,
                outline: &outline,
                groups: &self.groups,
                library: &self.library,
                furniture: &scene.furniture,
                occluders: (!occluders.is_empty()).then_some(&occluders),
                patches: prepared.as_ref().map(|p| p.patches.as_slice()),
                requirement: crate::standards::task(&room.task).map_or(room.custom_requirement, |t| t.requirement),
                spacing,
            });
        }
        self.outline = outline;
        self.calc_ms = started.elapsed().as_secs_f64() * 1000.0;
        self.last_inputs = Some(inputs);
    }

    /// Results that only rooms have, dropped for an outdoor site.
    fn clear_indoor_results(&mut self) {
        self.surfaces = None;
        self.more = None;
        self.solution = None;
        self.daylight = None;
        self.daylight_key = None;
        self.sun = None;
        self.sun_key = None;
        self.sun_hours = None;
        self.sun_hours_key = None;
        self.year = None;
        self.year_job = None;
        self.year_key = None;
        self.year_floor = None;
        self.floor = None;
        self.unmatched_doors.clear();
        self.joined_doors = 0;
        self.daylight_in = false;
        self.emergency = None;
        self.lowered = 0;
    }

    /// Maintained (direct, reflected) illuminance at a point, with shadows.
    pub fn illuminance_at(&self, point: DVec3, normal: DVec3) -> Option<(f64, f64)> {
        let mf = self.room.maintenance_factor;
        if self.room.outdoor {
            return (!self.luminaires.is_empty()).then(|| (calc::direct_illuminance_with(&self.luminaires, point, normal, None) * mf, 0.0));
        }
        let sol = self.solution.as_ref()?;
        // With the floor calculated, luminaires next door shine in through doors too.
        let through = self.floor.as_ref().map_or(0.0, |f| f.solution.through_at(f.active, point, normal));
        let direct = (sol.direct_at(&self.luminaires, point, normal) + through) * mf;
        let reflected = if self.room.interreflections { sol.indirect_at(point, normal) * mf } else { 0.0 };
        Some((direct, reflected))
    }

    /// Daylight factor (sky and ground, reflected) at a point, in %.
    pub fn daylight_at(&self, point: DVec3, normal: DVec3) -> Option<(f64, f64)> {
        let sol = &self.daylight.as_ref()?.solution;
        let reflected = if self.room.interreflections { sol.radiosity.indirect_at(point, normal) } else { 0.0 };
        Some((sol.direct_at(point, normal), reflected))
    }

    /// Add a window for each window drawn along the room's walls in the floor plan,
    /// skipping any that overlap a window already there.
    pub fn find_windows_in_plan(&mut self) {
        let Some(u) = &self.room.underlay else { return };
        let found = u.find_windows(&self.outline);
        let mut added = 0;
        let mut skipped = 0;
        for (wall, s0, s1) in found {
            let overlaps = self.room.openings.iter().any(|o| {
                o.kind == crate::openings::OpeningKind::Window && o.wall == wall && o.offset < s1 - 1e-3 && o.offset + o.width > s0 + 1e-3
            });
            if overlaps {
                skipped += 1;
                continue;
            }
            let mut w = crate::openings::OpeningItem::window(wall, s0);
            w.width = s1 - s0;
            self.room.openings.push(w);
            added += 1;
        }
        let msg = match (added, skipped) {
            (0, 0) => "No windows found along the room's walls. Windows are recognised by a layer or block named like WINDOW, WIN… or GLAZ… \
                       (or FENSTER, FENÊTRE, VENTANA…), drawn within 0.6 m of a wall; check that their layer is shown."
                .to_string(),
            (0, s) => format!("The {s} window(s) in the plan are already in the room."),
            (a, 0) => format!("Added {a} window(s) from the floor plan. A plan has no heights: set each window's sill and height."),
            (a, s) => format!("Added {a} window(s) from the floor plan ({s} already there). A plan has no heights: set each window's sill and height."),
        };
        self.log.push((added > 0 || skipped > 0, msg));
    }

    /// Sunlight at a point (lx): (direct sun, sky and ground, reflected).
    pub fn sunlight_at(&self, point: DVec3, normal: DVec3) -> Option<(f64, f64, f64)> {
        let sol = &self.sun.as_ref()?.solution;
        let reflected = if self.room.interreflections { sol.radiosity.indirect_at(point, normal) } else { 0.0 };
        Some((sol.sun_at(point, normal), sol.sky_at(point, normal), reflected))
    }

    /// Take the year's results when the background calculation has finished; results for
    /// inputs that have since changed are kept only until the new ones arrive.
    pub fn poll_year(&mut self) {
        if let Some(r) = self.year_job.as_ref().and_then(|j| j.take()) {
            self.year_job = None;
            self.year = Some(r);
        }
    }

    /// The year's results match the room as it is now.
    pub fn year_current(&self) -> bool {
        self.year.as_ref().is_some_and(|y| Some(&y.key) == self.year_key.as_ref())
    }

    /// Calculate the year now, waiting for it (for reports and tests).
    pub fn calculate_year_now(&mut self) {
        self.year_wanted = true;
        self.recalculate_now();
        if self.year_current() {
            return;
        }
        let (Some(key), Some((_, prepared))) = (self.year_key.clone(), self.prepared.clone()) else { return };
        self.year_job = None;
        self.year = Some(crate::year::compute(key, &prepared, &self.grid, self.year_floor.as_deref()));
    }

    /// The workplane values of a layer.
    pub fn layer_grid(&self, layer: Layer) -> Option<&calc::GridResult> {
        match layer {
            Layer::Electric => self.result.as_ref(),
            Layer::DaylightFactor => self.daylight.as_ref().map(|d| &d.grid),
            Layer::Sunlight => self.sun.as_ref().map(|s| &s.grid),
            Layer::SunHours => self.sun_hours.as_ref().map(|s| &s.grid),
            Layer::Autonomy => self.year.as_ref().and_then(|y| y.autonomy_grid.as_ref()),
            Layer::SunYear => self.year.as_ref().map(|y| &y.sun_grid),
            Layer::Emergency => self.emergency.as_ref().map(|e| &e.floor),
        }
    }

    /// The calculation grid a layer's values lie on: the emergency check has its own, on the floor.
    pub fn layer_calc_grid(&self, layer: Layer) -> &calc::CalcGrid {
        match (layer, &self.emergency) {
            (Layer::Emergency, Some(e)) => &e.grid,
            _ => &self.grid,
        }
    }

    /// The layer the views show: electric light when the chosen one has no results.
    pub fn shown_layer(&self) -> Layer {
        match self.layer {
            Layer::DaylightFactor if self.daylight.is_some() => Layer::DaylightFactor,
            Layer::Sunlight if self.sun.is_some() => Layer::Sunlight,
            Layer::SunHours if self.sun_hours.is_some() => Layer::SunHours,
            Layer::Autonomy if self.year.as_ref().is_some_and(|y| y.autonomy_grid.is_some()) => Layer::Autonomy,
            Layer::SunYear if self.year.is_some() => Layer::SunYear,
            Layer::Emergency if self.emergency.is_some() => Layer::Emergency,
            _ => Layer::Electric,
        }
    }

    /// Display name of a room surface.
    pub fn surface_name(&self, s: radiosity::Surface) -> String {
        match s {
            radiosity::Surface::Floor => "Floor".into(),
            radiosity::Surface::Ceiling => "Ceiling".into(),
            radiosity::Surface::Wall(k) => format!("Wall {}", k + 1),
            radiosity::Surface::Furniture(k) => {
                self.room.furniture.get(k).map_or("Furniture".into(), |f| format!("{} {}", f.name, k + 1))
            }
            radiosity::Surface::Opening(k) => {
                self.room.openings.get(k).map_or("Window".into(), |o| format!("{} {}", o.name, k + 1))
            }
        }
    }

    /// Reflectance to show a surface with (the user's value, even when reflected light is off).
    pub fn display_reflectance(&self, s: radiosity::Surface) -> f64 {
        match s {
            radiosity::Surface::Floor => self.room.floor_reflectance,
            radiosity::Surface::Ceiling => self.room.ceiling_reflectance,
            radiosity::Surface::Wall(_) => self.room.wall_reflectance,
            radiosity::Surface::Furniture(k) => self.room.furniture.get(k).map_or(0.5, |f| f.reflectance),
            radiosity::Surface::Opening(k) => self.room.openings.get(k).map_or(0.0, |o| o.to_calc().reflectance()),
        }
    }

    fn menu_bar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                if ui.button("New project").clicked() {
                    ui.close();
                    self.request(Leave::New);
                }
                if ui.button("Open project…").clicked() {
                    ui.close();
                    self.request(Leave::OpenDialog);
                }
                if ui.add(egui::Button::new("Save project").shortcut_text(ctx.format_shortcut(&SAVE))).clicked() {
                    ui.close();
                    self.save_project(false);
                }
                if ui.button("Save project as…").clicked() {
                    ui.close();
                    self.save_project(true);
                }
                ui.separator();
                if ui.button("Exit").clicked() {
                    ui.close();
                    self.request(Leave::Close);
                }
                ui.separator();
                if ui.button("Import luminaire files…").clicked() {
                    ui.close();
                    self.pick_files();
                }
                if ui.button("Luminaire database…").clicked() {
                    ui.close();
                    self.database.open = true;
                }
                if ui.button("Import DXF floor plan…").clicked() {
                    ui.close();
                    self.pick_dxf();
                }
                if ui
                    .add_enabled(self.result.is_some() || self.daylight.is_some(), egui::Button::new("Export PDF report…"))
                    .on_disabled_hover_text("Import a luminaire and place it, or add a window, first")
                    .clicked()
                {
                    ui.close();
                    self.export_report();
                }
                ui.separator();
                if ui.button("Import a folder…").clicked() {
                    ui.close();
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.import([dir]);
                    }
                }
            });
            ui.menu_button("Edit", |ui| {
                let undo = match self.history.undo_label() {
                    Some(l) => format!("Undo {l}"),
                    None => "Undo".into(),
                };
                let b = egui::Button::new(undo).shortcut_text(ctx.format_shortcut(&UNDO));
                if ui.add_enabled(self.history.can_undo(), b).clicked() {
                    ui.close();
                    self.undo();
                }
                let redo = match self.history.redo_label() {
                    Some(l) => format!("Redo {l}"),
                    None => "Redo".into(),
                };
                let b = egui::Button::new(redo).shortcut_text(ctx.format_shortcut(if cfg!(target_os = "macos") { &REDO } else { &REDO_ALT }));
                if ui.add_enabled(self.history.can_redo(), b).clicked() {
                    ui.close();
                    self.redo();
                }
            });
            ui.menu_button("Tools", |ui| {
                if ui.button("Quick Calculator…").on_hover_text("How many luminaires a room needs").clicked() {
                    ui.close();
                    let mut q = std::mem::take(&mut self.quick);
                    q.open_from(self);
                    self.quick = q;
                }
                if ui.button("Luminaire database…").clicked() {
                    ui.close();
                    self.database.open = true;
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button("About RGLight").clicked() {
                    ui.close();
                    self.show_about = true;
                }
            });
        });
    }

    /// Keyboard shortcuts. While a text field has focus it keeps Ctrl+Z for its own text.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.text_edit_focused() {
            return;
        }
        let (undo, redo, save) = ctx.input_mut(|i| {
            // Ctrl+Shift+Z must be checked before Ctrl+Z, which also matches it.
            let redo = i.consume_shortcut(&REDO) || i.consume_shortcut(&REDO_ALT);
            (i.consume_shortcut(&UNDO), redo, i.consume_shortcut(&SAVE))
        });
        if undo {
            self.undo();
        }
        if redo {
            self.redo();
        }
        if save {
            self.save_project(false);
        }
    }

    fn pick_dxf(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Import a floor plan")
            .add_filter("CAD drawings (DXF)", &["dxf", "DXF"])
            .pick_file()
        {
            self.import_dxf(&path);
        }
    }

    /// Shows a DXF floor plan behind the plan and switches to taking the room from it.
    fn import_dxf(&mut self, path: &Path) {
        let name = file_name(path);
        let drawing = match std::fs::read(path).map_err(|e| e.to_string()).and_then(|b| cad::read_dxf(&b)) {
            Ok(d) => d,
            Err(e) => {
                self.log.push((false, format!("{name}: {e}")));
                return;
            }
        };
        let (underlay, notes) = crate::underlay::Underlay::from_drawing(name.clone(), &drawing);
        self.log.push((true, format!("Imported floor plan {name}: {} layers, {} points", underlay.data.0.layers.len(), underlay.point_count())));
        for n in notes {
            self.log.push((false, format!("{name}: {n}")));
        }
        self.room.underlay = Some(underlay);
        self.tab = Tab::Plan;
        self.plan_tool = PlanTool::Trace;
        self.trace.clear();
        self.plan_centre = None;
        self.plan_zoom = 1.0;
    }

    fn pick_files(&mut self) {
        if let Some(files) = rfd::FileDialog::new()
            .set_title("Import luminaire photometry")
            .add_filter("Photometric files (IES, EULUMDAT)", &["ies", "IES", "ldt", "LDT", "eul", "EUL"])
            .add_filter("All files", &["*"])
            .pick_files()
        {
            self.import(files);
        }
    }

    fn library_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Luminaires in this project");
        ui.horizontal(|ui| {
            if ui.button("Database…").on_hover_text("Pick from your luminaire database").clicked() {
                self.database.open = true;
            }
            if ui.button("Import files…").clicked() {
                self.pick_files();
            }
        });
        ui.label(RichText::new("or drop .ies / .ldt files here").weak());
        ui.separator();

        let mut remove = None;
        egui::ScrollArea::vertical()
            .id_salt("library")
            .max_height(180.0)
            .show(ui, |ui| {
                if self.library.is_empty() {
                    ui.label(RichText::new("No luminaires yet.").weak());
                }
                for (i, entry) in self.library.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let name = entry.photometry.display_name();
                        if ui.selectable_label(self.selected == Some(i), name).clicked() {
                            self.selected = Some(i);
                        }
                        if ui.small_button("Remove").on_hover_text("Remove from project").clicked() {
                            remove = Some(i);
                        }
                    });
                }
            });
        if let Some(i) = remove {
            self.remove_library_entry(i);
        }

        ui.separator();
        let Some(entry) = self.selected.and_then(|i| self.library.get(i)) else {
            return;
        };
        let p = &entry.photometry;
        egui::ScrollArea::vertical().id_salt("details").show(ui, |ui| {
            ui.label(RichText::new(p.display_name()).strong());
            egui::Grid::new("photometry_facts").num_columns(2).striped(true).show(ui, |ui| {
                let row = |ui: &mut egui::Ui, k: &str, v: String| {
                    ui.label(k);
                    ui.label(v);
                    ui.end_row();
                };
                row(ui, "Manufacturer", p.manufacturer.clone());
                row(ui, "Description", p.luminaire.clone());
                row(ui, "File", file_name(&entry.path));
                row(ui, "Format", match p.format {
                    SourceFormat::Ies => "IES LM-63".into(),
                    SourceFormat::Eulumdat => "EULUMDAT".into(),
                });
                row(ui, "Photometry", format!("{} · {}", type_name(p.photometric_type), symmetry_name(p.symmetry)));
                row(ui, "Angles", format!("{} horizontal × {} vertical", p.h_angles.len(), p.v_angles.len()));
                let flux = p.integrated_flux();
                row(ui, "Luminaire flux", if flux.is_finite() { format!("{flux:.0} lm") } else { "n/a".into() });
                row(ui, "Lamp flux", p.lamp_lumens.map_or("absolute photometry".into(), |l| format!("{l:.0} lm")));
                row(ui, "Max intensity", format!("{:.0} cd", p.max_candela()));
                if let Some(w) = p.input_watts {
                    row(ui, "Input power", format!("{w:.1} W"));
                    if flux.is_finite() && w > 0.0 {
                        row(ui, "Efficacy", format!("{:.0} lm/W", flux / w));
                    }
                }
                row(ui, "Luminous size", format!(
                    "{:.3} × {:.3} × {:.3} m",
                    p.luminous_length_m, p.luminous_width_m, p.luminous_height_m
                ));
            });
            for w in &p.warnings {
                ui.colored_label(Color32::from_rgb(230, 170, 40), format!("⚠ {w}"));
            }
            ui.add_space(6.0);
            crate::polar::polar_plot(ui, p);
            egui::CollapsingHeader::new("All file metadata").show(ui, |ui| {
                for (k, v) in &p.metadata {
                    ui.label(format!("{k}: {v}"));
                }
            });
            ui.horizontal_wrapped(|ui| {
                if let Some(a) = self.active_group
                    && let Some(g) = self.groups.get_mut(a)
                    && g.luminaire != self.selected
                    && ui.button(format!("Use in {}", g.name)).clicked()
                {
                    g.luminaire = self.selected;
                }
                if ui.button("New group with this luminaire").clicked() {
                    let name = format!("Group {}", self.groups.len() + 1);
                    self.groups.push(LuminaireGroup::individual(&name, self.selected, self.room.height));
                    self.active_group = Some(self.groups.len() - 1);
                    self.open_group = self.active_group;
                    self.plan_tool = PlanTool::Place;
                }
            });
        });
    }

    /// The project's rooms: pick the one to edit, rename, add, copy or remove rooms.
    fn rooms_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.strong("Rooms");
            let mut pick = None;
            egui::ComboBox::from_id_salt("room_pick")
                .width(150.0)
                .selected_text(self.room_name().to_string())
                .show_ui(ui, |ui| {
                    for (k, e) in self.rooms.iter().enumerate() {
                        let label = format!("{}  ({}/{})", e.name, k + 1, self.rooms.len());
                        if ui.selectable_label(k == self.active_room, label).clicked() {
                            pick = Some(k);
                        }
                    }
                });
            if let Some(k) = pick {
                self.switch_room(k);
            }
            if ui.button("Add").on_hover_text("A new room with this room's height, surfaces, requirements and floor plan").clicked() {
                self.add_room();
            }
            if ui.button("Copy").on_hover_text("A copy of this room, luminaires included").clicked() {
                self.duplicate_room();
            }
            if ui.add_enabled(self.rooms.len() > 1, egui::Button::new("Remove")).on_hover_text("Remove this room (Ctrl+Z brings it back)").clicked() {
                self.delete_room();
            }
        });
        ui.horizontal(|ui| {
            ui.label("Name");
            let a = self.active_room;
            if let Some(e) = self.rooms.get_mut(a) {
                ui.add(egui::TextEdit::singleline(&mut e.name).desired_width(200.0));
            }
        });
        ui.separator();
    }

    /// Surfaces, furniture, windows and daylight, task areas and emergency lighting: rooms only.
    fn indoor_sections(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.heading("Surfaces");
        ui.checkbox(&mut self.room.interreflections, "Include reflected light");
        ui.add_enabled_ui(self.room.interreflections, |ui| {
            egui::Grid::new("reflectances").num_columns(2).show(ui, |ui| {
                let r = &mut self.room;
                pct(ui, "Ceiling reflectance", &mut r.ceiling_reflectance);
                pct(ui, "Wall reflectance", &mut r.wall_reflectance);
                pct(ui, "Floor reflectance", &mut r.floor_reflectance);
            });
        });

        ui.separator();
        ui.heading("Furniture");
        let (min, max) = bounds(&self.outline);
        let centre = if self.outline.is_empty() { DVec2::new(1.0, 1.0) } else { (min + max) * 0.5 };
        crate::room::furniture_panel(ui, &mut self.room.furniture, &mut self.open_furniture, centre);

        ui.separator();
        ui.heading("Windows and daylight");
        crate::openings::openings_panel(ui, &mut self.room, &self.outline, &mut self.open_opening, centre);
        for &k in &self.unmatched_doors {
            let name = self.room.openings.get(k).map_or("Door".to_string(), |o| format!("{} {}", o.name, k + 1));
            ui.colored_label(
                Color32::from_rgb(230, 170, 40),
                format!("⚠ {name}: no room found behind its wall. Rooms are joined when both were taken from the same floor plan and their walls face each other, at most {:.1} m apart.", crate::floor::MAX_WALL_THICKNESS),
            );
        }
        if self.joined_doors > 0 {
            let s = if self.joined_doors == 1 { "" } else { "s" };
            ui.label(RichText::new(format!("{} door{s} or internal opening{s} join this room to the rooms next door: their light is calculated together.", self.joined_doors)).weak().small());
        }
        if self.daylight_in && !self.room.daylight_openings() {
            ui.label(RichText::new("This room has no windows of its own: its daylight comes through doors and internal glazing from the rooms next door.").weak().small());
        }
        if let Some(d) = &self.daylight {
            let s = &d.grid.stats;
            egui::Grid::new("daylight_results").num_columns(2).striped(true).show(ui, |ui| {
                for (k, v) in [
                    ("Average daylight factor", format!("{:.2} %", s.avg)),
                    ("D min", format!("{:.2} %", s.min)),
                    ("D over half the area", format!("{:.2} %", d.over_half)),
                    ("U₀ = Dmin/Davg", format!("{:.2}", s.u0)),
                ] {
                    ui.label(k);
                    ui.label(RichText::new(v).monospace());
                    ui.end_row();
                }
            });
            let rooflights_only = self.room.openings.iter().filter(|o| o.lets_daylight_in()).all(|o| o.kind == crate::openings::OpeningKind::Rooflight);
            let checks = crate::openings::en17037(&self.room.daylight, d, rooflights_only);
            let met = checks.iter().filter(|c| c.met()).count();
            let colour = if met == checks.len() { Color32::from_rgb(40, 150, 70) } else { Color32::from_rgb(210, 60, 50) };
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("EN 17037 {}: {met} of {} met", self.room.daylight.level.name(), checks.len()))
                        .color(colour)
                        .strong(),
                );
                if ui.small_button("Details").clicked() {
                    self.tab = Tab::Results;
                }
            });
        }

        if self.room.daylight_openings() {
            ui.add_space(6.0);
            ui.strong("Outside obstructions");
            crate::obstructions::obstructions_panel(ui, &mut self.room, &self.outline, &mut self.open_obstruction);
        }

        if self.daylight_in {
            ui.add_space(6.0);
            ui.strong("Sunlight");
            crate::sunlight::sun_panel(ui, &mut self.room.sun, self.room.openings.iter().any(|o| o.blinds && o.lets_daylight_in()));
            if let Some(s) = &self.sun {
                let st = &s.grid.stats;
                egui::Grid::new("sun_results").num_columns(2).striped(true).show(ui, |ui| {
                    for (k, v) in [
                        ("Average on the workplane", format!("{:.0} lx", st.avg)),
                        ("Maximum", format!("{:.0} lx", st.max)),
                        ("Workplane in direct sun", format!("{:.0} %", s.sunlit * 100.0)),
                    ] {
                        ui.label(k);
                        ui.label(RichText::new(v).monospace());
                        ui.end_row();
                    }
                    if self.room.sun.blinds != crate::sunlight::BlindMode::Open {
                        ui.label("Blinds closed");
                        let names: Vec<String> = s.closed.iter().map(|&k| crate::sunlight::window_name(&self.room.openings, k)).collect();
                        ui.label(RichText::new(if names.is_empty() { "none".to_string() } else { names.join(", ") }).monospace());
                        ui.end_row();
                    }
                });
                if self.room.sun.enabled && self.layer != Layer::Sunlight && ui.small_button("Show sunlight").clicked() {
                    self.layer = Layer::Sunlight;
                }
            }
            if self.room.sun.enabled {
                self.sun_play_controls(ui);
            }
            if self.room.sun.enabled && self.daylight_in {
                ui.add_space(4.0);
                crate::year::year_panel(ui, self);
            }
            if let Some(h) = &self.sun_hours {
                ui.add_space(4.0);
                ui.label(RichText::new(format!("Hours of sun on {}", self.room.sun.date_text())).strong());
                crate::sunlight::sun_hours_panel(ui, h, &self.room.openings, &self.room.sun);
                if self.layer != Layer::SunHours && ui.small_button("Show hours of sun").clicked() {
                    self.layer = Layer::SunHours;
                }
            }
        }

        ui.separator();
        ui.heading("Task areas and grids");
        crate::areas::areas_panel(ui, &mut self.room.areas, &mut self.open_area, &self.room.furniture, centre, self.room.workplane);

        ui.separator();
        ui.heading("Emergency lighting");
        crate::emergency::panel(ui, self);
    }

    fn project_panel(&mut self, ui: &mut egui::Ui) {
        self.rooms_bar(ui);
        ui.horizontal(|ui| {
            ui.heading(if self.room.outdoor { "Site" } else { "Room" });
            let was = self.room.outdoor;
            if ui
                .checkbox(&mut self.room.outdoor, "Outdoor site")
                .on_hover_text("A car park, yard or square: the outline is the site boundary, the ground is lit by luminaires on poles, with direct light only")
                .changed()
                && !was
            {
                // Outdoors the light is calculated on the ground, edge to edge.
                self.room.workplane = 0.0;
                self.room.margin = 0.0;
            }
        });
        crate::room::shape_inputs(ui, &mut self.room);
        if let Some(e) = &self.outline_error {
            ui.colored_label(Color32::from_rgb(220, 80, 80), format!("⚠ Outline not used: {e}"));
        }
        egui::Grid::new("room").num_columns(2).show(ui, |ui| {
            let r = &mut self.room;
            if r.outdoor {
                num(ui, "Calculation height (m)", &mut r.workplane, 0.0..=10.0);
            } else {
                let label = if r.slope.is_flat(r.height) { "Ceiling height (m)" } else { "Lowest ceiling (m)" };
                num(ui, label, &mut r.height, 1.0..=50.0);
                num(ui, "Workplane height (m)", &mut r.workplane, 0.0..=10.0);
            }
            num(ui, "Border (m)", &mut r.margin, 0.0..=10.0);
            ui.label("Grid spacing");
            ui.checkbox(&mut r.auto_spacing, "EN 12464-1 auto");
            ui.end_row();
            if !r.auto_spacing {
                num(ui, "Spacing (m)", &mut r.spacing, 0.05..=10.0);
            }
            num(ui, "Maintenance factor", &mut r.maintenance_factor, 0.1..=1.0);
        });
        if !self.room.outdoor {
            crate::room::slope_inputs(ui, &mut self.room);
        }
        if self.lowered > 0 {
            ui.colored_label(
                Color32::from_rgb(230, 170, 40),
                format!("⚠ {} luminaire(s) were set above the ceiling and are placed at it", self.lowered),
            );
        }

        ui.separator();
        ui.heading("Floor plan (DXF)");
        match crate::underlay::panel(ui, &mut self.room) {
            crate::underlay::PanelAction::Import => self.pick_dxf(),
            crate::underlay::PanelAction::TakeRoom => {
                self.tab = Tab::Plan;
                self.plan_tool = PlanTool::Trace;
                self.trace.clear();
            }
            crate::underlay::PanelAction::FindWindows => self.find_windows_in_plan(),
            crate::underlay::PanelAction::None => {}
        }
        if self.room.underlay.is_none() && self.plan_tool == PlanTool::Trace {
            self.plan_tool = PlanTool::Select;
        }

        if self.room.outdoor {
            ui.separator();
            ui.heading("Outdoor site");
            crate::site::panel(ui, self);
        } else {
            self.indoor_sections(ui);
        }
        ui.separator();
        ui.heading(if self.room.outdoor { "Luminaires on the site" } else { "Luminaires in the room" });
        let names: Vec<String> = self.library.iter().map(|e| e.photometry.display_name()).collect();
        let default_luminaire = self.selected.or((!self.library.is_empty()).then_some(0));
        crate::groups::groups_panel(
            ui,
            &mut self.groups,
            &mut self.active_group,
            &mut self.open_group,
            PanelContext {
                names: &names,
                outline: &self.outline,
                room_height: self.room.height,
                ceiling_top: crate::room::ceiling(&self.room, &self.outline).range_over(&self.outline).1,
                default_luminaire,
                outdoor: self.room.outdoor,
            },
        );
        ui.separator();
        ui.heading(if self.room.outdoor { "Results: ground" } else if self.room.interreflections { "Results: workplane" } else { "Results: direct only" });
        match &self.result {
            Some(r) => {
                egui::Grid::new("results").num_columns(2).striped(true).show(ui, |ui| {
                    let s = &r.stats;
                    for (k, v) in [
                        ("Ē average", format!("{:.0} lx", s.avg)),
                        ("E min", format!("{:.0} lx", s.min)),
                        ("E max", format!("{:.0} lx", s.max)),
                        ("U₀ = Emin/Ē", format!("{:.2}", s.u0)),
                        ("Emin/Emax", format!("{:.2}", s.ud)),
                        ("Points", r.stats.count.to_string()),
                        ("Luminaires", self.luminaires.len().to_string()),
                    ] {
                        ui.label(k);
                        ui.label(RichText::new(v).monospace());
                        ui.end_row();
                    }
                });
                let watts: f64 = self.luminaires.iter().filter_map(|l| l.photometry.input_watts.map(|w| w * l.dimming)).sum();
                if watts > 0.0 {
                    ui.label(format!("Power density: {:.2} W/m² over {:.1} m²", watts / self.floor_area, self.floor_area));
                }
                if let Some(s) = self.surfaces {
                    ui.add_space(4.0);
                    egui::Grid::new("surface_results").num_columns(2).striped(true).show(ui, |ui| {
                        let rows = [
                            ("Ē direct component", self.direct_avg, None),
                            ("Ē walls", s.walls, Some(crate::results::requirement(self).walls)),
                            ("Ē ceiling", s.ceiling, Some(crate::results::requirement(self).ceiling)),
                            ("Ē floor", s.floor, None),
                        ];
                        for (k, v, min) in rows {
                            ui.label(k);
                            let text = RichText::new(format!("{v:.0} lx")).monospace();
                            match min {
                                Some(m) if v < m => {
                                    ui.colored_label(Color32::from_rgb(230, 170, 40), text)
                                        .on_hover_text(format!("The chosen requirement is at least {m:.0} lx"));
                                }
                                _ => {
                                    ui.label(text);
                                }
                            }
                            ui.end_row();
                        }
                    });
                } else {
                    ui.label(RichText::new("Reflected light is switched off.").weak().small());
                }
                if let Some((met, made)) = crate::results::compliance_summary(self) {
                    let colour = if met == made { Color32::from_rgb(40, 150, 70) } else { Color32::from_rgb(210, 60, 50) };
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("EN 12464-1: {met} of {made} checks met")).color(colour).strong());
                        if ui.small_button("Details").clicked() {
                            self.tab = Tab::Results;
                        }
                    });
                    if let Some(w) = self.more.as_ref().and_then(|m| m.worst_ugr).and_then(|p| p.ugr.value()) {
                        ui.label(format!("Highest UGR {w:.1}"));
                    }
                }
                let quality = if self.last_inputs.as_ref().is_some_and(|i| i.2) { "draft, " } else { "" };
                ui.label(RichText::new(format!("Maintained values · {quality}calculated in {:.0} ms", self.calc_ms)).weak().small());
            }
            None => {
                ui.label(RichText::new("Import a luminaire to calculate.").weak());
            }
        }

        ui.separator();
        egui::CollapsingHeader::new(format!("Import log ({})", self.log.len())).show(ui, |ui| {
            for (ok, msg) in self.log.iter().rev().take(50) {
                let colour = if *ok { ui.visuals().text_color() } else { Color32::from_rgb(220, 80, 80) };
                ui.colored_label(colour, msg);
            }
        });
    }
}

impl eframe::App for RGLightApp {
    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = root.ctx().clone();
        if self.egui_ctx.is_none() {
            self.egui_ctx = Some(ctx.clone());
        }
        self.poll_year();
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect()
        });
        if !dropped.is_empty() {
            // With the database open, luminaire files go into it; anything else to the project.
            if self.database.open {
                let (to_db, rest): (Vec<PathBuf>, Vec<PathBuf>) = {
                    let take = crate::database_window::photometric(&dropped);
                    let rest = dropped.into_iter().filter(|p| !take.contains(p)).collect();
                    (take, rest)
                };
                if !to_db.is_empty() {
                    self.database.add_paths(&to_db);
                }
                self.import(rest);
            } else {
                self.import(dropped);
            }
        }
        // Closing the window waits for an answer about unsaved changes.
        if ctx.input(|i| i.viewport().close_requested()) && !self.close_confirmed && self.is_modified() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.unsaved_error = None;
            self.leaving = Some(Leave::Close);
        }
        if self.leaving.is_none() {
            self.shortcuts(&ctx);
        }
        self.recalculate_if_needed();
        let star = if self.is_modified() { "*" } else { "" };
        let title = match &self.project_path {
            Some(p) => format!("{star}{} - RGLight", file_name(p)),
            None => format!("{star}Untitled - RGLight"),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::Panel::top("menu").show(root, |ui| self.menu_bar(ui));
        egui::Panel::left("library").default_size(330.0).show(root, |ui| self.library_panel(ui));
        egui::Panel::right("project").default_size(300.0).show(root, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.project_panel(ui));
        });
        egui::CentralPanel::default().show(root, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Plan, "Plan");
                ui.selectable_value(&mut self.tab, Tab::View3d, "3D");
                ui.selectable_value(&mut self.tab, Tab::Results, "Results");
                if (self.daylight.is_some() || self.sun.is_some() || self.emergency.is_some()) && self.tab != Tab::Results {
                    ui.separator();
                    ui.label("Show");
                    ui.selectable_value(&mut self.layer, Layer::Electric, "Electric light");
                    if self.daylight.is_some() {
                        ui.selectable_value(&mut self.layer, Layer::DaylightFactor, "Daylight factor");
                    }
                    if self.sun.is_some() {
                        ui.selectable_value(&mut self.layer, Layer::Sunlight, "Sunlight");
                    }
                    if self.sun_hours.is_some() {
                        ui.selectable_value(&mut self.layer, Layer::SunHours, "Hours of sun");
                    }
                    if self.year.is_some() {
                        ui.selectable_value(&mut self.layer, Layer::SunYear, "Sun, year");
                    }
                    if self.year.as_ref().is_some_and(|y| y.autonomy_grid.is_some()) {
                        ui.selectable_value(&mut self.layer, Layer::Autonomy, "Daylight autonomy");
                    }
                    if self.emergency.is_some() {
                        ui.selectable_value(&mut self.layer, Layer::Emergency, "Emergency");
                    }
                }
            });
            ui.separator();
            match self.tab {
                Tab::Plan => crate::plan::plan_view(ui, self),
                Tab::View3d => crate::view3d::view_3d(ui, self, frame),
                Tab::Results => crate::results::results_view(ui, self),
            }
        });

        if ctx.input(|i| !i.raw.hovered_files.is_empty()) {
            let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop_overlay")));
            let rect = ctx.content_rect();
            painter.rect_filled(rect, 0.0, Color32::from_black_alpha(160));
            let what = if self.database.open {
                "Drop IES / EULUMDAT files or folders to add them to the database"
            } else {
                "Drop IES / EULUMDAT files to import"
            };
            painter.text(rect.center(), egui::Align2::CENTER_CENTER, what, egui::FontId::proportional(28.0), Color32::WHITE);
        }

        egui::Window::new("About RGLight").open(&mut self.show_about).collapsible(false).show(&ctx, |ui| {
            ui.label(format!("RGLight {}", env!("CARGO_PKG_VERSION")));
            ui.label("Free, open-source lighting design for Windows, macOS and Linux.");
            ui.label("Licensed under MIT OR Apache-2.0: free to use, share and modify, commercially or not.");
            ui.label("Import photometric files (IES LM-63 and EULUMDAT) from any manufacturer, with no account, registration or catalogue lock-in.");
        });

        if let Some(crate::database_window::Action::Use(id)) = self.database.show(&ctx) {
            self.use_from_database(&id);
        }
        if self.quick.open {
            let mut q = std::mem::take(&mut self.quick);
            let action = q.show(&ctx, self);
            if let Some(crate::quick::QuickAction::CreateRoom(k)) = action
                && let Some(Ok(o)) = q.answers[k].clone()
            {
                let layout = q.layouts[k].clone();
                self.create_room_from_quick(&q.room, &layout, &o);
            }
            self.quick = q;
        }
        self.unsaved_dialog(&ctx);
        if self.close_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // An edit counts as one undo step once it settles: mouse released, text field left.
        let busy = ctx.input(|i| i.pointer.any_down())
            || ctx.text_edit_focused()
            || self.dragging.is_some()
            || self.area_draft.is_some();
        self.track_history(busy);
    }
}

const UNDO: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Z);
const REDO: egui::KeyboardShortcut =
    egui::KeyboardShortcut::new(egui::Modifiers::COMMAND.plus(egui::Modifiers::SHIFT), egui::Key::Z);
const REDO_ALT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::Y);
const SAVE: egui::KeyboardShortcut = egui::KeyboardShortcut::new(egui::Modifiers::COMMAND, egui::Key::S);

pub(crate) fn num(ui: &mut egui::Ui, label: &str, v: &mut f64, range: std::ops::RangeInclusive<f64>) {
    ui.label(label);
    ui.add(egui::DragValue::new(v).range(range).speed(0.05).max_decimals(2));
    ui.end_row();
}

pub(crate) fn pct(ui: &mut egui::Ui, label: &str, v: &mut f64) {
    ui.label(label);
    let mut percent = *v * 100.0;
    if ui.add(egui::DragValue::new(&mut percent).range(0.0..=95.0).speed(0.5).suffix(" %").max_decimals(0)).changed() {
        *v = percent / 100.0;
    }
    ui.end_row();
}

/// Read a photometric file, keeping its decoded text for embedding in projects.
fn read_photometry(path: &Path) -> Result<(Photometry, String), String> {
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

/// Bounding box of an outline (min, max).
/// What the sunlight at one moment depends on: the scene, the moment, the blinds, the
/// workplane grid (height, margin, spacing) and the floor when daylight comes through doors.
type SunKey = (Scene, calc::daylight::Moment, crate::sunlight::BlindMode, [f64; 3], Option<crate::floor::FloorKey>);

/// The workplane grid of a room with its outline, and the margin and spacing it uses.
pub fn workplane_grid(room: &Room, outline: &[DVec2]) -> (CalcGrid, f64, f64) {
    let (min, max) = bounds(outline);
    let span = max - min;
    let spacing = if room.auto_spacing { en12464_spacing(span.x.max(span.y)) } else { room.spacing };
    let furniture: Vec<_> = room.furniture.iter().map(FurnitureItem::to_calc).collect();
    let margin = room.margin.min(span.x.min(span.y) / 2.0 - 0.05).max(0.0);
    (CalcGrid::horizontal_in(outline, room.workplane, margin, spacing, &furniture), margin, spacing)
}

pub fn bounds(outline: &[DVec2]) -> (DVec2, DVec2) {
    if outline.is_empty() {
        return (DVec2::ZERO, DVec2::ZERO);
    }
    outline.iter().fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)))
}

fn is_project(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION) || e.eq_ignore_ascii_case(OLD_EXTENSION))
}

fn is_dxf(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("dxf"))
}

fn is_photometric(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("ies" | "ldt" | "eul")
    )
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()
}

fn type_name(t: PhotometricType) -> &'static str {
    match t {
        PhotometricType::C => "Type C",
        PhotometricType::B => "Type B",
        PhotometricType::A => "Type A",
    }
}

fn symmetry_name(s: Symmetry) -> &'static str {
    match s {
        Symmetry::Rotational => "rotationally symmetric",
        Symmetry::Quadrant => "quadrant symmetric",
        Symmetry::Bilateral0_180 => "symmetric about C0–C180",
        Symmetry::Bilateral90_270 => "symmetric about C90–C270",
        Symmetry::None => "no symmetry",
    }
}
