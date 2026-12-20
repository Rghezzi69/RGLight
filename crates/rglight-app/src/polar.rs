//! Polar intensity diagram: C0–C180 (solid) and C90–C270 (dashed), nadir at the bottom.

use eframe::egui::{self, Align2, Color32, FontId, Pos2, Sense, Shape, Stroke, Vec2};
use photometry::Photometry;

pub fn polar_plot(ui: &mut egui::Ui, p: &Photometry) {
    let side = ui.available_width().min(300.0);
    let (resp, painter) = ui.allocate_painter(Vec2::new(side, side), Sense::hover());
    let rect = resp.rect;
    let c = rect.center();
    let radius = side * 0.44;
    let grid = ui.visuals().weak_text_color().gamma_multiply(0.5);
    let text = ui.visuals().text_color();

    let max = nice_ceiling(p.max_candela());
    for k in 1..=4 {
        let r = radius * k as f32 / 4.0;
        painter.circle_stroke(c, r, Stroke::new(0.5, grid));
        painter.text(c + Vec2::new(2.0, -r), Align2::LEFT_BOTTOM, format!("{:.0}", max * k as f64 / 4.0), FontId::proportional(9.0), grid);
    }
    for deg in (0..180).step_by(30) {
        let a = (deg as f32).to_radians();
        let d = Vec2::new(a.sin(), a.cos()) * radius;
        painter.line_segment([c - d, c + d], Stroke::new(0.5, grid));
    }

    // gamma 0 = down. Right half shows C0 (or C90), left half C180 (or C270).
    let curve = |c_right: f64, c_left: f64| -> Vec<Pos2> {
        let mut pts = Vec::with_capacity(362);
        for g in (0..=180).rev() {
            pts.push(point(c, radius, p.intensity(c_left, g as f64) / max, -(g as f64)));
        }
        for g in 0..=180 {
            pts.push(point(c, radius, p.intensity(c_right, g as f64) / max, g as f64));
        }
        pts
    };
    let red = Color32::from_rgb(220, 60, 60);
    let blue = Color32::from_rgb(70, 120, 230);
    painter.add(Shape::line(curve(0.0, 180.0), Stroke::new(2.0, red)));
    painter.extend(Shape::dashed_line(&curve(90.0, 270.0), Stroke::new(2.0, blue), 6.0, 4.0));

    painter.text(rect.left_top(), Align2::LEFT_TOP, "cd", FontId::proportional(11.0), text);
    painter.text(rect.right_top(), Align2::RIGHT_TOP, "— C0/C180", FontId::proportional(11.0), red);
    painter.text(rect.right_top() + Vec2::new(0.0, 14.0), Align2::RIGHT_TOP, "- - C90/C270", FontId::proportional(11.0), blue);
}

/// Signed gamma: positive draws to the right of nadir, negative to the left.
fn point(c: Pos2, radius: f32, frac: f64, signed_gamma: f64) -> Pos2 {
    let a = signed_gamma.to_radians();
    let r = radius * frac.clamp(0.0, 1.2) as f32;
    c + Vec2::new(a.sin() as f32 * r, a.cos() as f32 * r)
}

fn nice_ceiling(v: f64) -> f64 {
    if v <= 0.0 {
        return 1.0;
    }
    let mag = 10f64.powf(v.log10().floor());
    let f = v / mag;
    let nice = [1.0, 2.0, 2.5, 5.0, 10.0].into_iter().find(|n| *n >= f).unwrap_or(10.0);
    nice * mag
}
