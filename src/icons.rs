//! Vector-drawn toolbar icons (no external image assets, no web tech).

use crate::core::theme::Palette;
use egui::{
    Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Ui, pos2, vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    NewFile,
    Open,
    Save,
    Undo,
    Redo,
    Find,
    Replace,
    Sidebar,
    Wrap,
    Minimap,
    Whitespace,
    Preview,
    List,
    Palette,
    Theme,
    Settings,
    Close,
    Folder,
    File,
    Info,
    Keyboard,
    ChevronDown,
    ChevronUp,
}

/// Draw a toolbar icon centred at `center` with nominal size `size` points.
pub fn draw_icon(painter: &egui::Painter, center: Pos2, size: f32, icon: Icon, color: Color32) {
    let s = size / 18.0;
    let p = |x: f32, y: f32| -> Pos2 { center + vec2(x * s, y * s) };
    let stroke = Stroke::new((1.65 * s).max(1.0), color);
    let thin = Stroke::new((1.3 * s).max(0.9), color);
    let cr = CornerRadius::same((1.8 * s).round().clamp(1.0, 6.0) as u8);
    match icon {
        Icon::NewFile => {
            // Page with folded corner and a plus sign.
            let page = Rect::from_min_max(p(-6.0, -8.0), p(4.0, 8.0));
            painter.rect_stroke(page, cr, stroke, StrokeKind::Middle);
            painter.line_segment([p(-3.0, -3.6), p(1.2, -3.6)], thin);
            painter.line_segment([p(-3.0, -0.6), p(1.2, -0.6)], thin);
            // plus
            painter.line_segment([p(5.6, 3.4), p(5.6, 8.2)], stroke);
            painter.line_segment([p(3.2, 5.8), p(8.0, 5.8)], stroke);
        }
        Icon::Open | Icon::Folder => {
            let pts = vec![
                p(-8.2, 6.2),
                p(-8.2, -5.2),
                p(-3.6, -5.2),
                p(-1.8, -3.0),
                p(8.2, -3.0),
                p(8.2, 6.2),
            ];
            painter.add(Shape::closed_line(pts, stroke));
            painter.line_segment([p(-8.2, -2.4), p(8.2, -2.4)], thin);
        }
        Icon::Save => {
            let body = Rect::from_min_max(p(-7.5, -7.5), p(7.5, 7.5));
            painter.rect_stroke(body, cr, stroke, StrokeKind::Middle);
            // top notch
            painter.rect_stroke(
                Rect::from_min_max(p(-3.8, -7.5), p(3.0, -2.6)),
                CornerRadius::same(1),
                thin,
                StrokeKind::Middle,
            );
            painter.line_segment([p(-3.2, -2.6), p(2.6, -2.6)], thin);
            // bottom label
            painter.rect_stroke(
                Rect::from_min_max(p(-4.4, 1.4), p(4.4, 7.5)),
                CornerRadius::same(1),
                thin,
                StrokeKind::Middle,
            );
        }
        Icon::Undo | Icon::Redo => {
            let dir = if icon == Icon::Undo { 1.0 } else { -1.0 };
            // Arc from the left (arrow side) over the top to the right.
            let c = center + vec2(0.6 * dir * s, 2.2 * s);
            let r = 6.4 * s;
            let mut pts = Vec::new();
            let steps = 16;
            let start = std::f32::consts::PI * 0.92;
            let end = std::f32::consts::PI * 2.10;
            for i in 0..=steps {
                let t = i as f32 / steps as f32;
                let a = start + (end - start) * t;
                pts.push(c + vec2(a.cos() * r * dir, a.sin() * r));
            }
            let first = pts[0];
            painter.add(Shape::line(pts, stroke));
            // Arrow head at the start of the arc.
            let p1 = first + vec2(4.4 * dir * s, 0.3 * s);
            let p2 = first + vec2(0.6 * dir * s, 4.0 * s);
            painter.line_segment([first, p1], stroke);
            painter.line_segment([first, p2], stroke);
        }
        Icon::Find | Icon::Replace => {
            painter.circle_stroke(p(-1.6, -1.8), 5.2 * s, stroke);
            painter.line_segment([p(2.3, 2.2), p(7.2, 7.0)], stroke);
            if icon == Icon::Replace {
                painter.line_segment([p(-3.6, -2.6), p(-0.2, -2.6)], thin);
                painter.line_segment([p(-1.9, -4.2), p(-0.2, -2.6)], thin);
                painter.line_segment([p(-0.2, -1.0), p(-1.9, -2.6)], thin);
            }
        }
        Icon::Sidebar => {
            let outer = Rect::from_min_max(p(-8.0, -6.6), p(8.0, 6.6));
            painter.rect_stroke(outer, cr, stroke, StrokeKind::Middle);
            painter.line_segment([p(-2.8, -6.6), p(-2.8, 6.6)], thin);
            painter.line_segment([p(-5.9, -3.4), p(-4.3, -3.4)], thin);
            painter.line_segment([p(-5.9, -1.0), p(-4.3, -1.0)], thin);
            painter.line_segment([p(-5.9, 1.4), p(-4.3, 1.4)], thin);
        }
        Icon::Wrap => {
            // Three text lines with the middle one wrapping around.
            painter.line_segment([p(-7.5, -5.2), p(7.0, -5.2)], thin);
            painter.line_segment([p(-7.5, 5.0), p(2.6, 5.0)], thin);
            let mut pts = vec![p(-7.5, -0.2), p(3.2, -0.2)];
            for i in 1..=8 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 / 8.0 * std::f32::consts::PI;
                pts.push(p(3.2 + 2.6 * a.cos(), 2.2 + 2.6 * a.sin()));
            }
            pts.push(p(-0.6, 4.8));
            painter.add(Shape::line(pts, thin));
            painter.line_segment([p(-2.6, 2.8), p(-0.6, 4.8)], thin);
            painter.line_segment([p(-2.6, 6.8), p(-0.6, 4.8)], thin);
        }
        Icon::Minimap => {
            let outer = Rect::from_min_max(p(-8.0, -6.6), p(8.0, 6.6));
            painter.rect_stroke(outer, cr, stroke, StrokeKind::Middle);
            painter.rect_filled(
                Rect::from_min_max(p(2.6, -6.0), p(7.6, 6.0)),
                1.0,
                color.gamma_multiply(0.22),
            );
            for (i, w) in [2.2f32, 3.4, 1.8, 3.0, 2.2].iter().enumerate() {
                let y = -4.2 + i as f32 * 2.1;
                painter.line_segment([p(4.0, y), p(4.0 + *w, y)], thin);
            }
            painter.line_segment([p(-6.2, -4.0), p(0.8, -4.0)], thin);
            painter.line_segment([p(-6.2, -1.2), p(-1.0, -1.2)], thin);
            painter.line_segment([p(-6.2, 1.6), p(0.3, 1.6)], thin);
        }
        Icon::Whitespace => {
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                "¶",
                FontId::new(15.0 * s, FontFamily::Monospace),
                color,
            );
        }
        Icon::List => {
            // Bulleted list (all matches).
            for dy in [-4.6f32, 0.0, 4.6] {
                painter.circle_filled(p(-5.6, dy), 1.1 * s, color);
                painter.line_segment([p(-2.6, dy), p(7.4, dy)], thin);
            }
        }
        Icon::Preview => {
            // Eye: two curved lids around a pupil (Markdown preview).
            for flip in [1.0f32, -1.0] {
                let mut pts = Vec::new();
                for i in 0..=8 {
                    let t = i as f32 / 8.0;
                    let x = -7.5 + 15.0 * t;
                    let y = flip * 5.2 * (std::f32::consts::PI * t).sin();
                    pts.push(p(x, y));
                }
                painter.add(Shape::line(pts, stroke));
            }
            painter.circle_filled(center, 2.6 * s, color);
        }
        Icon::Palette => {
            // 2x2 command grid.
            for (dx, dy) in [(-1.0f32, -1.0f32), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let r = Rect::from_min_max(
                    p(dx * 3.4 - 2.6, dy * 3.4 - 2.6),
                    p(dx * 3.4 + 2.6, dy * 3.4 + 2.6),
                );
                painter.rect_stroke(r, CornerRadius::same(1), thin, StrokeKind::Middle);
            }
        }
        Icon::Theme => {
            // Half-filled circle (contrast / theme).
            painter.circle_stroke(center, 6.8 * s, stroke);
            let mut pts = Vec::new();
            for i in 0..=12 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 / 12.0 * std::f32::consts::PI;
                pts.push(p(6.8 * a.cos(), 6.8 * a.sin()));
            }
            painter.add(Shape::convex_polygon(
                pts,
                color.gamma_multiply(0.85),
                Stroke::NONE,
            ));
        }
        Icon::Settings => {
            painter.circle_stroke(center, 4.4 * s, stroke);
            painter.circle_filled(center, 1.5 * s, color);
            for i in 0..8 {
                let a = i as f32 / 8.0 * std::f32::consts::TAU + 0.2;
                painter.line_segment(
                    [
                        p(4.8 * a.cos(), 4.8 * a.sin()),
                        p(7.4 * a.cos(), 7.4 * a.sin()),
                    ],
                    stroke,
                );
            }
        }
        Icon::Close => {
            painter.line_segment([p(-4.6, -4.6), p(4.6, 4.6)], stroke);
            painter.line_segment([p(4.6, -4.6), p(-4.6, 4.6)], stroke);
        }
        Icon::File => {
            let page = Rect::from_min_max(p(-6.0, -8.0), p(6.0, 8.0));
            painter.rect_stroke(page, cr, stroke, StrokeKind::Middle);
            painter.line_segment([p(-3.2, -3.6), p(3.2, -3.6)], thin);
            painter.line_segment([p(-3.2, -0.6), p(3.2, -0.6)], thin);
            painter.line_segment([p(-3.2, 2.4), p(1.2, 2.4)], thin);
        }
        Icon::Info => {
            painter.circle_stroke(center, 7.2 * s, stroke);
            painter.circle_filled(p(0.0, -3.8), 1.05 * s, color);
            painter.line_segment([p(0.0, -0.8), p(0.0, 4.4)], stroke);
        }
        Icon::Keyboard => {
            let outer = Rect::from_min_max(p(-8.2, -5.2), p(8.2, 5.2));
            painter.rect_stroke(outer, cr, stroke, StrokeKind::Middle);
            for x in [-4.6f32, -1.6, 1.6, 4.6] {
                painter.circle_filled(p(x, -1.9), 0.8 * s, color);
            }
            painter.line_segment([p(-3.2, 2.2), p(3.2, 2.2)], thin);
        }
        Icon::ChevronDown => {
            painter.add(Shape::line(
                vec![p(-4.2, -2.0), p(0.0, 2.4), p(4.2, -2.0)],
                stroke,
            ));
        }
        Icon::ChevronUp => {
            painter.add(Shape::line(
                vec![p(-4.2, 2.0), p(0.0, -2.4), p(4.2, 2.0)],
                stroke,
            ));
        }
    }
}

/// A compact icon button that fits the toolbar / title bar.
#[allow(clippy::too_many_arguments)]
pub fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    tooltip: &str,
    enabled: bool,
    active: bool,
    palette: &Palette,
) -> Response {
    let size = vec2(30.0, 28.0);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(size, sense);
    let hovered = enabled && resp.hovered();
    let pressed = enabled && resp.is_pointer_button_down_on();
    let painter = ui.painter_at(rect);
    if active {
        painter.rect_filled(rect.shrink(1.0), 6.0, palette.accent_soft);
    } else if pressed {
        painter.rect_filled(rect.shrink(1.0), 6.0, palette.pressed);
    } else if hovered {
        painter.rect_filled(rect.shrink(1.0), 6.0, palette.hover);
    }
    let color = if !enabled {
        palette.text_faint
    } else if active {
        palette.accent
    } else if hovered {
        palette.text
    } else {
        palette.text_dim
    };
    draw_icon(&painter, rect.center(), 18.0, icon, color);
    resp.on_hover_text(tooltip)
}

/// A text button styled as primary (accent background).
pub fn primary_button(ui: &mut Ui, text: &str, palette: &Palette) -> Response {
    let button = egui::Button::new(
        egui::RichText::new(text)
            .color(palette.accent_text)
            .strong(),
    )
    .fill(palette.accent)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(7));
    ui.add(button)
}

/// A subtle secondary button.
pub fn secondary_button(ui: &mut Ui, text: &str, palette: &Palette) -> Response {
    let button = egui::Button::new(egui::RichText::new(text).color(palette.text))
        .fill(palette.panel_alt)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(CornerRadius::same(7));
    ui.add(button)
}

/// Draw a small rounded-dot badge and label, used in the status bar.
pub fn status_dot(ui: &mut Ui, color: Color32, label: &str, text_color: Color32) -> Response {
    let font = FontId::new(11.5, FontFamily::Proportional);
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), text_color);
    let w = 12.0 + galley.size().x + 2.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 18.0), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.circle_filled(pos2(rect.left() + 5.0, rect.center().y), 3.3, color);
    painter.galley(
        pos2(rect.left() + 12.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    resp
}
