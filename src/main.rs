#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
//! NotepadRS — a modern, cross-platform native text editor written in Rust.
//!
//! Native Rust + egui, no web technology. Supports GPU (`wgpu`) and pure CPU
//! (`softbuffer` software rasterizer) rendering.

use notepadrs::app::{EditorApp, APP_NAME, APP_VERSION};
use notepadrs::core::fonts;
use notepadrs::core::settings::{RendererKind, Settings};
use notepadrs::core::syntax::SyntaxManager;
use notepadrs::core::theme::Palette;
use notepadrs::headless::Headless;
use std::path::PathBuf;

struct Cli {
    renderer: Option<RendererKind>,
    theme: Option<String>,
    font_size: Option<f32>,
    files: Vec<PathBuf>,
    smoke: bool,
    headless: bool,
    frames: Option<usize>,
    screenshot: Option<PathBuf>,
    width: u32,
    height: u32,
    help: bool,
    version: bool,
}

impl Default for Cli {
    fn default() -> Self {
        Self {
            renderer: None,
            theme: None,
            font_size: None,
            files: Vec::new(),
            smoke: false,
            headless: false,
            frames: None,
            screenshot: None,
            width: 1440,
            height: 900,
            help: false,
            version: false,
        }
    }
}

fn print_help() {
    let themes = Palette::names().join(", ");
    println!(
        r#"{APP_NAME} {APP_VERSION}
A modern, native, cross-platform text editor written in Rust (no web technology).

USAGE:
    notepadrs [OPTIONS] [FILES]...

OPTIONS:
    --renderer <auto|gpu|cpu>
                             Rendering backend (default: from settings, "auto")
    --theme <NAME>           Color theme: {themes}
    --font-size <PT>         Editor font size in points
    --smoke-test             Render a few frames in a real window, print stats and exit
    --frames <N>             Frame count for --smoke-test (default 6) / --screenshot (default 6)
    --screenshot <FILE>      Render the UI headlessly on the CPU and save a PNG (no window)
    --headless               Run the UI headlessly without opening a window
    --width <PX>             Screenshot width in pixels (default 1440)
    --height <PX>            Screenshot height in pixels (default 900)
    -h, --help               Print this help
    -V, --version            Print the version

EXAMPLES:
    notepadrs samples/rust_demo.rs
    notepadrs --renderer auto --theme Daylight samples/notes.md
    notepadrs --screenshot shot.png --theme Midnight samples/rust_demo.rs
"#
    );
}

fn parse_args() -> Result<Cli, String> {
    let mut cli = Cli::default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let mut positional_only = false;
    while i < args.len() {
        let arg = &args[i];
        if positional_only || !arg.starts_with('-') || arg == "-" {
            cli.files.push(PathBuf::from(arg));
            i += 1;
            continue;
        }
        // Split --key=value form.
        let (key, inline_val) = match arg.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (arg.clone(), None),
        };
        let mut take_value = |name: &str| -> Result<String, String> {
            if let Some(v) = inline_val.clone() {
                return Ok(v);
            }
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("option {name} requires a value"))
        };
        match key.as_str() {
            "--renderer" | "-r" => {
                let v = take_value("--renderer")?;
                cli.renderer = Some(RendererKind::parse(&v).ok_or_else(|| {
                    format!("unknown renderer '{v}' (expected auto, gpu or cpu)")
                })?);
            }
            "--theme" | "-t" => {
                let v = take_value("--theme")?;
                if !Palette::ALL.iter().any(|p| p.name.eq_ignore_ascii_case(&v)) {
                    return Err(format!(
                        "unknown theme '{v}' (available: {})",
                        Palette::names().join(", ")
                    ));
                }
                cli.theme = Some(v);
            }
            "--font-size" => {
                let v = take_value("--font-size")?;
                cli.font_size = Some(
                    v.parse::<f32>()
                        .map_err(|_| format!("invalid font size '{v}'"))?,
                );
            }
            "--frames" => {
                let v = take_value("--frames")?;
                cli.frames = Some(
                    v.parse::<usize>()
                        .map_err(|_| format!("invalid frame count '{v}'"))?,
                );
            }
            "--screenshot" => {
                let v = take_value("--screenshot")?;
                cli.screenshot = Some(PathBuf::from(v));
            }
            "--width" => {
                let v = take_value("--width")?;
                cli.width = v
                    .parse::<u32>()
                    .map_err(|_| format!("invalid width '{v}'"))?
                    .clamp(320, 7680);
            }
            "--height" => {
                let v = take_value("--height")?;
                cli.height = v
                    .parse::<u32>()
                    .map_err(|_| format!("invalid height '{v}'"))?
                    .clamp(240, 4320);
            }
            "--smoke-test" => cli.smoke = true,
            "--headless" => cli.headless = true,
            "--help" | "-h" => cli.help = true,
            "--version" | "-V" => cli.version = true,
            "--" => positional_only = true,
            other => return Err(format!("unknown option '{other}'")),
        }
        i += 1;
    }
    Ok(cli)
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();

    let cli = match parse_args() {
        Ok(c) => c,
        Err(err) => {
            eprintln!("notepadrs: {err}\n\nRun 'notepadrs --help' for usage.");
            std::process::exit(2);
        }
    };
    if cli.help {
        print_help();
        return;
    }
    if cli.version {
        println!("{APP_NAME} {APP_VERSION}");
        return;
    }

    let mut settings = Settings::load();
    if let Some(r) = cli.renderer {
        settings.renderer = r;
    }
    if let Some(t) = &cli.theme {
        settings.theme = Palette::by_name(t).name.to_string();
    }
    if let Some(fs) = cli.font_size {
        settings.font_size = fs;
    }
    settings.normalize();

    // Headless mode: render with the CPU rasterizer, optionally save a screenshot.
    if cli.screenshot.is_some() || cli.headless {
        let frames = cli.frames.unwrap_or(6);
        let mut h = Headless::with_settings(settings, cli.width, cli.height);
        for f in &cli.files {
            h.open_path(f);
        }
        h.frames(frames);
        if let Some(path) = &cli.screenshot {
            match h.save_png(path) {
                Ok(()) => println!(
                    "screenshot saved: {} ({}×{}, {} triangles, {} with CPU software backend)",
                    path.display(),
                    cli.width,
                    cli.height,
                    h.renderer.last_triangles,
                    h.state().palette.name
                ),
                Err(e) => {
                    eprintln!("notepadrs: failed to save screenshot: {e}");
                    std::process::exit(1);
                }
            }
        } else {
            println!(
                "headless OK: rendered {frames} frames ({}×{}, {} triangles per frame, theme {})",
                cli.width,
                cli.height,
                h.renderer.last_triangles,
                h.state().palette.name
            );
        }
        if h.state().exit_requested {
            std::process::exit(0);
        }
        return;
    }

    // Native GUI mode.
    let ctx = egui::Context::default();
    let font_report = fonts::install_with(
        &ctx,
        settings.ui_font.as_deref(),
        settings.editor_font.as_deref(),
    );
    let syntax = SyntaxManager::new();
    let mode = settings.renderer;
    let info = match mode {
        RendererKind::Auto => "automatic (initializing…)".to_string(),
        RendererKind::Gpu => "wgpu (initializing…)".to_string(),
        RendererKind::Cpu => "software rasterizer".to_string(),
    };
    let mut app = EditorApp::new(settings.clone(), mode, info, font_report, syntax);
    for f in &cli.files {
        app.open_path(f);
    }
    // The engine worker thread owns all logic; the UI thread only paints and sends actions.
    let engine = notepadrs::engine::Engine::spawn(ctx.clone(), app, true);
    let cfg = notepadrs::render::RunConfig {
        window_size: (settings.window_size[0], settings.window_size[1]),
        smoke_frames: if cli.smoke {
            Some(cli.frames.unwrap_or(6))
        } else {
            None
        },
        rounded_corners: settings.rounded_corners,
    };
    if let Err(err) = notepadrs::render::run(ctx, engine, mode, cfg) {
        eprintln!("notepadrs: {err}");
        std::process::exit(1);
    }
}
