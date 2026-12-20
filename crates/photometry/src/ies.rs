//! IES LM-63 reader: LM-63-1986, -1991, -1995, -2002 and -2019 files.
//!
//! Layout: an optional `IESNA…` version line, keyword lines (`[KEY] value`,
//! or free text in 1986 files), a `TILT=` line, and then a free-form stream of
//! numbers separated by whitespace or commas.

use crate::{
    parse_num, PhotometricType, Photometry, PhotometryError, SourceFormat, Symmetry,
};

pub fn parse_ies(text: &str) -> Result<Photometry, PhotometryError> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    let mut metadata: Vec<(String, String)> = Vec::new();
    let mut warnings = Vec::new();
    let mut tilt: Option<String> = None;

    for raw in lines.by_ref() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        let upper = line.to_ascii_uppercase();
        if upper.starts_with("TILT") && line.contains('=') {
            tilt = Some(line.split_once('=').map(|(_, v)| v.trim().to_owned()).unwrap_or_default());
            break;
        }
        if upper.starts_with("IESNA") {
            metadata.push(("FORMAT".into(), line.to_owned()));
        } else if let Some(rest) = line.strip_prefix('[') {
            let (key, value) = rest.split_once(']').unwrap_or((rest, ""));
            let key = key.trim().to_ascii_uppercase();
            let value = value.trim().to_owned();
            if key == "MORE"
                && let Some(last) = metadata.last_mut()
            {
                last.1.push(' ');
                last.1.push_str(&value);
                continue;
            }
            metadata.push((key, value));
        } else {
            // LM-63-1986 has no keywords: keep the descriptive text.
            metadata.push(("TEXT".into(), line.to_owned()));
        }
    }
    let tilt = tilt.ok_or(PhotometryError::Truncated("TILT= line"))?;

    let rest: Vec<&str> = lines.collect();
    let joined = rest.join(" ");
    let mut tokens = joined
        .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
        .filter(|t| !t.is_empty());
    let mut next = |field: &'static str| -> Result<f64, PhotometryError> {
        let tok = tokens.next().ok_or(PhotometryError::Truncated(field))?;
        parse_num(tok).ok_or_else(|| PhotometryError::InvalidValue { field, value: tok.to_owned() })
    };

    match tilt.to_ascii_uppercase().as_str() {
        "NONE" | "" => {}
        "INCLUDE" => {
            let _geometry = next("TILT lamp-to-luminaire geometry")?;
            let n = next("TILT angle count")?.max(0.0) as usize;
            for _ in 0..(2 * n) {
                next("TILT data")?;
            }
            warnings.push(
                "TILT=INCLUDE data was read; tilt corrections are not applied yet".into(),
            );
        }
        other => warnings.push(format!(
            "TILT refers to an external file ({other}); tilt corrections are not applied"
        )),
    }

    let num_lamps = next("number of lamps")?;
    let lumens_per_lamp = next("lumens per lamp")?;
    let multiplier = next("candela multiplier")?;
    let n_v = count(next("number of vertical angles")?, "number of vertical angles")?;
    let n_h = count(next("number of horizontal angles")?, "number of horizontal angles")?;
    let ptype = match next("photometric type")? as i64 {
        1 => PhotometricType::C,
        2 => PhotometricType::B,
        3 => PhotometricType::A,
        other => {
            warnings.push(format!("unknown photometric type {other}; assuming Type C"));
            PhotometricType::C
        }
    };
    let units = next("units type")?;
    let to_m = if units as i64 == 1 { 0.3048 } else { 1.0 };
    let width = next("luminous width")?.abs() * to_m;
    let length = next("luminous length")?.abs() * to_m;
    let height = next("luminous height")?.abs() * to_m;
    let ballast = next("ballast factor")?;
    let ballast_lamp = next("ballast-lamp photometric factor / future use")?;
    let watts = next("input watts")?;

    let mut v_angles = Vec::with_capacity(n_v);
    for _ in 0..n_v {
        v_angles.push(next("vertical angles")?);
    }
    let mut h_angles = Vec::with_capacity(n_h);
    for _ in 0..n_h {
        h_angles.push(next("horizontal angles")?);
    }

    let mut scale = multiplier;
    for (factor, name) in [(ballast, "ballast factor"), (ballast_lamp, "ballast-lamp factor")] {
        if factor > 0.0 {
            scale *= factor;
        } else {
            warnings.push(format!("{name} is {factor}; ignored"));
        }
    }
    if scale <= 0.0 {
        warnings.push(format!("candela multiplier is {multiplier}; using 1"));
        scale = 1.0;
    }

    let mut candela = Vec::with_capacity(n_h);
    'planes: for hi in 0..n_h {
        let mut row = Vec::with_capacity(n_v);
        for _ in 0..n_v {
            match next("candela values") {
                Ok(v) => row.push(v * scale),
                Err(PhotometryError::Truncated(_)) => {
                    warnings.push(format!(
                        "file ends early: {} of {} candela planes read; missing values set to 0",
                        hi, n_h
                    ));
                    row.resize(n_v, 0.0);
                    candela.push(row);
                    while candela.len() < n_h {
                        candela.push(vec![0.0; n_v]);
                    }
                    break 'planes;
                }
                Err(e) => return Err(e),
            }
        }
        candela.push(row);
    }

    let symmetry = match ptype {
        PhotometricType::C => type_c_symmetry(&h_angles, &mut warnings),
        _ => Symmetry::None,
    };

    let key = |k: &str| {
        metadata
            .iter()
            .find(|(key, _)| key == k)
            .map(|(_, v)| v.clone())
            .unwrap_or_default()
    };
    let manufacturer = key("MANUFAC");
    let luminaire = key("LUMINAIRE");
    let mut catalog_number = key("LUMCAT");
    if catalog_number.is_empty() && manufacturer.is_empty() && luminaire.is_empty() {
        catalog_number = key("TEXT");
    }

    Photometry {
        format: SourceFormat::Ies,
        manufacturer,
        luminaire,
        catalog_number,
        metadata,
        photometric_type: ptype,
        symmetry,
        h_angles,
        v_angles,
        candela,
        lamp_lumens: (lumens_per_lamp > 0.0).then(|| lumens_per_lamp * num_lamps.max(1.0)),
        input_watts: (watts > 0.0).then_some(watts),
        luminous_width_m: width,
        luminous_length_m: length,
        luminous_height_m: height,
        warnings,
    }
    .validate()
}

fn count(v: f64, field: &'static str) -> Result<usize, PhotometryError> {
    if v >= 1.0 && v.fract() == 0.0 && v < 100_000.0 {
        Ok(v as usize)
    } else {
        Err(PhotometryError::InvalidValue { field, value: v.to_string() })
    }
}

fn type_c_symmetry(h: &[f64], warnings: &mut Vec<String>) -> Symmetry {
    let first = h[0];
    let last = *h.last().unwrap();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    if h.len() == 1 || near(first, last) {
        Symmetry::Rotational
    } else if near(first, 0.0) && near(last, 90.0) {
        Symmetry::Quadrant
    } else if near(first, 0.0) && near(last, 180.0) {
        Symmetry::Bilateral0_180
    } else if near(first, 90.0) && near(last, 270.0) {
        Symmetry::Bilateral90_270
    } else {
        if !(near(last - first, 360.0) || last - first > 300.0) {
            warnings.push(format!(
                "unusual horizontal range {first}°–{last}°; directions outside it use the nearest plane"
            ));
        }
        Symmetry::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "IESNA:LM-63-2002
[TEST] T1
[MANUFAC] Example Co
[LUMCAT] DL-100
[LUMINAIRE] 150 mm downlight
[MORE] with clear lens
TILT=NONE
1 -1 1 3 1 1 2 0.15 0.15 0.0
1.0 1.0 12
0 45 90
0
1000 800 0
";

    #[test]
    fn parses_lm63_2002() {
        let p = parse_ies(SAMPLE).unwrap();
        assert_eq!(p.catalog_number, "DL-100");
        assert_eq!(p.luminaire, "150 mm downlight with clear lens");
        assert_eq!(p.symmetry, Symmetry::Rotational);
        assert_eq!(p.lamp_lumens, None, "-1 lumens means absolute photometry");
        assert_eq!(p.input_watts, Some(12.0));
        assert!((p.intensity(123.0, 22.5) - 900.0).abs() < 1e-9);
        assert!(p.warnings.is_empty(), "{:?}", p.warnings);
    }

    #[test]
    fn parses_1986_with_commas_feet_and_tilt_include() {
        let text = "Old style luminaire
Some lab 1987
TILT=INCLUDE
1
3
0, 45, 90
1, 0.9, 0.8
2, 2000, 2.0, 2, 2, 1, 1, 1.0, 2.0, 0
0.95, 1, 40
0, 90
0, 90
100, 50
100, 0
";
        let p = parse_ies(text).unwrap();
        assert_eq!(p.symmetry, Symmetry::Quadrant);
        assert_eq!(p.lamp_lumens, Some(4000.0));
        assert!((p.luminous_width_m - 0.3048).abs() < 1e-9);
        // multiplier 2 × ballast 0.95
        assert!((p.intensity(0.0, 0.0) - 190.0).abs() < 1e-9);
        assert!((p.intensity(90.0, 90.0)).abs() < 1e-9);
        assert_eq!(p.catalog_number, "Old style luminaire");
        assert!(p.warnings.iter().any(|w| w.contains("TILT")));
    }

    #[test]
    fn truncated_candela_is_padded_not_rejected() {
        let text = "IESNA:LM-63-1995\nTILT=NONE\n1 1000 1 2 2 1 2 0 0 0\n1 1 10\n0 90\n0 180\n500 250\n";
        let p = parse_ies(text).unwrap();
        assert_eq!(p.candela.len(), 2);
        assert!(p.warnings.iter().any(|w| w.contains("ends early")));
    }

    #[test]
    fn missing_tilt_is_an_error() {
        assert!(parse_ies("IESNA:LM-63-2002\n[TEST] x\n").is_err());
    }
}
