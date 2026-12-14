//! UI tests: Graphyne's windows in gpui's test platform, with no screen and no GPU. Keys and
//! typed text go through the same keymap and actions as in the app; the tests then read the
//! views' state and the files on disk.
//!
//! Every test process gets its own state, config and plugins folders under the system temp
//! folder, so a test never sees (or changes) the user's session, settings or extensions.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use std::time::Duration;

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};

use crate::workspace::Workspace;

mod editing;
mod files;
mod git;
mod search;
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

/// What the app sets up before its first window: settings, the keymap, fonts. No plugin host:
/// its thread would answer at random moments (and there are no plugins to run).
fn init(cx: &mut TestAppContext) {
    isolate();
    cx.update(|cx| {
        crate::theme::init_fonts(&[]);
        crate::app_settings::init(cx);
        crate::actions::bind_keys(cx);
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
