//! The root window view: Fleet island layout.
//!
//! ```text
//! title bar (CSD)
//! [left island] | [editor island / terminal island] | [right island]
//! status bar
//! ```

use crate::actions::*;
use crate::assets::Icon;
use crate::components::{header_tab, icon, icon_button, island, island_header, live_tooltip, small_icon_button, tooltip, vsep};
use crate::database::{ConnectionForm, DatabasePanel, DbPanelEvent, DbStore, Engine, FormEvent};
use crate::editor_pane::{EditorPane, PaneEvent, PaneItem};
use crate::file_tree::{FileTree, FileTreeEvent};
use crate::branch_compare::{BranchCompareView, CompareEvent};
use crate::git_log_view::{GitLogEvent, GitLogView, LogSource};
use crate::rebase_view::{RebaseEvent, RebaseView};
use crate::git_branches::{BranchesEvent, BranchesPopup};
use crate::history_view::{HistoryEvent, HistoryView};
use crate::merge_view::{MergeEvent, MergeView};
use crate::run_config_form::{RunConfigForm, RunFormEvent};
use graphyne_core::run_config::{RunConfig, RunConfigs, RunSettings};
use crate::panels::{FileReplace, FindPanel, GitOp, GitPanel, HistoryPanel, PanelEvent};
use crate::search_everywhere::{IdeAction, SearchEverywhere as SearchView, SearchEvent, SearchItem};
use crate::terminal_view::{DetachedTerminal, TerminalPanel, TerminalPanelEvent};
use crate::problems_panel::{ProblemsEvent, ProblemsPanel};
use crate::http_panel::{HttpEvent, HttpPanel};
use crate::test_runner::{TestRequest, TestRunner, TestRunnerEvent};
use graphyne_core::testing::{Framework, TestItem};
use crate::theme::{self, c, color, color_a};
use crate::window_frame::{TitleBar, own_controls};
use gpui::prelude::*;
use gpui::{
    AnyElement, App, Context, CursorStyle, Entity, FocusHandle, Focusable, ModifiersChangedEvent, MouseButton,
    MouseMoveEvent, PathPromptOptions, Pixels, SharedString, Subscription, TitlebarOptions, Window, WindowBounds, WindowControlArea,
    WindowDecorations, WindowHandle, WindowOptions, div, point, px, size,
};
use graphyne_core::LanguageId;
use graphyne_core::session::{self, ProjectState, WindowState};
use graphyne_core::run::{RunPlan, ShellKind};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Title-bar dropdowns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Menu {
    /// The ☰ at the left of the title bar: new / open / save / close.
    File,
    Projects,
    Run,
    App,
    /// "+" in the left panel: init.lua, plugins folder, plugin tabs.
    Plugins,
    /// Status bar: the project's Python interpreter.
    Python,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LeftTab {
    Files,
    Search,
    Git,
    History,
    /// A tab registered by a Lua plugin (`graphyne.ui.register_tab`).
    Plugin(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RightTab {
    Structure,
    Secrets,
    Database,
    Plugin(u64),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BottomView {
    Terminal,
    Debug,
    Tests,
    /// Problems and TODO of the project.
    Problems,
    /// The HTTP client's answers.
    Http,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Splitter {
    Left,
    Right,
    Bottom,
    /// Between the two halves of a split editor.
    Center,
}

/// The project's Python environment (`.venv` with debugpy) for Run and Debug.
#[derive(Clone, PartialEq)]
enum PyEnv {
    /// Not looked at yet this session.
    Unknown,
    /// Being checked / created; the status bar shows this text.
    Working(SharedString),
    Ready,
    /// Poetry / Pipenv / conda project: its tool owns the environment.
    Skipped,
    Failed,
}

/// Run / Debug requests waiting for the Python environment.
enum AfterEnv {
    Run(PathBuf, Option<RunSettings>),
    Debug(PathBuf, Option<RunSettings>),
    PipInstall(String),
    Tests(Framework, PathBuf, Vec<TestItem>, bool),
}

/// What the file watcher saw, before debouncing.
enum FsChange {
    /// HEAD / index / refs.
    Git,
    /// A package installed or removed in the project's virtualenv.
    Packages,
    File(PathBuf),
}

#[derive(Clone)]
struct Notification {
    text: SharedString,
    error: bool,
}

pub struct Workspace {
    focus_handle: FocusHandle,
    root: PathBuf,
    project_name: SharedString,
    branch: Option<SharedString>,
    left: bool,
    right: bool,
    bottom: bool,
    left_tab: LeftTab,
    right_tab: RightTab,
    file_tree: Entity<FileTree>,
    db_store: Entity<DbStore>,
    db_panel: Entity<DatabasePanel>,
    /// The New / Edit Connection dialog while it is open.
    db_form: Option<Entity<ConnectionForm>>,
    _db_form_sub: Option<Subscription>,
    find: Entity<FindPanel>,
    git: Entity<GitPanel>,
    history: Entity<HistoryPanel>,
    /// The editor halves: [left, right]. The right one shows only while it has tabs.
    panes: [Entity<EditorPane>; 2],
    /// The right half has the focus (only while it shows).
    right_active: bool,
    /// The left half's share of the width when split.
    split_ratio: f32,
    terminal: Entity<TerminalPanel>,
    lsp_store: Entity<crate::lsp_store::LspStore>,
    debugger: Entity<crate::debugger::Debugger>,
    debug_panel: Entity<crate::debug_panel::DebugPanel>,
    test_runner: Entity<TestRunner>,
    problems: Entity<ProblemsPanel>,
    http: Entity<HttpPanel>,
    bottom_view: BottomView,
    detached: Option<WindowHandle<DetachedTerminal>>,
    search: Option<(Entity<SearchView>, Subscription)>,
    /// The branch popup under the title bar.
    branches: Option<(Entity<BranchesPopup>, Subscription)>,
    /// The merge window of a conflicted file.
    merge_view: Option<(Entity<MergeView>, Subscription)>,
    /// Versions of the project's files (Local History); `None` without a state folder.
    local_history: Option<std::sync::Arc<graphyne_core::local_history::LocalHistory>>,
    history_view: Option<(Entity<HistoryView>, Subscription)>,
    /// Compare with Current (a branch against the current one).
    compare_view: Option<(Entity<BranchCompareView>, Subscription)>,
    /// A file's, some lines' or a commit's Git history.
    git_log_view: Option<(Entity<GitLogView>, Subscription)>,
    /// Interactive rebase from a commit in History.
    rebase_view: Option<(Entity<RebaseView>, Subscription)>,
    /// Run configurations (.graphyne/run.json) and the one picked next to ▷ (None: the file
    /// in the editor).
    run_configs: RunConfigs,
    run_choice: Option<String>,
    run_form: Option<(Entity<RunConfigForm>, Subscription)>,
    /// A merge was waiting at the last Git refresh (the Git tab opens when one starts).
    was_merging: bool,
    /// Files in the order they were last in front, newest first.
    recent_files: Vec<PathBuf>,
    /// Back / Forward (Ctrl+Alt+Left / Right): places the caret jumped away from.
    nav_back: Vec<(PathBuf, usize, usize)>,
    nav_forward: Vec<(PathBuf, usize, usize)>,
    files: Arc<Vec<String>>,
    indexing: bool,
    toolchains: HashMap<LanguageId, Option<SharedString>>,
    probing: HashSet<LanguageId>,
    notifications: Vec<Notification>,
    unread: bool,
    show_notifications: bool,
    menu: Option<Menu>,
    recent: Vec<PathBuf>,
    /// Run-menu presets for this project, with "installed" flags.
    run_presets: Vec<(&'static graphyne_core::presets::Preset, bool)>,
    /// Live-reload preview server, started by the first Run on an HTML/CSS file.
    live_server: Option<Arc<graphyne_core::live_server::LiveServer>>,
    last_shift: Option<Instant>,
    shift_down: bool,
    left_width: Pixels,
    right_width: Pixels,
    bottom_height: Pixels,
    dragging: Option<Splitter>,
    py_env: PyEnv,
    after_env: Vec<AfterEnv>,
    /// The project's package list (requirements.txt / pyproject.toml) isn't installed in .venv:
    /// ask (packages it lists, whether an earlier version was installed, the file, uv sync).
    ask_requirements: Option<(usize, bool, graphyne_core::python_env::DepsFile, bool)>,
    /// "Not now" — no more asking this session unless the package list changes.
    requirements_snoozed: bool,
    /// Background install of the project's packages (status bar text).
    pip_status: Option<SharedString>,
    /// The project's Python as the status bar shows it ("Python 3.12.4 (.venv)").
    python_label: Option<SharedString>,
    python_label_asked: bool,
    /// Interpreters for the status-bar menu (None while looking for them).
    interpreters: Option<Vec<graphyne_core::python_env::Interpreter>>,
    /// "Recreate .venv with …" clicked once: the base it would use (a second click confirms).
    venv_confirm: Option<PathBuf>,
    /// The automatic installer and why, and whether uv is on this computer (menu).
    auto_installer: (graphyne_core::python_env::Installer, &'static str),
    uv_here: bool,
    /// uv couldn't install the project's packages: offer pip (the error).
    pip_offer: Option<SharedString>,
    /// No Python on this computer for Run / Debug: offer to install this version.
    python_offer: Option<&'static str>,
    /// "Install intelephense?" for the language of a file just opened (its server is missing).
    lsp_offer: Option<(LanguageId, graphyne_lsp::managed::Offer)>,
    /// Servers whose offer got "Not now" this session.
    lsp_declined: HashSet<&'static str>,
    /// Packages changed in the project's environment: refresh the language server soon.
    packages_refresh: Option<gpui::Task<()>>,
    /// Languages of the project with a toolchain (External Libraries).
    library_langs: Vec<LanguageId>,
    /// Compilers / runtimes Run needs that aren't installed (status bar, messages).
    missing_tools: HashMap<LanguageId, graphyne_core::toolchain::MissingTool>,
    /// Languages already checked for a missing compiler this session.
    checked_tools: HashSet<LanguageId>,
    window_handle: gpui::AnyWindowHandle,
    _watcher: Option<notify::RecommendedWatcher>,
    _subs: Vec<Subscription>,
}

impl Focusable for Workspace {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Workspace {
    /// `state`: this project's layout from the last session (tabs, panels, …), if any.
    pub fn new(root: PathBuf, state: Option<ProjectState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let file_tree = cx.new(|cx| FileTree::new(root.clone(), cx));
        let run_configs = graphyne_core::run_config::load(&root);
        // Local History lives in the project's state folder; old versions are dropped at start.
        let local_history = graphyne_core::session::project_data_dir(&root).map(|dir| std::sync::Arc::new(graphyne_core::local_history::LocalHistory::open(&root, &dir)));
        if let Some(h) = local_history.clone() {
            cx.background_spawn(async move {
                if let Err(e) = h.prune() {
                    log::warn!("local history: {e:#}");
                }
            })
            .detach();
        }
        file_tree.update(cx, |t, _| t.history = local_history.clone());
        let find = cx.new(|cx| FindPanel::new(root.clone(), cx));
        let git = cx.new(|cx| GitPanel::new(root.clone(), cx));
        let history = cx.new(|cx| HistoryPanel::new(root.clone(), cx));
        let lsp_store = cx.new(|_| crate::lsp_store::LspStore::new(root.clone()));
        let pane = cx.new(|cx| EditorPane::new(root.clone(), lsp_store.clone(), cx));
        // The right half of a split: always there, shown while it has tabs.
        let pane2 = cx.new(|cx| EditorPane::new(root.clone(), lsp_store.clone(), cx));
        let debugger = cx.new(|_| crate::debugger::Debugger::new(root.clone()));
        let debug_panel = cx.new(|cx| crate::debug_panel::DebugPanel::new(debugger.clone(), cx));
        let test_runner = cx.new(|_| TestRunner::new(root.clone()));
        let problems = cx.new(|cx| ProblemsPanel::new(root.clone(), lsp_store.clone(), vec![pane.downgrade(), pane2.downgrade()], cx));
        test_runner.update(cx, |r, cx| r.set_debugger(debugger.clone(), cx));
        for p in [&pane, &pane2] {
            p.update(cx, |p, _| {
                p.debugger = Some(debugger.clone());
                p.tests = Some(test_runner.clone());
            });
        }
        git.update(cx, |g, _| {
            g.panes = vec![pane.downgrade(), pane2.downgrade()];
            g.history = local_history.clone();
        });
        for p in [&pane, &pane2] {
            p.update(cx, |p, _| p.history = local_history.clone());
        }
        // Line-level staging: diff views tick blocks, the Git tab commits them.
        let hunk_excluded = crate::diff_view::HunkSelection::default();
        git.update(cx, |g, _| g.hunk_excluded = hunk_excluded.clone());
        for p in [&pane, &pane2] {
            p.update(cx, |p, _| p.hunk_excluded = hunk_excluded.clone());
        }
        let db_store = cx.new(|_| DbStore::new(root.clone()));
        let db_panel = cx.new(|cx| DatabasePanel::new(db_store.clone(), cx));
        for p in [&pane, &pane2] {
            p.update(cx, |p, _| p.db = Some(db_store.clone()));
        }
        debugger.update(cx, |d, cx| d.load(cx));
        let terminal = cx.new(|cx| TerminalPanel::new(root.clone(), cx));

        let mut subs = Vec::new();
        subs.push(cx.subscribe_in(&db_panel, window, |this, _, ev, window, cx| match ev {
            DbPanelEvent::OpenTable(db, schema, table) => {
                let (db, schema, table) = (db.clone(), schema.clone(), table.clone());
                this.pane().update(cx, |p, cx| p.open_db_table(db, schema, table, window, cx));
            }
            DbPanelEvent::NewServer(mysql) => this.open_connection_form(None, if *mysql { Engine::Mysql } else { Engine::Postgres }, window, cx),
            DbPanelEvent::EditConnection(id) => this.open_connection_form(Some(id.clone()), Engine::Postgres, window, cx),
            DbPanelEvent::Removed(id) => {
                let id = id.clone();
                for p in this.panes.clone() {
                    p.update(cx, |p, cx| p.close_db_tabs(&id, window, cx));
                }
            }
            DbPanelEvent::OpenConsole(db, sql) => {
                let (db, sql) = (db.clone(), sql.clone());
                this.pane().update(cx, |p, cx| p.open_db_console(db, sql, window, cx));
            }
            DbPanelEvent::Notify(text, error) => {
                this.notify_user(text.clone(), *error, cx);
                if *error {
                    this.show_notifications = true;
                    this.unread = false;
                }
            }
        }));
        subs.push(cx.subscribe_in(&file_tree, window, |this, _, ev, window, cx| match ev {
            FileTreeEvent::OpenFile(path) => this.open_file(path.clone(), None, window, cx),
            FileTreeEvent::PreviewFile(path) if graphyne_db::is_sqlite_file(path) => this.open_database_file(path.clone(), cx),
            FileTreeEvent::PreviewFile(path) => {
                if path.exists() {
                    let path = path.clone();
                    this.pane().update(cx, |p, cx| p.open_with_focus(path, None, false, window, cx));
                }
            }
            FileTreeEvent::Renamed(from, to) => {
                let (from, to) = (from.clone(), to.clone());
                for p in this.panes.clone() {
                    p.update(cx, |p, cx| p.paths_moved(&from, &to, cx));
                }
                // The history goes with the file.
                if let Some(h) = this.local_history.clone() {
                    let (from, to) = (from.clone(), to.clone());
                    cx.background_spawn(async move {
                        if let Err(e) = h.moved(&from, &to) {
                            log::warn!("local history: {e:#}");
                        }
                    })
                    .detach();
                }
                this.git.update(cx, |g, cx| g.refresh(cx));
            }
            FileTreeEvent::Deleted(path) => {
                let path = path.clone();
                for p in this.panes.clone() {
                    p.update(cx, |p, cx| p.paths_deleted(&path, window, cx));
                }
                this.git.update(cx, |g, cx| g.refresh(cx));
            }
            FileTreeEvent::ShowHistory(path, is_dir) => this.open_history(Some(path.clone()), *is_dir, window, cx),
            FileTreeEvent::GitHistory(path) => this.open_file_log(path.clone(), None, window, cx),
            FileTreeEvent::Error(text) => {
                this.notify_user(text.clone(), true, cx);
                this.show_notifications = true;
                this.unread = false;
            }
        }));
        let panel_handler = |this: &mut Self, ev: &PanelEvent, window: &mut Window, cx: &mut Context<Self>| match ev {
            PanelEvent::OpenFileAt(path, line, col) => this.open_file(path.clone(), Some((*line, *col)), window, cx),
            PanelEvent::OpenDiff(path) => {
                let path = path.clone();
                this.pane().update(cx, |p, cx| p.open_diff(path, window, cx));
            }
            PanelEvent::OpenMerge(path) => this.open_merge(path.clone(), window, cx),
            PanelEvent::ReplaceInFiles(files) => this.replace_in_files(files.clone(), cx),
            PanelEvent::GitChanged(map, branch) => {
                this.branch = branch.clone().map(SharedString::from);
                // A pull / switch stopped on conflicts: show them.
                let merging = this.git.read(cx).merge.is_some();
                if merging && !this.was_merging {
                    this.left = true;
                    this.left_tab = LeftTab::Git;
                }
                this.was_merging = merging;
                let map = map.clone();
                this.file_tree.update(cx, |t, cx| t.set_git_status(map, cx));
                for e in this.editors(cx) {
                    e.update(cx, |e, cx| e.git_changed(cx));
                }
                cx.notify();
            }
            PanelEvent::Notify(text, error) => {
                this.notify_user(text.clone(), *error, cx);
                if *error {
                    this.show_notifications = true;
                    this.unread = false;
                }
            }
            PanelEvent::ShowBranches => this.toggle_branches(window, cx),
            PanelEvent::GitOpDone => this.history.update(cx, |h, cx| h.refresh(cx)),
            PanelEvent::ShowGitTab => {
                this.left = true;
                this.left_tab = LeftTab::Git;
                cx.notify();
            }
            PanelEvent::OpenCompare { path, labels, left, right } => {
                let (path, labels, left, right) = (path.clone(), labels.clone(), left.clone(), right.clone());
                this.pane().update(cx, |p, cx| p.open_compare(path, labels, left, right, window, cx));
            }
            PanelEvent::ShowCommit(id) => this.open_git_log(LogSource::Commit(id.clone()), window, cx),
            PanelEvent::Rebase(id) => this.open_rebase(id.clone(), window, cx),
            PanelEvent::RunOp(op) => {
                let op = op.clone();
                this.git.update(cx, |g, cx| g.run_op(op, cx));
            }
            PanelEvent::CherryPick(id, summary) => {
                let op = GitOp::CherryPick { id: id.clone(), summary: summary.clone() };
                this.git.update(cx, |g, cx| g.run_op(op, cx));
            }
        };
        subs.push(cx.subscribe_in(&find, window, move |this, _, ev, window, cx| panel_handler(this, ev, window, cx)));
        subs.push(cx.subscribe_in(&git, window, move |this, _, ev, window, cx| panel_handler(this, ev, window, cx)));
        subs.push(cx.subscribe_in(&history, window, move |this, _, ev, window, cx| panel_handler(this, ev, window, cx)));
        // The title bar shows the branch's push / pull counts and the running Git command.
        subs.push(cx.observe(&git, |_, _, cx| cx.notify()));
        let pane_handler = |this: &mut Self, ev: &PaneEvent, window: &mut Window, cx: &mut Context<Self>| match ev {
            PaneEvent::Saved => {
                // An environment file may have been saved: `.http` files see its variables.
                for e in this.editors(cx) {
                    e.update(cx, |e, cx| e.refresh_http(cx));
                }
                this.problems.update(cx, |p, cx| p.rescan(cx));
                this.git.update(cx, |g, cx| g.refresh(cx));
                cx.notify();
            }
            PaneEvent::Changed => {
                this.problems.update(cx, |_, cx| cx.notify());
                this.attach_previews(cx);
                this.split_changed(window, cx);
                this.note_recent(cx);
                this.probe_active_toolchain(cx);
                this.git.update(cx, |_, cx| cx.notify());
                cx.notify();
            }
            PaneEvent::OpenLocation(path, line, col) => this.open_file(path.clone(), Some((*line, *col)), window, cx),
            PaneEvent::Jumped(path, row, col) => this.record_location((path.clone(), *row, *col)),
            PaneEvent::ApplyEdits(files) => this.apply_file_edits(files.clone(), cx),
            PaneEvent::Notify(msg) => this.notify_user(msg.clone(), false, cx),
            PaneEvent::PipInstall(package) => this.pip_install(package.clone(), window, cx),
            PaneEvent::RunTests(fw, path, items, debug) => this.run_tests(*fw, path.clone(), items.clone(), *debug, window, cx),
            PaneEvent::RunHttp(path, line, text) => this.run_http(path.clone(), *line, text.clone(), cx),
        };
        subs.push(cx.subscribe_in(&pane, window, move |this, _, ev, window, cx| pane_handler(this, ev, window, cx)));
        subs.push(cx.subscribe_in(&pane2, window, move |this, _, ev, window, cx| pane_handler(this, ev, window, cx)));
        subs.push(cx.on_focus_in(&pane.read(cx).root_focus(), window, |this, _, cx| {
            if this.right_active {
                this.right_active = false;
                cx.notify();
            }
        }));
        subs.push(cx.on_focus_in(&pane2.read(cx).root_focus(), window, |this, _, cx| {
            if !this.right_active {
                this.right_active = true;
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&lsp_store, |this, _, ev, cx| match ev {
            crate::lsp_store::LspStoreEvent::Notify(msg, err) => this.notify_user(msg.clone(), *err, cx),
            crate::lsp_store::LspStoreEvent::OfferInstall(lang) => {
                let offer = this.lsp_store.read(cx).offer(*lang);
                if let Some(offer) = offer.filter(|o| !this.lsp_declined.contains(o.server)) {
                    if this.lsp_offer.is_none() {
                        this.lsp_offer = Some((*lang, offer));
                        cx.notify();
                    }
                }
            }
            crate::lsp_store::LspStoreEvent::ApplyEdit { client, id, edits } => {
                this.apply_file_edits(edits.clone(), cx);
                client.respond(id.clone(), serde_json::json!({ "applied": true }));
            }
        }));
        subs.push(cx.observe(&lsp_store, |_, _, cx| cx.notify()));
        subs.push(cx.subscribe_in(&terminal, window, |this, _, ev, window, cx| match ev {
            TerminalPanelEvent::OpenFile(path, line, col) => this.open_file(path.clone(), Some((*line, *col)), window, cx),
            TerminalPanelEvent::ToggleDetach => this.toggle_detach(window, cx),
            TerminalPanelEvent::ShowDebug => {
                this.bottom_view = BottomView::Debug;
                cx.notify();
            }
            TerminalPanelEvent::ShowTests => {
                this.bottom_view = BottomView::Tests;
                cx.notify();
            }
            TerminalPanelEvent::ShowProblems(mode) => {
                let mode = *mode;
                this.show_problems(mode, cx);
            }
            TerminalPanelEvent::ShowHttp => {
                this.bottom_view = BottomView::Http;
                cx.notify();
            }
        }));
        let http = cx.new(|cx| HttpPanel::new(root.clone(), cx));
        subs.push(cx.subscribe_in(&http, window, |this, _, ev, window, cx| match ev {
            HttpEvent::OpenAt(path, line) => this.open_file(path.clone(), Some((*line, 0)), window, cx),
            HttpEvent::ShowTerminal => {
                this.bottom_view = BottomView::Terminal;
                cx.notify();
            }
            HttpEvent::Notify(msg, error) => this.notify_user(msg.clone(), *error, cx),
        }));
        subs.push(cx.subscribe_in(&problems, window, |this, _, ev, window, cx| match ev {
            ProblemsEvent::OpenAt(path, line, col) => this.open_file(path.clone(), Some((*line, *col)), window, cx),
            ProblemsEvent::ShowTerminal => {
                this.bottom_view = BottomView::Terminal;
                cx.notify();
            }
        }));
        subs.push(cx.subscribe_in(&test_runner, window, |this, _, ev, window, cx| match ev {
            TestRunnerEvent::Started => {
                this.bottom = true;
                this.bottom_view = BottomView::Tests;
                cx.notify();
            }
            TestRunnerEvent::OpenAt(path, line) => this.open_file(path.clone(), Some((*line, 0)), window, cx),
            TestRunnerEvent::ShowTerminal => {
                this.bottom_view = BottomView::Terminal;
                cx.notify();
            }
            TestRunnerEvent::InstallPackage(package) => this.pip_install(package.clone(), window, cx),
            TestRunnerEvent::ShowResults => {
                this.bottom = true;
                this.bottom_view = BottomView::Tests;
                cx.notify();
            }
        }));
        subs.push(cx.subscribe(&debug_panel, |this, _, ev, cx| match ev {
            crate::debug_panel::DebugPanelEvent::ShowTerminal => {
                this.bottom_view = BottomView::Terminal;
                cx.notify();
            }
        }));
        subs.push(cx.subscribe_in(&debugger, window, |this, _, ev, window, cx| match ev {
            crate::debugger::DebuggerEvent::Reveal(path, line) => {
                let path = path.clone();
                this.open_file(path, Some((*line, 0)), window, cx);
            }
            crate::debugger::DebuggerEvent::Notify(msg, err) => this.notify_user(msg.clone(), *err, cx),
            crate::debugger::DebuggerEvent::Started => {
                this.bottom = true;
                this.bottom_view = BottomView::Debug;
                cx.notify();
            }
            crate::debugger::DebuggerEvent::RunInTerminal(title, cwd, args, env) => {
                let (title, cwd, args, env) = (title.clone(), cwd.clone(), args.clone(), env.clone());
                this.terminal.update(cx, |t, cx| t.run_process_in_tab(&title, cwd, args, env, cx));
                cx.notify();
            }
        }));
        // FocusLost auto-save + refresh on re-activation.
        subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if window.is_window_active() {
                crate::lua_bridge::set_active(cx.entity().downgrade(), window.window_handle(), cx);
                this.refresh_project(cx);
            } else {
                let tasks = this.save_all_panes(cx);
                for t in tasks {
                    t.detach();
                }
            }
        }));
        subs.push(cx.observe(&pane, |_, _, cx| cx.notify()));
        if let Some(updater) = crate::updater::get(cx) {
            subs.push(cx.observe(&updater, |_, _, cx| cx.notify()));
        }
        if let Some(gallery) = crate::gallery::get(cx) {
            subs.push(cx.observe(&gallery, |_, _, cx| cx.notify()));
        }

        let mut ws = Self {
            focus_handle: cx.focus_handle(),
            project_name: graphyne_core::project::project_name(&root).into(),
            root,
            branch: None,
            left: true,
            right: false,
            bottom: true,
            left_tab: LeftTab::Files,
            right_tab: RightTab::Structure,
            file_tree,
            db_store,
            db_panel,
            db_form: None,
            _db_form_sub: None,
            find,
            git,
            history,
            panes: [pane, pane2],
            right_active: false,
            split_ratio: 0.5,
            terminal,
            lsp_store,
            debugger,
            debug_panel,
            test_runner,
            problems,
            http,
            bottom_view: BottomView::Terminal,
            detached: None,
            search: None,
            branches: None,
            merge_view: None,
            local_history,
            history_view: None,
            compare_view: None,
            git_log_view: None,
            rebase_view: None,
            run_configs,
            run_choice: None,
            run_form: None,
            was_merging: false,
            recent_files: Vec::new(),
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            files: Arc::new(Vec::new()),
            indexing: true,
            toolchains: HashMap::new(),
            probing: HashSet::new(),
            notifications: Vec::new(),
            unread: false,
            show_notifications: false,
            menu: None,
            recent: Vec::new(),
            run_presets: Vec::new(),
            live_server: None,
            last_shift: None,
            shift_down: false,
            left_width: px(300.),
            right_width: px(300.),
            bottom_height: px(260.),
            dragging: None,
            py_env: PyEnv::Unknown,
            after_env: Vec::new(),
            ask_requirements: None,
            requirements_snoozed: false,
            pip_status: None,
            python_label: None,
            python_label_asked: false,
            interpreters: None,
            venv_confirm: None,
            packages_refresh: None,
            auto_installer: graphyne_core::python_env::auto_installer(),
            uv_here: false,
            pip_offer: None,
            python_offer: None,
            lsp_offer: None,
            lsp_declined: HashSet::new(),
            library_langs: Vec::new(),
            missing_tools: HashMap::new(),
            checked_tools: HashSet::new(),
            window_handle: window.window_handle(),
            _watcher: None,
            _subs: subs,
        };
        if let Some(state) = state {
            ws.apply_state(state, window, cx);
        }
        // Keep the session current even if Graphyne is killed: save when the window loses focus.
        ws._subs.push(cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.save_state(window, cx);
            }
        }));
        crate::lua_bridge::register(cx.entity().downgrade(), window.window_handle(), cx);
        ws.index_project(cx);
        ws.start_watcher(cx);
        ws.check_requirements(cx);
        // UI tests open no shell (the terminal has its own tests in graphyne-terminal).
        if !cfg!(test) {
            ws.terminal.update(cx, |t, cx| t.ensure_terminal(cx));
        }
        let (dbg, tests, problems, http) = (ws.debugger.clone(), ws.test_runner.clone(), ws.problems.clone(), ws.http.clone());
        ws.terminal.update(cx, |t, cx| {
            t.debugger = Some(dbg);
            t.tests = Some(tests);
            t.set_problems(problems, cx);
            t.set_http(http, cx);
        });
        window.focus(&ws.focus_handle);
        ws
    }

    // ---------------------------------------------------------------- session

    /// Open editors (for settings that change how they look).
    pub fn editors(&self, cx: &App) -> Vec<Entity<crate::editor::Editor>> {
        self.panes.iter().flat_map(|p| p.read(cx).editors().cloned().collect::<Vec<_>>()).collect()
    }

    /// The focused half's SQL console, if that tab is one (UI tests).
    #[cfg(test)]
    pub(crate) fn active_db_console(&self, cx: &App) -> Option<Entity<crate::database::DbConsole>> {
        self.pane().read(cx).active_db_console()
    }

    /// The terminal panel (UI tests).
    #[cfg(test)]
    pub(crate) fn terminal_panel(&self) -> Entity<TerminalPanel> {
        self.terminal.clone()
    }

    /// The notifications shown, newest first (UI tests).
    #[cfg(test)]
    pub(crate) fn notification_texts(&self) -> Vec<String> {
        self.notifications.iter().map(|n| n.text.to_string()).collect()
    }

    /// Tabs in the left and the right half (UI tests).
    #[cfg(test)]
    pub(crate) fn half_lengths(&self, cx: &App) -> [usize; 2] {
        [self.panes[0].read(cx).len(), self.panes[1].read(cx).len()]
    }

    /// The editor of the focused half's active tab (UI tests).
    #[cfg(test)]
    pub(crate) fn active_editor(&self, cx: &App) -> Option<Entity<crate::editor::Editor>> {
        self.pane().read(cx).active_editor()
    }

    /// The editor half with the focus (the only one when not split).
    fn pane(&self) -> &Entity<EditorPane> {
        &self.panes[usize::from(self.right_active)]
    }

    fn is_split(&self, cx: &App) -> bool {
        self.panes[1].read(cx).len() > 0
    }

    /// Every editor's unsaved text to disk, in both halves.
    pub(crate) fn save_all_panes(&self, cx: &mut Context<Self>) -> Vec<gpui::Task<()>> {
        self.panes.clone().into_iter().flat_map(|p| p.update(cx, |p, cx| p.save_all(cx))).collect()
    }

    /// A half's tabs changed: the split closes when its right half has no tabs left.
    fn split_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.right_active && !self.is_split(cx) {
            self.right_active = false;
            self.panes[0].read(cx).focus_active(window, cx);
        }
        let split = self.is_split(cx);
        for (i, p) in self.panes.clone().into_iter().enumerate() {
            p.update(cx, |p, _| p.side = if split { Some(i == 1) } else { None });
        }
        cx.notify();
    }

    /// Ctrl+\: the active tab moves to the other half (splitting the editor, or closing the
    /// split when the right half's last tab goes back).
    fn split_move(&mut self, _: &SplitMove, window: &mut Window, cx: &mut Context<Self>) {
        let from = usize::from(self.right_active);
        let to = 1 - from;
        let ix = self.panes[from].read(cx).active_index();
        let Some(item) = self.panes[from].update(cx, |p, cx| p.take_item(ix, cx)) else { return };
        self.right_active = to == 1;
        self.panes[to].update(cx, |p, cx| p.insert_item(item, None, window, cx));
        self.split_changed(window, cx);
    }

    pub fn root(&self) -> &std::path::Path {
        &self.root
    }

    /// Put back the layout saved by [`Self::project_state`].
    fn apply_state(&mut self, s: ProjectState, window: &mut Window, cx: &mut Context<Self>) {
        graphyne_core::python_env::set_chosen(&self.root, s.python.clone());
        graphyne_core::python_env::set_installer_choice(&self.root, s.python_installer.as_deref().and_then(graphyne_core::python_env::Installer::from_name));
        self.run_choice = s.run_config.filter(|name| self.run_configs.configurations.iter().any(|c| &c.name == name));
        self.left = s.left;
        self.right = s.right;
        self.bottom = s.bottom;
        let plugin_tab = |t: &str| t.strip_prefix("plugin:").and_then(|id| id.parse::<u64>().ok());
        self.left_tab = match s.left_tab.as_str() {
            "search" => LeftTab::Search,
            "git" => LeftTab::Git,
            "history" => LeftTab::History,
            t => plugin_tab(t).map(LeftTab::Plugin).unwrap_or(LeftTab::Files),
        };
        self.right_tab = match s.right_tab.as_str() {
            "secrets" => RightTab::Secrets,
            "database" => RightTab::Database,
            t => plugin_tab(t).map(RightTab::Plugin).unwrap_or(RightTab::Structure),
        };
        self.left_width = px(s.left_width.clamp(160., 1200.));
        self.right_width = px(s.right_width.clamp(180., 1200.));
        self.bottom_height = px(s.bottom_height.clamp(80., 1400.));
        self.file_tree.update(cx, |t, cx| t.restore_expanded(s.expanded, cx));
        self.db_panel.update(cx, |p, cx| p.restore_expanded(s.db_expanded, cx));
        self.panes[0].update(cx, |p, cx| p.restore(s.tabs, s.active_tab, window, cx));
        self.panes[1].update(cx, |p, cx| p.restore(s.split_tabs, s.split_active, window, cx));
        self.split_ratio = s.split_ratio.clamp(0.2, 0.8);
    }

    /// Everything worth restoring next time: tabs with cursors, panels, window placement.
    pub fn project_state(&self, window: &Window, cx: &App) -> ProjectState {
        let (tabs, active_tab) = self.panes[0].read(cx).tab_states(cx);
        let (split_tabs, split_active) = self.panes[1].read(cx).tab_states(cx);
        let (bounds, maximized) = match window.window_bounds() {
            WindowBounds::Windowed(b) => (b, false),
            WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b) => (b, true),
        };
        ProjectState {
            root: self.root.clone(),
            window: Some(WindowState {
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y),
                width: f32::from(bounds.size.width),
                height: f32::from(bounds.size.height),
                maximized,
            }),
            left: self.left,
            right: self.right,
            bottom: self.bottom,
            left_tab: match self.left_tab {
                LeftTab::Files => "files".into(),
                LeftTab::Search => "search".into(),
                LeftTab::Git => "git".into(),
                LeftTab::History => "history".into(),
                LeftTab::Plugin(id) => format!("plugin:{id}"),
            },
            right_tab: match self.right_tab {
                RightTab::Structure => "structure".into(),
                RightTab::Secrets => "secrets".into(),
                RightTab::Database => "database".into(),
                RightTab::Plugin(id) => format!("plugin:{id}"),
            },
            left_width: f32::from(self.left_width),
            right_width: f32::from(self.right_width),
            bottom_height: f32::from(self.bottom_height),
            tabs,
            active_tab,
            split_tabs,
            split_active,
            split_ratio: self.split_ratio,
            expanded: self.file_tree.read(cx).expanded_dirs(),
            db_expanded: self.db_panel.read(cx).expanded_keys(cx),
            python: graphyne_core::python_env::chosen(&self.root),
            python_installer: graphyne_core::python_env::installer_choice(&self.root).map(|i| i.name().to_string()),
            run_config: self.run_choice.clone(),
        }
    }

    /// Save this project's layout in the background.
    fn save_state(&self, window: &Window, cx: &mut Context<Self>) {
        let state = self.project_state(window, cx);
        cx.background_spawn(async move {
            if let Err(e) = session::save_project(&state) {
                log::warn!("session: {e:#}");
            }
        })
        .detach();
    }

    /// File › Close Project: save, close this window, and show the Welcome screen when no
    /// other project is open. A closed project is not reopened on the next launch.
    fn close_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tasks = self.save_all_panes(cx);
        let state = self.project_state(window, cx);
        self.lsp_store.read(cx).shutdown_all();
        if let Some(detached) = self.detached.take() {
            detached.update(cx, |_, window, _| window.remove_window()).ok();
        }
        crate::project_closed(state, cx);
        let handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            for t in tasks {
                t.await;
            }
            cx.update(|cx| {
                handle.update(cx, |_, window, _| window.remove_window()).ok();
                crate::window_closed(cx);
            })
            .ok();
        })
        .detach();
    }

    // ---------------------------------------------------------------- project services

    fn index_project(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let lib_root = self.root.clone();
        self.indexing = true;
        cx.spawn(async move |this, cx| {
            let files = cx.background_spawn(async move { graphyne_core::project::walk_project_files(&root, 200_000) }).await;
            let mut langs: Vec<LanguageId> = Vec::new();
            for f in files.iter().take(5000) {
                let l = LanguageId::from_path(std::path::Path::new(f));
                if l.info().toolchain.is_some() && !langs.contains(&l) {
                    langs.push(l);
                }
            }
            let files = Arc::new(files);
            let langs_for_later = langs.clone();
            this.update(cx, |this, cx| {
                this.files = files.clone();
                this.library_langs = langs_for_later;
                this.indexing = false;
                if let Some((s, _)) = &this.search {
                    s.update(cx, |s, cx| s.set_files(files, cx));
                }
                cx.notify();
            })
            .ok();
            // External Libraries: detected SDKs / toolchains.
            let probes = cx
                .background_spawn(async move {
                    let mut seen = HashSet::new();
                    langs
                        .into_iter()
                        .filter_map(|l| library_label(l, &lib_root).map(|v| (l, v)))
                        .filter(|(_, v)| seen.insert(v.clone()))
                        .map(|(l, v)| (l, v, graphyne_core::libraries::entries_for(l, &lib_root)))
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                let libs = probes.iter().map(|(_, v, entries)| (SharedString::from(format!("< {v} >")), entries.clone())).collect();
                for (l, v, _) in probes {
                    this.toolchains.insert(l, Some(v.into()));
                }
                this.file_tree.update(cx, |t, cx| t.set_libraries(libs, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Recursive file watcher (ReadDirectoryChangesW / inotify / FSEvents) on a background
    /// thread; bursts are debounced and coalesced before touching the UI.
    fn start_watcher(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let (tx, rx) = flume::unbounded::<FsChange>();
        cx.spawn(async move |this, cx| {
            let watch_root = root.clone();
            let watcher = cx
                .background_spawn(async move {
                    use notify::Watcher;
                    let classify_root = watch_root.clone();
                    let mut w = notify::recommended_watcher(move |res: notify::Result<notify::Event>| {
                        let Ok(ev) = res else { return };
                        if matches!(ev.kind, notify::EventKind::Access(_)) {
                            return;
                        }
                        for p in ev.paths {
                            if is_package_change(&classify_root, &p) {
                                let _ = tx.send(FsChange::Packages);
                            } else if let Some(git_only) = classify_fs_change(&classify_root, &p) {
                                let _ = tx.send(if git_only { FsChange::Git } else { FsChange::File(p) });
                            }
                        }
                    })
                    .ok()?;
                    w.watch(&watch_root, notify::RecursiveMode::Recursive).ok()?;
                    Some(w)
                })
                .await;
            let Some(watcher) = watcher else { return };
            if this.update(cx, |this, _| this._watcher = Some(watcher)).is_err() {
                return;
            }
            while let Ok(first) = rx.recv_async().await {
                cx.background_executor().timer(Duration::from_millis(300)).await;
                let mut files: Vec<PathBuf> = Vec::new();
                let mut git = false;
                let mut packages = false;
                for change in std::iter::once(first).chain(rx.try_iter()) {
                    match change {
                        FsChange::Git => git = true,
                        FsChange::Packages => packages = true,
                        FsChange::File(p) => {
                            if !files.contains(&p) {
                                files.push(p);
                            }
                        }
                    }
                }
                let alive = this.update(cx, |this, cx| {
                    if packages {
                        this.packages_changed(cx);
                    }
                    if git || !files.is_empty() {
                        this.on_fs_change(files, git, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn on_fs_change(&mut self, files: Vec<PathBuf>, git_only: bool, cx: &mut Context<Self>) {
        if let (Some(server), false) = (&self.live_server, files.is_empty()) {
            server.reload();
        }
        // Open diffs follow saves, external edits and commits (HEAD moves).
        let diffs: Vec<_> = self.panes.iter().flat_map(|p| p.read(cx).diff_views().cloned().collect::<Vec<_>>()).collect();
        for d in diffs {
            if git_only || files.contains(&d.read(cx).path) {
                d.update(cx, |d, cx| d.refresh(cx));
            }
        }
        if ["requirements.txt", "pyproject.toml", "uv.lock"].iter().any(|f| files.contains(&self.root.join(f))) {
            self.requirements_snoozed = false;
            self.check_requirements(cx);
        }
        if !files.is_empty() && !self.indexing {
            // Files that weren't in the project before: get Python ready, check compilers.
            let new_files: Vec<PathBuf> = files
                .iter()
                .filter(|p| p.is_file())
                .filter(|p| {
                    let rel = p.strip_prefix(&self.root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                    !rel.is_empty() && self.files.binary_search_by(|f| f.as_str().cmp(rel.as_str())).is_err()
                })
                .cloned()
                .collect();
            for file in new_files {
                let lang = LanguageId::from_path(&file);
                if lang == LanguageId::Python && matches!(self.py_env, PyEnv::Unknown | PyEnv::Failed) && crate::app_settings::get(cx).python_auto_env {
                    self.start_python_env(cx);
                }
                self.check_run_tool(lang, file, cx);
            }
        }
        if !files.is_empty() {
            self.file_tree.update(cx, |t, cx| t.refresh(cx));
            // Saving a file doesn't change the list of files: only a new, removed or renamed
            // one (or a folder) walks the project again (a second on 20 000 files).
            let list_changed = files.iter().any(|p| {
                let rel = p.strip_prefix(&self.root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                !(p.is_file() && self.files.binary_search_by(|f| f.as_str().cmp(rel.as_str())).is_ok())
            });
            if list_changed {
                self.index_files(cx);
            }
            let editors: Vec<_> = self.pane().read(cx).editors().cloned().collect();
            for e in editors {
                let changed = e.read(cx).path.as_ref().is_some_and(|p| files.contains(p));
                if changed {
                    e.update(cx, |e, cx| e.reload_from_disk(cx));
                }
            }
        }
        if git_only || !files.is_empty() {
            self.git.update(cx, |g, cx| g.refresh(cx));
        }
        if git_only {
            self.history.update(cx, |h, cx| h.refresh(cx));
        }
    }

    /// Re-walk the project for Search Everywhere (background).
    fn index_files(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let files = Arc::new(cx.background_spawn(async move { graphyne_core::project::walk_project_files(&root, 200_000) }).await);
            this.update(cx, |this, cx| {
                this.files = files.clone();
                if let Some((s, _)) = &this.search {
                    s.update(cx, |s, cx| s.set_files(files, cx));
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Apply language-server edits: open documents in place, others on disk (background).
    fn apply_file_edits(&mut self, files: Vec<graphyne_lsp::model::FileEdits>, cx: &mut Context<Self>) {
        for file in files {
            if let Some(editor) = self.panes.iter().find_map(|p| p.read(cx).editor_for(&file.path, cx)) {
                editor.update(cx, |e, cx| e.apply_lsp_text_edits(&file.edits, cx));
                continue;
            }
            let path = file.path.clone();
            cx.spawn(async move |this, cx| {
                let result = cx
                    .background_spawn(async move {
                        use graphyne_lsp::convert::position_to_char;
                        let text = graphyne_core::fs_util::read_text_lossy(&file.path)?;
                        let mut rope = ropey::Rope::from_str(&text);
                        let mut edits: Vec<(usize, usize, String)> = file
                            .edits
                            .iter()
                            .map(|e| (position_to_char(&rope, e.range.start), position_to_char(&rope, e.range.end), e.new_text.clone()))
                            .collect();
                        edits.sort_by(|a, b| b.0.cmp(&a.0));
                        for (s, e, t) in edits {
                            rope.remove(s..e.max(s));
                            rope.insert(s, &t);
                        }
                        graphyne_core::fs_util::atomic_write(&file.path, rope.to_string().as_bytes())
                    })
                    .await;
                if let Err(err) = result {
                    this.update(cx, |this, cx| this.notify_user(format!("Could not apply edit to {}: {err:#}", path.display()), true, cx)).ok();
                }
            })
            .detach();
        }
    }

    fn refresh_project(&mut self, cx: &mut Context<Self>) {
        self.file_tree.update(cx, |t, cx| t.refresh(cx));
        self.git.update(cx, |g, cx| g.refresh(cx));
        self.history.update(cx, |h, cx| h.refresh(cx));
        self.index_files(cx);
    }

    fn probe_active_toolchain(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = self.pane().read(cx).active_editor() else { return };
        let lang = editor.read(cx).language;
        if lang == LanguageId::Python && !self.python_label_asked {
            self.refresh_python_label(cx);
        }
        if let Some(path) = editor.read(cx).path.clone() {
            self.check_run_tool(lang, path, cx);
        }
        if lang.info().toolchain.is_none() || self.toolchains.contains_key(&lang) || !self.probing.insert(lang) {
            return;
        }
        cx.spawn(async move |this, cx| {
            let v = cx.background_spawn(async move { graphyne_core::toolchain::probe(lang) }).await;
            this.update(cx, |this, cx| {
                this.toolchains.insert(lang, v.map(SharedString::from));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Once per language and session: is the compiler / runtime Run needs installed? If not,
    /// say what to install (notification + status bar).
    fn check_run_tool(&mut self, lang: LanguageId, file: PathBuf, cx: &mut Context<Self>) {
        if graphyne_core::toolchain::run_program(lang, &file, &self.root).is_none() || !self.checked_tools.insert(lang) {
            return;
        }
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let missing = cx.background_spawn(async move { graphyne_core::toolchain::missing_for_run(lang, &file, &root) }).await;
            this.update(cx, |this, cx| {
                if let Some(m) = missing {
                    this.notify_user(m.message(lang), true, cx);
                    this.missing_tools.insert(lang, m);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Python projects get a `.venv` with debugpy before Run / Debug. Returns whether that
    /// is ready (or not wanted); otherwise set-up is under way and the caller should wait.
    fn ensure_python_env(&mut self, cx: &mut Context<Self>) -> bool {
        if !crate::app_settings::get(cx).python_auto_env {
            return true;
        }
        if self.python_offer.is_some() {
            // Waiting for "Install Python": the newest Run / Debug replaces the waiting one.
            self.after_env.clear();
            return false;
        }
        match self.py_env {
            PyEnv::Ready | PyEnv::Skipped => true,
            PyEnv::Working(_) => false,
            PyEnv::Unknown | PyEnv::Failed => {
                self.start_python_env(cx);
                false
            }
        }
    }

    fn start_python_env(&mut self, cx: &mut Context<Self>) {
        if matches!(self.py_env, PyEnv::Working(_)) {
            return;
        }
        self.py_env = PyEnv::Working("Python: checking the environment…".into());
        cx.notify();
        let root = self.root.clone();
        let (tx, rx) = flume::unbounded::<graphyne_core::python_env::Step>();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv_async().await {
                let text = step_text(step);
                let still = this.update(cx, |this, cx| {
                    if matches!(this.py_env, PyEnv::Working(_)) {
                        this.py_env = PyEnv::Working(text.into());
                        cx.notify();
                    }
                });
                if still.is_err() {
                    break;
                }
            }
        })
        .detach();
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { graphyne_core::python_env::ensure(&root, |step| { let _ = tx.send(step); }) }).await;
            cx.update(|cx| {
                handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.finish_python_env(result, window, cx)).ok();
                    })
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    fn finish_python_env(&mut self, result: Result<graphyne_core::python_env::Outcome, String>, window: &mut Window, cx: &mut Context<Self>) {
        use graphyne_core::python_env::Outcome;
        match result {
            Ok(Outcome::Ready { created_venv, installed_debugpy, uv_note, .. }) => {
                self.py_env = PyEnv::Ready;
                self.missing_tools.remove(&LanguageId::Python);
                if let Some(note) = uv_note {
                    self.notify_user(format!("Python: uv isn't available — {note}. pip was used instead."), false, cx);
                }
                self.check_requirements(cx);
                if created_venv || !self.python_label_asked {
                    self.refresh_python_label(cx);
                }
                if created_venv {
                    self.refresh_terminals(cx);
                }
                if created_venv || installed_debugpy {
                    let done = if created_venv { "created .venv and installed debugpy" } else { "installed debugpy into the project's environment" };
                    self.notify_user(format!("Python: {done}. Run and Debug use it."), false, cx);
                    // Language servers re-read `python.pythonPath` (now the .venv).
                    if let Some(client) = self.lsp_store.read(cx).client_for(LanguageId::Python) {
                        client.notify("workspace/didChangeConfiguration", serde_json::json!({ "settings": {} }));
                    }
                    self.file_tree.update(cx, |t, cx| t.refresh(cx));
                }
            }
            Ok(Outcome::ManagedElsewhere(_)) => {
                // Poetry / PDM / Pipenv / conda: the question offers to install with that tool.
                self.py_env = PyEnv::Skipped;
                self.requirements_snoozed = false;
                self.check_requirements(cx);
            }
            Ok(Outcome::NoPython) => {
                self.py_env = PyEnv::Failed;
                // Graphyne can install one (with uv, unless uv is turned off): Run / Debug wait
                // for the answer.
                if graphyne_core::python_env::uv_enabled() || graphyne_core::python_env::find_uv().is_some() {
                    self.python_offer = Some(graphyne_core::python_env::PYTHON_VERSIONS[0]);
                    self.uv_here = graphyne_core::python_env::find_uv().is_some();
                    cx.notify();
                    return;
                }
                // Run / Debug below say what to install.
            }
            Err(e) => {
                self.py_env = PyEnv::Failed;
                self.notify_user(format!("Python environment: {e}"), true, cx);
                self.show_notifications = true;
                self.unread = false;
            }
        }
        for action in std::mem::take(&mut self.after_env) {
            match action {
                AfterEnv::Run(path, settings) => self.run_file(path, settings, window, cx),
                AfterEnv::Debug(path, settings) => self.debug_file(path, settings, window, cx),
                AfterEnv::PipInstall(package) => self.pip_install(package, window, cx),
                AfterEnv::Tests(fw, path, items, debug) => self.run_tests(fw, path, items, debug, window, cx),
            }
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- Python interpreter

    /// The status-bar label of the project's interpreter (looked up in the background).
    fn refresh_python_label(&mut self, cx: &mut Context<Self>) {
        self.python_label_asked = true;
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let label = cx
                .background_spawn(async move { graphyne_core::python_env::interpreter(&root).and_then(|p| graphyne_core::python_env::inspect(&p)).map(|i| i.label()) })
                .await;
            this.update(cx, |this, cx| {
                this.python_label = label.map(SharedString::from);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The project's interpreter changed: tell the language server, re-check the
    /// environment on the next Run / Debug, refresh labels and External Libraries.
    fn python_changed(&mut self, cx: &mut Context<Self>) {
        self.py_env = PyEnv::Unknown;
        self.ask_requirements = None;
        self.requirements_snoozed = false;
        self.check_requirements(cx);
        if let Some(client) = self.lsp_store.read(cx).client_for(LanguageId::Python) {
            client.notify("workspace/didChangeConfiguration", serde_json::json!({ "settings": {} }));
        }
        self.refresh_python_label(cx);
        self.refresh_libraries(cx);
        self.refresh_terminals(cx);
        self.file_tree.update(cx, |t, cx| t.refresh(cx));
        cx.notify();
    }

    /// Unused shell tabs start again with the project's (new) Python; used ones are left
    /// alone, with a note.
    fn refresh_terminals(&mut self, cx: &mut Context<Self>) {
        let kept = self.terminal.update(cx, |t, cx| t.refresh_untouched(cx));
        if kept > 0 {
            self.notify_user("Terminal tabs you have used keep the Python they started with: open a new one (Ctrl+Shift+T) for the project's.", false, cx);
        }
    }

    /// External Libraries again (after the Python interpreter changed).
    fn refresh_libraries(&mut self, cx: &mut Context<Self>) {
        let langs = self.library_langs.clone();
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let probes = cx
                .background_spawn(async move {
                    let mut seen = HashSet::new();
                    langs
                        .into_iter()
                        .filter_map(|l| library_label(l, &root).map(|v| (l, v)))
                        .filter(|(_, v)| seen.insert(v.clone()))
                        .map(|(l, v)| (l, v.clone(), graphyne_core::libraries::entries_for(l, &root)))
                        .collect::<Vec<_>>()
                })
                .await;
            this.update(cx, |this, cx| {
                let libs = probes.iter().map(|(_, v, entries)| (SharedString::from(format!("< {v} >")), entries.clone())).collect();
                this.file_tree.update(cx, |t, cx| t.set_libraries(libs, cx));
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Use `python` for this project's Run, Debug, code analysis and new terminals.
    fn choose_interpreter(&mut self, python: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let name = self
            .interpreters
            .as_ref()
            .and_then(|list| list.iter().find(|i| i.path == python))
            .map(|i| i.label())
            .unwrap_or_else(|| python.display().to_string());
        graphyne_core::python_env::set_chosen(&self.root, Some(python));
        self.save_state(window, cx);
        self.python_changed(cx);
        self.notify_user(format!("{name} is now used by Run, Debug and code analysis, and by terminals you open from now on."), false, cx);
    }

    /// "Choose python.exe…": any interpreter on disk, checked before it is used.
    fn browse_interpreter(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Use".into()), directory: Some(self.root.clone()) });
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let checked = path.clone();
            let found = cx.background_spawn(async move { graphyne_core::python_env::inspect(&checked) }).await;
            cx.update(|cx| {
                handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| match found {
                            Some(i) => {
                                this.interpreters = Some(vec![i.clone()]);
                                this.choose_interpreter(i.path, window, cx);
                            }
                            None => {
                                this.notify_user(format!("{} is not a working Python interpreter.", path.display()), true, cx);
                                this.show_notifications = true;
                                this.unread = false;
                            }
                        })
                        .ok();
                    })
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    /// A new `.venv` from the installation `base` (the old one goes to the Recycle Bin), then
    /// debugpy into it, as for any new environment.
    fn create_venv(&mut self, base: PathBuf, cx: &mut Context<Self>) {
        self.menu = None;
        self.venv_confirm = None;
        if matches!(self.py_env, PyEnv::Working(_)) {
            self.notify_user("Python: wait for the current environment step to finish.", false, cx);
            return;
        }
        let version = self.interpreters.as_ref().and_then(|l| l.iter().find(|i| i.path == base)).map(|i| i.version.clone()).unwrap_or_default();
        self.py_env = PyEnv::Working(step_text(graphyne_core::python_env::Step::CreatingVenv).into());
        cx.notify();
        let root = self.root.clone();
        let (tx, rx) = flume::unbounded::<graphyne_core::python_env::Step>();
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv_async().await {
                let alive = this.update(cx, |this, cx| {
                    if matches!(this.py_env, PyEnv::Working(_)) {
                        this.py_env = PyEnv::Working(step_text(step).into());
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { graphyne_core::python_env::create_venv(&root, &base, |s| { let _ = tx.send(s); }) }).await;
            cx.update(|cx| {
                handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| match result {
                            Ok(python) => {
                                graphyne_core::python_env::set_chosen(&this.root, Some(python));
                                this.save_state(window, cx);
                                this.python_changed(cx);
                                this.notify_user(format!("Python: created .venv with Python {version}. Run, Debug, code analysis and new terminals use it."), false, cx);
                                // debugpy, like any environment Graphyne sets up.
                                this.start_python_env(cx);
                            }
                            Err(e) => {
                                this.py_env = PyEnv::Failed;
                                this.notify_user(format!("Python: {e}"), true, cx);
                                this.show_notifications = true;
                                this.unread = false;
                                cx.notify();
                            }
                        })
                        .ok();
                    })
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    /// The "Install package" quick fix: pip for the project's interpreter, in a terminal tab.
    fn pip_install(&mut self, package: String, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ensure_python_env(cx) {
            self.after_env.push(AfterEnv::PipInstall(package));
            return;
        }
        let Some(python) = graphyne_core::python_env::interpreter(&self.root) else {
            self.notify_user("No Python interpreter for this project yet: pick one in the status bar (bottom right).", true, cx);
            self.show_notifications = true;
            self.unread = false;
            return;
        };
        let shell = ShellKind::native();
        let (program, args) = graphyne_core::python_env::install_package_command(&self.root, &python);
        let with_uv = args.first().is_some_and(|a| a == "pip");
        let mut parts = vec![graphyne_core::run::quote(shell, &program)];
        parts.extend(args.iter().map(|a| graphyne_core::run::quote(shell, std::path::Path::new(a))));
        parts.push(package.clone());
        let command = if shell == ShellKind::PowerShell { format!("& {}", parts.join(" ")) } else { parts.join(" ") };
        let line = graphyne_core::run::pty_line(shell, &self.root, &command);
        if self.detached.is_none() {
            self.bottom = true;
        }
        self.bottom_view = BottomView::Terminal;
        let root = self.root.clone();
        let title = format!("{} install {package}", if with_uv { "uv pip" } else { "pip" });
        self.terminal.update(cx, |t, cx| t.run_in_tab(&title, root, &line, cx));
        self.terminal.read(cx).focus_active(window, cx);
        cx.notify();
    }

    /// pip changed the project's site-packages: once it settles, the language server
    /// re-resolves imports (a just-installed package stops being "could not be resolved").
    fn packages_changed(&mut self, cx: &mut Context<Self>) {
        self.packages_refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            this.update(cx, |this, cx| {
                this.packages_refresh = None;
                if let Some(client) = this.lsp_store.read(cx).client_for(LanguageId::Python) {
                    client.notify("workspace/didChangeConfiguration", serde_json::json!({ "settings": {} }));
                }
            })
            .ok();
        }));
    }

    /// The interpreter menu (status bar, bottom right).
    fn render_python_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.menu != Some(Menu::Python) {
            return None;
        }
        let current = graphyne_core::python_env::interpreter(&self.root);
        let is_current = |p: &std::path::Path| current.as_ref().is_some_and(|c| c.to_string_lossy().eq_ignore_ascii_case(&p.to_string_lossy()));
        let row = |id: gpui::ElementId, label: SharedString, detail: Option<SharedString>, checked: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(color(c::HOVER)))
                .child(div().w(px(14.)).flex_none().when(checked, |d| d.child(icon(Icon::Check, 13., color(c::ACCENT)))))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .child(div().text_color(color(c::TEXT)).child(label))
                        .when_some(detail, |d, t| d.child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(t))),
                )
        };
        let section = |label: &'static str| div().px(px(10.)).pt(px(8.)).pb(px(2.)).text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(label);
        let note = |text: &'static str| div().px(px(10.)).py(px(6.)).text_color(color(c::TEXT_DIM)).child(text);
        let has_venv = self.root.join(".venv").join("pyvenv.cfg").is_file();
        let mut panel = div()
            .id("python-menu")
            .occlude()
            .absolute()
            .right(px(12.))
            .bottom(px(theme::STATUS_BAR_HEIGHT + 2.))
            .w(px(460.))
            .max_h(px(640.))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(10.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                this.venv_confirm = None;
                cx.notify();
            }))
            .child(section("PYTHON INTERPRETER"));
        match &self.interpreters {
            None => panel = panel.child(note("Looking for Python interpreters…")),
            Some(list) if list.is_empty() => {
                panel = panel.child(note("No Python found on this computer."));
                // Graphyne installs one with uv (unless uv is turned off in Settings).
                if self.uv_here || graphyne_core::python_env::uv_enabled() {
                    panel = panel.child(section("INSTALL PYTHON"));
                    let size = if self.uv_here { "" } else { " (uv is downloaded first, about 15 MB)" };
                    for (ix, version) in graphyne_core::python_env::PYTHON_VERSIONS.into_iter().enumerate() {
                        panel = panel.child(
                            row(("py-install", ix).into(), format!("Install Python {version}").into(), Some(format!("with uv, into its own folder — about 30 MB{size}").into()), false)
                                .on_click(cx.listener(move |this, _, _, cx| this.install_python(version, cx))),
                        );
                    }
                } else {
                    panel = panel.child(note("Install it from python.org, or turn on uv in Settings to install it from here."));
                }
            }
            Some(list) => {
                for (ix, i) in list.iter().enumerate() {
                    let path = i.path.clone();
                    panel = panel.child(
                        row(("py-interp", ix).into(), i.label().into(), Some(i.path.display().to_string().into()), is_current(&i.path))
                            .on_click(cx.listener(move |this, _, window, cx| this.choose_interpreter(path.clone(), window, cx))),
                    );
                }
                let bases: Vec<&graphyne_core::python_env::Interpreter> = list.iter().filter(|i| i.venv.is_none()).collect();
                if !bases.is_empty() {
                    panel = panel.child(section("NEW ENVIRONMENT"));
                    for (ix, i) in bases.into_iter().enumerate() {
                        let base = i.path.clone();
                        let confirming = self.venv_confirm.as_ref() == Some(&i.path);
                        let (label, detail): (SharedString, SharedString) = if !has_venv {
                            (format!("Create .venv with Python {}", i.version).into(), "a virtual environment in the project folder, used from then on".into())
                        } else if confirming {
                            ("Click again to replace .venv".into(), "the current .venv goes to the Recycle Bin; the project's packages can be installed again".into())
                        } else {
                            (format!("Recreate .venv with Python {}", i.version).into(), "the current .venv goes to the Recycle Bin".into())
                        };
                        panel = panel.child(
                            row(("py-venv", ix).into(), label, Some(detail), false)
                                .when(confirming, |d| d.text_color(color(c::YELLOW)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if has_venv && this.venv_confirm.as_ref() != Some(&base) {
                                        this.venv_confirm = Some(base.clone());
                                        cx.notify();
                                    } else {
                                        this.create_venv(base.clone(), cx);
                                    }
                                })),
                        );
                    }
                }
                // Older Pythons for libraries that don't support the newest one yet.
                let missing: Vec<&'static str> = graphyne_core::python_env::PYTHON_VERSIONS
                    .into_iter()
                    .filter(|v| !list.iter().any(|i| i.venv.is_none() && i.version.starts_with(&format!("{v}."))))
                    .collect();
                if !missing.is_empty() {
                    panel = panel.child(section("INSTALL PYTHON"));
                    let size = if self.uv_here { "" } else { " (uv is downloaded first, about 15 MB)" };
                    for (ix, version) in missing.into_iter().enumerate() {
                        panel = panel.child(
                            row(("py-install", ix).into(), format!("Install Python {version}").into(), Some(format!("with uv, into its own folder — about 30 MB{size}").into()), false)
                                .on_click(cx.listener(move |this, _, _, cx| this.install_python(version, cx))),
                        );
                    }
                }
            }
        }
        // How packages get installed.
        {
            use graphyne_core::python_env::Installer;
            let choice = graphyne_core::python_env::installer_choice(&self.root);
            let (auto, why) = self.auto_installer;
            let uv_detail: SharedString = if self.uv_here { "fast installs".into() } else { "fast installs; downloaded the first time (about 15 MB)".into() };
            panel = panel
                .child(section("PACKAGE MANAGER"))
                .child(
                    row("py-inst-auto".into(), format!("Automatic — {}", auto.name()).into(), Some(why.into()), choice.is_none())
                        .on_click(cx.listener(|this, _, window, cx| this.choose_installer(None, window, cx))),
                )
                .child(row("py-inst-uv".into(), "uv".into(), Some(uv_detail), choice == Some(Installer::Uv)).on_click(cx.listener(|this, _, window, cx| this.choose_installer(Some(Installer::Uv), window, cx))))
                .child(
                    row("py-inst-pip".into(), "pip".into(), Some("the standard installer that comes with Python".into()), choice == Some(Installer::Pip))
                        .on_click(cx.listener(|this, _, window, cx| this.choose_installer(Some(Installer::Pip), window, cx))),
                );
            if let Some((tool, file)) = graphyne_core::python_tools::project_tool(&self.root) {
                let how = tool.install_text(&self.root);
                panel = panel.child(
                    row("py-tool".into(), format!("{} project ({file})", tool.name()).into(), Some(format!("install its packages with `{how}` and use its environment").into()), false)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.menu = None;
                            this.install_requirements(cx);
                        })),
                );
            }
        }
        panel = panel.child(div().mx(px(6.)).my(px(4.)).h(px(1.)).bg(color(c::BORDER))).child(
            row("py-browse".into(), "Choose python.exe…".into(), Some("an interpreter somewhere else (Poetry, pyenv, a shared virtualenv)".into()), false)
                .on_click(cx.listener(|this, _, _, cx| this.browse_interpreter(cx))),
        );
        Some(panel)
    }

    /// Does .venv lack the packages from requirements.txt / pyproject.toml? Then ask (never
    /// install unasked: installing runs the packages' code).
    fn check_requirements(&mut self, cx: &mut Context<Self>) {
        if self.requirements_snoozed || self.pip_status.is_some() {
            return;
        }
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let state = cx.background_spawn(async move { graphyne_core::python_env::requirements(&root) }).await;
            this.update(cx, |this, cx| {
                this.ask_requirements = match state {
                    graphyne_core::python_env::Requirements::Ask { packages, changed, file, uv } if !this.requirements_snoozed => Some((packages, changed, file, uv)),
                    _ => None,
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn install_requirements(&mut self, cx: &mut Context<Self>) {
        self.ask_requirements = None;
        self.pip_offer = None;
        self.pip_status = Some(step_text(graphyne_core::python_env::Step::InstallingPackages).into());
        cx.notify();
        let root = self.root.clone();
        let (tx, rx) = flume::unbounded::<graphyne_core::python_env::Step>();
        self.show_steps(rx, cx);
        let handle = self.window_handle;
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { graphyne_core::python_env::install_requirements(&root, |s| { let _ = tx.send(s); }) }).await;
            cx.update(|cx| {
                handle
                    .update(cx, |_, window, cx| {
                        this.update(cx, |this, cx| this.finish_install(result, window, cx)).ok();
                    })
                    .ok();
            })
            .ok();
        })
        .detach();
    }

    fn finish_install(
        &mut self,
        result: Result<(graphyne_core::python_env::DepsFile, graphyne_core::python_env::Installer, Option<PathBuf>), (String, graphyne_core::python_env::Installer)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use graphyne_core::python_env::DepsFile;
        self.pip_status = None;
        match result {
            Ok((DepsFile::Tool(tool, _), _, python)) => {
                self.notify_user(format!("Python: {} installed the project's packages. Run, Debug, code analysis and new terminals use its environment.", tool.name()), false, cx);
                // The tool's environment becomes the project's interpreter.
                if let Some(python) = python {
                    graphyne_core::python_env::set_chosen(&self.root, Some(python));
                    self.save_state(window, cx);
                    self.python_changed(cx);
                    // debugpy, as in any environment Graphyne sets up.
                    self.start_python_env(cx);
                }
            }
            Ok((file, used, _)) => {
                self.notify_user(format!("Python: installed the packages from {} into .venv with {}.", file.name(), used.name()), false, cx);
                if let Some(client) = self.lsp_store.read(cx).client_for(LanguageId::Python) {
                    client.notify("workspace/didChangeConfiguration", serde_json::json!({ "settings": {} }));
                }
            }
            Err((e, used)) => {
                self.notify_user(format!("Python: {e}"), true, cx);
                if used == graphyne_core::python_env::Installer::Uv {
                    // pip can install some things uv can't: offer it for this project.
                    self.pip_offer = Some(e.into());
                } else {
                    self.show_notifications = true;
                    self.unread = false;
                }
            }
        }
        cx.notify();
    }

    /// Steps of a background Python job in the status bar (the download of uv, mostly).
    fn show_steps(&mut self, rx: flume::Receiver<graphyne_core::python_env::Step>, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            while let Ok(step) = rx.recv_async().await {
                let alive = this.update(cx, |this, cx| {
                    if this.pip_status.is_some() {
                        this.pip_status = Some(step_text(step).into());
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// uv / pip / automatic for this project's packages (status-bar menu).
    fn choose_installer(&mut self, choice: Option<graphyne_core::python_env::Installer>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        graphyne_core::python_env::set_installer_choice(&self.root, choice);
        self.save_state(window, cx);
        let used = graphyne_core::python_env::installer(&self.root);
        let how = if choice.is_some() { "" } else { " (automatic)" };
        self.notify_user(format!("Python: this project's packages are installed with {}{how}.", used.name()), false, cx);
        cx.notify();
    }

    /// "Install Python 3.x" (status-bar menu): uv downloads that version into its own folder.
    fn install_python(&mut self, version: &'static str, cx: &mut Context<Self>) {
        self.menu = None;
        if self.pip_status.is_some() || matches!(self.py_env, PyEnv::Working(_)) {
            self.notify_user("Python: wait for the current step to finish.", false, cx);
            return;
        }
        self.pip_status = Some(format!("Python: installing Python {version} with uv…").into());
        cx.notify();
        let (tx, rx) = flume::unbounded::<graphyne_core::python_env::Step>();
        self.show_steps(rx, cx);
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { graphyne_core::python_env::install_python(version, &|s| { let _ = tx.send(s); }) }).await;
            this.update(cx, |this, cx| {
                this.pip_status = None;
                match result {
                    // Run / Debug was waiting for a Python: the project's .venv comes next.
                    Ok(()) if !this.after_env.is_empty() => {
                        this.notify_user(format!("Python {version} is installed."), false, cx);
                        this.py_env = PyEnv::Unknown;
                        this.start_python_env(cx);
                    }
                    Ok(()) => this.notify_user(format!("Python {version} is installed. Pick it in the status bar, or create .venv with it."), false, cx),
                    Err(e) => {
                        this.after_env.clear();
                        this.notify_user(format!("Python: {e}"), true, cx);
                        this.show_notifications = true;
                        this.unread = false;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// No Python on this computer (Run / Debug wait): offer to install one.
    fn render_python_offer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let version = self.python_offer?;
        let button = |id: &'static str, label: SharedString, primary: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::ACCENT, 0.85))))
                .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        let size = if self.uv_here { "about 30 MB" } else { "about 30 MB, and uv first, about 15 MB" };
        Some(
            div()
                .id("python-offer")
                .occlude()
                .absolute()
                .right(px(16.))
                .bottom(px(theme::STATUS_BAR_HEIGHT + 10.))
                .w(px(420.))
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .rounded(px(10.))
                .bg(color(c::POPUP))
                .border_1()
                .border_color(color(c::POPUP_BORDER))
                .shadow_lg()
                .font_family(theme::fonts().ui)
                .text_size(px(theme::UI_TEXT))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(Icon::Warning, 14., color(c::YELLOW)))
                        .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child("Python isn't installed")),
                )
                .child(div().text_color(color(c::TEXT_MUTED)).child(format!(
                    "Graphyne can install Python {version} ({size}) with uv, into uv's own folder: not on PATH and not in the registry. \
                     Then it creates .venv for this project with the debugger in it, and runs your file."
                )))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("python-offer-install", format!("Install Python {version}").into(), true).on_click(cx.listener(move |this, _, _, cx| {
                            this.python_offer = None;
                            this.install_python(version, cx);
                        })))
                        .child(button("python-offer-dismiss", "Not now".into(), false).on_click(cx.listener(|this, _, _, cx| {
                            this.python_offer = None;
                            this.after_env.clear();
                            cx.notify();
                        }))),
                ),
        )
    }

    /// The Smart Mode bolt: its colour and tooltip for the active file's language server.
    fn smart_mode(&self, cx: &App) -> (gpui::Hsla, String) {
        use crate::lsp_store::ServerStatus as S;
        let files_indexed = self.files.len();
        let active_lang = self.pane().read(cx).active_editor().map(|e| e.read(cx).language);
        match active_lang.map(|l| self.lsp_store.read(cx).status_for(l)) {
            Some(S::Ready { server }) => (color(c::ACCENT), format!("Smart Mode: {server} is ready ({files_indexed} files indexed)")),
            Some(S::Indexing { server, message }) => (color(c::YELLOW), format!("Smart Mode: {server} - {message}")),
            Some(S::Starting) => (color(c::YELLOW), "Smart Mode: starting language server...".to_string()),
            Some(S::Missing { offer: Some(o), .. }) => match &o.blocked {
                None => (color(c::TEXT_DIM), format!("No language server. Click to install {} ({})", o.title, o.size)),
                Some(why) => (color(c::TEXT_DIM), format!("No language server: {} can't be installed yet, {why}", o.title)),
            },
            Some(S::Missing { program, hint, offer: None }) => (color(c::TEXT_DIM), format!("No language server ({program} not found). Install: {hint}")),
            Some(S::Installing { title, message }) => (color(c::YELLOW), format!("Installing {title}: {message}")),
            Some(S::Failed { server, error }) => (color(c::RED), format!("{server} failed: {error}")),
            Some(S::None) | None => (
                if self.indexing { color(c::TEXT_DIM) } else { color(c::ACCENT) },
                if self.indexing { "Smart Mode: indexing...".to_string() } else { format!("Smart Mode: {files_indexed} files indexed") },
            ),
        }
    }

    /// A file's language server is missing and Graphyne can install it: offer that.
    fn render_lsp_offer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (lang, offer) = self.lsp_offer.clone()?;
        let button = |id: &'static str, label: SharedString, primary: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::ACCENT, 0.85))))
                .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        let name = lang.name();
        Some(
            div()
                .id("lsp-offer")
                .occlude()
                .absolute()
                .right(px(16.))
                .bottom(px(theme::STATUS_BAR_HEIGHT + 10.))
                .w(px(420.))
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .rounded(px(10.))
                .bg(color(c::POPUP))
                .border_1()
                .border_color(color(c::POPUP_BORDER))
                .shadow_lg()
                .font_family(theme::fonts().ui)
                .text_size(px(theme::UI_TEXT))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(Icon::Bolt, 14., color(c::ACCENT)))
                        .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("Code insight for {name}"))),
                )
                .child(div().text_color(color(c::TEXT_MUTED)).child(format!(
                    "{name} needs a language server for completion, documentation on hover, go to definition and errors as you type.                      Graphyne can install {} ({}) into its own folder.",
                    offer.title, offer.size
                )))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("lsp-offer-install", format!("Install {}", offer.title).into(), true).on_click(cx.listener(move |this, _, _, cx| {
                            this.lsp_offer = None;
                            this.lsp_store.update(cx, |s, cx| s.install(lang, cx));
                            cx.notify();
                        })))
                        .child(button("lsp-offer-dismiss", "Not now".into(), false).on_click(cx.listener(move |this, _, _, cx| {
                            this.lsp_offer = None;
                            this.lsp_declined.insert(offer.server);
                            cx.notify();
                        }))),
                ),
        )
    }

    /// uv failed to install the project's packages: offer pip for this project.
    fn render_pip_offer(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let error = self.pip_offer.clone()?;
        let short: SharedString = if error.chars().count() > 320 { format!("{}…", error.chars().take(320).collect::<String>()).into() } else { error };
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::ACCENT, 0.85))))
                .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        Some(
            div()
                .id("pip-offer")
                .occlude()
                .absolute()
                .right(px(16.))
                .bottom(px(theme::STATUS_BAR_HEIGHT + 10.))
                .w(px(420.))
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .rounded(px(10.))
                .bg(color(c::POPUP))
                .border_1()
                .border_color(color(c::POPUP_BORDER))
                .shadow_lg()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(icon(Icon::Warning, 14., color(c::YELLOW)))
                        .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child("uv couldn't install the packages")),
                )
                .child(div().text_color(color(c::TEXT_MUTED)).text_size(px(theme::UI_SMALL)).child(short))
                .child(div().text_color(color(c::TEXT_MUTED)).child("pip installs some packages uv can't (old build setups, package sources only pip is set up for). Use pip for this project?"))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("pip-offer-use", "Use pip for this project", true).on_click(cx.listener(|this, _, window, cx| {
                            this.pip_offer = None;
                            graphyne_core::python_env::set_installer_choice(&this.root, Some(graphyne_core::python_env::Installer::Pip));
                            this.save_state(window, cx);
                            this.install_requirements(cx);
                        })))
                        .child(button("pip-offer-dismiss", "Dismiss", false).on_click(cx.listener(|this, _, _, cx| {
                            this.pip_offer = None;
                            cx.notify();
                        }))),
                ),
        )
    }

    /// The question about the project's packages (bottom right, until answered).
    fn render_requirements_ask(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let (packages, changed, file, uv) = self.ask_requirements?;
        let name = file.name();
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::ACCENT, 0.85))))
                .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        let what = if packages == 1 { "1 package".to_string() } else { format!("{packages} packages") };
        let with = if uv { " with uv sync (uv.lock)" } else { "" };
        let text = if let graphyne_core::python_env::DepsFile::Tool(tool, _) = file {
            let how = tool.install_text(&self.root);
            let via = match (uv, tool) {
                (true, graphyne_core::python_tools::Tool::Conda) => " conda isn't installed on this computer, though: get Miniforge (conda-forge.org/download) first.",
                (true, _) => " It isn't installed here: Graphyne runs it through uv (downloaded once).",
                _ => "",
            };
            let again = if changed { " Its packages changed." } else { "" };
            format!("A {} project ({name}).{again} Install its packages with `{how}` and use its environment?{via} Installing runs the packages' setup code — do it for projects you trust.", tool.name())
        } else if changed {
            format!("The packages in {name} changed ({what}). Install them into .venv{with}? Installing runs the packages' setup code — do it for projects you trust.")
        } else {
            format!("{name} lists {what} that .venv doesn't have yet. Install them{with}? Installing runs their setup code — do it for projects you trust.")
        };
        Some(
            div()
                .id("requirements-ask")
                .occlude()
                .absolute()
                .right(px(16.))
                .bottom(px(theme::STATUS_BAR_HEIGHT + 10.))
                .w(px(380.))
                .p(px(14.))
                .flex()
                .flex_col()
                .gap(px(10.))
                .rounded(px(10.))
                .bg(color(c::POPUP))
                .border_1()
                .border_color(color(c::POPUP_BORDER))
                .shadow_lg()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(crate::file_icons::file_icon(std::path::Path::new(name)))
                        .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child("Install Python packages?")),
                )
                .child(div().text_color(color(c::TEXT_MUTED)).child(text))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button("req-install", "Install", true).on_click(cx.listener(|this, _, _, cx| this.install_requirements(cx))))
                        .child(button("req-later", "Not now", false).on_click(cx.listener(|this, _, _, cx| {
                            this.ask_requirements = None;
                            this.requirements_snoozed = true;
                            cx.notify();
                        })))
                        .child(button("req-never", "Don't ask again", false).on_click(cx.listener(|this, _, _, cx| {
                            this.ask_requirements = None;
                            let root = this.root.clone();
                            cx.background_spawn(async move { graphyne_core::python_env::decline_requirements(&root) }).detach();
                            cx.notify();
                        }))),
                ),
        )
    }

    pub(crate) fn notify_user(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        let text = text.into();
        // The same message again (e.g. Run after the warning on opening the file): keep one.
        self.notifications.retain(|n| n.text != text);
        self.notifications.insert(0, Notification { text, error });
        self.notifications.truncate(30);
        self.unread = true;
        cx.notify();
    }

    pub fn open_file(&mut self, path: PathBuf, at: Option<(usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        // Back comes here again.
        if let Some(here) = self.current_location(cx) {
            self.record_location(here);
        }
        if !path.exists() {
            self.notify_user(format!("File not found: {}", path.display()), true, cx);
            return;
        }
        if at.is_none() && graphyne_db::is_sqlite_file(&path) {
            return self.open_database_file(path, cx);
        }
        self.file_tree.update(cx, |t, cx| t.reveal(&path, cx));
        // One tab per file: a file open in the other half is shown there.
        let other = 1 - usize::from(self.right_active);
        if self.is_split(cx) && self.panes[other].read(cx).index_of(&path, cx).is_some() {
            self.right_active = other == 1;
        }
        self.pane().update(cx, |p, cx| p.open(path, at, window, cx));
    }

    /// An SQLite file opened from the tree or a dialog: it goes to the Database panel (added
    /// as a connection once) instead of the hex viewer.
    fn open_database_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.file_tree.update(cx, |t, cx| t.reveal(&path, cx));
        let id = self.db_store.update(cx, |s, cx| s.add_sqlite(&path, cx));
        self.db_panel.update(cx, |p, cx| p.reveal(&id, cx));
        self.show_database_panel(cx);
    }

    /// The New / Edit Connection dialog over the window.
    fn open_connection_form(&mut self, editing: Option<String>, engine: Engine, window: &mut Window, cx: &mut Context<Self>) {
        let store = self.db_store.clone();
        let form = cx.new(|cx| ConnectionForm::new(store, editing, engine, window, cx));
        self._db_form_sub = Some(cx.subscribe_in(&form, window, |this, _, ev: &FormEvent, window, cx| {
            if let FormEvent::Saved(id) = ev {
                let id = id.clone();
                this.db_panel.update(cx, |p, cx| p.reveal(&id, cx));
                this.show_database_panel(cx);
            }
            this.db_form = None;
            this._db_form_sub = None;
            window.focus(&this.focus_handle);
            cx.notify();
        }));
        self.db_form = Some(form);
        cx.notify();
    }

    fn show_database_panel(&mut self, cx: &mut Context<Self>) {
        self.right = true;
        self.right_tab = RightTab::Database;
        cx.notify();
    }

    // ---------------------------------------------------------------- actions

    fn toggle_left(&mut self, _: &ToggleLeftDock, _: &mut Window, cx: &mut Context<Self>) {
        self.left = !self.left;
        cx.notify();
    }
    fn toggle_right(&mut self, _: &ToggleRightDock, _: &mut Window, cx: &mut Context<Self>) {
        self.right = !self.right;
        cx.notify();
    }
    fn toggle_bottom(&mut self, _: &ToggleBottomDock, window: &mut Window, cx: &mut Context<Self>) {
        if self.detached.is_some() {
            return;
        }
        self.bottom = !self.bottom;
        if self.bottom {
            self.terminal.update(cx, |t, cx| t.ensure_terminal(cx));
            self.terminal.read(cx).focus_active(window, cx);
        } else {
            self.pane().read(cx).focus_active(window, cx);
        }
        cx.notify();
    }
    fn focus_terminal(&mut self, _: &FocusTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.detached.is_none() {
            self.bottom = true;
        }
        self.terminal.update(cx, |t, cx| t.ensure_terminal(cx));
        self.terminal.read(cx).focus_active(window, cx);
        cx.notify();
    }
    fn focus_editor(&mut self, _: &FocusEditor, window: &mut Window, cx: &mut Context<Self>) {
        self.pane().read(cx).focus_active(window, cx);
    }
    fn new_terminal(&mut self, _: &NewTerminal, window: &mut Window, cx: &mut Context<Self>) {
        if self.detached.is_none() {
            self.bottom = true;
        }
        self.terminal.update(cx, |t, cx| {
            t.new_terminal(cx);
        });
        self.terminal.read(cx).focus_active(window, cx);
        cx.notify();
    }
    fn close_tab(&mut self, _: &CloseActiveTab, window: &mut Window, cx: &mut Context<Self>) {
        self.pane().update(cx, |p, cx| p.close_active(window, cx));
    }
    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<Self>) {
        self.pane().update(cx, |p, cx| p.activate_delta(1, window, cx));
    }
    fn prev_tab(&mut self, _: &PrevTab, window: &mut Window, cx: &mut Context<Self>) {
        self.pane().update(cx, |p, cx| p.activate_delta(-1, window, cx));
    }
    fn save_all(&mut self, _: &SaveAll, _: &mut Window, cx: &mut Context<Self>) {
        for t in self.save_all_panes(cx) {
            t.detach();
        }
    }
    fn new_file(&mut self, _: &NewFile, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tree_item(false, window, cx);
    }
    fn new_folder(&mut self, _: &NewFolder, window: &mut Window, cx: &mut Context<Self>) {
        self.new_tree_item(true, window, cx);
    }
    /// New File / New Folder: the name is typed in the project tree, in the selected folder
    /// (the active file's folder after opening a file).
    fn new_tree_item(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.left = true;
        self.left_tab = LeftTab::Files;
        self.file_tree.update(cx, |t, cx| t.new_item(folder, None, window, cx));
        cx.notify();
    }
    fn open_file_action(&mut self, _: &OpenFile, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
        // Start where the user works: the active file's folder, else the project.
        let directory = self.pane().read(cx).active_editor().and_then(|e| e.read(cx).path.as_deref().and_then(Path::parent).map(Path::to_path_buf)).unwrap_or_else(|| self.root.clone());
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Open".into()), directory: Some(directory) });
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(Ok(Some(paths))) = picked.await {
                this.update_in(cx, |this, window, cx| {
                    for path in paths {
                        this.open_file(path, None, window, cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }
    fn save_file(&mut self, _: &SaveFile, _: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(editor) = self.pane().read(cx).active_editor() {
            if let Some(task) = editor.update(cx, |e, cx| e.save(cx)) {
                task.detach();
            }
        }
        cx.notify();
    }
    /// Save As: a Windows save dialog, then the tab continues as the new file.
    fn save_as(&mut self, _: &SaveAs, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
        let Some(editor) = self.pane().read(cx).active_editor() else {
            self.notify_user("Save As: open a file in the editor first.", false, cx);
            return;
        };
        let current = editor.read(cx).path.clone();
        let dir = current.as_deref().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_else(|| self.root.clone());
        let name = current.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().to_string());
        let picked = cx.prompt_for_new_path(&dir, name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(path))) = picked.await else { return };
            if current.as_ref() == Some(&path) {
                // The same file: just save it.
                if let Ok(Some(task)) = editor.update(cx, |e, cx| e.save(cx)) {
                    task.await;
                }
                return;
            }
            let Ok(task) = editor.update(cx, |e, cx| e.save_as(path.clone(), cx)) else { return };
            let result = task.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    this.pane().update(cx, |p, cx| p.close_duplicates(&editor, window, cx));
                    if path.starts_with(&this.root) {
                        this.file_tree.update(cx, |t, cx| {
                            t.refresh(cx);
                            t.reveal(&path, cx);
                        });
                    }
                }
                Err(e) => this.notify_user(format!("Could not save {}: {e}", path.display()), true, cx),
            })
            .ok();
        })
        .detach();
    }
    fn close_all_tabs(&mut self, _: &CloseAllTabs, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.pane().update(cx, |p, cx| p.close_all(window, cx));
        cx.notify();
    }
    /// The active editor's file and caret.
    fn current_location(&self, cx: &App) -> Option<(PathBuf, usize, usize)> {
        let editor = self.pane().read(cx).active_editor()?;
        let e = editor.read(cx);
        let (row, col) = e.caret_row_col();
        Some((e.path.clone()?, row, col))
    }

    fn record_location(&mut self, loc: (PathBuf, usize, usize)) {
        // The same line again (several jumps from one place) is one stop.
        if self.nav_back.last().is_some_and(|(p, r, _)| *p == loc.0 && *r == loc.1) {
            return;
        }
        self.nav_back.push(loc);
        if self.nav_back.len() > 100 {
            self.nav_back.remove(0);
        }
        self.nav_forward.clear();
    }

    fn note_recent(&mut self, cx: &App) {
        let Some(path) = self.pane().read(cx).active_editor().and_then(|e| e.read(cx).path.clone()) else { return };
        self.recent_files.retain(|p| *p != path);
        self.recent_files.insert(0, path);
        self.recent_files.truncate(50);
    }

    fn navigate(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.current_location(cx);
        let (from, to) = if back { (&mut self.nav_back, &mut self.nav_forward) } else { (&mut self.nav_forward, &mut self.nav_back) };
        let Some(target) = from.pop() else { return };
        if let Some(here) = here {
            to.push(here);
        }
        let (path, row, col) = target;
        if path.exists() {
            // The place may be in the other half of a split.
            let other = 1 - usize::from(self.right_active);
            if self.is_split(cx) && self.panes[other].read(cx).index_of(&path, cx).is_some() {
                self.right_active = other == 1;
            }
            self.pane().update(cx, |p, cx| p.open(path, Some((row, col)), window, cx));
        }
    }

    fn navigate_back(&mut self, _: &NavigateBack, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(true, window, cx);
    }

    fn navigate_forward(&mut self, _: &NavigateForward, window: &mut Window, cx: &mut Context<Self>) {
        self.navigate(false, window, cx);
    }

    /// Ctrl+E: the recently opened files (Search Everywhere's Recent mode).
    fn toggle_branches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.branches.take().is_some() {
            self.git.update(cx, |g, cx| {
                g.confirm_delete = None;
                cx.notify();
            });
            self.pane().read(cx).focus_active(window, cx);
            cx.notify();
            return;
        }
        if self.git.read(cx).info.is_none() {
            self.notify_user("This folder is not a Git repository", true, cx);
            return;
        }
        self.menu = None;
        let git = self.git.clone();
        let popup = cx.new(|cx| BranchesPopup::new(git, cx));
        let sub = cx.subscribe_in(&popup, window, |this, _, ev, window, cx| match ev {
            BranchesEvent::Dismiss => {
                if this.branches.is_some() {
                    this.toggle_branches(window, cx);
                }
            }
            BranchesEvent::Compare(other) => {
                let other = other.clone();
                if this.branches.is_some() {
                    this.toggle_branches(window, cx);
                }
                this.open_compare(other, window, cx);
            }
        });
        window.focus(&popup.focus_handle(cx));
        self.branches = Some((popup, sub));
        cx.notify();
    }

    /// Compare with Current: `other` against the current branch, in a window.
    fn open_compare(&mut self, other: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.git.read(cx).info.clone() else { return };
        let view = cx.new(|cx| BranchCompareView::new(info.root.clone(), info.branch.clone(), other, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev, window, cx| match ev {
            CompareEvent::Close => {
                this.compare_view = None;
                this.pane().read(cx).focus_active(window, cx);
                cx.notify();
            }
        });
        window.focus(&view.focus_handle(cx));
        self.compare_view = Some((view, sub));
        cx.notify();
    }

    /// A Git history window over the workspace (Esc closes it).
    fn open_git_log(&mut self, source: LogSource, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.git.read(cx).info.clone() else {
            self.notify_user("This project isn't a Git repository", false, cx);
            return;
        };
        let view = cx.new(|cx| GitLogView::new(info.root.clone(), source, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev, window, cx| match ev {
            GitLogEvent::Close => {
                this.git_log_view = None;
                this.pane().read(cx).focus_active(window, cx);
                cx.notify();
            }
        });
        window.focus(&view.focus_handle(cx));
        self.git_log_view = Some((view, sub));
        cx.notify();
    }

    /// Interactive rebase of the commits from `id` up to HEAD (Esc closes it).
    fn open_rebase(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.git.read(cx).info.clone() else {
            self.notify_user("This project isn't a Git repository", false, cx);
            return;
        };
        let view = cx.new(|cx| RebaseView::new(info.root.clone(), id, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev, window, cx| {
            if let RebaseEvent::Run { base, steps } = ev {
                let op = GitOp::Rebase { base: base.clone(), steps: steps.clone() };
                this.git.update(cx, |g, cx| g.run_op(op, cx));
            }
            this.rebase_view = None;
            this.pane().read(cx).focus_active(window, cx);
            cx.notify();
        });
        window.focus(&view.focus_handle(cx));
        self.rebase_view = Some((view, sub));
        cx.notify();
    }

    /// The Git history of `path`, or of its lines `first..=last` (1-based).
    fn open_file_log(&mut self, path: PathBuf, lines: Option<(usize, usize)>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(info) = self.git.read(cx).info.clone() else {
            self.notify_user("This project isn't a Git repository", false, cx);
            return;
        };
        let Some(rel) = graphyne_git::rel_path(&info.root, &path) else {
            self.notify_user("The file isn't in the project's Git repository", false, cx);
            return;
        };
        let source = match lines {
            Some((first, last)) => LogSource::Lines(rel, first, last),
            None => LogSource::File(rel),
        };
        self.open_git_log(source, window, cx);
    }

    fn git_file_history(&mut self, _: &crate::actions::GitFileHistory, window: &mut Window, cx: &mut Context<Self>) {
        match self.pane().read(cx).active_editor().and_then(|e| e.read(cx).path.clone()) {
            Some(path) => self.open_file_log(path, None, window, cx),
            None => self.notify_user("Open a file to see its Git history", false, cx),
        }
    }

    /// Alt+Shift+H: the history of the selected lines (the caret's line without a selection).
    fn git_lines_history(&mut self, _: &crate::actions::GitLinesHistory, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.pane().read(cx).active_editor() else {
            self.notify_user("Open a file and select lines to see their Git history", false, cx);
            return;
        };
        let (path, first, last) = {
            let e = editor.read(cx);
            let sel = e.selection();
            let first = e.buffer.char_to_line(sel.start);
            let mut last = e.buffer.char_to_line(sel.end);
            // A selection that ends at the start of a line doesn't take that line.
            if last > first && e.buffer.line_to_char(last) == sel.end {
                last -= 1;
            }
            (e.path.clone(), first + 1, last + 1)
        };
        match path {
            Some(path) => self.open_file_log(path, Some((first, last)), window, cx),
            None => self.notify_user("Save the file first: it has no Git history yet", false, cx),
        }
    }

    /// The Local History window of a file, a folder (`is_dir`) or the project (`None`).
    fn open_history(&mut self, path: Option<PathBuf>, is_dir: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(history) = self.local_history.clone() else {
            self.notify_user("Local History needs Graphyne's settings folder, which isn't available", true, cx);
            return;
        };
        let rel = path.as_deref().and_then(|p| history.rel(p)).unwrap_or_default();
        let is_file = path.is_some() && !is_dir;
        let view = cx.new(|cx| HistoryView::new(history, rel, is_file, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev, window, cx| {
            if let HistoryEvent::Restore { path, text } = ev {
                this.restore_version(path.clone(), text.clone(), cx);
            }
            this.history_view = None;
            this.pane().read(cx).focus_active(window, cx);
            cx.notify();
        });
        window.focus(&view.focus_handle(cx));
        self.history_view = Some((view, sub));
        cx.notify();
    }

    /// Local History's Restore: the file gets `text` back. An open editor takes it as one
    /// undoable edit; the text it replaces is kept as a version first.
    fn restore_version(&mut self, path: PathBuf, text: String, cx: &mut Context<Self>) {
        let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let editor = self.panes.iter().find_map(|p| p.read(cx).editor_for(&path, cx));
        let history = self.local_history.clone();
        match editor {
            Some(editor) => {
                if let (Some(h), Some(now)) = (history, editor.read(cx).text_for_history()) {
                    let p = path.clone();
                    cx.background_spawn(async move {
                        let _ = h.record(&p, Some(now.as_bytes()), "Before restore");
                    })
                    .detach();
                }
                editor.update(cx, |e, cx| e.restore_text(&text, cx));
                self.notify_user(format!("Restored {name}: Ctrl+Z takes it back"), false, cx);
            }
            None => {
                cx.spawn(async move |this, cx| {
                    let p = path.clone();
                    let result = cx
                        .background_spawn(async move {
                            if let Some(h) = &history {
                                let _ = h.record_file(&p, "Before restore");
                            }
                            if let Some(parent) = p.parent() {
                                std::fs::create_dir_all(parent)?;
                            }
                            graphyne_core::fs_util::atomic_write(&p, text.as_bytes())?;
                            if let Some(h) = &history {
                                let _ = h.record(&p, Some(text.as_bytes()), "Restored");
                            }
                            anyhow::Ok(())
                        })
                        .await;
                    this.update(cx, |this, cx| {
                        match result {
                            Ok(()) => this.notify_user(format!("Restored {name}"), false, cx),
                            Err(e) => this.notify_user(format!("Couldn't restore {name}: {e:#}"), true, cx),
                        }
                        this.git.update(cx, |g, cx| g.refresh(cx));
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    fn local_history(&mut self, _: &LocalHistory, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.pane().read(cx).active_editor().and_then(|e| e.read(cx).path.clone());
        self.open_history(path, false, window, cx);
    }

    fn local_history_project(&mut self, _: &LocalHistoryProject, window: &mut Window, cx: &mut Context<Self>) {
        self.open_history(None, true, window, cx);
    }

    fn open_merge(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let git = self.git.read(cx);
        let Some(root) = git.info.as_ref().map(|i| i.root.clone()) else { return };
        let kind = git.merge.as_ref().map(|m| m.kind).unwrap_or(graphyne_git::merge::MergeKind::Merge);
        let Some(rel) = graphyne_git::rel_path(&root, &path) else { return };
        // Unsaved edits of the file would be written over the result later.
        let saves = self.save_all_panes(cx);
        for s in saves {
            s.detach();
        }
        let view = cx.new(|cx| MergeView::new(root, rel, kind, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev, window, cx| {
            match ev {
                MergeEvent::Close => {}
                MergeEvent::Resolved(rel) => {
                    this.notify_user(format!("Resolved {rel}"), false, cx);
                    let line = format!("Resolved {rel}");
                    this.git.update(cx, |g, cx| {
                        g.set_status(line, false, cx);
                        g.refresh(cx);
                    });
                }
            }
            this.merge_view = None;
            this.pane().read(cx).focus_active(window, cx);
            cx.notify();
        });
        window.focus(&view.focus_handle(cx));
        self.merge_view = Some((view, sub));
        cx.notify();
    }

    fn git_pull(&mut self, _: &GitPull, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run_op(GitOp::Pull, cx));
    }

    fn git_push(&mut self, _: &GitPush, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run_op(GitOp::Push, cx));
    }

    fn git_fetch(&mut self, _: &GitFetch, _: &mut Window, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run_op(GitOp::Fetch, cx));
    }

    fn git_branches(&mut self, _: &GitBranches, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_branches(window, cx);
    }

    fn recent_files_action(&mut self, _: &RecentFiles, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.is_some() {
            return self.toggle_search(window, cx);
        }
        let root = self.root.clone();
        let files: Vec<String> = self
            .recent_files
            .iter()
            .filter(|p| p.exists())
            .map(|p| p.strip_prefix(&root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| p.to_string_lossy().to_string()))
            .collect();
        self.open_search_view(cx.new(|cx| SearchView::recent(Arc::new(files), cx)), window, cx);
    }

    fn find_in_files(&mut self, _: &FindInFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find_panel(false, window, cx);
    }

    fn replace_in_files_action(&mut self, _: &ReplaceInFiles, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find_panel(true, window, cx);
    }

    /// The Search tab, with the editor's selection (one line) as the query.
    fn open_find_panel(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.left = true;
        self.left_tab = LeftTab::Search;
        let selection = self.pane().read(cx).active_editor().map(|e| {
            let e = e.read(cx);
            let r = e.selection();
            e.text_in(r)
        });
        self.find.update(cx, |f, cx| f.open(selection, replace, window, cx));
        cx.notify();
    }

    /// Replace All from the Search tab: open files take the replacements as one undo step
    /// each; closed files are changed on disk after their text is kept in Local History.
    fn replace_in_files(&mut self, files: std::sync::Arc<Vec<FileReplace>>, cx: &mut Context<Self>) {
        let history = self.local_history.clone();
        let mut done = 0usize;
        let mut done_files = 0usize;
        let mut closed: Vec<(PathBuf, Vec<graphyne_core::search::Edit>)> = Vec::new();
        for f in files.iter() {
            let editor = self.panes.iter().find_map(|p| p.read(cx).editor_for(&f.path, cx));
            match editor {
                Some(editor) => {
                    if let (Some(h), Some(text)) = (history.clone(), editor.read(cx).text_for_history()) {
                        let p = f.path.clone();
                        cx.background_spawn(async move {
                            let _ = h.record(&p, Some(text.as_bytes()), "Before replace");
                        })
                        .detach();
                    }
                    let edits: Vec<(usize, usize, String, String)> = f.edits.iter().map(|h| (h.line, h.column, h.text.clone(), h.replacement.clone().unwrap_or_default())).collect();
                    let n = editor.update(cx, |e, cx| e.replace_found(&edits, cx));
                    done += n;
                    done_files += usize::from(n > 0);
                }
                None => closed.push((
                    f.path.clone(),
                    f.edits.iter().map(|h| graphyne_core::search::Edit { range: h.range.clone(), old: h.text.clone(), new: h.replacement.clone().unwrap_or_default() }).collect(),
                )),
            }
        }
        let saves = self.save_all_panes(cx);
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            for s in saves {
                s.await;
            }
            let (n, n_files, failed) = cx
                .background_spawn(async move {
                    let (mut n, mut n_files, mut failed) = (0usize, 0usize, Vec::new());
                    for (path, edits) in closed {
                        let rel = path.strip_prefix(&root).map(|r| r.display().to_string()).unwrap_or_else(|_| path.display().to_string());
                        let result = std::fs::read(&path).map_err(|e| e.to_string()).and_then(|bytes| {
                            let new = graphyne_core::search::apply_edits(&bytes, &edits)?;
                            if let Some(h) = &history {
                                let _ = h.record(&path, Some(&bytes), "Before replace");
                            }
                            graphyne_core::fs_util::atomic_write(&path, &new).map_err(|e| format!("{e:#}"))?;
                            if let Some(h) = &history {
                                let _ = h.record(&path, Some(&new), "Replaced");
                            }
                            Ok(())
                        });
                        match result {
                            Ok(()) => {
                                n += edits.len();
                                n_files += 1;
                            }
                            Err(e) => failed.push(format!("{rel}: {e}")),
                        }
                    }
                    (n, n_files, failed)
                })
                .await;
            this.update(cx, |this, cx| {
                let (total, files) = (done + n, done_files + n_files);
                this.notify_user(format!("Replaced {total} match{} in {files} file{}", if total == 1 { "" } else { "es" }, if files == 1 { "" } else { "s" }), false, cx);
                for f in &failed {
                    this.notify_user(format!("Not replaced in {f}"), true, cx);
                }
                this.find.update(cx, |f, cx| f.replaced(cx));
                this.git.update(cx, |g, cx| g.refresh(cx));
            })
            .ok();
        })
        .detach();
    }
    fn quit(&mut self, _: &Quit, _: &mut Window, cx: &mut Context<Self>) {
        self.lsp_store.read(cx).shutdown_all();
        let tasks = self.save_all_panes(cx);
        cx.spawn(async move |_, cx| {
            for t in tasks {
                t.await;
            }
            cx.update(crate::quit_app).ok();
        })
        .detach();
    }
    /// Problems / TODO of the project in the bottom panel.
    fn show_problems(&mut self, mode: crate::problems_panel::Mode, cx: &mut Context<Self>) {
        self.problems.update(cx, |p, cx| {
            p.mode = mode;
            cx.notify();
        });
        self.bottom = true;
        self.bottom_view = BottomView::Problems;
        cx.notify();
    }

    /// ▶ of a request in a `.http` file, or Ctrl+Enter on it: send it, the answer in the
    /// bottom panel.
    fn run_http(&mut self, path: PathBuf, line: usize, text: String, cx: &mut Context<Self>) {
        match self.http.update(cx, |h, cx| h.run(path, line, &text, cx)) {
            Ok(()) => {
                self.bottom = true;
                self.bottom_view = BottomView::Http;
                cx.notify();
            }
            Err(e) => self.notify_user(e, true, cx),
        }
    }

    fn run_http_action(&mut self, _: &RunHttpRequest, _: &mut Window, cx: &mut Context<Self>) {
        match self.pane().read(cx).active_editor().and_then(|e| e.read(cx).http_at_caret()) {
            Some((path, line, text)) => self.run_http(path, line, text, cx),
            None => self.notify_user("Ctrl+Enter sends the HTTP request at the caret of a .http or .rest file", false, cx),
        }
    }

    fn show_problems_action(&mut self, _: &ShowProblems, _: &mut Window, cx: &mut Context<Self>) {
        self.show_problems(crate::problems_panel::Mode::Problems, cx);
    }

    fn show_todo_action(&mut self, _: &ShowTodo, _: &mut Window, cx: &mut Context<Self>) {
        self.show_problems(crate::problems_panel::Mode::Todo, cx);
    }

    /// Ctrl+Shift+V / the eye button of a `.md` tab: its preview in the other half (the editor
    /// keeps the focus); shown again when it is open already.
    fn open_markdown_preview(&mut self, _: &OpenMarkdownPreview, window: &mut Window, cx: &mut Context<Self>) {
        let from = usize::from(self.right_active);
        let source = self.panes[from].read(cx).active_editor().and_then(|e| {
            let path = e.read(cx).path.clone()?;
            crate::markdown_preview::is_markdown(&path).then_some((e, path))
        });
        let Some((editor, path)) = source else {
            self.notify_user("Open a Markdown file (.md) to preview it", false, cx);
            return;
        };
        let open = (0..2).find_map(|i| self.panes[i].read(cx).preview_index(&path, cx).map(|ix| (i, ix)));
        match open {
            Some((i, ix)) => self.panes[i].update(cx, |p, cx| p.activate(ix, window, cx)),
            None => {
                let to = 1 - from;
                self.panes[to].update(cx, |p, cx| {
                    let view = p.new_preview(path, Some(editor), cx);
                    p.insert_item(PaneItem::Preview(view), None, window, cx);
                });
            }
        }
        self.panes[from].read(cx).focus_active(window, cx);
        self.split_changed(window, cx);
    }

    /// Previews that read their file from disk (restored with the session) follow its editor
    /// once that is open.
    fn attach_previews(&mut self, cx: &mut Context<Self>) {
        let previews: Vec<_> = self.panes.iter().flat_map(|p| p.read(cx).previews()).filter(|p| !p.read(cx).has_editor()).collect();
        for preview in previews {
            let path = preview.read(cx).path.clone();
            if let Some(editor) = self.panes.iter().find_map(|p| p.read(cx).editor_for(&path, cx)) {
                preview.update(cx, |p, cx| p.set_editor(editor, cx));
            }
        }
    }

    /// ▶ in the gutter / Ctrl+Shift+F10 (Ctrl+Shift+F9 under the debugger): save everything,
    /// then run `items` of `path` (all of its tests when empty) with the picked run
    /// configuration's variables.
    fn run_tests(&mut self, fw: Framework, path: PathBuf, items: Vec<TestItem>, debug: bool, window: &mut Window, cx: &mut Context<Self>) {
        if fw == Framework::Pytest && !self.ensure_python_env(cx) {
            self.after_env.push(AfterEnv::Tests(fw, path, items, debug));
            return;
        }
        let mut env = Vec::new();
        let mut path_dirs = Vec::new();
        if fw == Framework::Pytest {
            let (vars, dirs) = graphyne_core::python_env::terminal_env(&self.root);
            env.extend(vars);
            path_dirs = dirs;
        }
        if let Some(config) = self.selected_config() {
            env.extend(config.env_vars(&self.root));
        }
        let request = TestRequest { framework: fw, file: path, items, env, path_dirs, debug };
        self.start_tests(Some(request), window, cx);
    }

    /// After saving: `request`, or the last run again.
    fn start_tests(&mut self, request: Option<TestRequest>, window: &mut Window, cx: &mut Context<Self>) {
        let saves = self.save_all_panes(cx);
        let runner = self.test_runner.clone();
        cx.spawn_in(window, async move |_, cx| {
            for s in saves {
                s.await;
            }
            runner
                .update(cx, |r, cx| match request {
                    Some(request) => r.run(request, cx),
                    None => r.rerun(cx),
                })
                .ok();
        })
        .detach();
    }

    /// Ctrl+Shift+F10: the test at the caret, the file's tests when the caret isn't in one,
    /// the last run again outside a test file.
    fn run_tests_at_caret(&mut self, _: &RunTestsAtCaret, window: &mut Window, cx: &mut Context<Self>) {
        self.tests_at_caret(false, window, cx);
    }

    /// Ctrl+Shift+F9: the test at the caret (or the file's tests) under the debugger.
    fn debug_tests_at_caret(&mut self, _: &DebugTestsAtCaret, window: &mut Window, cx: &mut Context<Self>) {
        self.tests_at_caret(true, window, cx);
    }

    fn tests_at_caret(&mut self, debug: bool, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.pane().read(cx).active_editor().and_then(|e| e.read(cx).tests_at_caret());
        match target {
            Some((fw, path, items)) => self.run_tests(fw, path, items, debug, window, cx),
            None if self.test_runner.read(cx).run.is_some() => self.start_tests(None, window, cx),
            None => self.notify_user("No tests in this file (pytest, cargo test, Jest, Vitest, go test)", true, cx),
        }
    }

    /// Shift+F9: save everything, then start a DAP session for the active file.
    fn debug_active(&mut self, _: &DebugActive, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(config) = self.selected_config() {
            if config.file.trim().is_empty() {
                self.notify_user(format!("\u{201c}{}\u{201d} runs a command: Debug needs a configuration with a file", config.name), true, cx);
                return;
            }
            let path = self.root.join(config.file.trim());
            let settings = Some(config.settings(&self.root));
            if LanguageId::from_path(&path) == LanguageId::Python && !self.ensure_python_env(cx) {
                self.after_env.push(AfterEnv::Debug(path, settings));
                return;
            }
            return self.debug_file(path, settings, window, cx);
        }
        let Some(path) = self.pane().read(cx).active_editor().and_then(|e| e.read(cx).path.clone()) else {
            self.notify_user("Open a file to debug it", true, cx);
            return;
        };
        if LanguageId::from_path(&path) == LanguageId::Python && !self.ensure_python_env(cx) {
            self.after_env.push(AfterEnv::Debug(path, None));
            return;
        }
        self.debug_file(path, None, window, cx);
    }

    fn debug_file(&mut self, path: PathBuf, settings: Option<RunSettings>, window: &mut Window, cx: &mut Context<Self>) {
        let saves = self.save_all_panes(cx);
        let debugger = self.debugger.clone();
        cx.spawn_in(window, async move |_, cx| {
            for s in saves {
                s.await;
            }
            debugger.update(cx, |d, cx| d.start(path, settings, cx)).ok();
        })
        .detach();
    }
    fn debug_resume(&mut self, _: &DebugResume, _: &mut Window, cx: &mut Context<Self>) {
        self.debugger.update(cx, |d, cx| d.resume(cx));
    }
    fn debug_step_over(&mut self, _: &DebugStepOver, _: &mut Window, cx: &mut Context<Self>) {
        self.debugger.update(cx, |d, cx| d.step_over(cx));
    }
    fn debug_step_into(&mut self, _: &DebugStepInto, _: &mut Window, cx: &mut Context<Self>) {
        self.debugger.update(cx, |d, cx| d.step_into(cx));
    }
    fn debug_step_out(&mut self, _: &DebugStepOut, _: &mut Window, cx: &mut Context<Self>) {
        self.debugger.update(cx, |d, cx| d.step_out(cx));
    }
    fn debug_stop(&mut self, _: &DebugStop, _: &mut Window, cx: &mut Context<Self>) {
        self.debugger.update(cx, |d, cx| d.stop(cx));
    }

    fn search_action(&mut self, _: &SearchEverywhere, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_search(window, cx);
    }
    fn run_action(&mut self, _: &RunActive, window: &mut Window, cx: &mut Context<Self>) {
        self.run_active(window, cx);
    }
    fn detach_action(&mut self, _: &ToggleDetachTerminal, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_detach(window, cx);
    }

    fn toggle_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.search.take().is_some() {
            self.pane().read(cx).focus_active(window, cx);
            cx.notify();
            return;
        }
        let symbols = self.pane().read(cx).active_editor().map(|e| e.read(cx).outline.clone()).unwrap_or_default();
        let files = self.files.clone();
        let view = cx.new(|cx| SearchView::new(files, symbols, cx));
        self.open_search_view(view, window, cx);
    }

    fn open_search_view(&mut self, view: Entity<SearchView>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(&view, window, |this, _, ev, window, cx| match ev {
            SearchEvent::Dismiss => {
                this.search = None;
                this.pane().read(cx).focus_active(window, cx);
                cx.notify();
            }
            SearchEvent::Confirm(item) => {
                this.search = None;
                match item.clone() {
                    SearchItem::File(rel) => {
                        let path = this.root.join(rel);
                        this.open_file(path, None, window, cx);
                    }
                    SearchItem::Symbol { row } => {
                        if let Some(e) = this.pane().read(cx).active_editor() {
                            e.update(cx, |e, cx| e.go_to(row, 0, window, cx));
                        }
                    }
                    SearchItem::Action(a) => this.run_ide_action(a, window, cx),
                }
                cx.notify();
            }
        });
        window.focus(&view.focus_handle(cx));
        self.search = Some((view, sub));
        cx.notify();
    }

    fn run_ide_action(&mut self, a: IdeAction, window: &mut Window, cx: &mut Context<Self>) {
        match a {
            IdeAction::ToggleLeft => self.toggle_left(&ToggleLeftDock, window, cx),
            IdeAction::ToggleBottom => self.toggle_bottom(&ToggleBottomDock, window, cx),
            IdeAction::ToggleRight => self.toggle_right(&ToggleRightDock, window, cx),
            IdeAction::Run => self.run_active(window, cx),
            IdeAction::NewTerminal => self.new_terminal(&NewTerminal, window, cx),
            IdeAction::DetachTerminal => self.toggle_detach(window, cx),
            IdeAction::FindInFiles => self.find_in_files(&FindInFiles, window, cx),
            IdeAction::SaveAll => self.save_all(&SaveAll, window, cx),
            IdeAction::NewFile => self.new_file(&NewFile, window, cx),
            IdeAction::NewFolder => self.new_folder(&NewFolder, window, cx),
            IdeAction::OpenFile => self.open_file_action(&OpenFile, window, cx),
            IdeAction::SaveAs => self.save_as(&SaveAs, window, cx),
            IdeAction::CloseAllTabs => self.close_all_tabs(&CloseAllTabs, window, cx),
            IdeAction::DatabasePanel => self.show_database_panel(cx),
            IdeAction::AddDatabase => {
                self.show_database_panel(cx);
                self.db_panel.update(cx, |p, cx| p.add_existing(cx));
            }
            IdeAction::NewDatabase => {
                self.show_database_panel(cx);
                self.db_panel.update(cx, |p, cx| p.create_new(cx));
            }
            IdeAction::GitPanel => {
                self.left = true;
                self.left_tab = LeftTab::Git;
                window.focus(&self.git.focus_handle(cx));
            }
            IdeAction::History => {
                self.left = true;
                self.left_tab = LeftTab::History;
            }
            IdeAction::GitPull => self.git.update(cx, |g, cx| g.run_op(GitOp::Pull, cx)),
            IdeAction::GitPush => self.git.update(cx, |g, cx| g.run_op(GitOp::Push, cx)),
            IdeAction::GitFetch => self.git.update(cx, |g, cx| g.run_op(GitOp::Fetch, cx)),
            IdeAction::GitBranches => self.toggle_branches(window, cx),
            IdeAction::ToggleSoftWrap => {
                if let Some(editor) = self.pane().read(cx).active_editor() {
                    editor.update(cx, |e, cx| e.toggle_wrap(cx));
                }
            }
            IdeAction::SplitMove => self.split_move(&SplitMove, window, cx),
            IdeAction::LocalHistory => self.local_history(&LocalHistory, window, cx),
            IdeAction::LocalHistoryProject => self.local_history_project(&LocalHistoryProject, window, cx),
            IdeAction::GitFileHistory => self.git_file_history(&crate::actions::GitFileHistory, window, cx),
            IdeAction::GitLinesHistory => self.git_lines_history(&crate::actions::GitLinesHistory, window, cx),
            IdeAction::CheckForUpdates => crate::updater::check_now(cx),
            IdeAction::ReportProblem => cx.open_url(&graphyne_core::update::problem_report_url()),
            IdeAction::GitBlame => {
                if let Some(editor) = self.pane().read(cx).active_editor() {
                    editor.update(cx, |e, cx| e.toggle_blame(cx));
                } else {
                    self.notify_user("Open a file to see who changed its lines", false, cx);
                }
            }
            IdeAction::OpenFolder => crate::prompt_open_folder(cx),
            IdeAction::CloseProject => self.close_project(window, cx),
            IdeAction::Plugins => self.pane().update(cx, |p, cx| p.open_plugins_page(window, cx)),
            IdeAction::Settings => self.pane().update(cx, |p, cx| p.open_settings_page(window, cx)),
            IdeAction::PythonInterpreter => {
                self.menu = None;
                self.toggle_menu(Menu::Python, cx);
            }
            IdeAction::Quit => self.quit(&Quit, window, cx),
        }
        cx.notify();
    }

    /// Universal One-Click Run: auto-save everything, then route by file type.
    /// Run-menu preset in its own terminal tab (detachable like any terminal). Commands that
    /// need a target are typed without Enter so the user can append host / URL / binary.
    fn run_preset(&mut self, preset: &'static graphyne_core::presets::Preset, window: &mut Window, cx: &mut Context<Self>) {
        let saves = self.save_all_panes(cx);
        let line = if preset.needs_target { preset.command.to_string() } else { format!("{}\r", preset.command) };
        let cwd = self.root.clone();
        if self.detached.is_none() {
            self.bottom = true;
        }
        self.bottom_view = BottomView::Terminal;
        cx.spawn_in(window, async move |this, cx| {
            for s in saves {
                s.await;
            }
            this.update_in(cx, |this, window, cx| {
                this.terminal.update(cx, |t, cx| t.run_in_tab(preset.label, cwd, &line, cx));
                this.terminal.read(cx).focus_active(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn run_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // One Run for everything: in an SQL console it runs the query.
        if let Some(PaneItem::DbConsole(console)) = self.pane().read(cx).active_item().cloned() {
            console.update(cx, |c, cx| c.run_query(window, cx));
            return;
        }
        if let Some(config) = self.selected_config() {
            return self.run_config(config, window, cx);
        }
        self.run_current_file(window, cx);
    }

    /// ▷ on the file in the editor, whatever configuration is picked.
    fn run_current_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.pane().read(cx).active_editor() else {
            self.notify_user("Open a file to run it", true, cx);
            return;
        };
        let Some(path) = editor.read(cx).path.clone() else { return };
        if LanguageId::from_path(&path) == LanguageId::Python && !self.ensure_python_env(cx) {
            self.after_env.push(AfterEnv::Run(path, None));
            return;
        }
        self.run_file(path, None, window, cx);
    }

    fn selected_config(&self) -> Option<RunConfig> {
        let name = self.run_choice.as_ref()?;
        self.run_configs.configurations.iter().find(|c| &c.name == name).cloned()
    }

    /// Run a configuration: its file the usual way, or its command, with its arguments,
    /// variables and folder, in a terminal tab of its own.
    fn run_config(&mut self, config: RunConfig, window: &mut Window, cx: &mut Context<Self>) {
        let settings = config.settings(&self.root);
        if !config.file.trim().is_empty() {
            let path = self.root.join(config.file.trim());
            if !path.is_file() {
                self.notify_user(format!("\u{201c}{}\u{201d}: {} is not in the project", config.name, config.file), true, cx);
                return;
            }
            if LanguageId::from_path(&path) == LanguageId::Python && !self.ensure_python_env(cx) {
                self.after_env.push(AfterEnv::Run(path, Some(settings)));
                return;
            }
            return self.run_file(path, Some(settings), window, cx);
        }
        let shell = ShellKind::native();
        let cwd = settings.cwd.clone().unwrap_or_else(|| self.root.clone());
        let command = if settings.args.is_empty() { config.command.trim().to_string() } else { format!("{} {}", config.command.trim(), settings.args) };
        let line = graphyne_core::run::pty_line(shell, &cwd, &command);
        self.start_in_terminal(settings, cwd, line, window, cx);
    }

    /// After saving, a run in its terminal tab (a configuration's: a fresh tab with its
    /// variables).
    fn start_in_terminal(&mut self, settings: RunSettings, cwd: PathBuf, line: String, window: &mut Window, cx: &mut Context<Self>) {
        let saves = self.save_all_panes(cx);
        if self.detached.is_none() {
            self.bottom = true;
        }
        self.bottom_view = BottomView::Terminal;
        cx.spawn_in(window, async move |this, cx| {
            for s in saves {
                s.await;
            }
            this.update_in(cx, |this, window, cx| {
                this.terminal.update(cx, |t, cx| t.run_config_in_tab(&settings.label, cwd, &line, settings.env.clone(), cx));
                this.terminal.read(cx).focus_active(window, cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// The form for a new configuration (from the file in the editor) or an existing one.
    fn open_run_form(&mut self, existing: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let config = match &existing {
            Some(name) => self.run_configs.configurations.iter().find(|c| &c.name == name).cloned().unwrap_or_default(),
            None => {
                let file = self.pane().read(cx).active_editor().and_then(|e| e.read(cx).path.clone());
                let rel = file.as_deref().and_then(|p| p.strip_prefix(&self.root).ok()).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                let stem = file.as_deref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Run".into());
                let mut name = stem.clone();
                let mut n = 2;
                while self.run_configs.configurations.iter().any(|c| c.name.eq_ignore_ascii_case(&name)) {
                    name = format!("{stem} {n}");
                    n += 1;
                }
                RunConfig { name, file: rel, ..Default::default() }
            }
        };
        let others: Vec<RunConfig> = self.run_configs.configurations.iter().filter(|c| Some(&c.name) != existing.as_ref()).cloned().collect();
        let form = cx.new(|cx| RunConfigForm::new(config, existing, others, cx));
        let sub = cx.subscribe_in(&form, window, |this, _, ev, window, cx| {
            match ev {
                RunFormEvent::Save { old, config } => {
                    let list = &mut this.run_configs.configurations;
                    match old.as_ref().and_then(|o| list.iter().position(|c| &c.name == o)) {
                        Some(ix) => list[ix] = config.clone(),
                        None => list.push(config.clone()),
                    }
                    // The saved one is the one ▷ runs now.
                    this.run_choice = Some(config.name.clone());
                    this.save_run_configs(cx);
                }
                RunFormEvent::Delete(name) => {
                    this.run_configs.configurations.retain(|c| &c.name != name);
                    if this.run_choice.as_ref() == Some(name) {
                        this.run_choice = None;
                    }
                    this.save_run_configs(cx);
                }
                RunFormEvent::Cancel => {}
            }
            this.run_form = None;
            this.pane().read(cx).focus_active(window, cx);
            cx.notify();
        });
        window.focus(&form.focus_handle(cx));
        self.run_form = Some((form, sub));
        cx.notify();
    }

    fn save_run_configs(&mut self, cx: &mut Context<Self>) {
        if let Err(e) = graphyne_core::run_config::save(&self.root, &self.run_configs) {
            self.notify_user(format!("Couldn't save .graphyne/run.json: {e:#}"), true, cx);
        }
    }

    /// Run `path` unless its compiler / runtime is missing (then say what to install).
    fn run_file(&mut self, path: PathBuf, settings: Option<RunSettings>, window: &mut Window, cx: &mut Context<Self>) {
        let lang = LanguageId::from_path(&path);
        let root = self.root.clone();
        if let Some(note) = graphyne_core::run::prepare_note(lang) {
            self.notify_user(note, false, cx);
        }
        cx.spawn_in(window, async move |this, cx| {
            let file = path.clone();
            // What Graphyne brings itself (Lua) first, then what has to be installed.
            let missing = cx.background_spawn(async move { graphyne_core::run::prepare(lang).map(|()| graphyne_core::toolchain::missing_for_run(lang, &file, &root)) }).await;
            this.update_in(cx, |this, window, cx| match missing {
                Err(e) => {
                    this.notify_user(format!("Run: {e}"), true, cx);
                    this.show_notifications = true;
                    this.unread = false;
                    cx.notify();
                }
                Ok(Some(m)) => {
                    this.notify_user(m.message(lang), true, cx);
                    this.missing_tools.insert(lang, m);
                    this.show_notifications = true;
                    this.unread = false;
                    cx.notify();
                }
                Ok(None) => {
                    this.missing_tools.remove(&lang);
                    this.launch_run(path, settings, window, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn launch_run(&mut self, path: PathBuf, settings: Option<RunSettings>, window: &mut Window, cx: &mut Context<Self>) {
        let shell = ShellKind::native();
        let args = settings.as_ref().map(|s| s.args.clone()).unwrap_or_default();
        let plan = graphyne_core::run::plan_with_args(&path, &self.root, shell, &args);
        // A configuration: its own folder, variables and tab.
        if let (Some(settings), RunPlan::Pty { cwd, command, .. }) = (settings, &plan) {
            let cwd = settings.cwd.clone().unwrap_or_else(|| cwd.clone());
            let line = graphyne_core::run::pty_line(shell, &cwd, command);
            return self.start_in_terminal(settings, cwd, line, window, cx);
        }
        let saves = self.save_all_panes(cx);
        match plan {
            RunPlan::Pty { label, cwd, command } => {
                let line = graphyne_core::run::pty_line(shell, &cwd, &command);
                if self.detached.is_none() {
                    self.bottom = true;
                }
                cx.spawn_in(window, async move |this, cx| {
                    for s in saves {
                        s.await;
                    }
                    this.update_in(cx, |this, window, cx| {
                        this.terminal.update(cx, |t, cx| t.run_in_tab(&label, cwd, &line, cx));
                        this.terminal.read(cx).focus_active(window, cx);
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            RunPlan::WebPreview { entry, .. } => {
                // Serve the project on 127.0.0.1 and open the page there; saves reload it.
                let existing = self.live_server.clone();
                let root = self.root.clone();
                cx.spawn(async move |this, cx| {
                    for s in saves {
                        s.await;
                    }
                    let started = cx
                        .background_spawn(async move {
                            let server = match existing {
                                Some(server) => server,
                                None => graphyne_core::live_server::LiveServer::start(root)?,
                            };
                            // A stylesheet previews through the page next to it.
                            let page = match entry.extension().and_then(|e| e.to_str()) {
                                Some("css" | "scss") => entry.parent().map(|d| d.join("index.html")).filter(|p| p.is_file()).unwrap_or(entry),
                                _ => entry,
                            };
                            let url = server.url_for(&page);
                            Ok::<_, std::io::Error>((server, url))
                        })
                        .await;
                    this.update(cx, |this, cx| match started {
                        Ok((server, url)) => {
                            this.live_server = Some(server);
                            match url {
                                Some(url) => {
                                    cx.open_url(&url);
                                    this.notify_user(format!("Live preview at {url}: the page reloads on every save"), false, cx);
                                }
                                None => this.notify_user("Live preview serves only files inside the project folder", true, cx),
                            }
                        }
                        Err(e) => this.notify_user(format!("Live preview server failed to start: {e}"), true, cx),
                    })
                    .ok();
                })
                .detach();
            }
            RunPlan::Sql { .. } => self.notify_user("SQL execution → DataGrid requires a database connection (planned: sqlx pools)", true, cx),
            RunPlan::Unsupported { reason } => self.notify_user(reason, true, cx),
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- detachable terminal

    fn toggle_detach(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(handle) = self.detached.take() {
            // The request may come from inside the detached window itself (its Attach button);
            // that window is borrowed until the current event finishes, so close it afterwards.
            cx.defer(move |cx| {
                handle.update(cx, |_, w, _| w.remove_window()).ok();
            });
            self.attach_terminal(window, cx);
            return;
        }
        let panel = self.terminal.clone();
        panel.update(cx, |p, cx| {
            p.detached = true;
            p.ensure_terminal(cx);
            cx.notify();
        });
        let weak = cx.entity().downgrade();
        let title: SharedString = format!("Terminal — {}", self.project_name).into();
        let options = WindowOptions {
            titlebar: Some(TitlebarOptions { title: Some(title.clone()), appears_transparent: true, traffic_light_position: Some(point(px(12.), px(12.))) }),
            window_bounds: Some(crate::window_fit::new_window(crate::window_fit::TERMINAL, cx)),
            window_decorations: Some(WindowDecorations::Client),
            window_min_size: Some(size(px(420.), px(240.))),
            app_id: Some("graphyne".into()),
            ..Default::default()
        };
        let result = cx.open_window(options, |window, cx| {
            let w = weak.clone();
            window.on_window_should_close(cx, move |_, cx| {
                w.update(cx, |ws, cx| {
                    ws.detached = None;
                    ws.terminal.update(cx, |p, cx| {
                        p.detached = false;
                        cx.notify();
                    });
                    ws.bottom = true;
                    cx.notify();
                })
                .ok();
                true
            });
            let view = cx.new(|_| DetachedTerminal { panel: panel.clone(), title: title.clone() });
            panel.read(cx).focus_active(window, cx);
            view
        });
        match result {
            Ok(handle) => {
                self.detached = Some(handle);
                self.pane().read(cx).focus_active(window, cx);
            }
            Err(err) => {
                self.terminal.update(cx, |p, _| p.detached = false);
                self.notify_user(format!("Could not open terminal window: {err:#}"), true, cx);
            }
        }
        cx.notify();
    }

    fn attach_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal.update(cx, |p, cx| {
            p.detached = false;
            cx.notify();
        });
        self.bottom = true;
        self.terminal.read(cx).focus_active(window, cx);
        cx.notify();
    }

    // ---------------------------------------------------------------- input plumbing

    fn on_modifiers(&mut self, ev: &ModifiersChangedEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = ev.modifiers;
        let only_shift = m.shift && !m.control && !m.alt && !m.platform;
        if only_shift && !self.shift_down {
            let now = Instant::now();
            if self.last_shift.is_some_and(|t| now.duration_since(t) < Duration::from_millis(400)) {
                self.last_shift = None;
                self.shift_down = true;
                self.toggle_search(window, cx);
                return;
            }
            self.last_shift = Some(now);
        } else if !m.shift && (m.control || m.alt || m.platform) {
            self.last_shift = None;
        }
        self.shift_down = m.shift;
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(which) = self.dragging else { return };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.dragging = None;
            return;
        }
        let vp = window.viewport_size();
        match which {
            Splitter::Left => self.left_width = (ev.position.x - theme::gap()).clamp(px(160.), vp.width * 0.5),
            Splitter::Right => self.right_width = (vp.width - ev.position.x - theme::gap()).clamp(px(180.), vp.width * 0.5),
            Splitter::Bottom => {
                let bottom_edge = vp.height - px(theme::STATUS_BAR_HEIGHT);
                self.bottom_height = (bottom_edge - ev.position.y).clamp(px(80.), vp.height - px(220.));
            }
            Splitter::Center => {
                // The editor area lies between the side panels that are open.
                let gap = theme::gap();
                let left = gap + if self.left { self.left_width + gap } else { px(0.) };
                let right = vp.width - gap - if self.right { self.right_width + gap } else { px(0.) };
                if right > left {
                    self.split_ratio = ((ev.position.x - left) / (right - left)).clamp(0.2, 0.8);
                }
            }
        }
        cx.notify();
    }

    // ---------------------------------------------------------------- rendering

    fn splitter(&self, which: Splitter, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let vertical = which != Splitter::Bottom;
        div()
            .id(match which {
                Splitter::Left => "split-left",
                Splitter::Right => "split-right",
                Splitter::Bottom => "split-bottom",
                Splitter::Center => "split-center",
            })
            .flex_none()
            .when(vertical, |d| d.w(theme::gap()).h_full().cursor(CursorStyle::ResizeLeftRight))
            .when(!vertical, |d| d.h(theme::gap()).w_full().cursor(CursorStyle::ResizeUpDown))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.dragging = Some(which);
                cx.stop_propagation();
            }))
    }

    fn render_title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tint = color(c::TEXT_MUTED);
        // In an SQL console, ▷ runs the query.
        let console_active = matches!(self.pane().read(cx).active_item(), Some(PaneItem::DbConsole(_)));
        let left_cluster = div()
            .flex()
            .flex_1()
            .flex_basis(px(0.))
            .items_center()
            .gap(px(2.))
            .when(cfg!(target_os = "macos"), |d| d.pl(px(72.)))
            .child(
                title_button("file-menu", Icon::Menu, if self.menu == Some(Menu::File) { color(c::TEXT) } else { tint })
                    .when(self.menu != Some(Menu::File), |b| b.tooltip(tooltip("File", None)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::File, cx))),
            )
            .child(vsep())
            .child(
                title_button("toggle-left", if self.left { Icon::PanelLeftOn } else { Icon::PanelLeft }, if self.left { color(c::TEXT) } else { tint })
                    .tooltip(crate::components::command_tooltip("Left Panel", "toggle_left_panel"))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_left(&ToggleLeftDock, w, cx))),
            )
            .child(
                title_button("toggle-bottom", if self.bottom && self.detached.is_none() { Icon::PanelBottomOn } else { Icon::PanelBottom }, if self.bottom { color(c::TEXT) } else { tint })
                    .tooltip(crate::components::command_tooltip("Bottom Panel", "toggle_terminal"))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_bottom(&ToggleBottomDock, w, cx))),
            )
            .child(
                title_button("toggle-right", if self.right { Icon::PanelRightOn } else { Icon::PanelRight }, if self.right { color(c::TEXT) } else { tint })
                    .tooltip(crate::components::command_tooltip("Right Panel", "toggle_right_panel"))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_right(&ToggleRightDock, w, cx))),
            )
            .child(vsep())
            .child(
                title_button("workspaces", Icon::Grid, if self.menu == Some(Menu::Projects) { color(c::TEXT) } else { tint })
                    .when(self.menu != Some(Menu::Projects), |b| b.tooltip(tooltip("Projects", None)))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Projects, cx))),
            );

        let branch = self.branch.clone();
        let git_state = self.git.read(cx);
        let git_op = git_state.op.clone();
        let (ahead, behind) = git_state.info.as_ref().map(|i| (i.ahead, i.behind)).unwrap_or((0, 0));
        let center = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(10.))
            .text_size(px(theme::UI_TEXT))
            .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(self.project_name.clone()))
            .when_some(branch, |d, b| {
                d.child(
                    div()
                        .id("branch")
                        .occlude()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .px(px(6.))
                        .h(px(24.))
                        .rounded(px(5.))
                        .text_color(color(c::TEXT_MUTED))
                        .hover(|s| s.bg(color(c::HOVER)))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, window, cx| this.toggle_branches(window, cx)))
                        .tooltip(tooltip("Branches: switch, create, pull, push", None))
                        .child(icon(Icon::Branch, 14., color(c::TEXT_MUTED)))
                        .child(b)
                        .when_some(git_op, |d, op| d.child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child(op)))
                        .when(ahead > 0, |d| d.child(div().text_size(px(11.5)).text_color(color(c::ACCENT)).child(format!("↑{ahead}"))))
                        .when(behind > 0, |d| d.child(div().text_size(px(11.5)).text_color(color(c::ACCENT)).child(format!("↓{behind}")))),
                )
            });

        let active_lang = self.pane().read(cx).active_editor().map(|e| e.read(cx).language);
        let lsp_status = active_lang.map(|l| self.lsp_store.read(cx).status_for(l));
        // Clicking the bolt installs a missing server Graphyne knows how to install.
        let installable = matches!(&lsp_status, Some(crate::lsp_store::ServerStatus::Missing { offer: Some(o), .. }) if o.blocked.is_none());
        let (bolt_color, _) = self.smart_mode(cx);
        let right_cluster = div()
            .flex()
            .flex_1()
            .flex_basis(px(0.))
            .items_center()
            .justify_end()
            .gap(px(2.))
            .child(
                title_button("smart-mode", Icon::Bolt, bolt_color)
                    .tooltip(live_tooltip(cx.entity().downgrade(), |ws: &Workspace, cx| ws.smart_mode(cx).1.into()))
                    .when_some(active_lang.filter(|_| installable), |b, lang| {
                    b.on_click(cx.listener(move |this, _, _, cx| {
                        this.lsp_offer = None;
                        this.lsp_store.update(cx, |s, cx| s.install(lang, cx));
                    }))
                }),
            )
            .child(
                title_button("run", Icon::Play, color(c::TEXT))
                    .when(!console_active, |b| b.tooltip(crate::components::command_tooltip("Run", "run")))
                    .when(console_active, |b| b.tooltip(crate::components::command_tooltip("Run Query: the statement under the cursor, or the selection", "sql_run")))
                    .on_click(cx.listener(|this, _, w, cx| this.run_active(w, cx))),
            )
            .child(
                div()
                    .id("run-menu")
                    .occlude()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .min_w(px(14.))
                    .h(px(28.))
                    .ml(px(-2.))
                    .gap(px(3.))
                    .when(self.run_choice.is_some(), |d| d.px(px(5.)))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .when(self.menu == Some(Menu::Run), |d| d.bg(color(c::HOVER)))
                    .hover(|s| s.bg(color(c::HOVER)))
                    .when_some(self.run_choice.clone(), |d, name| d.child(div().max_w(px(140.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(12.)).text_color(color(c::TEXT_MUTED)).child(name)))
                    .child(icon(Icon::ChevronDown, 12., tint))
                    .tooltip(tooltip("Run Configurations and Presets", None))
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Run, cx))),
            )
            .child(
                title_button("debug", Icon::Bug, if self.debugger.read(cx).is_live() { color(c::GREEN) } else { color(c::TEXT) })
                    .tooltip(crate::components::command_tooltip("Debug", "debug"))
                    .on_click(cx.listener(|this, _, w, cx| this.debug_active(&DebugActive, w, cx))),
            )
            .child(
                title_button("search", Icon::Search, tint)
                    .tooltip(tooltip("Search Everywhere", Some("Double Shift / Ctrl+K")))
                    .on_click(cx.listener(|this, _, w, cx| this.toggle_search(w, cx))),
            )
            .child(
                div()
                    .relative()
                    .child(
                        title_button("bell", Icon::Bell, tint).tooltip(tooltip("Notifications", None)).on_click(cx.listener(|this, _, _, cx| {
                            this.show_notifications = !this.show_notifications;
                            this.unread = false;
                            cx.notify();
                        })),
                    )
                    .when(self.unread, |d| d.child(div().absolute().top(px(6.)).right(px(6.)).size(px(6.)).rounded_full().bg(color(c::ACCENT)))),
            )
            .child({
                // Installed extensions with a newer version in the gallery: a dot, like the bell's.
                let plugin_updates = !crate::gallery::updates(cx).is_empty();
                div()
                    .relative()
                    .child(
                        title_button("settings", Icon::Settings, if self.menu == Some(Menu::App) { color(c::TEXT) } else { tint })
                            .when(self.menu != Some(Menu::App), |b| b.tooltip(tooltip(if plugin_updates { "Main Menu — extension updates in Plugins" } else { "Main Menu" }, None)))
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::App, cx))),
                    )
                    .when(plugin_updates, |d| d.child(div().absolute().top(px(6.)).right(px(6.)).size(px(6.)).rounded_full().bg(color(c::ACCENT))))
            })
            .when(own_controls(window), |d| d.child(div().w(px(8.))).child(caption_buttons(window.is_maximized(), cx)));

        div()
            .id("title-bar")
            // Keep presses on the bar away from the focusable root below: its focus-on-click
            // marks the press as handled, and then Windows never starts dragging the window.
            .occlude()
            .flex()
            .flex_none()
            .items_center()
            .h(px(theme::TITLE_BAR_HEIGHT))
            .pl(px(8.))
            .title_bar_drag()
            .child(left_cluster)
            .child(center)
            .child(right_cluster)
    }

    fn render_left(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let focused = self.file_tree.focus_handle(cx).contains_focused(window, cx)
            || self.find.focus_handle(cx).contains_focused(window, cx)
            || self.git.focus_handle(cx).contains_focused(window, cx);
        let tab = self.left_tab;
        let tabs = [(LeftTab::Files, "Files"), (LeftTab::Search, "Search"), (LeftTab::Git, "Git"), (LeftTab::History, "History")];
        // Tabs scroll sideways when plugins add more than fit; "+" stays visible.
        let mut header = div().id("left-tabs").flex().flex_1().min_w(px(0.)).items_center().gap(px(2.)).overflow_x_scroll();
        for (t, label) in tabs {
            header = header.child(header_tab(SharedString::from(format!("left-{label}")), label, t == tab, focused).on_click(cx.listener(move |this, _, window, cx| {
                this.left_tab = t;
                match t {
                    LeftTab::Search => window.focus(&this.find.focus_handle(cx)),
                    LeftTab::History => this.history.update(cx, |h, cx| h.refresh(cx)),
                    LeftTab::Git => this.git.update(cx, |g, cx| g.refresh(cx)),
                    LeftTab::Files | LeftTab::Plugin(_) => {}
                }
                cx.notify();
            })));
        }
        for tab in crate::lua_bridge::tabs(cx).into_iter().filter(|t| t.side == graphyne_lua::Side::Left) {
            let id = tab.id;
            header = header.child(header_tab(SharedString::from(format!("left-plugin-{id}")), tab.title.clone(), self.left_tab == LeftTab::Plugin(id), focused).on_click(cx.listener(move |this, _, _, cx| {
                this.left_tab = LeftTab::Plugin(id);
                crate::lua_bridge::send(graphyne_lua::ToLua::TabRefresh { tab: id }, cx);
                cx.notify();
            })));
        }
        let header = island_header().child(header).child(
            small_icon_button("left-add", Icon::Plus, if self.menu == Some(Menu::Plugins) { color(c::TEXT) } else { color(c::TEXT_DIM) })
                .tooltip(tooltip("Plugins & init.lua", None))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Plugins, cx))),
        );
        let body: AnyElement = match tab {
            LeftTab::Files => self.file_tree.clone().into_any_element(),
            LeftTab::Search => self.find.clone().into_any_element(),
            LeftTab::Git => self.git.clone().into_any_element(),
            LeftTab::History => self.history.clone().into_any_element(),
            LeftTab::Plugin(id) => self.render_plugin_tab(id, cx),
        };
        island().w(self.left_width).h_full().flex_none().child(header).child(div().flex_1().min_h(px(0.)).child(body))
    }

    fn render_right(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let tab = self.right_tab;
        let editor = self.pane().read(cx).active_editor();
        let mut header = island_header();
        for (t, label) in [(RightTab::Structure, "Structure"), (RightTab::Secrets, "Secrets Guard"), (RightTab::Database, "Database")] {
            header = header.child(header_tab(SharedString::from(format!("right-{label}")), label, t == tab, false).on_click(cx.listener(move |this, _, _, cx| {
                this.right_tab = t;
                cx.notify();
            })));
        }
        for plugin in crate::lua_bridge::tabs(cx).into_iter().filter(|t| t.side == graphyne_lua::Side::Right) {
            let id = plugin.id;
            header = header.child(header_tab(SharedString::from(format!("right-plugin-{id}")), plugin.title.clone(), tab == RightTab::Plugin(id), false).on_click(cx.listener(move |this, _, _, cx| {
                this.right_tab = RightTab::Plugin(id);
                crate::lua_bridge::send(graphyne_lua::ToLua::TabRefresh { tab: id }, cx);
                cx.notify();
            })));
        }
        let body: AnyElement = match (tab, editor) {
            (RightTab::Plugin(id), _) => self.render_plugin_tab(id, cx),
            (RightTab::Database, _) => self.db_panel.clone().into_any_element(),
            (_, None) => div().p(px(16.)).text_color(color(c::TEXT_DIM)).child("No file open").into_any_element(),
            (RightTab::Structure, Some(editor)) => {
                let outline = editor.read(cx).outline.clone();
                let cursor_row = editor.read(cx).cursor_row_col().0;
                let current = outline.iter().rposition(|i| i.byte_range.start <= editor.read(cx).buffer.char_to_byte(editor.read(cx).buffer.line_to_char(cursor_row)) && i.row <= cursor_row);
                div()
                    .id("structure")
                    .size_full()
                    .overflow_y_scroll()
                    .py(px(4.))
                    .children(outline.iter().enumerate().map(|(ix, item)| {
                        let row = item.row;
                        let editor = editor.clone();
                        div()
                            .id(ix)
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(24.))
                            .mx(px(4.))
                            .pl(px(8. + item.depth as f32 * 14.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .when(current == Some(ix), |d| d.bg(color(c::TAB_ACTIVE)))
                            .hover(|s| s.bg(color(c::HOVER)))
                            .on_click(move |_, window, cx| editor.update(cx, |e, cx| e.go_to(row, 0, window, cx)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(16.))
                                    .rounded(px(4.))
                                    .bg(color(0x2E3446))
                                    .text_color(color(0x9BB5E8))
                                    .text_size(px(10.))
                                    .child(item.kind.badge()),
                            )
                            .child(div().text_size(px(theme::UI_TEXT)).text_color(color(c::TEXT)).child(item.name.clone()))
                            .child(div().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(format!(":{}", item.row + 1)))
                    }))
                    .into_any_element()
            }
            (RightTab::Secrets, Some(editor)) => {
                let secrets = editor.read(cx).secrets.clone();
                if secrets.is_empty() {
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .pt(px(40.))
                        .text_color(color(c::TEXT_DIM))
                        .child(icon(Icon::Shield, 28., color(c::GREEN)))
                        .child("No leaked secrets detected in this file")
                        .into_any_element()
                } else {
                    div()
                        .flex()
                        .flex_col()
                        .p(px(8.))
                        .gap(px(4.))
                        .children(secrets.iter().map(|f| {
                            let (row, col) = (f.line, f.column);
                            let editor = editor.clone();
                            div()
                                .id(SharedString::from(format!("secret-{row}-{col}")))
                                .p(px(8.))
                                .rounded(px(6.))
                                .bg(color_a(c::YELLOW, 0.07))
                                .border_1()
                                .border_color(color_a(c::YELLOW, 0.25))
                                .cursor_pointer()
                                .hover(|s| s.bg(color_a(c::YELLOW, 0.12)))
                                .on_click(move |_, window, cx| editor.update(cx, |e, cx| e.go_to(row, col, window, cx)))
                                .child(div().flex().items_center().gap(px(6.)).text_color(color(c::YELLOW)).child(icon(Icon::Warning, 13., color(c::YELLOW))).child(f.kind))
                                .child(div().text_size(px(12.)).text_color(color(c::TEXT_MUTED)).child(format!("line {} · {}", row + 1, f.preview)))
                        }))
                        .into_any_element()
                }
            }
        };
        island()
            .w(self.right_width)
            .h_full()
            .flex_none()
            .font_family(theme::fonts().ui)
            .child(header)
            .child(div().flex_1().min_h(px(0.)).child(body))
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let mut crumbs: Vec<SharedString> = vec![self.project_name.clone()];
        let mut right: Vec<AnyElement> = Vec::new();
        let item = self.pane().read(cx).active_item().cloned();
        match item {
            Some(PaneItem::Editor(editor)) => {
                let e = editor.read(cx);
                if let Some(path) = &e.path {
                    if let Ok(rel) = path.strip_prefix(&self.root) {
                        for comp in rel.components() {
                            crumbs.push(comp.as_os_str().to_string_lossy().to_string().into());
                        }
                    }
                }
                for sym in e.breadcrumbs() {
                    crumbs.push(sym.into());
                }
                let (row, col) = e.cursor_row_col();
                let sel = e.selection_len();
                if let Some(err) = &e.save_error {
                    right.push(div().text_color(color(c::RED)).child(format!("Save failed: {err}")).into_any_element());
                }
                if !e.secrets.is_empty() {
                    right.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_color(color(c::YELLOW))
                            .child(icon(Icon::Shield, 12., color(c::YELLOW)))
                            .child(format!("{} secret(s)", e.secrets.len()))
                            .into_any_element(),
                    );
                }
                right.push(
                    div()
                        .child(if sel > 0 { format!("{}:{} ({sel} chars)", row + 1, col + 1) } else { format!("{}:{}", row + 1, col + 1) })
                        .into_any_element(),
                );
                if let crate::lsp_store::ServerStatus::Indexing { server, message } = self.lsp_store.read(cx).status_for(e.language) {
                    right.insert(
                        0,
                        div()
                            .max_w(px(420.))
                            .whitespace_nowrap()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_color(color(c::YELLOW))
                            .child(format!("{server}: {message}"))
                            .into_any_element(),
                    );
                }
                right.push(div().child(e.buffer.line_ending().label()).into_any_element());
                right.push(div().child("UTF-8").into_any_element());
                let lang = e.language;
                match self.missing_tools.get(&lang) {
                    Some(m) => {
                        let hint: SharedString = m.message(lang).into();
                        right.push(
                            div()
                                .id("missing-tool")
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .cursor_pointer()
                                .text_color(color(c::YELLOW))
                                .child(icon(Icon::Warning, 12., color(c::YELLOW)))
                                .child(format!("{} not found", m.program))
                                .tooltip(tooltip(hint, None))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if lang == LanguageId::Python {
                                        // Install Python is in that menu.
                                        this.toggle_menu(Menu::Python, cx);
                                        return;
                                    }
                                    this.show_notifications = true;
                                    this.unread = false;
                                    cx.notify();
                                }))
                                .into_any_element(),
                        );
                    }
                    None if lang == LanguageId::Python => {
                        let label = self.python_label.clone().or_else(|| self.toolchains.get(&lang).cloned().flatten()).unwrap_or_else(|| "Python".into());
                        let open = self.menu == Some(Menu::Python);
                        right.push(
                            div()
                                .id("python-interpreter")
                                .px(px(6.))
                                .rounded(px(4.))
                                .cursor_pointer()
                                .hover(|s| s.bg(color(c::HOVER)).text_color(color(c::TEXT)))
                                .when(open, |d| d.bg(color(c::HOVER)).text_color(color(c::TEXT)))
                                .child(label)
                                .when(!open, |d| d.tooltip(tooltip("Python interpreter for Run, Debug, code analysis and terminals", None)))
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Python, cx)))
                                .into_any_element(),
                        );
                    }
                    None => {
                        let toolchain = self.toolchains.get(&lang).cloned().flatten();
                        right.push(div().child(toolchain.unwrap_or_else(|| lang.name().into())).into_any_element());
                    }
                }
            }
            Some(PaneItem::Plugins(_)) => {
                crumbs.push("Plugins".into());
            }
            Some(PaneItem::Settings(_)) => {
                crumbs.push("Settings".into());
            }
            Some(PaneItem::DbConsole(console)) => {
                crumbs.push("Database".into());
                crumbs.push(format!("{} console", console.read(cx).title(cx)).into());
                right.push(div().child("SQL").into_any_element());
            }
            Some(PaneItem::DbTable(table)) => {
                let t = table.read(cx);
                crumbs.push("Database".into());
                crumbs.push(self.db_store.read(cx).name(&t.db_id));
                crumbs.push(t.table.clone().into());
            }
            Some(PaneItem::Preview(p)) => {
                let p = p.read(cx);
                if let Ok(rel) = p.path.strip_prefix(&self.root) {
                    for comp in rel.components() {
                        crumbs.push(comp.as_os_str().to_string_lossy().to_string().into());
                    }
                }
                right.push(div().child("Markdown Preview").into_any_element());
            }
            Some(PaneItem::Diff(d)) => {
                let d = d.read(cx);
                if let Ok(rel) = d.path.strip_prefix(&self.root) {
                    for comp in rel.components() {
                        crumbs.push(comp.as_os_str().to_string_lossy().to_string().into());
                    }
                }
                right.push(div().child(if d.is_compare() { "Comparison" } else { "Diff with HEAD" }).into_any_element());
            }
            Some(PaneItem::Hex(h)) => {
                let h = h.read(cx);
                if let Ok(rel) = h.path.strip_prefix(&self.root) {
                    for comp in rel.components() {
                        crumbs.push(comp.as_os_str().to_string_lossy().to_string().into());
                    }
                }
                right.push(div().child(format!("0x{:08X}", h.cursor())).into_any_element());
                right.push(div().child(format!("{} bytes", h.len())).into_any_element());
                right.push(div().child("Binary").into_any_element());
            }
            None => {}
        }
        if let Some(text) = &self.pip_status {
            right.insert(0, div().flex().items_center().gap(px(5.)).text_color(color(c::ACCENT)).child(icon(Icon::Refresh, 12., color(c::ACCENT))).child(text.clone()).into_any_element());
        }
        if let PyEnv::Working(text) = &self.py_env {
            right.insert(0, div().flex().items_center().gap(px(5.)).text_color(color(c::ACCENT)).child(icon(Icon::Refresh, 12., color(c::ACCENT))).child(text.clone()).into_any_element());
        }
        let n = crumbs.len();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(theme::STATUS_BAR_HEIGHT))
            .px(px(12.))
            .gap(px(16.))
            .text_size(px(theme::UI_SMALL))
            .text_color(color(c::TEXT_DIM))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .min_w(px(0.))
                    .overflow_hidden()
                    .children(crumbs.into_iter().enumerate().flat_map(|(i, s)| {
                        let mut v: Vec<AnyElement> = Vec::new();
                        if i > 0 {
                            v.push(div().text_color(color(c::TEXT_FAINT)).child("/").into_any_element());
                        }
                        v.push(div().whitespace_nowrap().when(i + 1 == n, |d| d.text_color(color(c::TEXT_MUTED))).child(s).into_any_element());
                        v
                    })),
            )
            .child(div().flex_1())
            .children(right)
    }

    // ---------------------------------------------------------------- Lua plugins

    /// Snapshot of the project and active editor for a Lua callback.
    fn lua_context(&self, cx: &App) -> graphyne_lua::EditorContext {
        let mut ctx = graphyne_lua::EditorContext { project_root: self.root.to_string_lossy().to_string(), ..Default::default() };
        if let Some(editor) = self.pane().read(cx).active_editor() {
            editor.read(cx).lua_context(&mut ctx);
        }
        ctx
    }

    fn lua_key(&mut self, action: &crate::lua_bridge::LuaKey, window: &mut Window, cx: &mut Context<Self>) {
        crate::lua_bridge::set_active(cx.entity().downgrade(), window.window_handle(), cx);
        let ctx = self.lua_context(cx);
        crate::lua_bridge::send(graphyne_lua::ToLua::Key { id: action.id, ctx }, cx);
    }

    pub fn redetect_languages(&mut self, cx: &mut Context<Self>) {
        let editors: Vec<_> = self.pane().read(cx).editors().cloned().collect();
        for e in editors {
            e.update(cx, |e, cx| e.redetect_language(cx));
        }
    }

    /// `graphyne.terminal.run`: the command runs in the named tab (or "Lua").
    pub fn run_lua_command(&mut self, command: &str, tab: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        if self.detached.is_none() {
            self.bottom = true;
        }
        self.bottom_view = BottomView::Terminal;
        let label = tab.unwrap_or("Lua").to_string();
        let line = format!("{command}\r");
        let cwd = self.root.clone();
        self.terminal.update(cx, |t, cx| t.run_in_tab(&label, cwd, &line, cx));
        self.terminal.read(cx).focus_active(window, cx);
        cx.notify();
    }

    pub fn apply_lua_edit(&mut self, edit: graphyne_lua::BufferEdit, cx: &mut Context<Self>) {
        match self.pane().read(cx).active_editor() {
            Some(editor) => editor.update(cx, |e, cx| e.lua_edit(edit, cx)),
            None => self.notify_user("Lua: no file is open to edit", true, cx),
        }
    }

    pub fn open_from_lua(&mut self, path: &str, line: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let p = PathBuf::from(path);
        let p = if p.is_absolute() { p } else { self.root.join(p) };
        self.open_file(p, line.map(|l| (l.saturating_sub(1), 0)), window, cx);
    }

    fn render_plugin_tab(&self, id: u64, cx: &mut Context<Self>) -> AnyElement {
        let Some(tab) = crate::lua_bridge::tabs(cx).into_iter().find(|t| t.id == id) else {
            return div().p(px(16.)).text_color(color(c::TEXT_DIM)).child("This plugin tab is gone (init.lua was reloaded)").into_any_element();
        };
        div()
            .id(SharedString::from(format!("plugin-tab-{id}")))
            .size_full()
            .overflow_y_scroll()
            .py(px(4.))
            .when(tab.items.is_empty(), |d| d.child(div().p(px(12.)).text_color(color(c::TEXT_DIM)).child("Empty")))
            .children(tab.items.into_iter().enumerate().map(|(ix, item)| {
                let clickable = item.clickable;
                div()
                    .id(ix)
                    .flex()
                    .flex_col()
                    .justify_center()
                    .min_h(px(24.))
                    .py(px(3.))
                    .mx(px(4.))
                    .px(px(8.))
                    .rounded(px(5.))
                    .when(clickable, |d| {
                        d.cursor_pointer().hover(|s| s.bg(color(c::HOVER))).on_click(cx.listener(move |this, _, window, cx| {
                            crate::lua_bridge::set_active(cx.entity().downgrade(), window.window_handle(), cx);
                            let ctx = this.lua_context(cx);
                            crate::lua_bridge::send(graphyne_lua::ToLua::TabClick { tab: id, item: ix, ctx }, cx);
                        }))
                    })
                    .child(div().text_color(color(c::TEXT)).child(item.text))
                    .when_some(item.detail, |d, detail| d.child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child(detail)))
            }))
            .into_any_element()
    }

    fn toggle_menu(&mut self, menu: Menu, cx: &mut Context<Self>) {
        self.show_notifications = false;
        self.menu = if self.menu == Some(menu) { None } else { Some(menu) };
        if self.menu == Some(Menu::Run) {
            let root = self.root.clone();
            cx.spawn(async move |this, cx| {
                let presets = cx
                    .background_spawn(async move {
                        graphyne_core::presets::applicable(&root)
                            .into_iter()
                            .map(|p| (p, graphyne_lsp::servers::which(p.program).is_some()))
                            .collect::<Vec<_>>()
                    })
                    .await;
                this.update(cx, |this, cx| {
                    this.run_presets = presets;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        if self.menu == Some(Menu::Python) {
            self.interpreters = None;
            self.venv_confirm = None;
            self.auto_installer = graphyne_core::python_env::auto_installer();
            self.uv_here = graphyne_core::python_env::find_uv().is_some();
            let root = self.root.clone();
            cx.spawn(async move |this, cx| {
                let found = cx.background_spawn(async move { graphyne_core::python_env::discover(&root) }).await;
                this.update(cx, |this, cx| {
                    this.interpreters = Some(found);
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        if self.menu == Some(Menu::Projects) {
            cx.spawn(async move |this, cx| {
                let recent = cx.background_spawn(async move { graphyne_core::recent::load() }).await;
                this.update(cx, |this, cx| {
                    this.recent = recent;
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Projects menu (title-bar grid button) and main menu (gear).
    fn render_menu(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let menu = self.menu.filter(|m| *m != Menu::Python)?;
        let key = |id: &str| crate::keymap::shortcut(id, cx).map(SharedString::from);
        let item = |id: &'static str, label: SharedString, detail: Option<SharedString>, shortcut: Option<SharedString>| {
            div()
                .debug_selector(|| id.to_string())
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(color(c::HOVER)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(0.))
                        .child(div().text_color(color(c::TEXT)).child(label))
                        .when_some(detail, |d, t| d.child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(t))),
                )
                .when_some(shortcut, |d, s| d.child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child(s)))
        };
        let section = |label: &'static str| div().px(px(10.)).pt(px(8.)).pb(px(2.)).text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(label);
        let open_folder = item("menu-open", "Open Folder…".into(), None, None).on_click(cx.listener(|this, _, _, cx| {
            this.menu = None;
            crate::prompt_open_folder(cx);
            cx.notify();
        }));
        let close_project = item("menu-close-project", "Close Project".into(), Some("back to the Welcome screen".into()), None).on_click(cx.listener(|this, _, window, cx| {
            this.menu = None;
            this.close_project(window, cx);
        }));
        // Installed extensions with a newer version in the gallery.
        let plugin_updates: Option<SharedString> = match crate::gallery::updates(cx).as_slice() {
            [] => None,
            [one] => Some(format!("update for {one}").into()),
            many => Some(format!("updates for {} extensions", many.len()).into()),
        };
        let panel = div()
            .id("menu")
            .occlude()
            .absolute()
            .top(px(theme::TITLE_BAR_HEIGHT - 2.))
            .w(px(320.))
            .max_h(px(460.))
            .overflow_y_scroll()
            .p(px(6.))
            .rounded(px(10.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }));
        Some(match menu {
            Menu::File => {
                let has_editor = self.pane().read(cx).active_editor().is_some();
                let separator = || div().mx(px(6.)).my(px(4.)).h(px(1.)).bg(color(c::BORDER));
                // Disabled entries stay visible (dimmed), so the menu doesn't change shape.
                let action = |id: &'static str, label: &'static str, shortcut: Option<SharedString>, enabled: bool, act: Box<dyn gpui::Action>| {
                    let row = item(id, label.into(), None, shortcut);
                    if enabled {
                        row.on_click(cx.listener(move |this, _, window, cx| {
                            this.menu = None;
                            window.dispatch_action(act.boxed_clone(), cx);
                            cx.notify();
                        }))
                    } else {
                        row.opacity(0.45).cursor_default()
                    }
                };
                panel
                    .left(px(8.))
                    .w(px(300.))
                    .max_h(px(560.))
                    .child(action("file-new", "New File…", key("new_file"), true, Box::new(NewFile)))
                    .child(action("file-new-folder", "New Folder…", None, true, Box::new(NewFolder)))
                    .child(action("file-open", "Open File…", key("open_file"), true, Box::new(OpenFile)))
                    .child(open_folder)
                    .child(separator())
                    .child(action("file-save", "Save", key("save"), has_editor, Box::new(SaveFile)))
                    .child(action("file-save-as", "Save As…", key("save_as"), has_editor, Box::new(SaveAs)))
                    .child(action("file-save-all", "Save All", key("save_all"), true, Box::new(SaveAll)))
                    .child(separator())
                    .child(action("file-close-tab", "Close Tab", key("close_tab"), true, Box::new(CloseActiveTab)))
                    .child(action("file-close-all", "Close All Tabs", None, true, Box::new(CloseAllTabs)))
                    .child(close_project)
                    .child(separator())
                    .child(action("file-history", "Local History…", None, true, if has_editor { Box::new(LocalHistory) as Box<dyn gpui::Action> } else { Box::new(LocalHistoryProject) }))
                    .child(separator())
                    .child(action("file-updates", "Check for Updates…", None, true, Box::new(crate::actions::CheckForUpdates)))
                    .child(action("file-report", "Report a Problem…", None, true, Box::new(crate::actions::ReportProblem)))
                    .child(action("file-settings", "Settings…", key("settings"), true, Box::new(OpenSettings)))
                    .child(action("file-exit", if cfg!(target_os = "macos") { "Quit Graphyne" } else { "Exit" }, key("exit"), true, Box::new(Quit)))
            }
            Menu::Projects => {
                let current = self.root.clone();
                let recent: Vec<PathBuf> = self.recent.iter().filter(|p| **p != current).take(10).cloned().collect();
                panel
                    .left(px(110.))
                    .child(open_folder)
                    .child(close_project)
                    .child(section("RECENT PROJECTS"))
                    .when(recent.is_empty(), |d| d.child(div().px(px(10.)).py(px(6.)).text_color(color(c::TEXT_DIM)).child("No other recent projects")))
                    .children(recent.into_iter().enumerate().map(|(ix, path)| {
                        let name: SharedString = graphyne_core::project::project_name(&path).into();
                        let detail: SharedString = path.display().to_string().into();
                        item("menu-recent", name, Some(detail), None).id(("menu-recent", ix)).on_click(cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            crate::open_workspace(path.clone(), |_| {}, cx);
                            cx.notify();
                        }))
                    }))
            }
            Menu::Run => {
                let presets = self.run_presets.clone();
                let choice = self.run_choice.clone();
                let configs = self.run_configs.configurations.clone();
                let check = |on: bool| div().flex_none().w(px(16.)).when(on, |d| d.child(icon(Icon::Check, 13., color(c::ACCENT))));
                panel
                    .right(px(214.))
                    .w(px(380.))
                    .max_h(px(560.))
                    .child(section("RUN CONFIGURATIONS"))
                    .child(
                        div()
                            .id("menu-run-choice-file")
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color(c::HOVER)))
                            .child(check(choice.is_none()))
                            .child(div().flex_1().flex().flex_col().child(div().text_color(color(c::TEXT)).child("Current File")).child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child("the file in the editor")))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_choice = None;
                                this.menu = None;
                                cx.notify();
                            })),
                    )
                    .children(configs.into_iter().enumerate().map(|(ix, cfg)| {
                        let selected = choice.as_ref() == Some(&cfg.name);
                        let detail = if cfg.file.is_empty() { cfg.command.clone() } else { cfg.file.clone() };
                        let detail = if cfg.args.is_empty() { detail } else { format!("{detail} {}", cfg.args) };
                        let (pick, edit) = (cfg.name.clone(), cfg.name.clone());
                        div()
                            .id(("menu-run-choice", ix))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .px(px(10.))
                            .py(px(6.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color(c::HOVER)))
                            .child(check(selected))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w(px(0.))
                                    .flex()
                                    .flex_col()
                                    .child(div().text_color(color(c::TEXT)).child(cfg.name.clone()))
                                    .child(div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(detail)),
                            )
                            .child(
                                small_icon_button(("menu-run-edit", ix), Icon::Pencil, color(c::TEXT_MUTED)).tooltip(tooltip("Edit", None)).on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.open_run_form(Some(edit.clone()), window, cx);
                                })),
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.run_choice = Some(pick.clone());
                                this.menu = None;
                                cx.notify();
                            }))
                    }))
                    .child(item("menu-run-new", "New Configuration…".into(), Some("a file or a command, with arguments and variables".into()), None).on_click(cx.listener(|this, _, window, cx| this.open_run_form(None, window, cx))))
                    .child(div().mx(px(6.)).my(px(4.)).h(px(1.)).bg(color(c::BORDER)))
                    .child(item("menu-run-file", "Run Current File".into(), Some("once, whatever is picked above".into()), None).on_click(cx.listener(|this, _, window, cx| {
                        this.menu = None;
                        this.run_current_file(window, cx);
                    })))
                    .child(section("AUDIT & REVERSE ENGINEERING"))
                    .when(presets.is_empty(), |d| d.child(div().px(px(10.)).py(px(6.)).text_color(color(c::TEXT_DIM)).child("Checking installed tools…")))
                    .children(presets.into_iter().enumerate().map(|(ix, (preset, installed))| {
                        let detail: SharedString = if installed {
                            if preset.needs_target { format!("{}<target>", preset.command).into() } else { preset.command.into() }
                        } else {
                            format!("not installed — {}", preset.install_hint).into()
                        };
                        let row = item("menu-preset", preset.label.into(), Some(detail), None).id(("menu-preset", ix));
                        if installed {
                            row.on_click(cx.listener(move |this, _, window, cx| {
                                this.menu = None;
                                this.run_preset(preset, window, cx);
                            }))
                        } else {
                            row.opacity(0.5).cursor_default()
                        }
                    }))
            }
            Menu::Plugins => {
                let tabs = crate::lua_bridge::tabs(cx);
                panel
                    .top(px(theme::TITLE_BAR_HEIGHT + theme::ISLAND_HEADER_HEIGHT))
                    .left(px(theme::GAP + 8.))
                    .child(item("menu-plugins-page", "Plugins…".into(), Some("installed extensions, permissions, theme".into()), None).on_click(cx.listener(|this, _, window, cx| {
                        this.menu = None;
                        this.pane().update(cx, |p, cx| p.open_plugins_page(window, cx));
                        cx.notify();
                    })))
                    .child(item("menu-init", "Open init.lua".into(), Some("~/.config/graphyne/init.lua — reloads on save".into()), None).on_click(cx.listener(|this, _, window, cx| {
                        this.menu = None;
                        match crate::lua_bridge::ensure_init_file(cx) {
                            Some(file) => this.open_file(file, None, window, cx),
                            None => this.notify_user("Could not create ~/.config/graphyne/init.lua", true, cx),
                        }
                        cx.notify();
                    })))
                    .child(item("menu-plugins-dir", "Open plugins folder".into(), None, None).on_click(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        let dir = crate::lua_bridge::plugins_dir(cx);
                        cx.reveal_path(&dir);
                        cx.notify();
                    })))
                    .child(item("menu-lua-reload", "Reload plugins".into(), None, None).on_click(cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        crate::lua_bridge::send(graphyne_lua::ToLua::Reload, cx);
                        cx.notify();
                    })))
                    .child(section("PLUGIN TABS"))
                    .when(tabs.is_empty(), |d| d.child(div().px(px(10.)).py(px(6.)).text_color(color(c::TEXT_DIM)).child("None yet — graphyne.ui.register_tab in init.lua")))
                    .children(tabs.into_iter().enumerate().map(|(ix, t)| {
                        let side = if t.side == graphyne_lua::Side::Left { "left panel" } else { "right panel" };
                        let id = t.id;
                        let left = t.side == graphyne_lua::Side::Left;
                        item("menu-plugin-tab", t.title.clone(), Some(side.into()), None).id(("menu-plugin-tab", ix)).on_click(cx.listener(move |this, _, _, cx| {
                            this.menu = None;
                            if left {
                                this.left = true;
                                this.left_tab = LeftTab::Plugin(id);
                            } else {
                                this.right = true;
                                this.right_tab = RightTab::Plugin(id);
                            }
                            crate::lua_bridge::send(graphyne_lua::ToLua::TabRefresh { tab: id }, cx);
                            cx.notify();
                        }))
                    }))
            }
            Menu::Python => unreachable!("drawn by render_python_menu"),
            Menu::App => panel
                .right(px(130.))
                .child(item("menu-settings", "Settings…".into(), None, key("settings")).on_click(cx.listener(|this, _, window, cx| {
                    this.menu = None;
                    this.pane().update(cx, |p, cx| p.open_settings_page(window, cx));
                    cx.notify();
                })))
                .child(open_folder)
                .child(close_project)
                .child(item("menu-plugins", "Plugins".into(), plugin_updates, None).on_click(cx.listener(|this, _, window, cx| {
                    this.menu = None;
                    this.pane().update(cx, |p, cx| p.open_plugins_page(window, cx));
                    cx.notify();
                })))
                .child(item("menu-actions", "All Actions…".into(), None, Some(crate::components::fixed_shortcut("mod-shift-o").into())).on_click(cx.listener(|this, _, window, cx| {
                    this.menu = None;
                    this.toggle_search(window, cx);
                    cx.notify();
                })))
                .child(item("menu-about", "About Graphyne".into(), None, None).on_click(cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    let msg = format!("Graphyne {} — Rust + GPUI. Extensions: Plugins page (main menu).", env!("CARGO_PKG_VERSION"));
                    this.notify_user(msg, false, cx);
                    this.show_notifications = true;
                    this.unread = false;
                    cx.notify();
                }))),
        })
    }

    fn render_notifications(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        if !self.show_notifications {
            return None;
        }
        let items = self.notifications.clone();
        Some(
            div()
                .id("notifications")
                .occlude()
                .absolute()
                .top(px(theme::TITLE_BAR_HEIGHT))
                .right(px(60.))
                .w(px(360.))
                .max_h(px(420.))
                .overflow_y_scroll()
                .p(px(6.))
                .rounded(px(10.))
                .bg(color(c::POPUP))
                .border_1()
                .border_color(color(c::POPUP_BORDER))
                .shadow_lg()
                .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                    this.show_notifications = false;
                    cx.notify();
                }))
                .when(items.is_empty(), |d| d.child(div().p(px(12.)).text_color(color(c::TEXT_DIM)).child("No notifications")))
                .children(items.into_iter().map(|n| {
                    div()
                        .flex()
                        .gap(px(8.))
                        .p(px(8.))
                        .rounded(px(6.))
                        .hover(|s| s.bg(color(c::HOVER)))
                        .child(icon(if n.error { Icon::Warning } else { Icon::Bell }, 14., if n.error { color(c::YELLOW) } else { color(c::TEXT_MUTED) }))
                        .child(div().flex_1().min_w(px(0.)).text_color(color(c::TEXT)).child(n.text))
                })),
        )
    }
}

/// A title-bar button. It blocks the drag area under it, so pressing it is a click, not the
/// start of moving the window.
fn title_button(id: impl Into<gpui::ElementId>, ic: Icon, tint: gpui::Hsla) -> gpui::Stateful<gpui::Div> {
    icon_button(id, ic, tint).occlude()
}

/// Windows / Linux caption buttons (client-side decorations).
pub fn caption_buttons<V: 'static>(maximized: bool, _cx: &mut Context<V>) -> impl IntoElement + use<V> {
    let button = |id: &'static str, ic: Icon, area: WindowControlArea, close: bool| {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .w(px(46.))
            .h(px(theme::TITLE_BAR_HEIGHT))
            .window_control_area(area)
            // Block the parent Drag area's hitbox so the OS hit-test reports this button.
            .occlude()
            .when(close, |d| d.hover(|s| s.bg(color(c::CLOSE_HOVER))))
            .when(!close, |d| d.hover(|s| s.bg(color(c::HOVER))))
            .child(icon(ic, 16., color(c::TEXT_MUTED)))
            .when(!cfg!(windows), |d| {
                d.on_click(move |_, window, cx| match area {
                    WindowControlArea::Min => window.minimize_window(),
                    WindowControlArea::Max => window.zoom_window(),
                    WindowControlArea::Close => {
                        let _ = cx;
                        window.remove_window()
                    }
                    WindowControlArea::Drag => {}
                })
            })
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .child(button("win-min", Icon::WinMin, WindowControlArea::Min, false))
        .child(button("win-max", if maximized { Icon::WinRestore } else { Icon::WinMax }, WindowControlArea::Max, false))
        .child(button("win-close", Icon::WinClose, WindowControlArea::Close, true))
}

/// Minimal title bar used by secondary windows (detached terminal).
pub fn caption_bar<V: 'static>(title: SharedString, window: &Window, cx: &mut Context<V>) -> impl IntoElement + use<V> {
    div()
        .id("caption-bar")
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::TITLE_BAR_HEIGHT))
        .pl(px(if cfg!(target_os = "macos") { 80. } else { 14. }))
        .occlude()
        .title_bar_drag()
        .child(icon(Icon::Terminal, 14., color(c::TEXT_MUTED)))
        .child(div().ml(px(8.)).text_size(px(theme::UI_TEXT)).text_color(color(c::TEXT_MUTED)).child(title))
        .child(div().flex_1())
        .when(own_controls(window), |d| d.child(caption_buttons(window.is_maximized(), cx)))
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let debug_view = self.bottom_view == BottomView::Debug && self.debugger.read(cx).session.is_some();
        let tests_view = self.bottom_view == BottomView::Tests && self.test_runner.read(cx).run.is_some();
        let problems_view = self.bottom_view == BottomView::Problems;
        let http_view = self.bottom_view == BottomView::Http;
        let show_bottom = self.bottom && (self.detached.is_none() || debug_view || tests_view || problems_view || http_view);
        let title_bar = self.render_title_bar(window, cx);
        let left = self.left.then(|| self.render_left(window, cx));
        let right = self.right.then(|| self.render_right(cx));
        let status = self.render_status_bar(cx);
        let notifications = self.render_notifications(cx);
        let requirements_ask = self.render_requirements_ask(cx);
        let pip_offer = self.render_pip_offer(cx);
        let python_offer = self.render_python_offer(cx);
        let lsp_offer = self.render_lsp_offer(cx);
        let update_card = crate::updater::render_card(cx);
        let menu = self.render_menu(cx);

        let center = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .child(if self.is_split(cx) {
                div()
                    .id("editor-split")
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(div().h_full().min_w(px(0.)).w(gpui::relative(self.split_ratio)).child(self.panes[0].clone()))
                    .child(self.splitter(Splitter::Center, cx))
                    .child(div().h_full().flex_1().min_w(px(0.)).child(self.panes[1].clone()))
            } else {
                div().id("editor-single").flex_1().min_h(px(0.)).child(self.panes[0].clone())
            })
            .when(show_bottom, |d| {
                let body: AnyElement = if debug_view {
                    self.debug_panel.clone().into_any_element()
                } else if tests_view {
                    self.test_runner.clone().into_any_element()
                } else if problems_view {
                    self.problems.clone().into_any_element()
                } else if http_view {
                    self.http.clone().into_any_element()
                } else {
                    self.terminal.clone().into_any_element()
                };
                d.child(self.splitter(Splitter::Bottom, cx)).child(div().flex_none().h(self.bottom_height).child(body))
            });

        let islands = div()
            .flex()
            .flex_1()
            .min_h(px(0.))
            .px(theme::gap())
            .when_some(left, |d, l| d.child(l).child(self.splitter(Splitter::Left, cx)))
            .child(center)
            .when_some(right, |d, r| d.child(self.splitter(Splitter::Right, cx)).child(r));

        let search_overlay = self.search.as_ref().map(|(view, _)| {
            div()
                .id("search-scrim")
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .pt(px(90.))
                .bg(gpui::hsla(0., 0., 0., 0.38))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                    this.search = None;
                    this.pane().read(cx).focus_active(window, cx);
                    cx.notify();
                }))
                .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(view.clone()))
        });

        let root = div()
            .id("workspace")
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(color(c::CANVAS))
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .text_color(color(c::TEXT))
            .on_action(cx.listener(Self::toggle_left))
            .on_action(cx.listener(Self::toggle_right))
            .on_action(cx.listener(Self::toggle_bottom))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.pane().update(cx, |p, cx| p.open_settings_page(window, cx))))
            .on_action(cx.listener(Self::focus_terminal))
            .on_action(cx.listener(Self::focus_editor))
            .on_action(cx.listener(Self::new_terminal))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::prev_tab))
            .on_action(cx.listener(Self::save_all))
            .on_action(cx.listener(Self::new_file))
            .on_action(cx.listener(Self::new_folder))
            .on_action(cx.listener(Self::open_file_action))
            .on_action(cx.listener(Self::save_file))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::close_all_tabs))
            .on_action(cx.listener(Self::find_in_files))
            .on_action(cx.listener(Self::replace_in_files_action))
            .on_action(cx.listener(Self::recent_files_action))
            .on_action(cx.listener(Self::navigate_back))
            .on_action(cx.listener(Self::navigate_forward))
            .on_action(cx.listener(Self::git_pull))
            .on_action(cx.listener(Self::split_move))
            .on_action(cx.listener(Self::local_history))
            .on_action(cx.listener(Self::local_history_project))
            .on_action(cx.listener(Self::git_push))
            .on_action(cx.listener(Self::git_fetch))
            .on_action(cx.listener(Self::git_branches))
            .on_action(cx.listener(Self::quit))
            .on_action(cx.listener(Self::search_action))
            .on_action(cx.listener(Self::run_action))
            .on_action(cx.listener(Self::detach_action))
            .on_action(cx.listener(Self::debug_active))
            .on_action(cx.listener(Self::run_tests_at_caret))
            .on_action(cx.listener(Self::run_http_action))
            .on_action(cx.listener(Self::debug_tests_at_caret))
            .on_action(cx.listener(Self::open_markdown_preview))
            .on_action(cx.listener(Self::show_problems_action))
            .on_action(cx.listener(Self::show_todo_action))
            .on_action(cx.listener(Self::git_file_history))
            .on_action(cx.listener(Self::git_lines_history))
            .on_action(cx.listener(Self::debug_resume))
            .on_action(cx.listener(Self::debug_step_over))
            .on_action(cx.listener(Self::debug_step_into))
            .on_action(cx.listener(Self::debug_step_out))
            .on_action(cx.listener(Self::debug_stop))
            .on_action(cx.listener(Self::lua_key))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .capture_key_down(cx.listener(|this, _, _, _| this.last_shift = None))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.dragging = None))
            .child(title_bar)
            .child(islands)
            .child(status)
            .children(search_overlay)
            .when_some(self.run_form.as_ref().map(|(f, _)| f.clone()), |d, form| {
                d.child(div().id("run-form-scrim").absolute().inset_0().occlude().flex().items_center().justify_center().bg(gpui::hsla(0., 0., 0., 0.45)).child(form))
            })
            .when_some(self.git_log_view.as_ref().map(|(v, _)| v.clone()), |d, view| {
                d.child(
                    div()
                        .id("git-log-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .p(px(28.))
                        .bg(gpui::hsla(0., 0., 0., 0.45))
                        .child(div().size_full().rounded(px(10.)).overflow_hidden().bg(color(c::ISLAND)).border_1().border_color(color(c::POPUP_BORDER)).shadow_lg().child(view)),
                )
            })
            .when_some(self.rebase_view.as_ref().map(|(v, _)| v.clone()), |d, view| {
                d.child(
                    div()
                        .id("rebase-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .p(px(28.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(gpui::hsla(0., 0., 0., 0.45))
                        .child(crate::rebase_view::sized(view)),
                )
            })
            .when_some(self.compare_view.as_ref().map(|(v, _)| v.clone()), |d, view| {
                d.child(
                    div()
                        .id("compare-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .p(px(28.))
                        .bg(gpui::hsla(0., 0., 0., 0.45))
                        .child(div().size_full().rounded(px(10.)).overflow_hidden().bg(color(c::ISLAND)).border_1().border_color(color(c::POPUP_BORDER)).shadow_lg().child(view)),
                )
            })
            .when_some(self.history_view.as_ref().map(|(v, _)| v.clone()), |d, view| {
                d.child(
                    div()
                        .id("history-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .p(px(28.))
                        .bg(gpui::hsla(0., 0., 0., 0.45))
                        .child(
                            div()
                                .size_full()
                                .rounded(px(10.))
                                .overflow_hidden()
                                .bg(color(c::ISLAND))
                                .border_1()
                                .border_color(color(c::POPUP_BORDER))
                                .shadow_lg()
                                .child(view),
                        ),
                )
            })
            .when_some(self.merge_view.as_ref().map(|(v, _)| v.clone()), |d, view| {
                d.child(
                    div()
                        .id("merge-scrim")
                        .absolute()
                        .inset_0()
                        .occlude()
                        .p(px(28.))
                        .bg(gpui::hsla(0., 0., 0., 0.45))
                        .child(
                            div()
                                .size_full()
                                .rounded(px(10.))
                                .overflow_hidden()
                                .bg(color(c::ISLAND))
                                .border_1()
                                .border_color(color(c::POPUP_BORDER))
                                .shadow_lg()
                                .child(view),
                        ),
                )
            })
            .when_some(self.branches.as_ref().map(|(p, _)| p.clone()), |d, popup| {
                d.child(div().absolute().top(px(theme::TITLE_BAR_HEIGHT - 2.)).left_0().right_0().flex().justify_center().child(popup))
            })
            .children(requirements_ask)
            .children(pip_offer)
            .children(python_offer)
            .children(lsp_offer)
            .children(update_card)
            .children(notifications)
            .children(menu)
            .children(self.render_python_menu(cx))
            .children(self.db_form.clone());
        crate::window_frame::frame(root, window)
    }
}

/// A package installed into or removed from the project's virtualenv: a `*.dist-info`
/// folder in its site-packages (pip writes one per package).
fn is_package_change(root: &std::path::Path, path: &std::path::Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else { return false };
    let comps: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let in_venv = comps.first().is_some_and(|c| graphyne_core::python_env::VENV_DIRS.contains(&c.as_str()));
    in_venv && comps.iter().position(|c| c == "site-packages").and_then(|i| comps.get(i + 1)).is_some_and(|c| c.ends_with(".dist-info"))
}

/// Status text of a Python environment step.
fn step_text(step: graphyne_core::python_env::Step) -> &'static str {
    match step {
        graphyne_core::python_env::Step::RemovingVenv => "Python: moving the old .venv to the Recycle Bin…",
        graphyne_core::python_env::Step::CreatingVenv => "Python: creating .venv…",
        graphyne_core::python_env::Step::InstallingDebugpy => "Python: installing debugpy…",
        graphyne_core::python_env::Step::DownloadingUv => "Python: downloading uv (about 15 MB, once)…",
        graphyne_core::python_env::Step::InstallingPackages => "Python: installing the project's packages…",
        graphyne_core::python_env::Step::InstallingPython => "Python: installing Python with uv…",
    }
}

/// Group title of a language's External Libraries: its toolchain version; for Python, the
/// interpreter the project uses ("Python 3.12.4 (.venv)"). Blocking.
fn library_label(lang: LanguageId, root: &std::path::Path) -> Option<String> {
    if lang == LanguageId::Python {
        if let Some(i) = graphyne_core::python_env::interpreter(root).and_then(|p| graphyne_core::python_env::inspect(&p)) {
            return Some(i.label());
        }
    }
    graphyne_core::toolchain::probe(lang)
}

/// `Some(true)` = git metadata changed (HEAD / index / refs), `Some(false)` = project file,
/// `None` = noise we ignore (build output, object store, our own atomic-save temp files).
fn classify_fs_change(root: &std::path::Path, path: &std::path::Path) -> Option<bool> {
    let rel = path.strip_prefix(root).ok()?;
    let mut comps = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string());
    let first = comps.next()?;
    if first == ".git" {
        return match comps.next().as_deref() {
            Some("HEAD") | Some("index") | Some("refs") | Some("packed-refs") => Some(true),
            _ => None,
        };
    }
    const NOISE: &[&str] = &["target", "node_modules", ".venv", "venv", "__pycache__", ".idea", ".gradle", "dist", "build"];
    if rel.components().any(|c| NOISE.contains(&c.as_os_str().to_string_lossy().as_ref())) {
        return None;
    }
    let name = path.file_name()?.to_string_lossy();
    if name.ends_with(".graphyne-tmp") {
        return None;
    }
    Some(false)
}
