//! Markdown parsing and rendering for the preview pane.
//!
//! The preview is a pure view of the active document: [`parse_markdown`] turns the
//! Markdown source into a small block/inline tree with `pulldown-cmark`, and
//! [`show_blocks`] paints that tree with egui widgets using the active [`Palette`],
//! so it follows the theme (light/dark), font size and accent colour automatically.

use crate::core::theme::Palette;
use egui::{
    Color32, FontFamily, FontId, Frame, Label, Margin, RichText, ScrollArea, Sense, Stroke, Ui,
    pos2, vec2,
};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser as CmParser, Tag, TagEnd};

// ---------------------------------------------------------------------------
// Document model
// ---------------------------------------------------------------------------

/// One inline element of a Markdown paragraph / heading / table cell.
#[derive(Clone, Debug, PartialEq)]
pub enum Inline {
    Text(String),
    Code(String),
    Strong(Vec<Inline>),
    Emphasis(Vec<Inline>),
    Strike(Vec<Inline>),
    Link { dest: String, children: Vec<Inline> },
    Image { dest: String, alt: String },
    SoftBreak,
    HardBreak,
    Task(bool),
}

/// One block element of a Markdown document.
#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading {
        level: u8,
        content: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    Code {
        lang: String,
        text: String,
    },
    Quote(Vec<Block>),
    List {
        ordered: bool,
        start: u64,
        items: Vec<Vec<Block>>,
    },
    Rule,
    Table {
        headers: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
        aligns: Vec<Alignment>,
    },
    Html(String),
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stop {
    None,
    Top,
    Paragraph,
    Heading,
    CodeBlock,
    Quote,
    Item,
    List,
    Table,
    TableHead,
    TableRow,
    TableCell,
    HtmlBlock,
    Footnote,
    Emphasis,
    Strong,
    Strike,
    Link,
    Image,
    Other,
}

fn stop_of(end: &TagEnd) -> Stop {
    match end {
        TagEnd::Paragraph => Stop::Paragraph,
        TagEnd::Heading(_) => Stop::Heading,
        TagEnd::CodeBlock => Stop::CodeBlock,
        TagEnd::BlockQuote(_) => Stop::Quote,
        TagEnd::Item => Stop::Item,
        TagEnd::List(_) => Stop::List,
        TagEnd::Table => Stop::Table,
        TagEnd::TableHead => Stop::TableHead,
        TagEnd::TableRow => Stop::TableRow,
        TagEnd::TableCell => Stop::TableCell,
        TagEnd::HtmlBlock => Stop::HtmlBlock,
        TagEnd::FootnoteDefinition => Stop::Footnote,
        TagEnd::Emphasis => Stop::Emphasis,
        TagEnd::Strong => Stop::Strong,
        TagEnd::Strikethrough => Stop::Strike,
        TagEnd::Link => Stop::Link,
        TagEnd::Image => Stop::Image,
        _ => Stop::Other,
    }
}

/// Parse Markdown source into a block tree (GFM tables, strikethrough, task lists and
/// footnotes enabled).
pub fn parse_markdown(text: &str) -> Vec<Block> {
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    opts.insert(Options::ENABLE_TASKLISTS);
    opts.insert(Options::ENABLE_FOOTNOTES);
    let events: Vec<Event> = CmParser::new_ext(text, opts).collect();
    let mut i = 0usize;
    parse_blocks(&events, &mut i, Stop::Top)
}

fn push_text(out: &mut Vec<Inline>, t: &str) {
    if t.is_empty() {
        return;
    }
    if let Some(Inline::Text(s)) = out.last_mut() {
        s.push_str(t);
    } else {
        out.push(Inline::Text(t.to_string()));
    }
}

fn parse_blocks(ev: &[Event], i: &mut usize, stop: Stop) -> Vec<Block> {
    let mut out = Vec::new();
    while *i < ev.len() {
        match &ev[*i] {
            Event::End(end) => {
                let k = stop_of(end);
                *i += 1;
                if k == stop || stop == Stop::Top {
                    break;
                }
            }
            Event::Start(tag) => match tag {
                Tag::Paragraph => {
                    *i += 1;
                    let content = parse_inlines(ev, i, Stop::Paragraph);
                    out.push(Block::Paragraph(content));
                }
                Tag::Heading { level, .. } => {
                    let level = *level as u8;
                    *i += 1;
                    let content = parse_inlines(ev, i, Stop::Heading);
                    out.push(Block::Heading { level, content });
                }
                Tag::CodeBlock(kind) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info
                            .split_whitespace()
                            .next()
                            .unwrap_or("")
                            .trim()
                            .to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    *i += 1;
                    let mut text = String::new();
                    while *i < ev.len() {
                        match &ev[*i] {
                            Event::End(TagEnd::CodeBlock) => {
                                *i += 1;
                                break;
                            }
                            Event::Text(t) | Event::Html(t) | Event::Code(t) => {
                                text.push_str(t);
                                *i += 1;
                            }
                            _ => *i += 1,
                        }
                    }
                    out.push(Block::Code { lang, text });
                }
                Tag::BlockQuote(_) => {
                    *i += 1;
                    let inner = parse_blocks(ev, i, Stop::Quote);
                    out.push(Block::Quote(inner));
                }
                Tag::List(start) => {
                    let ordered = start.is_some();
                    let first = start.unwrap_or(1);
                    *i += 1;
                    let mut items = Vec::new();
                    while *i < ev.len() {
                        match &ev[*i] {
                            Event::Start(Tag::Item) => {
                                *i += 1;
                                let item = parse_blocks(ev, i, Stop::Item);
                                items.push(item);
                            }
                            Event::End(TagEnd::List(_)) => {
                                *i += 1;
                                break;
                            }
                            _ => *i += 1,
                        }
                    }
                    out.push(Block::List {
                        ordered,
                        start: first,
                        items,
                    });
                }
                Tag::Table(aligns) => {
                    let aligns = aligns.clone();
                    *i += 1;
                    out.push(parse_table(ev, i, aligns));
                }
                Tag::HtmlBlock => {
                    *i += 1;
                    let mut html = String::new();
                    while *i < ev.len() {
                        match &ev[*i] {
                            Event::End(TagEnd::HtmlBlock) => {
                                *i += 1;
                                break;
                            }
                            Event::Html(t) | Event::Text(t) => {
                                html.push_str(t);
                                *i += 1;
                            }
                            _ => *i += 1,
                        }
                    }
                    out.push(Block::Html(html));
                }
                Tag::FootnoteDefinition(_) => {
                    *i += 1;
                    let inner = parse_blocks(ev, i, Stop::Footnote);
                    out.push(Block::Quote(inner));
                }
                Tag::MetadataBlock(_) => {
                    // YAML / TOML front matter: skip the metadata block in the preview.
                    *i += 1;
                    while *i < ev.len() {
                        match &ev[*i] {
                            Event::End(TagEnd::MetadataBlock(_)) => {
                                *i += 1;
                                break;
                            }
                            _ => *i += 1,
                        }
                    }
                }
                // A list item can contain inline content directly (tight lists): parse it
                // as an implicit paragraph.
                _ => {
                    let content = parse_inlines(ev, i, Stop::None);
                    if !content.is_empty() {
                        out.push(Block::Paragraph(content));
                    } else {
                        // Unknown block-level start we do not render: skip its contents.
                        *i += 1;
                    }
                }
            },
            Event::Rule => {
                *i += 1;
                out.push(Block::Rule);
            }
            _ => {
                let content = parse_inlines(ev, i, Stop::None);
                if !content.is_empty() {
                    out.push(Block::Paragraph(content));
                }
            }
        }
    }
    out
}

fn parse_table(ev: &[Event], i: &mut usize, aligns: Vec<Alignment>) -> Block {
    let mut headers = Vec::new();
    let mut rows = Vec::new();
    while *i < ev.len() {
        match &ev[*i] {
            Event::Start(Tag::TableHead) => {
                *i += 1;
                let mut cells = Vec::new();
                while *i < ev.len() {
                    match &ev[*i] {
                        Event::Start(Tag::TableCell) => {
                            *i += 1;
                            cells.push(parse_inlines(ev, i, Stop::TableCell));
                        }
                        Event::End(TagEnd::TableHead) => {
                            *i += 1;
                            break;
                        }
                        _ => *i += 1,
                    }
                }
                headers = cells;
            }
            Event::Start(Tag::TableRow) => {
                *i += 1;
                let mut cells = Vec::new();
                while *i < ev.len() {
                    match &ev[*i] {
                        Event::Start(Tag::TableCell) => {
                            *i += 1;
                            cells.push(parse_inlines(ev, i, Stop::TableCell));
                        }
                        Event::End(TagEnd::TableRow) => {
                            *i += 1;
                            break;
                        }
                        _ => *i += 1,
                    }
                }
                rows.push(cells);
            }
            Event::End(TagEnd::Table) => {
                *i += 1;
                break;
            }
            _ => *i += 1,
        }
    }
    Block::Table {
        headers,
        rows,
        aligns,
    }
}

fn parse_inlines(ev: &[Event], i: &mut usize, stop: Stop) -> Vec<Inline> {
    let mut out = Vec::new();
    while *i < ev.len() {
        match &ev[*i] {
            Event::Text(t) => {
                push_text(&mut out, t);
                *i += 1;
            }
            Event::Code(t) => {
                out.push(Inline::Code(t.to_string()));
                *i += 1;
            }
            Event::InlineMath(t) | Event::DisplayMath(t) => {
                out.push(Inline::Code(t.to_string()));
                *i += 1;
            }
            Event::SoftBreak => {
                out.push(Inline::SoftBreak);
                *i += 1;
            }
            Event::HardBreak => {
                out.push(Inline::HardBreak);
                *i += 1;
            }
            Event::TaskListMarker(done) => {
                out.push(Inline::Task(*done));
                *i += 1;
            }
            Event::FootnoteReference(name) => {
                push_text(&mut out, &format!("[^{name}]"));
                *i += 1;
            }
            Event::Html(h) | Event::InlineHtml(h) => {
                push_text(&mut out, h);
                *i += 1;
            }
            Event::Start(tag) => match tag {
                Tag::Strong => {
                    *i += 1;
                    let ch = parse_inlines(ev, i, Stop::Strong);
                    out.push(Inline::Strong(ch));
                }
                Tag::Emphasis => {
                    *i += 1;
                    let ch = parse_inlines(ev, i, Stop::Emphasis);
                    out.push(Inline::Emphasis(ch));
                }
                Tag::Strikethrough => {
                    *i += 1;
                    let ch = parse_inlines(ev, i, Stop::Strike);
                    out.push(Inline::Strike(ch));
                }
                Tag::Link { dest_url, .. } => {
                    let dest = dest_url.to_string();
                    *i += 1;
                    let ch = parse_inlines(ev, i, Stop::Link);
                    out.push(Inline::Link { dest, children: ch });
                }
                Tag::Image { dest_url, .. } => {
                    let dest = dest_url.to_string();
                    *i += 1;
                    let ch = parse_inlines(ev, i, Stop::Image);
                    out.push(Inline::Image {
                        dest,
                        alt: flatten_text(&ch),
                    });
                }
                _ => {
                    if stop == Stop::None {
                        // A block-level construct: leave it for the block parser.
                        break;
                    }
                    *i += 1;
                }
            },
            Event::End(end) => {
                let k = stop_of(end);
                if stop == Stop::None {
                    break;
                }
                *i += 1;
                if k == stop {
                    break;
                }
            }
            Event::Rule => {
                if stop == Stop::None {
                    break;
                }
                *i += 1;
            }
        }
    }
    out
}

fn flatten_text(inl: &[Inline]) -> String {
    let mut s = String::new();
    for item in inl {
        match item {
            Inline::Text(t) | Inline::Code(t) => s.push_str(t),
            Inline::Strong(c) | Inline::Emphasis(c) | Inline::Strike(c) => {
                s.push_str(&flatten_text(c))
            }
            Inline::Link { children, .. } => s.push_str(&flatten_text(children)),
            Inline::Image { alt, .. } => s.push_str(alt),
            Inline::SoftBreak | Inline::HardBreak => s.push(' '),
            Inline::Task(done) => s.push_str(if *done { "☑" } else { "☐" }),
        }
    }
    s
}

// ---------------------------------------------------------------------------
// Parse cache
// ---------------------------------------------------------------------------

/// Cached parse of the active document for the preview pane.
#[derive(Default)]
pub struct MarkdownCache {
    key: Option<(u64, u64, usize)>,
    pub blocks: Vec<Block>,
}

impl MarkdownCache {
    /// Re-parse the source only when the tab, document version or length changes.
    /// `source` is only invoked when a re-parse is actually due, so idle frames
    /// rendering a cached preview never allocate a copy of the document.
    pub fn ensure(
        &mut self,
        tab_id: u64,
        version: u64,
        chars: usize,
        source: impl FnOnce() -> String,
    ) {
        let key = (tab_id, version, chars);
        if self.key != Some(key) {
            let text = source();
            self.blocks = parse_markdown(&text);
            self.key = Some(key);
        }
    }

    pub fn clear(&mut self) {
        self.key = None;
        self.blocks.clear();
    }

    pub fn is_loaded(&self) -> bool {
        self.key.is_some()
    }
}

// ---------------------------------------------------------------------------
// Rendering
// ---------------------------------------------------------------------------

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| -> u8 {
        (x as f32 + (y as f32 - x as f32) * t)
            .round()
            .clamp(0.0, 255.0) as u8
    };
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

struct RenderCtx<'a> {
    palette: &'a Palette,
    base: f32,
    counter: usize,
    dim: bool,
}

impl RenderCtx<'_> {
    fn body_color(&self) -> Color32 {
        blend(
            self.palette.text,
            self.palette.editor_bg,
            if self.dim { 0.28 } else { 0.08 },
        )
    }

    fn strong_color(&self) -> Color32 {
        if self.dim {
            blend(self.palette.text, self.palette.editor_bg, 0.12)
        } else {
            self.palette.text
        }
    }

    fn code_color(&self) -> Color32 {
        blend(self.palette.accent, self.palette.text, 0.45)
    }
}

/// Paint a parsed Markdown document into `ui`.
pub fn show_blocks(ui: &mut Ui, blocks: &[Block], palette: &Palette, font_size: f32) {
    let mut ctx = RenderCtx {
        palette,
        base: font_size.clamp(12.0, 22.0),
        counter: 0,
        dim: false,
    };
    if blocks.is_empty() {
        ui.add_space(12.0);
        ui.label(
            RichText::new("Nothing to preview")
                .size(ctx.base)
                .color(palette.text_faint),
        );
        return;
    }
    render_blocks(ui, blocks, &mut ctx);
}

fn render_blocks(ui: &mut Ui, blocks: &[Block], ctx: &mut RenderCtx) {
    for block in blocks {
        render_block(ui, block, ctx);
    }
}

fn render_block(ui: &mut Ui, block: &Block, ctx: &mut RenderCtx) {
    match block {
        Block::Heading { level, content } => {
            let scale = match level {
                1 => 1.85,
                2 => 1.55,
                3 => 1.32,
                4 => 1.18,
                5 => 1.08,
                _ => 1.0,
            };
            let size = ctx.base * scale;
            ui.add_space(if *level <= 2 {
                ctx.base * 0.65
            } else {
                ctx.base * 0.4
            });
            let style = InlineStyle {
                size,
                strong: true,
                color: if *level >= 6 {
                    ctx.palette.text_dim
                } else {
                    ctx.palette.text
                },
            };
            render_inlines(ui, content, ctx, &style);
            // Subtle rule under H1 / H2 for visual hierarchy.
            if *level <= 2 {
                ui.add_space(3.0);
                let thickness = if *level == 1 { 1.5 } else { 1.0 };
                let (r, _) = ui.allocate_exact_size(
                    vec2(ui.available_width().max(1.0), thickness),
                    Sense::hover(),
                );
                ui.painter().rect_filled(
                    r,
                    0.0,
                    if *level == 1 {
                        ctx.palette.border_strong
                    } else {
                        ctx.palette.border
                    },
                );
                ui.add_space(5.0);
            } else {
                ui.add_space(ctx.base * 0.25);
            }
        }
        Block::Paragraph(content) => {
            let style = InlineStyle {
                size: ctx.base,
                strong: false,
                color: ctx.body_color(),
            };
            render_inlines(ui, content, ctx, &style);
            ui.add_space(ctx.base * 0.5);
        }
        Block::Code { lang, text } => {
            render_code_block(ui, lang, text, ctx);
        }
        Block::Html(html) => {
            render_code_block(ui, "html", html, ctx);
        }
        Block::Quote(inner) => {
            let quote_bg = blend(ctx.palette.panel_alt, ctx.palette.editor_bg, 0.35);
            let prev_dim = ctx.dim;
            ctx.dim = true;
            let resp = Frame::new()
                .fill(quote_bg)
                .inner_margin(Margin {
                    left: 14,
                    right: 10,
                    top: 8,
                    bottom: 2,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().max(1.0));
                    render_blocks(ui, inner, ctx);
                });
            ctx.dim = prev_dim;
            let r = resp.response.rect;
            ui.painter().rect_filled(
                egui::Rect::from_min_max(
                    pos2(r.left(), r.top() + 2.0),
                    pos2(r.left() + 3.0, r.bottom() - 2.0),
                ),
                1.5,
                ctx.palette.accent.gamma_multiply(0.75),
            );
            ui.add_space(ctx.base * 0.5);
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            for (idx, item) in items.iter().enumerate() {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let marker = if *ordered {
                        format!("{}.", start + idx as u64)
                    } else {
                        "•".to_string()
                    };
                    let mw = if *ordered { 26.0 } else { 14.0 };
                    let (r, _) = ui.allocate_exact_size(vec2(mw, ctx.base * 1.45), Sense::hover());
                    let painter = ui.painter_at(r);
                    let color = if *ordered {
                        ctx.palette.text_dim
                    } else {
                        ctx.palette.accent
                    };
                    let galley = painter.layout_no_wrap(
                        marker,
                        FontId::new(ctx.base, FontFamily::Proportional),
                        color,
                    );
                    painter.galley(
                        pos2(r.right() - galley.size().x, r.top() + ctx.base * 0.12),
                        galley,
                        color,
                    );
                    ui.vertical(|ui| {
                        render_blocks(ui, item, ctx);
                    });
                });
                ui.add_space(2.0);
            }
            ui.add_space(ctx.base * 0.3);
        }
        Block::Rule => {
            ui.add_space(ctx.base * 0.5);
            let (r, _) =
                ui.allocate_exact_size(vec2(ui.available_width().max(1.0), 1.0), Sense::hover());
            ui.painter().rect_filled(r, 0.0, ctx.palette.border_strong);
            ui.add_space(ctx.base * 0.8);
        }
        Block::Table {
            headers,
            rows,
            aligns: _,
        } => {
            let ncols = headers
                .len()
                .max(rows.iter().map(Vec::len).max().unwrap_or(0))
                .max(1);
            ctx.counter += 1;
            let id = ("md_table", ctx.counter);
            let gap = 16.0f32;
            let avail = ui.available_width().max(120.0);
            let col_w = ((avail - gap * (ncols.saturating_sub(1)) as f32) / ncols as f32)
                .clamp(64.0, 420.0);
            egui::Grid::new(id)
                .num_columns(ncols)
                .striped(true)
                .spacing([gap, 7.0])
                .min_col_width(col_w)
                .show(ui, |ui| {
                    if !headers.is_empty() {
                        for c in 0..ncols {
                            if let Some(cell) = headers.get(c) {
                                let style = InlineStyle {
                                    size: ctx.base,
                                    strong: true,
                                    color: ctx.strong_color(),
                                };
                                render_inlines(ui, cell, ctx, &style);
                            } else {
                                ui.label("");
                            }
                        }
                        ui.end_row();
                    }
                    for row in rows {
                        for c in 0..ncols {
                            if let Some(cell) = row.get(c) {
                                let style = InlineStyle {
                                    size: ctx.base,
                                    strong: false,
                                    color: ctx.body_color(),
                                };
                                render_inlines(ui, cell, ctx, &style);
                            } else {
                                ui.label("");
                            }
                        }
                        ui.end_row();
                    }
                });
            ui.add_space(ctx.base * 0.6);
        }
    }
}

fn render_code_block(ui: &mut Ui, lang: &str, text: &str, ctx: &mut RenderCtx) {
    ui.add_space(2.0);
    ctx.counter += 1;
    let idx = ctx.counter;
    let base = ctx.base;
    let palette = ctx.palette;
    Frame::new()
        .fill(palette.panel_alt)
        .stroke(Stroke::new(1.0, palette.border))
        .corner_radius(7.0)
        .inner_margin(Margin::same(10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width().max(1.0));
            if !lang.is_empty() {
                ui.label(
                    RichText::new(lang.to_uppercase())
                        .size((base * 0.72).max(9.0))
                        .color(palette.text_faint),
                );
                ui.add_space(2.0);
            }
            let code = text.trim_end_matches('\n');
            ScrollArea::horizontal()
                .id_salt(("md_code", idx))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let mono = FontId::new((base * 0.92).max(10.0), FontFamily::Monospace);
                    let color = blend(palette.text, palette.panel_alt, 0.04);
                    ui.add(
                        Label::new(RichText::new(code).font(mono).color(color))
                            .wrap_mode(egui::TextWrapMode::Extend),
                    );
                });
        });
    ui.add_space(ctx.base * 0.55);
}

#[derive(Clone, Copy)]
struct InlineStyle {
    size: f32,
    strong: bool,
    color: Color32,
}

#[derive(Clone, Default)]
struct Run {
    text: String,
    strong: bool,
    emphasis: bool,
    strike: bool,
    code: bool,
    link: Option<String>,
    task: Option<bool>,
    hard_break: bool,
}

fn flatten(
    inl: &[Inline],
    strong: bool,
    emphasis: bool,
    strike: bool,
    link: Option<&str>,
    out: &mut Vec<Run>,
) {
    for item in inl {
        match item {
            Inline::Text(t) => out.push(Run {
                text: t.clone(),
                strong,
                emphasis,
                strike,
                link: link.map(str::to_string),
                ..Default::default()
            }),
            Inline::Code(t) => out.push(Run {
                text: t.clone(),
                strong,
                emphasis,
                strike,
                code: true,
                link: link.map(str::to_string),
                ..Default::default()
            }),
            Inline::Strong(ch) => flatten(ch, true, emphasis, strike, link, out),
            Inline::Emphasis(ch) => flatten(ch, strong, true, strike, link, out),
            Inline::Strike(ch) => flatten(ch, strong, emphasis, true, link, out),
            Inline::Link { dest, children } => {
                flatten(children, strong, emphasis, strike, Some(dest.as_str()), out)
            }
            Inline::Image { dest, alt } => out.push(Run {
                text: if alt.is_empty() {
                    format!("🖼 {dest}")
                } else {
                    format!("🖼 {alt}")
                },
                strong,
                emphasis,
                strike,
                link: Some(dest.clone()),
                ..Default::default()
            }),
            Inline::SoftBreak => out.push(Run {
                text: " ".to_string(),
                ..Default::default()
            }),
            Inline::HardBreak => out.push(Run {
                hard_break: true,
                ..Default::default()
            }),
            Inline::Task(done) => out.push(Run {
                task: Some(*done),
                ..Default::default()
            }),
        }
    }
}

fn render_inlines(ui: &mut Ui, inl: &[Inline], ctx: &mut RenderCtx, style: &InlineStyle) {
    let mut runs = Vec::new();
    flatten(inl, style.strong, false, false, None, &mut runs);
    if runs.is_empty() {
        return;
    }
    let mut line: Vec<Run> = Vec::new();
    for run in runs {
        if run.hard_break {
            if !line.is_empty() {
                render_line(ui, std::mem::take(&mut line), ctx, style);
            }
        } else {
            line.push(run);
        }
    }
    if !line.is_empty() {
        render_line(ui, line, ctx, style);
    }
}

fn is_external_link(dest: &str) -> bool {
    let lower = dest.to_ascii_lowercase();
    lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("mailto:")
        || lower.starts_with("ftp://")
}

fn render_line(ui: &mut Ui, runs: Vec<Run>, ctx: &mut RenderCtx, style: &InlineStyle) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 3.0);
        for run in runs {
            if let Some(done) = run.task {
                let (glyph, color) = if done {
                    ("☑", ctx.palette.accent)
                } else {
                    ("☐", ctx.palette.text_dim)
                };
                ui.label(RichText::new(glyph).size(style.size).color(color));
                ui.add_space(4.0);
                continue;
            }
            let mut rt = RichText::new(run.text).size(style.size);
            if run.code {
                let mono = FontId::new((style.size * 0.92).max(9.5), FontFamily::Monospace);
                rt = rt
                    .font(mono)
                    .color(ctx.code_color())
                    .background_color(ctx.palette.panel_alt);
            } else {
                let color = if run.strong || style.strong {
                    ctx.strong_color()
                } else {
                    style.color
                };
                rt = rt.color(color);
                if run.strong {
                    rt = rt.strong();
                }
                if run.emphasis {
                    rt = rt.italics();
                }
                if run.strike {
                    rt = rt.strikethrough();
                }
            }
            match run.link.as_deref() {
                Some(dest) if is_external_link(dest) => {
                    let accent = ctx.palette.accent;
                    let rt = rt.color(accent).underline();
                    ui.hyperlink_to(rt, dest);
                }
                Some(dest) if !dest.is_empty() => {
                    // In-document anchors / relative paths: styled but not clickable.
                    ui.label(rt.color(ctx.palette.accent));
                }
                _ => {
                    ui.label(rt);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_paragraphs_and_inline_styles() {
        let blocks = parse_markdown(
            "# Title\n\nHello **bold** *italic* ~~gone~~ `code` and [link](https://example.com).\n",
        );
        assert!(matches!(
            &blocks[0],
            Block::Heading { level: 1, content } if content == &vec![Inline::Text("Title".into())]
        ));
        match &blocks[1] {
            Block::Paragraph(inl) => {
                assert!(inl.iter().any(|i| matches!(i, Inline::Strong(_))));
                assert!(inl.iter().any(|i| matches!(i, Inline::Emphasis(_))));
                assert!(inl.iter().any(|i| matches!(i, Inline::Strike(_))));
                assert!(
                    inl.iter()
                        .any(|i| matches!(i, Inline::Code(c) if c == "code"))
                );
                assert!(inl.iter().any(|i| matches!(
                    i,
                    Inline::Link { dest, .. } if dest == "https://example.com"
                )));
            }
            other => panic!("expected paragraph, got {other:?}"),
        }
    }

    #[test]
    fn parses_lists_code_quotes_tables_and_rules() {
        let src = "\
- one
- two

1. first
2. second

```rust
fn main() {}
```

> quoted **text**

| A | B |
|---|---|
| 1 | 2 |

---
";
        let blocks = parse_markdown(src);
        assert!(matches!(
            &blocks[0],
            Block::List { ordered: false, items, .. } if items.len() == 2
        ));
        assert!(matches!(
            &blocks[1],
            Block::List { ordered: true, start: 1, items, .. } if items.len() == 2
        ));
        assert!(matches!(
            &blocks[2],
            Block::Code { lang, text } if lang == "rust" && text.trim() == "fn main() {}"
        ));
        assert!(matches!(&blocks[3], Block::Quote(inner) if inner.len() == 1));
        match &blocks[4] {
            Block::Table { headers, rows, .. } => {
                assert_eq!(headers.len(), 2);
                assert_eq!(rows.len(), 1);
            }
            other => panic!("expected table, got {other:?}"),
        }
        assert_eq!(blocks[5], Block::Rule);
    }

    #[test]
    fn task_list_items_and_nested_lists() {
        let blocks = parse_markdown("- [x] done\n- [ ] todo\n  - nested\n");
        match &blocks[0] {
            Block::List { items, .. } => {
                assert_eq!(items.len(), 2);
                let first = &items[0][0];
                match first {
                    Block::Paragraph(inl) => {
                        assert!(matches!(inl.first(), Some(Inline::Task(true))));
                    }
                    other => panic!("unexpected item block {other:?}"),
                }
                assert!(items[1].iter().any(
                    |b| matches!(b, Block::List { ordered: false, items, .. } if !items.is_empty())
                ));
            }
            other => panic!("expected list, got {other:?}"),
        }
    }

    #[test]
    fn cache_only_reparses_when_key_changes() {
        let mut c = MarkdownCache::default();
        assert!(!c.is_loaded());
        let reads = std::cell::Cell::new(0usize);
        let read = |text: &str| {
            reads.set(reads.get() + 1);
            text.to_string()
        };
        c.ensure(1, 1, 5, || read("# One"));
        assert!(c.is_loaded());
        assert_eq!(c.blocks.len(), 1);
        assert_eq!(reads.get(), 1);
        c.ensure(1, 1, 5, || read("# One"));
        assert_eq!(c.blocks.len(), 1);
        // Cache hit: the source closure must not be executed again.
        assert_eq!(reads.get(), 1);
        c.ensure(1, 2, 5, || read("# Two"));
        assert_eq!(reads.get(), 2);
        assert!(matches!(
            &c.blocks[0],
            Block::Heading { content, .. } if content == &vec![Inline::Text("Two".into())]
        ));
        c.ensure(2, 1, 5, || read("hello"));
        assert!(matches!(&c.blocks[0], Block::Paragraph(_)));
    }
}
