//! Git history windows: a file's history (Git History in the tree, or the active file), the
//! history of the selected lines, and one commit's changes (a click in the History tab).
//! The list is on the left; the file before and after the picked commit side by side on the
//! right.

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::diff_view::DiffView;
use crate::history_view::when;
use crate::theme::{self, c, color};
use gpui::prelude::*;
use gpui::{App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString, Window, div, px};
use graphyne_git::ChangeKind;
use graphyne_git::cli::{ChangedFile, CommitDetails, FileCommit};
use std::path::PathBuf;

#[derive(Clone, Debug)]
pub enum LogSource {
    /// One commit's changes (its id).
    Commit(String),
    /// A file's history (its path in the repository).
    File(String),
    /// The history of lines `first..=last` (1-based) of a file.
    Lines(String, usize, usize),
}

pub enum GitLogEvent {
    Close,
}

enum Loaded {
    Commits(Vec<FileCommit>),
    Commit(CommitDetails),
}

pub struct GitLogView {
    root: PathBuf,
    source: LogSource,
    loaded: Option<Loaded>,
    error: Option<String>,
    selected: Option<usize>,
    diff: Option<Entity<DiffView>>,
    focus_handle: FocusHandle,
}

impl EventEmitter<GitLogEvent> for GitLogView {}

impl Focusable for GitLogView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn kind_color(kind: ChangeKind) -> u32 {
    match kind {
        ChangeKind::Added => c::GIT_ADDED,
        ChangeKind::Deleted => c::GIT_DELETED,
        _ => c::GIT_MODIFIED,
    }
}

fn file_name(rel: &str) -> &str {
    rel.rsplit('/').next().unwrap_or(rel)
}

impl GitLogView {
    /// `root` is the repository's folder.
    pub fn new(root: PathBuf, source: LogSource, cx: &mut Context<Self>) -> Self {
        let (r, s) = (root.clone(), source.clone());
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move {
                    match s {
                        LogSource::Commit(id) => graphyne_git::cli::commit_details(&r, &id).map(Loaded::Commit),
                        LogSource::File(rel) => graphyne_git::cli::file_history(&r, &rel).map(Loaded::Commits),
                        LogSource::Lines(rel, first, last) => graphyne_git::cli::lines_history(&r, &rel, first, last).map(Loaded::Commits),
                    }
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(loaded) => {
                        let any = match &loaded {
                            Loaded::Commits(v) => !v.is_empty(),
                            Loaded::Commit(d) => !d.files.is_empty(),
                        };
                        this.loaded = Some(loaded);
                        if any {
                            this.select(0, cx);
                        }
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self { root, source, loaded: None, error: None, selected: None, diff: None, focus_handle: cx.focus_handle() }
    }

    fn count(&self) -> usize {
        match &self.loaded {
            Some(Loaded::Commits(v)) => v.len(),
            Some(Loaded::Commit(d)) => d.files.len(),
            None => 0,
        }
    }

    /// The `ix`th row's commit id and file.
    fn row(&self, ix: usize) -> Option<(String, String, ChangedFile)> {
        match self.loaded.as_ref()? {
            Loaded::Commits(v) => v.get(ix).map(|c| (c.entry.id.clone(), c.entry.short_id.clone(), c.file.clone())),
            Loaded::Commit(d) => d.files.get(ix).map(|f| (d.entry.id.clone(), d.entry.short_id.clone(), f.clone())),
        }
    }

    /// The picked row's file before and after its commit.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((id, short, file)) = self.row(ix) else { return };
        self.selected = Some(ix);
        cx.notify();
        let root = self.root.clone();
        let labels: (SharedString, SharedString) = (
            if file.kind == ChangeKind::Added { "(not there yet)".into() } else { format!("before {short} · {}", file.old_path).into() },
            if file.kind == ChangeKind::Deleted { format!("{short} deleted it").into() } else { format!("{short} · {}", file.path).into() },
        );
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let f = file.clone();
            let (left, right) = cx.background_spawn(async move { f.texts(&r, &id) }).await;
            this.update(cx, |this, cx| {
                if this.selected == Some(ix) {
                    let path = root.join(&file.path);
                    this.diff = Some(cx.new(|cx| DiffView::compare(path, labels, left, right, cx)));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.count();
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(GitLogEvent::Close),
            "down" if count > 0 => {
                let next = self.selected.map_or(0, |s| (s + 1).min(count - 1));
                self.select(next, cx);
            }
            "up" if count > 0 => {
                let prev = self.selected.map_or(0, |s| s.saturating_sub(1));
                self.select(prev, cx);
            }
            _ => {}
        }
    }

    fn title(&self) -> String {
        match &self.source {
            LogSource::Commit(_) => match &self.loaded {
                Some(Loaded::Commit(d)) => d.entry.summary.clone(),
                _ => "Commit".into(),
            },
            LogSource::File(rel) => format!("History of {}", file_name(rel)),
            LogSource::Lines(rel, first, last) if first == last => format!("History of {} line {first}", file_name(rel)),
            LogSource::Lines(rel, first, last) => format!("History of {} lines {first}–{last}", file_name(rel)),
        }
    }

    fn summary(&self) -> String {
        match (&self.loaded, &self.error) {
            (Some(Loaded::Commits(v)), _) => format!("{} commit{}", v.len(), if v.len() == 1 { "" } else { "s" }),
            (Some(Loaded::Commit(d)), _) => format!("{} · {} · {} · {} file{}", d.entry.short_id, d.entry.author, when(d.entry.time), d.files.len(), if d.files.len() == 1 { "" } else { "s" }),
            (None, Some(_)) => String::new(),
            (None, None) => "Loading…".into(),
        }
    }
}

fn commit_row(ix: usize, c: &FileCommit, current: &str, selected: bool) -> gpui::Stateful<gpui::Div> {
    // The file was called something else in this commit (before a rename).
    let named = (c.file.path != current).then(|| format!(" · as {}", c.file.path));
    let renamed = (c.file.kind == ChangeKind::Renamed).then(|| format!(" · renamed from {}", file_name(&c.file.old_path)));
    let added = (c.file.kind == ChangeKind::Added).then_some(" · added");
    div()
        .id(("log-commit", ix))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(1.))
        .h(px(42.))
        .px(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .when(selected, |d| d.bg(color(c::ACCENT_SOFT)))
        .when(!selected, |d| d.hover(|s| s.bg(color(c::HOVER))))
        .tooltip(tooltip(SharedString::from(c.entry.id.clone()), None))
        .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_TEXT)).text_color(color(c::TEXT)).child(c.entry.summary.clone()))
        .child(
            div()
                .whitespace_nowrap()
                .overflow_hidden()
                .text_ellipsis()
                .text_size(px(theme::UI_SMALL))
                .text_color(color(c::TEXT_DIM))
                .child(format!("{} · {} · {}{}{}{}", c.entry.short_id, c.entry.author, when(c.entry.time), added.unwrap_or(""), renamed.unwrap_or_default(), named.unwrap_or_default())),
        )
}

fn file_row(ix: usize, f: &ChangedFile, selected: bool) -> gpui::Stateful<gpui::Div> {
    let name = file_name(&f.path).to_string();
    let dir = f.path.strip_suffix(&name).unwrap_or("").trim_end_matches('/').to_string();
    let tip = match f.kind {
        ChangeKind::Added => format!("{} · added", f.path),
        ChangeKind::Deleted => format!("{} · deleted", f.path),
        ChangeKind::Renamed => format!("{} · renamed from {}", f.path, f.old_path),
        _ => format!("{} · changed", f.path),
    };
    div()
        .id(("log-file", ix))
        .w_full()
        .flex()
        .items_center()
        .gap(px(7.))
        .h(px(26.))
        .px(px(10.))
        .rounded(px(6.))
        .cursor_pointer()
        .when(selected, |d| d.bg(color(c::ACCENT_SOFT)))
        .when(!selected, |d| d.hover(|s| s.bg(color(c::HOVER))))
        .tooltip(tooltip(SharedString::from(tip), None))
        .child(crate::file_icons::file_icon(std::path::Path::new(&name)))
        .child(div().flex_none().whitespace_nowrap().text_size(px(theme::UI_TEXT)).text_color(color(kind_color(f.kind))).child(name))
        .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(dir))
        .child(div().flex_none().text_size(px(11.)).text_color(color(kind_color(f.kind))).child(f.kind.letter()))
}

impl Render for GitLogView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(44.))
            .px(px(12.))
            .border_b_1()
            .border_color(color(c::BORDER))
            .text_size(px(theme::UI_TEXT))
            .child(icon(if matches!(self.source, LogSource::Commit(_)) { Icon::Commit } else { Icon::History }, 15., color(c::TEXT_MUTED)))
            .child(div().flex_none().max_w(px(520.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(self.title()))
            .child(div().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(self.summary()))
            .child(div().flex_1())
            .when_some(
                match &self.loaded {
                    Some(Loaded::Commit(d)) => Some(d.entry.id.clone()),
                    _ => None,
                },
                |d, id| {
                    d.child(small_icon_button("log-copy-hash", Icon::Copy, color(c::TEXT_MUTED)).tooltip(tooltip("Copy Hash", None)).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(id.clone()))))
                },
            )
            .child(small_icon_button("log-close", Icon::Close, color(c::TEXT_MUTED)).tooltip(tooltip("Close (Esc)", None)).on_click(cx.listener(|_, _, _, cx| cx.emit(GitLogEvent::Close))));

        let mut list = div().flex().flex_col().w_full().p(px(4.));
        if let Some(e) = &self.error {
            list = list.child(div().p(px(12.)).text_color(color(c::RED)).child(e.clone()));
        }
        let current = match &self.source {
            LogSource::File(rel) | LogSource::Lines(rel, ..) => rel.clone(),
            LogSource::Commit(_) => String::new(),
        };
        match &self.loaded {
            Some(Loaded::Commits(v)) => {
                if v.is_empty() {
                    list = list.child(div().p(px(12.)).text_color(color(c::TEXT_DIM)).child("No commits: the file isn't committed yet"));
                }
                for (ix, commit) in v.iter().enumerate() {
                    list = list.child(commit_row(ix, commit, &current, self.selected == Some(ix)).on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx))));
                }
            }
            Some(Loaded::Commit(d)) => {
                // The whole message, then the files.
                let body = d.message.split_once('\n').map(|(_, b)| b.trim().to_string()).filter(|b| !b.is_empty());
                list = list.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .px(px(10.))
                        .pt(px(8.))
                        .pb(px(10.))
                        .mb(px(4.))
                        .border_b_1()
                        .border_color(color(c::BORDER))
                        .child(div().text_size(px(theme::UI_TEXT)).text_color(color(c::TEXT)).child(d.entry.summary.clone()))
                        .when_some(body, |el, b| el.child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_MUTED)).children(b.lines().map(|l| div().min_h(px(14.)).child(l.to_string())).collect::<Vec<_>>())))
                        .child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(format!("{} · {} · {}", d.entry.short_id, d.entry.author, when(d.entry.time)))),
                );
                if d.files.is_empty() {
                    list = list.child(div().p(px(12.)).text_color(color(c::TEXT_DIM)).child("No file changes of its own"));
                }
                for (ix, f) in d.files.iter().enumerate() {
                    list = list.child(file_row(ix, f, self.selected == Some(ix)).on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx))));
                }
            }
            None => {}
        }
        let right: gpui::AnyElement = match &self.diff {
            Some(d) => d.clone().into_any_element(),
            None => div().p(px(16.)).text_color(color(c::TEXT_DIM)).child("Pick a commit to see what it changed").into_any_element(),
        };
        div()
            .id("git-log")
            .key_context("GitLog")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .font_family(theme::fonts().ui)
            .child(header)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(div().id("git-log-list").w(px(340.)).h_full().overflow_y_scroll().border_r_1().border_color(color(c::BORDER)).child(list))
                    .child(div().flex_1().min_w(px(0.)).h_full().child(right)),
            )
    }
}
