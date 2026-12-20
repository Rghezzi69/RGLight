//! Loads every file in `examples/` through the public API.

use photometry::{Photometry, Symmetry};
use std::path::Path;

fn example(name: &str) -> Photometry {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples").join(name);
    Photometry::from_path(&path).unwrap_or_else(|e| panic!("{name}: {e}"))
}

#[test]
fn downlight_sample() {
    let p = example("LP-DL150_downlight.ies");
    assert_eq!(p.symmetry, Symmetry::Rotational);
    assert_eq!(p.catalog_number, "LP-DL150");
    assert!((p.intensity(0.0, 0.0) - 2400.0).abs() < 1e-6);
    assert_eq!(p.intensity(0.0, 120.0), 0.0);
    let flux = p.integrated_flux();
    // ∫ 2400 cos^1.6 γ dΩ over the lower hemisphere = 2π·2400/2.6
    let expect = 2.0 * std::f64::consts::PI * 2400.0 / 2.6;
    assert!((flux - expect).abs() / expect < 0.01, "flux {flux} vs {expect}");
}

#[test]
fn batten_sample() {
    let p = example("LP-LB1200_batten.ies");
    assert_eq!(p.symmetry, Symmetry::Bilateral0_180);
    // Mirror: C300 must equal C60.
    assert!((p.intensity(300.0, 40.0) - p.intensity(60.0, 40.0)).abs() < 1e-9);
    assert!(p.intensity(90.0, 135.0) > 0.0, "has an up-light component");
    assert!((p.luminous_length_m - 1.2).abs() < 1e-9);
}

#[test]
fn every_example_loads_without_warnings() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        let p = Photometry::from_path(&path).unwrap();
        assert!(p.warnings.is_empty(), "{}: {:?}", path.display(), p.warnings);
    }
}
