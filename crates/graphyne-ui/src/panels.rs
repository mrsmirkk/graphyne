//! Left-island tool tabs: Search (find in files), Git (changes + commit with Secrets Guard,
//! pull / push, rollback), History (commit log).

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, MouseButton, MouseDownEvent, PathBuilder, Pixels, Point, SharedString, StyledText, Subscription, Task, WeakEntity, Window, anchored, canvas,
    deferred, div, point, px, uniform_list,
};
use graphyne_core::search::Found;
use graphyne_core::secrets::SecretFinding;
use graphyne_git::merge::{MergeInfo, MergeKind};
use graphyne_git::{ChangeKind, CommitInfo, EdgePart, FileChange, GraphRow, RepoInfo};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

pub enum PanelEvent {
    OpenFileAt(PathBuf, usize, usize),
    /// Show the side-by-side diff of a changed file.
    OpenDiff(PathBuf),
    /// Open the merge window of a conflicted file.
    OpenMerge(PathBuf),
    /// Replace in Files: these matches, file by file.
    ReplaceInFiles(std::sync::Arc<Vec<FileReplace>>),
    GitChanged(HashMap<String, ChangeKind>, Option<String>),
    /// A message for the notifications (an error opens them).
    Notify(String, bool),
    /// The branch name in the Git tab was clicked.
    ShowBranches,
    /// Show two fixed texts side by side (a stashed file: before and in the stash).
    OpenCompare { path: PathBuf, labels: (SharedString, SharedString), left: String, right: String },
    /// History: cherry-pick this commit (id, summary) onto the current branch.
    CherryPick(String, String),
    /// History: show what this commit changed.
    ShowCommit(String),
    /// Run a Git command (from the History tab: tags).
    RunOp(GitOp),
    /// History: rewrite the commits from this one up to HEAD (interactive rebase).
    Rebase(String),
    /// A [`GitOp`] finished (the branch list may have changed).
    GitOpDone,
    /// Something in the Git tab needs an answer: show it.
    ShowGitTab,
}

/// A Git command run in the background, one at a time.
#[derive(Clone, Debug)]
pub enum GitOp {
    Fetch,
    Pull,
    Push,
    /// Push over commits this branch rewrote (`--force-with-lease` on the commit it had).
    ForcePush,
    Switch { name: String, remote: bool },
    NewBranch(String),
    DeleteBranch { name: String, force: bool },
    Rollback(Vec<(String, ChangeKind)>),
    /// Commit the merge / go on with the rebase once every conflict is resolved.
    ContinueMerge { kind: MergeKind, message: Option<String>, files: Vec<String>, push: bool },
    AbortMerge(MergeKind),
    /// Put every local change away (with this message).
    Stash(String),
    ApplyStash { index: usize, pop: bool },
    DropStash(usize),
    CherryPick { id: String, summary: String },
    /// A tag on commit `id`: annotated when `message` isn't empty.
    CreateTag { name: String, id: String, message: String },
    DeleteTag(String),
    PushTag(String),
    /// Rewrite the commits after `base` (`None`: all of them) as the steps say.
    Rebase { base: Option<String>, steps: Vec<graphyne_git::cli::RebaseStep> },
}

impl GitOp {
    fn progress(&self) -> String {
        match self {
            GitOp::Fetch => "Fetching…".into(),
            GitOp::Pull => "Pulling…".into(),
            GitOp::Push => "Pushing…".into(),
            GitOp::ForcePush => "Force-pushing…".into(),
            GitOp::Switch { name, .. } => format!("Switching to {name}…"),
            GitOp::NewBranch(name) => format!("Creating {}…", name.trim()),
            GitOp::DeleteBranch { name, .. } => format!("Deleting {name}…"),
            GitOp::Rollback(_) => "Rolling back…".into(),
            GitOp::ContinueMerge { kind: MergeKind::Merge, .. } => "Committing the merge…".into(),
            GitOp::ContinueMerge { kind, .. } => format!("Continuing the {}…", kind.noun().to_lowercase()),
            GitOp::AbortMerge(kind) => format!("Aborting the {}…", kind.noun().to_lowercase()),
            GitOp::Stash(_) => "Stashing…".into(),
            GitOp::ApplyStash { pop: false, .. } => "Applying the stash…".into(),
            GitOp::ApplyStash { pop: true, .. } => "Popping the stash…".into(),
            GitOp::DropStash(_) => "Dropping the stash…".into(),
            GitOp::CherryPick { id, summary } => {
                let short: String = summary.chars().take(40).collect();
                format!("Cherry-picking {} {short}…", &id[..7.min(id.len())])
            }
            GitOp::CreateTag { name, .. } => format!("Creating tag {}…", name.trim()),
            GitOp::DeleteTag(name) => format!("Deleting tag {name}…"),
            GitOp::PushTag(name) => format!("Pushing tag {name}…"),
            GitOp::Rebase { .. } => "Rewriting history…".into(),
        }
    }

    /// Git rewrites files: the editors' unsaved text has to reach disk first.
    fn touches_files(&self) -> bool {
        matches!(
            self,
            GitOp::Pull | GitOp::Switch { .. } | GitOp::Rollback(_) | GitOp::ContinueMerge { .. } | GitOp::AbortMerge(_) | GitOp::Stash(_) | GitOp::ApplyStash { .. } | GitOp::CherryPick { .. } | GitOp::Rebase { .. }
        )
    }

    fn needs_remote(&self) -> bool {
        matches!(self, GitOp::Fetch | GitOp::Pull | GitOp::Push | GitOp::ForcePush | GitOp::PushTag(_))
    }
}

fn plural(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

// ------------------------------------------------------------------------------------ Find

/// Find / Replace in Files: the matches of one file to replace (from the Search tab).
pub struct FileReplace {
    pub path: PathBuf,
    pub edits: Vec<Found>,
}

/// A row of the results: a file's header or one of its matches.
#[derive(Clone, Copy)]
enum FindRow {
    File { first: usize, count: usize },
    Hit(usize),
}

pub struct FindPanel {
    root: PathBuf,
    input: Entity<TextInput>,
    replace_input: Entity<TextInput>,
    /// The replace field shows (Ctrl+Shift+R).
    pub replace_mode: bool,
    case: bool,
    word: bool,
    regex: bool,
    hits: std::sync::Arc<Vec<Found>>,
    /// Matches left out of Replace All.
    excluded: HashSet<usize>,
    error: Option<String>,
    searching: bool,
    replacing: bool,
    task: Option<Task<()>>,
    /// Set when a newer query replaces the running search, which then stops.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for FindPanel {}

impl Focusable for FindPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

/// Matches found at most (Replace All replaces only these).
const FIND_LIMIT: usize = 2000;

impl FindPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Find in files…", cx));
        let replace_input = cx.new(|cx| TextInput::new("Replace with…", cx));
        let subs = vec![
            cx.subscribe(&input, |this, _, ev, cx| match ev {
                TextInputEvent::Changed(_) => this.search(cx),
                TextInputEvent::Submit => {
                    if let Some(h) = this.hits.first() {
                        cx.emit(PanelEvent::OpenFileAt(this.root.join(&h.rel_path), h.line, h.column));
                    }
                }
                _ => {}
            }),
            // The preview follows the replacement as it is typed.
            cx.subscribe(&replace_input, |this, _, ev, cx| {
                if let TextInputEvent::Changed(_) = ev {
                    this.search(cx);
                }
            }),
        ];
        Self {
            root,
            input,
            replace_input,
            replace_mode: false,
            case: false,
            word: false,
            regex: false,
            hits: Default::default(),
            excluded: HashSet::new(),
            error: None,
            searching: false,
            replacing: false,
            task: None,
            cancel: Default::default(),
            _subs: subs,
        }
    }

    /// Ctrl+Shift+F / Ctrl+Shift+R: show the tab (with the replace field for `replace`),
    /// `query` (the editor's selection) in the field.
    pub fn open(&mut self, query: Option<String>, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if replace {
            self.replace_mode = true;
        }
        if let Some(q) = query.filter(|q| !q.is_empty() && !q.contains('\n')) {
            self.input.update(cx, |i, cx| {
                i.set_text(q, cx);
                i.select_all_text(cx);
            });
            self.search(cx);
        }
        let field = if replace && !self.input.read(cx).text().is_empty() { &self.replace_input } else { &self.input };
        window.focus(&field.focus_handle(cx));
        cx.notify();
    }

    fn query(&self, cx: &App) -> graphyne_core::search::Query {
        graphyne_core::search::Query {
            text: self.input.read(cx).text().to_string(),
            case: Some(self.case),
            whole_word: self.word,
            regex: self.regex,
            replace: self.replace_mode.then(|| self.replace_input.read(cx).text().to_string()),
        }
    }

    pub fn search(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        let query = self.query(cx);
        self.searching = !query.text.is_empty();
        // The search already running on another thread stops at its next file.
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let result = cx.background_spawn(async move { graphyne_core::search::search_project(&root, &query, FIND_LIMIT, &cancel) }).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(hits) => {
                        // Choices stay with the same matches when only the replacement changed.
                        let same = hits.len() == this.hits.len() && hits.iter().zip(this.hits.iter()).all(|(a, b)| a.rel_path == b.rel_path && a.range == b.range);
                        if !same {
                            this.excluded.clear();
                        }
                        this.hits = std::sync::Arc::new(hits);
                        this.error = None;
                    }
                    Err(e) => {
                        this.hits = Default::default();
                        this.error = Some(e);
                    }
                }
                this.searching = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn toggle(&mut self, which: u8, cx: &mut Context<Self>) {
        match which {
            0 => self.case = !self.case,
            1 => self.word = !self.word,
            _ => self.regex = !self.regex,
        }
        self.search(cx);
    }

    fn rows(&self) -> Vec<FindRow> {
        let mut rows = Vec::new();
        let mut i = 0;
        while i < self.hits.len() {
            let rel = &self.hits[i].rel_path;
            let count = self.hits[i..].iter().take_while(|h| &h.rel_path == rel).count();
            rows.push(FindRow::File { first: i, count });
            rows.extend((i..i + count).map(FindRow::Hit));
            i += count;
        }
        rows
    }

    fn toggle_file(&mut self, first: usize, count: usize, cx: &mut Context<Self>) {
        let all_in = (first..first + count).all(|i| !self.excluded.contains(&i));
        for i in first..first + count {
            if all_in {
                self.excluded.insert(i);
            } else {
                self.excluded.remove(&i);
            }
        }
        cx.notify();
    }

    fn replace_all(&mut self, cx: &mut Context<Self>) {
        if self.replacing || self.searching || !self.replace_mode {
            return;
        }
        let mut files: Vec<FileReplace> = Vec::new();
        for (i, h) in self.hits.iter().enumerate() {
            if self.excluded.contains(&i) || h.replacement.is_none() {
                continue;
            }
            match files.last_mut() {
                Some(f) if f.path == self.root.join(&h.rel_path) => f.edits.push(h.clone()),
                _ => files.push(FileReplace { path: self.root.join(&h.rel_path), edits: vec![h.clone()] }),
            }
        }
        if files.is_empty() {
            return;
        }
        self.replacing = true;
        cx.emit(PanelEvent::ReplaceInFiles(std::sync::Arc::new(files)));
        cx.notify();
    }

    /// The workspace made the replacements: search again (what was replaced is gone).
    pub fn replaced(&mut self, cx: &mut Context<Self>) {
        self.replacing = false;
        self.excluded.clear();
        self.search(cx);
    }
}

fn option_toggle(id: &'static str, label: &'static str, on: bool, tip: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(20.))
        .min_w(px(22.))
        .px(px(3.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(px(11.5))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .when(on, |d| d.bg(color_a(c::ACCENT, 0.25)).text_color(color(c::TEXT)))
        .when(!on, |d| d.text_color(color(c::TEXT_DIM)).hover(|s| s.bg(color(c::HOVER))))
        .child(label)
        .tooltip(tooltip(tip, None))
}

fn find_checkbox(id: impl Into<gpui::ElementId>, checked: bool, partial: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded(px(3.))
        .border_1()
        .cursor_pointer()
        .border_color(if checked || partial { color(c::ACCENT) } else { color(c::TEXT_FAINT) })
        .when(checked && !partial, |d| d.bg(color(c::ACCENT)).child(icon(Icon::Check, 10., color(0xFFFFFF))))
        .when(partial, |d| d.bg(color(c::ACCENT)).child(div().w(px(8.)).h(px(2.)).rounded(px(1.)).bg(color(0xFFFFFF))))
}

impl Render for FindPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hits = self.hits.clone();
        let root = self.root.clone();
        let rows = std::sync::Arc::new(self.rows());
        let excluded = std::sync::Arc::new(self.excluded.clone());
        let replace_mode = self.replace_mode;
        let files = rows.iter().filter(|r| matches!(r, FindRow::File { .. })).count();
        let chosen = hits.len() - excluded.len().min(hits.len());
        let summary: (String, bool) = if let Some(e) = &self.error {
            (e.clone(), true)
        } else if self.replacing {
            ("Replacing…".into(), false)
        } else if self.searching {
            ("Searching…".into(), false)
        } else if self.input.read(cx).text().is_empty() {
            ("Type to search across the project".into(), false)
        } else if hits.is_empty() {
            ("No matches".into(), false)
        } else {
            let mut s = format!("{} match{} in {} file{}", hits.len(), if hits.len() == 1 { "" } else { "es" }, files, if files == 1 { "" } else { "s" });
            if hits.len() >= FIND_LIMIT {
                s.push_str(" (the first ones)");
            }
            if replace_mode && excluded.len() > 0 {
                s.push_str(&format!(" · {chosen} to replace"));
            }
            (s, false)
        };
        let field = |child: gpui::AnyElement| {
            div()
                .flex()
                .flex_1()
                .min_w(px(0.))
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(8.))
                .rounded(px(6.))
                .bg(color(c::CANVAS))
                .border_1()
                .border_color(color(c::BORDER))
                .child(child)
        };
        let search_row = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .mx(px(8.))
            .mt(px(8.))
            .child(
                small_icon_button("find-replace-toggle", if replace_mode { Icon::ChevronDown } else { Icon::ChevronRight }, color(c::TEXT_MUTED))
                    .tooltip(tooltip(if replace_mode { "Hide Replace" } else { "Replace in Files (Ctrl+Shift+R)" }, None))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.replace_mode = !this.replace_mode;
                        if this.replace_mode {
                            window.focus(&this.replace_input.focus_handle(cx));
                        }
                        this.search(cx);
                    })),
            )
            .child(field(
                div()
                    .flex()
                    .flex_1()
                    .min_w(px(0.))
                    .items_center()
                    .gap(px(6.))
                    .child(icon(Icon::Search, 13., color(c::TEXT_DIM)))
                    .child(div().flex_1().min_w(px(0.)).child(self.input.clone()))
                    .child(option_toggle("find-case", "Aa", self.case, "Match case").on_click(cx.listener(|this, _, _, cx| this.toggle(0, cx))))
                    .child(option_toggle("find-word", "W", self.word, "Whole words").on_click(cx.listener(|this, _, _, cx| this.toggle(1, cx))))
                    .child(option_toggle("find-regex", ".*", self.regex, "Regular expression ($1 in the replacement)").on_click(cx.listener(|this, _, _, cx| this.toggle(2, cx))))
                    .into_any_element(),
            ));
        let can_replace = replace_mode && chosen > 0 && !self.searching && !self.replacing && self.error.is_none();
        let replace_row = replace_mode.then(|| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .ml(px(34.))
                .mr(px(8.))
                .mt(px(6.))
                .child(field(div().flex_1().min_w(px(0.)).child(self.replace_input.clone()).into_any_element()))
                .child(
                    div()
                        .id("find-replace-all")
                        .debug_selector(|| "find-replace-all".into())
                        .flex()
                        .flex_none()
                        .items_center()
                        .h(px(30.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .text_size(px(theme::UI_SMALL))
                        .bg(color(c::ACCENT))
                        .text_color(color(0xFFFFFF))
                        .when(can_replace, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                        .when(!can_replace, |d| d.opacity(0.4))
                        .child(if chosen > 0 { format!("Replace All ({chosen})") } else { "Replace All".to_string() })
                        .tooltip(tooltip("Replace the ticked matches; open files take it as one undo step, the rest is in Local History", None))
                        .on_click(cx.listener(|this, _, _, cx| this.replace_all(cx))),
                )
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(search_row)
            .children(replace_row)
            .child(div().px(px(12.)).py(px(6.)).text_size(px(theme::UI_SMALL)).text_color(color(if summary.1 { c::RED } else { c::TEXT_DIM })).child(summary.0))
            .child(
                uniform_list("find-hits", rows.len(), cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|ix| match rows[ix] {
                            FindRow::File { first, count } => {
                                let h = &hits[first];
                                let file = h.rel_path.rsplit('/').next().unwrap_or(&h.rel_path).to_string();
                                let dir = h.rel_path.strip_suffix(&file).unwrap_or("").trim_end_matches('/').to_string();
                                let out = (first..first + count).filter(|i| excluded.contains(i)).count();
                                div()
                                    .id(("find-file", ix))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .h(px(26.))
                                    .w_full()
                                    .px(px(6.))
                                    .mt(px(4.))
                                    .text_size(px(theme::UI_SMALL))
                                    .when(replace_mode, |d| {
                                        d.child(find_checkbox(("find-file-check", ix), out == 0, out > 0 && out < count).on_click(cx.listener(move |this, _, _, cx| this.toggle_file(first, count, cx))))
                                    })
                                    .child(crate::file_icons::file_icon(std::path::Path::new(&file)))
                                    .child(div().flex_none().text_color(color(c::TEXT)).child(file))
                                    .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_FAINT)).child(dir))
                                    .child(div().flex_none().px(px(5.)).rounded(px(8.)).bg(color(c::HOVER)).text_color(color(c::TEXT_MUTED)).child(count.to_string()))
                                    .into_any_element()
                            }
                            FindRow::Hit(i) => {
                                let h = &hits[i];
                                let path = root.join(&h.rel_path);
                                let (line, col) = (h.line, h.column);
                                let included = !excluded.contains(&i);
                                // The line with the match marked; in replace mode the match is
                                // struck out and the replacement follows it.
                                let m = h.preview_match.clone();
                                let (text, highlights) = match (&h.replacement, replace_mode && included) {
                                    (Some(rep), true) => {
                                        let text = format!("{}{}{}{}", &h.preview[..m.start], &h.preview[m.clone()], rep, &h.preview[m.end..]);
                                        let rep_range = m.end..m.end + rep.len();
                                        (
                                            text,
                                            vec![
                                                (m.clone(), gpui::HighlightStyle {
                                                    background_color: Some(color_a(c::RED, 0.22)),
                                                    strikethrough: Some(gpui::StrikethroughStyle { thickness: px(1.), color: Some(color(c::RED)) }),
                                                    ..Default::default()
                                                }),
                                                (rep_range, gpui::HighlightStyle { background_color: Some(color_a(c::GIT_ADDED, 0.28)), ..Default::default() }),
                                            ],
                                        )
                                    }
                                    _ => (h.preview.clone(), vec![(m, gpui::HighlightStyle { background_color: Some(color_a(c::YELLOW, 0.28)), ..Default::default() })]),
                                };
                                let highlights: Vec<_> = highlights.into_iter().filter(|(r, _)| !r.is_empty()).collect();
                                div()
                                    .id(("find-hit", ix))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .h(px(24.))
                                    .w_full()
                                    .pl(px(if replace_mode { 26. } else { 12. }))
                                    .pr(px(6.))
                                    .rounded(px(5.))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color(c::HOVER)))
                                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::OpenFileAt(path.clone(), line, col))))
                                    .when(replace_mode, |d| {
                                        d.child(find_checkbox(("find-hit-check", ix), included, false).on_click(cx.listener(move |this, _, _, cx| {
                                            cx.stop_propagation();
                                            if !this.excluded.remove(&i) {
                                                this.excluded.insert(i);
                                            }
                                            cx.notify();
                                        })))
                                    })
                                    .child(div().flex_none().w(px(30.)).text_right().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child((line + 1).to_string()))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w(px(0.))
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .font_family(theme::fonts().code)
                                            .text_size(px(12.))
                                            .text_color(color(if included || !replace_mode { c::TEXT } else { c::TEXT_DIM }))
                                            .child(StyledText::new(text).with_highlights(highlights)),
                                    )
                                    .into_any_element()
                            }
                        })
                        .collect()
                }))
                .px(px(4.))
                .flex_1(),
            )
    }
}

// ------------------------------------------------------------------------------------- Git

pub struct GitPanel {
    root: PathBuf,
    repo_root: Option<PathBuf>,
    pub branch: Option<String>,
    /// Upstream, commits to push / pull, the default remote.
    pub info: Option<RepoInfo>,
    /// The Git command running now ("Pushing…").
    pub op: Option<SharedString>,
    /// A branch `git branch -d` refused (its commits are nowhere else): delete anyway?
    pub confirm_delete: Option<String>,
    /// Files to roll back once the user confirms.
    confirm_rollback: Option<Vec<(String, ChangeKind)>>,
    /// The upstream ("origin/main") a push was refused by, over commits this branch rewrote:
    /// force push?
    confirm_force: Option<String>,
    /// Right-click menu of a changed file: its index and where.
    row_menu: Option<(usize, Point<Pixels>)>,
    /// A merge / rebase / cherry-pick / revert that stopped on conflicts.
    pub merge: Option<MergeInfo>,
    /// Every file that had conflicts in it: staged again when the merge is committed.
    merge_files: HashSet<String>,
    /// "Abort the merge?" is asked.
    confirm_abort: bool,
    changes: Vec<FileChange>,
    unchecked: HashSet<String>,
    message: Entity<TextInput>,
    status: Option<(SharedString, bool)>,
    blocked: Vec<(String, SecretFinding)>,
    busy: bool,
    /// Open editors, flushed to disk before every commit.
    pub panes: Vec<WeakEntity<crate::editor_pane::EditorPane>>,
    /// Files rolled back are kept as Local History versions first.
    pub history: Option<std::sync::Arc<graphyne_core::local_history::LocalHistory>>,
    /// Blocks deselected in diff views: those files are committed partially.
    pub hunk_excluded: crate::diff_view::HunkSelection,
    _sub: Subscription,
    /// Amend the last commit instead of making a new one.
    amend: bool,
    /// The last commit is on the remote already: amending it rewrites what others have.
    amend_pushed: bool,
    stashes: Vec<graphyne_git::cli::Stash>,
    stashes_open: bool,
    /// The stash whose files show, and its files.
    stash_files: Option<(usize, Vec<(String, ChangeKind)>)>,
    /// "Stash Changes…": the message field shows.
    stash_form: Option<Entity<TextInput>>,
    _stash_sub: Option<Subscription>,
    /// "Drop the stash?" is asked for this one.
    confirm_drop: Option<usize>,
}

impl EventEmitter<PanelEvent> for GitPanel {}

impl Focusable for GitPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.message.focus_handle(cx)
    }
}

impl GitPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let message = cx.new(|cx| TextInput::new("Commit message", cx));
        let sub = cx.subscribe(&message, |this, _, ev, cx| {
            if let TextInputEvent::Submit = ev {
                this.commit(false, false, cx);
            }
        });
        let mut panel = Self {
            root,
            repo_root: None,
            branch: None,
            info: None,
            op: None,
            confirm_delete: None,
            confirm_rollback: None,
            confirm_force: None,
            row_menu: None,
            merge: None,
            merge_files: HashSet::new(),
            confirm_abort: false,
            changes: Vec::new(),
            unchecked: HashSet::new(),
            message,
            status: None,
            blocked: Vec::new(),
            busy: false,
            panes: Vec::new(),
            history: None,
            hunk_excluded: Default::default(),
            _sub: sub,
            amend: false,
            amend_pushed: false,
            stashes: Vec::new(),
            stashes_open: true,
            stash_files: None,
            stash_form: None,
            _stash_sub: None,
            confirm_drop: None,
        };
        panel.refresh(cx);
        panel
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    let info = graphyne_git::discover(&root)?;
                    let changes = graphyne_git::status(&info.root).unwrap_or_default();
                    let merge = graphyne_git::merge::merge_info(&info.root);
                    let stashes = graphyne_git::cli::stash_list(&info.root).unwrap_or_default();
                    Some((info, changes, merge, stashes))
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Some((info, changes, merge, stashes)) => {
                        if stashes != this.stashes {
                            this.stash_files = None;
                            this.confirm_drop = None;
                        }
                        this.stashes = stashes;
                        let map = changes.iter().map(|c| (c.rel_path.clone(), c.kind)).collect();
                        if merge.is_some() {
                            this.merge_files.extend(changes.iter().filter(|c| c.kind == ChangeKind::Conflicted).map(|c| c.rel_path.clone()));
                        } else {
                            this.merge_files.clear();
                            this.confirm_abort = false;
                        }
                        this.merge = merge;
                        this.repo_root = Some(info.root.clone());
                        this.branch = Some(info.branch.clone());
                        this.info = Some(info.clone());
                        this.changes = changes;
                        cx.emit(PanelEvent::GitChanged(map, Some(info.branch)));
                    }
                    None => {
                        this.repo_root = None;
                        this.branch = None;
                        this.info = None;
                        this.merge = None;
                        this.changes.clear();
                        cx.emit(PanelEvent::GitChanged(HashMap::new(), None));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Run a Git command in the background; the result goes to the status line and, for
    /// errors and remote commands, to the notifications.
    pub fn run_op(&mut self, op: GitOp, cx: &mut Context<Self>) {
        let Some(info) = self.info.clone() else {
            cx.emit(PanelEvent::Notify("This folder is not a Git repository".into(), true));
            return;
        };
        if self.op.is_some() {
            cx.emit(PanelEvent::Notify("Wait for the running Git command to finish".into(), false));
            return;
        }
        if op.needs_remote() && info.remote.is_none() {
            cx.emit(PanelEvent::Notify("This repository has no remote to pull from or push to (git remote add origin <url>)".into(), true));
            return;
        }
        let saves = if op.touches_files() { self.save_editors(cx) } else { Vec::new() };
        self.op = Some(op.progress().into());
        self.confirm_delete = None;
        self.confirm_rollback = None;
        self.confirm_force = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            for save in saves {
                save.await;
            }
            let job = op.clone();
            let history = this.update(cx, |this, _| this.history.clone()).ok().flatten();
            let result = cx
                .background_spawn(async move {
                    use graphyne_git::cli;
                    let root = info.root.clone();
                    // What a rollback throws away stays in Local History.
                    if let (GitOp::Rollback(files), Some(h)) = (&job, &history) {
                        for (rel, _) in files {
                            if let Err(e) = h.record_file(&root.join(rel), "Before rollback") {
                                log::warn!("local history: {e:#}");
                            }
                        }
                    }
                    match job {
                        GitOp::Fetch => cli::fetch(&root),
                        GitOp::Pull => cli::pull(&root),
                        GitOp::Push => cli::push(&root, info.upstream.is_some(), info.remote.as_deref().unwrap_or("origin")),
                        GitOp::ForcePush => cli::force_push(&root),
                        GitOp::Switch { name, remote } => cli::switch(&root, &name, remote)
                            .map(|_| format!("Switched to {}", if remote { name.split_once('/').map(|(_, b)| b).unwrap_or(&name) } else { &name })),
                        GitOp::NewBranch(name) => cli::create_branch(&root, &name).map(|_| format!("Created branch {}", name.trim())),
                        GitOp::DeleteBranch { name, force } => cli::delete_branch(&root, &name, force).map(|_| format!("Deleted branch {name}")),
                        GitOp::Rollback(files) => cli::rollback(&root, &files).map(|_| format!("Rolled back {}", plural(files.len(), "file"))),
                        GitOp::ContinueMerge { kind, message, files, .. } => cli::continue_merge(&root, kind, message.as_deref(), &files),
                        GitOp::AbortMerge(kind) => cli::abort_merge(&root, kind),
                        GitOp::Stash(message) => cli::stash_push(&root, &message),
                        GitOp::ApplyStash { index, pop } => cli::stash_apply(&root, index, pop),
                        GitOp::DropStash(index) => cli::stash_drop(&root, index),
                        GitOp::CherryPick { id, .. } => cli::cherry_pick(&root, &id),
                        GitOp::CreateTag { name, id, message } => cli::create_tag(&root, &name, &id, &message),
                        GitOp::DeleteTag(name) => cli::delete_tag(&root, &name),
                        GitOp::PushTag(name) => cli::push_tag(&root, info.remote.as_deref().unwrap_or("origin"), &name),
                        GitOp::Rebase { base, steps } => cli::interactive_rebase(&root, base.as_deref(), &steps),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.op = None;
                match result {
                    Ok(msg) => {
                        if op.needs_remote() || matches!(op, GitOp::ContinueMerge { .. } | GitOp::AbortMerge(_) | GitOp::CherryPick { .. } | GitOp::CreateTag { .. } | GitOp::DeleteTag(_) | GitOp::Rebase { .. }) {
                            cx.emit(PanelEvent::Notify(msg.clone(), false));
                        }
                        if matches!(op, GitOp::Stash(_)) {
                            this.stash_form = None;
                            this._stash_sub = None;
                            this.stashes_open = true;
                        }
                        this.status = Some((msg.into(), false));
                        if let GitOp::ContinueMerge { push, .. } = op {
                            this.message.update(cx, |m, cx| m.set_text("", cx));
                            this.confirm_abort = false;
                            if push {
                                this.op = None;
                                this.refresh(cx);
                                this.run_op(GitOp::Push, cx);
                                return;
                            }
                        }
                    }
                    Err(e) => match op {
                        GitOp::DeleteBranch { name, force: false } if graphyne_git::cli::is_not_merged(&e) => this.confirm_delete = Some(name),
                        GitOp::Push if e.downcast_ref::<graphyne_git::cli::RewrittenHistory>().is_some() => {
                            let msg = format!("{e:#}");
                            this.confirm_force = e.downcast_ref::<graphyne_git::cli::RewrittenHistory>().map(|r| r.upstream.clone());
                            this.status = Some((msg.clone().into(), true));
                            cx.emit(PanelEvent::Notify(msg, true));
                            cx.emit(PanelEvent::ShowGitTab);
                        }
                        _ => {
                            let msg = format!("{e:#}");
                            this.status = Some((msg.clone().into(), true));
                            cx.emit(PanelEvent::Notify(msg, true));
                        }
                    },
                }
                this.refresh(cx);
                cx.emit(PanelEvent::GitOpDone);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Unsaved editors of both halves of a split go to disk (git reads the files).
    fn save_editors(&self, cx: &mut Context<Self>) -> Vec<Task<()>> {
        self.panes.iter().filter_map(|p| p.update(cx, |p, cx| p.save_all(cx)).ok()).flatten().collect()
    }

    /// A line for the status under the Commit button (from the merge window).
    pub fn set_status(&mut self, text: impl Into<SharedString>, error: bool, cx: &mut Context<Self>) {
        self.status = Some((text.into(), error));
        cx.notify();
    }

    /// The Amend box: the last commit's message comes into the field (when it is one line and
    /// the field is empty), and whether that commit is pushed already.
    fn toggle_amend(&mut self, cx: &mut Context<Self>) {
        self.amend = !self.amend;
        self.amend_pushed = false;
        cx.notify();
        let (true, Some(root)) = (self.amend, self.repo_root.clone()) else { return };
        let empty = self.message.read(cx).text().trim().is_empty();
        cx.spawn(async move |this, cx| {
            let (message, pushed) = cx.background_spawn(async move { (graphyne_git::head_message(&root), graphyne_git::head_pushed(&root)) }).await;
            this.update(cx, |this, cx| {
                if !this.amend {
                    return;
                }
                this.amend_pushed = pushed;
                match message {
                    Some(m) if empty && !m.contains('\n') => this.message.update(cx, |i, cx| i.set_text(&m, cx)),
                    Some(_) if empty => this.status = Some(("An empty message keeps the last commit's message".into(), false)),
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// "Stash Changes…": ask for an optional message.
    fn open_stash_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.changes.is_empty() {
            self.status = Some(("No local changes to stash".into(), true));
            cx.notify();
            return;
        }
        let input = cx.new(|cx| TextInput::new("Message (optional)", cx));
        self._stash_sub = Some(cx.subscribe_in(&input, window, |this, input, ev: &TextInputEvent, _, cx| match ev {
            TextInputEvent::Submit => {
                let message = input.read(cx).text().to_string();
                this.run_op(GitOp::Stash(message), cx);
            }
            TextInputEvent::Cancel => {
                this.stash_form = None;
                this._stash_sub = None;
                cx.notify();
            }
            _ => {}
        }));
        window.focus(&input.focus_handle(cx));
        self.stash_form = Some(input);
        cx.notify();
    }

    /// Show / hide a stash's files.
    fn toggle_stash_files(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.stash_files.as_ref().is_some_and(|(i, _)| *i == index) {
            self.stash_files = None;
            cx.notify();
            return;
        }
        let Some(root) = self.repo_root.clone() else { return };
        cx.spawn(async move |this, cx| {
            let files = cx.background_spawn(async move { graphyne_git::cli::stash_files(&root, index) }).await;
            this.update(cx, |this, cx| {
                match files {
                    Ok(files) => this.stash_files = Some((index, files)),
                    Err(e) => this.status = Some((format!("{e:#}").into(), true)),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// A stashed file side by side: before the stash, in the stash.
    fn open_stash_diff(&mut self, index: usize, rel: String, cx: &mut Context<Self>) {
        let Some(root) = self.repo_root.clone() else { return };
        let name = self.stashes.iter().find(|s| s.index == index).map(|s| s.message.clone()).unwrap_or_default();
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let rel2 = rel.clone();
            let (left, right) = cx.background_spawn(async move { graphyne_git::cli::stash_file_texts(&r, index, &rel2) }).await;
            let labels: (SharedString, SharedString) = ("Before the stash".into(), format!("Stash: {name}").into());
            this.update(cx, |_, cx| cx.emit(PanelEvent::OpenCompare { path: root.join(&rel), labels, left, right })).ok();
        })
        .detach();
    }

    fn render_stash_form(&self, input: Entity<TextInput>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color(0x5294F7))))
                .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        let field = input.clone();
        div()
            .mx(px(8.))
            .mb(px(6.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(6.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .text_size(px(theme::UI_SMALL))
            .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("Stash {}", plural(self.changes.len(), "change"))))
            // One line each: wrapped text here narrows the lists' rows (a gpui layout quirk).
            .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).child("Every change goes away, new files too;"))
            .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).child("bring it back from Stashes below."))
            .child(div().flex().items_center().h(px(28.)).px(px(8.)).rounded(px(5.)).bg(color(c::CANVAS)).border_1().border_color(color(c::BORDER)).child(input))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("stash-yes", "Stash", true).on_click(cx.listener(move |this, _, _, cx| {
                        let message = field.read(cx).text().to_string();
                        this.run_op(GitOp::Stash(message), cx);
                    })))
                    .child(button("stash-no", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                        this.stash_form = None;
                        this._stash_sub = None;
                        cx.notify();
                    }))),
            )
    }

    /// Stashes: each with Apply / Pop / Drop on hover; a click shows its files.
    fn render_stashes(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let open = self.stashes_open;
        let header = div()
            .id("stashes-header")
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(26.))
            .px(px(10.))
            .cursor_pointer()
            .text_size(px(theme::UI_SMALL))
            .text_color(color(c::TEXT_MUTED))
            .hover(|s| s.bg(color(c::HOVER)))
            .on_click(cx.listener(|this, _, _, cx| {
                this.stashes_open = !this.stashes_open;
                cx.notify();
            }))
            .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, 11., color(c::TEXT_DIM)))
            .child("Stashes")
            .child(div().text_color(color(c::TEXT_FAINT)).child(self.stashes.len().to_string()));
        let mut list = div().flex().flex_col().w_full().px(px(4.));
        if open {
            for s in &self.stashes {
                let index = s.index;
                let group: SharedString = format!("stash-{index}").into();
                let action = |id: (&'static str, usize), label: &'static str| {
                    div()
                        .id(id)
                        .flex_none()
                        .px(px(6.))
                        .h(px(20.))
                        .flex()
                        .items_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .text_size(px(11.5))
                        .text_color(color(c::TEXT_MUTED))
                        .hover(|s| s.bg(color(c::PRESSED)).text_color(color(c::TEXT)))
                        .child(label)
                };
                let expanded = self.stash_files.as_ref().filter(|(i, _)| *i == index).map(|(_, f)| f.clone());
                list = list.child(
                    div()
                        .id(("stash", index))
                        .group(group.clone())
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(26.))
                        .px(px(6.))
                        .rounded(px(5.))
                        .cursor_pointer()
                        .hover(|s| s.bg(color(c::HOVER)))
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_stash_files(index, cx)))
                        .child(icon(Icon::Archive, 13., color(c::TEXT_MUTED)))
                        .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT)).child(s.message.clone()))
                        .child(
                            div()
                                .flex_none()
                                .text_size(px(11.))
                                .text_color(color(c::TEXT_FAINT))
                                .group_hover(group.clone(), |s| s.invisible())
                                .child(format!("{} · {}", s.branch, relative_time(s.time))),
                        )
                        .child(
                            div()
                                .absolute()
                                .right(px(4.))
                                .flex()
                                .gap(px(2.))
                                .bg(color(c::HOVER))
                                .invisible()
                                .group_hover(group, |s| s.visible())
                                .child(action(("stash-apply", index), "Apply").tooltip(tooltip("Apply: the changes come back, the stash stays", None)).on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.run_op(GitOp::ApplyStash { index, pop: false }, cx);
                                })))
                                .child(action(("stash-pop", index), "Pop").tooltip(tooltip("Pop: the changes come back, the stash goes", None)).on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.run_op(GitOp::ApplyStash { index, pop: true }, cx);
                                })))
                                .child(action(("stash-drop", index), "Drop").on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.confirm_drop = Some(index);
                                    cx.notify();
                                }))),
                        )
                        .relative(),
                );
                if self.confirm_drop == Some(index) {
                    list = list.child(
                        div()
                            .mx(px(4.))
                            .my(px(4.))
                            .p(px(8.))
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .rounded(px(6.))
                            .bg(color_a(c::RED, 0.06))
                            .border_1()
                            .border_color(color_a(c::RED, 0.3))
                            .text_size(px(theme::UI_SMALL))
                            .child(div().text_color(color(c::TEXT)).child(format!("Drop \u{201c}{}\u{201d}? Its changes can't be brought back.", s.message)))
                            .child(
                                div()
                                    .flex()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .id("stash-drop-yes")
                                            .px(px(10.))
                                            .h(px(24.))
                                            .flex()
                                            .items_center()
                                            .rounded(px(5.))
                                            .cursor_pointer()
                                            .bg(color(c::RED))
                                            .text_color(color(0xFFFFFF))
                                            .child("Drop")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.confirm_drop = None;
                                                this.run_op(GitOp::DropStash(index), cx);
                                            })),
                                    )
                                    .child(
                                        div()
                                            .id("stash-drop-no")
                                            .px(px(10.))
                                            .h(px(24.))
                                            .flex()
                                            .items_center()
                                            .rounded(px(5.))
                                            .cursor_pointer()
                                            .border_1()
                                            .border_color(color(c::BORDER))
                                            .text_color(color(c::TEXT))
                                            .hover(|s| s.bg(color(c::HOVER)))
                                            .child("Cancel")
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.confirm_drop = None;
                                                cx.notify();
                                            })),
                                    ),
                            ),
                    );
                }
                for (fx, (rel, kind)) in expanded.into_iter().flatten().enumerate() {
                    let file = rel.rsplit('/').next().unwrap_or(&rel).to_string();
                    let dir = rel.strip_suffix(&file).unwrap_or("").trim_end_matches('/').to_string();
                    let rel2 = rel.clone();
                    list = list.child(
                        div()
                            .id(("stash-file", index * 10_000 + fx))
                            .flex()
                            .items_center()
                            .gap(px(7.))
                            .h(px(24.))
                            .pl(px(26.))
                            .pr(px(6.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color(c::HOVER)))
                            .on_click(cx.listener(move |this, _, _, cx| this.open_stash_diff(index, rel2.clone(), cx)))
                            .child(crate::file_icons::file_icon(std::path::Path::new(&file)))
                            .child(div().text_color(kind_color(kind)).whitespace_nowrap().child(file))
                            .child(div().flex_1().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_DIM)).text_size(px(theme::UI_SMALL)).child(dir))
                            .child(div().text_size(px(11.)).text_color(kind_color(kind)).child(kind.letter()))
                            .tooltip(tooltip(rel, None)),
                    );
                }
            }
        }
        div()
            .flex()
            .flex_col()
            .border_t_1()
            .border_color(color(c::BORDER))
            .child(header)
            .child(div().id("stashes").max_h(px(220.)).w_full().overflow_y_scroll().child(list))
    }

    fn ask_rollback(&mut self, files: Vec<(String, ChangeKind)>, cx: &mut Context<Self>) {
        self.row_menu = None;
        self.confirm_rollback = (!files.is_empty()).then_some(files);
        cx.notify();
    }

    fn render_row_menu(&self, ix: usize, position: Point<Pixels>, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let ch = self.changes.get(ix)?;
        let root = self.repo_root.clone()?;
        let path = root.join(&ch.rel_path);
        let this_file = vec![(ch.rel_path.clone(), ch.kind)];
        let checked: Vec<(String, ChangeKind)> = self.changes.iter().filter(|c| !self.unchecked.contains(&c.rel_path)).map(|c| (c.rel_path.clone(), c.kind)).collect();
        let item = |id: &'static str, label: String, ic: Icon| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(color(c::HOVER)))
                .child(icon(ic, 14., color(c::TEXT_MUTED)))
                .child(div().flex_1().text_color(color(c::TEXT)).child(label))
        };
        let menu = div()
            .id("git-row-menu")
            .occlude()
            .w(px(250.))
            .p(px(5.))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.row_menu = None;
                cx.notify();
            }))
            .child(item("git-row-diff", "Show Diff".into(), Icon::Eye).on_click(cx.listener(move |this, _, _, cx| {
                this.row_menu = None;
                cx.emit(PanelEvent::OpenDiff(path.clone()));
                cx.notify();
            })))
            .child(item("git-row-rollback", "Rollback…".into(), Icon::Undo).on_click(cx.listener(move |this, _, _, cx| this.ask_rollback(this_file.clone(), cx))))
            .when(checked.len() > 1, |d| {
                let n = checked.len();
                d.child(item("git-row-rollback-checked", format!("Rollback {n} Checked Files…"), Icon::Undo).on_click(cx.listener(move |this, _, _, cx| this.ask_rollback(checked.clone(), cx))))
            });
        Some(deferred(anchored().position(position).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(2))
    }

    fn render_rollback_confirm(&self, files: &[(String, ChangeKind)], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let new_files = files.iter().filter(|(_, k)| matches!(k, ChangeKind::Untracked | ChangeKind::Added)).count();
        let (title, detail) = match files {
            [(rel, kind)] => {
                let name = rel.rsplit('/').next().unwrap_or(rel);
                if matches!(kind, ChangeKind::Untracked | ChangeKind::Added) {
                    (format!("Roll back {name}?"), "It is a new file: it will go to the Recycle Bin.".to_string())
                } else {
                    (format!("Roll back {name}?"), "Your changes to it will be lost: it goes back to the last commit.".to_string())
                }
            }
            _ if new_files > 0 => (
                format!("Roll back {}?", plural(files.len(), "file")),
                format!("Your changes will be lost; {} to the Recycle Bin.", if new_files == 1 { "the new file goes".to_string() } else { format!("{new_files} new files go") }),
            ),
            _ => (format!("Roll back {}?", plural(files.len(), "file")), "Your changes to them will be lost: they go back to the last commit.".to_string()),
        };
        let files = files.to_vec();
        let button = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(danger, |d| d.bg(color(c::RED)).border_color(color(c::RED)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::RED, 0.85))))
                .when(!danger, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        div()
            .mx(px(8.))
            .mb(px(6.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .rounded(px(6.))
            .bg(color_a(c::RED, 0.06))
            .border_1()
            .border_color(color_a(c::RED, 0.3))
            .text_size(px(theme::UI_SMALL))
            .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(title))
            // Short lines that don't wrap: wrapped text here narrows the lists' rows (a gpui
            // layout quirk).
            .children(detail.split_inclusive([':', ';']).map(|l| div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).child(l.trim().to_string())))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .pt(px(2.))
                    .child(button("git-rollback-yes", "Roll back", true).on_click(cx.listener(move |this, _, _, cx| this.run_op(GitOp::Rollback(files.clone()), cx))))
                    .child(button("git-rollback-no", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_rollback = None;
                        cx.notify();
                    }))),
            )
    }

    /// "Force push?" after a push was refused over commits this branch rewrote.
    fn render_force_confirm(&self, upstream: &str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let button = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(danger, |d| d.bg(color(c::RED)).border_color(color(c::RED)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::RED, 0.85))))
                .when(!danger, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        // Short lines that don't wrap (see render_rollback_confirm).
        let lines = [
            format!("You rewrote commits that {upstream} has"),
            "(a rebase or an amend), so a plain push".to_string(),
            "is refused. Force Push puts yours there.".to_string(),
            "It stops if someone else pushed after".to_string(),
            "your last fetch: nothing of theirs is lost.".to_string(),
        ];
        div()
            .mx(px(8.))
            .mb(px(6.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(6.))
            .bg(color_a(c::RED, 0.06))
            .border_1()
            .border_color(color_a(c::RED, 0.3))
            .text_size(px(theme::UI_SMALL))
            .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("Force push to {upstream}?")))
            .children(lines.into_iter().map(|l| div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).child(l)))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(button("git-force-yes", "Force Push", true).tooltip(tooltip("git push --force-with-lease (only over the commit you last fetched)", None)).on_click(cx.listener(|this, _, _, cx| this.run_op(GitOp::ForcePush, cx))))
                    .child(button("git-force-no", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                        this.confirm_force = None;
                        cx.notify();
                    }))),
            )
    }

    /// The Commit button while a merge waits: commit it (or go on with the rebase) once the
    /// conflicts are resolved.
    fn finish_merge(&mut self, merge: MergeInfo, push: bool, cx: &mut Context<Self>) {
        let left = self.changes.iter().filter(|c| c.kind == ChangeKind::Conflicted).count();
        if left > 0 {
            self.status = Some((format!("Resolve the conflicts first: {} left", plural(left, "file")).into(), true));
            cx.notify();
            return;
        }
        let message = Some(self.message.read(cx).text().to_string()).filter(|m| !m.trim().is_empty());
        let files: Vec<String> = self.merge_files.iter().cloned().collect();
        self.run_op(GitOp::ContinueMerge { kind: merge.kind, message, files, push }, cx);
    }

    fn render_merge_banner(&self, merge: &MergeInfo, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let left = self.changes.iter().filter(|c| c.kind == ChangeKind::Conflicted).count();
        let kind = merge.kind;
        let small_button = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(24.))
                .px(px(10.))
                .rounded(px(5.))
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(danger, |d| d.bg(color(c::RED)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color_a(c::RED, 0.85))))
                .when(!danger, |d| d.border_1().border_color(color(c::BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        let accent = if left > 0 { c::RED } else { c::GIT_ADDED };
        div()
            .mx(px(8.))
            .mb(px(6.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(5.))
            .rounded(px(6.))
            .bg(color_a(accent, 0.07))
            .border_1()
            .border_color(color_a(accent, 0.35))
            .text_size(px(theme::UI_SMALL))
            .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("{} in progress", kind.noun())))
            .child(div().text_color(color(c::TEXT_MUTED)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(merge.title.clone()))
            .child(div().text_color(color(accent)).child(if left > 0 {
                format!("{} with conflicts: click one to resolve it", plural(left, "file"))
            } else if kind == MergeKind::Merge {
                "All conflicts resolved: commit the merge below".to_string()
            } else {
                format!("All conflicts resolved: continue the {} below", kind.noun().to_lowercase())
            }))
            .child(if self.confirm_abort {
                div()
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .pt(px(2.))
                    .child(div().text_color(color(c::TEXT_MUTED)).child(format!("Abort the {}? Every file goes back to how it was before it.", kind.noun().to_lowercase())))
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(small_button("merge-abort-yes", "Abort", true).on_click(cx.listener(move |this, _, _, cx| this.run_op(GitOp::AbortMerge(kind), cx))))
                            .child(small_button("merge-abort-no", "Keep going", false).on_click(cx.listener(|this, _, _, cx| {
                                this.confirm_abort = false;
                                cx.notify();
                            }))),
                    )
            } else {
                div().flex().pt(px(2.)).child(small_button("merge-abort", "Abort…", false).on_click(cx.listener(|this, _, _, cx| {
                    this.confirm_abort = true;
                    cx.notify();
                })))
            })
    }

    fn commit(&mut self, force: bool, push: bool, cx: &mut Context<Self>) {
        if let Some(merge) = self.merge.clone() {
            return self.finish_merge(merge, push, cx);
        }
        let Some(repo_root) = self.repo_root.clone() else { return };
        if self.busy {
            return;
        }
        let message = self.message.read(cx).text().to_string();
        let amend = self.amend;
        let unchecked = self.unchecked.clone();
        let hunk_excluded = self.hunk_excluded.clone();
        // Auto-save contract: unsaved buffers reach disk before git looks at the tree.
        let saves = self.save_editors(cx);
        self.busy = true;
        self.status = Some(("Running Secrets Guard…".into(), false));
        cx.notify();
        cx.spawn(async move |this, cx| {
            for save in saves {
                save.await;
            }
            // Re-read status: saving may have changed which files differ from HEAD.
            let status_root = repo_root.clone();
            let changes = cx.background_spawn(async move { graphyne_git::status(&status_root).unwrap_or_default() }).await;
            let paths: Vec<String> = changes.into_iter().map(|c| c.rel_path).filter(|p| !unchecked.contains(p)).collect();
            // Files with blocks left out in the diff view: stage only the selected blocks.
            let excluded: HashMap<String, HashSet<u64>> = {
                let map = hunk_excluded.lock().unwrap_or_else(|e| e.into_inner());
                paths.iter().filter_map(|rel| map.get(&repo_root.join(rel)).filter(|s| !s.is_empty()).map(|s| (rel.clone(), s.clone()))).collect()
            };
            let split_root = repo_root.clone();
            let (paths, partial): (Vec<String>, Vec<(String, Vec<u8>)>) = cx
                .background_spawn(async move {
                    let (mut full, mut partial) = (Vec::new(), Vec::new());
                    for rel in paths {
                        let Some(set) = excluded.get(&rel) else {
                            full.push(rel);
                            continue;
                        };
                        let raw_base = graphyne_git::head_text(&split_root, &rel).unwrap_or_default();
                        let Ok(raw_current) = graphyne_core::fs_util::read_text_lossy(&split_root.join(&rel)) else {
                            full.push(rel);
                            continue;
                        };
                        let (text, applied, total) =
                            graphyne_git::apply_selected_hunks(&raw_base.replace("\r\n", "\n"), &raw_current.replace("\r\n", "\n"), set);
                        if applied == 0 {
                            continue;
                        }
                        if applied == total {
                            full.push(rel);
                            continue;
                        }
                        // Keep the repository's line endings.
                        let text = if raw_base.contains("\r\n") { text.replace('\n', "\r\n") } else { text };
                        partial.push((rel, text.into_bytes()));
                    }
                    (full, partial)
                })
                .await;
            // Amend may change only the message.
            if paths.is_empty() && partial.is_empty() && (!amend || message.trim().is_empty()) {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.status = Some((if amend { "Nothing to amend: change the message or check files" } else { "Nothing to commit" }.into(), true));
                    this.refresh(cx);
                })
                .ok();
                return;
            }
            let scan_root = repo_root.clone();
            let scan_paths = paths.clone();
            let scan_partial: Vec<(String, String)> = partial.iter().map(|(r, d)| (r.clone(), String::from_utf8_lossy(d).into_owned())).collect();
            // Pre-commit gate: scan exactly what would be committed.
            let findings = if force {
                Vec::new()
            } else {
                cx.background_spawn(async move {
                    let mut out = Vec::new();
                    for rel in &scan_paths {
                        let p = scan_root.join(rel);
                        if graphyne_core::fs_util::is_probably_binary(&p) {
                            continue;
                        }
                        if let Ok(text) = std::fs::read_to_string(&p) {
                            for f in graphyne_core::secrets::scan(&text) {
                                out.push((rel.clone(), f));
                            }
                        }
                    }
                    // Partially committed files: scan what is actually staged.
                    for (rel, text) in &scan_partial {
                        for f in graphyne_core::secrets::scan(text) {
                            out.push((rel.clone(), f));
                        }
                    }
                    out
                })
                .await
            };
            if !findings.is_empty() {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.status = Some((format!("Commit blocked: {} potential secret(s)", findings.len()).into(), true));
                    this.blocked = findings;
                    cx.notify();
                })
                .ok();
                return;
            }
            let result = cx.background_spawn(async move { graphyne_git::commit_selection(&repo_root, &paths, &partial, &message, amend) }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.blocked.clear();
                match result {
                    Ok(id) => {
                        this.status = Some((if amend { format!("Amended the last commit: {id}") } else { format!("Committed {id}") }.into(), false));
                        this.amend = false;
                        this.amend_pushed = false;
                        this.message.update(cx, |m, cx| m.set_text("", cx));
                        if push {
                            this.run_op(GitOp::Push, cx);
                        }
                    }
                    Err(e) => this.status = Some((format!("{e:#}").into(), true)),
                }
                this.refresh(cx);
            })
            .ok();
        })
        .detach();
    }
}

fn kind_color(kind: ChangeKind) -> gpui::Hsla {
    color(match kind {
        ChangeKind::Modified | ChangeKind::Renamed => c::GIT_MODIFIED,
        ChangeKind::Added => c::GIT_ADDED,
        ChangeKind::Untracked => c::GIT_UNTRACKED,
        ChangeKind::Deleted => c::GIT_DELETED,
        ChangeKind::Conflicted => c::RED,
    })
}

impl Render for GitPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.repo_root.is_none() {
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .text_color(color(c::TEXT_DIM))
                .child(icon(Icon::Branch, 28., color(c::TEXT_FAINT)))
                .child("This folder is not a Git repository")
                .into_any_element();
        }
        let root = self.repo_root.clone().unwrap_or_default();
        let checked_count = self.changes.iter().filter(|c| !self.unchecked.contains(&c.rel_path)).count();
        let mut list = div().flex().flex_col().w_full().px(px(4.));
        for (ix, ch) in self.changes.iter().enumerate() {
            let checked = !self.unchecked.contains(&ch.rel_path);
            let partial = checked && self.hunk_excluded.lock().unwrap_or_else(|e| e.into_inner()).get(&root.join(&ch.rel_path)).is_some_and(|s| !s.is_empty());
            let abs = root.join(&ch.rel_path);
            let rel = ch.rel_path.clone();
            let rel2 = ch.rel_path.clone();
            let path = root.join(&ch.rel_path);
            let file = ch.rel_path.rsplit('/').next().unwrap_or(&ch.rel_path).to_string();
            let dir = ch.rel_path.strip_suffix(&file).unwrap_or("").trim_end_matches('/').to_string();
            list = list.child(
                div()
                    .id(("change", ix))
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .h(px(26.))
                    .px(px(6.))
                    .rounded(px(5.))
                    .hover(|s| s.bg(color(c::HOVER)))
                    .cursor_pointer()
                    .on_click({
                        let conflicted = ch.kind == ChangeKind::Conflicted;
                        cx.listener(move |_, _, _, cx| cx.emit(if conflicted { PanelEvent::OpenMerge(path.clone()) } else { PanelEvent::OpenDiff(path.clone()) }))
                    })
                    .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.row_menu = Some((ix, ev.position));
                        cx.notify();
                    }))
                    .child(
                        div()
                            .id(("check", ix))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(14.))
                            .rounded(px(3.))
                            .border_1()
                            .border_color(if checked { color(c::ACCENT) } else { color(c::TEXT_FAINT) })
                            .when(checked && !partial, |d| d.bg(color(c::ACCENT)).child(icon(Icon::Check, 10., color(0xFFFFFF))))
                            // Some blocks left out in the diff view: "partly selected" dash.
                            .when(partial, |d| d.bg(color(c::ACCENT)).child(div().w(px(8.)).h(px(2.)).rounded(px(1.)).bg(color(0xFFFFFF))))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if partial {
                                    // Partly selected → whole file selected again.
                                    this.hunk_excluded.lock().unwrap_or_else(|e| e.into_inner()).remove(&abs);
                                } else if !this.unchecked.remove(&rel) {
                                    this.unchecked.insert(rel.clone());
                                }
                                cx.notify();
                            })),
                    )
                    .child(crate::file_icons::file_icon(std::path::Path::new(&file)))
                    .child(div().text_color(kind_color(ch.kind)).whitespace_nowrap().child(file))
                    .child(div().flex_1().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_DIM)).text_size(px(theme::UI_SMALL)).child(dir))
                    .child(div().text_size(px(11.)).text_color(kind_color(ch.kind)).child(ch.kind.letter()))
                    .tooltip(tooltip(rel2, None)),
            );
        }
        let blocked = self.blocked.clone();
        let info = self.info.clone();
        let has_remote = info.as_ref().is_some_and(|i| i.remote.is_some());
        let (ahead, behind) = info.as_ref().map(|i| (i.ahead, i.behind)).unwrap_or((0, 0));
        let upstream = info.as_ref().and_then(|i| i.upstream.clone());
        let remote = info.as_ref().and_then(|i| i.remote.clone()).unwrap_or_default();
        let branch_name = self.branch.clone().unwrap_or_default();
        let count_button = |id: &'static str, ic: Icon, count: usize| {
            let tint = if count > 0 { color(c::TEXT) } else { color(c::TEXT_MUTED) };
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .h(px(22.))
                .px(px(4.))
                .rounded(px(5.))
                .cursor_pointer()
                .hover(|s| s.bg(color(c::HOVER)))
                .active(|s| s.bg(color(c::PRESSED)))
                .child(icon(ic, 13., tint))
                .when(count > 0, |d| d.child(div().text_size(px(11.)).text_color(color(c::ACCENT)).child(count.to_string())))
        };
        let pull_keys = crate::keymap::shortcut("git_pull", cx).map(|k| format!(" ({k})")).unwrap_or_default();
        let pull_tip = match (&upstream, behind) {
            (Some(up), 0) => format!("Pull from {up}{pull_keys}"),
            (Some(up), n) => format!("Pull {} from {up}{pull_keys}", plural(n, "commit")),
            (None, _) => format!("Pull{pull_keys}"),
        };
        let push_tip = match (&upstream, ahead) {
            (Some(up), 0) => format!("Push to {up}"),
            (Some(up), n) => format!("Push {} to {up}", plural(n, "commit")),
            (None, _) => format!("Push {branch_name} to {remote} (the first time)"),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(2.))
                    .h(px(32.))
                    .pl(px(6.))
                    .pr(px(6.))
                    .text_size(px(theme::UI_SMALL))
                    .text_color(color(c::TEXT_MUTED))
                    .child(
                        div()
                            .id("git-branch")
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(px(5.))
                            .h(px(22.))
                            .px(px(6.))
                            .rounded(px(5.))
                            .cursor_pointer()
                            .hover(|s| s.bg(color(c::HOVER)))
                            .child(icon(Icon::Branch, 13., color(c::TEXT_MUTED)))
                            .child(branch_name.clone())
                            .child(icon(Icon::ChevronDown, 11., color(c::TEXT_FAINT)))
                            .tooltip(tooltip("Branches", None))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(PanelEvent::ShowBranches))),
                    )
                    .child(div().flex_1())
                    .child(match &self.op {
                        Some(op) => div().pr(px(4.)).text_color(color(c::TEXT)).child(op.clone()),
                        None => div().pr(px(4.)).child(plural(self.changes.len(), "change")),
                    })
                    .when(has_remote, |d| {
                        d.child(
                            count_button("git-pull", Icon::ArrowDown, behind)
                                .tooltip(move |w, cx| tooltip(SharedString::from(pull_tip.clone()), None)(w, cx))
                                .on_click(cx.listener(|this, _, _, cx| this.run_op(GitOp::Pull, cx))),
                        )
                        .child(
                            count_button("git-push", Icon::ArrowUp, ahead)
                                .tooltip(move |w, cx| tooltip(SharedString::from(push_tip.clone()), None)(w, cx))
                                .on_click(cx.listener(|this, _, _, cx| this.run_op(GitOp::Push, cx))),
                        )
                    })
                    .child(
                        small_icon_button("git-stash", Icon::Archive, color(c::TEXT_MUTED))
                            .tooltip(tooltip("Stash Changes…", None))
                            .on_click(cx.listener(|this, _, window, cx| this.open_stash_form(window, cx))),
                    )
                    .child(small_icon_button("git-refresh", Icon::Refresh, color(c::TEXT_MUTED)).tooltip(tooltip("Refresh", None)).on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))),
            )
            .when_some(self.merge.clone(), |d, m| d.child(self.render_merge_banner(&m, cx)))
            .when_some(self.stash_form.clone(), |d, input| d.child(self.render_stash_form(input, cx)))
            .when_some(self.confirm_rollback.clone(), |d, files| d.child(self.render_rollback_confirm(&files, cx)))
            .when_some(self.confirm_force.clone(), |d, upstream| d.child(self.render_force_confirm(&upstream, cx)))
            .child(div().id("changes").flex_1().min_h(px(0.)).w_full().overflow_y_scroll().child(list))
            .when(!self.stashes.is_empty(), |d| d.child(self.render_stashes(cx)))
            .when(!blocked.is_empty(), |d| {
                d.child(
                    div()
                        .mx(px(8.))
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(color_a(c::RED, 0.08))
                        .border_1()
                        .border_color(color_a(c::RED, 0.35))
                        .text_size(px(theme::UI_SMALL))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .text_color(color(c::RED))
                                .child(icon(Icon::Shield, 13., color(c::RED)))
                                .child("Secrets Guard blocked this commit"),
                        )
                        .children(blocked.iter().take(6).map(|(file, f)| {
                            let line = format!("{file}:{} — {} ({})", f.line + 1, f.kind, f.preview);
                            div().id(SharedString::from(line.clone())).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).tooltip(tooltip(line.clone(), None)).child(line)
                        }))
                        .child(
                            div()
                                .id("commit-anyway")
                                .mt(px(6.))
                                .text_color(color(c::TEXT))
                                .cursor_pointer()
                                .hover(|s| s.text_color(color(c::RED)))
                                .child("Commit anyway")
                                .on_click(cx.listener(|this, _, _, cx| this.commit(true, false, cx))),
                        ),
                )
            })
            .when_some(self.row_menu.and_then(|(ix, pos)| self.render_row_menu(ix, pos, cx)), |d, m| d.child(m))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(8.))
                    .border_t_1()
                    .border_color(color(c::BORDER))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .h(px(32.))
                            .px(px(8.))
                            .rounded(px(6.))
                            .bg(color(c::CANVAS))
                            .border_1()
                            .border_color(color(c::BORDER))
                            .child(self.message.clone()),
                    )
                    .when(self.merge.is_none(), |d| {
                        let amend = self.amend;
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(theme::UI_SMALL))
                                .child(
                                    div()
                                        .id("git-amend")
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .cursor_pointer()
                                        .text_color(color(if amend { c::TEXT } else { c::TEXT_MUTED }))
                                        .tooltip(tooltip("Replace the last commit: add the checked files to it and / or change its message", None))
                                        .on_click(cx.listener(|this, _, _, cx| this.toggle_amend(cx)))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .size(px(14.))
                                                .rounded(px(3.))
                                                .border_1()
                                                .border_color(if amend { color(c::ACCENT) } else { color(c::TEXT_FAINT) })
                                                .when(amend, |d| d.bg(color(c::ACCENT)).child(icon(Icon::Check, 10., color(0xFFFFFF)))),
                                        )
                                        .child("Amend last commit"),
                                )
                                .when(amend && self.amend_pushed, |d| {
                                    d.child(
                                        div()
                                            .id("git-amend-pushed")
                                            .flex_1()
                                            .min_w(px(0.))
                                            .whitespace_nowrap()
                                            .overflow_hidden()
                                            .text_ellipsis()
                                            .text_color(color(c::ORANGE))
                                            .tooltip(tooltip("It is on the remote already: after amending, a plain push is refused and Push offers Force Push", None))
                                            .child("already pushed"),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("commit")
                        .debug_selector(|| "commit".into())
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(px(6.))
                                    .h(px(28.))
                                    .px(px(14.))
                                    .rounded(px(6.))
                                    .bg(color(c::ACCENT))
                                    .text_color(color(0xFFFFFF))
                                    .text_size(px(theme::UI_TEXT))
                                    .cursor_pointer()
                                    .hover(|s| s.bg(color(0x5294F7)))
                                    .child(icon(Icon::Commit, 13., color(0xFFFFFF)))
                                    .child(match self.merge.as_ref().map(|m| m.kind) {
                                        Some(MergeKind::Merge) => "Commit Merge".to_string(),
                                        Some(kind) => format!("Continue {}", kind.noun()),
                                        None if self.amend => "Amend".to_string(),
                                        None => format!("Commit {checked_count}"),
                                    })
                                    .on_click(cx.listener(|this, _, _, cx| this.commit(false, false, cx))),
                            )
                            .when(has_remote, |d| {
                                d.child(
                                    div()
                                        .id("commit-push")
                                        .flex()
                                        .flex_none()
                                        .items_center()
                                        .justify_center()
                                        .size(px(28.))
                                        .rounded(px(6.))
                                        .border_1()
                                        .border_color(color(c::BORDER))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(color(c::HOVER)))
                                        .child(icon(Icon::ArrowUp, 14., color(c::TEXT)))
                                        .tooltip(tooltip("Commit and Push", None))
                                        .on_click(cx.listener(|this, _, _, cx| this.commit(false, true, cx))),
                                )
                            })
                            .children(self.status.clone().map(|(s, err)| {
                                let full = s.clone();
                                div()
                                    .id("git-status")
                                    .tooltip(move |w, cx| tooltip(full.clone(), None)(w, cx))
                                    .flex_1()
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .text_size(px(theme::UI_SMALL))
                                    .text_color(if err { color(c::RED) } else { color(c::TEXT_MUTED) })
                                    .child(s)
                            })),
                    ),
            )
            .into_any_element()
    }
}

// --------------------------------------------------------------------------------- History

pub struct HistoryPanel {
    root: PathBuf,
    commits: Rc<Vec<CommitInfo>>,
    graph: Rc<Vec<GraphRow>>,
    loaded: bool,
    /// Right-click menu of a commit: its index and where.
    menu: Option<(usize, Point<Pixels>)>,
    tag_form: Option<TagForm>,
}

/// New Tag…: a name and an optional message (an annotated tag) for a commit.
struct TagForm {
    id: String,
    short_id: String,
    position: Point<Pixels>,
    name: Entity<TextInput>,
    message: Entity<TextInput>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<PanelEvent> for HistoryPanel {}

/// Branch colours of the history graph, cycled by lane.
const LANE_COLORS: [u32; 6] = [c::BLUE, c::GREEN, c::ORANGE, 0xB07FE0, 0x4FC1C9, 0xE07AA6];
const LANE_W: f32 = 12.;
const MAX_LANES: usize = 12;
const HISTORY_ROW_H: f32 = 44.;

impl HistoryPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut p = Self { root, commits: Rc::default(), graph: Rc::default(), loaded: false, menu: None, tag_form: None };
        p.refresh(cx);
        p
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let root = self.root.clone();
        cx.spawn(async move |this, cx| {
            let (commits, graph) = cx
                .background_spawn(async move {
                    let commits = graphyne_git::discover(&root).and_then(|info| graphyne_git::log(&info.root, 2000).ok()).unwrap_or_default();
                    let graph = graphyne_git::graph(&commits);
                    (commits, graph)
                })
                .await;
            this.update(cx, |this, cx| {
                this.commits = Rc::new(commits);
                this.graph = Rc::new(graph);
                this.loaded = true;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl HistoryPanel {
    fn open_tag_form(&mut self, ix: usize, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cm) = self.commits.get(ix) else { return };
        let name = cx.new(|cx| TextInput::new("Tag name (v1.0)", cx));
        let message = cx.new(|cx| TextInput::new("Message (optional: an annotated tag)", cx));
        let on_input = |this: &mut Self, _: &Entity<TextInput>, ev: &TextInputEvent, _: &mut Window, cx: &mut Context<Self>| match ev {
            TextInputEvent::Submit => this.submit_tag(cx),
            TextInputEvent::Cancel => {
                this.tag_form = None;
                cx.notify();
            }
            _ => {}
        };
        let subs = vec![cx.subscribe_in(&name, window, on_input), cx.subscribe_in(&message, window, on_input)];
        window.focus(&name.focus_handle(cx));
        self.tag_form = Some(TagForm { id: cm.id.clone(), short_id: cm.short_id.clone(), position, name, message, _subs: subs });
        cx.notify();
    }

    fn submit_tag(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &self.tag_form else { return };
        let name = form.name.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        let op = GitOp::CreateTag { name, id: form.id.clone(), message: form.message.read(cx).text().to_string() };
        self.tag_form = None;
        cx.emit(PanelEvent::RunOp(op));
        cx.notify();
    }

    fn render_tag_form(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let form = self.tag_form.as_ref()?;
        let field = |input: Entity<TextInput>| div().flex().items_center().h(px(28.)).px(px(8.)).rounded(px(5.)).bg(color(c::CANVAS)).border_1().border_color(color(c::BORDER)).child(input);
        let button = |id: &'static str, label: &'static str, primary: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(12.))
                .rounded(px(6.))
                .border_1()
                .cursor_pointer()
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color(0x5294F7))))
                .when(!primary, |d| d.border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        let panel = div()
            .id("tag-form")
            .occlude()
            .w(px(300.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .rounded(px(8.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_SMALL))
            .child(div().flex().items_center().gap(px(6.)).child(icon(Icon::Tag, 13., color(c::YELLOW))).child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("New tag on {}", form.short_id))))
            .child(field(form.name.clone()))
            .child(field(form.message.clone()))
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .child(button("tag-create", "Create", true).on_click(cx.listener(|this, _, _, cx| this.submit_tag(cx))))
                    .child(button("tag-cancel", "Cancel", false).on_click(cx.listener(|this, _, _, cx| {
                        this.tag_form = None;
                        cx.notify();
                    }))),
            );
        Some(deferred(anchored().position(form.position).snap_to_window_with_margin(px(8.)).child(panel)).with_priority(2))
    }

    /// A commit's menu: cherry-pick it, copy its hash.
    fn render_menu(&self, ix: usize, position: Point<Pixels>, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let cm = self.commits.get(ix)?.clone();
        let item = |id: &'static str, label: String, ic: Icon| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(|s| s.bg(color(c::HOVER)))
                .child(icon(ic, 14., color(c::TEXT_MUTED)))
                .child(div().flex_1().text_color(color(c::TEXT)).child(label))
        };
        let (id, summary) = (cm.id.clone(), cm.summary.clone());
        let hash = cm.id.clone();
        let menu = div()
            .id("history-menu")
            .occlude()
            .w(px(260.))
            .p(px(5.))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child(item("history-show", "Show Changes".into(), Icon::Compare).on_click(cx.listener({
                let id = cm.id.clone();
                move |this, _, _, cx| {
                    this.menu = None;
                    cx.emit(PanelEvent::ShowCommit(id.clone()));
                    cx.notify();
                }
            })))
            .child(item("history-new-tag", "New Tag…".into(), Icon::Tag).on_click(cx.listener(move |this, _, window, cx| {
                this.menu = None;
                this.open_tag_form(ix, position, window, cx);
            })))
            .children(cm.tags.iter().enumerate().flat_map(|(t, tag)| {
                let (push, delete) = (tag.clone(), tag.clone());
                [
                    item("history-push-tag", format!("Push Tag {tag}"), Icon::ArrowUp).id(("history-push-tag", t)).on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        cx.emit(PanelEvent::RunOp(GitOp::PushTag(push.clone())));
                        cx.notify();
                    })),
                    item("history-delete-tag", format!("Delete Tag {tag}"), Icon::Trash).id(("history-delete-tag", t)).on_click(cx.listener(move |this, _, _, cx| {
                        this.menu = None;
                        cx.emit(PanelEvent::RunOp(GitOp::DeleteTag(delete.clone())));
                        cx.notify();
                    })),
                ]
            }))
            .child(item("history-rebase", "Interactive Rebase From Here…".into(), Icon::Pencil).tooltip(tooltip("Squash, reword, reorder or drop the commits from this one up to the newest", None)).on_click(cx.listener({
                let id = cm.id.clone();
                move |this, _, _, cx| {
                    this.menu = None;
                    cx.emit(PanelEvent::Rebase(id.clone()));
                    cx.notify();
                }
            })))
            .child(item("history-cherry-pick", "Cherry-Pick".into(), Icon::Commit).tooltip(tooltip("Copy this commit's changes onto the current branch as a new commit", None)).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                cx.emit(PanelEvent::CherryPick(id.clone(), summary.clone()));
                cx.notify();
            })))
            .child(item("history-copy-hash", format!("Copy Hash ({})", cm.short_id), Icon::Copy).on_click(cx.listener(move |this, _, _, cx| {
                this.menu = None;
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(hash.clone()));
                cx.notify();
            })));
        Some(deferred(anchored().position(position).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(2))
    }
}

/// Draw one row's slice of the commit graph: straight lines for lanes that stay put,
/// S-curves where a line changes lane.
fn paint_graph_row(row: &GraphRow, bounds: gpui::Bounds<gpui::Pixels>, window: &mut Window) {
    let x = |lane: usize| bounds.origin.x + px(1. + lane as f32 * LANE_W + LANE_W / 2.);
    let top = bounds.origin.y;
    let mid = top + px(HISTORY_ROW_H / 2.);
    let bottom = top + bounds.size.height;
    for e in &row.edges {
        if e.from >= MAX_LANES || e.to >= MAX_LANES {
            continue;
        }
        let (a, b, lane) = match e.part {
            EdgePart::Through => (point(x(e.from), top), point(x(e.to), bottom), e.from),
            EdgePart::In => (point(x(e.from), top), point(x(e.to), mid), e.from),
            EdgePart::Out => (point(x(e.from), mid), point(x(e.to), bottom), e.to),
        };
        let mut path = PathBuilder::stroke(px(1.5));
        path.move_to(a);
        if a.x == b.x {
            path.line_to(b);
        } else {
            let my = px((f32::from(a.y) + f32::from(b.y)) * 0.5);
            path.cubic_bezier_to(b, point(a.x, my), point(b.x, my));
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color(LANE_COLORS[lane % LANE_COLORS.len()]));
        }
    }
}

fn relative_time(secs: i64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(secs);
    let d = (now - secs).max(0);
    match d {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", d / 60),
        3600..=86_399 => format!("{} h ago", d / 3600),
        86_400..=2_591_999 => format!("{} d ago", d / 86_400),
        _ => format!("{} mo ago", d / 2_592_000),
    }
}

impl Render for HistoryPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.loaded && self.commits.is_empty() {
            return div().size_full().flex().items_center().justify_center().text_color(color(c::TEXT_DIM)).child("No commits yet").into_any_element();
        }
        let commits = self.commits.clone();
        let graph = self.graph.clone();
        let count = commits.len();
        div()
            .size_full()
            .pt(px(4.))
            .child(
                uniform_list("history", count, cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|ix| {
                            let cm = &commits[ix];
                            let row = graph.get(ix).cloned().unwrap_or_default();
                            let node_lane = row.lane.min(MAX_LANES - 1);
                            let node_color = LANE_COLORS[row.lane % LANE_COLORS.len()];
                            let merge = cm.parent_ids.len() > 1;
                            // Each row's graph is as wide as its own lanes (as in IntelliJ): one
                            // busy stretch of history doesn't push every message to the right.
                            let graph_w = px(row.width.clamp(1, MAX_LANES) as f32 * LANE_W + 2.);
                            div()
                                .id(ix)
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .h(px(HISTORY_ROW_H))
                                .w_full()
                                .px(px(8.))
                                .rounded(px(5.))
                                .hover(|s| s.bg(color(c::HOVER)))
                                .cursor_pointer()
                                .on_click(cx.listener({
                                    let id = cm.id.clone();
                                    move |_, _, _, cx| cx.emit(PanelEvent::ShowCommit(id.clone()))
                                }))
                                .on_mouse_down(MouseButton::Right, cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                                    this.menu = Some((ix, ev.position));
                                    cx.notify();
                                }))
                                .child(
                                    div()
                                        .relative()
                                        .flex_none()
                                        .w(graph_w)
                                        .h_full()
                                        .overflow_hidden()
                                        .child(canvas(|_, _, _| (), move |bounds, _, window, _| paint_graph_row(&row, bounds, window)).size_full())
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(1. + node_lane as f32 * LANE_W + LANE_W / 2. - 5.))
                                                .top(px(HISTORY_ROW_H / 2. - 5.))
                                                .size(px(10.))
                                                .rounded_full()
                                                .border_2()
                                                .border_color(color(node_color))
                                                .bg(color(if merge { node_color } else { c::ISLAND })),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .flex_1()
                                        .min_w(px(0.))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.))
                                                .children(cm.refs.iter().take(3).map(|r| {
                                                    div()
                                                        .flex_shrink()
                                                        .min_w(px(24.))
                                                        .max_w(px(140.))
                                                        .whitespace_nowrap()
                                                        .overflow_hidden()
                                                        .text_ellipsis()
                                                        .px(px(5.))
                                                        .rounded(px(4.))
                                                        .bg(color_a(c::GREEN, 0.15))
                                                        .text_color(color(c::GREEN))
                                                        .text_size(px(10.5))
                                                        .child(r.clone())
                                                }))
                                                .children(cm.tags.iter().take(2).map(|t| {
                                                    div()
                                                        .flex()
                                                        .flex_none()
                                                        .items_center()
                                                        .gap(px(3.))
                                                        .max_w(px(120.))
                                                        .px(px(5.))
                                                        .rounded(px(4.))
                                                        .bg(color_a(c::YELLOW, 0.15))
                                                        .text_color(color(c::YELLOW))
                                                        .text_size(px(10.5))
                                                        .child(icon(Icon::Tag, 10., color(c::YELLOW)))
                                                        .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().child(t.clone()))
                                                }))
                                                .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT)).child(cm.summary.clone())),
                                        )
                                        .child(
                                            div()
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .text_size(px(11.5))
                                                .text_color(color(c::TEXT_DIM))
                                                .child(format!("{} · {} · {}", cm.short_id, cm.author, relative_time(cm.time))),
                                        ),
                                )
                        })
                        .collect()
                }))
                .px(px(4.))
                .size_full(),
            )
            .when_some(self.menu.and_then(|(ix, pos)| self.render_menu(ix, pos, cx)), |d, m| d.child(m))
            .when_some(self.render_tag_form(cx), |d, f| d.child(f))
            .into_any_element()
    }
}
