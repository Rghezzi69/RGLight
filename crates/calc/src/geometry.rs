//! 2D polygon helpers for room outlines (plan view, metres).

use glam::DVec2;

const EPS: f64 = 1e-9;

fn cross(a: DVec2, b: DVec2) -> f64 {
    a.x * b.y - a.y * b.x
}

/// Signed area: positive when the vertices run counter-clockwise.
pub fn signed_area(poly: &[DVec2]) -> f64 {
    let n = poly.len();
    (0..n).map(|k| cross(poly[k], poly[(k + 1) % n])).sum::<f64>() * 0.5
}

/// Remove repeated and collinear vertices, and make the order counter-clockwise.
pub fn normalise(poly: &[DVec2]) -> Vec<DVec2> {
    let mut p: Vec<DVec2> = Vec::with_capacity(poly.len());
    for &v in poly {
        if p.last().is_none_or(|l| l.distance(v) > 1e-9) {
            p.push(v);
        }
    }
    while p.len() > 1 && p[0].distance(p[p.len() - 1]) <= 1e-9 {
        p.pop();
    }
    let mut changed = true;
    while changed && p.len() > 3 {
        changed = false;
        for k in 0..p.len() {
            let n = p.len();
            let (a, b, c) = (p[(k + n - 1) % n], p[k], p[(k + 1) % n]);
            if cross(b - a, c - b).abs() <= 1e-12 * (b - a).length().max(1.0) * (c - b).length().max(1.0) {
                p.remove(k);
                changed = true;
                break;
            }
        }
    }
    if signed_area(&p) < 0.0 {
        p.reverse();
    }
    p
}

pub fn is_convex(poly: &[DVec2]) -> bool {
    let n = poly.len();
    (0..n).all(|k| cross(poly[(k + 1) % n] - poly[k], poly[(k + 2) % n] - poly[(k + 1) % n]) >= -EPS)
}

/// Even–odd rule; points on the boundary may go either way.
pub fn contains(poly: &[DVec2], p: DVec2) -> bool {
    let n = poly.len();
    let mut inside = false;
    for k in 0..n {
        let (a, b) = (poly[k], poly[(k + 1) % n]);
        if (a.y > p.y) != (b.y > p.y) {
            let x = a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x);
            if p.x < x {
                inside = !inside;
            }
        }
    }
    inside
}

pub fn distance_to_segment(p: DVec2, a: DVec2, b: DVec2) -> f64 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((p - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

pub fn distance_to_boundary(poly: &[DVec2], p: DVec2) -> f64 {
    let n = poly.len();
    (0..n).map(|k| distance_to_segment(p, poly[k], poly[(k + 1) % n])).fold(f64::INFINITY, f64::min)
}

/// True when the open segments a–b and c–d cross (touching ends do not count).
pub fn segments_cross(a: DVec2, b: DVec2, c: DVec2, d: DVec2) -> bool {
    let r = b - a;
    let s = d - c;
    let denom = cross(r, s);
    if denom.abs() < 1e-15 {
        return false;
    }
    let t = cross(c - a, s) / denom;
    let u = cross(c - a, r) / denom;
    t > 1e-9 && t < 1.0 - 1e-9 && u > 1e-9 && u < 1.0 - 1e-9
}

/// Check that an outline is a usable room: at least 3 corners, some area,
/// and no edges crossing each other. Returns the normalised outline.
pub fn validate_outline(poly: &[DVec2]) -> Result<Vec<DVec2>, String> {
    let p = normalise(poly);
    if p.len() < 3 {
        return Err("an outline needs at least 3 different corners".into());
    }
    if signed_area(&p).abs() < 1e-4 {
        return Err("the outline has no area".into());
    }
    let n = p.len();
    for i in 0..n {
        for j in i + 1..n {
            let adjacent = j == i + 1 || (i == 0 && j == n - 1);
            if !adjacent && segments_cross(p[i], p[(i + 1) % n], p[j], p[(j + 1) % n]) {
                return Err(format!("edges {} and {} cross each other", i + 1, j + 1));
            }
        }
    }
    Ok(p)
}

/// Keep the part of a convex polygon to the left of the directed line a→b.
pub fn clip_left(poly: &[DVec2], a: DVec2, b: DVec2) -> Vec<DVec2> {
    let side = |p: DVec2| cross(b - a, p - a);
    let n = poly.len();
    let mut out = Vec::with_capacity(n + 2);
    for k in 0..n {
        let (p, q) = (poly[k], poly[(k + 1) % n]);
        let (sp, sq) = (side(p), side(q));
        if sp >= 0.0 {
            out.push(p);
        }
        if (sp >= 0.0) != (sq >= 0.0) {
            out.push(p + (q - p) * (sp / (sp - sq)));
        }
    }
    out
}

/// Intersection of two convex counter-clockwise polygons.
pub fn clip_convex(subject: &[DVec2], clip: &[DVec2]) -> Vec<DVec2> {
    let mut out = subject.to_vec();
    let n = clip.len();
    for k in 0..n {
        if out.len() < 3 {
            return Vec::new();
        }
        out = clip_left(&out, clip[k], clip[(k + 1) % n]);
    }
    out
}

/// Split a simple counter-clockwise polygon into convex pieces: ear-clipping
/// triangulation, then merging neighbours while the result stays convex.
pub fn convex_pieces(poly: &[DVec2]) -> Vec<Vec<DVec2>> {
    let poly = normalise(poly);
    if is_convex(&poly) {
        return vec![poly];
    }
    let mut pieces: Vec<Vec<DVec2>> = triangulate(&poly).into_iter().map(|t| t.to_vec()).collect();
    'outer: loop {
        for i in 0..pieces.len() {
            for j in i + 1..pieces.len() {
                if let Some(m) = merge(&pieces[i], &pieces[j])
                    && is_convex(&m)
                {
                    pieces[i] = m;
                    pieces.remove(j);
                    continue 'outer;
                }
            }
        }
        break;
    }
    pieces
}

fn triangulate(poly: &[DVec2]) -> Vec<[DVec2; 3]> {
    let mut idx: Vec<usize> = (0..poly.len()).collect();
    let mut tris = Vec::new();
    while idx.len() > 3 {
        let m = idx.len();
        let ear = (0..m).find(|&k| {
            let (ia, ib, ic) = (idx[(k + m - 1) % m], idx[k], idx[(k + 1) % m]);
            let (a, b, c) = (poly[ia], poly[ib], poly[ic]);
            cross(b - a, c - b) > 1e-12
                && !idx.iter().any(|&j| {
                    j != ia && j != ib && j != ic && {
                        let p = poly[j];
                        cross(b - a, p - a) >= -EPS && cross(c - b, p - b) >= -EPS && cross(a - c, p - c) >= -EPS
                    }
                })
        });
        let Some(k) = ear else { break };
        tris.push([poly[idx[(k + m - 1) % m]], poly[idx[k]], poly[idx[(k + 1) % m]]]);
        idx.remove(k);
    }
    if idx.len() == 3 {
        tris.push([poly[idx[0]], poly[idx[1]], poly[idx[2]]]);
    }
    tris
}

/// Join two polygons that share an edge (in opposite directions).
fn merge(p: &[DVec2], q: &[DVec2]) -> Option<Vec<DVec2>> {
    let (np, nq) = (p.len(), q.len());
    for i in 0..np {
        let (a, b) = (p[i], p[(i + 1) % np]);
        for j in 0..nq {
            if q[j] == b && q[(j + 1) % nq] == a {
                // p from b round to a, then q's vertices strictly between a and b.
                let mut out: Vec<DVec2> = (0..np).map(|k| p[(i + 1 + k) % np]).collect();
                out.extend((2..nq).map(|k| q[(j + k) % nq]));
                return Some(normalise(&out));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l_shape() -> Vec<DVec2> {
        [(0.0, 0.0), (8.0, 0.0), (8.0, 3.0), (4.0, 3.0), (4.0, 6.0), (0.0, 6.0)]
            .map(|(x, y)| DVec2::new(x, y))
            .to_vec()
    }

    #[test]
    fn l_shape_splits_into_convex_pieces_with_the_same_area() {
        let p = l_shape();
        let pieces = convex_pieces(&p);
        assert!(pieces.len() == 2, "{pieces:?}");
        assert!(pieces.iter().all(|q| is_convex(q)));
        let total: f64 = pieces.iter().map(|q| signed_area(q)).sum();
        assert!((total - 36.0).abs() < 1e-9);
    }

    #[test]
    fn containment_and_validation() {
        let p = l_shape();
        assert!(contains(&p, DVec2::new(1.0, 5.0)));
        assert!(!contains(&p, DVec2::new(6.0, 5.0)));
        assert!(validate_outline(&p).is_ok());
        let bow_tie = [(0.0, 0.0), (2.0, 2.0), (2.0, 0.0), (0.0, 2.0)].map(|(x, y)| DVec2::new(x, y));
        assert!(validate_outline(&bow_tie).is_err());
        // Clockwise input is accepted and turned round.
        let mut cw = p.clone();
        cw.reverse();
        assert!(signed_area(&validate_outline(&cw).unwrap()) > 0.0);
    }
}
