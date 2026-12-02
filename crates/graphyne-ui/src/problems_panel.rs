//! Problems and TODO (bottom panel). Problems: what the language servers report anywhere in
//! the project (Rust's cargo check and Python's pyright cover every file; other servers the
//! open ones), the open files' syntax errors where no server checks them, and possible secrets.
//! TODO: the TODO / FIXME / HACK / XXX / BUG comments of the project. A click goes to the line.

use crate::assets::Icon;
use crate::components::{icon, island, island_header, small_icon_button, tooltip};
use crate::editor_pane::EditorPane;
use crate::lsp_store::LspStore;
use crate::theme::{self, c, color};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, SharedString, Task, WeakEntity, Window, div, px, uniform_list};
use graphyne_core::todo::Todo;
use graphyne_lsp::model::Severity;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Mode {
    Problems,
    Todo,
}

pub enum ProblemsEvent {
    /// Go to (path, 0-based line, column).
    OpenAt(PathBuf, usize, usize),
    ShowTerminal,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Level {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug)]
struct Problem {
    line: usize,
    col: usize,
    level: Level,
    message: String,
    source: Option<String>,
}

/// A row of the list.
#[derive(Clone)]
enum Row {
    File { path: PathBuf, rel: String, errors: usize, warnings: usize, others: usize, collapsed: bool },
    Problem(PathBuf, Problem),
    Todo(PathBuf, Todo),
}

pub struct ProblemsPanel {
    root: PathBuf,
    pub mode: Mode,
    lsp: Entity<LspStore>,
    panes: Vec<WeakEntity<EditorPane>>,
    todos: Arc<Vec<Todo>>,
    scanning: bool,
    cancel: Arc<AtomicBool>,
    _scan: Option<Task<()>>,
    /// Files folded in the list (by mode and path).
    collapsed: HashSet<(Mode, PathBuf)>,
    _sub: gpui::Subscription,
}

impl EventEmitter<ProblemsEvent> for ProblemsPanel {}

const MAX_TODOS: usize = 5000;

impl ProblemsPanel {
    pub fn new(root: PathBuf, lsp: Entity<LspStore>, panes: Vec<WeakEntity<EditorPane>>, cx: &mut Context<Self>) -> Self {
        let sub = cx.observe(&lsp, |_, _, cx| cx.notify());
        let mut p = Self {
            root,
            mode: Mode::Problems,
            lsp,
            panes,
            todos: Arc::new(Vec::new()),
            scanning: false,
            cancel: Arc::new(AtomicBool::new(false)),
            _scan: None,
            collapsed: HashSet::new(),
            _sub: sub,
        };
        // After start-up's own work.
        p.scan_todos(Duration::from_secs(2), cx);
        p
    }

    /// Look for TODOs again (a file was saved), once things are quiet for a moment.
    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        self.scan_todos(Duration::from_millis(800), cx);
    }

    fn scan_todos(&mut self, delay: Duration, cx: &mut Context<Self>) {
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let root = self.root.clone();
        self._scan = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |this, cx| {
                this.scanning = true;
                cx.notify();
            })
            .ok();
            let c = cancel.clone();
            let todos = cx.background_spawn(async move { graphyne_core::todo::scan_project(&root, MAX_TODOS, &c) }).await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            this.update(cx, |this, cx| {
                this.todos = Arc::new(todos);
                this.scanning = false;
                cx.notify();
            })
            .ok();
        }));
    }

    /// The problems by file: files with errors first, then by path.
    fn problems(&self, cx: &App) -> Vec<(PathBuf, Vec<Problem>)> {
        let mut by_file: BTreeMap<String, (PathBuf, Vec<Problem>)> = BTreeMap::new();
        let lsp = self.lsp.read(cx);
        for (path, diags) in lsp.all_diagnostics() {
            let entry = by_file.entry(graphyne_lsp::convert::path_key(&path)).or_insert_with(|| (path.clone(), Vec::new()));
            for d in diags.iter() {
                let level = match d.severity {
                    Severity::Error => Level::Error,
                    Severity::Warning => Level::Warning,
                    Severity::Info => Level::Info,
                    // Hints (an unused name, faded in the editor) aren't problems.
                    Severity::Hint => continue,
                };
                let source = match (&d.source, &d.code) {
                    (Some(s), Some(code)) => Some(format!("{s} {code}")),
                    (Some(s), None) => Some(s.clone()),
                    (None, Some(code)) => Some(code.clone()),
                    (None, None) => None,
                };
                entry.1.push(Problem { line: d.range.start.line as usize, col: d.range.start.character as usize, level, message: d.message.clone(), source });
            }
        }
        // Open files: syntax errors where no server checks the file, possible secrets.
        for pane in self.panes.iter().filter_map(|p| p.upgrade()) {
            for editor in pane.read(cx).editors() {
                let e = editor.read(cx);
                let Some(path) = e.path.clone() else { continue };
                let key = graphyne_lsp::convert::path_key(&path);
                let checked = lsp.diagnostics_for(&path).is_some();
                let entry = by_file.entry(key).or_insert_with(|| (path.clone(), Vec::new()));
                if !checked {
                    let rope = e.buffer.rope();
                    for r in e.syntax_errors.iter() {
                        let start = r.start.min(rope.len_bytes());
                        let line = rope.byte_to_line(start);
                        let col = rope.byte_to_char(start) - rope.line_to_char(line);
                        entry.1.push(Problem { line, col, level: Level::Error, message: "Syntax error".into(), source: Some("tree-sitter".into()) });
                    }
                }
                for s in e.secrets.iter() {
                    entry.1.push(Problem { line: s.line, col: s.column, level: Level::Warning, message: format!("Possible secret: {} ({})", s.kind, s.preview), source: Some("Secrets Guard".into()) });
                }
            }
        }
        let mut files: Vec<(PathBuf, Vec<Problem>)> = by_file.into_values().filter(|(_, p)| !p.is_empty()).collect();
        for (_, probs) in files.iter_mut() {
            probs.sort_by(|a, b| (a.line, a.col, a.level).cmp(&(b.line, b.col, b.level)));
            probs.dedup_by(|a, b| a.line == b.line && a.col == b.col && a.message == b.message);
        }
        files.sort_by(|(pa, a), (pb, b)| {
            let errors = |p: &Vec<Problem>| p.iter().filter(|x| x.level == Level::Error).count();
            (errors(b) > 0).cmp(&(errors(a) > 0)).then_with(|| pa.cmp(pb))
        });
        files
    }

    /// (errors and warnings, TODOs): the numbers on the panel's tabs.
    pub fn counts(&self, cx: &App) -> (usize, usize) {
        let problems = self.problems(cx).iter().map(|(_, p)| p.iter().filter(|x| x.level != Level::Info).count()).sum();
        (problems, self.todos.len())
    }

    fn rel(&self, path: &Path) -> String {
        path.strip_prefix(&self.root).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| path.display().to_string())
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        match self.mode {
            Mode::Problems => {
                for (path, probs) in self.problems(cx) {
                    let collapsed = self.collapsed.contains(&(Mode::Problems, path.clone()));
                    let count = |l: Level| probs.iter().filter(|p| p.level == l).count();
                    rows.push(Row::File { path: path.clone(), rel: self.rel(&path), errors: count(Level::Error), warnings: count(Level::Warning), others: count(Level::Info), collapsed });
                    if !collapsed {
                        rows.extend(probs.into_iter().map(|p| Row::Problem(path.clone(), p)));
                    }
                }
            }
            Mode::Todo => {
                let mut last: Option<String> = None;
                let mut collapsed = false;
                for t in self.todos.iter() {
                    let path = self.root.join(&t.rel_path);
                    if last.as_deref() != Some(t.rel_path.as_str()) {
                        let n = self.todos.iter().filter(|o| o.rel_path == t.rel_path).count();
                        collapsed = self.collapsed.contains(&(Mode::Todo, path.clone()));
                        rows.push(Row::File { path: path.clone(), rel: t.rel_path.clone(), errors: 0, warnings: 0, others: n, collapsed });
                        last = Some(t.rel_path.clone());
                    }
                    if !collapsed {
                        rows.push(Row::Todo(path, t.clone()));
                    }
                }
            }
        }
        rows
    }

    fn toggle(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let key = (self.mode, path);
        if !self.collapsed.remove(&key) {
            self.collapsed.insert(key);
        }
        cx.notify();
    }

    fn set_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        self.mode = mode;
        cx.notify();
    }
}

fn tag_color(tag: &str) -> u32 {
    match tag {
        "FIXME" | "BUG" => c::RED,
        "HACK" => c::YELLOW,
        "XXX" => c::ORANGE,
        _ => c::BLUE,
    }
}

impl Render for ProblemsPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (problem_count, todo_count) = self.counts(cx);
        let rows = Arc::new(self.rows(cx));
        let mode = self.mode;
        let files = rows.iter().filter(|r| matches!(r, Row::File { .. })).count();
        let tab = |id: &'static str, ic: Icon, label: String, active: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .h(px(26.))
                .px(px(8.))
                .rounded(px(6.))
                .border_1()
                .text_size(px(theme::UI_TEXT))
                .cursor_pointer()
                .when(active, |d| d.border_color(color(c::TAB_FOCUSED_BORDER)).bg(color(c::TAB_FOCUSED)).text_color(color(c::TEXT)))
                .when(!active, |d| d.border_color(gpui::transparent_black()).text_color(color(c::TEXT_MUTED)).hover(|s| s.bg(color(c::HOVER))))
                .child(icon(ic, 13., if active { color(c::TEXT) } else { color(c::TEXT_MUTED) }))
                .child(label)
        };
        let status = match mode {
            Mode::Problems if problem_count == 0 && files == 0 => "No problems found".to_string(),
            Mode::Problems => format!("in {files} file{}", if files == 1 { "" } else { "s" }),
            Mode::Todo if self.scanning => "Looking…".to_string(),
            Mode::Todo if todo_count >= MAX_TODOS => format!("the first {MAX_TODOS}"),
            Mode::Todo => format!("in {files} file{}", if files == 1 { "" } else { "s" }),
        };
        let header = island_header()
            .child(
                div()
                    .id("problems-terminal-tab")
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(theme::UI_TEXT))
                    .text_color(color(c::TEXT_MUTED))
                    .hover(|s| s.bg(color(c::HOVER)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(ProblemsEvent::ShowTerminal)))
                    .child(icon(Icon::Terminal, 13., color(c::TEXT_MUTED)))
                    .child("Terminal"),
            )
            .child(tab("problems-tab", Icon::Warning, format!("Problems {problem_count}"), mode == Mode::Problems).on_click(cx.listener(|this, _, _, cx| this.set_mode(Mode::Problems, cx))))
            .child(tab("todo-tab", Icon::Check, format!("TODO {todo_count}"), mode == Mode::Todo).on_click(cx.listener(|this, _, _, cx| this.set_mode(Mode::Todo, cx))))
            .child(div().ml(px(10.)).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).whitespace_nowrap().child(status))
            .child(div().flex_1())
            .when(mode == Mode::Todo, |d| {
                d.child(small_icon_button("todo-refresh", Icon::Refresh, color(c::TEXT_MUTED)).tooltip(tooltip("Look again", None)).on_click(cx.listener(|this, _, _, cx| this.scan_todos(Duration::ZERO, cx))))
            });
        let entity = cx.entity();
        let body: gpui::AnyElement = if rows.is_empty() {
            let text = match mode {
                Mode::Problems => "No problems: the language servers and the open files report none.",
                Mode::Todo if self.scanning => "Looking for TODO comments…",
                Mode::Todo => "No TODO, FIXME, HACK, XXX or BUG comments in the project.",
            };
            div().p(px(16.)).text_color(color(c::TEXT_DIM)).child(text).into_any_element()
        } else {
            uniform_list("problems-rows", rows.len(), move |range: std::ops::Range<usize>, _, _| {
                range
                    .map(|ix| {
                        let base = div().id(("problems-row", ix)).w_full().flex().items_center().gap(px(7.)).h(px(24.)).pr(px(10.)).rounded(px(5.)).cursor_pointer().hover(|s| s.bg(color(c::HOVER)));
                        match &rows[ix] {
                            Row::File { path, rel, errors, warnings, others, collapsed } => {
                                let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
                                let dir = rel.strip_suffix(&name).unwrap_or("").trim_end_matches('/').to_string();
                                let counts = if mode == Mode::Todo {
                                    others.to_string()
                                } else {
                                    [(*errors, "error"), (*warnings, "warning"), (*others, "note")]
                                        .iter()
                                        .filter(|(n, _)| *n > 0)
                                        .map(|(n, w)| format!("{n} {w}{}", if *n == 1 { "" } else { "s" }))
                                        .collect::<Vec<_>>()
                                        .join(", ")
                                };
                                let (entity, path) = (entity.clone(), path.clone());
                                base.pl(px(8.))
                                    .on_click(move |_, _, cx| entity.update(cx, |p, cx| p.toggle(path.clone(), cx)))
                                    .child(icon(if *collapsed { Icon::ChevronRight } else { Icon::ChevronDown }, 11., color(c::TEXT_DIM)))
                                    .child(crate::file_icons::file_icon(Path::new(&name)))
                                    .child(div().flex_none().whitespace_nowrap().text_size(px(12.5)).text_color(color(c::TEXT)).child(name))
                                    .child(div().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child(dir))
                                    .child(div().flex_none().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(counts))
                                    .into_any_element()
                            }
                            Row::Problem(path, p) => {
                                let (ic, tint) = match p.level {
                                    Level::Error => (Icon::Error, c::RED),
                                    Level::Warning => (Icon::Warning, c::YELLOW),
                                    Level::Info => (Icon::Bell, c::BLUE),
                                };
                                let first_line = p.message.lines().next().unwrap_or("").to_string();
                                let (entity, path, line, col) = (entity.clone(), path.clone(), p.line, p.col);
                                let full: SharedString = p.message.clone().into();
                                base.pl(px(30.))
                                    .on_click(move |_, _, cx| entity.update(cx, |_, cx| cx.emit(ProblemsEvent::OpenAt(path.clone(), line, col))))
                                    .tooltip(tooltip(full, None))
                                    .child(icon(ic, 13., color(tint)))
                                    .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(12.5)).text_color(color(c::TEXT)).child(first_line))
                                    .children(p.source.clone().map(|s| div().flex_none().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(s)))
                                    .child(div().flex_none().text_size(px(11.)).text_color(color(c::TEXT_DIM)).child(format!(":{}:{}", p.line + 1, p.col + 1)))
                                    .into_any_element()
                            }
                            Row::Todo(path, t) => {
                                let (entity, path, line, col) = (entity.clone(), path.clone(), t.line, t.column);
                                base.pl(px(30.))
                                    .on_click(move |_, _, cx| entity.update(cx, |_, cx| cx.emit(ProblemsEvent::OpenAt(path.clone(), line, col))))
                                    .child(div().flex_none().px(px(5.)).rounded(px(4.)).text_size(px(10.5)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(color(tag_color(&t.tag))).bg(gpui::Hsla { a: 0.14, ..color(tag_color(&t.tag)) }).child(t.tag.clone()))
                                    .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(12.5)).text_color(color(c::TEXT)).child(t.text.clone()))
                                    .child(div().flex_none().text_size(px(11.)).text_color(color(c::TEXT_DIM)).child(format!(":{}", t.line + 1)))
                                    .into_any_element()
                            }
                        }
                    })
                    .collect()
            })
            .flex_1()
            .p(px(4.))
            .into_any_element()
        };
        island().size_full().font_family(theme::fonts().ui).child(header).child(div().flex().flex_col().flex_1().min_h(px(0.)).child(body))
    }
}
