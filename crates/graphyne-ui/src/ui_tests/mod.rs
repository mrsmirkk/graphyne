//! UI tests: Graphyne's windows in gpui's test platform, with no screen and no GPU. Keys and
//! typed text go through the same keymap and actions as in the app; the tests then read the
//! views' state and the files on disk.
//!
//! Every test process gets its own state, config and plugins folders under the system temp
//! folder, so a test never sees (or changes) the user's session, settings or extensions.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{OnceLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};
use std::time::{Duration, Instant};

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};

use crate::workspace::Workspace;

mod database;
mod editing;
mod editor_menu;
mod sticky_lines;
mod files;
mod git;
mod menu;
mod run;
mod search;
mod settings;
mod tabs;

/// The state, config and plugins folders of this test process (made once, before any window).
fn isolate() -> &'static Path {
    static BASE: OnceLock<PathBuf> = OnceLock::new();
    BASE.get_or_init(|| {
        // Folders of earlier runs, once an hour old (a run still going is never that old).
        let hour = Duration::from_secs(3600);
        for entry in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
            let old = entry.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age > hour));
            if old && entry.file_name().to_string_lossy().starts_with("graphyne-ui-tests-") {
                std::fs::remove_dir_all(entry.path()).ok();
            }
        }
        let base = std::env::temp_dir().join(format!("graphyne-ui-tests-{}", std::process::id()));
        for (var, sub) in [("GRAPHYNE_STATE_DIR", "state"), ("GRAPHYNE_CONFIG_DIR", "config"), ("GRAPHYNE_PLUGINS_DIR", "plugins")] {
            let dir = base.join(sub);
            std::fs::create_dir_all(&dir).unwrap();
            // SAFETY: set once, under the OnceLock, before any test reads them (every test
            // starts with `isolate`).
            unsafe { std::env::set_var(var, &dir) };
        }
        base
    })
}

/// A new project folder with `files` (relative path, text) in it.
fn project(files: &[(&str, &str)]) -> PathBuf {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let root = isolate().join("projects").join(format!("p{}", NEXT.fetch_add(1, Ordering::SeqCst)));
    for (path, text) in files {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    std::fs::create_dir_all(&root).unwrap();
    std::fs::canonicalize(&root).map(crate::strip_verbatim).unwrap_or(root)
}

/// Graphyne's settings are one `settings.json` and one theme and set of fonts for the whole
/// process. Tests that change them run [`alone`]; the others share this lock while they run.
static SETTINGS: RwLock<()> = RwLock::new(());

thread_local! {
    /// The shared hold of this test thread (kept until the thread ends, or the next test on
    /// this thread when tests run one at a time).
    static SHARED: RefCell<Option<RwLockReadGuard<'static, ()>>> = const { RefCell::new(None) };
    /// This thread's test runs alone (see [`alone`]).
    static ALONE: Cell<bool> = const { Cell::new(false) };
}

/// Held by a test that changes settings: no other test runs meanwhile. When it ends the
/// settings go back to the defaults (`settings.json` removed) before the others go on.
#[must_use]
struct Alone(Option<RwLockWriteGuard<'static, ()>>);

impl Drop for Alone {
    fn drop(&mut self) {
        if let Some(path) = settings_file() {
            std::fs::remove_file(path).ok();
        }
        ALONE.with(|a| a.set(false));
        self.0.take();
    }
}

/// This test process's `settings.json`.
fn settings_file() -> Option<PathBuf> {
    graphyne_core::session::state_dir().map(|d| d.join("settings.json"))
}

/// Run this test alone, from a default `settings.json` (call it first, keep it to the end).
fn alone() -> Alone {
    isolate();
    // A shared hold left by an earlier test on this thread would wait for itself.
    SHARED.with(|s| s.borrow_mut().take());
    let guard = SETTINGS.write().unwrap_or_else(PoisonError::into_inner);
    if let Some(path) = settings_file() {
        std::fs::remove_file(path).ok();
    }
    ALONE.with(|a| a.set(true));
    Alone(Some(guard))
}

/// What the app sets up before its first window: settings, the keymap, fonts. No plugin host:
/// its thread would answer at random moments (and there are no plugins to run).
fn init(cx: &mut TestAppContext) {
    isolate();
    if !ALONE.with(Cell::get) {
        SHARED.with(|s| {
            let mut s = s.borrow_mut();
            if s.is_none() {
                *s = Some(SETTINGS.read().unwrap_or_else(PoisonError::into_inner));
            }
        });
    }
    cx.update(|cx| {
        crate::theme::init_fonts(&[]);
        crate::app_settings::init(cx);
        crate::actions::bind_keys(cx);
        crate::on_help_actions(cx);
    });
}

/// A project window on `root`, settled.
fn open_project(cx: &mut TestAppContext, root: PathBuf) -> (Entity<Workspace>, &mut VisualTestContext) {
    init(cx);
    let (ws, cx) = cx.add_window_view(|window, cx| Workspace::new(root, None, window, cx));
    cx.run_until_parked();
    (ws, cx)
}

/// `keys` with the platform's primary modifier for `mod-` (cmd on macOS, ctrl elsewhere).
fn keys(keys: &str) -> String {
    crate::actions::m(keys)
}

/// Let debounces and timers run out (a search waits 180 ms after typing), then settle.
fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
}

/// A click in the middle of the element with this id (buttons and tabs carry their id).
fn click(cx: &mut VisualTestContext, id: &'static str) {
    let bounds = cx.debug_bounds(id).unwrap_or_else(|| panic!("`{id}` isn't on screen"));
    cx.simulate_click(bounds.center(), Modifiers::none());
    settle(cx);
}

/// The path of the active editor's file.
fn active_path(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<PathBuf> {
    let editor = ws.read_with(cx, |ws, cx| ws.active_editor(cx))?;
    editor.read_with(cx, |e, _| e.path.clone())
}

/// The active editor's text.
fn active_text(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    let editor = ws.read_with(cx, |ws, cx| ws.active_editor(cx)).expect("an open editor");
    editor.read_with(cx, |e, _| e.buffer.text_for_save())
}

/// Open `path` in the project window as a double click in the tree would.
fn open_file(ws: &Entity<Workspace>, cx: &mut VisualTestContext, path: &Path) {
    let path = path.to_path_buf();
    ws.update_in(cx, |ws, window, cx| ws.open_file(path, None, window, cx));
    settle(cx);
}

/// A right click in the middle of the element with this id (context menus).
fn right_click(cx: &mut VisualTestContext, id: &'static str) {
    let bounds = cx.debug_bounds(id).unwrap_or_else(|| panic!("`{id}` isn't on screen"));
    cx.simulate_mouse_down(bounds.center(), MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(bounds.center(), MouseButton::Right, Modifiers::none());
    settle(cx);
}

/// Wait (up to 30 s of real time) for work done on other threads, such as a database
/// connection's, until `done` says it has arrived.
fn wait_until(cx: &mut VisualTestContext, what: &str, mut done: impl FnMut(&mut VisualTestContext) -> bool) {
    let start = Instant::now();
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(start.elapsed() < Duration::from_secs(30), "gave up waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
        cx.executor().advance_clock(Duration::from_millis(50));
    }
}
