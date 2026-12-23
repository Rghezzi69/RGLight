//! Photometric data model plus readers for IES LM-63 (`.ies`) and EULUMDAT (`.ldt`).
//!
//! Every reader produces the same [`Photometry`]: absolute candela values on a
//! grid of C-planes × gamma angles (Type C), or the file's native A/B grid.
//! Parsers are deliberately tolerant. Real-world files often bend the standards,
//! so recoverable problems become [`Photometry::warnings`] instead of errors.

mod eulumdat;
mod ies;

pub use eulumdat::parse_eulumdat;
pub use ies::parse_ies;

use std::path::Path;

#[derive(Debug, thiserror::Error)]
pub enum PhotometryError {
    #[error("could not read file: {0}")]
    Io(#[from] std::io::Error),
    #[error("unrecognised photometric file format")]
    UnknownFormat,
    #[error("file ended early while reading {0}")]
    Truncated(&'static str),
    #[error("invalid value for {field}: {value:?}")]
    InvalidValue { field: &'static str, value: String },
}

/// Photometric coordinate system of the measured grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PhotometricType {
    /// Vertical polar axis (most indoor/outdoor luminaires). Horizontal angles are C-planes.
    C,
    /// Horizontal polar axis along the luminaire's lateral axis (floodlights).
    B,
    /// Horizontal polar axis along the luminaire's longitudinal axis (automotive).
    A,
}

/// How the stored horizontal angles must be mirrored to cover a full turn (Type C).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Symmetry {
    /// One plane: same in every C-plane.
    Rotational,
    /// Data for C0–C90; mirrored about both C0–C180 and C90–C270.
    Quadrant,
    /// Data for C0–C180; mirrored about the C0–C180 plane.
    Bilateral0_180,
    /// Data for C90–C270; mirrored about the C90–C270 plane.
    Bilateral90_270,
    /// Full 0–360° data (or a grid that needs no folding).
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceFormat {
    Ies,
    Eulumdat,
}

#[derive(Debug, Clone)]
pub struct Photometry {
    pub format: SourceFormat,
    /// Free-text identity, e.g. manufacturer + catalogue number.
    pub manufacturer: String,
    pub luminaire: String,
    pub catalog_number: String,
    /// IES keywords / EULUMDAT header lines, kept verbatim for display.
    pub metadata: Vec<(String, String)>,
    pub photometric_type: PhotometricType,
    pub symmetry: Symmetry,
    /// Horizontal angles (C-planes for Type C), ascending, degrees.
    pub h_angles: Vec<f64>,
    /// Vertical angles (gamma for Type C, measured from nadir), ascending, degrees.
    pub v_angles: Vec<f64>,
    /// Absolute intensity in candela: `candela[h][v]`.
    pub candela: Vec<Vec<f64>>,
    /// Total rated lamp flux in lumens, or `None` for absolute photometry (e.g. LEDs).
    pub lamp_lumens: Option<f64>,
    pub input_watts: Option<f64>,
    /// Luminous opening, metres (width along C90, length along C0, height).
    pub luminous_width_m: f64,
    pub luminous_length_m: f64,
    pub luminous_height_m: f64,
    /// Non-fatal issues found while reading.
    pub warnings: Vec<String>,
}

impl Photometry {
    /// Read a file, choosing the parser from its extension and then its contents.
    pub fn from_path(path: impl AsRef<Path>) -> Result<Self, PhotometryError> {
        let path = path.as_ref();
        let bytes = std::fs::read(path)?;
        let text = decode_text(&bytes);
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase());
        match ext.as_deref() {
            Some("ies") => parse_ies(&text),
            Some("ldt") | Some("eul") => parse_eulumdat(&text),
            _ => Self::from_text(&text),
        }
    }

    /// Detect the format from content alone.
    pub fn from_text(text: &str) -> Result<Self, PhotometryError> {
        let head = text.trim_start_matches('\u{feff}').trim_start();
        let upper = head.get(..head.len().min(4096)).unwrap_or(head).to_ascii_uppercase();
        if upper.starts_with("IESNA") || upper.contains("TILT=") {
            parse_ies(text)
        } else {
            parse_eulumdat(text).map_err(|_| PhotometryError::UnknownFormat)
        }
    }

    /// Display name: catalogue number, then luminaire description, then manufacturer.
    pub fn display_name(&self) -> String {
        [&self.catalog_number, &self.luminaire, &self.manufacturer]
            .into_iter()
            .find(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| "Unnamed luminaire".to_owned())
    }

    pub fn max_candela(&self) -> f64 {
        self.candela.iter().flatten().copied().fold(0.0, f64::max)
    }

    /// Intensity (cd) toward horizontal angle `h` and vertical angle `v`, in degrees,
    /// in the file's own coordinate system. Bilinear interpolation, symmetry
    /// applied; directions outside the measured vertical range give 0.
    pub fn intensity(&self, h_deg: f64, v_deg: f64) -> f64 {
        if self.h_angles.is_empty() || self.v_angles.is_empty() {
            return 0.0;
        }
        let (vi, vt) = match bracket(&self.v_angles, v_deg) {
            Some(b) => b,
            None => return 0.0,
        };
        let h = self.fold_h(h_deg);
        let (hi, ht) = self.bracket_h(h);
        let row = |i: usize| {
            let r = &self.candela[i];
            lerp(r[vi], r[(vi + 1).min(r.len() - 1)], vt)
        };
        let h_next = if hi + 1 < self.h_angles.len() { hi + 1 } else { self.wrap_index(hi) };
        lerp(row(hi), row(h_next), ht)
    }

    /// Intensity toward a direction given in the luminaire's local frame:
    /// +X along the luminaire length (C0), +Y lateral (C90), +Z up; the
    /// photometric axis points to −Z (nadir).
    pub fn intensity_dir(&self, x: f64, y: f64, z: f64) -> f64 {
        let len = (x * x + y * y + z * z).sqrt();
        if len == 0.0 {
            return 0.0;
        }
        let (x, y, z) = (x / len, y / len, z / len);
        match self.photometric_type {
            PhotometricType::C => {
                let gamma = (-z).clamp(-1.0, 1.0).acos().to_degrees();
                let c = y.atan2(x).to_degrees();
                self.intensity(c, gamma)
            }
            // Types A and B use a horizontal polar axis: H is the rotation about
            // that axis away from nadir, V the latitude toward it.
            PhotometricType::B => {
                let h = x.atan2(-z).to_degrees();
                let v = y.clamp(-1.0, 1.0).asin().to_degrees();
                self.intensity(h, v)
            }
            PhotometricType::A => {
                let h = y.atan2(-z).to_degrees();
                let v = x.clamp(-1.0, 1.0).asin().to_degrees();
                self.intensity(h, v)
            }
        }
    }

    /// Total luminaire flux (lm) by numerical integration of the candela grid
    /// over the sphere (Type C). Useful as a sanity check and for LED files
    /// that give no lamp lumens.
    pub fn integrated_flux(&self) -> f64 {
        if self.photometric_type != PhotometricType::C {
            return f64::NAN;
        }
        let steps_c = 72;
        let steps_g = 180;
        let dc = 360.0 / steps_c as f64;
        let dg = 180.0 / steps_g as f64;
        let mut flux = 0.0;
        for gi in 0..steps_g {
            let g = (gi as f64 + 0.5) * dg;
            let band = (g - dg / 2.0).to_radians().cos() - (g + dg / 2.0).to_radians().cos();
            for ci in 0..steps_c {
                let c = (ci as f64 + 0.5) * dc;
                flux += self.intensity(c, g) * band * dc.to_radians();
            }
        }
        flux
    }

    /// Share of the luminaire flux going below the horizontal (0 to 1), or `None` when the
    /// photometry is not Type C or has no flux.
    pub fn downward_fraction(&self) -> Option<f64> {
        if self.photometric_type != PhotometricType::C {
            return None;
        }
        let (steps_c, steps_g) = (72, 180);
        let dc = 360.0 / steps_c as f64;
        let dg = 180.0 / steps_g as f64;
        let (mut down, mut all) = (0.0, 0.0);
        for gi in 0..steps_g {
            let g = (gi as f64 + 0.5) * dg;
            let band = (g - dg / 2.0).to_radians().cos() - (g + dg / 2.0).to_radians().cos();
            let ring: f64 = (0..steps_c).map(|ci| self.intensity((ci as f64 + 0.5) * dc, g)).sum::<f64>() * band * dc.to_radians();
            all += ring;
            if g < 90.0 {
                down += ring;
            }
        }
        (all > 0.0).then(|| down / all)
    }

    /// Beam angle in degrees: twice the angle from the downward axis at which the intensity,
    /// averaged around the axis, falls to half its peak (the CIE 50 % definition). `None` for
    /// photometry that is not Type C, has no light, or sends most of its light upwards.
    pub fn beam_angle(&self) -> Option<f64> {
        if self.photometric_type != PhotometricType::C {
            return None;
        }
        let ring = |g: f64| (0..72).map(|ci| self.intensity(ci as f64 * 5.0 + 2.5, g)).sum::<f64>() / 72.0;
        let profile: Vec<(f64, f64)> = (0..=1800).map(|k| k as f64 * 0.1).map(|g| (g, ring(g))).collect();
        let (g_peak, peak) = profile.iter().copied().fold((0.0, 0.0), |a, b| if b.1 > a.1 { b } else { a });
        if peak <= 0.0 || g_peak >= 90.0 {
            return None;
        }
        let half = peak / 2.0;
        let i = profile.iter().position(|&(g, v)| g > g_peak && v < half)?;
        let ((g0, v0), (g1, v1)) = (profile[i - 1], profile[i]);
        let g50 = g0 + (v0 - half) / (v0 - v1) * (g1 - g0);
        Some((2.0 * g50).min(360.0))
    }

    fn fold_h(&self, h: f64) -> f64 {
        if self.photometric_type != PhotometricType::C {
            // Types A/B: data given for 0..+90 only is symmetric about H = 0.
            return if self.h_angles[0] >= 0.0 { h.abs() } else { h };
        }
        let c = h.rem_euclid(360.0);
        match self.symmetry {
            Symmetry::Rotational => self.h_angles[0],
            Symmetry::Quadrant => {
                let c = if c > 180.0 { 360.0 - c } else { c };
                if c > 90.0 { 180.0 - c } else { c }
            }
            Symmetry::Bilateral0_180 => {
                if c > 180.0 { 360.0 - c } else { c }
            }
            Symmetry::Bilateral90_270 => {
                if (90.0..=270.0).contains(&c) {
                    c
                } else {
                    (180.0 - c).rem_euclid(360.0)
                }
            }
            Symmetry::None => c,
        }
    }

    /// Bracketing index for a horizontal angle; wraps past the last plane for full data.
    fn bracket_h(&self, h: f64) -> (usize, f64) {
        let a = &self.h_angles;
        if a.len() == 1 {
            return (0, 0.0);
        }
        let last = *a.last().unwrap();
        if self.photometric_type == PhotometricType::C
            && self.symmetry == Symmetry::None
            && h > last
        {
            // Interpolate between the last plane and the first plane + 360°.
            let span = a[0] + 360.0 - last;
            let t = if span > 0.0 { (h - last) / span } else { 0.0 };
            return (a.len() - 1, t.clamp(0.0, 1.0));
        }
        if h < a[0] && self.photometric_type == PhotometricType::C && self.symmetry == Symmetry::None {
            return self.bracket_h(h + 360.0);
        }
        bracket(a, h.clamp(a[0], last)).unwrap_or((0, 0.0))
    }

    fn wrap_index(&self, i: usize) -> usize {
        if self.photometric_type == PhotometricType::C && self.symmetry == Symmetry::None {
            0
        } else {
            i
        }
    }

    /// Basic consistency checks shared by every reader.
    fn validate(mut self) -> Result<Self, PhotometryError> {
        if self.v_angles.is_empty() || self.h_angles.is_empty() {
            return Err(PhotometryError::InvalidValue {
                field: "angle count",
                value: "0".into(),
            });
        }
        if !is_sorted(&self.v_angles) {
            self.warnings.push("vertical angles are not ascending; results may be wrong".into());
        }
        if !is_sorted(&self.h_angles) {
            self.warnings.push("horizontal angles are not ascending; results may be wrong".into());
        }
        if self.candela.iter().flatten().any(|v| *v < 0.0) {
            self.warnings.push("negative candela values were set to 0".into());
            for v in self.candela.iter_mut().flatten() {
                *v = v.max(0.0);
            }
        }
        Ok(self)
    }
}

fn is_sorted(a: &[f64]) -> bool {
    a.windows(2).all(|w| w[0] <= w[1])
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

/// Index `i` and fraction `t` such that `x` lies between `a[i]` and `a[i+1]`.
/// `None` if `x` is outside the range (with a small tolerance).
fn bracket(a: &[f64], x: f64) -> Option<(usize, f64)> {
    const EPS: f64 = 1e-9;
    let first = *a.first()?;
    let last = *a.last()?;
    if x < first - EPS || x > last + EPS {
        return None;
    }
    if a.len() == 1 {
        return Some((0, 0.0));
    }
    let x = x.clamp(first, last);
    let i = match a.partition_point(|&v| v <= x) {
        0 => 0,
        p => (p - 1).min(a.len() - 2),
    };
    let span = a[i + 1] - a[i];
    let t = if span > 0.0 { (x - a[i]) / span } else { 0.0 };
    Some((i, t.clamp(0.0, 1.0)))
}

/// Decode file bytes: UTF-8 (with or without BOM), UTF-16 with BOM, else Windows-1252/Latin-1.
pub fn decode_text(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    if bytes.len() >= 2 && (bytes[..2] == [0xFF, 0xFE] || bytes[..2] == [0xFE, 0xFF]) {
        let le = bytes[0] == 0xFF;
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| if le { u16::from_le_bytes(c) } else { u16::from_be_bytes(c) })
            .collect();
        return String::from_utf16_lossy(&units);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) => s.to_owned(),
        Err(_) => bytes.iter().map(|&b| b as char).collect(),
    }
}

/// Parse a number leniently: accepts a decimal comma, surrounding junk such as
/// a trailing unit, and Fortran-style `D` exponents.
pub(crate) fn parse_num(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(v) = t.parse::<f64>() {
        return Some(v);
    }
    let t = t.replace(',', ".").replace(['D', 'd'], "e");
    if let Ok(v) = t.parse::<f64>() {
        return Some(v);
    }
    // Longest numeric prefix, e.g. "12.5mm".
    let end = t
        .char_indices()
        .take_while(|(_, c)| c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E'))
        .map(|(i, c)| i + c.len_utf8())
        .last()?;
    t[..end].parse::<f64>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(h: Vec<f64>, v: Vec<f64>, f: impl Fn(f64, f64) -> f64, sym: Symmetry) -> Photometry {
        let candela = h.iter().map(|&hh| v.iter().map(|&vv| f(hh, vv)).collect()).collect();
        Photometry {
            format: SourceFormat::Ies,
            manufacturer: String::new(),
            luminaire: String::new(),
            catalog_number: String::new(),
            metadata: vec![],
            photometric_type: PhotometricType::C,
            symmetry: sym,
            h_angles: h,
            v_angles: v,
            candela,
            lamp_lumens: None,
            input_watts: None,
            luminous_width_m: 0.0,
            luminous_length_m: 0.0,
            luminous_height_m: 0.0,
            warnings: vec![],
        }
    }

    #[test]
    fn beam_angle_and_downward_share() {
        let gammas: Vec<f64> = (0..=180).map(f64::from).collect();
        // Cosine (Lambertian) downlight: half the peak at 60°, so a 120° beam, all light down.
        let lambert = grid(vec![0.0], gammas.clone(), |_, g| if g < 90.0 { 1000.0 * g.to_radians().cos() } else { 0.0 }, Symmetry::Rotational);
        assert!((lambert.beam_angle().unwrap() - 120.0).abs() < 0.5, "{:?}", lambert.beam_angle());
        assert!((lambert.downward_fraction().unwrap() - 1.0).abs() < 1e-9);
        // Even in every direction: half the light goes up, half down.
        let sphere = grid(vec![0.0], gammas.clone(), |_, _| 100.0, Symmetry::Rotational);
        assert!((sphere.downward_fraction().unwrap() - 0.5).abs() < 0.01);
        // An uplight has no beam angle.
        let up = grid(vec![0.0], gammas, |_, g| if g > 90.0 { 500.0 * (-g.to_radians().cos()) } else { 0.0 }, Symmetry::Rotational);
        assert_eq!(up.beam_angle(), None);
        assert!(up.downward_fraction().unwrap() < 0.01);
    }

    #[test]
    fn rotational_lookup_ignores_c() {
        let p = grid(vec![0.0], vec![0.0, 90.0], |_, g| 100.0 - g, Symmetry::Rotational);
        assert!((p.intensity(0.0, 45.0) - 55.0).abs() < 1e-9);
        assert!((p.intensity(237.0, 45.0) - 55.0).abs() < 1e-9);
        assert_eq!(p.intensity(0.0, 120.0), 0.0, "beyond measured gamma is dark");
    }

    #[test]
    fn quadrant_mirrors() {
        let p = grid(vec![0.0, 45.0, 90.0], vec![0.0, 90.0], |c, _| c, Symmetry::Quadrant);
        assert!((p.intensity(135.0, 0.0) - 45.0).abs() < 1e-9);
        assert!((p.intensity(315.0, 0.0) - 45.0).abs() < 1e-9);
        assert!((p.intensity(200.0, 0.0) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn full_data_wraps_past_last_plane() {
        let h: Vec<f64> = (0..12).map(|i| i as f64 * 30.0).collect(); // 0..330
        let p = grid(h, vec![0.0, 90.0], |c, _| if c == 0.0 { 100.0 } else { 0.0 }, Symmetry::None);
        assert!((p.intensity(345.0, 0.0) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn bilateral_90_270() {
        let h = vec![90.0, 180.0, 270.0];
        let p = grid(h, vec![0.0, 90.0], |c, _| c, Symmetry::Bilateral90_270);
        // C0 mirrors to C180, C45 to C135, C315 to C225.
        assert!((p.intensity(0.0, 0.0) - 180.0).abs() < 1e-9);
        assert!((p.intensity(45.0, 0.0) - 135.0).abs() < 1e-9);
        assert!((p.intensity(315.0, 0.0) - 225.0).abs() < 1e-9);
    }

    #[test]
    fn isotropic_flux_is_4pi_i() {
        let p = grid(vec![0.0], vec![0.0, 180.0], |_, _| 100.0, Symmetry::Rotational);
        let expect = 4.0 * std::f64::consts::PI * 100.0;
        assert!((p.integrated_flux() - expect).abs() / expect < 1e-3);
    }

    #[test]
    fn lenient_numbers() {
        assert_eq!(parse_num("1,5"), Some(1.5));
        assert_eq!(parse_num("12.5mm"), Some(12.5));
        assert_eq!(parse_num("1.0D2"), Some(100.0));
        assert_eq!(parse_num(""), None);
    }

    #[test]
    fn latin1_fallback() {
        assert_eq!(decode_text(&[0x4C, 0xFC, 0x78]), "Lüx");
    }
}
