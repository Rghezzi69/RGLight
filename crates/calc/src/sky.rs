//! Sky luminance distributions beyond the uniform and CIE overcast skies: the 15 CIE
//! standard general skies (CIE S 011/E:2003, ISO 15469:2004) and the Perez all-weather sky
//! (Perez, Seals and Michalsky, Solar Energy 50(3), 1993).
//!
//! Both have the form L(ζ, γ) ∝ (1 + a·exp(b / cos ζ)) · (k + c·exp(d·γ) + e·cos²γ), ζ being
//! the angle of a direction from the zenith and γ its angle from the sun. For the CIE skies
//! k = 1 − c·exp(d·π/2), so that the indicatrix is 1 + c·(exp(d·γ) − exp(d·π/2)) + e·cos²γ;
//! for the Perez sky k = 1. A distribution is scaled to a given horizontal illuminance by
//! integrating it numerically over the sky.

use glam::DVec3;
use std::f64::consts::PI;

/// Gradation (a, b) and indicatrix (c, d, e) parameters of the CIE standard general skies,
/// types 1 to 15 (CIE S 011/E:2003, Table 1).
pub const CIE_TYPES: [[f64; 5]; 15] = [
    [4.0, -0.70, 0.0, -1.0, 0.0],
    [4.0, -0.70, 2.0, -1.5, 0.15],
    [1.1, -0.8, 0.0, -1.0, 0.0],
    [1.1, -0.8, 2.0, -1.5, 0.15],
    [0.0, -1.0, 0.0, -1.0, 0.0],
    [0.0, -1.0, 2.0, -1.5, 0.15],
    [0.0, -1.0, 5.0, -2.5, 0.30],
    [0.0, -1.0, 10.0, -3.0, 0.45],
    [-1.0, -0.55, 2.0, -1.5, 0.15],
    [-1.0, -0.55, 5.0, -2.5, 0.30],
    [-1.0, -0.55, 10.0, -3.0, 0.45],
    [-1.0, -0.32, 10.0, -3.0, 0.45],
    [-1.0, -0.32, 16.0, -3.0, 0.30],
    [-1.0, -0.15, 16.0, -3.0, 0.30],
    [-1.0, -0.15, 24.0, -2.8, 0.15],
];

/// Short descriptions of the CIE standard general skies.
pub const CIE_NAMES: [&str; 15] = [
    "overcast, steep gradation, even round the sky",
    "overcast, steep gradation, slightly brighter towards the sun",
    "overcast, moderate gradation, even round the sky",
    "overcast, moderate gradation, slightly brighter towards the sun",
    "uniform luminance",
    "partly cloudy, no gradation, slightly brighter towards the sun",
    "partly cloudy, no gradation, brighter round the sun",
    "partly cloudy, no gradation, distinct glow round the sun",
    "partly cloudy, the sun hidden",
    "partly cloudy, brighter round the sun",
    "white-blue sky, distinct glow round the sun",
    "clear sky, low turbidity",
    "clear sky, polluted atmosphere",
    "cloudless turbid sky, broad glow round the sun",
    "white-blue turbid sky, broad glow round the sun",
];

/// Perez all-weather sky: for each of the eight sky clearness bins, the four numbers of each
/// of a, b, c, d, e, which is x₁ + x₂·Z + Δ·(x₃ + x₄·Z) with Z the sun's zenith angle (rad)
/// and Δ the sky brightness (Perez et al. 1993, Table 1).
const PEREZ: [[f64; 20]; 8] = [
    [1.3525, -0.2576, -0.2690, -1.4366, -0.7670, 0.0007, 1.2734, -0.1233, 2.8000, 0.6004, 1.2375, 1.000, 1.8734, 0.6297, 0.9738, 0.2809, 0.0356, -0.1246, -0.5718, 0.9938],
    [-1.2219, -0.7730, 1.4148, 1.1016, -0.2054, 0.0367, -3.9128, 0.9156, 6.9750, 0.1774, 6.4477, -0.1239, -1.5798, -0.5081, -1.7812, 0.1080, 0.2624, 0.0672, -0.2190, -0.4285],
    [-1.1000, -0.2515, 0.8952, 0.0156, 0.2782, -0.1812, -4.5000, 1.1766, 24.7219, -13.0812, -37.7000, 34.8438, -5.0000, 1.5218, 3.9229, -2.6204, -0.0156, 0.1597, 0.4199, -0.5562],
    [-0.5484, -0.6654, -0.2672, 0.7117, 0.7234, -0.6219, -5.6812, 2.6297, 33.3389, -18.3000, -62.2500, 52.0781, -3.5000, 0.0016, 1.1477, 0.1062, 0.4659, -0.3296, -0.0876, -0.0329],
    [-0.6000, -0.3566, -2.5000, 2.3250, 0.2937, 0.0496, -5.6812, 1.8415, 21.0000, -4.7656, -21.5906, 7.2492, -3.5000, -0.1554, 1.4062, 0.3988, 0.0032, 0.0766, -0.0656, -0.1294],
    [-1.0156, -0.3670, 1.0078, 1.4051, 0.2875, -0.5328, -3.8500, 3.3750, 14.0000, -0.9999, -7.1406, 7.5469, -3.4000, -0.1078, -1.0750, 1.5702, -0.0672, 0.4016, 0.3017, -0.4844],
    [-1.0000, 0.0211, 0.5025, -0.5119, -0.3000, 0.1922, 0.7023, -1.6317, 19.0000, -5.0000, 1.2438, -1.9094, -4.0000, 0.0250, 0.3844, 0.2656, 1.0468, -0.3788, -2.4517, 1.4656],
    [-1.0500, 0.0289, 0.4260, 0.3590, -0.3250, 0.1156, 0.7781, 0.0025, 31.0625, -14.5000, -46.1148, 55.3750, -7.2312, 0.4050, 13.3500, 0.6234, 1.5000, -0.6426, 1.8564, 0.5636],
];

/// Upper limits of the Perez sky clearness bins.
const PEREZ_CLEARNESS: [f64; 7] = [1.065, 1.230, 1.500, 1.950, 2.800, 4.500, 6.200];

/// Luminous efficacy (lm/W) used to turn illuminance back into irradiance for the Perez
/// sky's clearness and brightness: the same values as for weather files without illuminance.
const DIRECT_EFFICACY: f64 = 93.0;
const DIFFUSE_EFFICACY: f64 = 120.0;

/// A sky luminance distribution of the CIE / Perez form, relative (not yet scaled).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Distribution {
    pub a: f64,
    pub b: f64,
    pub c: f64,
    pub d: f64,
    pub e: f64,
    pub k: f64,
    /// Unit vector towards the sun (it may be below the horizon).
    pub sun: DVec3,
}

impl Distribution {
    /// CIE standard general sky of type 1–15.
    pub fn cie(kind: usize, sun: DVec3) -> Self {
        let [a, b, c, d, e] = CIE_TYPES[kind.clamp(1, 15) - 1];
        Self { a, b, c, d, e, k: 1.0 - c * (d * PI / 2.0).exp(), sun: sun.try_normalize().unwrap_or(DVec3::Z) }
    }

    /// Perez all-weather sky for the sun at `sun` with this direct normal and diffuse
    /// horizontal illuminance (lx). Clearness ε and brightness Δ are found from irradiance,
    /// here the illuminance divided by fixed efficacies; the sun's distance is taken as 1 AU.
    pub fn perez(sun: DVec3, direct_normal: f64, diffuse_horizontal: f64) -> Self {
        let sun = sun.try_normalize().unwrap_or(DVec3::Z);
        let z = sun.z.clamp(-1.0, 1.0).acos().min(PI / 2.0);
        let (dn, dh) = (direct_normal.max(0.0) / DIRECT_EFFICACY, diffuse_horizontal.max(0.0) / DIFFUSE_EFFICACY);
        let z3 = 1.041 * z.powi(3);
        let mut eps = if dh > 0.0 { ((dh + dn) / dh + z3) / (1.0 + z3) } else { 1.0 };
        let zd = z.to_degrees();
        let air_mass = 1.0 / (z.cos() + 0.15 * (93.885 - zd).powf(-1.253));
        let mut delta = dh * air_mass / 1367.0;
        eps = eps.clamp(1.0, 12.009);
        delta = delta.clamp(0.01, 0.6);
        if eps > 1.065 && eps < 2.8 && delta < 0.2 {
            delta = 0.2;
        }
        let bin = PEREZ_CLEARNESS.iter().position(|&x| eps < x).unwrap_or(7);
        let x = &PEREZ[bin];
        let coef = |k: usize| x[4 * k] + x[4 * k + 1] * z + delta * (x[4 * k + 2] + x[4 * k + 3] * z);
        let (a, b, e) = (coef(0), coef(1), coef(4));
        let (c, d) = if bin == 0 {
            ((delta * (x[8] + x[9] * z)).powf(x[10]).exp() - x[11], -(delta * (x[12] + x[13] * z)).exp() + x[14] + delta * x[15])
        } else {
            (coef(2), coef(3))
        };
        Self { a, b, c, d, e, k: 1.0, sun }
    }

    /// Relative luminance towards the unit direction `dir` (0 below the horizon).
    pub fn relative(&self, dir: DVec3) -> f64 {
        if dir.z < 0.0 {
            return 0.0;
        }
        // The gradation tends to 1 at the horizon when b < 0; a positive b (possible in
        // the Perez sky) would grow without limit there, so the zenith angle is held at 87°.
        let cz = if self.b < 0.0 { dir.z.max(1e-9) } else { dir.z.max(0.05) };
        let gradation = 1.0 + self.a * (self.b / cz).exp();
        let gamma = dir.dot(self.sun).clamp(-1.0, 1.0).acos();
        let indicatrix = self.k + self.c * (self.d * gamma).exp() + self.e * gamma.cos().powi(2);
        (gradation * indicatrix).max(0.0)
    }
}

/// Steps over the sky for numerical integration: altitude, azimuth.
const NA: usize = 90;
const NZ: usize = 180;

/// ∫ f(dir)·max(0, n·dir) dω over the sky (upper half of the sphere): the illuminance on a
/// plane facing `n` from a sky of luminance f, by the midpoint rule.
pub fn integrate(f: impl Fn(DVec3) -> f64, n: DVec3) -> f64 {
    let (da, dz) = (PI / 2.0 / NA as f64, 2.0 * PI / NZ as f64);
    let mut sum = 0.0;
    for i in 0..NA {
        let alt = (i as f64 + 0.5) * da;
        let (ca, sa) = (alt.cos(), alt.sin());
        for j in 0..NZ {
            let az = (j as f64 + 0.5) * dz;
            let d = DVec3::new(ca * az.cos(), ca * az.sin(), sa);
            let c = n.dot(d);
            if c > 0.0 {
                sum += f(d) * c * ca;
            }
        }
    }
    sum * da * dz
}

/// Rows of nodes on the sky every 10° of altitude from the horizon to 80°, 24 nodes round
/// each (every 15° of azimuth), and one at the zenith.
pub const NODES: usize = 9 * 24 + 1;
const ROW_DEG: f64 = 10.0;
const AZ_DEG: f64 = 15.0;

/// A sky described by its luminance at the nodes of a grid, interpolated linearly between
/// them (in altitude and azimuth; towards the zenith from the top row). Light from such a
/// sky is a sum over the nodes, so each node's share can be calculated once.
pub struct SkyBasis {
    /// Illuminance on a horizontal plane from each node at unit luminance.
    horizontal: Vec<f64>,
    /// The same on vertical planes facing every 15° of azimuth.
    vertical: Vec<Vec<f64>>,
}

impl SkyBasis {
    fn new() -> Self {
        let mut horizontal = vec![0.0; NODES];
        let mut vertical = vec![vec![0.0; NODES]; 24];
        let faces: Vec<DVec3> = (0..24).map(|j| {
            let a = (j as f64 * AZ_DEG).to_radians();
            DVec3::new(a.cos(), a.sin(), 0.0)
        }).collect();
        let (da, dz) = (PI / 2.0 / NA as f64, 2.0 * PI / NZ as f64);
        for i in 0..NA {
            let alt = (i as f64 + 0.5) * da;
            let (ca, sa) = (alt.cos(), alt.sin());
            for j in 0..NZ {
                let az = (j as f64 + 0.5) * dz;
                let d = DVec3::new(ca * az.cos(), ca * az.sin(), sa);
                let dw = ca * da * dz;
                for (k, w) in Self::node_weights(d) {
                    horizontal[k] += w * sa * dw;
                    for (v, n) in vertical.iter_mut().zip(&faces) {
                        let c = n.dot(d);
                        if c > 0.0 {
                            v[k] += w * c * dw;
                        }
                    }
                }
            }
        }
        Self { horizontal, vertical }
    }

    /// Unit vector of node `k`.
    pub fn direction(k: usize) -> DVec3 {
        if k == NODES - 1 {
            return DVec3::Z;
        }
        let (alt, az) = (((k / 24) as f64 * ROW_DEG).to_radians(), ((k % 24) as f64 * AZ_DEG).to_radians());
        DVec3::new(alt.cos() * az.cos(), alt.cos() * az.sin(), alt.sin())
    }

    fn node_weights(d: DVec3) -> [(usize, f64); 4] {
        let alt = d.z.clamp(0.0, 1.0).asin().to_degrees() / ROW_DEG;
        let az = d.y.atan2(d.x).to_degrees().rem_euclid(360.0) / AZ_DEG;
        let (r, j) = (alt.floor().min(8.0), az.floor());
        let (fa, fz) = ((alt - r).clamp(0.0, 1.0), az - j);
        let (r, j) = (r as usize, j as usize % 24);
        let j1 = (j + 1) % 24;
        let low = [(r * 24 + j, (1.0 - fa) * (1.0 - fz)), (r * 24 + j1, (1.0 - fa) * fz)];
        if r == 8 {
            // Between the top row and the zenith.
            [low[0], low[1], (NODES - 1, fa), (NODES - 1, 0.0)]
        } else {
            [low[0], low[1], ((r + 1) * 24 + j, fa * (1.0 - fz)), ((r + 1) * 24 + j1, fa * fz)]
        }
    }

    /// The nodes around direction `d` (above the horizon) and their weights.
    pub fn weights(&self, d: DVec3) -> [(usize, f64); 4] {
        Self::node_weights(d)
    }

    /// Illuminance on a horizontal plane per unit luminance of each node.
    pub fn horizontal(&self) -> &[f64] {
        &self.horizontal
    }

    /// Illuminance on a vertical plane facing the horizontal direction `n`, per unit luminance of each node.
    pub fn vertical(&self, n: DVec3) -> Vec<f64> {
        let a = n.y.atan2(n.x).to_degrees().rem_euclid(360.0) / AZ_DEG;
        let (i, f) = (a.floor() as usize % 24, a - a.floor());
        let (p, q) = (&self.vertical[i], &self.vertical[(i + 1) % 24]);
        p.iter().zip(q).map(|(x, y)| x * (1.0 - f) + y * f).collect()
    }

    /// Luminance at the nodes of a distribution scaled so that the interpolated sky gives
    /// `horizontal_illuminance` on a horizontal plane.
    pub fn luminances(&self, d: &Distribution, horizontal_illuminance: f64) -> Vec<f64> {
        let rel: Vec<f64> = (0..NODES).map(|k| d.relative(Self::direction(k))).collect();
        let h: f64 = rel.iter().zip(&self.horizontal).map(|(l, x)| l * x).sum();
        let s = if h > 0.0 { horizontal_illuminance / h } else { 0.0 };
        rel.iter().map(|l| l * s).collect()
    }
}

/// The sky grid, built once.
pub fn basis() -> &'static SkyBasis {
    static BASIS: std::sync::OnceLock<SkyBasis> = std::sync::OnceLock::new();
    BASIS.get_or_init(SkyBasis::new)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sky_grid_covers_the_whole_sky() {
        let b = basis();
        // A sky of luminance 1 at every node is uniform: π on a horizontal plane, π/2 on a vertical one.
        let h: f64 = b.horizontal().iter().sum();
        let v: f64 = b.vertical(DVec3::new(0.3, 0.95, 0.0).normalize()).iter().sum();
        assert!((h - PI).abs() < 1e-3 && (v - PI / 2.0).abs() < 2e-3, "{h} {v}");
        for d in [DVec3::Z, DVec3::new(1.0, 0.0, 0.0), DVec3::new(0.3, -0.5, 0.8).normalize(), DVec3::new(-0.7, -0.2, 0.2).normalize()] {
            let w = b.weights(d);
            assert!((w.iter().map(|x| x.1).sum::<f64>() - 1.0).abs() < 1e-12);
        }
    }

    #[test]
    fn cie_type_1_is_close_to_the_cie_overcast_sky() {
        // Type 1 approximates the traditional overcast sky (1 + 2 sin γ)/3 relative to the zenith
        // well up the sky; near the horizon it is darker (0.36 against 0.45 at 10°).
        let d = Distribution::cie(1, DVec3::new(0.0, 0.6, 0.8));
        let zenith = d.relative(DVec3::Z);
        for alt in [30.0f64, 45.0, 60.0] {
            let s = alt.to_radians().sin();
            let dir = DVec3::new((1.0 - s * s).sqrt(), 0.0, s);
            let ratio = d.relative(dir) / zenith;
            assert!((ratio - (1.0 + 2.0 * s) / 3.0).abs() < 0.03, "{alt}°: {ratio}");
        }
    }

    #[test]
    fn cie_sky_values_match_the_published_examples() {
        // L/Lz for Z = 45°, α = 180°, Zs = 30°, αs = 0° (the colour library's examples).
        let at = |z: f64, az: f64| {
            let (z, az) = (z.to_radians(), az.to_radians());
            DVec3::new(z.sin() * az.cos(), z.sin() * az.sin(), z.cos())
        };
        for (kind, expected) in [(1, 0.8325846), (12, 0.4544524)] {
            let d = Distribution::cie(kind, at(30.0, 0.0));
            let r = d.relative(at(45.0, 180.0)) / d.relative(DVec3::Z);
            assert!((r - expected).abs() < 1e-6, "type {kind}: {r}");
        }
    }

    #[test]
    fn a_uniform_sky_integrates_to_pi() {
        assert!((integrate(|_| 1.0, DVec3::Z) - PI).abs() < 1e-3);
        assert!((integrate(|_| 1.0, DVec3::X) - PI / 2.0).abs() < 1e-3);
    }

    #[test]
    fn perez_skies_are_brighter_round_a_clear_sun() {
        let sun = DVec3::new(0.0, -0.6, 0.8);
        let clear = Distribution::perez(sun, 80000.0, 12000.0);
        let near = clear.relative((sun + DVec3::new(0.05, 0.0, 0.0)).normalize());
        let away = clear.relative(DVec3::new(0.0, 0.6, 0.8));
        assert!(near > 3.0 * away, "near the sun {near}, away {away}");
        // Overcast: no direct sun, brightest at the zenith.
        let overcast = Distribution::perez(sun, 0.0, 20000.0);
        assert!(overcast.relative(DVec3::Z) > overcast.relative(DVec3::new(0.99, 0.0, 0.141)));
    }
}
