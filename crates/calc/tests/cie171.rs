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
fn sky_luminance(sky: Sky, sin_alt: f64) -> f64 {
    match sky {
        Sky::Uniform => OUTDOOR / PI,
        Sky::CieOvercast => OUTDOOR * 9.0 / (7.0 * PI) * (1.0 + 2.0 * sin_alt) / 3.0,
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
                let l = if dir.z >= 0.0 { sky_luminance(sky, dir.z) } else { ground };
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
