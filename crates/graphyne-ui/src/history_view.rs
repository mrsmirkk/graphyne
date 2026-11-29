//! Local History window (a file's or a folder's versions): the list of versions on the left,
//! the selected one against the file as it is now on the right, Restore to bring it back.

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::diff_view::DiffView;
use crate::theme::{self, c, color};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, SharedString, UniformListScrollHandle, Window, div, px, uniform_list};
use graphyne_core::local_history::{Entry, LocalHistory};
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

pub enum HistoryEvent {
    Close,
    /// Put this content back into the file (`path` is absolute).
    Restore { path: PathBuf, text: String },
}

pub struct HistoryView {
    history: Arc<LocalHistory>,
    /// What the window is about: "app.py", "src/", "the project".
    title: String,
    /// One file's versions (no file name on each row) or a folder's.
    single_file: bool,
    entries: Vec<Entry>,
    selected: Option<usize>,
    diff: Option<Entity<DiffView>>,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<HistoryEvent> for HistoryView {}

impl Focusable for HistoryView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

/// "Today 14:32", "Yesterday 09:10", "Nov 27 18:05", "2025-12-30 10:00".
pub fn when(secs: i64) -> String {
    use chrono::{Datelike, Local, TimeZone};
    let Some(t) = Local.timestamp_opt(secs, 0).single() else { return String::new() };
    let now = Local::now();
    let days = (now.date_naive() - t.date_naive()).num_days();
    match days {
        0 => format!("Today {}", t.format("%H:%M")),
        1 => format!("Yesterday {}", t.format("%H:%M")),
        _ if t.year() == now.year() => t.format("%b %-d %H:%M").to_string(),
        _ => t.format("%Y-%m-%d %H:%M").to_string(),
    }
}

impl HistoryView {
    /// `rel`: a file's or a folder's path in the project ("" for the whole project).
    pub fn new(history: Arc<LocalHistory>, rel: String, is_file: bool, cx: &mut Context<Self>) -> Self {
        let entries = if is_file { history.entries_for(&rel) } else { history.entries_under(&rel) };
        let title = if rel.is_empty() { "the project".to_string() } else if is_file { rel.rsplit('/').next().unwrap_or(&rel).to_string() } else { format!("{rel}/") };
        let mut view = Self { history, title, single_file: is_file, entries, selected: None, diff: None, focus_handle: cx.focus_handle(), scroll: UniformListScrollHandle::new() };
        if !view.entries.is_empty() {
            view.select(0, cx);
        }
        view
    }

    /// The content of the version at `ix`; a "Deleted" mark shows the version before it.
    fn content_at(&self, ix: usize) -> Option<(usize, String)> {
        let e = self.entries.get(ix)?;
        let source = if e.blob.is_some() { ix } else { self.entries.iter().enumerate().skip(ix + 1).find(|(_, o)| o.path == e.path && o.blob.is_some())?.0 };
        let blob = self.entries[source].blob.as_deref()?;
        let data = self.history.read_blob(blob)?;
        Some((source, String::from_utf8_lossy(&data).into_owned()))
    }

    fn select(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(ix).cloned() else { return };
        self.selected = Some(ix);
        let path = self.history.abs(&entry.path);
        let old = self.content_at(ix).map(|(_, t)| t).unwrap_or_default();
        let now = std::fs::read(&path).ok().map(|d| String::from_utf8_lossy(&d).into_owned());
        let left: SharedString = if entry.blob.is_none() { format!("Before it was deleted · {}", when(entry.time)).into() } else { format!("{} · {}", entry.label, when(entry.time)).into() };
        let right: SharedString = if now.is_some() { "Now".into() } else { "Now: the file is gone".into() };
        self.diff = Some(cx.new(|cx| DiffView::compare(path, (left, right), old, now.unwrap_or_default(), cx)));
        self.scroll.scroll_to_item(ix, gpui::ScrollStrategy::Top);
        cx.notify();
    }

    fn restore(&mut self, cx: &mut Context<Self>) {
        let Some(ix) = self.selected else { return };
        let Some((source, text)) = self.content_at(ix) else { return };
        let path = self.history.abs(&self.entries[source].path);
        cx.emit(HistoryEvent::Restore { path, text });
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(HistoryEvent::Close),
            "down" => {
                let next = self.selected.map_or(0, |s| (s + 1).min(self.entries.len().saturating_sub(1)));
                self.select(next, cx);
            }
            "up" => {
                let prev = self.selected.map_or(0, |s| s.saturating_sub(1));
                self.select(prev, cx);
            }
            _ => {}
        }
    }
}

impl Render for HistoryView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let entries = Arc::new(self.entries.clone());
        let selected = self.selected;
        let single = self.single_file;
        let can_restore = selected.and_then(|ix| self.content_at(ix)).is_some();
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
            .child(icon(Icon::History, 15., color(c::TEXT_MUTED)))
            .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("Local History of {}", self.title)))
            .child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(format!("{} version{} · kept 30 days", entries.len(), if entries.len() == 1 { "" } else { "s" })))
            .child(div().flex_1())
            .child(
                div()
                    .id("history-restore")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(12.))
                    .rounded(px(6.))
                    .text_size(px(theme::UI_SMALL))
                    .bg(color(c::ACCENT))
                    .text_color(color(0xFFFFFF))
                    .when(can_restore, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                    .when(!can_restore, |d| d.opacity(0.4))
                    .child(icon(Icon::Undo, 13., color(0xFFFFFF)))
                    .child("Restore This Version")
                    .tooltip(tooltip("The file gets this content back (the current one stays in the history)", None))
                    .on_click(cx.listener(|this, _, _, cx| this.restore(cx))),
            )
            .child(small_icon_button("history-close", Icon::Close, color(c::TEXT_MUTED)).tooltip(tooltip("Close (Esc)", None)).on_click(cx.listener(|_, _, _, cx| cx.emit(HistoryEvent::Close))));
        let list: gpui::AnyElement = if entries.is_empty() {
            div()
                .flex_1()
                .p(px(16.))
                .text_color(color(c::TEXT_DIM))
                .child("No versions yet: Graphyne keeps one each time a file is opened, saved, changed outside it, renamed or deleted.")
                .into_any_element()
        } else {
            uniform_list("history-rows", entries.len(), cx.processor(move |_, range: Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        let e = &entries[ix];
                        let is_sel = selected == Some(ix);
                        let deleted = e.blob.is_none();
                        // One file: when, what. A folder: which file and when, what and where.
                        let name = e.path.rsplit('/').next().unwrap_or(&e.path).to_string();
                        let folder = e.path.strip_suffix(&name).unwrap_or("").trim_end_matches('/').to_string();
                        let (first, second_extra) = if single { (when(e.time), None) } else { (name, Some((when(e.time), folder))) };
                        div()
                            .id(ix)
                            .flex()
                            .flex_col()
                            .justify_center()
                            .gap(px(2.))
                            .w_full()
                            .h(px(44.))
                            .px(px(10.))
                            .rounded(px(6.))
                            .cursor_pointer()
                            .when(is_sel, |d| d.bg(color(c::ACCENT_SOFT)))
                            .when(!is_sel, |d| d.hover(|s| s.bg(color(c::HOVER))))
                            .on_click(cx.listener(move |this, _, _, cx| this.select(ix, cx)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .text_size(px(theme::UI_TEXT))
                                    .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT)).child(first))
                                    .when_some(second_extra.as_ref().map(|(t, _)| t.clone()), |d, t| d.child(div().flex_none().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(t))),
                            )
                            .child(
                                div()
                                    .flex()
                                    .gap(px(6.))
                                    .text_size(px(theme::UI_SMALL))
                                    .whitespace_nowrap()
                                    .overflow_hidden()
                                    .child(div().flex_none().text_color(color(if deleted { c::RED } else { c::TEXT_DIM })).child(e.label.clone()))
                                    .when_some(second_extra.map(|(_, f)| f).filter(|f| !f.is_empty()), |d, f| {
                                        d.child(div().min_w(px(0.)).overflow_hidden().text_ellipsis().text_color(color(c::TEXT_FAINT)).child(f))
                                    }),
                            )
                    })
                    .collect()
            }))
            .track_scroll(self.scroll.clone())
            .p(px(4.))
            .flex_1()
            .into_any_element()
        };
        div()
            .id("history-view")
            .key_context("LocalHistory")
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
                    .child(div().flex().flex_col().w(px(280.)).h_full().border_r_1().border_color(color(c::BORDER)).child(list))
                    .child(div().flex_1().min_w(px(0.)).h_full().children(self.diff.clone())),
            )
    }
}
