//! UI rendering for the editor chrome: menus, toolbar, tabs, find bar, status bar,
//! sidebar, welcome screen, dialogs, command palette and toasts.

use super::*;
use crate::core::theme::Palette;
use crate::editor::{self, EditorEnv, FindPaint};
use crate::icons::{self, Icon};
use egui::{
    pos2, vec2, Align, Align2, Color32, CornerRadius, FontFamily, FontId, Key, Layout, Margin,
    Modifiers, PointerButton, Rect, RichText, Sense, Shadow, Stroke, StrokeKind, Ui,
};

/// Keyboard shortcut reference shown in the shortcuts window and welcome screen.
pub const SHORTCUTS: &[(&str, &str)] = &[
    ("Ctrl+N", "New file"),
    ("Ctrl+O", "Open file"),
    ("Ctrl+S", "Save"),
    ("Ctrl+Shift+S", "Save as"),
    ("Ctrl+W", "Close tab"),
    ("Ctrl+Tab / Ctrl+Shift+Tab", "Next / previous tab"),
    ("Ctrl+Z / Ctrl+Y", "Undo / redo"),
    ("Ctrl+X / C / V", "Cut / copy / paste"),
    ("Ctrl+A", "Select all"),
    ("Ctrl+F", "Find"),
    ("Ctrl+H", "Find and replace"),
    ("F3 / Shift+F3", "Find next / previous"),
    ("Ctrl+G", "Go to line"),
    ("Ctrl+D", "Duplicate line"),
    ("Ctrl+Shift+K", "Delete line"),
    ("Alt+↑ / Alt+↓", "Move line or selection up / down"),
    ("Ctrl+/", "Toggle line comment"),
    ("Tab / Shift+Tab", "Indent / outdent selection"),
    ("Ctrl+Shift+P", "Command palette"),
    ("Ctrl+B", "Toggle sidebar"),
    ("Ctrl++ / Ctrl+- / Ctrl+0", "Zoom in / out / reset"),
    ("Ctrl+,", "Settings"),
    ("F1", "Keyboard shortcuts"),
    ("Esc", "Close overlay / clear selection"),
];

impl EditorApp {
    /// Build the complete application UI for one frame.
    pub fn ui(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        self.now = ctx.input(|i| i.time);

        // Re-apply styling when the theme or font size changes.
        let style_key = (self.palette.name.to_string(), self.settings.font_size);
        if self.applied_style.as_ref() != Some(&style_key) {
            self.palette.apply(&ctx, self.settings.font_size);
            self.applied_style = Some(style_key);
        }

        let now = self.now;
        self.toasts.retain(|t| now - t.born < 3.5);

        // Snapshot keyboard ownership before any widget runs this frame.
        let overlay_open = self.close_confirm.is_some()
            || self.modal != Modal::None
            || self.palette_ui.is_some()
            || self.goto.is_some()
            || self.find_files.open;
        self.text_focus_at_frame_start = ctx
            .memory(|m| m.focused())
            .is_some_and(|id| id != crate::editor::editor_canvas_id());
        self.overlay_at_frame_start = overlay_open;

        // If a document is open and nothing owns the keyboard, hand focus to the editor
        // canvas (e.g. on startup, after closing the find bar, dialogs or the palette).
        if !overlay_open
            && !self.find.open
            && self.has_tab()
            && ctx.memory(|m| m.focused().is_none())
        {
            ctx.memory_mut(|m| m.request_focus(crate::editor::editor_canvas_id()));
        }

        // Files / folders dragged from the OS file manager are opened here.
        self.handle_dropped_files(&ctx);
        // Collect results of a background Find in Files scan.
        self.poll_find_files(&ctx);

        self.handle_shortcuts(&ctx);
        self.drain_pending(&ctx);

        if self.active >= self.tabs.len() {
            self.active = self.tabs.len().saturating_sub(1);
        }
        self.refresh_find();

        self.show_title_bar(ui);
        self.drain_pending(&ctx);
        self.show_toolbar(ui);
        self.drain_pending(&ctx);
        self.show_tabs_bar(ui);
        self.show_find_bar(ui);
        self.show_status_bar(ui);
        self.show_sidebar(ui);
        self.show_central(ui);
        self.drain_pending(&ctx);

        if let Some(cmd) = self.show_overlays(&ctx) {
            self.execute(cmd, &ctx);
        }
        self.drain_pending(&ctx);
        // Resize grips along the frameless window borders (drawn last, on top).
        self.show_window_resize_edges(&ctx);
    }

    pub fn drain_pending(&mut self, ctx: &egui::Context) {
        let cmds = std::mem::take(&mut self.pending);
        for cmd in cmds {
            self.execute(cmd, ctx);
        }
    }

    // ------------------------------------------------------------------
    // Keyboard shortcuts
    // ------------------------------------------------------------------

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let consume =
            |mods: Modifiers, key: Key| -> bool { ctx.input_mut(|i| i.consume_key(mods, key)) };
        // True when a real text field (find bar, overlays, dialogs) owns the keyboard.
        let text_focus = ctx
            .memory(|m| m.focused())
            .is_some_and(|id| id != crate::editor::editor_canvas_id());
        let blocking = self.close_confirm.is_some()
            || self.modal != Modal::None
            || self.palette_ui.is_some()
            || self.goto.is_some()
            || self.find_files.open;

        if consume(Modifiers::NONE, Key::Escape) {
            if self.palette_ui.is_some() {
                self.palette_ui = None;
                self.focus_stop(ctx);
            } else if self.goto.is_some() {
                self.goto = None;
                self.focus_stop(ctx);
            } else if self.find_files.open {
                self.find_files.open = false;
                self.focus_stop(ctx);
            } else if self.close_confirm.is_some() {
                self.close_confirm = None;
            } else if self.modal != Modal::None {
                self.modal = Modal::None;
                self.focus_stop(ctx);
            } else if self.find.open {
                self.close_find(ctx);
            } else if !text_focus {
                if let Some(tab) = self.active_tab_mut() {
                    tab.doc.clear_selection();
                }
            }
        }
        if blocking {
            return;
        }

        let c = Modifiers::COMMAND;
        let cs = Modifiers::COMMAND | Modifiers::SHIFT;
        let alt = Modifiers::ALT;
        let none = Modifiers::NONE;
        let shift = Modifiers::SHIFT;
        let has_doc = self.has_tab();
        let mut cmds: Vec<Cmd> = Vec::new();

        // NOTE: `consume_key` uses logical modifier matching, which ignores extra
        // Shift / Alt modifiers. Therefore more specific shortcuts (Cmd+Shift+…,
        // Shift+F3, Alt+Arrow) MUST be tested before their plain counterparts.

        // ---- Global shortcuts (also work while a text field has focus) ----
        if consume(cs, Key::S) {
            cmds.push(Cmd::SaveAs);
        } else if consume(c, Key::S) {
            cmds.push(Cmd::Save);
        }
        if consume(c, Key::N) {
            cmds.push(Cmd::NewFile);
        }
        if consume(c, Key::O) {
            cmds.push(Cmd::OpenDialog);
        }
        if consume(c, Key::W) {
            cmds.push(Cmd::CloseActive);
        }
        if consume(c, Key::Q) {
            cmds.push(Cmd::Quit);
        }
        if consume(cs, Key::F) {
            cmds.push(Cmd::FindInFiles);
        }
        if consume(c, Key::F) {
            cmds.push(Cmd::Find);
        }
        if consume(cs, Key::H) {
            cmds.push(Cmd::ToggleHex);
        }
        if consume(c, Key::H) {
            cmds.push(Cmd::Replace);
        }
        if consume(shift, Key::F3) {
            cmds.push(Cmd::FindPrev);
        } else if consume(none, Key::F3) {
            cmds.push(Cmd::FindNext);
        }
        if consume(c, Key::G) {
            cmds.push(Cmd::GoToLine);
        }
        if consume(cs, Key::P) {
            cmds.push(Cmd::CommandPalette);
        }
        if consume(c, Key::B) {
            cmds.push(Cmd::ToggleSidebar);
        }
        if consume(c, Key::Comma) {
            cmds.push(Cmd::OpenSettings);
        }
        if consume(none, Key::F1) {
            cmds.push(Cmd::OpenShortcuts);
        }
        if consume(c, Key::Plus) || consume(c, Key::Equals) {
            cmds.push(Cmd::ZoomIn);
        }
        if consume(c, Key::Minus) {
            cmds.push(Cmd::ZoomOut);
        }
        if consume(c, Key::Num0) {
            cmds.push(Cmd::ZoomReset);
        }
        if consume(cs, Key::Tab) {
            cmds.push(Cmd::PrevTab);
        } else if consume(c, Key::Tab) {
            cmds.push(Cmd::NextTab);
        }

        // ---- Editor shortcuts: only when no text field owns the keyboard ----
        let hex_mode = self.active_tab().is_some_and(|t| t.in_hex_mode());
        if !text_focus && has_doc && !hex_mode {
            if consume(cs, Key::Z) {
                cmds.push(Cmd::Redo);
            } else if consume(c, Key::Z) {
                cmds.push(Cmd::Undo);
            }
            if consume(c, Key::Y) {
                cmds.push(Cmd::Redo);
            }
            if consume(c, Key::A) {
                cmds.push(Cmd::SelectAll);
            }
            if consume(c, Key::D) {
                cmds.push(Cmd::DuplicateLine);
            }
            if consume(cs, Key::K) {
                cmds.push(Cmd::DeleteLine);
            }
            if consume(c, Key::Slash) {
                cmds.push(Cmd::ToggleComment);
            }
            if consume(alt, Key::ArrowUp) {
                cmds.push(Cmd::MoveLineUp);
            }
            if consume(alt, Key::ArrowDown) {
                cmds.push(Cmd::MoveLineDown);
            }
            // Bookmarks: Ctrl+F2 toggles, F2 / Shift+F2 jump (specific modifiers first).
            if consume(c, Key::F2) {
                cmds.push(Cmd::ToggleBookmark);
            } else if consume(shift, Key::F2) {
                cmds.push(Cmd::PrevBookmark);
            } else if consume(none, Key::F2) {
                cmds.push(Cmd::NextBookmark);
            }
        }
        self.pending.extend(cmds);
    }

    // ------------------------------------------------------------------
    // Menu bar
    // ------------------------------------------------------------------

    // ------------------------------------------------------------------
    // Self-drawn title bar (frameless window chrome)
    // ------------------------------------------------------------------

    /// Draws the unified title bar: window buttons (placed according to the desktop /
    /// GNOME `button-layout`), app logo, menus, a draggable region with the document
    /// title, theme/settings shortcuts and the standard window controls.
    fn show_title_bar(&mut self, ui: &mut Ui) {
        if self.chrome_key != self.settings.button_layout {
            self.chrome_key = self.settings.button_layout.clone();
            self.chrome = ButtonLayout::resolve(&self.settings.button_layout);
        }
        let palette = self.palette.clone();
        let chrome = self.chrome.clone();
        let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
        let focused = ui.input(|i| i.viewport().focused.unwrap_or(true));
        let rounded = if self.settings.rounded_corners {
            CORNER_RADIUS as u8
        } else {
            0
        };
        let title = self.window_title();

        egui::Panel::top("title_bar")
            .exact_size(TITLEBAR_H)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .corner_radius(CornerRadius {
                        nw: rounded,
                        ne: rounded,
                        sw: 0,
                        se: 0,
                    })
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.painter().hline(
                    rect.x_range(),
                    rect.bottom() - 0.5,
                    Stroke::new(1.0, palette.border),
                );

                // Left-side window buttons (macOS order, or GNOME layouts like
                // "close,minimize,maximize:").
                let mut x = rect.left();
                for (i, b) in chrome.left.iter().enumerate() {
                    let r =
                        Rect::from_min_size(pos2(x, rect.top()), vec2(WINDOW_BTN_W, rect.height()));
                    let outer_left = i == 0 && rounded > 0;
                    if paint_window_button(
                        ui, r, *b, maximized, &palette, outer_left, false, rounded,
                    ) {
                        self.activate_window_button(ui.ctx(), *b, maximized);
                    }
                    x += WINDOW_BTN_W;
                }

                let right_btns_w = chrome.right.len() as f32 * WINDOW_BTN_W;
                let icons_w = 74.0;
                let right_reserved = right_btns_w + icons_w;
                let menu_rect = Rect::from_min_max(
                    pos2(x, rect.top()),
                    pos2((rect.right() - right_reserved).max(x), rect.bottom()),
                );
                let mut menus_end = menu_rect.left();
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(menu_rect)
                        .layout(Layout::left_to_right(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        // Keep the logo clear of the rounded top-left corner (or the
                        // left-hand window buttons when the layout puts them there).
                        ui.add_space(if chrome.left.is_empty() { 10.0 } else { 4.0 });
                        let (logo_rect, _) =
                            ui.allocate_exact_size(vec2(24.0, 24.0), Sense::hover());
                        draw_logo(ui.painter_at(logo_rect), logo_rect, &palette);
                        ui.add_space(8.0);
                        ui.spacing_mut().item_spacing.x = 1.0;
                        self.menu_buttons(ui, &palette);
                        menus_end = ui.min_rect().right();
                    },
                );

                // Right shortcut icons (theme, settings), right aligned in their slot.
                let icons_rect = Rect::from_min_max(
                    pos2(rect.right() - right_reserved, rect.top()),
                    pos2(rect.right() - right_btns_w, rect.bottom()),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(icons_rect)
                        .layout(Layout::right_to_left(Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if icons::icon_button(
                            ui,
                            Icon::Settings,
                            "Settings (Ctrl+,)",
                            true,
                            false,
                            &palette,
                        )
                        .clicked()
                        {
                            self.pending.push(Cmd::OpenSettings);
                        }
                        if icons::icon_button(
                            ui,
                            Icon::Theme,
                            "Cycle color theme",
                            true,
                            false,
                            &palette,
                        )
                        .on_hover_text(format!("Theme: {} (click to cycle)", palette.name))
                        .clicked()
                        {
                            self.pending.push(Cmd::CycleTheme);
                        }
                    },
                );

                // Right-side window buttons.
                let mut bx = rect.right() - right_btns_w;
                for (i, b) in chrome.right.iter().enumerate() {
                    let r = Rect::from_min_size(
                        pos2(bx, rect.top()),
                        vec2(WINDOW_BTN_W, rect.height()),
                    );
                    let outer_right = i == chrome.right.len() - 1 && rounded > 0;
                    if paint_window_button(
                        ui,
                        r,
                        *b,
                        maximized,
                        &palette,
                        false,
                        outer_right,
                        rounded,
                    ) {
                        self.activate_window_button(ui.ctx(), *b, maximized);
                    }
                    bx += WINDOW_BTN_W;
                }

                // Draggable title region between the menus and the right-hand controls.
                let drag_rect = Rect::from_min_max(
                    pos2(
                        (menus_end + 6.0).min(rect.right() - right_reserved),
                        rect.top(),
                    ),
                    pos2(rect.right() - right_reserved, rect.bottom()),
                );
                if drag_rect.width() > 8.0 {
                    let resp = ui.interact(
                        drag_rect,
                        egui::Id::new("title_bar_drag"),
                        Sense::click_and_drag(),
                    );
                    if resp.double_clicked() {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    } else if resp.drag_started_by(PointerButton::Primary) {
                        ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    let clip = ui
                        .painter()
                        .with_clip_rect(drag_rect.shrink2(vec2(4.0, 0.0)));
                    let color = if focused {
                        palette.text_dim
                    } else {
                        palette.text_faint
                    };
                    clip.text(
                        drag_rect.center(),
                        Align2::CENTER_CENTER,
                        &title,
                        FontId::proportional(12.5),
                        color,
                    );
                }
            });
    }

    fn activate_window_button(
        &mut self,
        ctx: &egui::Context,
        button: WindowButton,
        maximized: bool,
    ) {
        match button {
            WindowButton::Minimize => ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true)),
            WindowButton::Maximize => {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized))
            }
            // Route through the normal quit command so unsaved documents prompt first.
            WindowButton::Close => self.pending.push(Cmd::Quit),
        }
    }

    /// Thin invisible resize grips on the borders of the frameless window.
    fn show_window_resize_edges(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let screen = ctx.content_rect();
        if screen.width() < 160.0 || screen.height() < 100.0 {
            return;
        }
        let t = 4.0f32;
        let c = 10.0f32;
        let zones: [(&str, Rect, egui::ResizeDirection, egui::CursorIcon); 8] = [
            (
                "nw",
                Rect::from_min_size(screen.min, vec2(c, c)),
                egui::ResizeDirection::NorthWest,
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                "ne",
                Rect::from_min_size(pos2(screen.right() - c, screen.top()), vec2(c, c)),
                egui::ResizeDirection::NorthEast,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                "sw",
                Rect::from_min_size(pos2(screen.left(), screen.bottom() - c), vec2(c, c)),
                egui::ResizeDirection::SouthWest,
                egui::CursorIcon::ResizeNeSw,
            ),
            (
                "se",
                Rect::from_min_size(pos2(screen.right() - c, screen.bottom() - c), vec2(c, c)),
                egui::ResizeDirection::SouthEast,
                egui::CursorIcon::ResizeNwSe,
            ),
            (
                "n",
                Rect::from_min_max(
                    pos2(screen.left() + c, screen.top()),
                    pos2(screen.right() - c, screen.top() + t),
                ),
                egui::ResizeDirection::North,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                "s",
                Rect::from_min_max(
                    pos2(screen.left() + c, screen.bottom() - t),
                    pos2(screen.right() - c, screen.bottom()),
                ),
                egui::ResizeDirection::South,
                egui::CursorIcon::ResizeVertical,
            ),
            (
                "w",
                Rect::from_min_max(
                    pos2(screen.left(), screen.top() + c),
                    pos2(screen.left() + t, screen.bottom() - c),
                ),
                egui::ResizeDirection::West,
                egui::CursorIcon::ResizeHorizontal,
            ),
            (
                "e",
                Rect::from_min_max(
                    pos2(screen.right() - t, screen.top() + c),
                    pos2(screen.right(), screen.bottom() - c),
                ),
                egui::ResizeDirection::East,
                egui::CursorIcon::ResizeHorizontal,
            ),
        ];
        // Only install the foreground hit layer while the pointer is actually near a
        // border, so it never shadows clicks in the interior of the window.
        let near = ctx
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| zones.iter().any(|(_, r, _, _)| r.contains(p)));
        if !near {
            return;
        }
        egui::Area::new(egui::Id::new("window_resize_edges"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_min_size(screen.size());
                let pressed = ui.input(|i| i.pointer.primary_pressed());
                for (name, rect, dir, cursor) in zones {
                    let resp = ui.interact(
                        rect,
                        egui::Id::new(("window_resize_edge", name)),
                        Sense::click_and_drag(),
                    );
                    if resp.hovered() || resp.dragged() {
                        ui.ctx().set_cursor_icon(cursor);
                    }
                    if resp.hovered() && pressed {
                        ui.ctx()
                            .send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
                    }
                }
            });
    }

    /// Menu buttons shown inside the title bar.
    fn menu_buttons(&mut self, ui: &mut Ui, palette: &Palette) {
        let recent = self.settings.recent_files.clone();
        let has_doc = self.has_tab();
        let has_path = self
            .active_tab()
            .map(|t| t.doc.path.is_some())
            .unwrap_or(false);
        let has_sel = self
            .active_tab()
            .map(|t| t.doc.has_selection())
            .unwrap_or(false);
        let can_undo = self.active_tab().map(|t| t.doc.can_undo()).unwrap_or(false);
        let can_redo = self.active_tab().map(|t| t.doc.can_redo()).unwrap_or(false);
        let in_hex = self.active_tab().is_some_and(|t| t.in_hex_mode());
        let text_ops = has_doc && !in_hex;
        let enc = self.active_tab().map(|t| t.doc.encoding);
        let eol_cur = self.active_tab().map(|t| t.doc.eol);
        let has_bookmarks = self
            .active_tab()
            .map(|t| !t.bookmarks.is_empty())
            .unwrap_or(false);
        let modal = self.modal;
        let pending = &mut self.pending;

        ui.menu_button("File", |ui| {
            ui.set_min_width(250.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "New File", "Ctrl+N", true) {
                pending.push(Cmd::NewFile);
                ui.close();
            }
            if menu_btn(ui, "Open File…", "Ctrl+O", true) {
                pending.push(Cmd::OpenDialog);
                ui.close();
            }
            if menu_btn(ui, "Open Folder…", "", true) {
                pending.push(Cmd::OpenFolderDialog);
                ui.close();
            }
            ui.menu_button("Open Recent", |ui| {
                ui.set_min_width(300.0);
                if recent.is_empty() {
                    ui.add_enabled(false, egui::Button::new("No recent files"));
                } else {
                    for p in &recent {
                        let path = PathBuf::from(p);
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| p.clone());
                        if ui.button(name).on_hover_text(p).clicked() {
                            pending.push(Cmd::OpenPath(path));
                            ui.close();
                        }
                    }
                    ui.separator();
                    if menu_btn(ui, "Clear Recent", "", true) {
                        pending.push(Cmd::ClearRecent);
                        ui.close();
                    }
                }
            });
            ui.separator();
            if menu_btn(ui, "Save", "Ctrl+S", has_doc) {
                pending.push(Cmd::Save);
                ui.close();
            }
            if menu_btn(ui, "Save As…", "Ctrl+Shift+S", has_doc) {
                pending.push(Cmd::SaveAs);
                ui.close();
            }
            if menu_btn(ui, "Save All", "", has_doc) {
                pending.push(Cmd::SaveAll);
                ui.close();
            }
            if menu_btn(ui, "Reload from Disk", "", has_path) {
                pending.push(Cmd::ReloadFromDisk);
                ui.close();
            }
            ui.separator();
            ui.menu_button("Encoding", |ui| {
                ui.set_min_width(200.0);
                for e in [
                    Encoding::Utf8,
                    Encoding::Utf8Bom,
                    Encoding::Utf16Le,
                    Encoding::Utf16Be,
                ] {
                    let mark = if enc == Some(e) { "✓ " } else { "   " };
                    if ui.button(format!("{mark}{}", e.label())).clicked() {
                        pending.push(Cmd::SetEncoding(e));
                        ui.close();
                    }
                }
            });
            ui.menu_button("Line Endings", |ui| {
                ui.set_min_width(180.0);
                for e in Eol::all() {
                    let mark = if eol_cur == Some(e) { "✓ " } else { "   " };
                    if ui.button(format!("{mark}{}", e.label())).clicked() {
                        pending.push(Cmd::SetEol(e));
                        ui.close();
                    }
                }
            });
            ui.separator();
            if menu_btn(ui, "Close Tab", "Ctrl+W", has_doc) {
                pending.push(Cmd::CloseActive);
                ui.close();
            }
            if menu_btn(ui, "Close All Tabs", "", has_doc) {
                pending.push(Cmd::CloseAll);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Quit", "Ctrl+Q", true) {
                pending.push(Cmd::Quit);
                ui.close();
            }
        });

        ui.menu_button("Edit", |ui| {
            ui.set_min_width(260.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "Undo", "Ctrl+Z", can_undo && text_ops) {
                pending.push(Cmd::Undo);
                ui.close();
            }
            if menu_btn(ui, "Redo", "Ctrl+Y", can_redo && text_ops) {
                pending.push(Cmd::Redo);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Cut", "Ctrl+X", has_sel && text_ops) {
                pending.push(Cmd::Cut);
                ui.close();
            }
            if menu_btn(ui, "Copy", "Ctrl+C", has_sel && text_ops) {
                pending.push(Cmd::Copy);
                ui.close();
            }
            if menu_btn(ui, "Paste", "Ctrl+V", text_ops) {
                pending.push(Cmd::Paste);
                ui.close();
            }
            if menu_btn(ui, "Select All", "Ctrl+A", text_ops) {
                pending.push(Cmd::SelectAll);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Duplicate Line", "Ctrl+D", text_ops) {
                pending.push(Cmd::DuplicateLine);
                ui.close();
            }
            if menu_btn(ui, "Delete Line", "Ctrl+Shift+K", text_ops) {
                pending.push(Cmd::DeleteLine);
                ui.close();
            }
            if menu_btn(ui, "Move Line Up", "Alt+↑", text_ops) {
                pending.push(Cmd::MoveLineUp);
                ui.close();
            }
            if menu_btn(ui, "Move Line Down", "Alt+↓", text_ops) {
                pending.push(Cmd::MoveLineDown);
                ui.close();
            }
            if menu_btn(ui, "Toggle Comment", "Ctrl+/", text_ops) {
                pending.push(Cmd::ToggleComment);
                ui.close();
            }
            ui.separator();
            ui.menu_button("Convert Case", |ui| {
                ui.set_min_width(210.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                for (label, mode) in [
                    ("UPPERCASE", CaseMode::Upper),
                    ("lowercase", CaseMode::Lower),
                    ("Title Case", CaseMode::Title),
                    ("iNVERT cASE", CaseMode::Invert),
                ] {
                    if menu_btn(ui, label, "", text_ops) {
                        pending.push(Cmd::ChangeCase(mode));
                        ui.close();
                    }
                }
            });
            ui.menu_button("Sort Lines", |ui| {
                ui.set_min_width(270.0);
                ui.spacing_mut().button_padding = vec2(10.0, 5.0);
                let options = [
                    ("Ascending", true, false, false),
                    ("Descending", false, false, false),
                    ("Ascending (ignore case)", true, true, false),
                    ("Descending (ignore case)", false, true, false),
                    ("Ascending, remove duplicates", true, true, true),
                ];
                for (label, ascending, ignore_case, unique) in options {
                    if menu_btn(ui, label, "", text_ops) {
                        pending.push(Cmd::SortLines {
                            ascending,
                            ignore_case,
                            unique,
                        });
                        ui.close();
                    }
                }
            });
            if menu_btn(ui, "Tabs → Spaces", "", text_ops) {
                pending.push(Cmd::ConvertTabsToSpaces);
                ui.close();
            }
            if menu_btn(ui, "Spaces → Tabs", "", text_ops) {
                pending.push(Cmd::ConvertSpacesToTabs);
                ui.close();
            }
            if menu_btn(ui, "Trim Trailing Whitespace", "", text_ops) {
                pending.push(Cmd::TrimTrailing);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Toggle Bookmark", "Ctrl+F2", text_ops) {
                pending.push(Cmd::ToggleBookmark);
                ui.close();
            }
            if menu_btn(ui, "Next Bookmark", "F2", has_bookmarks && text_ops) {
                pending.push(Cmd::NextBookmark);
                ui.close();
            }
            if menu_btn(
                ui,
                "Previous Bookmark",
                "Shift+F2",
                has_bookmarks && text_ops,
            ) {
                pending.push(Cmd::PrevBookmark);
                ui.close();
            }
            if menu_btn(ui, "Clear Bookmarks", "", has_bookmarks && text_ops) {
                pending.push(Cmd::ClearBookmarks);
                ui.close();
            }
        });

        ui.menu_button("Search", |ui| {
            ui.set_min_width(250.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "Find…", "Ctrl+F", text_ops) {
                pending.push(Cmd::Find);
                ui.close();
            }
            if menu_btn(ui, "Replace…", "Ctrl+H", text_ops) {
                pending.push(Cmd::Replace);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Find Next", "F3", text_ops) {
                pending.push(Cmd::FindNext);
                ui.close();
            }
            if menu_btn(ui, "Find Previous", "Shift+F3", text_ops) {
                pending.push(Cmd::FindPrev);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "Find in Files…", "Ctrl+Shift+F", true) {
                pending.push(Cmd::FindInFiles);
                ui.close();
            }
            if menu_btn(ui, "Go to Line…", "Ctrl+G", has_doc) {
                pending.push(Cmd::GoToLine);
                ui.close();
            }
        });

        ui.menu_button("View", |ui| {
            ui.set_min_width(260.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            let toggle = |label: &str, on: bool, cmd: Cmd, pending: &mut Vec<Cmd>, ui: &mut Ui| {
                if ui
                    .button(format!("{}  {}", if on { "✓" } else { "  " }, label))
                    .clicked()
                {
                    pending.push(cmd);
                    ui.close();
                }
            };
            let s = self.settings.clone();
            toggle(
                "Sidebar",
                s.sidebar_visible,
                Cmd::ToggleSidebar,
                pending,
                ui,
            );
            toggle("Word Wrap", s.word_wrap, Cmd::ToggleWordWrap, pending, ui);
            toggle(
                "Show Whitespace",
                s.show_whitespace,
                Cmd::ToggleWhitespace,
                pending,
                ui,
            );
            toggle("Minimap", s.show_minimap, Cmd::ToggleMinimap, pending, ui);
            toggle(
                "Highlight Current Line",
                s.highlight_current_line,
                Cmd::ToggleCurrentLine,
                pending,
                ui,
            );
            ui.separator();
            toggle("Hex Mode", in_hex, Cmd::ToggleHex, pending, ui);
            ui.separator();
            if menu_btn(ui, "Zoom In", "Ctrl++", true) {
                pending.push(Cmd::ZoomIn);
                ui.close();
            }
            if menu_btn(ui, "Zoom Out", "Ctrl+-", true) {
                pending.push(Cmd::ZoomOut);
                ui.close();
            }
            if menu_btn(ui, "Reset Zoom", "Ctrl+0", true) {
                pending.push(Cmd::ZoomReset);
                ui.close();
            }
            ui.separator();
            ui.menu_button("Theme", |ui| {
                ui.set_min_width(190.0);
                for p in Palette::ALL.iter() {
                    let selected = p.name == palette.name;
                    if ui.selectable_label(selected, p.name).clicked() {
                        pending.push(Cmd::SetTheme(p.name.to_string()));
                        ui.close();
                    }
                }
                ui.separator();
                if ui.button("Next Theme").clicked() {
                    pending.push(Cmd::CycleTheme);
                    ui.close();
                }
            });
            ui.menu_button("Renderer", |ui| {
                ui.set_min_width(220.0);
                if ui
                    .selectable_label(self.renderer == RendererKind::Gpu, "GPU (wgpu)")
                    .clicked()
                {
                    pending.push(Cmd::SetRenderer(RendererKind::Gpu));
                    ui.close();
                }
                if ui
                    .selectable_label(self.renderer == RendererKind::Cpu, "CPU (software)")
                    .clicked()
                {
                    pending.push(Cmd::SetRenderer(RendererKind::Cpu));
                    ui.close();
                }
            });
        });

        ui.menu_button("Help", |ui| {
            ui.set_min_width(240.0);
            ui.spacing_mut().button_padding = vec2(10.0, 5.0);
            if menu_btn(ui, "Command Palette", "Ctrl+Shift+P", true) {
                pending.push(Cmd::CommandPalette);
                ui.close();
            }
            if menu_btn(ui, "Keyboard Shortcuts", "F1", true) {
                pending.push(Cmd::OpenShortcuts);
                ui.close();
            }
            if menu_btn(ui, "Settings", "Ctrl+,", true) {
                pending.push(Cmd::OpenSettings);
                ui.close();
            }
            ui.separator();
            if menu_btn(ui, "About RS Editor", "", true) {
                pending.push(Cmd::OpenAbout);
                ui.close();
            }
        });
        let _ = modal;
    }

    // ------------------------------------------------------------------
    // Toolbar
    // ------------------------------------------------------------------

    fn show_toolbar(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let has_doc = self.has_tab();
        let can_undo = self.active_tab().map(|t| t.doc.can_undo()).unwrap_or(false);
        let can_redo = self.active_tab().map(|t| t.doc.can_redo()).unwrap_or(false);
        let s = self.settings.clone();
        let active_path = self
            .active_tab()
            .and_then(|t| t.doc.path.as_ref().map(|p| p.display().to_string()));
        let pending = &mut self.pending;

        egui::Panel::top("toolbar")
            .frame(
                egui::Frame::new()
                    .fill(palette.toolbar_bg)
                    .inner_margin(Margin::symmetric(10, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    if icons::icon_button(
                        ui,
                        Icon::NewFile,
                        "New File (Ctrl+N)",
                        true,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::NewFile);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Open,
                        "Open File (Ctrl+O)",
                        true,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::OpenDialog);
                    }
                    if icons::icon_button(ui, Icon::Save, "Save (Ctrl+S)", has_doc, false, &palette)
                        .clicked()
                    {
                        pending.push(Cmd::Save);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Undo,
                        "Undo (Ctrl+Z)",
                        can_undo,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Undo);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Redo,
                        "Redo (Ctrl+Y)",
                        can_redo,
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Redo);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Find,
                        "Find (Ctrl+F)",
                        has_doc,
                        self.find.open,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Find);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Replace,
                        "Replace (Ctrl+H)",
                        has_doc,
                        self.find.open && self.find.replace_open,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::Replace);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Sidebar,
                        "Toggle Sidebar (Ctrl+B)",
                        true,
                        s.sidebar_visible,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleSidebar);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Wrap,
                        "Toggle Word Wrap",
                        true,
                        s.word_wrap,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleWordWrap);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Whitespace,
                        "Show Whitespace Characters",
                        true,
                        s.show_whitespace,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleWhitespace);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::Minimap,
                        "Toggle Minimap",
                        true,
                        s.show_minimap,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::ToggleMinimap);
                    }
                    toolbar_sep(ui, &palette);
                    if icons::icon_button(
                        ui,
                        Icon::Palette,
                        "Command Palette (Ctrl+Shift+P)",
                        true,
                        self.palette_ui.is_some(),
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::CommandPalette);
                    }

                    if let Some(path) = &active_path {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.add_space(4.0);
                            let short = shorten_path(path, 64);
                            ui.label(RichText::new(short).size(11.5).color(palette.text_faint))
                                .on_hover_text(path);
                        });
                    }
                });
            });
    }

    // ------------------------------------------------------------------
    // Tabs
    // ------------------------------------------------------------------

    fn show_tabs_bar(&mut self, ui: &mut Ui) {
        if self.tabs.is_empty() {
            return;
        }
        let palette = self.palette.clone();
        let active = self.active;
        let tabs_info: Vec<(String, bool)> = self
            .tabs
            .iter()
            .map(|t| (t.doc.display_name.clone(), t.is_dirty()))
            .collect();
        let pending = &mut self.pending;

        egui::Panel::top("tabs_bar")
            .frame(
                egui::Frame::new()
                    .fill(palette.tab_inactive_bg)
                    .inner_margin(Margin {
                        left: 8,
                        right: 8,
                        top: 6,
                        bottom: 0,
                    }),
            )
            .show(ui, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("tabs_scroll")
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                            for (i, (title, dirty)) in tabs_info.iter().enumerate() {
                                let click = draw_tab(ui, &palette, title, *dirty, i == active);
                                if click.close || click.middle {
                                    pending.push(Cmd::CloseTab(i));
                                } else if click.clicked {
                                    pending.push(Cmd::SelectTab(i));
                                }
                            }
                            ui.add_space(2.0);
                            if icons::icon_button(
                                ui,
                                Icon::NewFile,
                                "New File (Ctrl+N)",
                                true,
                                false,
                                &palette,
                            )
                            .clicked()
                            {
                                pending.push(Cmd::NewFile);
                            }
                        });
                    });
            });
    }

    // ------------------------------------------------------------------
    // Find / replace bar
    // ------------------------------------------------------------------

    fn show_find_bar(&mut self, ui: &mut Ui) {
        if !self.find.open || !self.has_tab() || self.active_tab().is_some_and(|t| t.in_hex_mode())
        {
            return;
        }
        let palette = self.palette.clone();
        let pending = &mut self.pending;
        let find = &mut self.find;
        let mono = FontId::new(13.0, FontFamily::Monospace);
        let input_margin = Margin::symmetric(8, 5);

        egui::Panel::top("find_bar")
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .inner_margin(Margin::symmetric(12, 7))
                    .stroke(Stroke::new(1.0, palette.border)),
            )
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = vec2(6.0, 5.0);
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(20.0, 26.0), Sense::hover());
                    icons::draw_icon(
                        &ui.painter_at(r),
                        r.center(),
                        16.0,
                        Icon::Find,
                        palette.text_dim,
                    );
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut find.query)
                            .id_salt("find_query")
                            .hint_text("Find")
                            .desired_width(260.0)
                            .font(mono.clone())
                            .margin(input_margin),
                    );
                    if find.focus == Some(FocusTarget::Query) {
                        resp.request_focus();
                        find.focus = None;
                    }
                    if resp.changed() {
                        find.cache_key = None;
                        find.current = None;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        let shift = ui.input(|i| i.modifiers.shift);
                        pending.push(if shift { Cmd::FindPrev } else { Cmd::FindNext });
                        find.focus = Some(FocusTarget::Query);
                    }

                    // Match counter / error.
                    let (label, color) = if let Some(err) = &find.error {
                        (format!("Invalid: {err}"), palette.danger)
                    } else if find.query.is_empty() {
                        (String::new(), palette.text_faint)
                    } else if find.matches.is_empty() {
                        ("No results".to_string(), palette.text_faint)
                    } else {
                        let cur = find.current.map(|c| c + 1).unwrap_or(0);
                        (
                            format!("{} of {}", cur, find.matches.len()),
                            if cur == 0 {
                                palette.text_dim
                            } else {
                                palette.text
                            },
                        )
                    };
                    ui.add_sized(
                        vec2(110.0, 24.0),
                        egui::Label::new(RichText::new(label).size(12.0).color(color)).truncate(),
                    );

                    if icons::icon_button(
                        ui,
                        Icon::ChevronUp,
                        "Previous match (Shift+Enter)",
                        !find.matches.is_empty(),
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::FindPrev);
                        find.focus = Some(FocusTarget::Query);
                    }
                    if icons::icon_button(
                        ui,
                        Icon::ChevronDown,
                        "Next match (Enter)",
                        !find.matches.is_empty(),
                        false,
                        &palette,
                    )
                    .clicked()
                    {
                        pending.push(Cmd::FindNext);
                        find.focus = Some(FocusTarget::Query);
                    }

                    ui.add_space(4.0);
                    let mut changed_opts = false;
                    if toggle_chip(ui, "Aa", find.opts.case_sensitive, "Match case", &palette) {
                        find.opts.case_sensitive = !find.opts.case_sensitive;
                        changed_opts = true;
                    }
                    if toggle_chip(ui, "W", find.opts.whole_word, "Match whole word", &palette) {
                        find.opts.whole_word = !find.opts.whole_word;
                        changed_opts = true;
                    }
                    if toggle_chip(ui, ".*", find.opts.regex, "Regular expression", &palette) {
                        find.opts.regex = !find.opts.regex;
                        changed_opts = true;
                    }
                    if changed_opts {
                        find.cache_key = None;
                        find.current = None;
                        find.focus = Some(FocusTarget::Query);
                    }

                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::icon_button(ui, Icon::Close, "Close (Esc)", true, false, &palette)
                            .clicked()
                        {
                            pending.push(Cmd::CloseFind);
                        }
                    });
                });

                if find.replace_open {
                    ui.horizontal(|ui| {
                        ui.add_space(26.0);
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut find.replacement)
                                .id_salt("replace_field")
                                .hint_text("Replace with")
                                .desired_width(260.0)
                                .font(mono.clone())
                                .margin(input_margin),
                        );
                        if find.focus == Some(FocusTarget::Replace) {
                            resp.request_focus();
                            find.focus = None;
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            pending.push(Cmd::ReplaceOne);
                            find.focus = Some(FocusTarget::Replace);
                        }
                        if icons::secondary_button(ui, "Replace", &palette)
                            .on_hover_text("Replace the current match (Enter)")
                            .clicked()
                        {
                            pending.push(Cmd::ReplaceOne);
                        }
                        if icons::secondary_button(ui, "Replace All", &palette)
                            .on_hover_text("Replace every match")
                            .clicked()
                        {
                            pending.push(Cmd::ReplaceAll);
                        }
                        ui.label(
                            RichText::new("Use $1, ${name} for capture groups in regex mode")
                                .size(11.0)
                                .color(palette.text_faint),
                        );
                    });
                }
            });
    }

    // ------------------------------------------------------------------
    // Status bar
    // ------------------------------------------------------------------

    fn show_status_bar(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let renderer = self.renderer;
        let renderer_info = self.renderer_info.clone();
        let info = self.active_tab().map(|tab| {
            let (line, col) = tab.doc.line_col(tab.doc.cursor);
            (
                line + 1,
                col + 1,
                tab.doc.selection().map(|(s, e)| e - s),
                tab.doc.len_lines(),
                tab.doc.eol,
                tab.doc.encoding.label(),
                tab.language.clone(),
                tab.doc.is_large(),
                tab.doc.size_label(),
                tab.in_hex_mode(),
            )
        });
        let tab_count = self.tabs.len();
        let syntax_langs: Vec<String> = self.syntax.languages().to_vec();
        let pending = &mut self.pending;

        // The status bar is the bottom-most chrome surface, so its frame carries the
        // rounded bottom window corners.
        let corner = if self.settings.rounded_corners {
            CORNER_RADIUS as u8
        } else {
            0
        };
        egui::Panel::bottom("status_bar")
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .corner_radius(CornerRadius {
                        nw: 0,
                        ne: 0,
                        sw: corner,
                        se: corner,
                    })
                    .inner_margin(Margin::symmetric(12, 4)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let (dot, label) = match renderer {
                        RendererKind::Gpu => (
                            palette.success,
                            format!("GPU · {}", short_backend(&renderer_info)),
                        ),
                        RendererKind::Cpu => {
                            (palette.warning, "CPU · software rasterizer".to_string())
                        }
                    };
                    icons::status_dot(ui, dot, &label, palette.text_dim)
                        .on_hover_text(format!("Active renderer: {renderer_info}"));

                    if let Some((line, col, sel, lines, eol, enc, lang, is_large, size, in_hex)) = info {
                        if in_hex {
                            status_text(ui, "HEX", palette.accent)
                                .on_hover_text("Hex edit mode — Ctrl+Shift+H to return to the text view");
                        }
                        if is_large {
                            icons::status_dot(ui, palette.warning, &format!("Large file · {size}"), palette.warning)
                                .on_hover_text(
                                    "Large-file mode: syntax highlighting and word wrap are disabled to keep scrolling and editing responsive on huge files.",
                                );
                        }
                        status_text(ui, &format!("Ln {line}, Col {col}"), palette.text_dim);
                        match sel {
                            Some(n) => {
                                status_text(ui, &format!("Sel {n}"), palette.accent);
                            }
                            None => {
                                status_text(ui, &format!("{lines} lines"), palette.text_dim);
                            }
                        }
                        status_text(ui, &size, palette.text_faint)
                            .on_hover_text("Document size in memory / on disk");
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            ui.menu_button(
                                RichText::new(lang.clone()).color(palette.text).size(12.0),
                                |ui| {
                                    ui.spacing_mut().button_padding = vec2(8.0, 3.0);
                                    egui::ScrollArea::vertical()
                                        .max_height(340.0)
                                        .show(ui, |ui| {
                                            for l in &syntax_langs {
                                                if ui.selectable_label(*l == lang, l).clicked() {
                                                    pending.push(Cmd::SetLanguage(l.clone()));
                                                    ui.close();
                                                }
                                            }
                                        });
                                },
                            )
                            .response
                            .on_hover_text("Syntax highlighting language");

                            ui.menu_button(
                                RichText::new(eol.label()).color(palette.text_dim).size(12.0),
                                |ui| {
                                    for e in Eol::all() {
                                        let desc = match e {
                                            Eol::Lf => "LF  (\\n)",
                                            Eol::Crlf => "CRLF  (\\r\\n)",
                                            Eol::Cr => "CR  (\\r)",
                                        };
                                        if ui.selectable_label(e == eol, desc).clicked() {
                                            pending.push(Cmd::SetEol(e));
                                            ui.close();
                                        }
                                    }
                                },
                            )
                            .response
                            .on_hover_text("Line ending style");

                            status_text(ui, enc, palette.text_dim).on_hover_text("File encoding");
                        });
                    } else {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let text = if tab_count == 0 {
                                "Ready".to_string()
                            } else {
                                format!("{tab_count} tabs")
                            };
                            status_text(ui, &text, palette.text_dim);
                        });
                    }
                });
            });
    }

    // ------------------------------------------------------------------
    // Sidebar
    // ------------------------------------------------------------------

    fn show_sidebar(&mut self, ui: &mut Ui) {
        if !self.settings.sidebar_visible {
            return;
        }
        let palette = self.palette.clone();
        let root = self.sidebar_root.clone();
        let active_path = self.active_tab().and_then(|t| t.doc.path.clone());
        let tabs_list: Vec<(usize, String, bool)> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(i, t)| (i, t.doc.display_name.clone(), t.is_dirty()))
            .collect();
        let active = self.active;
        let pending = &mut self.pending;
        let filter = &mut self.sidebar_filter;
        let cache = &mut self.sidebar_cache;
        let expanded = &mut self.sidebar_expanded;

        egui::Panel::left("sidebar")
            .resizable(true)
            .default_size(238.0)
            .size_range(170.0..=440.0)
            .frame(
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .inner_margin(Margin::symmetric(8, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("EXPLORER")
                            .size(11.0)
                            .strong()
                            .color(palette.text_dim),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icons::icon_button(
                            ui,
                            Icon::Folder,
                            "Open Folder…",
                            true,
                            false,
                            &palette,
                        )
                        .clicked()
                        {
                            pending.push(Cmd::OpenFolderDialog);
                        }
                    });
                });
                ui.add_space(4.0);

                match &root {
                    None => {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("No folder is open.")
                                .size(12.5)
                                .color(palette.text_dim),
                        );
                        ui.add_space(8.0);
                        if icons::secondary_button(ui, "Open Folder…", &palette).clicked() {
                            pending.push(Cmd::OpenFolderDialog);
                        }
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(
                                "Open a folder to browse its files and open them in tabs.",
                            )
                            .size(11.5)
                            .color(palette.text_faint),
                        );
                    }
                    Some(root_dir) => {
                        let root_name = root_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| root_dir.display().to_string());
                        ui.label(
                            RichText::new(root_name)
                                .size(12.5)
                                .strong()
                                .color(palette.text),
                        );
                        ui.add_space(4.0);
                        ui.add(
                            egui::TextEdit::singleline(filter)
                                .id_salt("sidebar_filter")
                                .hint_text("Filter files…")
                                .desired_width(f32::INFINITY)
                                .margin(Margin::symmetric(8, 4)),
                        );
                        ui.add_space(4.0);
                        let tree_h = (ui.available_height() * 0.52).max(140.0);
                        egui::ScrollArea::vertical()
                            .id_salt("tree_scroll")
                            .max_height(tree_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 1.0;
                                tree_dir(
                                    ui,
                                    root_dir,
                                    0,
                                    cache,
                                    expanded,
                                    filter.as_str(),
                                    active_path.as_deref(),
                                    pending,
                                    &palette,
                                );
                            });
                    }
                }

                ui.add_space(6.0);
                ui.separator();
                ui.add_space(2.0);
                ui.label(
                    RichText::new("OPEN EDITORS")
                        .size(11.0)
                        .strong()
                        .color(palette.text_dim),
                );
                ui.add_space(4.0);
                egui::ScrollArea::vertical()
                    .id_salt("open_editors_scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        if tabs_list.is_empty() {
                            ui.label(
                                RichText::new("No open documents")
                                    .size(12.0)
                                    .color(palette.text_faint),
                            );
                        }
                        for (idx, title, dirty) in &tabs_list {
                            if editor_row(ui, &palette, title, *dirty, *idx == active).clicked() {
                                pending.push(Cmd::SelectTab(*idx));
                            }
                        }
                    });
            });
    }

    // ------------------------------------------------------------------
    // Central editor area / welcome screen
    // ------------------------------------------------------------------

    fn show_central(&mut self, ui: &mut Ui) {
        let palette = self.palette.clone();
        let pending = &mut self.pending;
        let settings = &self.settings;
        let syntax = &self.syntax;
        let find = &self.find;
        let renderer = self.renderer;
        let keyboard_blocked = self.text_focus_at_frame_start || self.overlay_at_frame_start;
        let tabs = &mut self.tabs;
        let active = self.active;
        let recent: Vec<PathBuf> = self
            .settings
            .recent_files
            .iter()
            .map(PathBuf::from)
            .filter(|p| p.exists())
            .take(8)
            .collect();

        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(palette.editor_bg)
                    .inner_margin(Margin::same(0)),
            )
            .show(ui, |ui| {
                if tabs.is_empty() {
                    draw_welcome(ui, &palette, &recent, pending);
                    return;
                }
                let active = active.min(tabs.len() - 1);
                let tab = &mut tabs[active];
                if let Some(hex) = tab.hex.as_mut() {
                    let env = EditorEnv {
                        palette: &palette,
                        font_size: settings.font_size,
                        word_wrap: false,
                        show_whitespace: false,
                        show_minimap: false,
                        highlight_current_line: false,
                        tab_width: settings.tab_width,
                        insert_spaces: settings.insert_spaces,
                        auto_indent: false,
                        language: &tab.language,
                        syntect_theme: palette.syntect_theme,
                        disable_syntax: true,
                        find: None,
                        renderer,
                        keyboard_enabled: !keyboard_blocked,
                        bookmarks: &[],
                    };
                    crate::editor::hex::show(ui, hex, &env);
                    return;
                }
                let env = EditorEnv {
                    palette: &palette,
                    font_size: settings.font_size,
                    word_wrap: settings.word_wrap,
                    show_whitespace: settings.show_whitespace,
                    show_minimap: settings.show_minimap,
                    highlight_current_line: settings.highlight_current_line,
                    tab_width: settings.tab_width,
                    insert_spaces: settings.insert_spaces,
                    auto_indent: settings.auto_indent,
                    language: &tab.language,
                    syntect_theme: palette.syntect_theme,
                    disable_syntax: tab.doc.is_large(),
                    find: if find.open && !find.query.is_empty() && find.error.is_none() {
                        Some(FindPaint {
                            matches: &find.matches,
                            current: find.current,
                        })
                    } else {
                        None
                    },
                    renderer,
                    keyboard_enabled: !keyboard_blocked,
                    bookmarks: &tab.bookmarks,
                };
                editor::show(ui, &mut tab.doc, &mut tab.view, syntax, &env);
            });
    }

    // ------------------------------------------------------------------
    // Overlays: goto, palette, toasts, dialogs
    // ------------------------------------------------------------------

    fn show_overlays(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        self.show_toasts(ctx);
        let goto_cmd = self.show_goto(ctx);
        if let Some(cmd) = goto_cmd {
            return Some(cmd);
        }
        let palette_cmd = self.show_palette(ctx);
        if palette_cmd.is_some() {
            return palette_cmd;
        }
        self.show_close_confirm(ctx);
        self.show_modals(ctx);
        self.show_find_files_window(ctx);
        self.show_drop_overlay(ctx);
        None
    }

    /// Full-window highlight shown while files are dragged over the editor.
    fn show_drop_overlay(&mut self, ctx: &egui::Context) {
        let paths = EditorApp::hovered_drop_paths(ctx);
        if paths.is_empty() {
            return;
        }
        let palette = self.palette.clone();
        let screen = ctx.content_rect();
        if screen.width() < 10.0 || screen.height() < 10.0 {
            return;
        }
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            egui::Id::new("drop_overlay"),
        ));
        painter.rect_filled(
            screen,
            0.0,
            Color32::from_black_alpha(if palette.dark { 150 } else { 110 }),
        );
        let card_w = screen.width().min(580.0);
        let card_h = 250.0;
        let card = Rect::from_center_size(screen.center(), vec2(card_w, card_h));
        painter.rect_filled(card, 18.0, palette.panel_alt);
        painter.rect_stroke(
            card,
            18.0,
            Stroke::new(2.5, palette.accent),
            StrokeKind::Inside,
        );
        painter.rect_stroke(
            card.shrink(7.0),
            13.0,
            Stroke::new(1.0, palette.accent.gamma_multiply(0.35)),
            StrokeKind::Inside,
        );
        let icon_center = pos2(card.center().x, card.top() + 76.0);
        painter.circle_filled(icon_center, 32.0, palette.accent.gamma_multiply(0.18));
        icons::draw_icon(&painter, icon_center, 30.0, Icon::Folder, palette.accent);
        painter.text(
            pos2(card.center().x, card.top() + 134.0),
            Align2::CENTER_CENTER,
            "Drop to open in RS Editor",
            FontId::proportional(19.0),
            palette.text,
        );
        let names = if paths.len() == 1 {
            paths[0]
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| paths[0].display().to_string())
        } else {
            format!("{} items", paths.len())
        };
        painter.text(
            pos2(card.center().x, card.top() + 162.0),
            Align2::CENTER_CENTER,
            names,
            FontId::proportional(13.5),
            palette.accent,
        );
        painter.text(
            pos2(card.center().x, card.top() + 194.0),
            Align2::CENTER_CENTER,
            "Files open in new tabs  ·  folders open in the explorer sidebar",
            FontId::proportional(11.5),
            palette.text_dim,
        );
        if paths.len() > 1 {
            let list: Vec<String> = paths
                .iter()
                .take(3)
                .map(|p| {
                    p.file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default()
                })
                .collect();
            painter.text(
                pos2(card.center().x, card.top() + 216.0),
                Align2::CENTER_CENTER,
                format!("{}, …", list.join(", ")),
                FontId::proportional(11.0),
                palette.text_faint,
            );
        }
    }

    fn show_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let palette = self.palette.clone();
        let now = self.now;
        let toasts = &self.toasts;
        egui::Area::new(egui::Id::new("toasts"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, vec2(-18.0, -44.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    for t in toasts {
                        let age = (now - t.born) as f32;
                        let alpha = if age > 2.9 {
                            ((3.5 - age) / 0.6).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        let dot = match t.kind {
                            ToastKind::Info => palette.accent,
                            ToastKind::Success => palette.success,
                            ToastKind::Warning => palette.warning,
                            ToastKind::Error => palette.danger,
                        };
                        egui::Frame::new()
                            .fill(palette.panel_alt.gamma_multiply(alpha))
                            .stroke(Stroke::new(
                                1.0,
                                palette.border_strong.gamma_multiply(alpha),
                            ))
                            .corner_radius(8.0)
                            .inner_margin(Margin::symmetric(12, 8))
                            .shadow(Shadow {
                                offset: [0, 4],
                                blur: 16,
                                spread: 0,
                                color: Color32::from_black_alpha((70.0 * alpha) as u8),
                            })
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    let (r, _) =
                                        ui.allocate_exact_size(vec2(8.0, 18.0), Sense::hover());
                                    ui.painter().circle_filled(
                                        r.center(),
                                        3.5,
                                        dot.gamma_multiply(alpha),
                                    );
                                    ui.label(
                                        RichText::new(&t.text)
                                            .size(12.5)
                                            .color(palette.text.gamma_multiply(alpha)),
                                    );
                                });
                            });
                    }
                });
            });
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }

    /// Find in Files dialog: query, folder, filters, background scan status/results.
    fn show_find_files_window(&mut self, ctx: &egui::Context) {
        if !self.find_files.open {
            return;
        }
        let palette = self.palette.clone();
        let mut close = true;
        let mut run = false;
        let mut browse = false;
        let mut open_match: Option<usize> = None;
        {
            let st = &mut self.find_files;
            egui::Window::new(RichText::new("Find in Files").strong())
                .open(&mut close)
                .collapsible(false)
                .resizable(true)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, -20.0))
                .default_size(vec2(760.0, 520.0))
                .frame(dialog_frame(&palette))
                .show(ctx, |ui| {
                    ui.set_width(720.0);
                    ui.spacing_mut().item_spacing = vec2(8.0, 7.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Find").size(12.0).color(palette.text_dim));
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut st.query)
                                .id_salt("fif_query")
                                .hint_text("Text or regular expression")
                                .desired_width(330.0)
                                .margin(Margin::symmetric(8, 6)),
                        );
                        if st.focus_query {
                            resp.request_focus();
                            st.focus_query = false;
                        }
                        if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            run = true;
                        }
                        if toggle_chip(ui, "Aa", st.case_sensitive, "Case sensitive", &palette) {
                            st.case_sensitive = !st.case_sensitive;
                        }
                        if toggle_chip(ui, "W", st.whole_word, "Whole word", &palette) {
                            st.whole_word = !st.whole_word;
                        }
                        if toggle_chip(ui, ".*", st.regex, "Regular expression", &palette) {
                            st.regex = !st.regex;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Folder").size(12.0).color(palette.text_dim));
                        ui.add(
                            egui::TextEdit::singleline(&mut st.folder)
                                .id_salt("fif_folder")
                                .hint_text("Folder to search")
                                .desired_width(470.0)
                                .margin(Margin::symmetric(8, 6)),
                        );
                        if icons::secondary_button(ui, "Browse…", &palette).clicked() {
                            browse = true;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Files").size(12.0).color(palette.text_dim));
                        ui.add(
                            egui::TextEdit::singleline(&mut st.include)
                                .id_salt("fif_include")
                                .hint_text(
                                    "Extensions, e.g. rs,txt,md — empty searches all text files",
                                )
                                .desired_width(558.0)
                                .margin(Margin::symmetric(8, 6)),
                        );
                    });
                    ui.horizontal(|ui| {
                        let label = if st.scanning {
                            "Searching…"
                        } else {
                            "Find All"
                        };
                        if icons::primary_button(ui, label, &palette).clicked() && !st.scanning {
                            run = true;
                        }
                        if let Some(status) = &st.status {
                            ui.add_space(6.0);
                            ui.label(RichText::new(status).size(12.0).color(palette.text_dim));
                        }
                    });
                    ui.separator();
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .max_height(330.0)
                        .show(ui, |ui| {
                            if st.results.is_empty() && !st.scanning {
                                ui.add_space(18.0);
                                ui.label(
                                    RichText::new(
                                        "No results yet — enter a search term and press Find All.",
                                    )
                                    .size(12.0)
                                    .color(palette.text_faint),
                                );
                            }
                            for (i, m) in st.results.iter().enumerate() {
                                let file = m
                                    .path
                                    .file_name()
                                    .map(|n| n.to_string_lossy().to_string())
                                    .unwrap_or_else(|| m.path.display().to_string());
                                let text = RichText::new(format!(
                                    "{file}:{}:{}   {}",
                                    m.line, m.col, m.preview
                                ))
                                .size(12.0)
                                .color(palette.text);
                                let resp = ui.selectable_label(false, text).on_hover_text(format!(
                                    "{}:{}:{}",
                                    m.path.display(),
                                    m.line,
                                    m.col
                                ));
                                if resp.clicked() {
                                    open_match = Some(i);
                                }
                            }
                        });
                });
        }
        if browse {
            if let Some(dir) = rfd::FileDialog::new()
                .set_title("Choose Folder to Search")
                .pick_folder()
            {
                self.find_files.folder = dir.to_string_lossy().to_string();
            }
        }
        if run {
            self.start_find_files(ctx);
        }
        if let Some(i) = open_match {
            self.open_find_file_match(i);
        }
        if !close {
            self.find_files.open = false;
            self.focus_stop(ctx);
        }
    }

    fn show_goto(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        let max_line = self.active_tab().map(|t| t.doc.len_lines()).unwrap_or(1);
        let palette = self.palette.clone();
        let state = self.goto.as_mut()?;
        let mut submit = false;
        let mut cancel = false;
        egui::Area::new(egui::Id::new("goto_overlay"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_TOP, vec2(0.0, 96.0))
            .show(ctx, |ui| {
                popup_frame(&palette).show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.label(
                        RichText::new("Go to Line")
                            .size(12.0)
                            .color(palette.text_dim),
                    );
                    ui.add_space(4.0);
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut state.input)
                            .id_salt("goto_input")
                            .hint_text(format!("Line number (1 – {max_line})"))
                            .desired_width(300.0)
                            .margin(Margin::symmetric(8, 6)),
                    );
                    if state.focus {
                        resp.request_focus();
                        state.focus = false;
                    }
                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        submit = true;
                    }
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        if icons::primary_button(ui, "Go", &palette).clicked() {
                            submit = true;
                        }
                        if icons::secondary_button(ui, "Cancel", &palette).clicked() {
                            cancel = true;
                        }
                    });
                });
            });
        if submit {
            self.submit_goto(ctx);
        } else if cancel {
            self.goto = None;
            self.focus_stop(ctx);
        }
        None
    }

    fn show_palette(&mut self, ctx: &egui::Context) -> Option<Cmd> {
        self.palette_ui.as_mut()?;
        let palette = self.palette.clone();
        let items = self.palette_items();
        let mut exec: Option<Cmd> = None;

        {
            let state = self.palette_ui.as_mut().unwrap();
            let filtered = Self::filtered_palette(&items, &state.query);
            if state.selected >= filtered.len() {
                state.selected = filtered.len().saturating_sub(1);
            }
            egui::Area::new(egui::Id::new("command_palette"))
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_TOP, vec2(0.0, 84.0))
                .show(ctx, |ui| {
                    popup_frame(&palette).show(ui, |ui| {
                        ui.set_width(600.0);
                        // Consume navigation keys before the text field sees them.
                        let down = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowDown));
                        let up = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::ArrowUp));
                        let enter = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                        let moved = (down || up) && !filtered.is_empty();
                        if down && !filtered.is_empty() {
                            state.selected = (state.selected + 1) % filtered.len();
                        }
                        if up && !filtered.is_empty() {
                            state.selected = (state.selected + filtered.len() - 1) % filtered.len();
                        }
                        if enter && !filtered.is_empty() {
                            exec = Some(items[filtered[state.selected]].cmd.clone());
                        }
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(24.0, 30.0), Sense::hover());
                            icons::draw_icon(
                                &ui.painter_at(r),
                                r.center(),
                                17.0,
                                Icon::Palette,
                                palette.accent,
                            );
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut state.query)
                                    .id_salt("palette_input")
                                    .hint_text("Type a command…")
                                    .desired_width(548.0)
                                    .font(FontId::proportional(15.0))
                                    .frame(egui::Frame::NONE),
                            );
                            if state.focus {
                                resp.request_focus();
                                state.focus = false;
                            }
                            if resp.changed() {
                                state.selected = 0;
                            }
                        });
                        ui.add_space(2.0);
                        ui.separator();
                        ui.add_space(2.0);
                        if filtered.is_empty() {
                            ui.add_space(12.0);
                            ui.label(
                                RichText::new("No matching commands")
                                    .size(13.0)
                                    .color(palette.text_dim),
                            );
                            ui.add_space(12.0);
                        } else {
                            egui::ScrollArea::vertical()
                                .id_salt("palette_list")
                                .max_height(360.0)
                                .auto_shrink([false, false])
                                .show(ui, |ui| {
                                    ui.spacing_mut().item_spacing.y = 1.0;
                                    for (vis_idx, &item_idx) in filtered.iter().enumerate() {
                                        let it = &items[item_idx];
                                        let selected = vis_idx == state.selected;
                                        let (rect, resp) = ui.allocate_exact_size(
                                            vec2(ui.available_width(), 30.0),
                                            Sense::click(),
                                        );
                                        let hovered = resp.hovered();
                                        let painter = ui.painter_at(rect);
                                        if selected {
                                            painter.rect_filled(rect, 6.0, palette.accent_soft);
                                            painter.rect_filled(
                                                Rect::from_min_size(
                                                    rect.min,
                                                    vec2(2.5, rect.height()),
                                                ),
                                                1.5,
                                                palette.accent,
                                            );
                                            if moved {
                                                ui.scroll_to_rect(rect, None);
                                            }
                                        } else if hovered {
                                            painter.rect_filled(rect, 6.0, palette.hover);
                                        }
                                        let title_color = if selected {
                                            palette.text
                                        } else {
                                            palette.text_dim
                                        };
                                        painter.text(
                                            pos2(rect.left() + 12.0, rect.center().y),
                                            Align2::LEFT_CENTER,
                                            format!("{}: {}", it.category, it.title),
                                            FontId::proportional(13.0),
                                            title_color,
                                        );
                                        if !it.hint.is_empty() {
                                            painter.text(
                                                pos2(rect.right() - 12.0, rect.center().y),
                                                Align2::RIGHT_CENTER,
                                                &it.hint,
                                                FontId::new(11.5, FontFamily::Proportional),
                                                palette.text_faint,
                                            );
                                        }
                                        if resp.clicked() {
                                            exec = Some(it.cmd.clone());
                                        }
                                    }
                                });
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 14.0;
                            palette_hint(ui, "↑↓", "Navigate", &palette);
                            palette_hint(ui, "Enter", "Run command", &palette);
                            palette_hint(ui, "Esc", "Close", &palette);
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(format!("{} commands", items.len()))
                                        .size(11.0)
                                        .color(palette.text_faint),
                                );
                            });
                        });
                    });
                });
        }

        if let Some(cmd) = exec {
            self.palette_ui = None;
            self.focus_stop(ctx);
            return Some(cmd);
        }
        None
    }

    fn show_close_confirm(&mut self, ctx: &egui::Context) {
        let Some(target) = self.close_confirm.clone() else {
            return;
        };
        let palette = self.palette.clone();
        let names: Vec<String> = match &target {
            CloseTarget::Tab(i) => self
                .tabs
                .get(*i)
                .map(|t| vec![t.doc.display_name.clone()])
                .unwrap_or_default(),
            _ => self
                .tabs
                .iter()
                .filter(|t| t.is_dirty())
                .map(|t| t.doc.display_name.clone())
                .collect(),
        };
        let title = match target {
            CloseTarget::Quit => "Quit RS Editor",
            CloseTarget::Tab(_) => "Close Document",
            CloseTarget::All => "Close All Documents",
        };
        let mut action: Option<u8> = None;
        let mut open = true;
        egui::Window::new(RichText::new(title).strong())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_width(430.0)
            .frame(dialog_frame(&palette))
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 7.0);
                ui.label(
                    RichText::new("The following documents have unsaved changes:")
                        .size(13.0)
                        .color(palette.text_dim),
                );
                for n in names.iter().take(8) {
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
                        icons::draw_icon(
                            &ui.painter_at(r),
                            r.center(),
                            15.0,
                            Icon::File,
                            palette.warning,
                        );
                        ui.label(RichText::new(n).size(13.0).color(palette.text));
                    });
                }
                if names.len() > 8 {
                    ui.label(
                        RichText::new(format!("… and {} more", names.len() - 8))
                            .size(12.0)
                            .color(palette.text_faint),
                    );
                }
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Do you want to save your changes before closing?")
                        .size(13.0)
                        .color(palette.text_dim),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if icons::primary_button(ui, "Save", &palette).clicked() {
                        action = Some(1);
                    }
                    if icons::secondary_button(ui, "Don't Save", &palette).clicked() {
                        action = Some(2);
                    }
                    if icons::secondary_button(ui, "Cancel", &palette).clicked() {
                        action = Some(3);
                    }
                });
            });
        if !open && action.is_none() {
            action = Some(3);
        }
        match action {
            Some(1) => self.confirm_save_and_close(),
            Some(2) => self.confirm_discard_and_close(),
            Some(3) => {
                self.close_confirm = None;
                self.focus_stop(ctx);
            }
            _ => {}
        }
    }

    fn show_modals(&mut self, ctx: &egui::Context) {
        match self.modal {
            Modal::None => {}
            Modal::Settings => self.show_settings_window(ctx),
            Modal::Shortcuts => self.show_shortcuts_window(ctx),
            Modal::About => self.show_about_window(ctx),
        }
    }

    fn show_settings_window(&mut self, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let mut open = true;
        let running_renderer = self.renderer;
        let renderer_info = self.renderer_info.clone();
        let fonts = self.fonts.clone();
        let mut pending_cmds: Vec<Cmd> = Vec::new();
        let mut changed = false;
        {
            let settings = &mut self.settings;
            egui::Window::new(RichText::new("Settings").strong())
                .open(&mut open)
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
                .default_size(vec2(560.0, 680.0))
                .frame(dialog_frame(&palette))
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(610.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            section_title(ui, "Appearance", &palette);
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                                for p in Palette::ALL.iter() {
                                    if palette_chip(ui, p, settings.theme == p.name) {
                                        settings.theme = p.name.to_string();
                                        changed = true;
                                    }
                                }
                            });
                            ui.add_space(12.0);

                            section_title(ui, "Editor", &palette);
                            egui::Grid::new("settings_editor_grid")
                                .num_columns(2)
                                .spacing([20.0, 10.0])
                                .show(ui, |ui| {
                                    ui.label("Font size");
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut settings.font_size, 9.0..=36.0)
                                                .step_by(0.5)
                                                .show_value(true),
                                        )
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    ui.end_row();
                                    ui.label("Tab width");
                                    if ui
                                        .add(egui::Slider::new(&mut settings.tab_width, 2..=8))
                                        .changed()
                                    {
                                        changed = true;
                                    }
                                    ui.end_row();
                                });
                            ui.add_space(6.0);
                            changed |= ui.checkbox(&mut settings.word_wrap, "Word wrap long lines").changed();
                            changed |= ui
                                .checkbox(&mut settings.highlight_current_line, "Highlight the current line")
                                .changed();
                            changed |= ui
                                .checkbox(&mut settings.show_whitespace, "Show whitespace characters  (·  →  ¶)")
                                .changed();
                            changed |= ui.checkbox(&mut settings.show_minimap, "Show minimap").changed();
                            changed |= ui.checkbox(&mut settings.auto_indent, "Auto-indent on new line").changed();
                            changed |= ui
                                .checkbox(&mut settings.insert_spaces, "Insert spaces instead of tabs")
                                .changed();
                            changed |= ui
                                .checkbox(&mut settings.trim_on_save, "Trim trailing whitespace on save")
                                .changed();
                            ui.add_space(12.0);

                            section_title(ui, "Window", &palette);
                            changed |= ui
                                .checkbox(&mut settings.rounded_corners, "Rounded window corners")
                                .on_hover_text(
                                    "DWM rounding on Windows 11; transparent composited corners with the GPU backend on Wayland, X11 and macOS",
                                )
                                .changed();
                            ui.horizontal(|ui| {
                                ui.label("Title bar buttons");
                                changed |= ui
                                    .add(
                                        egui::TextEdit::singleline(&mut settings.button_layout)
                                            .id_salt("settings_button_layout")
                                            .hint_text("auto")
                                            .desired_width(230.0)
                                            .margin(Margin::symmetric(8, 5)),
                                    )
                                    .on_hover_text(
                                        "auto follows the desktop (GNOME button-layout on Linux); or an explicit layout such as right-side minimize,maximize,close or left-side close,minimize,maximize:",
                                    )
                                    .changed();
                            });
                            ui.label(
                                RichText::new(
                                    "Title bar is drawn by the app on every platform. 'auto' reads GNOME's button-layout on Wayland/X11; restart after changing desktop settings.",
                                )
                                .size(11.5)
                                .color(palette.text_dim),
                            );
                            ui.add_space(12.0);

                            section_title(ui, "Rendering", &palette);
                            changed |= ui
                                .radio_value(
                                    &mut settings.renderer,
                                    RendererKind::Gpu,
                                    "GPU accelerated — wgpu (Vulkan / Metal / DirectX 12)",
                                )
                                .changed();
                            changed |= ui
                                .radio_value(
                                    &mut settings.renderer,
                                    RendererKind::Cpu,
                                    "CPU software rasterizer — no GPU required (softbuffer)",
                                )
                                .changed();
                            ui.add_space(3.0);
                            ui.label(
                                RichText::new(format!(
                                    "Running now: {} · {}",
                                    running_renderer.label(),
                                    renderer_info
                                ))
                                .size(11.5)
                                .color(palette.text_dim),
                            );
                            if settings.renderer != running_renderer {
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new("Renderer changed — restart to apply.")
                                            .size(12.5)
                                            .color(palette.warning),
                                    );
                                    if icons::primary_button(ui, "Restart Now", &palette).clicked() {
                                        pending_cmds.push(Cmd::RestartApp);
                                    }
                                });
                            }
                            ui.add_space(12.0);

                            section_title(ui, "Fonts", &palette);
                            ui.label(
                                RichText::new(format!(
                                    "UI: {}   ·   Mono: {}   ·   CJK: {}",
                                    fonts.ui.as_deref().unwrap_or("built-in"),
                                    fonts.mono.as_deref().unwrap_or("built-in"),
                                    fonts.cjk.as_deref().unwrap_or("built-in"),
                                ))
                                .size(11.5)
                                .color(palette.text_dim),
                            );
                        });
                });
        }
        if changed {
            self.persist();
        }
        if self.settings.theme != self.palette.name {
            self.palette = Palette::by_name(&self.settings.theme);
        }
        if !open {
            self.modal = Modal::None;
            self.focus_stop(ctx);
        }
        for c in pending_cmds {
            self.execute(c, ctx);
        }
    }

    fn show_shortcuts_window(&mut self, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let mut open = true;
        egui::Window::new(RichText::new("Keyboard Shortcuts").strong())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_size(vec2(560.0, 640.0))
            .frame(dialog_frame(&palette))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(580.0)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Grid::new("shortcuts_grid")
                            .num_columns(2)
                            .spacing([26.0, 9.0])
                            .striped(false)
                            .show(ui, |ui| {
                                for (keys, desc) in SHORTCUTS {
                                    let (rect, _) =
                                        ui.allocate_exact_size(vec2(190.0, 22.0), Sense::hover());
                                    let painter = ui.painter_at(rect);
                                    let galley = painter.layout_no_wrap(
                                        keys.to_string(),
                                        FontId::new(12.0, FontFamily::Monospace),
                                        palette.accent,
                                    );
                                    let w = galley.size().x + 14.0;
                                    painter.rect_filled(
                                        Rect::from_min_size(rect.min, vec2(w.min(190.0), 22.0)),
                                        5.0,
                                        palette.panel_bg,
                                    );
                                    painter.rect_stroke(
                                        Rect::from_min_size(rect.min, vec2(w.min(190.0), 22.0)),
                                        5.0,
                                        Stroke::new(1.0, palette.border),
                                        StrokeKind::Middle,
                                    );
                                    painter.galley(
                                        pos2(
                                            rect.left() + 7.0,
                                            rect.center().y - galley.size().y * 0.5,
                                        ),
                                        galley,
                                        palette.accent,
                                    );
                                    ui.label(RichText::new(*desc).size(13.0).color(palette.text));
                                    ui.end_row();
                                }
                            });
                    });
            });
        if !open {
            self.modal = Modal::None;
            self.focus_stop(ctx);
        }
    }

    fn show_about_window(&mut self, ctx: &egui::Context) {
        let palette = self.palette.clone();
        let mut open = true;
        let renderer_info = self.renderer_info.clone();
        let fonts = self.fonts.clone();
        egui::Window::new(RichText::new("About RS Editor").strong())
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, vec2(0.0, 0.0))
            .default_width(500.0)
            .frame(dialog_frame(&palette))
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(46.0, 46.0), Sense::hover());
                    draw_logo(ui.painter_at(r), r, &palette);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(APP_NAME).size(20.0).strong().color(palette.text));
                        ui.label(
                            RichText::new(format!("Version {APP_VERSION}"))
                                .size(12.0)
                                .color(palette.text_dim),
                        );
                    });
                });
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "A fast, modern, native text editor with desktop-class power features. \
                         Written in Rust with a custom immediate-mode UI — no web technology, no Electron.",
                    )
                    .size(13.0)
                    .color(palette.text_dim),
                );
                ui.add_space(10.0);
                section_title(ui, "Highlights", &palette);
                for line in [
                    "• Multi-tab editing with a rope-backed buffer and unlimited undo / redo",
                    "• Syntax highlighting for 70+ languages (syntect), minimap and line numbers",
                    "• Find & replace with case, whole-word and full regular-expression modes",
                    "• Command palette, go-to-line, line operations, comment toggling, word wrap",
                    "• Dual rendering backends: GPU-accelerated wgpu and a pure CPU rasterizer",
                    "• Native windowing via winit; runs on Windows, macOS and Linux",
                ] {
                    ui.label(RichText::new(line).size(12.5).color(palette.text));
                }
                ui.add_space(10.0);
                section_title(ui, "Runtime", &palette);
                ui.label(
                    RichText::new(format!("Renderer: {}", renderer_info))
                        .size(12.0)
                        .color(palette.text_dim),
                );
                ui.label(
                    RichText::new(format!(
                        "Fonts — UI: {}, Mono: {}, CJK: {}",
                        fonts.ui.as_deref().unwrap_or("built-in"),
                        fonts.mono.as_deref().unwrap_or("built-in"),
                        fonts.cjk.as_deref().unwrap_or("built-in"),
                    ))
                    .size(12.0)
                    .color(palette.text_dim),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Built with egui · epaint · winit · wgpu · softbuffer · ropey · syntect · rfd",
                    )
                    .size(11.5)
                    .color(palette.text_faint),
                );
            });
        if !open {
            self.modal = Modal::None;
            self.focus_stop(ctx);
        }
    }
}

// ---------------------------------------------------------------------------
// Drawing helpers
// ---------------------------------------------------------------------------

fn draw_logo(painter: egui::Painter, rect: Rect, palette: &Palette) {
    let side = rect.width().min(rect.height());
    let r = Rect::from_center_size(rect.center(), vec2(side, side));
    painter.rect_filled(r, side * 0.24, palette.accent);
    let inner = Rect::from_center_size(rect.center(), vec2(side * 0.72, side * 0.72));
    icons::draw_icon(
        &painter,
        inner.center(),
        side * 0.66,
        Icon::NewFile,
        palette.accent_text,
    );
}

/// Height of the self-drawn title bar in logical points.
const TITLEBAR_H: f32 = 38.0;
/// Width of one window control button in the title bar.
const WINDOW_BTN_W: f32 = 46.0;
/// Corner radius of the window in logical points.
const CORNER_RADIUS: f32 = 10.0;

/// Draw one window control (minimize / maximize-restore / close) in the title bar.
/// Returns true when it was clicked. `round_left` / `round_right` keep the hover
/// background inside the rounded top corners of the window.
#[allow(clippy::too_many_arguments)]
fn paint_window_button(
    ui: &Ui,
    rect: Rect,
    kind: crate::core::window_chrome::WindowButton,
    maximized: bool,
    palette: &Palette,
    round_left: bool,
    round_right: bool,
    radius: u8,
) -> bool {
    use crate::core::window_chrome::WindowButton;
    let id = egui::Id::new((
        "window_button",
        match kind {
            WindowButton::Minimize => 0u8,
            WindowButton::Maximize => 1,
            WindowButton::Close => 2,
        },
    ));
    let resp = ui.interact(rect, id, Sense::click());
    let hovered = resp.hovered();
    let pressed = resp.is_pointer_button_down_on();
    if hovered || pressed {
        let bg = match kind {
            WindowButton::Close => {
                if pressed {
                    Color32::from_rgb(0xC4, 0x1E, 0x2B)
                } else {
                    Color32::from_rgb(0xE8, 0x11, 0x23)
                }
            }
            _ => {
                if pressed {
                    palette.pressed
                } else {
                    palette.hover
                }
            }
        };
        let cr = CornerRadius {
            nw: if round_left { radius } else { 0 },
            ne: if round_right { radius } else { 0 },
            sw: 0,
            se: 0,
        };
        ui.painter().rect_filled(rect, cr, bg);
    }
    let is_close_hover = kind == WindowButton::Close && (hovered || pressed);
    let fg = if is_close_hover {
        Color32::WHITE
    } else {
        palette.text_dim
    };
    let paint = ui.painter_at(rect);
    let c = rect.center();
    let stroke = Stroke::new(1.25, fg);
    match kind {
        WindowButton::Minimize => {
            paint.line_segment(
                [pos2(c.x - 5.0, c.y + 0.5), pos2(c.x + 5.0, c.y + 0.5)],
                stroke,
            );
        }
        WindowButton::Maximize => {
            if maximized {
                // Restore glyph: two overlapping windows.
                let back = Rect::from_min_size(pos2(c.x - 4.0, c.y - 5.0), vec2(7.5, 7.0));
                paint.rect_stroke(back, 1.0, stroke, StrokeKind::Middle);
                let front = Rect::from_min_size(pos2(c.x - 1.5, c.y - 2.0), vec2(7.5, 7.0));
                paint.rect_filled(front, 1.0, palette.panel_bg);
                paint.rect_stroke(front, 1.0, stroke, StrokeKind::Middle);
            } else {
                let r = Rect::from_min_size(pos2(c.x - 5.0, c.y - 5.0), vec2(10.0, 10.0));
                paint.rect_stroke(r, 1.0, stroke, StrokeKind::Middle);
            }
        }
        WindowButton::Close => {
            paint.line_segment(
                [pos2(c.x - 4.5, c.y - 4.5), pos2(c.x + 4.5, c.y + 4.5)],
                stroke,
            );
            paint.line_segment(
                [pos2(c.x + 4.5, c.y - 4.5), pos2(c.x - 4.5, c.y + 4.5)],
                stroke,
            );
        }
    }
    let tip = match kind {
        WindowButton::Minimize => "Minimize".to_string(),
        WindowButton::Maximize => {
            if maximized {
                "Restore".to_string()
            } else {
                "Maximize".to_string()
            }
        }
        WindowButton::Close => "Close".to_string(),
    };
    let resp = resp.on_hover_text(tip);
    let _ = resp;
    resp.clicked()
}

fn popup_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel_alt)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(12.0)
        .inner_margin(Margin::same(10))
        .shadow(Shadow {
            offset: [0, 10],
            blur: 34,
            spread: 0,
            color: Color32::from_black_alpha(if palette.dark { 130 } else { 40 }),
        })
}

fn dialog_frame(palette: &Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.panel_alt)
        .stroke(Stroke::new(1.0, palette.border_strong))
        .corner_radius(12.0)
        .inner_margin(Margin::same(18))
        .shadow(Shadow {
            offset: [0, 12],
            blur: 40,
            spread: 0,
            color: Color32::from_black_alpha(if palette.dark { 150 } else { 50 }),
        })
}

fn section_title(ui: &mut Ui, text: &str, palette: &Palette) {
    ui.label(
        RichText::new(text.to_uppercase())
            .size(11.0)
            .strong()
            .color(palette.text_dim),
    );
    ui.add_space(2.0);
}

fn menu_btn(ui: &mut Ui, label: &str, shortcut: &str, enabled: bool) -> bool {
    let mut button = egui::Button::new(label);
    if !shortcut.is_empty() {
        button = button.shortcut_text(shortcut);
    }
    ui.add_enabled(enabled, button).clicked()
}

fn toolbar_sep(ui: &mut Ui, palette: &Palette) {
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(1.0, 20.0), Sense::hover());
    ui.painter()
        .rect_filled(rect.shrink2(vec2(0.0, 2.0)), 0.0, palette.border);
    ui.add_space(4.0);
}

fn status_text(ui: &mut Ui, text: &str, color: Color32) -> egui::Response {
    ui.add(egui::Label::new(RichText::new(text).size(12.0).color(color)).selectable(false))
}

fn short_backend(info: &str) -> String {
    let last = info.rsplit(" · ").next().unwrap_or(info);
    let short: String = last.chars().take(26).collect();
    if short.chars().count() < last.chars().count() {
        format!("{short}…")
    } else {
        short
    }
}

fn shorten_path(path: &str, max_chars: usize) -> String {
    if path.chars().count() <= max_chars {
        return path.to_string();
    }
    let skip = path.chars().count() - max_chars + 1;
    format!("…{}", path.chars().skip(skip).collect::<String>())
}

fn toggle_chip(ui: &mut Ui, label: &str, active: bool, tooltip: &str, palette: &Palette) -> bool {
    let text_color = if active {
        palette.accent
    } else {
        palette.text_dim
    };
    let fill = if active {
        palette.accent.gamma_multiply(0.18)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if active {
        Stroke::new(1.0, palette.accent.gamma_multiply(0.75))
    } else {
        Stroke::new(1.0, palette.border)
    };
    let button = egui::Button::new(
        RichText::new(label)
            .size(12.0)
            .font(FontId::new(12.0, FontFamily::Monospace))
            .color(text_color),
    )
    .fill(fill)
    .stroke(stroke)
    .corner_radius(6.0)
    .min_size(vec2(32.0, 26.0));
    ui.add(button).on_hover_text(tooltip).clicked()
}

fn palette_hint(ui: &mut Ui, key: &str, desc: &str, palette: &Palette) {
    ui.label(
        RichText::new(key)
            .size(11.0)
            .font(FontId::new(11.0, FontFamily::Monospace))
            .color(palette.text_dim)
            .background_color(palette.panel_bg),
    );
    ui.label(RichText::new(desc).size(11.0).color(palette.text_faint));
}

fn palette_chip(ui: &mut Ui, p: &Palette, selected: bool) -> bool {
    let text_color = if selected { p.accent_text } else { p.text };
    let fill = if selected { p.accent } else { p.panel_bg };
    let stroke = if selected {
        Stroke::new(1.0, p.accent)
    } else {
        Stroke::new(1.0, p.border)
    };
    let button = egui::Button::new(RichText::new(p.name).size(12.5).color(text_color))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(7.0)
        .min_size(vec2(92.0, 28.0));
    ui.add(button).clicked()
}

struct TabClick {
    clicked: bool,
    close: bool,
    middle: bool,
}

fn draw_tab(ui: &mut Ui, palette: &Palette, title: &str, dirty: bool, active: bool) -> TabClick {
    let font = FontId::new(12.8, FontFamily::Proportional);
    let text_color = if active {
        palette.text
    } else {
        palette.text_dim
    };
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_string(), font, text_color);
    let text_w = galley.size().x.min(168.0);
    let w = (13.0 + text_w + 12.0 + 24.0).clamp(104.0, 224.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 30.0), Sense::click());
    let hovered = resp.hovered();
    let painter = ui.painter_at(rect);
    let bg = if active {
        palette.tab_active_bg
    } else if hovered {
        palette.hover
    } else {
        Color32::TRANSPARENT
    };
    let cr = CornerRadius {
        nw: 8,
        ne: 8,
        sw: 0,
        se: 0,
    };
    if bg != Color32::TRANSPARENT {
        painter.rect_filled(
            Rect::from_min_max(rect.min, pos2(rect.max.x, rect.bottom() + 10.0)),
            cr,
            bg,
        );
    }
    if active {
        painter.rect_filled(
            Rect::from_min_max(
                pos2(rect.left() + 7.0, rect.top()),
                pos2(rect.max.x - 7.0, rect.top() + 2.0),
            ),
            1.0,
            palette.accent,
        );
    }
    let text_clip = Rect::from_min_max(
        pos2(rect.left() + 13.0, rect.top()),
        pos2(rect.right() - 32.0, rect.bottom()),
    );
    let tp = ui.painter_at(text_clip);
    tp.galley(
        pos2(rect.left() + 13.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );

    let close_rect =
        Rect::from_center_size(pos2(rect.right() - 16.0, rect.center().y), vec2(18.0, 18.0));
    let pointer = ui.input(|i| i.pointer.interact_pos());
    let over_close = hovered && pointer.map(|p| close_rect.contains(p)).unwrap_or(false);
    if over_close {
        painter.rect_filled(close_rect, 4.0, palette.hover);
        icons::draw_icon(
            &painter,
            close_rect.center(),
            12.0,
            Icon::Close,
            palette.text,
        );
    } else if dirty {
        painter.circle_filled(
            pos2(rect.right() - 16.0, rect.center().y),
            3.6,
            if active {
                palette.accent
            } else {
                palette.text_dim
            },
        );
    } else if hovered {
        icons::draw_icon(
            &painter,
            close_rect.center(),
            12.0,
            Icon::Close,
            palette.text_dim,
        );
    }
    let clicked = resp.clicked();
    let close = clicked && over_close;
    let middle = hovered && ui.input(|i| i.pointer.button_clicked(PointerButton::Middle));
    TabClick {
        clicked: clicked && !close,
        close,
        middle,
    }
}

fn editor_row(
    ui: &mut Ui,
    palette: &Palette,
    title: &str,
    dirty: bool,
    active: bool,
) -> egui::Response {
    let w = (ui.available_width() - 2.0).max(60.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    let painter = ui.painter_at(rect);
    if active {
        painter.rect_filled(rect, 5.0, palette.accent_soft);
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, palette.hover);
    }
    icons::draw_icon(
        &painter,
        pos2(rect.left() + 12.0, rect.center().y),
        14.0,
        Icon::File,
        if active {
            palette.accent
        } else {
            palette.text_faint
        },
    );
    painter.text(
        pos2(rect.left() + 24.0, rect.center().y),
        Align2::LEFT_CENTER,
        title,
        FontId::proportional(12.8),
        if active {
            palette.text
        } else {
            palette.text_dim
        },
    );
    if dirty {
        painter.circle_filled(
            pos2(rect.right() - 12.0, rect.center().y),
            3.4,
            palette.accent,
        );
    }
    resp
}

#[allow(clippy::too_many_arguments)]
fn tree_dir(
    ui: &mut Ui,
    dir: &Path,
    depth: usize,
    cache: &mut HashMap<PathBuf, Vec<FsEntry>>,
    expanded: &mut HashSet<PathBuf>,
    filter: &str,
    active_path: Option<&Path>,
    pending: &mut Vec<Cmd>,
    palette: &Palette,
) {
    if depth > 8 {
        return;
    }
    let entries = cache
        .entry(dir.to_path_buf())
        .or_insert_with(|| read_dir_sorted(dir))
        .clone();
    let filter_lower = filter.trim().to_lowercase();
    for e in entries {
        if !filter_lower.is_empty() && !e.name.to_lowercase().contains(&filter_lower) {
            continue;
        }
        if e.is_dir {
            let is_open = expanded.contains(&e.path);
            let resp = dir_row(ui, depth, &e.name, true, is_open, false, palette);
            if resp.clicked() {
                if is_open {
                    expanded.remove(&e.path);
                } else {
                    expanded.insert(e.path.clone());
                }
            }
            if is_open {
                tree_dir(
                    ui,
                    &e.path,
                    depth + 1,
                    cache,
                    expanded,
                    filter,
                    active_path,
                    pending,
                    palette,
                );
            }
        } else {
            let selected = active_path.map(|p| p == e.path.as_path()).unwrap_or(false);
            let resp = dir_row(ui, depth, &e.name, false, false, selected, palette);
            if resp.clicked() {
                pending.push(Cmd::OpenPath(e.path.clone()));
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn dir_row(
    ui: &mut Ui,
    depth: usize,
    name: &str,
    is_dir: bool,
    is_open: bool,
    selected: bool,
    palette: &Palette,
) -> egui::Response {
    let w = (ui.available_width() - 2.0).max(60.0);
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 22.0), Sense::click());
    let painter = ui.painter_at(rect);
    if selected {
        painter.rect_filled(rect, 5.0, palette.accent_soft);
    } else if resp.hovered() {
        painter.rect_filled(rect, 5.0, palette.hover);
    }
    let indent = 4.0 + depth as f32 * 12.0;
    let cy = rect.center().y;
    let text_color = if selected || resp.hovered() {
        palette.text
    } else {
        palette.text_dim
    };
    if is_dir {
        let c = pos2(rect.left() + indent + 4.0, cy);
        let pts = if is_open {
            vec![
                pos2(c.x - 3.4, c.y - 1.8),
                pos2(c.x, c.y + 1.8),
                pos2(c.x + 3.4, c.y - 1.8),
            ]
        } else {
            vec![
                pos2(c.x - 1.8, c.y - 3.4),
                pos2(c.x + 1.8, c.y),
                pos2(c.x - 1.8, c.y + 3.4),
            ]
        };
        painter.add(egui::Shape::line(pts, Stroke::new(1.3, palette.text_faint)));
        icons::draw_icon(
            &painter,
            pos2(rect.left() + indent + 16.0, cy),
            14.0,
            Icon::Folder,
            if is_open {
                palette.accent
            } else {
                palette.text_dim
            },
        );
    } else {
        icons::draw_icon(
            &painter,
            pos2(rect.left() + indent + 16.0, cy),
            14.0,
            Icon::File,
            palette.text_faint,
        );
    }
    painter.text(
        pos2(rect.left() + indent + 27.0, cy),
        Align2::LEFT_CENTER,
        name,
        FontId::proportional(12.8),
        text_color,
    );
    resp
}

fn draw_welcome(ui: &mut Ui, palette: &Palette, recent: &[PathBuf], pending: &mut Vec<Cmd>) {
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.add_space(54.0);
            let (logo_rect, _) = ui.allocate_exact_size(vec2(76.0, 76.0), Sense::hover());
            draw_logo(ui.painter_at(logo_rect), logo_rect, palette);
            ui.add_space(12.0);
            ui.label(RichText::new(APP_NAME).size(34.0).strong().color(palette.text));
            ui.add_space(4.0);
            ui.label(
                RichText::new("Fast, modern, native text editing — GPU accelerated or pure CPU, zero web tech.")
                    .size(14.0)
                    .color(palette.text_dim),
            );
            ui.add_space(24.0);
        });

        // Action buttons, centred.
        let btn_total = 426.0;
        let pad = ((ui.available_width() - btn_total) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.spacing_mut().item_spacing.x = 10.0;
            if icons::primary_button(ui, "  New File  ", palette).clicked() {
                pending.push(Cmd::NewFile);
            }
            if icons::secondary_button(ui, "  Open File…  ", palette).clicked() {
                pending.push(Cmd::OpenDialog);
            }
            if icons::secondary_button(ui, "  Open Folder…  ", palette).clicked() {
                pending.push(Cmd::OpenFolderDialog);
            }
        });
        ui.add_space(34.0);

        // Feature cards.
        let cards: [(&str, Icon, &str, &str); 3] = [
            (
                "Dual Renderer",
                Icon::Minimap,
                "GPU or CPU",
                "Hardware-accelerated wgpu or pure software rasterizer — switch any time.",
            ),
            (
                "Power Editing",
                Icon::Find,
                "Find & Replace",
                "Literal, whole-word, case-sensitive and full regex modes with live counts.",
            ),
            (
                "For Developers",
                Icon::Palette,
                "70+ Languages",
                "Syntax highlighting, line numbers, minimap, command palette and more.",
            ),
        ];
        let card_w = 212.0;
        let card_gap = 12.0;
        let total = cards.len() as f32 * card_w + (cards.len() - 1) as f32 * card_gap;
        let pad = ((ui.available_width() - total) * 0.5).max(0.0);
        ui.horizontal(|ui| {
            ui.add_space(pad);
            ui.spacing_mut().item_spacing.x = card_gap;
            for (title, icon, sub, desc) in cards {
                egui::Frame::new()
                    .fill(palette.panel_bg)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(12.0)
                    .inner_margin(Margin::same(14))
                    .show(ui, |ui| {
                        ui.set_width(card_w - 28.0);
                        ui.set_min_height(112.0);
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                let (r, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
                                ui.painter().rect_filled(r, 8.0, palette.accent_soft);
                                icons::draw_icon(&ui.painter_at(r), r.center(), 18.0, icon, palette.accent);
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    ui.label(RichText::new(title).size(13.0).strong().color(palette.text));
                                    ui.label(RichText::new(sub).size(11.5).color(palette.accent));
                                });
                            });
                            ui.add_space(8.0);
                            ui.label(RichText::new(desc).size(12.0).color(palette.text_dim));
                        });
                    });
            }
            ui.add_space(8.0);
        });

        // Recent files.
        if !recent.is_empty() {
            ui.add_space(34.0);
            let w = 620.0;
            let pad = ((ui.available_width() - w) * 0.5).max(0.0);
            ui.horizontal(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(w);
                    ui.label(RichText::new("RECENT FILES").size(11.0).strong().color(palette.text_dim));
                    ui.add_space(6.0);
                    for p in recent {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| p.display().to_string());
                        let dir = p
                            .parent()
                            .map(|d| d.display().to_string())
                            .unwrap_or_default();
                        let (rect, resp) = ui.allocate_exact_size(vec2(w, 34.0), Sense::click());
                        let painter = ui.painter_at(rect);
                        if resp.hovered() {
                            painter.rect_filled(rect, 8.0, palette.hover);
                        }
                        icons::draw_icon(
                            &painter,
                            pos2(rect.left() + 18.0, rect.center().y),
                            17.0,
                            Icon::File,
                            palette.accent,
                        );
                        painter.text(
                            pos2(rect.left() + 36.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            name,
                            FontId::proportional(13.5),
                            palette.text,
                        );
                        painter.text(
                            pos2(rect.right() - 12.0, rect.center().y),
                            Align2::RIGHT_CENTER,
                            shorten_path(&dir, 56),
                            FontId::proportional(11.5),
                            palette.text_faint,
                        );
                        if resp.clicked() {
                            pending.push(Cmd::OpenPath(p.clone()));
                        }
                    }
                });
            });
        }

        ui.add_space(36.0);
        ui.vertical_centered(|ui| {
            ui.label(
                RichText::new("Ctrl+Shift+P  Command Palette   ·   Ctrl+F  Find   ·   Ctrl+,  Settings   ·   F1  Shortcuts")
                    .size(11.5)
                    .color(palette.text_faint),
            );
            ui.add_space(16.0);
        });
    });
}
