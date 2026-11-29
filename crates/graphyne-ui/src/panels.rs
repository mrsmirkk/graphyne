//! Left-island tool tabs: Search (find in files), Git (changes + commit with Secrets Guard,
//! pull / push, rollback), History (commit log).

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use gpui::{
    App, Context, Entity, EventEmitter, FocusHandle, Focusable, MouseButton, MouseDownEvent, PathBuilder, Pixels, Point, SharedString, Subscription, Task, WeakEntity, Window, anchored, canvas,
    deferred, div, point, px, uniform_list,
};
use graphyne_core::project::SearchHit;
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
    GitChanged(HashMap<String, ChangeKind>, Option<String>),
    /// A message for the notifications (an error opens them).
    Notify(String, bool),
    /// The branch name in the Git tab was clicked.
    ShowBranches,
    /// A [`GitOp`] finished (the branch list may have changed).
    GitOpDone,
}

/// A Git command run in the background, one at a time.
#[derive(Clone, Debug)]
pub enum GitOp {
    Fetch,
    Pull,
    Push,
    Switch { name: String, remote: bool },
    NewBranch(String),
    DeleteBranch { name: String, force: bool },
    Rollback(Vec<(String, ChangeKind)>),
    /// Commit the merge / go on with the rebase once every conflict is resolved.
    ContinueMerge { kind: MergeKind, message: Option<String>, files: Vec<String>, push: bool },
    AbortMerge(MergeKind),
}

impl GitOp {
    fn progress(&self) -> String {
        match self {
            GitOp::Fetch => "Fetching…".into(),
            GitOp::Pull => "Pulling…".into(),
            GitOp::Push => "Pushing…".into(),
            GitOp::Switch { name, .. } => format!("Switching to {name}…"),
            GitOp::NewBranch(name) => format!("Creating {}…", name.trim()),
            GitOp::DeleteBranch { name, .. } => format!("Deleting {name}…"),
            GitOp::Rollback(_) => "Rolling back…".into(),
            GitOp::ContinueMerge { kind: MergeKind::Merge, .. } => "Committing the merge…".into(),
            GitOp::ContinueMerge { kind, .. } => format!("Continuing the {}…", kind.noun().to_lowercase()),
            GitOp::AbortMerge(kind) => format!("Aborting the {}…", kind.noun().to_lowercase()),
        }
    }

    /// Git rewrites files: the editors' unsaved text has to reach disk first.
    fn touches_files(&self) -> bool {
        matches!(self, GitOp::Pull | GitOp::Switch { .. } | GitOp::Rollback(_) | GitOp::ContinueMerge { .. } | GitOp::AbortMerge(_))
    }

    fn needs_remote(&self) -> bool {
        matches!(self, GitOp::Fetch | GitOp::Pull | GitOp::Push)
    }
}

fn plural(n: usize, what: &str) -> String {
    if n == 1 { format!("1 {what}") } else { format!("{n} {what}s") }
}

fn search_field(input: &Entity<TextInput>) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(30.))
        .mx(px(8.))
        .mt(px(8.))
        .px(px(8.))
        .rounded(px(6.))
        .bg(color(c::CANVAS))
        .border_1()
        .border_color(color(c::BORDER))
        .child(icon(Icon::Search, 13., color(c::TEXT_DIM)))
        .child(input.clone())
}

// ------------------------------------------------------------------------------------ Find

pub struct FindPanel {
    root: PathBuf,
    input: Entity<TextInput>,
    hits: Vec<SearchHit>,
    searching: bool,
    task: Option<Task<()>>,
    /// Set when a newer query replaces the running search, which then stops.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
    _sub: Subscription,
}

impl EventEmitter<PanelEvent> for FindPanel {}

impl Focusable for FindPanel {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl FindPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Find in files…", cx));
        let sub = cx.subscribe(&input, |this, _, ev, cx| match ev {
            TextInputEvent::Changed(q) => this.search(q.clone(), cx),
            TextInputEvent::Submit => {
                if let Some(h) = this.hits.first() {
                    cx.emit(PanelEvent::OpenFileAt(this.root.join(&h.rel_path), h.line, h.column));
                }
            }
            _ => {}
        });
        Self { root, input, hits: Vec::new(), searching: false, task: None, cancel: Default::default(), _sub: sub }
    }

    fn search(&mut self, query: String, cx: &mut Context<Self>) {
        let root = self.root.clone();
        self.searching = !query.is_empty();
        // The search already running on another thread stops at its next file.
        self.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let cancel = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(180)).await;
            let hits = cx.background_spawn(async move { graphyne_core::project::find_in_files_until(&root, &query, 2000, &cancel) }).await;
            this.update(cx, |this, cx| {
                this.hits = hits;
                this.searching = false;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }
}

impl Render for FindPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let hits = self.hits.clone();
        let root = self.root.clone();
        let summary = if self.searching {
            "Searching…".to_string()
        } else if self.input.read(cx).text().is_empty() {
            "Type to search across the project".to_string()
        } else {
            format!("{} matches", hits.len())
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(search_field(&self.input))
            .child(div().px(px(12.)).py(px(6.)).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(summary))
            .child(
                uniform_list("find-hits", hits.len(), cx.processor(move |_, range: std::ops::Range<usize>, _, cx| {
                    range
                        .map(|ix| {
                            let h = &hits[ix];
                            let path = root.join(&h.rel_path);
                            let (line, col) = (h.line, h.column);
                            let file = h.rel_path.rsplit('/').next().unwrap_or(&h.rel_path).to_string();
                            div()
                                .id(ix)
                                .flex()
                                .flex_col()
                                .justify_center()
                                .h(px(40.))
                                .w_full()
                                .px(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(color(c::HOVER)))
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(PanelEvent::OpenFileAt(path.clone(), line, col))))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .text_size(px(theme::UI_SMALL))
                                        .text_color(color(c::TEXT_MUTED))
                                        .child(crate::file_icons::file_icon(std::path::Path::new(&file)))
                                        .child(format!("{file}:{}", line + 1)),
                                )
                                .child(
                                    div()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .font_family(theme::fonts().code)
                                        .text_size(px(12.))
                                        .text_color(color(c::TEXT))
                                        .child(h.preview.clone()),
                                )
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
                    Some((info, changes, merge))
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Some((info, changes, merge)) => {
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
                        GitOp::Switch { name, remote } => cli::switch(&root, &name, remote)
                            .map(|_| format!("Switched to {}", if remote { name.split_once('/').map(|(_, b)| b).unwrap_or(&name) } else { &name })),
                        GitOp::NewBranch(name) => cli::create_branch(&root, &name).map(|_| format!("Created branch {}", name.trim())),
                        GitOp::DeleteBranch { name, force } => cli::delete_branch(&root, &name, force).map(|_| format!("Deleted branch {name}")),
                        GitOp::Rollback(files) => cli::rollback(&root, &files).map(|_| format!("Rolled back {}", plural(files.len(), "file"))),
                        GitOp::ContinueMerge { kind, message, files, .. } => cli::continue_merge(&root, kind, message.as_deref(), &files),
                        GitOp::AbortMerge(kind) => cli::abort_merge(&root, kind),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                this.op = None;
                match result {
                    Ok(msg) => {
                        if op.needs_remote() || matches!(op, GitOp::ContinueMerge { .. } | GitOp::AbortMerge(_)) {
                            cx.emit(PanelEvent::Notify(msg.clone(), false));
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
            .child(div().text_color(color(c::TEXT_MUTED)).child(detail))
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
            if paths.is_empty() && partial.is_empty() {
                this.update(cx, |this, cx| {
                    this.busy = false;
                    this.status = Some(("Nothing to commit".into(), true));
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
            let result = cx.background_spawn(async move { graphyne_git::commit_selection(&repo_root, &paths, &partial, &message) }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                this.blocked.clear();
                match result {
                    Ok(id) => {
                        this.status = Some((format!("Committed {id}").into(), false));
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
        let mut list = div().flex().flex_col().px(px(4.));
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
                    .child(small_icon_button("git-refresh", Icon::Refresh, color(c::TEXT_MUTED)).tooltip(tooltip("Refresh", None)).on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))),
            )
            .when_some(self.merge.clone(), |d, m| d.child(self.render_merge_banner(&m, cx)))
            .child(div().id("changes").flex_1().min_h(px(0.)).overflow_y_scroll().child(list))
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
                            div().text_color(color(c::TEXT_MUTED)).child(format!("{file}:{} — {} ({})", f.line + 1, f.kind, f.preview))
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
            .when_some(self.confirm_rollback.clone(), |d, files| d.child(self.render_rollback_confirm(&files, cx)))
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
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div()
                                    .id("commit")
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
}

impl EventEmitter<PanelEvent> for HistoryPanel {}

/// Branch colours of the history graph, cycled by lane.
const LANE_COLORS: [u32; 6] = [c::BLUE, c::GREEN, c::ORANGE, 0xB07FE0, 0x4FC1C9, 0xE07AA6];
const LANE_W: f32 = 12.;
const MAX_LANES: usize = 12;
const HISTORY_ROW_H: f32 = 44.;

impl HistoryPanel {
    pub fn new(root: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut p = Self { root, commits: Rc::default(), graph: Rc::default(), loaded: false };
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
                uniform_list("history", count, cx.processor(move |_, range: std::ops::Range<usize>, _, _| {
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
            .into_any_element()
    }
}
