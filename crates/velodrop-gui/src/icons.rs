//! Pure-vector icon drawing helpers for `velodrop-gui` using `egui::Painter`.
//!
//! Windows Korean fonts (`malgun.ttf`) lack glyphs for most Unicode emojis and
//! symbols (`🔒`, `💬`, `📁`, `⚙`, `➤`, `⬇`), which otherwise render as ugly
//! missing-glyph tofu boxes. Drawing icons directly with anti-aliased vector
//! primitives guarantees crisp, consistent visuals on Windows, Linux, and macOS.

use eframe::egui::{self, Color32, Pos2, Rect, Rounding, Sense, Stroke, Vec2};

pub fn lock(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let s = size;
    let body = Rect::from_min_max(
        Pos2::new(rect.left() + s * 0.18, rect.top() + s * 0.44),
        Pos2::new(rect.right() - s * 0.18, rect.bottom() - s * 0.08),
    );
    p.rect_filled(body, Rounding::same(s * 0.14), color);
    // Shackle (inverted U)
    let shackle_w = s * 0.36;
    let cx = rect.center().x;
    let top_y = rect.top() + s * 0.14;
    let bot_y = body.top() + s * 0.04;
    let stroke = Stroke::new((s * 0.12).max(1.4), color);
    let r = shackle_w * 0.5;
    let arc_cy = top_y + r;
    let mut pts = Vec::with_capacity(11);
    pts.push(Pos2::new(cx - r, bot_y));
    for i in 0..=8 {
        let angle = std::f32::consts::PI + (i as f32 / 8.0) * std::f32::consts::PI;
        pts.push(Pos2::new(cx + r * angle.cos(), arc_cy + r * angle.sin()));
    }
    pts.push(Pos2::new(cx + r, bot_y));
    p.add(egui::Shape::line(pts, stroke));
}

pub fn arrow_circle(ui: &mut egui::Ui, size: f32, down: bool, fg: Color32, bg: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let r = size * 0.5;
    p.circle_filled(c, r, bg);

    let stroke = Stroke::new((size * 0.09).max(1.6), fg);
    let y0 = c.y - size * 0.21;
    let y1 = c.y + size * 0.21;
    p.line_segment([Pos2::new(c.x, y0), Pos2::new(c.x, y1)], stroke);
    let head = size * 0.15;
    if down {
        p.line_segment([Pos2::new(c.x - head, y1 - head), Pos2::new(c.x, y1)], stroke);
        p.line_segment([Pos2::new(c.x + head, y1 - head), Pos2::new(c.x, y1)], stroke);
    } else {
        p.line_segment([Pos2::new(c.x - head, y0 + head), Pos2::new(c.x, y0)], stroke);
        p.line_segment([Pos2::new(c.x + head, y0 + head), Pos2::new(c.x, y0)], stroke);
    }
}

pub fn folder(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let s = size;
    // Top tab
    let tab = Rect::from_min_max(
        Pos2::new(rect.left() + s * 0.10, rect.top() + s * 0.18),
        Pos2::new(rect.left() + s * 0.48, rect.top() + s * 0.42),
    );
    p.rect_filled(tab, Rounding::same(s * 0.10), color);
    // Main folder body
    let body = Rect::from_min_max(
        Pos2::new(rect.left() + s * 0.10, rect.top() + s * 0.30),
        Pos2::new(rect.right() - s * 0.10, rect.bottom() - s * 0.14),
    );
    p.rect_filled(body, Rounding::same(s * 0.12), color);
}

pub fn file(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let s = size;
    let body = Rect::from_min_max(
        Pos2::new(rect.left() + s * 0.20, rect.top() + s * 0.10),
        Pos2::new(rect.right() - s * 0.20, rect.bottom() - s * 0.10),
    );
    let stroke = Stroke::new((s * 0.10).max(1.4), color);
    p.rect_stroke(body, Rounding::same(s * 0.10), stroke);
    // Horizontal lines inside page
    let l1 = body.top() + body.height() * 0.38;
    let l2 = body.top() + body.height() * 0.62;
    let pad = body.width() * 0.22;
    p.line_segment(
        [Pos2::new(body.left() + pad, l1), Pos2::new(body.right() - pad, l1)],
        stroke,
    );
    p.line_segment(
        [Pos2::new(body.left() + pad, l2), Pos2::new(body.right() - pad * 1.4, l2)],
        stroke,
    );
}

pub fn chat(ui: &mut egui::Ui, size: f32, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let s = size;
    let bubble = Rect::from_min_max(
        Pos2::new(rect.left() + s * 0.10, rect.top() + s * 0.14),
        Pos2::new(rect.right() - s * 0.10, rect.bottom() - s * 0.26),
    );
    let stroke = Stroke::new((s * 0.10).max(1.5), color);
    p.rect_stroke(bubble, Rounding::same(s * 0.18), stroke);
    // Tail triangle
    p.add(egui::Shape::convex_polygon(
        vec![
            Pos2::new(bubble.left() + s * 0.16, bubble.bottom() - 1.0),
            Pos2::new(bubble.left() + s * 0.10, rect.bottom() - s * 0.08),
            Pos2::new(bubble.left() + s * 0.34, bubble.bottom() - 1.0),
        ],
        color,
        Stroke::NONE,
    ));
}

pub fn device_badge(ui: &mut egui::Ui, size: f32, fg: Color32, bg: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(size * 0.26), bg);
    let s = size;
    let stroke = Stroke::new((s * 0.065).max(1.6), fg);
    // Laptop screen
    let screen = Rect::from_min_max(
        Pos2::new(rect.left() + s * 0.23, rect.top() + s * 0.24),
        Pos2::new(rect.right() - s * 0.23, rect.top() + s * 0.64),
    );
    p.rect_stroke(screen, Rounding::same(s * 0.07), stroke);
    // Laptop base line
    let base_y = rect.top() + s * 0.72;
    p.line_segment(
        [
            Pos2::new(rect.left() + s * 0.16, base_y),
            Pos2::new(rect.right() - s * 0.16, base_y),
        ],
        Stroke::new((s * 0.075).max(1.8), fg),
    );
}

pub fn check_circle(ui: &mut egui::Ui, size: f32, bg: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(c, size * 0.5, bg);
    let stroke = Stroke::new((size * 0.11).max(1.6), Color32::WHITE);
    p.line_segment(
        [
            Pos2::new(c.x - size * 0.22, c.y + size * 0.02),
            Pos2::new(c.x - size * 0.04, c.y + size * 0.19),
        ],
        stroke,
    );
    p.line_segment(
        [
            Pos2::new(c.x - size * 0.04, c.y + size * 0.19),
            Pos2::new(c.x + size * 0.24, c.y - size * 0.16),
        ],
        stroke,
    );
}

pub fn drop_tray(ui: &mut egui::Ui, size: f32, fg: Color32, bg: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(c, size * 0.5, bg);
    let stroke = Stroke::new((size * 0.065).max(2.0), fg);
    // Down arrow into tray
    let top = c.y - size * 0.22;
    let tip = c.y + size * 0.08;
    p.line_segment([Pos2::new(c.x, top), Pos2::new(c.x, tip)], stroke);
    let head = size * 0.13;
    p.line_segment([Pos2::new(c.x - head, tip - head), Pos2::new(c.x, tip)], stroke);
    p.line_segment([Pos2::new(c.x + head, tip - head), Pos2::new(c.x, tip)], stroke);
    // Tray bracket
    let tray_l = c.x - size * 0.24;
    let tray_r = c.x + size * 0.24;
    let tray_t = c.y + size * 0.12;
    let tray_b = c.y + size * 0.24;
    p.add(egui::Shape::line(
        vec![
            Pos2::new(tray_l, tray_t),
            Pos2::new(tray_l, tray_b),
            Pos2::new(tray_r, tray_b),
            Pos2::new(tray_r, tray_t),
        ],
        stroke,
    ));
}

pub fn status_pill(ui: &mut egui::Ui, running: bool) {
    let (bg, border, dot, text_col, label) = if running {
        (
            Color32::from_rgb(236, 253, 245),
            Color32::from_rgb(167, 243, 208),
            Color32::from_rgb(22, 163, 74),
            Color32::from_rgb(21, 128, 61),
            "연결됨",
        )
    } else {
        (
            Color32::from_rgb(255, 251, 235),
            Color32::from_rgb(253, 230, 138),
            Color32::from_rgb(217, 119, 6),
            Color32::from_rgb(180, 83, 9),
            "중지됨",
        )
    };
    egui::Frame::none()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .rounding(Rounding::same(99.0))
        .inner_margin(egui::Margin::symmetric(10.0, 4.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (r, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                ui.painter().circle_filled(r.center(), 4.0, dot);
                ui.label(egui::RichText::new(label).size(12.0).strong().color(text_col));
            });
        });
}

pub fn e2e_pill(ui: &mut egui::Ui) {
    egui::Frame::none()
        .fill(Color32::from_rgb(238, 242, 255))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(199, 210, 254)))
        .rounding(Rounding::same(99.0))
        .inner_margin(egui::Margin::symmetric(7.0, 2.0))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                lock(ui, 11.0, Color32::from_rgb(79, 70, 229));
                ui.label(
                    egui::RichText::new("E2E 암호화")
                        .size(10.5)
                        .strong()
                        .color(Color32::from_rgb(67, 56, 202)),
                );
            });
        });
}
