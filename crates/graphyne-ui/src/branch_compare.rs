//! Compare with Current (the branches popup): the commits one branch has and the other
//! doesn't, the files that differ, and a file's two versions side by side.

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::diff_view::DiffView;
use crate::history_view::when;
use crate::theme::{self, c, color};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString, Window, div, px};
use graphyne_git::ChangeKind;
use graphyne_git::cli::{Comparison, LogEntry};
use std::path::PathBuf;

pub enum CompareEvent {
    Close,
}

pub struct BranchCompareView {
    root: PathBuf,
    current: String,
    other: String,
    comparison: Option<Comparison>,
    error: Option<String>,
    selected: Option<usize>,
    diff: Option<Entity<DiffView>>,
    focus_handle: FocusHandle,
}

impl EventEmitter<CompareEvent> for BranchCompareView {}

impl Focusable for BranchCompareView {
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

impl BranchCompareView {
    /// Compare the current branch `current` of the repository at `root` with `other`.
    pub fn new(root: PathBuf, current: String, other: String, cx: &mut Context<Self>) -> Self {
        let (r, o) = (root.clone(), other.clone());
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { graphyne_git::cli::compare_with(&r, &o) }).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(c) => {
                        let first = (!c.files.is_empty()).then_some(0);
                        this.comparison = Some(c);
                        if let Some(ix) = first {
                            this.select(ix, cx);
                        }
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        Self { root, current, other, comparison: None, error: None, selected: None, diff: None, focus_handle: cx.focus_handle() }
    }

    /// A file's version on the current branch beside the other branch's.
    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((rel, _)) = self.comparison.as_ref().and_then(|c| c.files.get(ix)).cloned() else { return };
        self.selected = Some(ix);
        cx.notify();
        let (root, other) = (self.root.clone(), self.other.clone());
        let labels: (SharedString, SharedString) = (format!("{} (current)", self.current).into(), self.other.clone().into());
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let rel2 = rel.clone();
            let (left, right) = cx
                .background_spawn(async move { (graphyne_git::cli::file_at(&r, "HEAD", &rel2).unwrap_or_default(), graphyne_git::cli::file_at(&r, &other, &rel2).unwrap_or_default()) })
                .await;
            this.update(cx, |this, cx| {
                if this.selected == Some(ix) {
                    let path = root.join(&rel);
                    this.diff = Some(cx.new(|cx| DiffView::compare(path, labels, left, right, cx)));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let count = self.comparison.as_ref().map_or(0, |c| c.files.len());
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(CompareEvent::Close),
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
}

fn section(title: String) -> gpui::Div {
    div().px(px(10.)).pt(px(10.)).pb(px(4.)).text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(title.to_uppercase())
}

fn commit_row(e: &LogEntry) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(format!("cmp-commit-{}", e.id)))
        .flex()
        .flex_col()
        .justify_center()
        .gap(px(1.))
        .h(px(40.))
        .px(px(10.))
        .rounded(px(6.))
        .hover(|s| s.bg(color(c::HOVER)))
        .tooltip(tooltip(SharedString::from(e.id.clone()), None))
        .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_TEXT)).text_color(color(c::TEXT)).child(e.summary.clone()))
        .child(div().whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(format!("{} · {} · {}", e.short_id, e.author, when(e.time))))
}

impl Render for BranchCompareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (current, other) = (self.current.clone(), self.other.clone());
        let summary = match (&self.comparison, &self.error) {
            (Some(c), _) => format!("{} commit{} only in {other} · {} only in {current} · {} file{} differ{}", c.only_other.len(), if c.only_other.len() == 1 { "" } else { "s" }, c.only_current.len(), c.files.len(), if c.files.len() == 1 { "" } else { "s" }, if c.files.len() == 1 { "s" } else { "" }),
            (None, Some(_)) => String::new(),
            (None, None) => "Comparing…".to_string(),
        };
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
            .child(icon(Icon::Compare, 15., color(c::TEXT_MUTED)))
            .child(div().flex_none().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("Compare {other} with {current}")))
            .child(div().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(summary))
            .child(div().flex_1())
            .child(small_icon_button("compare-close", Icon::Close, color(c::TEXT_MUTED)).tooltip(tooltip("Close (Esc)", None)).on_click(cx.listener(|_, _, _, cx| cx.emit(CompareEvent::Close))));
        let mut list = div().flex().flex_col().w_full().px(px(4.)).pb(px(8.));
        if let Some(e) = &self.error {
            list = list.child(div().p(px(12.)).text_color(color(c::RED)).child(e.clone()));
        }
        if let Some(c) = &self.comparison {
            list = list.child(section(format!("Only in {other} · {}", c.only_other.len())));
            if c.only_other.is_empty() {
                list = list.child(div().px(px(10.)).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_FAINT)).child(format!("{current} has all of {other}'s commits")));
            }
            list = list.children(c.only_other.iter().map(commit_row));
            list = list.child(section(format!("Only in {current} · {}", c.only_current.len())));
            if c.only_current.is_empty() {
                list = list.child(div().px(px(10.)).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_FAINT)).child(format!("{other} has all of {current}'s commits")));
            }
            list = list.children(c.only_current.iter().map(commit_row));
            list = list.child(section(format!("Files that differ · {}", c.files.len())));
            if c.files.is_empty() {
                list = list.child(div().px(px(10.)).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_FAINT)).child("The two branches have the same files"));
            }
            for (ix, (rel, kind)) in c.files.iter().enumerate() {
                let name = rel.rsplit('/').next().unwrap_or(rel).to_string();
                let dir = rel.strip_suffix(&name).unwrap_or("").trim_end_matches('/').to_string();
                let letter = match kind {
                    ChangeKind::Added => "A",
                    ChangeKind::Deleted => "D",
                    _ => "M",
                };
                let tip = match kind {
                    ChangeKind::Added => format!("Only {other} has it"),
                    ChangeKind::Deleted => format!("{other} doesn't have it"),
                    _ => "Different on the two branches".to_string(),
                };
                let is_sel = self.selected == Some(ix);
                list = list.child(
                    div()
                        .id(("cmp-file", ix))
                        .w_full()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .h(px(26.))
                        .px(px(10.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(is_sel, |d| d.bg(color(c::ACCENT_SOFT)))
                        .when(!is_sel, |d| d.hover(|s| s.bg(color(c::HOVER))))
                        .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
                        .tooltip(tooltip(SharedString::from(format!("{rel} · {tip}")), None))
                        .child(crate::file_icons::file_icon(std::path::Path::new(&name)))
                        .child(div().flex_none().whitespace_nowrap().text_size(px(theme::UI_TEXT)).text_color(color(kind_color(*kind))).child(name))
                        .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(dir))
                        .child(div().flex_none().text_size(px(11.)).text_color(color(kind_color(*kind))).child(letter)),
                );
            }
        }
        let right: gpui::AnyElement = match &self.diff {
            Some(d) => d.clone().into_any_element(),
            None => div().p(px(16.)).text_color(color(c::TEXT_DIM)).child("Pick a file to see its two versions side by side").into_any_element(),
        };
        div()
            .id("branch-compare")
            .key_context("BranchCompare")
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
                    .child(div().id("compare-list").w(px(340.)).h_full().overflow_y_scroll().border_r_1().border_color(color(c::BORDER)).child(list))
                    .child(div().flex_1().min_w(px(0.)).h_full().child(right)),
            )
    }
}
