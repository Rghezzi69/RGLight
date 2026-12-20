//! EULUMDAT (`.ldt`) reader. A fixed line-oriented layout; intensities are
//! stored in cd/klm and converted here to absolute candela using the total
//! lamp flux and the conversion factor.

use crate::{parse_num, PhotometricType, Photometry, PhotometryError, SourceFormat, Symmetry};

pub fn parse_eulumdat(text: &str) -> Result<Photometry, PhotometryError> {
    let text = text.trim_start_matches('\u{feff}');
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut pos = 0usize;
    let mut warnings = Vec::new();

    let mut line = |field: &'static str| -> Result<&str, PhotometryError> {
        let l = lines.get(pos).ok_or(PhotometryError::Truncated(field))?;
        pos += 1;
        Ok(l.trim())
    };
    macro_rules! num {
        ($field:expr) => {{
            let l = line($field)?;
            parse_num(l).ok_or_else(|| PhotometryError::InvalidValue {
                field: $field,
                value: l.to_owned(),
            })?
        }};
    }

    let manufacturer = line("company")?.to_owned();
    let _ityp = num!("type indicator");
    let isym = num!("symmetry indicator") as i64;
    let mc = num!("number of C-planes") as usize;
    let dc = num!("C-plane spacing");
    let ng = num!("number of gamma angles") as usize;
    let dg = num!("gamma spacing");
    let report = line("measurement report")?.to_owned();
    let luminaire = line("luminaire name")?.to_owned();
    let catalog_number = line("luminaire number")?.to_owned();
    let file_name = line("file name")?.to_owned();
    let date_user = line("date/user")?.to_owned();
    let length_mm = num!("luminaire length");
    let width_mm = num!("luminaire width");
    let height_mm = num!("luminaire height");
    let lum_length_mm = num!("luminous area length");
    let lum_width_mm = num!("luminous area width");
    let lum_height_c0 = num!("luminous height C0");
    for f in ["luminous height C90", "luminous height C180", "luminous height C270"] {
        num!(f);
    }
    let dff = num!("downward flux fraction");
    let lorl = num!("light output ratio");
    let conversion = num!("intensity conversion factor");
    let tilt = num!("tilt during measurement");
    let n_sets = num!("number of lamp sets") as usize;
    if mc == 0 || ng == 0 || n_sets > 20 {
        return Err(PhotometryError::InvalidValue {
            field: "EULUMDAT header",
            value: format!("Mc={mc} Ng={ng} sets={n_sets}"),
        });
    }

    let mut total_flux = 0.0;
    let mut total_watts = 0.0;
    let mut lamp_desc = Vec::new();
    for _ in 0..n_sets {
        let count = num!("number of lamps");
        let kind = line("lamp type")?.to_owned();
        let flux = num!("lamp flux");
        let cct = line("colour temperature")?.to_owned();
        let cri = line("colour rendering")?.to_owned();
        let watts = num!("wattage");
        total_flux += flux;
        total_watts += watts;
        lamp_desc.push(format!("{count} × {kind}, {flux} lm, {cct}, CRI {cri}, {watts} W"));
        // Negative lamp counts mean absolute photometry per the format's convention.
        if count < 0.0 {
            warnings.push("negative lamp count: treating intensities as absolute".into());
        }
    }
    for _ in 0..10 {
        line("direct ratios")?;
    }

    let mut c_all = Vec::with_capacity(mc);
    for _ in 0..mc {
        c_all.push(num!("C angles"));
    }
    let mut gamma = Vec::with_capacity(ng);
    for _ in 0..ng {
        gamma.push(num!("gamma angles"));
    }

    // Which planes are stored, by index into c_all.
    let (symmetry, plane_idx): (Symmetry, Vec<usize>) = match isym {
        1 => (Symmetry::Rotational, vec![0]),
        2 => (Symmetry::Bilateral0_180, (0..=mc / 2).collect()),
        3 => (Symmetry::Bilateral90_270, (0..=mc / 2).map(|k| (3 * mc / 4 + k) % mc).collect()),
        4 => (Symmetry::Quadrant, (0..=mc / 4).collect()),
        0 => (Symmetry::None, (0..mc).collect()),
        other => {
            warnings.push(format!("unknown symmetry indicator {other}; assuming none"));
            (Symmetry::None, (0..mc).collect())
        }
    };

    // Absolute candela = cd/klm × klm × conversion factor.
    let absolute = total_flux <= 0.0;
    let klm = if absolute { 1.0 } else { total_flux / 1000.0 };
    let conv = if conversion > 0.0 { conversion } else { 1.0 };
    let mut planes = Vec::with_capacity(plane_idx.len());
    for _ in &plane_idx {
        let mut row = Vec::with_capacity(ng);
        for _ in 0..ng {
            let l = match lines.get(pos) {
                Some(l) => l.trim(),
                None => {
                    warnings.push("file ends early: missing intensities set to 0".into());
                    ""
                }
            };
            pos += 1;
            row.push(parse_num(l).unwrap_or(0.0) * klm * conv);
        }
        planes.push(row);
    }

    // Sort stored planes by angle (isym 3 begins at C270 and wraps).
    let mut h: Vec<(f64, Vec<f64>)> = plane_idx
        .iter()
        .zip(planes)
        .map(|(&i, row)| (c_all.get(i).copied().unwrap_or(i as f64 * dc), row))
        .collect();
    if symmetry == Symmetry::Bilateral90_270 {
        // Express as 90..270 so it matches the IES convention used by lookup.
        for (a, _) in h.iter_mut() {
            if *a < 90.0 {
                *a += 360.0;
            }
        }
        // 270..450 → mirror image onto 90..270: C → 540 − C.
        for (a, _) in h.iter_mut() {
            *a = 540.0 - *a;
            if *a >= 360.0 {
                *a -= 360.0;
            }
        }
    }
    h.sort_by(|a, b| a.0.total_cmp(&b.0));
    let (h_angles, candela): (Vec<f64>, Vec<Vec<f64>>) = h.into_iter().unzip();

    // Dc/Dg are informative only; many files use variable steps, so the
    // explicit angle lists are authoritative.
    let _ = (dc, dg);

    let metadata = vec![
        ("FORMAT".into(), "EULUMDAT".into()),
        ("COMPANY".into(), manufacturer.clone()),
        ("REPORT".into(), report),
        ("FILE NAME".into(), file_name),
        ("DATE/USER".into(), date_user),
        ("LUMINAIRE SIZE (mm)".into(), format!("{length_mm} × {width_mm} × {height_mm}")),
        ("DOWNWARD FLUX FRACTION".into(), format!("{dff} %")),
        ("LIGHT OUTPUT RATIO".into(), format!("{lorl} %")),
        ("TILT DURING MEASUREMENT".into(), format!("{tilt}°")),
        ("LAMPS".into(), lamp_desc.join("; ")),
    ];

    Photometry {
        format: SourceFormat::Eulumdat,
        manufacturer,
        luminaire,
        catalog_number,
        metadata,
        photometric_type: PhotometricType::C,
        symmetry,
        h_angles,
        v_angles: gamma,
        candela,
        lamp_lumens: (!absolute).then_some(total_flux),
        input_watts: (total_watts > 0.0).then_some(total_watts),
        // EULUMDAT: length is along C0–C180, width along C90–C270.
        luminous_length_m: lum_length_mm / 1000.0,
        luminous_width_m: if lum_width_mm == 0.0 { lum_length_mm } else { lum_width_mm } / 1000.0,
        luminous_height_m: lum_height_c0 / 1000.0,
        warnings,
    }
    .validate()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(isym: i64, mc: usize, intensities: &[&str]) -> String {
        let mut s = vec![
            "Example Co".to_string(),
            "1".into(),
            isym.to_string(),
            mc.to_string(),
            format!("{}", 360 / mc),
            "3".into(),
            "45".into(),
            "R-1".into(),
            "Panel".into(),
            "P-600".into(),
            "p600.ldt".into(),
            "2026-12-19".into(),
            "600".into(), "600".into(), "80".into(),
            "590".into(), "590".into(),
            "0".into(), "0".into(), "0".into(), "0".into(),
            "100".into(), "85,5".into(), "1".into(), "0".into(),
            "1".into(),
            "1".into(), "LED".into(), "4000".into(), "4000K".into(), "80".into(), "33".into(),
        ];
        s.extend((0..10).map(|_| "0.5".to_string()));
        s.extend((0..mc).map(|i| (i * 360 / mc).to_string()));
        s.extend(["0", "45", "90"].map(String::from));
        s.extend(intensities.iter().map(|v| v.to_string()));
        s.join("\r\n")
    }

    #[test]
    fn rotational_converts_cd_per_klm() {
        let p = parse_eulumdat(&sample(1, 4, &["250", "200", "0"])).unwrap();
        assert_eq!(p.symmetry, Symmetry::Rotational);
        assert_eq!(p.lamp_lumens, Some(4000.0));
        // 250 cd/klm × 4 klm
        assert!((p.intensity(77.0, 0.0) - 1000.0).abs() < 1e-9);
        assert_eq!(p.catalog_number, "P-600");
    }

    #[test]
    fn isym3_maps_onto_90_270() {
        // Planes stored for C270, C0, C90 (Mc = 4, Dc = 90).
        let p = parse_eulumdat(&sample(3, 4, &["1", "1", "1", "2", "2", "2", "3", "3", "3"])).unwrap();
        assert_eq!(p.symmetry, Symmetry::Bilateral90_270);
        assert_eq!(p.h_angles, vec![90.0, 180.0, 270.0]);
        // C0 was stored second (value 2 cd/klm → 8 cd).
        assert!((p.intensity(0.0, 0.0) - 8.0).abs() < 1e-9);
        // C270 stored first (value 1 → 4 cd); C90 stored third (value 3 → 12 cd).
        assert!((p.intensity(270.0, 0.0) - 4.0).abs() < 1e-9);
        assert!((p.intensity(90.0, 0.0) - 12.0).abs() < 1e-9);
    }

    #[test]
    fn quadrant_symmetry() {
        let p = parse_eulumdat(&sample(4, 4, &["1", "1", "1", "2", "2", "2"])).unwrap();
        assert_eq!(p.symmetry, Symmetry::Quadrant);
        assert!((p.intensity(270.0, 0.0) - 8.0).abs() < 1e-9);
    }
}
