//! Colour palettes and egui styling for the editor UI.

use egui::{Color32, CornerRadius, FontFamily, FontId, Shadow, Stroke, TextStyle, Theme, Visuals};

/// All colours used by the editor chrome and the text canvas.
#[derive(Clone, Debug)]
pub struct Palette {
    pub name: &'static str,
    /// Name of the syntect theme used for syntax highlighting.
    pub syntect_theme: &'static str,
    pub dark: bool,

    // ---- chrome ----
    pub window_bg: Color32,
    pub panel_bg: Color32,
    pub panel_alt: Color32,
    pub toolbar_bg: Color32,
    pub border: Color32,
    pub border_strong: Color32,
    pub hover: Color32,
    pub pressed: Color32,
    pub input_bg: Color32,

    pub text: Color32,
    pub text_dim: Color32,
    pub text_faint: Color32,

    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_text: Color32,
    pub danger: Color32,
    pub warning: Color32,
    pub success: Color32,

    // ---- tabs ----
    pub tab_active_bg: Color32,
    pub tab_inactive_bg: Color32,

    // ---- editor canvas ----
    pub editor_bg: Color32,
    pub gutter_bg: Color32,
    pub gutter_fg: Color32,
    pub gutter_fg_active: Color32,
    pub gutter_border: Color32,
    pub current_line: Color32,
    pub selection: Color32,
    pub selection_inactive: Color32,
    pub cursor: Color32,
    pub whitespace: Color32,
    pub indent_guide: Color32,
    pub bracket_match: Color32,
    pub find_match: Color32,
    pub find_current: Color32,

    // ---- minimap ----
    pub minimap_bg: Color32,
    pub minimap_line: Color32,
    pub minimap_viewport: Color32,

    // ---- scrollbar ----
    pub scrollbar: Color32,
    pub scrollbar_hover: Color32,
}

const fn rgb(hex: u32) -> Color32 {
    Color32::from_rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

impl Palette {
    pub const ALL: [Palette; 5] = [
        Palette::midnight(),
        Palette::eighties(),
        Palette::solarized_dark(),
        Palette::daylight(),
        Palette::solarized_light(),
    ];

    pub fn by_name(name: &str) -> Palette {
        Palette::ALL
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
            .cloned()
            .unwrap_or_else(Palette::midnight)
    }

    pub fn names() -> Vec<&'static str> {
        Palette::ALL.iter().map(|p| p.name).collect()
    }

    /// Midnight — deep blue-black canvas with a vivid azure accent.
    pub const fn midnight() -> Palette {
        Palette {
            name: "Midnight",
            syntect_theme: "base16-ocean.dark",
            dark: true,
            window_bg: rgb(0x0d0f14),
            panel_bg: rgb(0x12151c),
            panel_alt: rgb(0x181c25),
            toolbar_bg: rgb(0x12151c),
            border: rgb(0x232936),
            border_strong: rgb(0x323b4d),
            hover: rgb(0x1f2532),
            pressed: rgb(0x2a3242),
            input_bg: rgb(0x0e1117),
            text: rgb(0xdce3ee),
            text_dim: rgb(0x8d97a8),
            text_faint: rgb(0x5b6577),
            accent: rgb(0x4d9fff),
            accent_soft: Color32::from_rgba_premultiplied(0x16, 0x2e, 0x4c, 0x66),
            accent_text: rgb(0xffffff),
            danger: rgb(0xf06a6a),
            warning: rgb(0xe8b04a),
            success: rgb(0x4fc48a),
            tab_active_bg: rgb(0x1b202a),
            tab_inactive_bg: rgb(0x0f1218),
            editor_bg: rgb(0x1b202a),
            gutter_bg: rgb(0x181c25),
            gutter_fg: rgb(0x505b6e),
            gutter_fg_active: rgb(0xaeb9cc),
            gutter_border: rgb(0x252c39),
            current_line: Color32::from_rgba_premultiplied(0x34, 0x3c, 0x4e, 0x40),
            selection: Color32::from_rgba_premultiplied(0x1e, 0x40, 0x6b, 0x99),
            selection_inactive: Color32::from_rgba_premultiplied(0x20, 0x2a, 0x38, 0x66),
            cursor: rgb(0x8fc2ff),
            whitespace: rgb(0x3d4759),
            indent_guide: rgb(0x2a3242),
            bracket_match: Color32::from_rgba_premultiplied(0x35, 0x45, 0x30, 0x80),
            find_match: Color32::from_rgba_premultiplied(0x4a, 0x3c, 0x10, 0x90),
            find_current: Color32::from_rgba_premultiplied(0x7a, 0x62, 0x1a, 0xb0),
            minimap_bg: rgb(0x171b23),
            minimap_line: rgb(0x39445a),
            minimap_viewport: Color32::from_rgba_premultiplied(0x0f, 0x20, 0x33, 0x33),
            scrollbar: Color32::from_rgba_premultiplied(0x42, 0x4b, 0x5c, 0xb8),
            scrollbar_hover: Color32::from_rgba_premultiplied(0x7f, 0x8c, 0xa1, 0xdd),
        }
    }

    /// Eighties — warm charcoal with an amber accent.
    pub const fn eighties() -> Palette {
        Palette {
            name: "Eighties",
            syntect_theme: "base16-eighties.dark",
            dark: true,
            window_bg: rgb(0x121315),
            panel_bg: rgb(0x191b1f),
            panel_alt: rgb(0x202328),
            toolbar_bg: rgb(0x191b1f),
            border: rgb(0x2c2f36),
            border_strong: rgb(0x3d424c),
            hover: rgb(0x272b31),
            pressed: rgb(0x323740),
            input_bg: rgb(0x131518),
            text: rgb(0xe4e6ea),
            text_dim: rgb(0x9a9fa9),
            text_faint: rgb(0x686e79),
            accent: rgb(0xff9f5a),
            accent_soft: Color32::from_rgba_premultiplied(0x4d, 0x30, 0x1a, 0x66),
            accent_text: rgb(0x1a1208),
            danger: rgb(0xf2777a),
            warning: rgb(0xffcc66),
            success: rgb(0x99cc99),
            tab_active_bg: rgb(0x24272c),
            tab_inactive_bg: rgb(0x15171a),
            editor_bg: rgb(0x24272c),
            gutter_bg: rgb(0x1f2226),
            gutter_fg: rgb(0x5b606b),
            gutter_fg_active: rgb(0xb9bec8),
            gutter_border: rgb(0x2e3238),
            current_line: Color32::from_rgba_premultiplied(0x36, 0x3a, 0x42, 0x50),
            selection: Color32::from_rgba_premultiplied(0x52, 0x38, 0x24, 0xaa),
            selection_inactive: Color32::from_rgba_premultiplied(0x32, 0x30, 0x2e, 0x77),
            cursor: rgb(0xffb980),
            whitespace: rgb(0x4a4f59),
            indent_guide: rgb(0x32363d),
            bracket_match: Color32::from_rgba_premultiplied(0x38, 0x4a, 0x30, 0x80),
            find_match: Color32::from_rgba_premultiplied(0x4f, 0x3f, 0x14, 0x99),
            find_current: Color32::from_rgba_premultiplied(0x80, 0x5e, 0x20, 0xbb),
            minimap_bg: rgb(0x1f2226),
            minimap_line: rgb(0x454b56),
            minimap_viewport: Color32::from_rgba_premultiplied(0x33, 0x20, 0x12, 0x33),
            scrollbar: Color32::from_rgba_premultiplied(0x5a, 0x58, 0x52, 0xb8),
            scrollbar_hover: Color32::from_rgba_premultiplied(0x99, 0x95, 0x8c, 0xdd),
        }
    }

    /// Solarized Dark — the classic teal palette.
    pub const fn solarized_dark() -> Palette {
        Palette {
            name: "Solarized Dark",
            syntect_theme: "Solarized (dark)",
            dark: true,
            window_bg: rgb(0x001f27),
            panel_bg: rgb(0x00252f),
            panel_alt: rgb(0x002b36),
            toolbar_bg: rgb(0x00252f),
            border: rgb(0x0b3a46),
            border_strong: rgb(0x15505f),
            hover: rgb(0x063845),
            pressed: rgb(0x0b4251),
            input_bg: rgb(0x001b23),
            text: rgb(0xcfd8d8),
            text_dim: rgb(0x8a9a9c),
            text_faint: rgb(0x5c7074),
            accent: rgb(0x2aa198),
            accent_soft: Color32::from_rgba_premultiplied(0x0e, 0x3b, 0x3a, 0x66),
            accent_text: rgb(0x001419),
            danger: rgb(0xdc322f),
            warning: rgb(0xb58900),
            success: rgb(0x859900),
            tab_active_bg: rgb(0x002b36),
            tab_inactive_bg: rgb(0x001f27),
            editor_bg: rgb(0x002b36),
            gutter_bg: rgb(0x00252f),
            gutter_fg: rgb(0x4c6469),
            gutter_fg_active: rgb(0x93a1a1),
            gutter_border: rgb(0x0b3a46),
            current_line: Color32::from_rgba_premultiplied(0x07, 0x3b, 0x42, 0x55),
            selection: Color32::from_rgba_premultiplied(0x0e, 0x4b, 0x58, 0xbb),
            selection_inactive: Color32::from_rgba_premultiplied(0x0a, 0x3a, 0x44, 0x77),
            cursor: rgb(0x93d6cf),
            whitespace: rgb(0x2a4e56),
            indent_guide: rgb(0x0d3d47),
            bracket_match: Color32::from_rgba_premultiplied(0x2d, 0x4f, 0x18, 0x88),
            find_match: Color32::from_rgba_premultiplied(0x52, 0x43, 0x10, 0x99),
            find_current: Color32::from_rgba_premultiplied(0x92, 0x76, 0x14, 0xbb),
            minimap_bg: rgb(0x002630),
            minimap_line: rgb(0x2f5b66),
            minimap_viewport: Color32::from_rgba_premultiplied(0x09, 0x23, 0x21, 0x38),
            scrollbar: Color32::from_rgba_premultiplied(0x45, 0x64, 0x69, 0xb8),
            scrollbar_hover: Color32::from_rgba_premultiplied(0x81, 0xa1, 0xa6, 0xdd),
        }
    }

    /// Daylight — crisp light theme inspired by GitHub.
    pub const fn daylight() -> Palette {
        Palette {
            name: "Daylight",
            syntect_theme: "InspiredGitHub",
            dark: false,
            window_bg: rgb(0xeef0f3),
            panel_bg: rgb(0xf4f5f7),
            panel_alt: rgb(0xe9ecf0),
            toolbar_bg: rgb(0xf4f5f7),
            border: rgb(0xd7dce3),
            border_strong: rgb(0xbcc5d1),
            hover: rgb(0xe4e8ee),
            pressed: rgb(0xd5dbe4),
            input_bg: rgb(0xffffff),
            text: rgb(0x1f2328),
            text_dim: rgb(0x5d6673),
            text_faint: rgb(0x8b94a1),
            accent: rgb(0x2563eb),
            accent_soft: Color32::from_rgba_premultiplied(0xd6, 0xe4, 0xff, 0xb0),
            accent_text: rgb(0xffffff),
            danger: rgb(0xd1242f),
            warning: rgb(0xb26b00),
            success: rgb(0x1a7f37),
            tab_active_bg: rgb(0xffffff),
            tab_inactive_bg: rgb(0xe7eaef),
            editor_bg: rgb(0xffffff),
            gutter_bg: rgb(0xf8f9fb),
            gutter_fg: rgb(0xa0a8b5),
            gutter_fg_active: rgb(0x3d4757),
            gutter_border: rgb(0xe4e8ee),
            current_line: Color32::from_rgba_premultiplied(0, 0, 0, 0x0c),
            selection: Color32::from_rgba_premultiplied(0xb4, 0xd1, 0xff, 0xbb),
            selection_inactive: Color32::from_rgba_premultiplied(0xd3, 0xdc, 0xea, 0xaa),
            cursor: rgb(0x1f5fd6),
            whitespace: rgb(0xc0c7d1),
            indent_guide: rgb(0xe6e9ee),
            bracket_match: Color32::from_rgba_premultiplied(0xbf, 0xe3, 0xc4, 0xbb),
            find_match: Color32::from_rgba_premultiplied(0xff, 0xe2, 0x8a, 0xcc),
            find_current: Color32::from_rgba_premultiplied(0xff, 0xbf, 0x3c, 0xdd),
            minimap_bg: rgb(0xfbfbfc),
            minimap_line: rgb(0xc3cad5),
            minimap_viewport: Color32::from_rgba_premultiplied(0x05, 0x0e, 0x21, 0x24),
            scrollbar: Color32::from_rgba_premultiplied(0x53, 0x59, 0x61, 0x99),
            scrollbar_hover: Color32::from_rgba_premultiplied(0x4a, 0x52, 0x5c, 0xcc),
        }
    }

    /// Solarized Light — warm paper with teal accents.
    pub const fn solarized_light() -> Palette {
        Palette {
            name: "Solarized Light",
            syntect_theme: "Solarized (light)",
            dark: false,
            window_bg: rgb(0xeee8d5),
            panel_bg: rgb(0xf4eedc),
            panel_alt: rgb(0xe9e2cd),
            toolbar_bg: rgb(0xf4eedc),
            border: rgb(0xd8cfb5),
            border_strong: rgb(0xbfb497),
            hover: rgb(0xe6dfc9),
            pressed: rgb(0xd9d1b8),
            input_bg: rgb(0xfdf6e3),
            text: rgb(0x3a4a50),
            text_dim: rgb(0x6a7a7e),
            text_faint: rgb(0x96a0a0),
            accent: rgb(0x1e8e86),
            accent_soft: Color32::from_rgba_premultiplied(0xc8, 0xe6, 0xdf, 0xbb),
            accent_text: rgb(0xffffff),
            danger: rgb(0xc42b28),
            warning: rgb(0xa57700),
            success: rgb(0x6c7d00),
            tab_active_bg: rgb(0xfdf6e3),
            tab_inactive_bg: rgb(0xe9e2cd),
            editor_bg: rgb(0xfdf6e3),
            gutter_bg: rgb(0xf6efdb),
            gutter_fg: rgb(0xb0a88f),
            gutter_fg_active: rgb(0x586e75),
            gutter_border: rgb(0xe2dac3),
            current_line: Color32::from_rgba_premultiplied(0x40, 0x30, 0x10, 0x0d),
            selection: Color32::from_rgba_premultiplied(0xb6, 0xd4, 0xcf, 0xbb),
            selection_inactive: Color32::from_rgba_premultiplied(0xd6, 0xcf, 0xb9, 0xaa),
            cursor: rgb(0x1e8e86),
            whitespace: rgb(0xd2c9b0),
            indent_guide: rgb(0xe8e0c9),
            bracket_match: Color32::from_rgba_premultiplied(0xc9, 0xdf, 0xc2, 0xbb),
            find_match: Color32::from_rgba_premultiplied(0xff, 0xe0, 0x88, 0xcc),
            find_current: Color32::from_rgba_premultiplied(0xff, 0xb8, 0x30, 0xdd),
            minimap_bg: rgb(0xf8f1de),
            minimap_line: rgb(0xc9c0a8),
            minimap_viewport: Color32::from_rgba_premultiplied(0x05, 0x17, 0x15, 0x29),
            scrollbar: Color32::from_rgba_premultiplied(0x58, 0x56, 0x4c, 0x99),
            scrollbar_hover: Color32::from_rgba_premultiplied(0x59, 0x55, 0x48, 0xcc),
        }
    }

    pub fn ui_font(&self) -> FontId {
        FontId::new(13.5, FontFamily::Proportional)
    }

    pub fn mono_font(&self, size: f32) -> FontId {
        FontId::new(size, FontFamily::Monospace)
    }

    /// Build the egui [`Visuals`] for this palette.
    pub fn to_visuals(&self) -> Visuals {
        let mut v = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };
        v.dark_mode = self.dark;
        v.panel_fill = self.panel_bg;
        v.window_fill = self.panel_alt;
        v.window_stroke = Stroke::new(1.0, self.border_strong);
        v.window_corner_radius = CornerRadius::same(10);
        v.menu_corner_radius = CornerRadius::same(10);
        v.window_shadow = Shadow {
            offset: [0, 8],
            blur: 28,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 110 } else { 36 }),
        };
        v.popup_shadow = Shadow {
            offset: [0, 6],
            blur: 20,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 100 } else { 30 }),
        };
        v.extreme_bg_color = self.input_bg;
        v.text_edit_bg_color = Some(self.input_bg);
        v.faint_bg_color = self.panel_alt;
        v.code_bg_color = self.panel_alt;
        v.override_text_color = Some(self.text);
        v.hyperlink_color = self.accent;
        v.warn_fg_color = self.warning;
        v.error_fg_color = self.danger;
        v.selection.bg_fill = self.accent.gamma_multiply(0.38);
        v.selection.stroke = Stroke::new(1.0, self.accent);
        v.text_cursor.stroke = Stroke::new(2.0, self.accent);

        let w = &mut v.widgets;
        w.noninteractive.bg_fill = self.panel_alt;
        w.noninteractive.weak_bg_fill = self.panel_alt;
        w.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        w.noninteractive.fg_stroke = Stroke::new(1.0, self.text);
        w.noninteractive.corner_radius = CornerRadius::same(6);

        let lerp = |a: Color32, b: Color32, t: f32| -> Color32 {
            let f = |x: u8, y: u8| -> u8 {
                (x as f32 + (y as f32 - x as f32) * t)
                    .round()
                    .clamp(0.0, 255.0) as u8
            };
            Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
        };
        // Widget fills need to stand out from the panel/popup background.
        let widget_bg = lerp(self.hover, self.border_strong, 0.45);
        let widget_hover = lerp(self.pressed, self.border_strong, 0.35);
        // egui paints scrollbar handles with `widgets.*.bg_fill` and buttons /
        // checkboxes with `widgets.*.weak_bg_fill`. Keep them separate so scrollbar
        // thumbs can use the palette's coordinated, semi-transparent scrollbar tones
        // instead of the text colour (which made them black on light themes and white
        // on dark ones).
        let scroll_idle = self.scrollbar;
        let scroll_hover = self.scrollbar_hover;
        let scroll_active = lerp(self.scrollbar_hover, self.accent, 0.55);
        let states: [(&mut egui::style::WidgetVisuals, Color32, Color32, Stroke); 4] = [
            (
                &mut w.inactive,
                widget_bg,
                scroll_idle,
                Stroke::new(1.0, self.border_strong),
            ),
            (
                &mut w.hovered,
                widget_hover,
                scroll_hover,
                Stroke::new(1.0, self.accent.gamma_multiply(0.75)),
            ),
            (
                &mut w.active,
                self.pressed,
                scroll_active,
                Stroke::new(1.0, self.accent),
            ),
            (
                &mut w.open,
                widget_hover,
                scroll_hover,
                Stroke::new(1.0, self.accent.gamma_multiply(0.6)),
            ),
        ];
        for (state, bg, scroll_bg, stroke) in states {
            state.corner_radius = CornerRadius::same(6);
            state.bg_fill = scroll_bg;
            state.weak_bg_fill = bg;
            state.bg_stroke = stroke;
            state.fg_stroke = Stroke::new(1.0, self.text);
            state.expansion = 0.0;
        }
        v
    }

    /// Apply colours and text styles to an egui context.
    pub fn apply(&self, ctx: &egui::Context, font_size: f32) {
        let visuals = self.to_visuals();
        let panel_bg = self.panel_bg;
        let border = self.border;
        let text_dim = self.text_dim;
        let accent = self.accent;
        let dark = self.dark;
        let ui_font = self.ui_font();
        let mono = self.mono_font(font_size);
        ctx.set_theme(if dark { Theme::Dark } else { Theme::Light });
        ctx.all_styles_mut(move |style| {
            style.visuals = visuals.clone();
            style.text_styles.insert(TextStyle::Body, ui_font.clone());
            style.text_styles.insert(TextStyle::Button, ui_font.clone());
            style.text_styles.insert(
                TextStyle::Small,
                FontId::new(11.5, FontFamily::Proportional),
            );
            style.text_styles.insert(
                TextStyle::Heading,
                FontId::new(19.0, FontFamily::Proportional),
            );
            style.text_styles.insert(TextStyle::Monospace, mono.clone());
            style.spacing.item_spacing = egui::vec2(8.0, 6.0);
            style.spacing.button_padding = egui::vec2(10.0, 5.0);
            style.spacing.menu_margin = egui::Margin::same(6);
            style.spacing.window_margin = egui::Margin::same(14);
            style.spacing.interact_size.y = 26.0;
            style.spacing.scroll.bar_width = 10.0;
            style.spacing.scroll.bar_inner_margin = 3.0;
            style.spacing.scroll.handle_min_length = 24.0;
            style.spacing.scroll.floating = false;
            // Use `widgets.*.bg_fill` (our coordinated scrollbar palette) rather than
            // `fg_stroke` (the text colour) as the scrollbar handle colour.
            style.spacing.scroll.foreground_color = false;
            style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, border);
            style.visuals.selection.bg_fill = accent.gamma_multiply(0.35);
        });
        // Style tweaks that need non-Copy captures.
        let _ = (panel_bg, text_dim);
    }
}

/// Named editor colours used by the text canvas.
#[derive(Clone, Debug)]
pub struct EditorColors {
    pub palette: Palette,
    pub token_default: Color32,
    pub font_size: f32,
}

impl EditorColors {
    pub fn new(palette: Palette, font_size: f32) -> Self {
        let fg = palette.text;
        Self {
            token_default: fg,
            palette,
            font_size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luma(c: Color32) -> u32 {
        c.r() as u32 + c.g() as u32 + c.b() as u32
    }

    #[test]
    fn scrollbar_handles_are_coordinated_with_theme_surface() {
        for p in Palette::ALL {
            let v = p.to_visuals();
            let handle = v.widgets.inactive.bg_fill;
            // The old bug: the scrollbar inherited the text colour (near-black on light
            // themes, near-white on dark themes). It must be a separate, translucent tone.
            assert_ne!(
                handle, p.text,
                "{}: handle must not be the text colour",
                p.name
            );
            assert!(handle.a() < 255, "{}: handle should be translucent", p.name);
            if p.dark {
                assert!(
                    luma(handle) > luma(p.editor_bg),
                    "{}: dark theme handle must be lighter than the editor surface",
                    p.name
                );
                assert!(
                    luma(v.widgets.hovered.bg_fill) > luma(handle),
                    "{}: hover must be more visible than idle",
                    p.name
                );
            } else {
                assert!(
                    luma(handle) < luma(p.editor_bg),
                    "{}: light theme handle must be darker than the editor surface",
                    p.name
                );
                assert!(
                    luma(v.widgets.hovered.bg_fill) < luma(handle),
                    "{}: hover must be more visible than idle",
                    p.name
                );
            }
            // Button fills are still driven by weak_bg_fill, not the scrollbar tone.
            assert_ne!(v.widgets.inactive.weak_bg_fill, handle, "{}", p.name);
        }
    }
}
