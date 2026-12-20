//! Reads the 2D geometry of a floor plan from an ASCII DXF file.
//!
//! Every drawable entity becomes a polyline (arcs, circles, ellipses and splines are
//! divided into short straight segments), placed in world coordinates with the drawing's
//! own units. Blocks are expanded, including nested and arrayed ones. Text, dimensions,
//! hatches and paper space are left out: the result is the plan's linework, for tracing
//! rooms and for showing the plan behind the calculation.
//!
//! DXF is the open exchange format that every CAD program can write. DWG, the native
//! AutoCAD format, is not read: save or export the drawing as DXF.

use std::collections::{BTreeMap, HashMap, HashSet};

pub type Point = [f64; 2];

/// At most this many points in one drawing; the rest is left out with a warning.
pub const MAX_POINTS: usize = 2_000_000;
/// Arcs and curves are divided into segments of at most this angle.
const ARC_STEP: f64 = std::f64::consts::PI / 18.0;
/// Blocks nested deeper than this are left out (and a block that contains itself).
const MAX_DEPTH: usize = 16;

/// The drawing's length unit, from the `$INSUNITS` header variable.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Units {
    #[default]
    Unitless,
    Inches,
    Feet,
    Millimetres,
    Centimetres,
    Metres,
}

impl Units {
    /// The units a user can choose for a drawing (all but `Unitless`).
    pub const CHOICES: [Units; 5] = [Units::Millimetres, Units::Centimetres, Units::Metres, Units::Inches, Units::Feet];

    /// Metres per drawing unit; None when the drawing does not say.
    pub fn metres(self) -> Option<f64> {
        match self {
            Units::Unitless => None,
            Units::Inches => Some(0.0254),
            Units::Feet => Some(0.3048),
            Units::Millimetres => Some(0.001),
            Units::Centimetres => Some(0.01),
            Units::Metres => Some(1.0),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Units::Unitless => "not stated",
            Units::Inches => "inches",
            Units::Feet => "feet",
            Units::Millimetres => "millimetres",
            Units::Centimetres => "centimetres",
            Units::Metres => "metres",
        }
    }

    fn from_insunits(v: i32) -> Units {
        match v {
            1 => Units::Inches,
            2 => Units::Feet,
            4 => Units::Millimetres,
            5 => Units::Centimetres,
            6 => Units::Metres,
            _ => Units::Unitless,
        }
    }

    /// A likely unit for a drawing that does not state one, from its size in drawing
    /// units: building plans are rarely under 2 m or over 2 km across.
    pub fn guess(span: f64) -> Units {
        if span > 2000.0 {
            Units::Millimetres
        } else if span > 200.0 {
            Units::Centimetres
        } else {
            Units::Metres
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
pub struct Layer {
    pub name: String,
    /// False when the layer is off or frozen in the drawing.
    pub visible: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Path {
    /// Index into [`Drawing::layers`].
    pub layer: usize,
    pub closed: bool,
    /// Drawing units, world coordinates. A closed path does not repeat its first point.
    pub points: Vec<Point>,
    /// Index into [`Drawing::blocks`]: the blocks this path was drawn from, if any.
    pub block: Option<usize>,
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Drawing {
    pub layers: Vec<Layer>,
    pub paths: Vec<Path>,
    pub units: Units,
    /// Block chains paths came from, outermost first, joined by "/" (such as "FLOOR/WINDOW-1200").
    pub blocks: Vec<String>,
    /// What was left out or could not be read; the rest of the drawing is still usable.
    pub warnings: Vec<String>,
}

impl Drawing {
    /// Lower-left and upper-right corners of all paths.
    pub fn bounds(&self) -> Option<(Point, Point)> {
        let mut pts = self.paths.iter().flat_map(|p| p.points.iter());
        let first = *pts.next()?;
        Some(pts.fold((first, first), |(lo, hi), p| {
            ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
        }))
    }

    pub fn point_count(&self) -> usize {
        self.paths.iter().map(|p| p.points.len()).sum()
    }
}

/// Reads a DXF file's bytes.
pub fn read_dxf(bytes: &[u8]) -> Result<Drawing, String> {
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        return Err("this is a binary DXF file; save it from your CAD program as an ASCII (text) DXF".into());
    }
    if bytes.len() >= 6 && bytes.starts_with(b"AC10") && bytes[4..6].iter().all(u8::is_ascii_digit) {
        return Err("this is a DWG file, which RGLight cannot read; save or export it from your CAD program as DXF".into());
    }
    let text = String::from_utf8_lossy(bytes);
    let pairs = pairs(&text)?;
    let records = records(&pairs);
    if records.is_empty() {
        return Err("no DXF data found".into());
    }
    Reader::default().read(&records)
}

#[derive(Clone, Copy, Debug)]
struct Pair<'a> {
    code: i32,
    value: &'a str,
}

fn pairs(text: &str) -> Result<Vec<Pair<'_>>, String> {
    let mut out = Vec::new();
    let mut lines = text.lines().enumerate();
    while let Some((n, code)) = lines.next() {
        let code = code.trim();
        if code.is_empty() {
            continue;
        }
        let code: i32 = code
            .parse()
            .map_err(|_| format!("line {}: expected a DXF group code, found “{}” (is this a DXF file?)", n + 1, truncate(code)))?;
        let Some((_, value)) = lines.next() else { break };
        let value = value.trim();
        out.push(Pair { code, value });
        if code == 0 && value == "EOF" {
            break;
        }
    }
    Ok(out)
}

fn truncate(s: &str) -> String {
    s.chars().take(30).collect()
}

/// One record: a code-0 pair (its type) and the pairs that follow it.
#[derive(Clone, Copy)]
struct Record<'a> {
    kind: &'a str,
    pairs: &'a [Pair<'a>],
}

fn records<'a>(pairs: &'a [Pair<'a>]) -> Vec<Record<'a>> {
    let mut out: Vec<Record<'a>> = Vec::new();
    let mut start: Option<usize> = None;
    for (i, p) in pairs.iter().enumerate() {
        if p.code == 0 {
            if let Some(s) = start {
                out.push(Record { kind: pairs[s].value, pairs: &pairs[s + 1..i] });
            }
            start = Some(i);
        }
    }
    if let Some(s) = start {
        out.push(Record { kind: pairs[s].value, pairs: &pairs[s + 1..] });
    }
    out
}

fn real(pairs: &[Pair], code: i32) -> Option<f64> {
    pairs.iter().find(|p| p.code == code).and_then(|p| p.value.parse().ok()).filter(|v: &f64| v.is_finite())
}

fn int(pairs: &[Pair], code: i32) -> Option<i32> {
    pairs.iter().find(|p| p.code == code).and_then(|p| p.value.parse().ok())
}

fn text<'a>(pairs: &[Pair<'a>], code: i32) -> Option<&'a str> {
    pairs.iter().find(|p| p.code == code).map(|p| p.value)
}

/// An entity, with a POLYLINE's VERTEX records.
struct Entity<'a> {
    record: Record<'a>,
    vertices: Vec<Record<'a>>,
}

struct Block<'a> {
    base: Point,
    entities: Vec<Entity<'a>>,
}

/// 2D affine transform: (x, y) → (a·x + b·y + c, d·x + e·y + f).
#[derive(Clone, Copy, Debug)]
struct Affine([f64; 6]);

impl Affine {
    const IDENTITY: Affine = Affine([1.0, 0.0, 0.0, 0.0, 1.0, 0.0]);

    fn apply(&self, p: Point) -> Point {
        let [a, b, c, d, e, f] = self.0;
        [a * p[0] + b * p[1] + c, d * p[0] + e * p[1] + f]
    }

    /// `self` after `other`: first `other`, then `self`.
    fn then(&self, other: &Affine) -> Affine {
        let [a, b, c, d, e, f] = self.0;
        let [p, q, r, s, t, u] = other.0;
        Affine([a * p + b * s, a * q + b * t, a * r + b * u + c, d * p + e * s, d * q + e * t, d * r + e * u + f])
    }

    fn translate(x: f64, y: f64) -> Affine {
        Affine([1.0, 0.0, x, 0.0, 1.0, y])
    }

    fn rotate_deg(deg: f64) -> Affine {
        let (s, c) = deg.to_radians().sin_cos();
        Affine([c, -s, 0.0, s, c, 0.0])
    }

    fn scale(x: f64, y: f64) -> Affine {
        Affine([x, 0.0, 0.0, 0.0, y, 0.0])
    }

    /// The object coordinate system of a 2D entity drawn with extrusion (0, 0, −1), as
    /// mirrored drawings use: x runs the other way.
    fn ocs(pairs: &[Pair]) -> Affine {
        if real(pairs, 230).unwrap_or(1.0) < 0.0 { Affine::scale(-1.0, 1.0) } else { Affine::IDENTITY }
    }
}

#[derive(Default)]
struct Reader<'a> {
    units: Units,
    layers: Vec<Layer>,
    layer_index: HashMap<String, usize>,
    blocks: HashMap<String, Block<'a>>,
    paths: Vec<Path>,
    points: usize,
    skipped: BTreeMap<String, usize>,
    /// Blocks already reported as missing or self-containing.
    missing: HashSet<String>,
    warnings: Vec<String>,
    /// Names of the blocks being drawn, outermost first.
    chain: Vec<String>,
    blocks_used: Vec<String>,
    block_index: HashMap<String, usize>,
}

impl<'a> Reader<'a> {
    fn read(mut self, records: &[Record<'a>]) -> Result<Drawing, String> {
        let mut entities = Vec::new();
        let mut i = 0;
        while i < records.len() {
            let r = records[i];
            i += 1;
            if r.kind != "SECTION" {
                continue;
            }
            match text(r.pairs, 2) {
                Some("HEADER") => self.header(r.pairs),
                Some("TABLES") => {
                    while i < records.len() && records[i].kind != "ENDSEC" {
                        if records[i].kind == "LAYER" {
                            self.layer_entry(records[i].pairs);
                        }
                        i += 1;
                    }
                }
                Some("BLOCKS") => {
                    while i < records.len() && records[i].kind != "ENDSEC" {
                        let r = records[i];
                        i += 1;
                        if r.kind == "BLOCK" {
                            let name = text(r.pairs, 2).unwrap_or("").to_string();
                            let base = [real(r.pairs, 10).unwrap_or(0.0), real(r.pairs, 20).unwrap_or(0.0)];
                            let entities = collect_entities(records, &mut i, "ENDBLK");
                            self.blocks.insert(name, Block { base, entities });
                        }
                    }
                }
                Some("ENTITIES") => entities = collect_entities(records, &mut i, "ENDSEC"),
                _ => {}
            }
        }
        for e in &entities {
            // Paper space (layouts, title blocks) is not part of the plan.
            if int(e.record.pairs, 67) == Some(1) {
                continue;
            }
            self.entity(e, &Affine::IDENTITY, None, 0);
        }
        if self.points >= MAX_POINTS {
            self.warnings.push(format!("the drawing has more than {MAX_POINTS} points; the rest was left out"));
        }
        if !self.skipped.is_empty() {
            let list: Vec<String> = self.skipped.iter().map(|(k, n)| format!("{n} {k}")).collect();
            self.warnings.push(format!("not shown (not needed for the plan): {}", list.join(", ")));
        }
        if self.paths.is_empty() {
            return Err("the DXF file has no lines, polylines, arcs or circles in model space".into());
        }
        Ok(Drawing { layers: self.layers, paths: self.paths, units: self.units, blocks: self.blocks_used, warnings: self.warnings })
    }

    fn header(&mut self, pairs: &[Pair]) {
        for (k, p) in pairs.iter().enumerate() {
            if p.code == 9 && p.value == "$INSUNITS"
                && let Some(v) = pairs.get(k + 1).filter(|q| q.code == 70).and_then(|q| q.value.parse().ok())
            {
                self.units = Units::from_insunits(v);
            }
        }
    }

    fn layer_entry(&mut self, pairs: &[Pair]) {
        let Some(name) = text(pairs, 2) else { return };
        let off = int(pairs, 62).is_some_and(|c| c < 0);
        let frozen = int(pairs, 70).is_some_and(|f| f & 1 != 0);
        let k = self.layer(name);
        self.layers[k].visible = !off && !frozen;
    }

    fn layer(&mut self, name: &str) -> usize {
        if let Some(&k) = self.layer_index.get(name) {
            return k;
        }
        self.layers.push(Layer { name: name.to_string(), visible: true });
        self.layer_index.insert(name.to_string(), self.layers.len() - 1);
        self.layers.len() - 1
    }

    fn push(&mut self, layer: usize, closed: bool, xf: &Affine, mut points: Vec<Point>) {
        if closed && points.len() > 2 && points.first() == points.last() {
            points.pop();
        }
        if points.len() < 2 || self.points >= MAX_POINTS {
            return;
        }
        let points: Vec<Point> = points.into_iter().map(|p| xf.apply(p)).collect();
        self.points += points.len();
        let block = (!self.chain.is_empty()).then(|| {
            let key = self.chain.join("/");
            if let Some(&k) = self.block_index.get(&key) {
                return k;
            }
            self.blocks_used.push(key.clone());
            self.block_index.insert(key, self.blocks_used.len() - 1);
            self.blocks_used.len() - 1
        });
        self.paths.push(Path { layer, closed: closed && points.len() > 2, points, block });
    }

    fn skip(&mut self, kind: &str) {
        *self.skipped.entry(kind.to_string()).or_default() += 1;
    }

    /// Adds one entity. `xf` places it in the world; `inherit` is the layer of the
    /// INSERT it belongs to, which entities on layer "0" take.
    fn entity(&mut self, e: &Entity<'a>, xf: &Affine, inherit: Option<usize>, depth: usize) {
        let p = e.record.pairs;
        let layer_name = text(p, 8).unwrap_or("0");
        let layer = match inherit {
            Some(k) if layer_name == "0" => k,
            _ => self.layer(layer_name),
        };
        let xy = |cx: i32, cy: i32| -> Option<Point> { Some([real(p, cx)?, real(p, cy).unwrap_or(0.0)]) };
        match e.record.kind {
            "LINE" => {
                if let (Some(a), Some(b)) = (xy(10, 20), xy(11, 21)) {
                    self.push(layer, false, xf, vec![a, b]);
                }
            }
            "LWPOLYLINE" => {
                let mut verts: Vec<(Point, f64)> = Vec::new();
                for q in p {
                    match q.code {
                        10 => verts.push(([q.value.parse().unwrap_or(0.0), 0.0], 0.0)),
                        20 => {
                            if let Some(v) = verts.last_mut() {
                                v.0[1] = q.value.parse().unwrap_or(0.0);
                            }
                        }
                        42 => {
                            if let Some(v) = verts.last_mut() {
                                v.1 = q.value.parse().unwrap_or(0.0);
                            }
                        }
                        _ => {}
                    }
                }
                let closed = int(p, 70).is_some_and(|f| f & 1 != 0);
                let ocs = xf.then(&Affine::ocs(p));
                self.push(layer, closed, &ocs, bulge_polyline(&verts, closed));
            }
            "POLYLINE" => {
                let flags = int(p, 70).unwrap_or(0);
                if flags & (16 | 64) != 0 {
                    self.skip("polygon meshes");
                    return;
                }
                let verts: Vec<(Point, f64)> = e
                    .vertices
                    .iter()
                    .filter(|v| int(v.pairs, 70).unwrap_or(0) & 16 == 0)
                    .filter_map(|v| Some(([real(v.pairs, 10)?, real(v.pairs, 20)?], real(v.pairs, 42).unwrap_or(0.0))))
                    .collect();
                let closed = flags & 1 != 0;
                // 3D polylines (flag 8) are in world coordinates; 2D ones in their OCS.
                let place = if flags & 8 != 0 { *xf } else { xf.then(&Affine::ocs(p)) };
                self.push(layer, closed, &place, bulge_polyline(&verts, closed));
            }
            "ARC" | "CIRCLE" => {
                let (Some(c), Some(r)) = (xy(10, 20), real(p, 40)) else { return };
                if r <= 0.0 {
                    return;
                }
                let circle = e.record.kind == "CIRCLE";
                let (a0, mut a1) = if circle {
                    (0.0, 360.0)
                } else {
                    (real(p, 50).unwrap_or(0.0), real(p, 51).unwrap_or(360.0))
                };
                if a1 <= a0 {
                    a1 += 360.0;
                }
                let pts = arc_points(c, r, a0.to_radians(), (a1 - a0).to_radians(), !circle);
                self.push(layer, circle, &xf.then(&Affine::ocs(p)), pts);
            }
            "ELLIPSE" => {
                let (Some(c), Some(m)) = (xy(10, 20), xy(11, 21)) else { return };
                let ratio = real(p, 40).unwrap_or(1.0);
                let t0 = real(p, 41).unwrap_or(0.0);
                let mut t1 = real(p, 42).unwrap_or(std::f64::consts::TAU);
                if t1 <= t0 {
                    t1 += std::f64::consts::TAU;
                }
                // The minor axis is the extrusion direction × the major axis.
                let sense = if real(p, 230).unwrap_or(1.0) < 0.0 { -1.0 } else { 1.0 };
                let minor = [-m[1] * ratio * sense, m[0] * ratio * sense];
                let full = (t1 - t0) >= std::f64::consts::TAU - 1e-9;
                let n = (((t1 - t0) / ARC_STEP).ceil() as usize).clamp(4, 360);
                let count = if full { n } else { n + 1 };
                let pts = (0..count)
                    .map(|k| {
                        let t = t0 + (t1 - t0) * k as f64 / n as f64;
                        let (s, co) = t.sin_cos();
                        [c[0] + m[0] * co + minor[0] * s, c[1] + m[1] * co + minor[1] * s]
                    })
                    .collect();
                self.push(layer, full, xf, pts);
            }
            "SPLINE" => {
                let closed = int(p, 70).is_some_and(|f| f & 1 != 0);
                let pts = spline_points(p);
                self.push(layer, closed, xf, pts);
            }
            "INSERT" => {
                let name = text(p, 2).unwrap_or("");
                if depth >= MAX_DEPTH {
                    self.warnings.push(format!("block “{name}” is nested too deeply and was left out"));
                    return;
                }
                // Take the block out while drawing it, so a block that contains itself stops.
                let Some(block) = self.blocks.remove(name) else {
                    if self.missing.insert(name.to_string()) {
                        self.warnings.push(format!("block “{name}” is used but not defined, or contains itself"));
                    }
                    return;
                };
                let ins = xy(10, 20).unwrap_or([0.0, 0.0]);
                let (sx, sy) = (real(p, 41).unwrap_or(1.0), real(p, 42).unwrap_or(1.0));
                let rot = real(p, 50).unwrap_or(0.0);
                let (cols, rows) = (int(p, 70).unwrap_or(1).max(1), int(p, 71).unwrap_or(1).max(1));
                let (dc, dr) = (real(p, 44).unwrap_or(0.0), real(p, 45).unwrap_or(0.0));
                let base = Affine::translate(-block.base[0], -block.base[1]);
                self.chain.push(name.to_string());
                for row in 0..rows.min(1000) {
                    for col in 0..cols.min(1000) {
                        let place = xf
                            .then(&Affine::ocs(p))
                            .then(&Affine::translate(ins[0], ins[1]))
                            .then(&Affine::rotate_deg(rot))
                            .then(&Affine::translate(col as f64 * dc, row as f64 * dr))
                            .then(&Affine::scale(sx, sy))
                            .then(&base);
                        for child in &block.entities {
                            self.entity(child, &place, Some(layer), depth + 1);
                        }
                    }
                }
                self.chain.pop();
                self.blocks.insert(name.to_string(), block);
            }
            "TEXT" | "MTEXT" | "ATTRIB" | "ATTDEF" => self.skip("texts"),
            "DIMENSION" | "LEADER" | "MLEADER" | "MULTILEADER" | "TOLERANCE" => self.skip("dimensions and leaders"),
            "HATCH" | "SOLID" | "TRACE" | "WIPEOUT" => self.skip("hatches and fills"),
            "POINT" => self.skip("points"),
            "VIEWPORT" => {}
            other => self.skip(&format!("{other} entities")),
        }
    }
}

/// Entities up to the record named `end`, with each POLYLINE's vertices gathered into it.
fn collect_entities<'a>(records: &[Record<'a>], i: &mut usize, end: &str) -> Vec<Entity<'a>> {
    let mut out: Vec<Entity<'a>> = Vec::new();
    let mut in_polyline = false;
    while *i < records.len() && records[*i].kind != end && records[*i].kind != "ENDSEC" {
        let r = records[*i];
        *i += 1;
        match r.kind {
            "VERTEX" if in_polyline => {
                if let Some(e) = out.last_mut() {
                    e.vertices.push(r);
                }
            }
            "SEQEND" => in_polyline = false,
            _ => {
                in_polyline = r.kind == "POLYLINE";
                out.push(Entity { record: r, vertices: Vec::new() });
            }
        }
    }
    if *i < records.len() && records[*i].kind == end {
        *i += 1;
    }
    out
}

/// A polyline's points with each bulge (tan of a quarter of the arc's angle, positive
/// anticlockwise) divided into short segments.
fn bulge_polyline(verts: &[(Point, f64)], closed: bool) -> Vec<Point> {
    let n = verts.len();
    let mut out = Vec::with_capacity(n);
    let segments = if closed { n } else { n.saturating_sub(1) };
    for k in 0..n {
        let (p0, bulge) = verts[k];
        out.push(p0);
        if k >= segments || bulge.abs() < 1e-9 {
            continue;
        }
        let p1 = verts[(k + 1) % n].0;
        let d = [p1[0] - p0[0], p1[1] - p0[1]];
        let chord = d[0].hypot(d[1]);
        if chord < 1e-12 {
            continue;
        }
        let theta = 4.0 * bulge.atan();
        let mid = [(p0[0] + p1[0]) / 2.0, (p0[1] + p1[1]) / 2.0];
        let left = [-d[1] / chord, d[0] / chord];
        let h = chord / 2.0 / (theta / 2.0).tan();
        let c = [mid[0] + left[0] * h, mid[1] + left[1] * h];
        let r = (p0[0] - c[0]).hypot(p0[1] - c[1]);
        let a0 = (p0[1] - c[1]).atan2(p0[0] - c[0]);
        let pts = arc_points(c, r, a0, theta, false);
        // Inner points only: the ends are the vertices themselves.
        out.extend_from_slice(&pts[1..]);
    }
    out
}

/// Points along an arc from angle `a0` turning by `sweep` (radians, positive anticlockwise).
/// With `ends` the last point is included; a full circle leaves it out.
fn arc_points(c: Point, r: f64, a0: f64, sweep: f64, ends: bool) -> Vec<Point> {
    let n = ((sweep.abs() / ARC_STEP).ceil() as usize).clamp(1, 360);
    let count = if ends { n + 1 } else { n };
    (0..count)
        .map(|k| {
            let a = a0 + sweep * k as f64 / n as f64;
            [c[0] + r * a.cos(), c[1] + r * a.sin()]
        })
        .collect()
}

/// A SPLINE as a polyline: evaluated from its control points, knots and weights when it
/// has them, otherwise through its fit points.
fn spline_points(p: &[Pair]) -> Vec<Point> {
    let degree = int(p, 71).unwrap_or(3).max(1) as usize;
    let knots: Vec<f64> = p.iter().filter(|q| q.code == 40).filter_map(|q| q.value.parse().ok()).collect();
    let weights: Vec<f64> = p.iter().filter(|q| q.code == 41).filter_map(|q| q.value.parse().ok()).collect();
    let collect = |cx: i32, cy: i32| -> Vec<Point> {
        let xs = p.iter().filter(|q| q.code == cx).filter_map(|q| q.value.parse().ok());
        let ys = p.iter().filter(|q| q.code == cy).filter_map(|q| q.value.parse().ok());
        xs.zip(ys).map(|(x, y)| [x, y]).collect()
    };
    let ctrl = collect(10, 20);
    let fit = collect(11, 21);
    let n = ctrl.len();
    if n > degree && knots.len() == n + degree + 1 {
        let w = if weights.len() == n { weights } else { vec![1.0; n] };
        let (t0, t1) = (knots[degree], knots[n]);
        if t1 > t0 {
            let samples = (n * 8).clamp(16, 2000);
            return (0..=samples).map(|k| de_boor(degree, &knots, &ctrl, &w, t0 + (t1 - t0) * k as f64 / samples as f64)).collect();
        }
    }
    if fit.len() >= 2 { fit } else { ctrl }
}

/// A point on a rational B-spline at parameter `t` (de Boor's algorithm).
fn de_boor(degree: usize, knots: &[f64], ctrl: &[Point], w: &[f64], t: f64) -> Point {
    let n = ctrl.len();
    // The knot span holding t (the last span for t at the end).
    let mut s = degree;
    while s < n - 1 && t >= knots[s + 1] {
        s += 1;
    }
    let mut d: Vec<[f64; 3]> =
        (0..=degree).map(|j| { let i = s - degree + j; [ctrl[i][0] * w[i], ctrl[i][1] * w[i], w[i]] }).collect();
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let i = s - degree + j;
            let den = knots[i + degree + 1 - r] - knots[i];
            let a = if den.abs() < 1e-15 { 0.0 } else { (t - knots[i]) / den };
            for c in 0..3 {
                d[j][c] = (1.0 - a) * d[j - 1][c] + a * d[j][c];
            }
        }
    }
    let [x, y, wt] = d[degree];
    if wt.abs() < 1e-15 { [x, y] } else { [x / wt, y / wt] }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A DXF file from (code, value) pairs.
    fn dxf(body: &[(i32, &str)]) -> Vec<u8> {
        let mut s = String::new();
        for (c, v) in body {
            s.push_str(&format!("{c:>3}\r\n{v}\r\n"));
        }
        s.into_bytes()
    }

    fn entities(items: &[(i32, &str)]) -> Vec<u8> {
        let mut all = vec![(0, "SECTION"), (2, "ENTITIES")];
        all.extend_from_slice(items);
        all.extend_from_slice(&[(0, "ENDSEC"), (0, "EOF")]);
        dxf(&all)
    }

    fn close(a: Point, b: Point) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    #[test]
    fn line_and_units_and_layers() {
        let d = read_dxf(&dxf(&[
            (0, "SECTION"), (2, "HEADER"), (9, "$ACADVER"), (1, "AC1015"), (9, "$INSUNITS"), (70, "4"), (0, "ENDSEC"),
            (0, "SECTION"), (2, "TABLES"), (0, "TABLE"), (2, "LAYER"),
            (0, "LAYER"), (2, "Walls"), (70, "0"), (62, "7"),
            (0, "LAYER"), (2, "Furniture"), (70, "0"), (62, "-3"),
            (0, "LAYER"), (2, "Frozen"), (70, "1"), (62, "2"),
            (0, "ENDTAB"), (0, "ENDSEC"),
            (0, "SECTION"), (2, "ENTITIES"),
            (0, "LINE"), (8, "Walls"), (10, "0"), (20, "0"), (30, "0"), (11, "5000"), (21, "0"), (31, "0"),
            (0, "LINE"), (8, "New layer"), (10, "1"), (20, "2"), (11, "3"), (21, "4"),
            (0, "ENDSEC"), (0, "EOF"),
        ]))
        .unwrap();
        assert_eq!(d.units, Units::Millimetres);
        let vis: Vec<(&str, bool)> = d.layers.iter().map(|l| (l.name.as_str(), l.visible)).collect();
        assert_eq!(vis, [("Walls", true), ("Furniture", false), ("Frozen", false), ("New layer", true)]);
        assert_eq!(d.paths.len(), 2);
        assert_eq!(d.paths[0].points, vec![[0.0, 0.0], [5000.0, 0.0]]);
        assert_eq!(d.layers[d.paths[1].layer].name, "New layer");
        assert_eq!(d.bounds(), Some(([0.0, 0.0], [5000.0, 4.0])));
    }

    #[test]
    fn closed_lwpolyline_with_a_semicircle() {
        // A 4 × 2 rectangle whose top edge is a half circle: bulge +1 from (4, 2) to (0, 2)
        // turns anticlockwise, so the arc bulges upwards to y = 4.
        let d = read_dxf(&entities(&[
            (0, "LWPOLYLINE"), (8, "0"), (90, "4"), (70, "1"),
            (10, "0"), (20, "0"), (10, "4"), (20, "0"), (10, "4"), (20, "2"), (42, "1"), (10, "0"), (20, "2"),
        ]))
        .unwrap();
        let p = &d.paths[0];
        assert!(p.closed);
        // 4 corners plus the arc's 17 inner points (180° in 10° steps).
        assert_eq!(p.points.len(), 4 + 17);
        let top = p.points.iter().map(|q| q[1]).fold(f64::MIN, f64::max);
        assert!((top - 4.0).abs() < 1e-9, "arc reaches y = 2 + radius 2, got {top}");
        assert!(p.points.iter().all(|q| ((q[0] - 2.0).hypot(q[1] - 2.0) - 2.0).abs() < 1e-9 || q[1] <= 2.0));
    }

    #[test]
    fn circle_arc_and_mirrored_arc() {
        let d = read_dxf(&entities(&[
            (0, "CIRCLE"), (10, "10"), (20, "0"), (40, "1"),
            (0, "ARC"), (10, "0"), (20, "0"), (40, "2"), (50, "0"), (51, "90"),
            // The same arc in a mirrored OCS (extrusion 0, 0, −1) lies at x ≤ 0.
            (0, "ARC"), (10, "0"), (20, "0"), (40, "2"), (50, "0"), (51, "90"), (210, "0"), (220, "0"), (230, "-1"),
        ]))
        .unwrap();
        assert!(d.paths[0].closed);
        assert_eq!(d.paths[0].points.len(), 36);
        let arc = &d.paths[1].points;
        assert!(close(arc[0], [2.0, 0.0]) && close(*arc.last().unwrap(), [0.0, 2.0]));
        assert_eq!(arc.len(), 10);
        let mirrored = &d.paths[2].points;
        assert!(close(mirrored[0], [-2.0, 0.0]) && close(*mirrored.last().unwrap(), [0.0, 2.0]));
    }

    #[test]
    fn nested_rotated_scaled_and_arrayed_blocks() {
        let d = read_dxf(&dxf(&[
            (0, "SECTION"), (2, "BLOCKS"),
            (0, "BLOCK"), (2, "Desk"), (8, "0"), (10, "1"), (20, "0"), (70, "0"),
            (0, "LINE"), (8, "0"), (10, "1"), (20, "0"), (11, "2"), (21, "0"),
            (0, "ENDBLK"),
            (0, "BLOCK"), (2, "Pair"), (10, "0"), (20, "0"),
            (0, "INSERT"), (8, "Inner"), (2, "Desk"), (10, "0"), (20, "0"),
            (0, "ENDBLK"),
            (0, "BLOCK"), (2, "Loop"), (10, "0"), (20, "0"),
            (0, "INSERT"), (2, "Loop"), (10, "0"), (20, "0"),
            (0, "ENDBLK"),
            (0, "ENDSEC"),
            (0, "SECTION"), (2, "ENTITIES"),
            // Base point (1, 0) → (10, 10); scaled ×2 and turned 90°: the line runs up.
            (0, "INSERT"), (8, "Furniture"), (2, "Desk"), (10, "10"), (20, "10"), (41, "2"), (42, "2"), (50, "90"),
            // An array of 2 columns 5 apart.
            (0, "INSERT"), (8, "Furniture"), (2, "Desk"), (10, "0"), (20, "20"), (70, "2"), (44, "5"),
            // Nested: the inner insert's layer applies to the line on layer 0.
            (0, "INSERT"), (8, "Outer"), (2, "Pair"), (10, "0"), (20, "30"),
            (0, "INSERT"), (2, "Loop"), (10, "0"), (20, "0"),
            (0, "INSERT"), (2, "Missing"), (10, "0"), (20, "0"),
            (0, "ENDSEC"), (0, "EOF"),
        ]))
        .unwrap();
        let p: Vec<&Path> = d.paths.iter().collect();
        assert_eq!(p.len(), 4);
        assert!(close(p[0].points[0], [10.0, 10.0]) && close(p[0].points[1], [10.0, 12.0]));
        assert_eq!(d.layers[p[0].layer].name, "Furniture");
        assert!(close(p[1].points[0], [0.0, 20.0]) && close(p[2].points[0], [5.0, 20.0]));
        assert!(close(p[3].points[0], [0.0, 30.0]));
        assert_eq!(d.layers[p[3].layer].name, "Inner");
        // Each path remembers the blocks it came from, outermost first.
        let chain = |k: usize| p[k].block.map(|b| d.blocks[b].as_str());
        assert_eq!((chain(0), chain(2), chain(3)), (Some("Desk"), Some("Desk"), Some("Pair/Desk")));
        assert!(d.warnings.iter().any(|w| w.contains("Missing")));
        assert!(d.warnings.iter().any(|w| w.contains("Loop") || w.contains("nested")));
    }

    #[test]
    fn old_style_polyline_with_vertices() {
        let d = read_dxf(&entities(&[
            (0, "POLYLINE"), (8, "Walls"), (66, "1"), (70, "1"),
            (0, "VERTEX"), (8, "Walls"), (10, "0"), (20, "0"),
            (0, "VERTEX"), (8, "Walls"), (10, "3"), (20, "0"),
            (0, "VERTEX"), (8, "Walls"), (10, "3"), (20, "3"),
            (0, "SEQEND"), (8, "Walls"),
            (0, "LINE"), (10, "0"), (20, "0"), (11, "1"), (21, "1"),
        ]))
        .unwrap();
        assert_eq!(d.paths.len(), 2);
        assert!(d.paths[0].closed);
        assert_eq!(d.paths[0].points, vec![[0.0, 0.0], [3.0, 0.0], [3.0, 3.0]]);
    }

    #[test]
    fn ellipse_and_spline() {
        let d = read_dxf(&entities(&[
            (0, "ELLIPSE"), (10, "0"), (20, "0"), (11, "4"), (21, "0"), (40, "0.5"), (41, "0"), (42, "6.283185307179586"),
            // A quadratic B-spline through (0,0) … (2,0) with control point (1,2): its middle is (1,1).
            (0, "SPLINE"), (70, "8"), (71, "2"), (72, "6"), (73, "3"),
            (40, "0"), (40, "0"), (40, "0"), (40, "1"), (40, "1"), (40, "1"),
            (10, "0"), (20, "0"), (10, "1"), (20, "2"), (10, "2"), (20, "0"),
        ]))
        .unwrap();
        let e = &d.paths[0];
        assert!(e.closed);
        assert!(e.points.iter().all(|p| ((p[0] / 4.0).powi(2) + (p[1] / 2.0).powi(2) - 1.0).abs() < 1e-9));
        let s = &d.paths[1].points;
        assert!(close(s[0], [0.0, 0.0]) && close(*s.last().unwrap(), [2.0, 0.0]));
        assert!(close(s[s.len() / 2], [1.0, 1.0]));
    }

    #[test]
    fn skips_text_and_paper_space_and_rejects_other_formats() {
        let d = read_dxf(&entities(&[
            (0, "TEXT"), (10, "0"), (20, "0"), (1, "Office"),
            (0, "LINE"), (67, "1"), (10, "0"), (20, "0"), (11, "9"), (21, "9"),
            (0, "LINE"), (10, "0"), (20, "0"), (11, "1"), (21, "0"),
        ]))
        .unwrap();
        assert_eq!(d.paths.len(), 1);
        assert!(d.warnings.iter().any(|w| w.contains("1 texts")));
        assert!(read_dxf(b"AC1032\0\0binary").unwrap_err().contains("DWG"));
        assert!(read_dxf(b"AutoCAD Binary DXF\r\n\x1a\0").unwrap_err().contains("binary"));
        assert!(read_dxf(b"hello world").is_err());
        assert!(read_dxf(&entities(&[(0, "TEXT"), (1, "x")])).unwrap_err().contains("no lines"));
    }

    #[test]
    fn unit_guess() {
        assert_eq!(Units::guess(12_000.0), Units::Millimetres);
        assert_eq!(Units::guess(1_200.0), Units::Centimetres);
        assert_eq!(Units::guess(12.0), Units::Metres);
    }
}
