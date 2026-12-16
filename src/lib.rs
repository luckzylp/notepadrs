//! NotepadRS — a modern, cross-platform text editor written in Rust.
//!
//! The crate is split into a UI-independent `core` (documents, search, syntax, settings,
//! themes) and UI layers (`editor` for the text canvas, `app` for the chrome, `render`
//! for the CPU/GPU backends).

pub mod app;
pub mod core;
pub mod editor;
pub mod engine;
pub mod headless;
pub mod icons;
pub mod render;
pub mod ui;
