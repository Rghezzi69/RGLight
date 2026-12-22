//! Lighting calculations.
//!
//! Direct illuminance comes from point sources (the inverse-square cosine law);
//! the point-source assumption holds when the distance is at least about five
//! times the largest luminous dimension. Reflected light and shadows in rooms of
//! any outline, with furniture, come from [`radiosity`].

pub mod annual;
pub mod sky;
pub mod emergency;
pub mod site;
pub mod ceiling;
pub mod daylight;
pub mod floor;
pub mod sun;
pub mod geometry;
pub mod metrics;
pub mod radiosity;

use glam::{DQuat, DVec2, DVec3};
use photometry::Photometry;
use rayon::prelude::*;
use std::sync::Arc;

/// One placed luminaire.
#[derive(Clone, Debug)]
pub struct LuminaireInstance {
    pub photometry: Arc<Photometry>,
    /// Photometric centre, metres (X east, Y north, Z up).
    pub position: DVec3,
    /// Rotation about the vertical axis, degrees: turns the C0 plane from +X toward +Y.
    pub rotation_deg: f64,
    /// Tilt away from nadir about the luminaire's lateral (C90) axis, degrees.
    pub tilt_deg: f64,
    /// Dimming / per-luminaire flux multiplier (1.0 = as measured).
    pub dimming: f64,
    /// Turn applied before rotation and tilt: identity for a luminaire aimed down, or
    /// the turn that sets it square to a sloped ceiling.
    pub mount: DQuat,
}

impl LuminaireInstance {
    pub fn new(photometry: Arc<Photometry>, position: DVec3) -> Self {
        Self { photometry, position, rotation_deg: 0.0, tilt_deg: 0.0, dimming: 1.0, mount: DQuat::IDENTITY }
    }

    /// Rotation from the luminaire's photometric frame to the room.
    pub fn orientation(&self) -> DQuat {
        self.mount
            * DQuat::from_rotation_z(self.rotation_deg.to_radians())
            * DQuat::from_rotation_y(self.tilt_deg.to_radians())
    }

    /// Intensity (cd) toward a world-space direction (need not be normalised).
    pub fn intensity_toward(&self, world_dir: DVec3) -> f64 {
        let local = self.orientation().inverse() * world_dir;
        self.photometry.intensity_dir(local.x, local.y, local.z) * self.dimming
    }
}

/// A rectangular grid of calculation points on a plane.
#[derive(Clone, Debug)]
pub struct CalcGrid {
    pub name: String,
    /// Corner of the grid area.
    pub origin: DVec3,
    /// Edge vectors spanning the area (need not be axis-aligned).
    pub u: DVec3,
    pub v: DVec3,
    pub nu: usize,
    pub nv: usize,
    /// Surface normal the illuminance is measured on (e.g. +Z for a workplane).
    pub normal: DVec3,
    /// Which points are calculated, `mask[j * nu + i]`; empty means all of them.
    /// Points outside the room or inside furniture are left out.
    pub mask: Vec<bool>,
}

impl CalcGrid {
    /// Horizontal workplane covering `length × width` at `height`, minus a
    /// border `margin`, with points at cell centres no further than `spacing` apart.
    pub fn horizontal(length: f64, width: f64, height: f64, margin: f64, spacing: f64) -> Self {
        let l = (length - 2.0 * margin).max(0.01);
        let w = (width - 2.0 * margin).max(0.01);
        let sp = spacing.max(0.01);
        Self {
            name: "Workplane".into(),
            origin: DVec3::new(margin, margin, height),
            u: DVec3::new(l, 0.0, 0.0),
            v: DVec3::new(0.0, w, 0.0),
            nu: ((l / sp).ceil() as usize).clamp(1, 2000),
            nv: ((w / sp).ceil() as usize).clamp(1, 2000),
            normal: DVec3::Z,
            mask: Vec::new(),
        }
    }

    /// Horizontal workplane over a room outline: points at least `margin`
    /// from every wall, and not inside any furniture.
    pub fn horizontal_in(
        outline: &[DVec2],
        height: f64,
        margin: f64,
        spacing: f64,
        furniture: &[radiosity::Furniture],
    ) -> Self {
        let (min, max) = outline
            .iter()
            .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
        let span = max - min;
        let mut grid = Self::horizontal(span.x, span.y, height, margin, spacing);
        grid.origin += min.extend(0.0);
        grid.mask = (0..grid.nu * grid.nv)
            .map(|k| {
                let p = grid.point(k % grid.nu, k / grid.nu);
                geometry::contains(outline, p.truncate())
                    && geometry::distance_to_boundary(outline, p.truncate()) >= margin - 1e-9
                    && !furniture.iter().any(|f| f.contains(p))
            })
            .collect();
        grid
    }

    /// Point (i, j) at its cell centre.
    pub fn point(&self, i: usize, j: usize) -> DVec3 {
        self.origin
            + self.u * ((i as f64 + 0.5) / self.nu as f64)
            + self.v * ((j as f64 + 0.5) / self.nv as f64)
    }

    pub fn is_active(&self, i: usize, j: usize) -> bool {
        self.mask.is_empty() || self.mask[j * self.nu + i]
    }
}

/// Grid spacing recommended by EN 12464-1 (Annex): p = 0.2 · 5^log10(d),
/// where d is the longer side of the area in metres; capped at 10 m.
pub fn en12464_spacing(longer_side_m: f64) -> f64 {
    let d = longer_side_m.max(0.1);
    (0.2 * 5f64.powf(d.log10())).min(10.0)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stats {
    pub min: f64,
    pub max: f64,
    pub avg: f64,
    /// Overall uniformity U0 = Emin / Eavg.
    pub u0: f64,
    /// Emin / Emax.
    pub ud: f64,
    /// Number of points included (NaN values are left out).
    pub count: usize,
}

impl Stats {
    pub fn of(values: &[f64]) -> Self {
        let v: Vec<f64> = values.iter().copied().filter(|x| x.is_finite()).collect();
        if v.is_empty() {
            return Self::default();
        }
        let min = v.iter().copied().fold(f64::INFINITY, f64::min);
        let max = v.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let avg = v.iter().sum::<f64>() / v.len() as f64;
        Self {
            min,
            max,
            avg,
            u0: if avg > 0.0 { min / avg } else { 0.0 },
            ud: if max > 0.0 { min / max } else { 0.0 },
            count: v.len(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct GridResult {
    /// Illuminance in lux, `values[j * nu + i]`; NaN for points left out.
    pub values: Vec<f64>,
    pub nu: usize,
    pub nv: usize,
    pub stats: Stats,
}

impl GridResult {
    pub fn at(&self, i: usize, j: usize) -> f64 {
        self.values[j * self.nu + i]
    }
}

/// A luminaire closer than this many times its largest luminous dimension is
/// split into cells (the usual "five times rule" for far-field photometry).
pub const NEAR_FIELD_RATIO: f64 = 5.0;
const MAX_CELLS_PER_SIDE: usize = 24;

/// Sub-sources for a luminaire seen from `distance`: offsets from the
/// photometric centre (room frame) and their share of the intensity. A single
/// cell at the centre when the luminaire is small at that distance.
fn source_cells(lum: &LuminaireInstance, distance: f64) -> Vec<(DVec3, f64)> {
    let ph = &lum.photometry;
    let circular = ph.luminous_length_m < 0.0 || ph.luminous_width_m < 0.0;
    let (len, wid) = if circular {
        let d = ph.luminous_length_m.abs().max(ph.luminous_width_m.abs());
        (d, d)
    } else {
        (ph.luminous_length_m.max(0.0), ph.luminous_width_m.max(0.0))
    };
    let largest = len.max(wid);
    if largest <= 0.0 || distance >= NEAR_FIELD_RATIO * largest {
        return vec![(DVec3::ZERO, 1.0)];
    }
    // Cells no larger than a tenth of the distance keep the error well under 1 %.
    let cell = (distance / (2.0 * NEAR_FIELD_RATIO)).max(1e-3);
    let n_len = ((len / cell).ceil() as usize).clamp(1, MAX_CELLS_PER_SIDE);
    let n_wid = ((wid / cell).ceil() as usize).clamp(1, MAX_CELLS_PER_SIDE);
    let rot = lum.orientation();
    let mut cells = Vec::with_capacity(n_len * n_wid);
    for i in 0..n_len {
        for j in 0..n_wid {
            // Local x along C0 (length), y along C90 (width), in the luminous plane.
            let x = (i as f64 + 0.5) / n_len as f64 - 0.5;
            let y = (j as f64 + 0.5) / n_wid as f64 - 0.5;
            if circular && x * x + y * y > 0.25 {
                continue;
            }
            cells.push((rot * DVec3::new(x * len, y * wid, 0.0), 1.0));
        }
    }
    let share = 1.0 / cells.len().max(1) as f64;
    for c in &mut cells {
        c.1 = share;
    }
    cells
}

/// Direct illuminance (lux) at `point` on a surface with `normal`. Luminaires
/// are point sources in the far field and are split into cells of their
/// luminous opening when the point is close (see [`NEAR_FIELD_RATIO`]).
pub fn direct_illuminance(luminaires: &[LuminaireInstance], point: DVec3, normal: DVec3) -> f64 {
    direct_illuminance_with(luminaires, point, normal, None)
}

/// Direct illuminance (lux) with shadows: a luminaire (or a cell of it)
/// contributes nothing when `occluders` block its line of sight to the point.
pub fn direct_illuminance_with(
    luminaires: &[LuminaireInstance],
    point: DVec3,
    normal: DVec3,
    occluders: Option<&radiosity::Occluders>,
) -> f64 {
    let n = normal.normalize_or_zero();
    luminaires
        .iter()
        .map(|lum| {
            let distance = (point - lum.position).length();
            source_cells(lum, distance)
                .into_iter()
                .map(|(offset, share)| {
                    let from = lum.position + offset;
                    let to_point = point - from;
                    let d2 = to_point.length_squared();
                    if d2 < 1e-12 {
                        return 0.0;
                    }
                    let dir = to_point / d2.sqrt();
                    let cos_incidence = -dir.dot(n);
                    if cos_incidence <= 0.0 || occluders.is_some_and(|o| o.blocked(from, point)) {
                        return 0.0;
                    }
                    share * lum.intensity_toward(dir) * cos_incidence / d2
                })
                .sum::<f64>()
        })
        .sum()
}

pub fn grid_values(grid: &CalcGrid, f: impl Fn(DVec3) -> f64 + Sync) -> GridResult {
    let values: Vec<f64> = (0..grid.nu * grid.nv)
        .into_par_iter()
        .map(|k| {
            let (i, j) = (k % grid.nu, k / grid.nu);
            if grid.is_active(i, j) { f(grid.point(i, j)) } else { f64::NAN }
        })
        .collect();
    let stats = Stats::of(&values);
    GridResult { values, nu: grid.nu, nv: grid.nv, stats }
}

/// Direct illuminance on every grid point, times the maintenance factor (no shadows).
pub fn compute_grid(luminaires: &[LuminaireInstance], grid: &CalcGrid, maintenance_factor: f64) -> GridResult {
    grid_values(grid, |p| direct_illuminance(luminaires, p, grid.normal) * maintenance_factor)
}

/// Direct illuminance with the solution's shadows, times the maintenance factor.
pub fn compute_grid_direct(
    luminaires: &[LuminaireInstance],
    grid: &CalcGrid,
    maintenance_factor: f64,
    solution: &radiosity::RadiositySolution,
) -> GridResult {
    grid_values(grid, |p| solution.direct_at(luminaires, p, grid.normal) * maintenance_factor)
}

/// Direct plus reflected illuminance on every grid point, with shadows,
/// times the maintenance factor. With no solution this is direct light only.
pub fn compute_grid_total(
    luminaires: &[LuminaireInstance],
    grid: &CalcGrid,
    maintenance_factor: f64,
    solution: Option<&radiosity::RadiositySolution>,
) -> GridResult {
    let Some(sol) = solution else {
        return compute_grid(luminaires, grid, maintenance_factor);
    };
    grid_values(grid, |p| {
        (sol.direct_at(luminaires, p, grid.normal) + sol.indirect_at(p, grid.normal)) * maintenance_factor
    })
}

/// Positions for a regular `rows × cols` array filling a `length × width`
/// room, half a spacing from each wall, at mounting height `z`.
pub fn array_layout(length: f64, width: f64, rows: usize, cols: usize, z: f64) -> Vec<DVec3> {
    let (rows, cols) = (rows.max(1), cols.max(1));
    let (sx, sy) = (length / cols as f64, width / rows as f64);
    (0..rows)
        .flat_map(|r| (0..cols).map(move |c| DVec3::new(sx * (c as f64 + 0.5), sy * (r as f64 + 0.5), z)))
        .collect()
}

/// A `rows × cols` array over the outline's bounding box, keeping only the
/// positions that fall inside the room.
pub fn array_layout_in(outline: &[DVec2], rows: usize, cols: usize, z: f64) -> Vec<DVec3> {
    let (min, max) = outline
        .iter()
        .fold((DVec2::INFINITY, DVec2::NEG_INFINITY), |(lo, hi), &p| (lo.min(p), hi.max(p)));
    let span = max - min;
    array_layout(span.x, span.y, rows, cols, z)
        .into_iter()
        .map(|p| p + min.extend(0.0))
        .filter(|p| geometry::contains(outline, p.truncate()))
        .collect()
}
#[cfg(test)]
mod tests {
    use super::*;
    use photometry::{PhotometricType, SourceFormat, Symmetry};

    fn uniform(cd: f64) -> Arc<Photometry> {
        Arc::new(Photometry {
            format: SourceFormat::Ies,
            manufacturer: String::new(),
            luminaire: "test".into(),
            catalog_number: String::new(),
            metadata: vec![],
            photometric_type: PhotometricType::C,
            symmetry: Symmetry::Rotational,
            h_angles: vec![0.0],
            v_angles: vec![0.0, 90.0, 180.0],
            candela: vec![vec![cd, cd, cd]],
            lamp_lumens: None,
            input_watts: None,
            luminous_width_m: 0.0,
            luminous_length_m: 0.0,
            luminous_height_m: 0.0,
            warnings: vec![],
        })
    }

    /// Only emits straight down (gamma 0–10°), for orientation tests.
    fn spot() -> Arc<Photometry> {
        let mut p = (*uniform(0.0)).clone();
        p.v_angles = vec![0.0, 10.0, 11.0, 180.0];
        p.candela = vec![vec![1000.0, 1000.0, 0.0, 0.0]];
        Arc::new(p)
    }

    #[test]
    fn inverse_square_directly_below() {
        let l = [LuminaireInstance::new(uniform(1000.0), DVec3::new(0.0, 0.0, 2.0))];
        let e = direct_illuminance(&l, DVec3::ZERO, DVec3::Z);
        assert!((e - 250.0).abs() < 1e-9);
    }

    #[test]
    fn cosine_cubed_off_axis() {
        let h = 2.0;
        let l = [LuminaireInstance::new(uniform(1000.0), DVec3::new(0.0, 0.0, h))];
        let e = direct_illuminance(&l, DVec3::new(h, 0.0, 0.0), DVec3::Z); // θ = 45°
        let expect = 1000.0 * 45f64.to_radians().cos().powi(3) / (h * h);
        assert!((e - expect).abs() < 1e-9);
    }

    #[test]
    fn surfaces_facing_away_receive_nothing() {
        let l = [LuminaireInstance::new(uniform(1000.0), DVec3::new(0.0, 0.0, 2.0))];
        assert_eq!(direct_illuminance(&l, DVec3::ZERO, -DVec3::Z), 0.0);
    }

    #[test]
    fn tilt_redirects_beam() {
        let mut lum = LuminaireInstance::new(spot(), DVec3::new(0.0, 0.0, 2.0));
        let below = DVec3::ZERO;
        assert!(direct_illuminance(&[lum.clone()], below, DVec3::Z) > 0.0);
        lum.tilt_deg = 90.0; // beam now horizontal
        assert_eq!(direct_illuminance(&[lum.clone()], below, DVec3::Z), 0.0);
        // A wall in the beam's new direction is lit.
        let beam = lum.orientation() * -DVec3::Z;
        let wall_point = lum.position + beam * 3.0;
        assert!(direct_illuminance(&[lum], wall_point, -beam) > 0.0);
    }

    #[test]
    fn grid_superposition_and_stats() {
        let p = uniform(500.0);
        let lums: Vec<_> = array_layout(4.0, 4.0, 2, 2, 3.0)
            .into_iter()
            .map(|pos| LuminaireInstance::new(p.clone(), pos))
            .collect();
        let grid = CalcGrid::horizontal(4.0, 4.0, 0.8, 0.0, 0.5);
        let r = compute_grid(&lums, &grid, 0.8);
        assert_eq!((r.nu, r.nv), (8, 8));
        let manual: f64 = lums
            .iter()
            .map(|l| direct_illuminance(std::slice::from_ref(l), grid.point(3, 5), DVec3::Z))
            .sum::<f64>()
            * 0.8;
        assert!((r.at(3, 5) - manual).abs() < 1e-9);
        assert!(r.stats.min <= r.stats.avg && r.stats.avg <= r.stats.max);
        // Symmetric layout ⇒ symmetric result.
        assert!((r.at(0, 0) - r.at(7, 7)).abs() < 1e-9);
    }

    #[test]
    fn en12464_grid_spacing() {
        assert!((en12464_spacing(10.0) - 1.0).abs() < 1e-9);
        assert!((en12464_spacing(1.0) - 0.2).abs() < 1e-9);
    }
}
