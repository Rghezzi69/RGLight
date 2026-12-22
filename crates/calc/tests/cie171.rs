//! Accuracy checks modelled on the analytical test cases of CIE 171:2006
//! "Test cases to assess the accuracy of lighting computer programs".
//!
//! Each case builds the scene described, computes it with RGLight and
//! compares the result with a reference that does not use RGLight's code:
//! a closed-form solution or a brute-force numerical integration written out
//! here. The geometry and values are chosen for these tests; they follow the
//! physics of the CIE cases but are not copied from the document, so the
//! numbers are not the CIE tables themselves.
//!
//! Run with `cargo test -p calc --test cie171 -- --nocapture` to print the
//! comparison tables (also summarised in VALIDATION.md).

use calc::radiosity::{self, Reflectances, Scene, Surface};
use calc::{direct_illuminance, LuminaireInstance};
use glam::DVec3;
use photometry::{PhotometricType, Photometry, SourceFormat, Symmetry};
use std::f64::consts::PI;
use std::sync::Arc;

// ------------------------------------------------------------------ helpers

/// Rotationally symmetric photometry from a function of gamma (degrees), 0.5° steps.
fn photometry(name: &str, f: impl Fn(f64) -> f64, length: f64, width: f64) -> Arc<Photometry> {
    let v_angles: Vec<f64> = (0..=360).map(|k| k as f64 * 0.5).collect();
    let candela = vec![v_angles.iter().map(|&g| f(g)).collect()];
    Arc::new(Photometry {
        format: SourceFormat::Ies,
        manufacturer: String::new(),
        luminaire: name.into(),
        catalog_number: String::new(),
        metadata: vec![],
        photometric_type: PhotometricType::C,
        symmetry: Symmetry::Rotational,
        h_angles: vec![0.0],
        v_angles,
        candela,
        lamp_lumens: None,
        input_watts: None,
        luminous_width_m: width,
        luminous_length_m: length,
        luminous_height_m: 0.0,
        warnings: vec![],
    })
}

fn isotropic(cd: f64) -> Arc<Photometry> {
    photometry("isotropic", |_| cd, 0.0, 0.0)
}

/// Downward Lambertian emitter of luminance `l` (cd/m²) and size a × b:
/// I(γ) = L·A·cos γ below the horizon, nothing above.
fn lambertian_panel(l: f64, a: f64, b: f64) -> Arc<Photometry> {
    lambertian_with_size(l * a * b, a, b)
}

/// I(γ) = I0·cos γ below the horizon, with the given luminous size (0 = a point).
fn lambertian_with_size(i0: f64, a: f64, b: f64) -> Arc<Photometry> {
    photometry("panel", move |g| if g < 90.0 { i0 * g.to_radians().cos() } else { 0.0 }, a, b)
}

/// Collects (case, reference, computed) rows and prints them as a table.
struct Table {
    title: &'static str,
    rows: Vec<(String, f64, f64)>,
}

impl Table {
    fn new(title: &'static str) -> Self {
        Self { title, rows: Vec::new() }
    }

    fn add(&mut self, case: impl Into<String>, reference: f64, computed: f64) {
        self.rows.push((case.into(), reference, computed));
    }

    fn rel(reference: f64, computed: f64) -> f64 {
        if reference.abs() < 1e-12 { computed.abs() } else { (computed - reference) / reference }
    }

    /// Print the table and return the largest relative error.
    fn finish(&self) -> f64 {
        println!("\n{}", self.title);
        println!("{:<44} {:>12} {:>12} {:>9}", "case", "reference", "RGLight", "error");
        let mut worst: f64 = 0.0;
        for (case, r, c) in &self.rows {
            let e = Self::rel(*r, *c);
            worst = worst.max(e.abs());
            println!("{case:<44} {r:>12.3} {c:>12.3} {:>8.2}%", e * 100.0);
        }
        println!("largest error {:.3} %", worst * 100.0);
        worst
    }
}

// ------------------------------------------------- 1. point source (direct)

/// CIE 171 point-source case: direct illuminance from a point source with a
/// known intensity distribution on horizontal, vertical and inclined planes.
/// Reference: E = I(θ)·cos ε / d², evaluated directly.
#[test]
fn tc1_point_source() {
    // A distribution that varies strongly with angle: I = 1000·(1 + 2 cos γ) below, 300 above.
    let law = |g: f64| if g <= 90.0 { 1000.0 * (1.0 + 2.0 * g.to_radians().cos()) } else { 1000.0 * (1.0 - 0.7 * (g - 90.0) / 90.0) };
    let lum = [LuminaireInstance::new(photometry("test law", law, 0.0, 0.0), DVec3::new(0.0, 0.0, 3.0))];
    let mut t = Table::new("TC1 point source: direct illuminance (lx)");
    let planes = [
        ("horizontal, facing up", DVec3::Z),
        ("vertical, facing -x", -DVec3::X),
        ("inclined 45°", DVec3::new(-1.0, 0.0, 1.0).normalize()),
    ];
    for (name, n) in planes {
        for p in [DVec3::new(0.0, 0.0, 0.0), DVec3::new(1.0, 0.5, 0.0), DVec3::new(2.5, 0.0, 0.8), DVec3::new(4.0, 3.0, 1.5), DVec3::new(1.0, 0.0, 3.8)] {
            let d = p - lum[0].position;
            let g = (-d.z / d.length()).clamp(-1.0, 1.0).acos().to_degrees();
            let cos_e = (-d.normalize()).dot(n);
            let reference = if cos_e > 0.0 { law(g) * cos_e / d.length_squared() } else { 0.0 };
            t.add(format!("{name} at ({:.1}, {:.1}, {:.1})", p.x, p.y, p.z), reference, direct_illuminance(&lum, p, n));
        }
    }
    let worst = t.finish();
    assert!(worst < 0.001, "point source error {:.3} %", worst * 100.0);
}

// -------------------------------------------- 2. area source (near field)

/// Lambertian rectangle a × b in the plane z = h, receiver at the origin
/// facing up, rectangle spanning [x1, x2] × [y1, y2]: closed-form
/// configuration factor by superposition of corner rectangles.
fn parallel_rectangle_factor(x1: f64, x2: f64, y1: f64, y2: f64, h: f64) -> f64 {
    // Factor to a rectangle with one corner above the point, sides X·h, Y·h (odd in X and Y).
    let corner = |x: f64, y: f64| {
        let (x, y) = (x / h, y / h);
        let (sx, sy) = ((1.0 + x * x).sqrt(), (1.0 + y * y).sqrt());
        (x / sx * (y / sx).atan() + y / sy * (x / sy).atan()) / (2.0 * PI)
    };
    corner(x2, y2) - corner(x1, y2) - corner(x2, y1) + corner(x1, y1)
}

/// Brute-force: sum L·cos θs·cos θr / d² over a fine grid on the source.
fn brute_force_panel(l: f64, a: f64, b: f64, centre: DVec3, p: DVec3, n: DVec3) -> f64 {
    let k = 600;
    let da = a * b / (k * k) as f64;
    let mut e = 0.0;
    for i in 0..k {
        for j in 0..k {
            let s = centre + DVec3::new(((i as f64 + 0.5) / k as f64 - 0.5) * a, ((j as f64 + 0.5) / k as f64 - 0.5) * b, 0.0);
            let d = p - s;
            let d2 = d.length_squared();
            let dir = d / d2.sqrt();
            let cos_s = -dir.z; // source faces down
            let cos_r = -dir.dot(n);
            if cos_s > 0.0 && cos_r > 0.0 {
                e += l * cos_s * cos_r / d2 * da;
            }
        }
    }
    e
}

/// CIE 171 area-source case: a large Lambertian luminous surface close to the
/// points. A point-source model fails here; RGLight splits the luminaire
/// into cells when a point is nearer than five times its size.
#[test]
fn tc2_area_source() {
    let (l, a, b) = (2000.0, 1.2, 0.6); // cd/m², m
    let centre = DVec3::new(0.0, 0.0, 3.0);
    let lum = [LuminaireInstance::new(lambertian_panel(l, a, b), centre)];
    let mut point_model = lum[0].clone();
    point_model.photometry = lambertian_with_size(l * a * b, 0.0, 0.0);
    let point_model = [point_model];

    let mut t = Table::new("TC2 area source 1.2 × 0.6 m, L = 2000 cd/m²: direct illuminance (lx)");
    let mut t_point = Table::new("TC2 same points, luminaire treated as a point (far-field only)");
    // Horizontal receivers below the panel at several distances, centred and off-centre.
    for h in [0.25, 0.5, 1.0, 2.0, 4.0] {
        for (x, y) in [(0.0, 0.0), (0.6, 0.3), (1.5, 0.0)] {
            let p = DVec3::new(x, y, centre.z - h);
            let f = parallel_rectangle_factor(-a / 2.0 - x, a / 2.0 - x, -b / 2.0 - y, b / 2.0 - y, h);
            let reference = PI * l * f;
            let name = format!("horizontal, {h:.2} m below, offset ({x:.1}, {y:.1})");
            t.add(name.clone(), reference, direct_illuminance(&lum, p, DVec3::Z));
            t_point.add(name, reference, direct_illuminance(&point_model, p, DVec3::Z));
        }
    }
    // Vertical receivers on a wall 0.3 m from the panel's long edge (brute-force reference).
    for drop in [0.1, 0.3, 0.6, 1.2] {
        let p = DVec3::new(0.2, b / 2.0 + 0.3, centre.z - drop);
        let n = -DVec3::Y;
        let reference = brute_force_panel(l, a, b, centre, p, n);
        let name = format!("wall 0.3 m from edge, {drop:.1} m below");
        t.add(name.clone(), reference, direct_illuminance(&lum, p, n));
        t_point.add(name, reference, direct_illuminance(&point_model, p, n));
    }
    // The closed form agrees with the brute-force integration.
    let check = brute_force_panel(l, a, b, centre, DVec3::new(0.6, 0.3, 2.5), DVec3::Z);
    let closed = PI * l * parallel_rectangle_factor(-a / 2.0 - 0.6, a / 2.0 - 0.6, -b / 2.0 - 0.3, b / 2.0 - 0.3, 0.5);
    assert!(Table::rel(closed, check).abs() < 1e-4, "references disagree: {closed} vs {check}");

    let worst = t.finish();
    let worst_point = t_point.finish();
    assert!(worst < 0.02, "area source error {:.2} %", worst * 100.0);
    assert!(worst_point > 0.2, "the point model should fail this case ({:.1} %)", worst_point * 100.0);
}

// ------------------------------------- 3. light reflected by one surface

/// Room with only the floor reflecting (walls and ceiling black), so the
/// reflected light is exactly one bounce: M(x) = ρ·E(x) on the floor.
/// Reference: integrate M(x)·cos θ₁·cos θ₂ / (π d²) over the floor on a fine
/// grid, using the analytic direct illuminance of an isotropic point source.
#[test]
fn tc3_reflection_from_one_surface() {
    let (len, wid, ht, rho, cd) = (4.0, 3.0, 2.8, 0.6, 1000.0);
    let src = DVec3::new(1.2, 1.0, 2.5);
    let refl = Reflectances { ceiling: 0.0, walls: 0.0, floor: rho };
    let mut scene = Scene::rectangle(len, wid, ht, refl);
    scene.max_patches = 3000;
    let lum = [LuminaireInstance::new(isotropic(cd), src)];
    let sol = radiosity::solve(&scene, &lum, 1e-9);

    let floor_m = |x: f64, y: f64| {
        let d = DVec3::new(x, y, 0.0) - src;
        rho * cd * (-d.z / d.length()) / d.length_squared()
    };
    let k = 400;
    let (dx, dy) = (len / k as f64, wid / k as f64);
    let reference = |p: DVec3, n: DVec3| {
        let mut e = 0.0;
        for i in 0..k {
            for j in 0..k {
                let q = DVec3::new((i as f64 + 0.5) * dx, (j as f64 + 0.5) * dy, 0.0);
                let d = p - q;
                let d2 = d.length_squared();
                let dir = d / d2.sqrt();
                let (cos_floor, cos_recv) = (dir.z, -dir.dot(n));
                if cos_floor > 0.0 && cos_recv > 0.0 {
                    e += floor_m(q.x, q.y) * cos_floor * cos_recv / (PI * d2) * dx * dy;
                }
            }
        }
        e
    };

    let mut t = Table::new("TC3 one reflecting surface (floor ρ = 0.6): reflected illuminance (lx)");
    for (name, p, n) in [
        ("ceiling above source", DVec3::new(1.2, 1.0, ht), -DVec3::Z),
        ("ceiling centre", DVec3::new(2.0, 1.5, ht), -DVec3::Z),
        ("ceiling far corner", DVec3::new(3.7, 2.7, ht), -DVec3::Z),
        ("wall x = 0, 1.0 m high", DVec3::new(0.0, 1.5, 1.0), DVec3::X),
        ("wall x = 4, 0.3 m high", DVec3::new(len, 1.0, 0.3), -DVec3::X),
        ("wall y = 3, 2.0 m high", DVec3::new(2.0, wid, 2.0), -DVec3::Y),
    ] {
        t.add(name, reference(p, n), sol.indirect_at(p, n));
    }
    let worst = t.finish();
    assert!(worst < 0.03, "one-bounce error {:.2} %", worst * 100.0);
}

// ---------------------------------------------- 4. diffuse inter-reflection

/// Closed box with the same reflectance ρ on every surface and an isotropic
/// source inside. Flux balance gives the average reflected illuminance
/// exactly, whatever the shape: Ē_ind = ρ·Φ / ((1 − ρ)·A).
#[test]
fn tc4_interreflections_in_a_closed_box() {
    let (len, wid, ht, cd) = (4.0, 4.0, 4.0, 1000.0);
    let phi = 4.0 * PI * cd;
    let area = 2.0 * (len * wid + len * ht + wid * ht);
    let lum = [LuminaireInstance::new(isotropic(cd), DVec3::new(2.0, 2.0, 2.0))];
    let mut t = Table::new("TC4 closed 4 m cube, uniform ρ, isotropic source Φ = 12 566 lm: average reflected illuminance (lx)");
    let mut t_direct = Table::new("TC4 flux received directly by the surfaces (lm)");
    for rho in [0.0, 0.2, 0.5, 0.8, 0.9] {
        let refl = Reflectances { ceiling: rho, walls: rho, floor: rho };
        let sol = radiosity::solve(&Scene::rectangle(len, wid, ht, refl), &lum, 1e-10);
        let (mut indirect, mut direct_flux) = (0.0, 0.0);
        for (k, p) in sol.patches.iter().enumerate() {
            let total = if rho > 0.0 { sol.exitance[k] / p.reflectance } else { sol.direct[k] };
            indirect += (total - sol.direct[k]) * p.area;
            direct_flux += sol.direct[k] * p.area;
        }
        let reference = rho * phi / ((1.0 - rho) * area);
        t.add(format!("ρ = {rho:.1}"), reference, indirect / area);
        if rho == 0.0 {
            t_direct.add("all surfaces", phi, direct_flux);
        }
        // Every surface type gets reflected light of the right order.
        if rho > 0.0 {
            let floor = sol.average_illuminance(|s| s == Surface::Floor);
            let ceiling = sol.average_illuminance(|s| s == Surface::Ceiling);
            assert!((floor - ceiling).abs() / floor < 0.02, "symmetric box: floor {floor} vs ceiling {ceiling}");
        }
    }
    let worst = t.finish().max(t_direct.finish());
    assert!(worst < 0.01, "inter-reflection error {:.2} %", worst * 100.0);
}

// ------------------------------------------- 5. configuration factors

/// Configuration factor from a point on the floor to a wall rectangle that
/// meets the floor (perpendicular planes), against an independent integration of the
/// exact strip formula (not the polygon contour formula RGLight uses).
#[test]
fn tc5_perpendicular_configuration_factor() {
    // Element at distance c from the wall line, rectangle of width w (centred
    // on the element's foot point side, from 0 to w) and height h.
    let closed = perpendicular;
    let mut t = Table::new("TC5 configuration factor, floor point to perpendicular wall rectangle");
    for (c, w, h) in [(0.5, 1.0, 1.0), (1.0, 2.0, 3.0), (2.0, 4.0, 1.0), (0.2, 3.0, 2.5)] {
        let poly = [DVec3::new(0.0, c, 0.0), DVec3::new(w, c, 0.0), DVec3::new(w, c, h), DVec3::new(0.0, c, h)];
        let f = radiosity::form_factor_point_to_polygon(DVec3::ZERO, DVec3::Z, &poly);
        t.add(format!("c = {c}, w = {w}, h = {h}"), closed(c, w, h), f);
    }
    let worst = t.finish();
    assert!(worst < 1e-6, "configuration factor error {worst:e}");
}

/// Factor from a horizontal element at the origin (normal +z) to the
/// rectangle x ∈ [0, w], z ∈ [0, h] in the vertical plane y = c, found by
/// integrating the exact expression for an infinitesimal vertical strip
/// (independent of the polygon contour formula used by RGLight).
fn perpendicular(c: f64, w: f64, h: f64) -> f64 {
    // Strip at x of width dx, height h: dF = (1/π) ∫0^h c·z... use the closed
    // inner integral over z: ∫0^h z / (r² + z²)² dz = ½ (1/r² − 1/(r² + h²)),
    // where r² = x² + c², and cos θ₁ = z/d, cos θ₂ = c/d.
    let k = 200_000;
    let dx = w / k as f64;
    let mut f = 0.0;
    for i in 0..k {
        let x = (i as f64 + 0.5) * dx;
        let r2 = x * x + c * c;
        f += c / PI * 0.5 * (1.0 / r2 - 1.0 / (r2 + h * h)) * dx;
    }
    f
}

// ================================================================ daylight
//
// Daylight cases modelled on the CIE 171 daylighting cases: directional
// transmittance of clear glass, sky component through roof and façade
// openings (unglazed and glazed) under the uniform and CIE overcast skies,
// the externally reflected component from the ground, and the internally
// reflected component. Outdoor horizontal illuminance is 100 lx, so every
// value is a daylight factor in per cent.

use calc::daylight::{self, Daylight, DaylightSettings, Opening, Placement, Sky};
use glam::DVec2;

const OUTDOOR: f64 = 100.0;

/// Sky luminance written out independently of the library: uniform L = E/π;
/// CIE overcast L = Lz (1 + 2 sin γ)/3 with E_h = 7π Lz / 9.
fn sky_luminance(sky: Sky, dir: DVec3) -> f64 {
    match sky {
        Sky::Uniform => OUTDOOR / PI,
        Sky::CieOvercast => OUTDOOR * 9.0 / (7.0 * PI) * (1.0 + 2.0 * dir.z) / 3.0,
        // The distribution's own formula; its scale is checked on its own in TC22.
        Sky::General { distribution, scale, .. } => scale * distribution.relative(dir),
    }
}

/// Brute force over a fine grid on the opening origin + s·u + t·v (inward
/// normal `nw`): Σ L · τ · cos θr · cos θw / d² · dA.
#[allow(clippy::too_many_arguments)]
fn brute_force_opening(
    origin: DVec3,
    u: DVec3,
    v: DVec3,
    nw: DVec3,
    sky: Sky,
    ground_reflectance: f64,
    tau: impl Fn(f64) -> f64,
    p: DVec3,
    n: DVec3,
) -> f64 {
    let k = 1000;
    let da = u.cross(v).length() / (k * k) as f64;
    let ground = ground_reflectance * OUTDOOR / PI;
    let mut e = 0.0;
    for i in 0..k {
        for j in 0..k {
            let s = origin + u * ((i as f64 + 0.5) / k as f64) + v * ((j as f64 + 0.5) / k as f64);
            let d = s - p;
            let d2 = d.length_squared();
            let dir = d / d2.sqrt();
            let (cos_r, cos_w) = (dir.dot(n), -dir.dot(nw));
            if cos_r > 0.0 && cos_w > 0.0 {
                let l = if dir.z >= 0.0 { sky_luminance(sky, dir) } else { ground };
                e += l * tau(cos_w) * cos_r * cos_w / d2 * da;
            }
        }
    }
    e
}

/// A 6 × 4 × 3 m room with one rooflight, 2 × 1 m, centred at (3, 2).
fn roof_scene(transmittance: f64, glazed: bool) -> Scene {
    let mut s = Scene::rectangle(6.0, 4.0, 3.0, Reflectances::default());
    s.openings.push(Opening {
        placement: Placement::Roof { centre: DVec2::new(3.0, 2.0), size: DVec2::new(2.0, 1.0), rotation_deg: 0.0 },
        transmittance,
        glazed,
        depth: 0.0,
        internal: false,
        shading: Default::default(),
    });
    s
}

/// A 6 × 5 × 3 m room with one window in wall 1 (y = 0): x 1–3 m, sill 1.0 m, head 2.2 m.
fn facade_scene(transmittance: f64, glazed: bool) -> Scene {
    let mut s = Scene::rectangle(6.0, 5.0, 3.0, Reflectances::default());
    s.openings.push(Opening {
        placement: Placement::Wall { wall: 0, start: 1.0, end: 3.0, bottom: 1.0, top: 2.2 },
        transmittance,
        glazed,
        depth: 0.0,
        internal: false,
        shading: Default::default(),
    });
    s
}

fn roof_brute(sky: Sky, tau: impl Fn(f64) -> f64, p: DVec3) -> f64 {
    let o = DVec3::new(2.0, 1.5, 3.0);
    brute_force_opening(o, DVec3::X * 2.0, DVec3::Y, -DVec3::Z, sky, 0.0, tau, p, DVec3::Z)
}

fn facade_brute(sky: Sky, ground: f64, tau: impl Fn(f64) -> f64, p: DVec3, n: DVec3) -> f64 {
    let o = DVec3::new(1.0, 0.0, 1.0);
    brute_force_opening(o, DVec3::X * 2.0, DVec3::Z * 1.2, DVec3::Y, sky, ground, tau, p, n)
}

const ROOF_POINTS: [(f64, f64, f64); 5] = [(3.0, 2.0, 0.0), (3.0, 2.0, 0.85), (4.5, 2.0, 0.85), (1.0, 0.5, 0.0), (3.5, 2.2, 2.0)];

/// Sky component under an unglazed rooflight: uniform sky against the closed
/// form (configuration factor), CIE overcast sky against brute force.
#[test]
fn tc6_roof_opening_unglazed() {
    let mut t = Table::new("TC6 sky component (%) under an unglazed rooflight 2 × 1 m, 3 m high");
    for sky in [Sky::Uniform, Sky::CieOvercast] {
        let d = Daylight::new(&roof_scene(1.0, false), DaylightSettings { sky, ground_reflectance: 0.0 });
        for (x, y, z) in ROOF_POINTS {
            let p = DVec3::new(x, y, z);
            let reference = match sky {
                // Sky luminance E/π times π · F gives 100 · F.
                Sky::Uniform => OUTDOOR * parallel_rectangle_factor(2.0 - x, 4.0 - x, 1.5 - y, 2.5 - y, 3.0 - z),
                Sky::CieOvercast => roof_brute(sky, |_| 1.0, p),
                Sky::General { .. } => unreachable!("the analytical cases use the symmetric skies"),
            };
            t.add(format!("{sky:?} at ({x}, {y}, {z})"), reference, d.direct_at(p, DVec3::Z, None));
        }
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

/// Clear glass: transmittance of one pane against textbook Fresnel values
/// for n = 1.5 (normal incidence, 45°, and Brewster's angle where p-polarised
/// light is not reflected at all).
#[test]
fn tc7_glass_directional_transmittance() {
    let mut t = Table::new("TC7 transmittance of a clear pane, n = 1.5");
    let pane = |rs: f64, rp: f64| 0.5 * ((1.0 - rs) / (1.0 + rs) + (1.0 - rp) / (1.0 + rp));
    // Normal incidence: r = ((n − 1)/(n + 1))² = 0.04 for both polarisations.
    t.add("0°", pane(0.04, 0.04), daylight::pane_transmittance(1.5, 1.0));
    // 45°: Rs = 0.0920, Rp = 0.0085 (Hecht, Optics, table of Fresnel coefficients).
    t.add("45°", pane(0.0920, 0.0085), daylight::pane_transmittance(1.5, 45f64.to_radians().cos()));
    // Brewster's angle atan(1.5) = 56.31°: Rp = 0, Rs = ((n² − 1)/(n² + 1))².
    let rs_b = ((1.5f64 * 1.5 - 1.0) / (1.5 * 1.5 + 1.0)).powi(2);
    t.add("56.31° (Brewster)", pane(rs_b, 0.0), daylight::pane_transmittance(1.5, 1.5f64.atan().cos()));
    t.add("90° (grazing)", 0.0, daylight::pane_transmittance(1.5, 0.0));
    let worst = t.finish();
    // The 45° reference is rounded to four decimals.
    assert!(worst < 2e-4, "worst error {:.4} %", worst * 100.0);
}

/// Sky component under a glazed rooflight (transmittance 0.8 at normal
/// incidence, falling off as for clear glass), CIE overcast sky.
#[test]
fn tc8_roof_opening_glazed() {
    let mut t = Table::new("TC8 sky component (%) under a glazed rooflight, CIE overcast sky");
    let d = Daylight::new(&roof_scene(0.8, true), DaylightSettings { sky: Sky::CieOvercast, ground_reflectance: 0.0 });
    for (x, y, z) in ROOF_POINTS {
        let p = DVec3::new(x, y, z);
        let reference = roof_brute(Sky::CieOvercast, |c| 0.8 * daylight::glazing_angle_factor(c), p);
        t.add(format!("({x}, {y}, {z})"), reference, d.direct_at(p, DVec3::Z, None));
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

/// Sky and externally reflected components through an unglazed window.
/// Uniform sky against closed forms: a floor point sees only sky (perpendicular
/// configuration factor); a vertical plane facing the window at 1.6 m sees sky
/// above the horizon and ground (reflectance 0.2) below it (parallel factors).
/// CIE overcast sky against brute force.
#[test]
fn tc9_facade_opening_unglazed() {
    let g = 0.2;
    let mut t = Table::new("TC9 sky + ground (%) through an unglazed window 2 × 1.2 m, sill 1 m");
    for sky in [Sky::Uniform, Sky::CieOvercast] {
        let d = Daylight::new(&facade_scene(1.0, false), DaylightSettings { sky, ground_reflectance: g });
        // Floor points, facing up.
        for (x, y) in [(2.0, 1.0), (2.0, 2.5), (4.5, 1.5), (0.5, 4.0)] {
            let p = DVec3::new(x, y, 0.0);
            let reference = match sky {
                Sky::Uniform => {
                    // Window x ∈ [1, 3] − x, z ∈ [1, 2.2], at distance y: corner superposition.
                    let f = |w: f64, h: f64| perpendicular(y, w, h);
                    OUTDOOR * (f(3.0 - x, 2.2) - f(3.0 - x, 1.0) - f(1.0 - x, 2.2) + f(1.0 - x, 1.0))
                }
                Sky::CieOvercast => facade_brute(sky, g, |_| 1.0, p, DVec3::Z),
                Sky::General { .. } => unreachable!("the analytical cases use the symmetric skies"),
            };
            t.add(format!("{sky:?}, floor ({x}, {y})"), reference, d.direct_at(p, DVec3::Z, None));
        }
        // Vertical planes facing the window at eye level 1.6 m.
        for (x, y) in [(2.0, 1.5), (3.5, 2.0), (2.0, 4.0)] {
            let p = DVec3::new(x, y, 1.6);
            let reference = match sky {
                Sky::Uniform => {
                    let above = parallel_rectangle_factor(1.0 - x, 3.0 - x, 0.0, 0.6, y);
                    let below = parallel_rectangle_factor(1.0 - x, 3.0 - x, -0.6, 0.0, y);
                    OUTDOOR * (above + g * below)
                }
                Sky::CieOvercast => facade_brute(sky, g, |_| 1.0, p, -DVec3::Y),
                Sky::General { .. } => unreachable!("the analytical cases use the symmetric skies"),
            };
            t.add(format!("{sky:?}, vertical ({x}, {y}, 1.6)"), reference, d.direct_at(p, -DVec3::Y, None));
        }
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

/// Sky and ground through a glazed window (transmittance 0.7), CIE overcast sky.
#[test]
fn tc10_facade_opening_glazed() {
    let g = 0.2;
    let mut t = Table::new("TC10 sky + ground (%) through a glazed window, CIE overcast sky");
    let d = Daylight::new(&facade_scene(0.7, true), DaylightSettings { sky: Sky::CieOvercast, ground_reflectance: g });
    let tau = |c: f64| 0.7 * daylight::glazing_angle_factor(c);
    for (p, n) in [
        (DVec3::new(2.0, 1.0, 0.85), DVec3::Z),
        (DVec3::new(2.0, 3.0, 0.85), DVec3::Z),
        (DVec3::new(5.0, 1.0, 0.85), DVec3::Z),
        (DVec3::new(2.0, 1.5, 1.6), -DVec3::Y),
        (DVec3::new(4.5, 2.5, 1.2), -DVec3::Y),
    ] {
        t.add(format!("({}, {}, {}) facing {}", p.x, p.y, p.z, if n.z > 0.0 { "up" } else { "window" }), facade_brute(Sky::CieOvercast, g, tau, p, n), d.direct_at(p, n, None));
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

/// Internally reflected component: daylight entering an unglazed window
/// under a uniform sky is Φ = A · E (1 + ρg) / 2 (half the outward hemisphere
/// is sky, half ground). The light falling directly on the room surfaces must
/// add up to Φ, and after inter-reflection Φ must equal the light absorbed by
/// the surfaces plus the light that leaves again through the window.
#[test]
fn tc11_interreflected_daylight_balance() {
    let g = 0.2;
    let mut scene = facade_scene(1.0, false);
    scene.max_patches = 3000;
    let prepared = radiosity::prepare(&scene);
    let sol = daylight::solve(&scene, &prepared, DaylightSettings { sky: Sky::Uniform, ground_reflectance: g }, 1e-7);
    let r = &sol.radiosity;
    let entering = 2.0 * 1.2 * OUTDOOR * (1.0 + g) / 2.0;
    let (mut direct, mut absorbed, mut leaving) = (0.0, 0.0, 0.0);
    for (k, p) in r.patches.iter().enumerate() {
        if let Surface::Opening(_) = p.surface {
            // Everything arriving at the opening leaves (unglazed, nothing reflected).
            leaving += r.indirect_at(p.centre + p.normal * 1e-6, p.normal) * p.area;
        } else {
            direct += r.direct[k] * p.area;
            absorbed += (1.0 - p.reflectance) * r.illuminance(k) * p.area;
        }
    }
    let mut t = Table::new("TC11 daylight flux balance (lm at 100 lx outside), uniform sky, ρ = 0.7/0.5/0.2");
    t.add("flux in, falling directly on surfaces", entering, direct);
    t.add("flux in = absorbed + leaving again", entering, absorbed + leaving);
    let worst = t.finish();
    println!("  absorbed {absorbed:.2} lm, left through the window {leaving:.2} lm");
    assert!(worst < 0.02, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------------- 12–14. sun position and sunlight

use calc::sun;

/// Sun position against astronomical references: the obliquity of the ecliptic (the
/// solstice declination), the yearly extremes of the equation of time, and the noon
/// altitude 90° − |φ − δ| at several latitudes.
#[test]
fn tc12_sun_position() {
    let mut t = Table::new("TC12 sun position (degrees, minutes)");
    // Obliquity for 2026 (Meeus: 23.4392911° − 0.0130042° per Julian century from J2000).
    let obliquity = 23.439_291_1 - 0.013_004_2 * 0.2697;
    let max_decl = (0..5 * 24 * 4)
        .map(|k| sun::position(0.0, 0.0, 2026, 6, 19, k as f64 / 4.0).declination_deg)
        .fold(f64::MIN, f64::max);
    t.add("June solstice declination = obliquity", obliquity, max_decl);
    // Equation of time: about −14.2 min in mid-February and +16.4 min early in November
    // (US Naval Observatory; values vary by a few seconds between years).
    let eot = |m: u32, d: u32| sun::position(0.0, 0.0, 2026, m, d, 12.0).equation_of_time_min;
    let feb = (1..=28).map(|d| eot(2, d)).fold(f64::MAX, f64::min);
    let nov = (20..=31).map(|d| eot(10, d)).chain((1..=15).map(|d| eot(11, d))).fold(f64::MIN, f64::max);
    t.add("equation of time, February minimum (min)", -14.2, feb);
    t.add("equation of time, November maximum (min)", 16.4, nov);
    for (lat, m, d) in [(51.5, 6, 21), (-33.9, 12, 21), (0.0, 3, 20), (60.0, 12, 21), (-12.5, 9, 1)] {
        // The highest altitude of the day, searched by the minute.
        let (best, decl) = (0..1440)
            .map(|k| sun::position(lat, 0.0, 2026, m, d, k as f64 / 60.0))
            .map(|p| (p.altitude_deg, p.declination_deg))
            .fold((f64::MIN, 0.0), |a, b| if b.0 > a.0 { b } else { a });
        t.add(format!("noon altitude, latitude {lat}°, {d}/{m}"), 90.0 - (lat - decl).abs(), best);
    }
    let worst = t.finish();
    // The equation-of-time references are rounded to 0.1 min (0.7 %).
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

/// Direction of the sun from altitude and azimuth (east of north).
fn sun_vector(alt: f64, az: f64) -> DVec3 {
    let (a, b) = (alt.to_radians(), az.to_radians());
    DVec3::new(b.sin() * a.cos(), b.cos() * a.cos(), a.sin())
}

/// Floor integral of a function over x 0–6, y 0–`w`, by the midpoint rule.
fn floor_integral(w: f64, f: impl Fn(DVec3) -> f64) -> f64 {
    let (nx, ny) = (1200, (w * 200.0) as usize);
    let (dx, dy) = (6.0 / nx as f64, w / ny as f64);
    let mut sum = 0.0;
    for i in 0..nx {
        for j in 0..ny {
            sum += f(DVec3::new((i as f64 + 0.5) * dx, (j as f64 + 0.5) * dy, 0.0));
        }
    }
    sum * dx * dy
}

/// Sun through an unglazed rooflight (2 × 1 m at 3 m), sun 60° high in the east. Points:
/// the sunlit patch is the opening shifted by 3 m / tan 60° away from the sun, lit at
/// E = Edn·sin 60°. Flux: everything entering, Edn·sin 60°·2 m², lands on the floor.
#[test]
fn tc13_sun_through_a_rooflight() {
    let d = Daylight::new(&roof_scene(1.0, false), DaylightSettings::default());
    let s = sun_vector(60.0, 90.0);
    let shift = 3.0 / 60f64.to_radians().tan();
    let lit = 60f64.to_radians().sin();
    let mut t = Table::new("TC13 sun through a rooflight, per lx of direct normal illuminance");
    for (x, y, inside) in [(3.0, 2.0, true), (2.0 + 0.01, 1.5 + 0.01, true), (4.0 - 0.01, 2.5 - 0.01, true), (3.0, 1.45, false), (4.05, 2.0, false)] {
        let p = DVec3::new(x - shift, y, 0.0);
        t.add(format!("floor ({:.2}, {y:.2}) {}", x - shift, if inside { "in the patch" } else { "outside" }), if inside { lit } else { 0.0 }, d.sun_at(p, DVec3::Z, s, None));
    }
    t.add("flux on the floor = sin 60° × 2 m²", lit * 2.0, floor_integral(4.0, |p| d.sun_at(p, DVec3::Z, s, None)));
    let worst = t.finish();
    assert!(worst < 2e-3, "worst error {:.3} %", worst * 100.0);
}

/// Sun through a glazed window (2 × 1.2 m, τ 0.7 at normal incidence, clear glass) in the
/// south wall, sun 40° high in the south. The patch on the floor runs from y = 1 m/tan 40°
/// to 2.2 m/tan 40°, lit at E = Edn·τ(40°)·sin 40°; flux in = Edn·τ(40°)·cos 40°·2.4 m².
#[test]
fn tc14_sun_through_a_glazed_window() {
    let d = Daylight::new(&facade_scene(0.7, true), DaylightSettings::default());
    let s = sun_vector(40.0, 180.0);
    // Textbook Fresnel transmittance of a pane, n = 1.52, multiple reflections, no absorption.
    let pane = |i: f64| {
        let (ci, st) = (i.cos(), i.sin() / 1.52);
        let ct = (1.0 - st * st).sqrt();
        let rs = ((ci - 1.52 * ct) / (ci + 1.52 * ct)).powi(2);
        let rp = ((ct - 1.52 * ci) / (ct + 1.52 * ci)).powi(2);
        0.5 * ((1.0 - rs) / (1.0 + rs) + (1.0 - rp) / (1.0 + rp))
    };
    let alt = 40f64.to_radians();
    let tau = 0.7 * pane(alt) / pane(0.0);
    let (y0, y1) = (1.0 / alt.tan(), 2.2 / alt.tan());
    let mut t = Table::new("TC14 sun through a glazed window, per lx of direct normal illuminance");
    for (x, y, inside) in [(2.0, (y0 + y1) / 2.0, true), (1.01, y0 + 0.01, true), (2.99, y1 - 0.01, true), (2.0, y0 - 0.02, false), (3.02, 2.0, false)] {
        t.add(format!("floor ({x:.2}, {y:.2}) {}", if inside { "in the patch" } else { "outside" }), if inside { tau * alt.sin() } else { 0.0 }, d.sun_at(DVec3::new(x, y, 0.0), DVec3::Z, s, None));
    }
    // A point on the back wall the sun cannot reach, and one facing away from the sun.
    t.add("back wall (3, 5, 1.5) facing the window, out of reach", 0.0, d.sun_at(DVec3::new(3.0, 5.0, 1.5), -DVec3::Y, s, None));
    t.add("floor point under the window, facing down", 0.0, d.sun_at(DVec3::new(2.0, 2.0, 0.0), -DVec3::Z, s, None));
    t.add("flux on the floor = τ cos 40° × 2.4 m²", tau * alt.cos() * 2.4, floor_integral(5.0, |p| d.sun_at(p, DVec3::Z, s, None)));
    let worst = t.finish();
    assert!(worst < 2e-3, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------------- 15. window reveals

/// Brute force over a fine grid on the inner face origin + s·u + t·v (inward normal
/// `nw`, u ⟂ v) of an opening with a reveal `depth` deep: a sample counts only when
/// the ray from the point carries on through the outer face, the same rectangle
/// `depth` further out.
#[allow(clippy::too_many_arguments)]
fn brute_force_reveal(origin: DVec3, u: DVec3, v: DVec3, nw: DVec3, depth: f64, sky: Sky, ground_reflectance: f64, p: DVec3, n: DVec3) -> f64 {
    let k = 1000;
    let da = u.cross(v).length() / (k * k) as f64;
    let ground = ground_reflectance * OUTDOOR / PI;
    let outer = origin - nw * depth;
    let mut e = 0.0;
    for i in 0..k {
        for j in 0..k {
            let s = origin + u * ((i as f64 + 0.5) / k as f64) + v * ((j as f64 + 0.5) / k as f64);
            let d = s - p;
            let d2 = d.length_squared();
            let dir = d / d2.sqrt();
            let (cos_r, cos_w) = (dir.dot(n), -dir.dot(nw));
            if cos_r <= 0.0 || cos_w <= 0.0 {
                continue;
            }
            // Where the ray meets the outer face's plane, relative to its corner.
            let q = s + dir * (depth / cos_w) - outer;
            let (a, b) = (q.dot(u) / u.length_squared(), q.dot(v) / v.length_squared());
            if (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b) {
                let l = if dir.z >= 0.0 { sky_luminance(sky, dir) } else { ground };
                e += l * cos_r * cos_w / d2 * da;
            }
        }
    }
    e
}

/// The façade room of TC9 with a 0.3 m deep reveal round its window.
fn reveal_scene(depth: f64) -> Scene {
    let mut s = facade_scene(1.0, false);
    s.openings[0].depth = depth;
    s
}

/// Sky and ground through a window in a 0.3 m thick wall: the reveal hides part of
/// the opening from points to the side and below. Against brute force that traces
/// each ray through both faces. Sun through the reveal: the light passing is the
/// opening's area minus the reveal's shadow on it, (2 − |dx|)(1.2 − |dz|) for the
/// sun's in-plane shift (dx, dz) over the wall's thickness.
#[test]
fn tc15_window_reveals() {
    let (g, depth) = (0.2, 0.3);
    let mut t = Table::new("TC15 sky + ground (%) through a window 2 × 1.2 m with a 0.3 m reveal");
    let o = DVec3::new(1.0, 0.0, 1.0);
    for sky in [Sky::Uniform, Sky::CieOvercast] {
        let d = Daylight::new(&reveal_scene(depth), DaylightSettings { sky, ground_reflectance: g });
        for (x, y, z, n) in [
            (2.0, 1.0, 0.0, DVec3::Z),
            (2.0, 2.5, 0.0, DVec3::Z),
            (4.5, 1.5, 0.0, DVec3::Z),
            (0.3, 0.6, 0.85, DVec3::Z),
            (2.0, 1.5, 1.6, -DVec3::Y),
            (5.0, 0.8, 1.6, -DVec3::Y),
        ] {
            let p = DVec3::new(x, y, z);
            let reference = brute_force_reveal(o, DVec3::X * 2.0, DVec3::Z * 1.2, DVec3::Y, depth, sky, g, p, n);
            t.add(format!("{sky:?} at ({x}, {y}, {z})"), reference, d.direct_at(p, n, None));
        }
    }
    // The reveal takes light away: the same point without it gets more.
    let without = Daylight::new(&reveal_scene(0.0), DaylightSettings::default()).direct_at(DVec3::new(4.5, 1.5, 0.0), DVec3::Z, None);
    let with = Daylight::new(&reveal_scene(depth), DaylightSettings::default()).direct_at(DVec3::new(4.5, 1.5, 0.0), DVec3::Z, None);
    assert!(with < 0.9 * without, "reveal shades a point to the side: {with} vs {without}");

    let mut ts = Table::new("TC15 sun through a 0.3 m reveal, per lx of direct normal illuminance");
    let d = Daylight::new(&reveal_scene(depth), DaylightSettings::default());
    // Sun directions whose patch lands wholly on the floor (x 0–6, y 0–5).
    for (alt, az) in [(40.0, 180.0), (40.0, 165.0), (25.0, 210.0)] {
        let s = sun_vector(alt, az);
        let c = -s.y;
        let (dx, dz) = (s.x * depth / c, s.z * depth / c);
        let flux = c * (2.0 - dx.abs()) * (1.2 - dz.abs());
        ts.add(format!("flux on the floor, sun {alt}° high, azimuth {az}°"), flux, floor_integral(5.0, |p| d.sun_at(p, DVec3::Z, s, None)));
    }
    let worst = t.finish().max(ts.finish());
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------------- 16. sloped ceilings

use calc::ceiling::CeilingPlane;
use glam::DVec2 as P;

/// Closed rooms under sloped ceilings, every surface with the same reflectance and an
/// isotropic source inside. The meshed surfaces must add up to the room's area, take
/// all of the source's flux, and the average reflected illuminance must follow the
/// flux balance Ē_ind = ρ·Φ / ((1 − ρ)·A), whatever the shape.
/// Gable: 6 × 4 m, eaves 2.5 m on the long sides, ridge 4 m along the middle:
/// floor 24, two 6 × 2.5 slopes, long walls 6 × 2.5, gable ends 4 × 2.5 + ½ · 4 × 1.5 → 110 m².
/// Mono-pitch: 6 × 4 m from 2.5 m to 4 m across the width →
/// 24 + 6·√18.25 + 15 + 24 + 2 · 13 m².
#[test]
fn tc16_sloped_ceilings() {
    let cd = 1000.0;
    let phi = 4.0 * PI * cd;
    let lum = [LuminaireInstance::new(isotropic(cd), DVec3::new(3.0, 2.0, 1.5))];
    let gable = vec![
        CeilingPlane::through(P::new(0.0, 0.0), 2.5, P::Y, 0.75),
        CeilingPlane::through(P::new(0.0, 4.0), 2.5, -P::Y, 0.75),
    ];
    let mono = vec![CeilingPlane::through(P::new(0.0, 0.0), 2.5, P::Y, 1.5 / 4.0)];
    let mut t = Table::new("TC16 closed rooms under sloped ceilings, isotropic source Φ = 12 566 lm");
    for (name, planes, area) in [("gable", gable, 110.0), ("mono-pitch", mono, 24.0 + 6.0 * 18.25f64.sqrt() + 15.0 + 24.0 + 26.0)] {
        for rho in [0.0, 0.5, 0.8] {
            let mut scene = Scene::rectangle(6.0, 4.0, 2.5, Reflectances { ceiling: rho, walls: rho, floor: rho });
            scene.ceiling = planes.clone();
            scene.max_patches = 3000;
            let sol = radiosity::solve(&scene, &lum, 1e-10);
            let (mut a, mut indirect, mut direct_flux) = (0.0, 0.0, 0.0);
            for (k, p) in sol.patches.iter().enumerate() {
                let total = if rho > 0.0 { sol.exitance[k] / p.reflectance } else { sol.direct[k] };
                a += p.area;
                indirect += (total - sol.direct[k]) * p.area;
                direct_flux += sol.direct[k] * p.area;
            }
            if rho == 0.0 {
                t.add(format!("{name}: surface area (m²)"), area, a);
                t.add(format!("{name}: flux received directly (lm)"), phi, direct_flux);
            } else {
                t.add(format!("{name}, ρ = {rho}: average reflected (lx)"), rho * phi / ((1.0 - rho) * area), indirect / a);
            }
        }
    }
    // A rooflight 2 × 1 m in the mono-pitch ceiling, centred at (3, 2): the opening is
    // tilted with the ceiling; sky component against brute force over the tilted rectangle.
    let mut scene = Scene::rectangle(6.0, 4.0, 2.5, Reflectances::default());
    scene.ceiling = vec![CeilingPlane::through(P::new(0.0, 0.0), 2.5, P::Y, 1.5 / 4.0)];
    scene.openings.push(Opening {
        placement: Placement::Roof { centre: P::new(3.0, 2.0), size: P::new(2.0, 1.0), rotation_deg: 0.0 },
        transmittance: 1.0,
        glazed: false,
        depth: 0.0,
        internal: false,
        shading: Default::default(),
    });
    let z = |y: f64| 2.5 + 0.375 * y;
    let (o, u, v) = (DVec3::new(2.0, 1.5, z(1.5)), DVec3::X * 2.0, DVec3::new(0.0, 1.0, 0.375));
    let nw = DVec3::new(0.0, 0.375, -1.0).normalize();
    for sky in [Sky::Uniform, Sky::CieOvercast] {
        let d = Daylight::new(&scene, DaylightSettings { sky, ground_reflectance: 0.0 });
        for (x, y) in [(3.0, 2.0), (1.0, 0.5), (5.0, 3.5)] {
            let p = DVec3::new(x, y, 0.0);
            t.add(format!("rooflight in the slope, {sky:?}, floor ({x}, {y}) (%)"), brute_force_opening(o, u, v, nw, sky, 0.0, |_| 1.0, p, DVec3::Z), d.direct_at(p, DVec3::Z, None));
        }
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------- 17. obstructions outside

/// An axis-aligned block outside, written out independently of the library:
/// x0–x1, y0–y1, from the ground to `h`.
#[derive(Clone, Copy)]
struct Block {
    x: (f64, f64),
    y: (f64, f64),
    h: f64,
}

impl Block {
    /// Slab test: entry distance and the normal of the face entered.
    fn hit(&self, p: DVec3, d: DVec3) -> Option<(f64, DVec3)> {
        let (mut t0, mut t1, mut n) = (0.0f64, f64::INFINITY, DVec3::ZERO);
        for (axis, (lo, hi)) in [(0, self.x), (1, self.y), (2, (0.0, self.h))] {
            if d[axis].abs() < 1e-15 {
                if p[axis] < lo || p[axis] > hi {
                    return None;
                }
                continue;
            }
            let (a, b) = ((lo - p[axis]) / d[axis], (hi - p[axis]) / d[axis]);
            let (near, far) = (a.min(b), a.max(b));
            if near > t0 {
                t0 = near;
                n = DVec3::ZERO;
                n[axis] = -d[axis].signum();
            }
            t1 = t1.min(far);
        }
        (t0 <= t1 && n != DVec3::ZERO).then_some((t0, n))
    }

    fn obstruction(&self, reflectance: f64) -> daylight::Obstruction {
        let (x, y) = (self.x, self.y);
        daylight::Obstruction {
            footprint: vec![DVec2::new(x.0, y.0), DVec2::new(x.1, y.0), DVec2::new(x.1, y.1), DVec2::new(x.0, y.1)],
            height: self.h,
            reflectance,
        }
    }
}

/// Illuminance on an unobstructed vertical plane from the sky, by numerical integration
/// of 2 ∫ L(α) cos²α dα.
fn vertical_sky(sky: Sky) -> f64 {
    let k = 200_000;
    let da = PI / 2.0 / k as f64;
    (0..k).map(|i| (i as f64 + 0.5) * da).map(|a| 2.0 * sky_luminance(sky, DVec3::new(a.cos(), 0.0, a.sin())) * a.cos().powi(2) * da).sum()
}

/// Brute force over the window of the façade room as in TC9, with the block outside:
/// a ray from the window that meets the block sees a face of luminance ρ_b·E/π, E being
/// half the sky and half the ground in front of a wall (the whole sky for its roof).
fn brute_force_obstructed(sky: Sky, g: f64, block: Block, rho: f64, p: DVec3, n: DVec3) -> f64 {
    let (origin, u, v, nw) = (DVec3::new(1.0, 0.0, 1.0), DVec3::X * 2.0, DVec3::Z * 1.2, DVec3::Y);
    let k = 1000;
    let da = u.cross(v).length() / (k * k) as f64;
    let ground = g * OUTDOOR / PI;
    let wall = rho * (vertical_sky(sky) + ground * PI / 2.0) / PI;
    let roof = rho * OUTDOOR / PI;
    let mut e = 0.0;
    for i in 0..k {
        for j in 0..k {
            let s = origin + u * ((i as f64 + 0.5) / k as f64) + v * ((j as f64 + 0.5) / k as f64);
            let d = s - p;
            let d2 = d.length_squared();
            let dir = d / d2.sqrt();
            let (cos_r, cos_w) = (dir.dot(n), -dir.dot(nw));
            if cos_r <= 0.0 || cos_w <= 0.0 {
                continue;
            }
            let l = match block.hit(s, dir) {
                Some((_, f)) if f.z > 0.5 => roof,
                Some(_) => wall,
                None if dir.z >= 0.0 => sky_luminance(sky, dir),
                None => ground,
            };
            e += l * cos_r * cos_w / d2 * da;
        }
    }
    e
}

/// Buildings outside the window of TC9. A long block across the view 8 m away and
/// 10 m high, and a shorter tall block to one side, under the uniform and CIE overcast
/// skies, against brute force. With a uniform sky, ground reflectance 1 and a block of
/// reflectance 1, every face is as bright as the sky, so the block disappears: the
/// result must equal the unobstructed one. Sun 30° high straight onto the window, with
/// a block 6 m away and 5 m high: the window is lit only above z = 5 − 6 tan 30°, so
/// the flux on the floor is Edn·cos 30°·2 m·(2.2 − 5 + 6 tan 30°).
#[test]
fn tc17_obstructions_outside() {
    let g = 0.2;
    let blocks = [
        ("long block 8 m away, 10 m high", Block { x: (-50.0, 56.0), y: (-15.0, -8.0), h: 10.0 }),
        ("block to one side, 15 m high", Block { x: (3.0, 10.0), y: (-12.0, -6.0), h: 15.0 }),
    ];
    let points = [
        (2.0, 1.0, 0.0, DVec3::Z),
        (2.0, 2.5, 0.0, DVec3::Z),
        (4.5, 1.5, 0.0, DVec3::Z),
        (2.0, 1.5, 1.6, -DVec3::Y),
        (5.0, 0.8, 1.6, -DVec3::Y),
    ];
    let mut t = Table::new("TC17 sky + ground + obstruction (%) through the window of TC9");
    for (name, block) in blocks {
        let mut scene = facade_scene(1.0, false);
        scene.obstructions.push(block.obstruction(0.2));
        for sky in [Sky::Uniform, Sky::CieOvercast] {
            let d = Daylight::new(&scene, DaylightSettings { sky, ground_reflectance: g });
            for (x, y, z, n) in points {
                let p = DVec3::new(x, y, z);
                let reference = brute_force_obstructed(sky, g, block, 0.2, p, n);
                t.add(format!("{name}, {sky:?}, ({x}, {y}, {z})"), reference, d.direct_at(p, n, None));
            }
        }
    }
    // A block as bright as the sky disappears.
    let mut scene = facade_scene(1.0, false);
    scene.obstructions.push(blocks[0].1.obstruction(1.0));
    let settings = DaylightSettings { sky: Sky::Uniform, ground_reflectance: 1.0 };
    let (with, without) = (Daylight::new(&scene, settings), Daylight::new(&facade_scene(1.0, false), settings));
    for (x, y, z, n) in points {
        let p = DVec3::new(x, y, z);
        t.add(format!("invisible block at ({x}, {y}, {z})"), without.direct_at(p, n, None), with.direct_at(p, n, None));
    }
    // The block's shadow on the window.
    let mut scene = facade_scene(1.0, false);
    scene.obstructions.push(Block { x: (-50.0, 56.0), y: (-20.0, -6.0), h: 5.0 }.obstruction(0.2));
    let d = Daylight::new(&scene, DaylightSettings::default());
    let s = sun_vector(30.0, 180.0);
    let alt = 30f64.to_radians();
    let lit = 2.2 - (5.0 - 6.0 * alt.tan());
    t.add("sun 30°: flux on the floor past the block", alt.cos() * 2.0 * lit, floor_integral(5.0, |p| d.sun_at(p, DVec3::Z, s, None)));
    t.add("sun 30°: floor point in the block's shadow", 0.0, d.sun_at(DVec3::new(2.0, 1.2 / alt.tan(), 0.0), DVec3::Z, s, None));
    t.add("sun 30°: floor point in the sun", alt.sin(), d.sun_at(DVec3::new(2.0, 2.0 / alt.tan(), 0.0), DVec3::Z, s, None));
    let worst = t.finish();
    assert!(worst < 1e-2, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------------- 18. hours of sun

/// Hours of sun over a day. Day length: the hours with the sun up, summed over the steps
/// of the day, against 2·acos(−tan φ tan δ)/15° (δ at noon). On the equator at the equinox
/// the sun rises due east and climbs straight overhead, so the reference point of a window
/// facing east (or west) sees it for exactly 6 h, from sunrise to noon (noon to sunset). A
/// long block 6 m in front of the east window, 8 m high, hides the sun until it is
/// atan((8 − 1.3)/6) high: that takes atan(6.7/6)/15° hours away.
#[test]
fn tc18_hours_of_sun() {
    use calc::sun;
    let step = 1.0; // minutes
    let mut t = Table::new("TC18 hours of sun");
    for (lat, m, d) in [(0.0, 3, 20), (30.0, 6, 21), (50.0, 12, 21), (50.0, 6, 21), (-40.0, 9, 22), (-40.0, 6, 21)] {
        let steps = sun::day_steps(lat, 0.0, 2026, m, d, 0.0, 0.0, step, 0.0);
        let decl = sun::position(lat, 0.0, 2026, m, d, 12.0).declination_deg.to_radians();
        let reference = 2.0 * (-lat.to_radians().tan() * decl.tan()).acos().to_degrees() / 15.0;
        t.add(format!("day length at {lat}°, {d}/{m}"), reference, steps.iter().map(|(_, h)| h).sum::<f64>());
    }
    let hours_at_window = |north_deg: f64, block: Option<Block>| {
        let mut scene = facade_scene(1.0, false);
        if let Some(b) = block {
            scene.obstructions.push(b.obstruction(0.2));
        }
        let d = Daylight::new(&scene, DaylightSettings::default());
        let (_, p, n) = d.window_reference_points()[0];
        assert!((p.z - 1.3).abs() < 1e-9 && (p.x - 2.0).abs() < 1e-9, "reference point {p}");
        let steps = sun::day_steps(0.0, 0.0, 2026, 3, 20, 0.0, north_deg, step, 0.0);
        d.sun_hours_at(p, n, &steps, None)
    };
    // The window faces −y on the plan; north 90° clockwise of plan-up turns it to face east.
    t.add("east window, equator, equinox", 6.0, hours_at_window(90.0, None));
    t.add("west window, equator, equinox", 6.0, hours_at_window(-90.0, None));
    let lost = (6.7f64 / 6.0).atan().to_degrees() / 15.0;
    t.add("east window behind a block 6 m away, 8 m high", 6.0 - lost, hours_at_window(90.0, Some(Block { x: (-100.0, 100.0), y: (-30.0, -6.0), h: 8.0 })));
    let worst = t.finish();
    assert!(worst < 5e-3, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------------- 19. light between rooms

/// Two rooms joined by an opening. Flux balance: two closed 4 × 4 × 3 m rooms joined by a
/// 1 × 2.1 m doorway, one isotropic source in room A: every lumen it gives is absorbed by
/// the surfaces of the two rooms, so Σ (1 − ρ)·E·A = Φ = 4π·I. One room in two halves: an
/// 8 × 4 × 3 m room against two 4 × 4 × 3 m rooms joined by their whole shared wall, open;
/// the floor of each half must get the same light (average of a 0.5 m grid of points,
/// against the long room cut into 7200 patches). Direct light through the opening is
/// exact; reflected light reaches the other room as the light of the surfaces seen through the
/// opening, so it keeps its direction.
#[test]
fn tc19_light_between_rooms() {
    use calc::floor::{self, FloorRoom, Link};
    let cd = 1000.0;
    let phi = 4.0 * PI * cd;
    let door = |wall, start: f64, end: f64, top| Opening {
        placement: Placement::Wall { wall, start, end, bottom: 0.0, top },
        transmittance: 1.0,
        glazed: false,
        depth: 0.0,
        internal: true,
        shading: Default::default(),
    };
    let mut t = Table::new("TC19 light between rooms");
    for rho in [0.2, 0.5, 0.8] {
        let refl = Reflectances { ceiling: rho, walls: rho, floor: rho };
        let mut a = Scene::rectangle(4.0, 4.0, 3.0, refl);
        a.openings.push(door(1, 1.5, 2.5, 2.1));
        let mut b = Scene::rectangle(4.0, 4.0, 3.0, refl);
        b.openings.push(door(3, 1.5, 2.5, 2.1));
        let (pa, pb) = (radiosity::prepare(&a), radiosity::prepare(&b));
        let lum = [LuminaireInstance::new(isotropic(cd), DVec3::new(1.0, 1.0, 2.0))];
        let none: [LuminaireInstance; 0] = [];
        let rooms = [FloorRoom { prepared: &pa, luminaires: &lum, origin: DVec2::ZERO }, FloorRoom { prepared: &pb, luminaires: &none, origin: DVec2::new(4.0, 0.0) }];
        let sol = floor::solve(&rooms, &[Link { a: (0, 0), b: (1, 0), transmittance: 1.0 }], 1e-9);
        let mut absorbed = 0.0;
        for s in &sol.rooms {
            for (k, p) in s.patches.iter().enumerate().filter(|(_, p)| !matches!(p.surface, Surface::Opening(_))) {
                absorbed += (1.0 - p.reflectance) * s.illuminance(k) * p.area;
            }
        }
        t.add(format!("flux absorbed in both rooms, ρ = {rho}"), phi, absorbed);
        assert!(sol.rooms[1].average_illuminance(|s| s == Surface::Floor) > 1.0, "room B is lit through the door");
    }
    for rho in [0.0, 0.5, 0.8] {
        let refl = Reflectances { ceiling: rho, walls: rho, floor: rho };
        let lum = [LuminaireInstance::new(isotropic(cd), DVec3::new(2.0, 2.0, 2.5))];
        let mut ws = Scene::rectangle(8.0, 4.0, 3.0, refl);
        ws.max_patches = 7200;
        let whole = radiosity::solve(&ws, &lum, 1e-9);
        // Average over a 0.5 m grid of floor points in each half, as the results grid does.
        let points = |x0: f64| -> Vec<DVec3> { (0..8).flat_map(|i| (0..8).map(move |j| DVec3::new(x0 + 0.25 + 0.5 * i as f64, 0.25 + 0.5 * j as f64, 0.0))).collect() };
        let up = DVec3::Z;
        let half = |left: bool| {
            let pts = points(if left { 0.0 } else { 4.0 });
            pts.iter().map(|&p| whole.direct_at(&lum, p, up) + whole.indirect_at(p, up)).sum::<f64>() / pts.len() as f64
        };
        let mut a = Scene::rectangle(4.0, 4.0, 3.0, refl);
        a.openings.push(door(1, 0.0, 4.0, 3.0));
        let mut b = Scene::rectangle(4.0, 4.0, 3.0, refl);
        b.openings.push(door(3, 0.0, 4.0, 3.0));
        let (pa, pb) = (radiosity::prepare(&a), radiosity::prepare(&b));
        let none: [LuminaireInstance; 0] = [];
        let rooms = [FloorRoom { prepared: &pa, luminaires: &lum, origin: DVec2::ZERO }, FloorRoom { prepared: &pb, luminaires: &none, origin: DVec2::new(4.0, 0.0) }];
        let sol = floor::solve(&rooms, &[Link { a: (0, 0), b: (1, 0), transmittance: 1.0 }], 1e-9);
        let in_a = points(0.0).iter().map(|&p| sol.rooms[0].direct_at(&lum, p, up) + sol.through_at(0, p, up) + sol.rooms[0].indirect_at(p, up)).sum::<f64>() / 64.0;
        let in_b = points(0.0).iter().map(|&p| sol.rooms[1].direct_at(&none, p, up) + sol.through_at(1, p, up) + sol.rooms[1].indirect_at(p, up)).sum::<f64>() / 64.0;
        t.add(format!("floor of the half with the source, ρ = {rho}"), half(true), in_a);
        t.add(format!("floor of the other half, ρ = {rho}"), half(false), in_b);
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.2} %", worst * 100.0);
}

// ------------------------------------------------- 20. a year of daylight

/// A year of daylight. Hours of sun: the hours the sun is up over a year, against the sum of
/// each day's length 2·acos(−tan φ tan δ)/15° (TC18), at the equator and at 50° N, and the
/// winter half of the year (21 September to 21 March); a window facing east on the equator
/// sees the sun every morning, for half of the year's daylight. One hour of the year, built
/// from daylight coefficients (each node of the sky grid, the ground and the sun's patch of
/// sky, each solved once), must equal the full calculation of that moment under the same Perez
/// sky, for a sunny, a hazy and an overcast hour. With no sun all year, daylight autonomy is
/// 100 % where every sampled hour of the full calculation reaches the target, and 0 where none does.
#[test]
fn tc20_a_year_of_daylight() {
    use calc::annual::{self, HourSky, Site, Weather, WeatherHour, YearSettings};
    use calc::sun;
    let mut t = Table::new("TC20 a year of daylight");
    for lat in [0.0, 50.0] {
        let site = Site { latitude: lat, longitude: 0.0, utc_offset: 0.0, north_deg: 0.0 };
        let steps = annual::year_steps(&site, 0.0, None);
        let (mut all, mut winter) = (0.0, 0.0);
        let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
        for (m, &dd) in days.iter().enumerate() {
            for d in 1..=dd {
                let decl = sun::position(lat, 0.0, 2026, m as u32 + 1, d, 12.0).declination_deg.to_radians();
                let length = 2.0 * (-f64::to_radians(lat).tan() * decl.tan()).acos().to_degrees() / 15.0;
                all += length;
                let doy = days[..m].iter().sum::<u32>() + d;
                if doy >= 264 || doy <= 80 {
                    winter += length;
                }
            }
        }
        t.add(format!("hours with the sun up in a year at {lat}°"), all, steps.iter().map(|s| s.1).sum::<f64>());
        t.add(format!("of which in winter at {lat}°"), winter, steps.iter().filter(|s| s.3).map(|s| s.1).sum::<f64>());
    }
    // East window on the equator: the sun is east of the meridian every morning.
    let scene = facade_scene(1.0, false);
    let d = Daylight::new(&scene, DaylightSettings::default());
    let (_, p, n) = d.window_reference_points()[0];
    let site = Site { latitude: 0.0, longitude: 0.0, utc_offset: 0.0, north_deg: 90.0 };
    let steps = annual::year_steps(&site, 0.0, None);
    let up: f64 = steps.iter().map(|s| s.1).sum();
    t.add("east window on the equator: half the year's sun", up / 2.0, annual::sun_hours(&d, None, &[(p, n)], &steps)[0].0);

    // One hour from coefficients against the moment's own calculation.
    let scene = facade_scene(0.7, true);
    let prepared = radiosity::prepare(&scene);
    let points: Vec<(DVec3, DVec3)> = vec![
        (DVec3::new(2.0, 1.0, 0.8), DVec3::Z),
        (DVec3::new(1.0, 2.5, 0.8), DVec3::Z),
        (DVec3::new(3.0, 4.0, 0.8), DVec3::Z),
        (DVec3::new(2.0, 3.0, 1.2), DVec3::new(0.0, -1.0, 0.0)),
    ];
    let sun = DVec3::new(0.3, -0.8, 0.5).normalize();
    for (name, hour) in [
        ("sunny hour", HourSky { sun: Some(sun), direct_normal: 60000.0, diffuse_horizontal: 20000.0, sunshine: true }),
        ("hazy hour", HourSky { sun: Some(sun), direct_normal: 25000.0, diffuse_horizontal: 30000.0, sunshine: true }),
        ("overcast hour", HourSky { sun: Some(sun), direct_normal: 0.0, diffuse_horizontal: 15000.0, sunshine: false }),
    ] {
        let sky = Sky::perez(sun, hour.direct_normal, hour.diffuse_horizontal);
        let coeffs = annual::Coefficients::new(&scene, &prepared, points.clone(), false, &[hour], 0.2, 1e-7);
        let moment = daylight::Moment { sun: hour.sun, direct_normal: hour.direct_normal, diffuse_horizontal: hour.diffuse_horizontal, sky, ground_reflectance: 0.2 };
        let full = daylight::solve_moment(&scene, &prepared, moment, 1e-7);
        for (i, &(p, n)) in points.iter().enumerate() {
            t.add(format!("{name}, point {}", i + 1), full.lux_at(p, n), coeffs.lux(i, &hour).0);
        }
    }

    // Daylight autonomy under an unchanging overcast sky.
    let e0 = 12000.0;
    let hours: Vec<WeatherHour> = (0..8760u32)
        .map(|k| {
            let (doy, hour) = (k / 24, k % 24 + 1);
            let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
            let (mut m, mut d) = (0usize, doy);
            while d >= days[m] {
                d -= days[m];
                m += 1;
            }
            WeatherHour { month: m as u32 + 1, day: d + 1, hour, direct_normal: 0.0, diffuse_horizontal: e0, sunshine: false }
        })
        .collect();
    let weather = Weather { place: "test".into(), latitude: 0.0, longitude: 0.0, utc_offset: 0.0, hours, notes: vec![] };
    let grid: Vec<(DVec3, DVec3)> = (0..8).flat_map(|i| (0..8).map(move |j| (DVec3::new(0.25 + 0.5 * i as f64, 0.25 + 0.6 * j as f64, 0.8), DVec3::Z))).collect();
    let settings = YearSettings {
        site: Site { latitude: 0.0, longitude: 0.0, utc_offset: 0.0, north_deg: 0.0 },
        occupied: (8.0, 18.0),
        target: 300.0,
        ground_reflectance: 0.2,
        min_altitude_deg: 0.0,
    };
    let year = annual::compute(&scene, &prepared, grid.clone(), grid.len(), false, &settings, Some(&weather), 1e-7);
    // Every hour's sky has no sun: the Perez overcast sky, which changes a little with the
    // sun's height. Counted here hour by hour from the full calculation of a few moments.
    let skies = annual::hour_skies(&settings.site, &weather);
    let occupied: Vec<usize> = (0..skies.len()).filter(|&h| { let m = weather.hours[h].hour as f64 - 0.5; (8.0..18.0).contains(&m) }).collect();
    let sample: Vec<usize> = occupied.iter().copied().step_by(97).collect();
    let full: Vec<Vec<f64>> = sample
        .iter()
        .map(|&h| {
            let s = skies[h];
            let sky = match s.sun { Some(sun) => Sky::perez(sun, 0.0, e0), None => Sky::cie(1, DVec3::Z) };
            let m = daylight::Moment { sun: s.sun, direct_normal: 0.0, diffuse_horizontal: e0, sky, ground_reflectance: 0.2 };
            let sol = daylight::solve_moment(&scene, &prepared, m, 1e-7);
            grid.iter().map(|&(p, n)| sol.lux_at(p, n)).collect()
        })
        .collect();
    let (mut agree, mut counted, mut lit) = (0, 0, 0);
    for (k, y) in year.points.iter().enumerate() {
        // Points whose light stays clearly on one side of the target in the sampled hours.
        let (lo, hi) = full.iter().map(|v| v[k]).fold((f64::MAX, 0.0f64), |(a, b), x| (a.min(x), b.max(x)));
        if lo < 300.0 * 1.03 && hi > 300.0 * 0.97 {
            continue;
        }
        counted += 1;
        let above = lo >= 300.0;
        lit += usize::from(above);
        agree += usize::from(if above { y.autonomy > 0.97 } else { y.autonomy < 0.03 });
    }
    assert!(lit > 0 && lit < counted, "the target splits the room: {lit} of {counted}");
    t.add("daylight autonomy under a sunless sky (points agreeing)", counted as f64, agree as f64);
    assert_eq!(year.weather.as_ref().unwrap().occupied_hours, 3650);
    let worst = t.finish();
    // The sky between the nodes of the sky grid is interpolated, which smooths the bright
    // patch round a clear sun: up to 3 %, as for the sun's reflected light (TC20b).
    assert!(worst < 0.03, "worst error {:.3} %", worst * 100.0);
}

/// The sun's light reflected inside the room is found for the sun at the middle of its
/// 10° × 15° patch of sky; direct sun is exact. Every 10 minutes of 21 June at 50° N
/// through a south window, against the full calculation of each moment.
#[test]
fn tc20b_reflected_sun_by_patch_of_sky() {
    use calc::annual::{self, HourSky};
    use calc::sun;
    let mut t = Table::new("TC20 reflected sun by patch of sky");
    let scene = facade_scene(0.7, true);
    let prepared = radiosity::prepare(&scene);
    let points: Vec<(DVec3, DVec3)> = vec![(DVec3::new(2.0, 1.0, 0.8), DVec3::Z), (DVec3::new(1.0, 2.5, 0.8), DVec3::Z), (DVec3::new(3.0, 4.0, 0.8), DVec3::Z)];
    let skies: Vec<HourSky> = (0..144)
        .filter_map(|k| {
            let p = sun::position(50.0, 0.0, 2026, 6, 21, k as f64 / 6.0);
            (p.altitude_deg > 0.0).then(|| HourSky { sun: Some(sun::direction(&p, 0.0)), direct_normal: 60000.0, diffuse_horizontal: 20000.0, sunshine: true })
        })
        .collect();
    let coeffs = annual::Coefficients::new(&scene, &prepared, points.clone(), false, &skies, 0.2, 1e-7);
    for (h, sky) in skies.iter().enumerate() {
        let moment = daylight::Moment { sun: sky.sun, direct_normal: sky.direct_normal, diffuse_horizontal: sky.diffuse_horizontal, sky: Sky::perez(sky.sun.unwrap(), sky.direct_normal, sky.diffuse_horizontal), ground_reflectance: 0.2 };
        let full = daylight::solve_moment(&scene, &prepared, moment, 1e-7);
        for (i, &(p, n)) in points.iter().enumerate() {
            t.add(format!("{:02}:{:02}, point {}", h / 6, h % 6 * 10, i + 1), full.lux_at(p, n), coeffs.lux(i, sky).0);
        }
    }
    let worst = t.finish();
    assert!(worst < 0.03, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------------- 21. shading and blinds

/// The façade room of TC9 (window x 1–3 m, sill 1.0 m, head 2.2 m, in the wall y = 0) with
/// an overhang 0.8 m deep, 0.1 m above the head and running 0.3 m past each side, and fins
/// 0.5 m deep at both sides of the window, rising to the overhang.
fn shaded_scene(blinds: Option<f64>) -> Scene {
    let mut s = facade_scene(1.0, false);
    s.openings[0].shading = daylight::Shading { overhang_depth: 0.8, overhang_above: 0.1, overhang_extend: 0.3, fin_depth: 0.5, blinds };
    s
}

/// Whether a ray leaving the window at `s` along `dir` meets the overhang or a fin of
/// [`shaded_scene`], written out plane by plane.
fn hits_shading(s: DVec3, dir: DVec3) -> bool {
    // Overhang: z = 2.3, x 0.7–3.3, y −0.8–0.
    if dir.z > 0.0 {
        let t = (2.3 - s.z) / dir.z;
        let q = s + dir * t;
        if t > 0.0 && (0.7..=3.3).contains(&q.x) && (-0.8..=0.0).contains(&q.y) {
            return true;
        }
    }
    // Fins: x = 1 and x = 3, y −0.5–0, z 1.0–2.3.
    for xf in [1.0, 3.0] {
        if dir.x.abs() > 1e-12 {
            let t = (xf - s.x) / dir.x;
            let q = s + dir * t;
            if t > 1e-12 && (-0.5..=0.0).contains(&q.y) && (1.0..=2.3).contains(&q.z) {
                return true;
            }
        }
    }
    false
}

/// Shading and blinds. Sky and ground through a window with an overhang and side fins,
/// against brute force that follows each ray past the window to the shading. Sun on the
/// floor: straight from the south the overhang alone cuts the patch to the rays that pass
/// under its edge, sill to 2.3 m − 0.8 m·tan α, an area 2 m·(1.3 m − 0.8 m·tan α)/tan α;
/// from the south-west the fins cut it too, against the floor brute-forced ray by ray.
/// Light on the outside of an unshaded window: half the uniform sky and half the ground,
/// E = (1 + ρ)·E/2 outdoors. Closed blinds: the window glows evenly, E = L·∫cos θ cos θw/d² dA.
/// The year with blinds: one hour from daylight coefficients against the full calculation
/// of that moment with the same blinds closed, and the LM-83 rule giving the same blinds.
#[test]
fn tc21_shading_and_blinds() {
    use calc::annual::{self, HourSky};
    let mut t = Table::new("TC21 shading and blinds");
    let scene = shaded_scene(None);
    let o = DVec3::new(1.0, 0.0, 1.0);
    let (u, v) = (DVec3::new(0.0, 0.0, 1.2), DVec3::new(2.0, 0.0, 0.0));
    for sky in [Sky::Uniform, Sky::CieOvercast] {
        let d = Daylight::new(&scene, DaylightSettings { sky, ground_reflectance: 0.2 });
        for (p, n, name) in [
            (DVec3::new(2.0, 1.0, 0.8), DVec3::Z, "desk (2, 1)"),
            (DVec3::new(1.0, 2.5, 0.8), DVec3::Z, "desk (1, 2.5)"),
            (DVec3::new(2.0, 3.0, 1.2), -DVec3::Y, "facing the window (2, 3)"),
            (DVec3::new(0.5, 1.0, 1.5), -DVec3::Y, "to one side (0.5, 1)"),
        ] {
            let k = 1000;
            let da = u.cross(v).length() / (k * k) as f64;
            let mut e = 0.0;
            for i in 0..k {
                for j in 0..k {
                    let s = o + u * ((i as f64 + 0.5) / k as f64) + v * ((j as f64 + 0.5) / k as f64);
                    let dv = s - p;
                    let d2 = dv.length_squared();
                    let dir = dv / d2.sqrt();
                    let (cos_r, cos_w) = (dir.dot(n), dir.dot(-DVec3::Y));
                    if cos_r > 0.0 && cos_w > 0.0 && !hits_shading(s, dir) {
                        let l = if dir.z >= 0.0 { sky_luminance(sky, dir) } else { 0.2 * OUTDOOR / PI };
                        e += l * cos_r * cos_w / d2 * da;
                    }
                }
            }
            t.add(format!("{sky:?}: {name}"), e, d.direct_at(p, n, None));
        }
    }
    let d = Daylight::new(&scene, DaylightSettings::default());
    for alt in [30.0, 40.0f64] {
        let a = alt.to_radians();
        let area = 2.0 * (1.3 - 0.8 * a.tan()).max(0.0) / a.tan();
        t.add(format!("sun from the south at {alt}°: flux on the floor"), a.sin() * area, floor_integral(5.0, |p| d.sun_at(p, DVec3::Z, sun_vector(alt, 180.0), None)));
    }
    let s = sun_vector(35.0, 220.0);
    let brute = floor_integral(5.0, |p| {
        // Where the ray to the sun crosses the window's plane, then on past the shading.
        if s.y >= 0.0 {
            return 0.0;
        }
        let w = p + s * (-p.y / s.y);
        let inside = (1.0..=3.0).contains(&w.x) && (1.0..=2.2).contains(&w.z);
        if inside && !hits_shading(w, s) { s.z } else { 0.0 }
    });
    t.add("sun from the south-west at 35°: flux on the floor", brute, floor_integral(5.0, |p| d.sun_at(p, DVec3::Z, s, None)));

    // Light on the outside of a window with no shading.
    let plain = facade_scene(1.0, false);
    let d = Daylight::new(&plain, DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.2 });
    t.add("outside of the window: uniform sky and ground", 1.2 * OUTDOOR / 2.0, d.outside_on(0));
    let s = sun_vector(30.0, 200.0);
    t.add("outside of the window: sun at 30°, 20° off the normal", s.dot(-DVec3::Y), d.sun_outside_on(0, s));

    // Closed blinds: the window glows evenly.
    let mut d = Daylight::new(&shaded_scene(Some(0.3)), DaylightSettings::default());
    let lum = 0.3 / PI * 5000.0;
    d.set_closed(0, lum);
    for (p, n) in [(DVec3::new(2.0, 1.0, 0.8), DVec3::Z), (DVec3::new(2.0, 3.0, 1.2), -DVec3::Y)] {
        let k = 1000;
        let da = u.cross(v).length() / (k * k) as f64;
        let mut e = 0.0;
        for i in 0..k {
            for j in 0..k {
                let s = o + u * ((i as f64 + 0.5) / k as f64) + v * ((j as f64 + 0.5) / k as f64);
                let dv = s - p;
                let d2 = dv.length_squared();
                let dir = dv / d2.sqrt();
                e += lum * dir.dot(n).max(0.0) * dir.dot(-DVec3::Y).max(0.0) / d2 * da;
            }
        }
        t.add(format!("closed blinds glowing, point ({}, {}, {})", p.x, p.y, p.z), e, d.direct_at(p, n, None));
        t.add(format!("closed blinds let no sun in, point ({}, {})", p.x, p.y), 0.0, d.sun_at(p, n, sun_vector(40.0, 180.0), None));
    }

    // The year with blinds: one hour against the moment's own calculation.
    let mut scene = facade_scene(0.7, true);
    scene.openings[0].shading.blinds = Some(0.25);
    scene.openings.push(scene.openings[0]);
    scene.openings[1].placement = Placement::Wall { wall: 1, start: 2.0, end: 3.5, bottom: 1.0, top: 2.2 };
    let prepared = radiosity::prepare(&scene);
    let plane: Vec<(DVec3, DVec3)> = (0..6).flat_map(|i| (0..5).map(move |j| (DVec3::new(0.5 + i as f64, 0.5 + j as f64, 0.8), DVec3::Z))).collect();
    let sun = DVec3::new(0.3, -0.8, 0.5).normalize();
    for (name, hour) in [
        ("sunny hour", HourSky { sun: Some(sun), direct_normal: 60000.0, diffuse_horizontal: 20000.0, sunshine: true }),
        ("overcast hour", HourSky { sun: Some(sun), direct_normal: 0.0, diffuse_horizontal: 15000.0, sunshine: false }),
    ] {
        let sky = Sky::perez(sun, hour.direct_normal, hour.diffuse_horizontal);
        let model = annual::Model::new(&scene, &prepared, plane.clone(), false, &[hour], 0.2, 1e-7);
        let moment = daylight::Moment { sun: hour.sun, direct_normal: hour.direct_normal, diffuse_horizontal: hour.diffuse_horizontal, sky, ground_reflectance: 0.2 };
        let by_rule = daylight::moment_blinds(&scene, &prepared, moment, &plane);
        let closed = model.blinds(plane.len(), &hour);
        let ids = model.openings_with_blinds();
        let model_closed: Vec<usize> = ids.iter().zip(&closed).filter(|(_, c)| **c).map(|(&s, _)| s).collect();
        assert_eq!(by_rule, model_closed, "{name}: the same blinds close");
        if name == "sunny hour" {
            assert!(!by_rule.is_empty(), "the sun closes some blinds");
        }
        let full = daylight::solve_moment_with(&scene, &prepared, moment, &by_rule, 1e-7);
        for i in [0, 7, 14, 29] {
            let (p, n) = plane[i];
            t.add(format!("{name}, blinds {by_rule:?}, point {}", i + 1), full.lux_at(p, n), model.lux(i, &hour, &closed).0);
        }
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

/// Sky direction from zenith angle and azimuth (degrees, azimuth from the x axis).
fn zenith_azimuth(z: f64, az: f64) -> DVec3 {
    let (z, az) = (z.to_radians(), az.to_radians());
    DVec3::new(z.sin() * az.cos(), z.sin() * az.sin(), z.cos())
}

/// Illuminance from the sky on a plane facing `n`, by a fine sum over the sky: 720 × 1440
/// directions, finer than the 90 × 180 the program uses.
fn sky_illuminance_brute(sky: Sky, n: DVec3) -> f64 {
    let (na, nz) = (720, 1440);
    let (da, dz) = (PI / 2.0 / na as f64, 2.0 * PI / nz as f64);
    let mut e = 0.0;
    for i in 0..na {
        let alt = (i as f64 + 0.5) * da;
        for j in 0..nz {
            let az = (j as f64 + 0.5) * dz;
            let d = DVec3::new(alt.cos() * az.cos(), alt.cos() * az.sin(), alt.sin());
            let c = d.dot(n);
            if c > 0.0 {
                e += sky_luminance(sky, d) * c * alt.cos() * da * dz;
            }
        }
    }
    e
}

/// CIE standard general skies (ISO 15469 / CIE S 011) and the Perez all-weather sky. The
/// relative luminance L/Lz against the published examples (Z = 45°, α = 180°, sun at
/// Zs = 30°, αs = 0°); each sky scaled to give exactly the outdoor illuminance on a
/// horizontal plane, and its stored illuminance on vertical planes, both against a sum over
/// 1 million directions; then the sky component through a rooflight and a window, against
/// brute force over the opening, for a clear sky (type 12) and Perez skies.
#[test]
fn tc22_general_skies() {
    let mut t = Table::new("TC22 CIE standard general skies and the Perez sky");
    for (kind, expected) in [(1, 0.8325846), (12, 0.4544524)] {
        let d = calc::sky::Distribution::cie(kind, zenith_azimuth(30.0, 0.0));
        t.add(format!("type {kind}: L/Lz at Z 45°, α 180° (sun Z 30°)"), expected, d.relative(zenith_azimuth(45.0, 180.0)) / d.relative(DVec3::Z));
    }
    let sun = zenith_azimuth(40.0, 250.0);
    let skies = [
        ("CIE type 1, overcast", Sky::cie(1, sun)),
        ("CIE type 7, partly cloudy", Sky::cie(7, sun)),
        ("CIE type 12, clear", Sky::cie(12, sun)),
        ("Perez, clear", Sky::perez(sun, 75000.0, 12000.0)),
        ("Perez, hazy", Sky::perez(sun, 25000.0, 30000.0)),
    ];
    for (name, sky) in skies {
        t.add(format!("{name}: horizontal illuminance"), sky_illuminance_brute(sky, DVec3::Z), OUTDOOR);
        for az in [0.0f64, 90.0, 250.0] {
            let n = DVec3::new(az.to_radians().cos(), az.to_radians().sin(), 0.0);
            t.add(format!("{name}: vertical facing {az}°"), sky_illuminance_brute(sky, n), sky.vertical_illuminance_facing(n));
        }
    }
    // The window faces -y (azimuth 270°), so the sun at 250° is in front of it.
    for (name, sky) in [("CIE type 12", Sky::cie(12, sun)), ("Perez, clear", Sky::perez(sun, 75000.0, 12000.0)), ("Perez, hazy", Sky::perez(sun, 25000.0, 30000.0))] {
        let settings = DaylightSettings { sky, ground_reflectance: 0.0 };
        let roof = Daylight::new(&roof_scene(1.0, false), settings);
        for (x, y, z) in [(3.0, 2.0, 0.0), (1.0, 0.5, 0.0)] {
            let p = DVec3::new(x, y, z);
            t.add(format!("{name}, rooflight, ({x}, {y}, {z})"), roof_brute(sky, |_| 1.0, p), roof.direct_at(p, DVec3::Z, None));
        }
        let facade = Daylight::new(&facade_scene(1.0, false), settings);
        for (x, y, z, n) in [(2.0, 1.0, 0.85, DVec3::Z), (4.5, 3.0, 0.85, DVec3::Z), (2.0, 2.0, 1.6, -DVec3::Y)] {
            let p = DVec3::new(x, y, z);
            t.add(format!("{name}, window, ({x}, {y}, {z})"), facade_brute(sky, 0.0, |_| 1.0, p, n), facade.direct_at(p, n, None));
        }
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.3} %", worst * 100.0);
}

// ------------------------------------------------- 23. daylight between rooms

/// Room A (4 × 4 × 3 m) has a window in wall 0 (y = 0: x 1–3 m, sill 1.0 m, head 2.2 m) and
/// an opening in wall 2 (y = 4: x 1–3 m, 0–2.4 m high) into room B, the same size, just north
/// of it. Light at a point of B from the sky seen through both openings, against brute force
/// over the window keeping the rays that also pass the opening between the rooms.
fn brute_force_through_door(sky: Sky, tau: impl Fn(f64) -> f64, door_tau: f64, p: DVec3, n: DVec3) -> f64 {
    let k = 1000;
    let (u, v) = (DVec3::X * 2.0, DVec3::Z * 1.2);
    let origin = DVec3::new(1.0, 0.0, 1.0);
    let da = u.cross(v).length() / (k * k) as f64;
    let mut e = 0.0;
    for i in 0..k {
        for j in 0..k {
            let s = origin + u * ((i as f64 + 0.5) / k as f64) + v * ((j as f64 + 0.5) / k as f64);
            let d = s - p;
            // Where the ray crosses y = 4, the plane of the opening between the rooms.
            let c = p + d * ((4.0 - p.y) / d.y);
            if !(1.0..=3.0).contains(&c.x) || !(0.0..=2.4).contains(&c.z) {
                continue;
            }
            let d2 = d.length_squared();
            let dir = d / d2.sqrt();
            let (cos_r, cos_w) = (dir.dot(n), -dir.dot(DVec3::Y));
            if cos_r > 0.0 && cos_w > 0.0 && dir.z >= 0.0 {
                e += sky_luminance(sky, dir) * tau(cos_w) * door_tau * cos_r * cos_w / d2 * da;
            }
        }
    }
    e
}

fn two_rooms(window_tau: f64, glazed: bool, door: Placement, door_tau: f64, refl: Reflectances) -> (Scene, Scene) {
    let mut a = Scene::rectangle(4.0, 4.0, 3.0, refl);
    a.openings.push(Opening { placement: Placement::Wall { wall: 0, start: 1.0, end: 3.0, bottom: 1.0, top: 2.2 }, transmittance: window_tau, glazed, depth: 0.0, internal: false, shading: Default::default() });
    let (back, front) = match door {
        Placement::Wall { start, end, bottom, top, .. } => (
            Placement::Wall { wall: 2, start: 4.0 - end, end: 4.0 - start, bottom, top },
            Placement::Wall { wall: 0, start, end, bottom, top },
        ),
        p => (p, p),
    };
    a.openings.push(Opening { placement: back, transmittance: door_tau, glazed: false, depth: 0.0, internal: true, shading: Default::default() });
    let mut b = Scene::rectangle(4.0, 4.0, 3.0, refl);
    b.openings.push(Opening { placement: front, transmittance: door_tau, glazed: false, depth: 0.0, internal: true, shading: Default::default() });
    (a, b)
}

/// Daylight between rooms. Sky light at points of room B seen through room A's window and the
/// opening between the rooms, against brute force, for an open doorway and internal glazing,
/// under the CIE overcast and a clear CIE sky; the sun through both, at points in and out of
/// its patch and as the flux on B's floor. Then one 8 m room cut in two by a fully open wall,
/// against the same room in one piece: daylight factors, and lux at a sunny moment.
#[test]
fn tc23_daylight_between_rooms() {
    use calc::floor::{self, DaylightRoom, Link, Outdoor};
    let mut t = Table::new("TC23 daylight between rooms");
    let none = Reflectances { ceiling: 0.0, walls: 0.0, floor: 0.0 };
    let door = Placement::Wall { wall: 0, start: 1.0, end: 3.0, bottom: 0.0, top: 2.4 };
    let link = [Link { a: (0, 1), b: (1, 0), transmittance: 1.0 }];
    let points = [
        (DVec3::new(2.0, 1.0, 0.8), DVec3::Z),
        (DVec3::new(1.5, 2.5, 0.8), DVec3::Z),
        (DVec3::new(2.5, 1.0, 0.0), DVec3::Z),
        (DVec3::new(2.0, 3.99, 1.2), -DVec3::Y),
        (DVec3::new(3.5, 0.5, 0.8), DVec3::Z),
    ];
    let clear = Sky::cie(12, sun_vector(40.0, 160.0));
    for (name, sky, glazed, window_tau, door_tau) in
        [("overcast, open door", Sky::CieOvercast, false, 1.0, 1.0), ("clear sky, glazed window, glass between", clear, true, 0.7, 0.8)]
    {
        let (a, b) = two_rooms(window_tau, glazed, door, door_tau, none);
        let (pa, pb) = (radiosity::prepare(&a), radiosity::prepare(&b));
        let (da, db) = (Daylight::new(&a, DaylightSettings { sky, ground_reflectance: 0.0 }), Daylight::new(&b, DaylightSettings { sky, ground_reflectance: 0.0 }));
        let rooms = [DaylightRoom { prepared: &pa, daylight: &da, origin: DVec2::ZERO }, DaylightRoom { prepared: &pb, daylight: &db, origin: DVec2::new(0.0, 4.0) }];
        let links = [Link { transmittance: door_tau, ..link[0] }];
        let sol = floor::solve_daylight(&rooms, &links, Outdoor { sky: 1.0, sun: None }, 1e-9);
        let tau = |c: f64| if glazed { window_tau * daylight::glazing_angle_factor(c) } else { window_tau };
        for (p, n) in points {
            let got: f64 = sol.borrowed[1].iter().map(|b| b.sky_at(p, n, None)).sum();
            let reference = brute_force_through_door(sky, tau, door_tau, p + DVec3::Y * 4.0, n);
            t.add(format!("{name}: B ({}, {}, {})", p.x, p.y, p.z), reference, got);
        }
    }
    // Sun from the south, 15° high: through the window and the open door onto B's floor.
    let alt = 15f64;
    let s = sun_vector(alt, 180.0);
    let (a, b) = two_rooms(1.0, false, door, 0.8, none);
    let (pa, pb) = (radiosity::prepare(&a), radiosity::prepare(&b));
    let (da, db) = (Daylight::new(&a, DaylightSettings::default()), Daylight::new(&b, DaylightSettings::default()));
    let rooms = [DaylightRoom { prepared: &pa, daylight: &da, origin: DVec2::ZERO }, DaylightRoom { prepared: &pb, daylight: &db, origin: DVec2::new(0.0, 4.0) }];
    let sol = floor::solve_daylight(&rooms, &[Link { transmittance: 0.8, ..link[0] }], Outdoor { sky: 1.0, sun: Some((s, 1.0)) }, 1e-9);
    let sun_b = |p: DVec3| sol.borrowed[1].iter().map(|b| b.sun_at(p, DVec3::Z, s, None)).sum::<f64>();
    // Independent check: back along the sun, the ray must cross y = 4 within the door and y = 0 within the window.
    let lit = |p: DVec3| {
        let q = p + DVec3::Y * 4.0;
        let at = |y: f64| q + s * ((y - q.y) / s.y);
        let (c, w) = (at(4.0), at(0.0));
        (1.0..=3.0).contains(&c.x) && (0.0..=2.4).contains(&c.z) && (1.0..=3.0).contains(&w.x) && (1.0..=2.2).contains(&w.z)
    };
    for (x, y) in [(2.0, 0.5), (1.2, 2.0), (2.8, 3.5), (0.5, 2.0), (3.5, 1.0)] {
        let p = DVec3::new(x, y, 0.0);
        let reference = if lit(p) { 0.8 * alt.to_radians().sin() } else { 0.0 };
        t.add(format!("sun 15°: B floor ({x}, {y}) {}", if lit(p) { "in the patch" } else { "outside" }), reference, sun_b(p));
    }
    // Every floor point with y in 0–4 and x in 1–3 sees the sun through both: 8 m².
    let (nx, ny) = (400, 400);
    let flux: f64 = (0..nx)
        .flat_map(|i| (0..ny).map(move |j| DVec3::new((i as f64 + 0.5) * 4.0 / nx as f64, (j as f64 + 0.5) * 4.0 / ny as f64, 0.0)))
        .map(sun_b)
        .sum::<f64>()
        * 16.0
        / (nx * ny) as f64;
    t.add("sun 15°: flux on B's floor = 0.8 sin 15° × 8 m²", 0.8 * alt.to_radians().sin() * 8.0, flux);

    // One room cut in two by a fully open wall, against the room in one piece.
    for rho in [0.0, 0.5, 0.8] {
        let refl = Reflectances { ceiling: rho, walls: rho, floor: rho };
        let window = Opening { placement: Placement::Wall { wall: 0, start: 1.0, end: 3.0, bottom: 1.0, top: 2.2 }, transmittance: 1.0, glazed: false, depth: 0.0, internal: false, shading: Default::default() };
        let mut whole = Scene::rectangle(4.0, 8.0, 3.0, refl);
        whole.max_patches = 7200;
        whole.openings.push(window);
        let pw = radiosity::prepare(&whole);
        let wall = Placement::Wall { wall: 0, start: 0.0, end: 4.0, bottom: 0.0, top: 3.0 };
        let (a, b) = two_rooms(1.0, false, wall, 1.0, refl);
        let (pa, pb) = (radiosity::prepare(&a), radiosity::prepare(&b));
        let grid = |y0: f64| -> Vec<DVec3> { (0..8).flat_map(|i| (0..8).map(move |j| DVec3::new(0.25 + 0.5 * i as f64, y0 + 0.25 + 0.5 * j as f64, 0.0))).collect() };
        let avg = |pts: Vec<DVec3>, f: &dyn Fn(DVec3) -> f64| pts.iter().map(|&p| f(p)).sum::<f64>() / pts.len() as f64;
        let up = DVec3::Z;
        // Daylight factors under the CIE overcast sky.
        let settings = DaylightSettings { sky: Sky::CieOvercast, ground_reflectance: 0.2 };
        let one = daylight::solve(&whole, &pw, settings, 1e-9);
        let (da, db) = (Daylight::new(&a, settings), Daylight::new(&b, settings));
        let rooms = [DaylightRoom { prepared: &pa, daylight: &da, origin: DVec2::ZERO }, DaylightRoom { prepared: &pb, daylight: &db, origin: DVec2::new(0.0, 4.0) }];
        let sol = floor::solve_daylight(&rooms, &link, Outdoor { sky: 1.0, sun: None }, 1e-9);
        let half = |r: usize, p: DVec3| {
            let s = &sol.rooms[r];
            let d = if r == 0 { &da } else { &db };
            d.direct_at(p, up, None) + sol.borrowed[r].iter().map(|b| b.sky_at(p, up, None)).sum::<f64>() + s.indirect_at(p, up)
        };
        t.add(format!("cut room, DF near the window, ρ = {rho}"), avg(grid(0.0), &|p| one.df_at(p, up)), avg(grid(0.0), &|p| half(0, p)));
        t.add(format!("cut room, DF in the far half, ρ = {rho}"), avg(grid(4.0), &|p| one.df_at(p, up)), avg(grid(0.0), &|p| half(1, p)));
        // A sunny moment: Perez sky with the sun from the south-south-east, 35° high.
        let sun = sun_vector(35.0, 165.0);
        let moment = daylight::Moment { sun: Some(sun), direct_normal: 50000.0, diffuse_horizontal: 15000.0, sky: Sky::perez(sun, 50000.0, 15000.0), ground_reflectance: 0.2 };
        let one = daylight::solve_moment(&whole, &pw, moment, 1e-9);
        let (ma, mb) = (daylight::moment_daylight(&a, moment, &[]), daylight::moment_daylight(&b, moment, &[]));
        let (scale, s) = moment.outdoor();
        let rooms = [DaylightRoom { prepared: &pa, daylight: &ma, origin: DVec2::ZERO }, DaylightRoom { prepared: &pb, daylight: &mb, origin: DVec2::new(0.0, 4.0) }];
        let sol = floor::solve_daylight(&rooms, &link, Outdoor { sky: scale, sun: s.map(|s| (s, moment.direct_normal)) }, 1e-9);
        let lux = |r: usize, p: DVec3| {
            let d = if r == 0 { &ma } else { &mb };
            let b = &sol.borrowed[r];
            scale * (d.direct_at(p, up, None) + b.iter().map(|b| b.sky_at(p, up, None)).sum::<f64>())
                + moment.direct_normal * (d.sun_at(p, up, sun, None) + b.iter().map(|b| b.sun_at(p, up, sun, None)).sum::<f64>())
                + sol.rooms[r].indirect_at(p, up)
        };
        t.add(format!("cut room, sunny moment near the window, ρ = {rho}"), avg(grid(0.0), &|p| one.lux_at(p, up)), avg(grid(0.0), &|p| lux(0, p)));
        t.add(format!("cut room, sunny moment in the far half, ρ = {rho}"), avg(grid(4.0), &|p| one.lux_at(p, up)), avg(grid(0.0), &|p| lux(1, p)));
    }
    let worst = t.finish();
    assert!(worst < 0.01, "worst error {:.2} %", worst * 100.0);
}

/// The year in a room lit only through an opening from the room next door: one room cut in
/// two by a fully open wall, the far half against the room in one piece. Daylight of single
/// hours (sunny, hazy, overcast) at the far half's points, and its hours of sun.
#[test]
fn tc24_the_year_through_a_door() {
    use calc::annual::{self, HourSky};
    use calc::floor::{self, Link};
    let mut t = Table::new("TC24 the year through a door");
    let link = [Link { a: (0, 1), b: (1, 0), transmittance: 1.0 }];
    let uniform = DaylightSettings { sky: Sky::Uniform, ground_reflectance: 0.0 };
    // Points of the far half, in its own coordinates; the room in one piece has them 4 m further.
    let far: Vec<(DVec3, DVec3)> = vec![
        (DVec3::new(2.0, 0.5, 0.8), DVec3::Z),
        (DVec3::new(1.0, 2.0, 0.8), DVec3::Z),
        (DVec3::new(3.0, 3.5, 0.8), DVec3::Z),
        (DVec3::new(2.0, 3.99, 1.2), -DVec3::Y),
        (DVec3::new(0.01, 2.0, 1.2), DVec3::X),
    ];
    let shift = DVec3::Y * 4.0;
    let sun = sun_vector(35.0, 165.0);
    for rho in [0.0, 0.5, 0.8] {
        let refl = Reflectances { ceiling: rho, walls: rho, floor: rho };
        let window = Opening { placement: Placement::Wall { wall: 0, start: 1.0, end: 3.0, bottom: 1.0, top: 2.2 }, transmittance: 1.0, glazed: false, depth: 0.0, internal: false, shading: Default::default() };
        let mut whole = Scene::rectangle(4.0, 8.0, 3.0, refl);
        whole.max_patches = 7200;
        whole.openings.push(window);
        let pw = radiosity::prepare(&whole);
        let wall = Placement::Wall { wall: 0, start: 0.0, end: 4.0, bottom: 0.0, top: 3.0 };
        let (a, b) = two_rooms(1.0, false, wall, 1.0, refl);
        let prepared = [Arc::new(radiosity::prepare(&a)), Arc::new(radiosity::prepare(&b))];
        let daylights = [Daylight::new(&a, uniform), Daylight::new(&b, uniform)];
        let next = floor::next_doors(&prepared, &daylights, &[DVec2::ZERO, DVec2::new(0.0, 4.0)], &link, 1);
        assert_eq!(next.len(), 1);
        for (name, hour) in [
            ("sunny hour", HourSky { sun: Some(sun), direct_normal: 50000.0, diffuse_horizontal: 15000.0, sunshine: true }),
            ("hazy hour", HourSky { sun: Some(sun), direct_normal: 20000.0, diffuse_horizontal: 30000.0, sunshine: true }),
            ("overcast hour", HourSky { sun: Some(sun), direct_normal: 0.0, diffuse_horizontal: 15000.0, sunshine: false }),
        ] {
            let coeffs = annual::Coefficients::with_next_doors(&daylights[1], &next, &prepared[1], far.clone(), false, &[hour], 0.2, 1e-7);
            let moment = daylight::Moment {
                sun: hour.sun,
                direct_normal: hour.direct_normal,
                diffuse_horizontal: hour.diffuse_horizontal,
                sky: Sky::perez(sun, hour.direct_normal, hour.diffuse_horizontal),
                ground_reflectance: 0.2,
            };
            let one = daylight::solve_moment(&whole, &pw, moment, 1e-7);
            for (i, &(p, n)) in far.iter().enumerate() {
                t.add(format!("ρ = {rho}, {name}, far point {}", i + 1), one.lux_at(p + shift, n), coeffs.lux(i, &hour).0);
            }
        }
        // Hours of sun over a year at 50° N, every hour, at the far half's floor.
        if rho == 0.0 {
            let site = annual::Site { latitude: 50.0, longitude: 0.0, utc_offset: 0.0, north_deg: 0.0 };
            let steps = annual::year_steps(&site, 0.0, None);
            let floor_points: Vec<(DVec3, DVec3)> = (0..4).flat_map(|i| (0..4).map(move |j| (DVec3::new(0.5 + i as f64, 0.5 + j as f64, 0.0), DVec3::Z))).collect();
            let borrowed: Vec<daylight::Borrowed> = next.iter().map(|nd| nd.borrowed.clone()).collect();
            let got = annual::sun_hours_with(&daylights[1], &borrowed, prepared[1].occluders(), &floor_points, &steps);
            let shifted: Vec<(DVec3, DVec3)> = floor_points.iter().map(|&(p, n)| (p + shift, n)).collect();
            let want = annual::sun_hours(&Daylight::new(&whole, uniform), pw.occluders(), &shifted, &steps);
            let total = |v: &[(f64, f64)]| v.iter().map(|x| x.0).sum::<f64>();
            assert!(total(&want) > 0.0, "the sun reaches the far half");
            t.add("hours of sun over the year, far half's floor (sum of 16 points)", total(&want), total(&got));
        }
    }
    let worst = t.finish();
    // Reflected light agrees within 1 %; the direct sky of a clear hour seen through two
    // openings in a row is a small piece of sky, where the sky grid's interpolation of the
    // bright patch round the sun is felt most (TC20 allows 3 % for a room's own windows).
    assert!(worst < 0.05, "worst error {:.2} %", worst * 100.0);
}
