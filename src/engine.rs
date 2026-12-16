//! Engine worker thread: owns the application state and executes all logic off the
//! UI thread.
//!
//! The UI thread paints from `Engine::state()` behind a mutex, sends [`Action`]s with
//! [`Engine::send`] and never performs file I/O, search, printing or document edits
//! itself. The worker batches queued actions, applies them with `EditorApp::apply`,
//! and asks egui to repaint (the `egui::Context` is thread-safe).

use crate::app::{Action, EditorApp};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

pub struct Engine {
    state: Arc<Mutex<EditorApp>>,
    tx: Sender<Action>,
    join: Option<JoinHandle<()>>,
}

impl Engine {
    /// Start the engine worker. When `background_fonts` is true a one-off helper thread
    /// enumerates the system font families and reports them back via an action.
    pub fn spawn(ctx: egui::Context, mut app: EditorApp, background_fonts: bool) -> Self {
        let (tx, rx) = mpsc::channel::<Action>();
        app.set_action_sender(tx.clone());
        let state = Arc::new(Mutex::new(app));
        let state_for_thread = Arc::clone(&state);
        let ctx_for_thread = ctx.clone();
        let join = std::thread::Builder::new()
            .name("notepadrs-engine".into())
            .spawn(move || engine_loop(rx, state_for_thread, ctx_for_thread))
            .expect("failed to spawn engine thread");
        if background_fonts {
            let tx_fonts = tx.clone();
            let ctx_fonts = ctx.clone();
            let _ = std::thread::Builder::new()
                .name("notepadrs-fonts".into())
                .spawn(move || {
                    let (ui, mono) = crate::core::fonts::list_families();
                    let _ = tx_fonts.send(Action::FontFamiliesLoaded(ui, mono));
                    ctx_fonts.request_repaint();
                });
        }
        Self {
            state,
            tx,
            join: Some(join),
        }
    }

    pub fn tx(&self) -> Sender<Action> {
        self.tx.clone()
    }

    pub fn send(&self, action: Action) {
        let _ = self.tx.send(action);
    }

    pub fn send_all(&self, actions: Vec<Action>) {
        for a in actions {
            let _ = self.tx.send(a);
        }
    }

    /// Lock the shared state (used by the UI thread during painting and by tests).
    pub fn state(&self) -> MutexGuard<'_, EditorApp> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Block until every previously sent action has been processed.
    pub fn sync(&self) {
        let (tx, rx) = mpsc::channel();
        if self.tx.send(Action::Sync(tx)).is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(10));
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Wake the worker with a shutdown action and wait for it, so its thread and the
        // application state are released deterministically (tests/benchmarks create many
        // Headless sessions in one process).
        let _ = self.tx.send(Action::Shutdown);
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

fn engine_loop(rx: Receiver<Action>, state: Arc<Mutex<EditorApp>>, ctx: egui::Context) {
    while let Ok(first) = rx.recv() {
        let mut batch = vec![first];
        while let Ok(next) = rx.try_recv() {
            batch.push(next);
        }
        let exit;
        {
            let mut app = state.lock().unwrap_or_else(|e| e.into_inner());
            for action in batch {
                app.apply(action, &ctx);
            }
            exit = app.exit_requested;
        }
        ctx.request_repaint();
        if exit {
            break;
        }
    }
}
