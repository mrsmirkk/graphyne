//! The merge window for a conflicted file (click it in the Git tab): yours | result | theirs,
//! aligned block by block. Blocks changed on one side only are already taken; for each
//! conflict » takes yours and « takes theirs (both, one after the other), ↺ undoes the
//! choice. Accept Yours / Accept Theirs take a whole side; Apply writes the result and marks
//! the file resolved.

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::diff_view::{Side, merge_styles, side};
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use gpui::{App, Context, EventEmitter, FocusHandle, Focusable, KeyDownEvent, ScrollWheelEvent, SharedString, StyledText, UniformListScrollHandle, Window, div, px, uniform_list};
use graphyne_core::LanguageId;
use graphyne_git::merge::{Chunk, ChunkKind, ConflictSides, MergeKind, Pick};
use graphyne_syntax::HighlightKind;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;

const ROW_H: f32 = 22.;
const GUTTER_W: f32 = 30.;
const NUMBER_W: f32 = 40.;

pub enum MergeEvent {
    Close,
    /// The file was resolved (its path in the repository).
    Resolved(String),
}

struct Loaded {
    sides: ConflictSides,
    base: Side,
    ours: Side,
    theirs: Side,
    texts: [String; 3],
    chunks: Vec<Chunk>,
    max_cols: usize,
}

impl Loaded {
    /// Only a whole side can be taken: a binary file, or one side deleted it.
    fn whole_sides_only(&self) -> bool {
        self.sides.binary || self.sides.ours.is_none() || self.sides.theirs.is_none()
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Src {
    Ours,
    Theirs,
    Base,
}

/// One aligned row: the chunk it belongs to and the line shown in each column.
#[derive(Clone, Copy, Debug)]
struct Row {
    chunk: usize,
    first: bool,
    left: Option<u32>,
    right: Option<u32>,
    mid: Option<(Src, u32)>,
    /// Line number in the result.
    mid_no: Option<u32>,
}

pub struct MergeView {
    pub root: PathBuf,
    pub rel: String,
    kind: MergeKind,
    focus_handle: FocusHandle,
    scroll: UniformListScrollHandle,
    data: Option<Arc<Loaded>>,
    error: Option<String>,
    picks: Vec<Option<Pick>>,
    busy: bool,
    scroll_x: f32,
    char_w: f32,
    last_jump: Option<usize>,
}

impl EventEmitter<MergeEvent> for MergeView {}

impl Focusable for MergeView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl MergeView {
    pub fn new(root: PathBuf, rel: String, kind: MergeKind, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            root,
            rel,
            kind,
            focus_handle: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            data: None,
            error: None,
            picks: Vec::new(),
            busy: false,
            scroll_x: 0.,
            char_w: 8.,
            last_jump: None,
        };
        view.load(cx);
        view
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let (root, rel) = (self.root.clone(), self.rel.clone());
        cx.spawn(async move |this, cx| {
            let loaded = cx
                .background_spawn(async move {
                    let sides = graphyne_git::merge::conflict_sides(&root, &rel)?;
                    let lang = LanguageId::from_path(std::path::Path::new(&rel));
                    let texts = [sides.base.clone().unwrap_or_default(), sides.ours.clone().unwrap_or_default(), sides.theirs.clone().unwrap_or_default()];
                    let chunks = if sides.binary { Vec::new() } else { graphyne_git::merge::chunks(&texts[0], &texts[1], &texts[2]) };
                    let (base, ours, theirs) = (side(&texts[0], lang), side(&texts[1], lang), side(&texts[2], lang));
                    let max_cols = ours.lines.iter().chain(theirs.lines.iter()).map(|l| l.chars().count()).max().unwrap_or(0);
                    anyhow::Ok(Loaded { sides, base, ours, theirs, texts, chunks, max_cols })
                })
                .await;
            this.update(cx, |this, cx| {
                match loaded {
                    Ok(data) => {
                        this.picks = vec![None; data.chunks.len()];
                        this.data = Some(Arc::new(data));
                        this.error = None;
                        // Start at the first conflict.
                        this.jump(1, cx);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub fn file_name(&self) -> String {
        self.rel.rsplit('/').next().unwrap_or(&self.rel).to_string()
    }

    fn unresolved(&self) -> usize {
        let Some(data) = &self.data else { return 0 };
        data.chunks.iter().zip(&self.picks).filter(|(c, p)| c.kind == ChunkKind::Conflict && p.is_none()).count()
    }

    fn conflicts(&self) -> usize {
        self.data.as_ref().map(|d| d.chunks.iter().filter(|c| c.kind == ChunkKind::Conflict).count()).unwrap_or(0)
    }

    /// The result lines of a chunk with the current picks.
    fn result_lines(chunk: &Chunk, pick: Option<Pick>) -> Vec<(Src, u32)> {
        let from = |src: Src, r: &Range<usize>| r.clone().map(move |i| (src, i as u32)).collect::<Vec<_>>();
        match (chunk.kind, pick) {
            (ChunkKind::Stable | ChunkKind::Ours | ChunkKind::Same, _) => from(Src::Ours, &chunk.ours),
            (ChunkKind::Theirs, _) => from(Src::Theirs, &chunk.theirs),
            (ChunkKind::Conflict, None) => Vec::new(),
            (ChunkKind::Conflict, Some(Pick::Ours)) => from(Src::Ours, &chunk.ours),
            (ChunkKind::Conflict, Some(Pick::Theirs)) => from(Src::Theirs, &chunk.theirs),
            (ChunkKind::Conflict, Some(Pick::Base)) => from(Src::Base, &chunk.base),
            (ChunkKind::Conflict, Some(Pick::OursThenTheirs)) => [from(Src::Ours, &chunk.ours), from(Src::Theirs, &chunk.theirs)].concat(),
            (ChunkKind::Conflict, Some(Pick::TheirsThenOurs)) => [from(Src::Theirs, &chunk.theirs), from(Src::Ours, &chunk.ours)].concat(),
        }
    }

    fn rows(&self) -> Vec<Row> {
        let Some(data) = &self.data else { return Vec::new() };
        let mut rows = Vec::new();
        let mut mid_no = 0u32;
        for (i, chunk) in data.chunks.iter().enumerate() {
            let result = Self::result_lines(chunk, self.picks.get(i).copied().flatten());
            // An unresolved conflict keeps at least one row so its buttons have a place.
            let height = chunk.ours.len().max(chunk.theirs.len()).max(result.len()).max(usize::from(chunk.kind == ChunkKind::Conflict));
            for k in 0..height {
                let mid = result.get(k).copied();
                rows.push(Row {
                    chunk: i,
                    first: k == 0,
                    left: (k < chunk.ours.len()).then(|| (chunk.ours.start + k) as u32),
                    right: (k < chunk.theirs.len()).then(|| (chunk.theirs.start + k) as u32),
                    mid,
                    mid_no: mid.map(|_| {
                        mid_no += 1;
                        mid_no - 1
                    }),
                });
            }
        }
        rows
    }

    fn set_pick(&mut self, chunk: usize, pick: Option<Pick>, cx: &mut Context<Self>) {
        if let Some(p) = self.picks.get_mut(chunk) {
            *p = pick;
        }
        cx.notify();
    }

    /// » on a conflict: yours, or yours after theirs when theirs is taken already.
    fn take_left(&mut self, chunk: usize, cx: &mut Context<Self>) {
        let next = match self.picks.get(chunk).copied().flatten() {
            Some(Pick::Theirs) => Pick::TheirsThenOurs,
            _ => Pick::Ours,
        };
        self.set_pick(chunk, Some(next), cx);
    }

    fn take_right(&mut self, chunk: usize, cx: &mut Context<Self>) {
        let next = match self.picks.get(chunk).copied().flatten() {
            Some(Pick::Ours) => Pick::OursThenTheirs,
            _ => Pick::Theirs,
        };
        self.set_pick(chunk, Some(next), cx);
    }

    /// Scroll to the next (`dir` = 1) or previous conflict, unresolved ones first.
    fn jump(&mut self, dir: i32, cx: &mut Context<Self>) {
        let rows = self.rows();
        let Some(data) = &self.data else { return };
        let starts = |unresolved_only: bool| -> Vec<usize> {
            rows.iter()
                .enumerate()
                .filter(|(_, r)| r.first && data.chunks[r.chunk].kind == ChunkKind::Conflict && (!unresolved_only || self.picks[r.chunk].is_none()))
                .map(|(i, _)| i)
                .collect()
        };
        let mut targets = starts(true);
        if targets.is_empty() {
            targets = starts(false);
        }
        if targets.is_empty() {
            return;
        }
        let reference = self.last_jump.map(|j| j as isize).unwrap_or(-1);
        let target = if dir > 0 {
            targets.iter().copied().find(|&s| s as isize > reference).unwrap_or(targets[0])
        } else {
            targets.iter().rev().copied().find(|&s| (s as isize) < reference).unwrap_or(*targets.last().unwrap())
        };
        self.last_jump = Some(target);
        self.scroll.scroll_to_item_strict(target.saturating_sub(3), gpui::ScrollStrategy::Top);
        cx.notify();
    }

    /// Write `contents` (`None`: the file is deleted), mark it resolved and close.
    fn finish(&mut self, contents: Option<String>, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let crlf = self.data.as_ref().is_some_and(|d| d.sides.crlf);
        let bytes = contents.map(|t| if crlf { t.replace('\n', "\r\n") } else { t }.into_bytes());
        let (root, rel) = (self.root.clone(), self.rel.clone());
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = cx.background_spawn(async move { graphyne_git::cli::resolve(&root, &rel, bytes.as_deref()) }).await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match r {
                    Ok(()) => cx.emit(MergeEvent::Resolved(this.rel.clone())),
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn accept(&mut self, ours: bool, cx: &mut Context<Self>) {
        let Some(data) = &self.data else { return };
        let text = if ours { data.sides.ours.clone() } else { data.sides.theirs.clone() };
        self.finish(text, cx);
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        let Some(data) = self.data.clone() else { return };
        if self.unresolved() > 0 || data.whole_sides_only() {
            return;
        }
        let labels = self.kind.sides();
        let text = graphyne_git::merge::merged_text(&data.texts[0], &data.texts[1], &data.texts[2], &data.chunks, &self.picks, labels);
        self.finish(Some(text), cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            cx.emit(MergeEvent::Close);
        }
    }

    fn on_scroll(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = event.delta.pixel_delta(px(ROW_H));
        let dx = if event.modifiers.shift && f32::from(d.x) == 0. { f32::from(d.y) } else { f32::from(d.x) };
        if dx == 0. {
            return;
        }
        let max = self.data.as_ref().map(|d| d.max_cols as f32 * self.char_w - 200.).unwrap_or(0.).max(0.);
        self.scroll_x = (self.scroll_x - dx).clamp(0., max);
        cx.stop_propagation();
        cx.notify();
    }
}

/// One column's cell: line number and highlighted text on a tinted background.
fn cell(src: Option<&Side>, line: Option<u32>, number: Option<u32>, bg: Option<gpui::Hsla>, scroll_x: f32, number_slot: Option<gpui::AnyElement>) -> impl IntoElement {
    let text = src.zip(line).and_then(|(s, l)| s.lines.get(l as usize)).cloned().unwrap_or_default();
    let syntax: &[(Range<usize>, HighlightKind)] = src.zip(line).and_then(|(s, l)| s.spans.get(l as usize)).map(Vec::as_slice).unwrap_or(&[]);
    let highlights = merge_styles(text.len(), syntax, &[], color_a(c::TEXT, 0.));
    let number: SharedString = number.map(|n| (n + 1).to_string()).unwrap_or_default().into();
    div()
        .flex()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .items_center()
        .when_some(bg, |d, bg| d.bg(bg))
        .child(match number_slot {
            Some(slot) => div().flex_none().w(px(NUMBER_W)).h_full().flex().items_center().justify_center().child(slot),
            None => div().flex_none().w(px(NUMBER_W)).pr(px(8.)).text_right().text_color(color(c::TEXT_FAINT)).child(number),
        })
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .h_full()
                .flex()
                .items_center()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_color(theme::syntax(HighlightKind::Plain))
                .child(div().relative().left(px(-scroll_x)).child(StyledText::new(text).with_highlights(highlights))),
        )
}

fn arrow(id: (&'static str, usize), label: &'static str, tip: &'static str) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_color(color(c::ACCENT))
        .font_weight(gpui::FontWeight::BOLD)
        .hover(|s| s.bg(color_a(c::ACCENT, 0.18)))
        .child(label)
        .tooltip(tooltip(tip, None))
}

impl Render for MergeView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font_id = window.text_system().resolve_font(&gpui::font(theme::fonts().code));
        self.char_w = window.text_system().advance(font_id, px(theme::code_size()), 'm').map(|s| f32::from(s.width)).unwrap_or(8.);
        let (left_label, right_label) = self.kind.sides();
        let unresolved = self.unresolved();
        let total = self.conflicts();
        let whole_only = self.data.as_ref().is_some_and(|d| d.whole_sides_only());
        let can_apply = self.data.is_some() && unresolved == 0 && !whole_only && !self.busy;
        let button = |id: &'static str, label: String, primary: bool, enabled: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(26.))
                .px(px(12.))
                .rounded(px(6.))
                .text_size(px(theme::UI_SMALL))
                .when(primary, |d| d.bg(color(c::ACCENT)).text_color(color(0xFFFFFF)))
                .when(!primary, |d| d.border_1().border_color(color(c::BORDER)).text_color(color(c::TEXT)))
                .when(enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)))
                .when(!enabled, |d| d.opacity(0.4))
                .child(label)
        };
        let status: (String, u32) = if whole_only {
            let d = self.data.as_ref();
            let msg = match d.map(|d| (d.sides.binary, d.sides.ours.is_none(), d.sides.theirs.is_none())) {
                Some((true, _, _)) => "A binary file: take one side as a whole".to_string(),
                Some((_, true, _)) => format!("Deleted on the {} side, changed on the other", left_label.to_lowercase()),
                Some((_, _, true)) => format!("Deleted on the {} side, changed on the other", right_label.to_lowercase()),
                _ => String::new(),
            };
            (msg, c::ORANGE)
        } else if unresolved == 0 {
            (if total == 0 { "No conflicting blocks: Apply takes both sides' changes".into() } else { "All conflicts resolved".into() }, c::GIT_ADDED)
        } else {
            (format!("{unresolved} of {total} conflict{} left", if total == 1 { "" } else { "s" }), c::RED)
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
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .child(icon(Icon::Branch, 15., color(c::TEXT_MUTED)))
            .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("Merge {}", self.file_name())))
            .child(div().text_size(px(theme::UI_SMALL)).text_color(color(status.1)).child(status.0.clone()))
            .child(div().flex_1())
            .when(!whole_only, |d| {
                d.child(small_icon_button("merge-prev", Icon::ChevronUp, color(c::TEXT_MUTED)).tooltip(tooltip("Previous conflict", None)).on_click(cx.listener(|this, _, _, cx| this.jump(-1, cx))))
                    .child(small_icon_button("merge-next", Icon::ChevronDown, color(c::TEXT_MUTED)).tooltip(tooltip("Next conflict", None)).on_click(cx.listener(|this, _, _, cx| this.jump(1, cx))))
            })
            .child(button("merge-yours", format!("Accept {left_label}"), false, !self.busy).on_click(cx.listener(|this, _, _, cx| this.accept(true, cx))))
            .child(button("merge-theirs", format!("Accept {right_label}"), false, !self.busy).on_click(cx.listener(|this, _, _, cx| this.accept(false, cx))))
            .when(!whole_only, |d| d.child(button("merge-apply", if self.busy { "Applying…".into() } else { "Apply".into() }, true, can_apply).on_click(cx.listener(|this, _, _, cx| this.apply(cx)))))
            .child(small_icon_button("merge-close", Icon::Close, color(c::TEXT_MUTED)).tooltip(tooltip("Close (Esc)", None)).on_click(cx.listener(|_, _, _, cx| cx.emit(MergeEvent::Close))));
        let column_title = |t: String| div().flex_1().pl(px(NUMBER_W)).text_color(color(c::TEXT_DIM)).child(t);
        let titles = div()
            .flex()
            .flex_none()
            .h(px(28.))
            .items_center()
            .border_b_1()
            .border_color(color(c::BORDER))
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_SMALL))
            .child(column_title(left_label.to_string()))
            .child(div().w(px(GUTTER_W)))
            .child(column_title("Result".into()))
            .child(div().w(px(GUTTER_W)))
            .child(column_title(right_label.to_string()));
        let body = match (&self.data, &self.error) {
            (_, Some(err)) => div().flex_1().flex().items_center().justify_center().font_family(theme::fonts().ui).text_color(color(c::RED)).child(err.clone()).into_any_element(),
            (None, None) => div().flex_1().flex().items_center().justify_center().font_family(theme::fonts().ui).text_color(color(c::TEXT_DIM)).child("Loading…").into_any_element(),
            (Some(_), None) if whole_only => div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .font_family(theme::fonts().ui)
                .text_color(color(c::TEXT_MUTED))
                .child(status.0.clone())
                .child(div().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(format!(
                    "Accept {left_label} or Accept {right_label} above; taking the side without the file deletes it."
                )))
                .into_any_element(),
            (Some(data), None) => {
                let data = data.clone();
                let rows = Arc::new(self.rows());
                let picks = self.picks.clone();
                let scroll_x = self.scroll_x;
                uniform_list("merge-rows", rows.len(), cx.processor(move |_, range: Range<usize>, _, cx| {
                    range
                        .map(|ix| {
                            let row = rows[ix];
                            let chunk = &data.chunks[row.chunk];
                            let pick = picks.get(row.chunk).copied().flatten();
                            let conflict = chunk.kind == ChunkKind::Conflict;
                            let tint = |t: u32, a: f32| Some(color_a(t, a));
                            let pad = tint(c::TEXT_FAINT, 0.07);
                            let (left_bg, mid_bg, right_bg) = match chunk.kind {
                                ChunkKind::Stable => (None, None, None),
                                ChunkKind::Ours => (tint(c::GIT_MODIFIED, 0.14), tint(c::GIT_MODIFIED, 0.14), None),
                                ChunkKind::Theirs => (None, tint(c::GIT_MODIFIED, 0.14), tint(c::GIT_MODIFIED, 0.14)),
                                ChunkKind::Same => (tint(c::GIT_MODIFIED, 0.14), tint(c::GIT_MODIFIED, 0.14), tint(c::GIT_MODIFIED, 0.14)),
                                ChunkKind::Conflict if pick.is_none() => (tint(c::RED, 0.16), tint(c::RED, 0.08), tint(c::RED, 0.16)),
                                ChunkKind::Conflict => (tint(c::RED, 0.07), tint(c::GIT_ADDED, 0.16), tint(c::RED, 0.07)),
                            };
                            let changed = chunk.kind != ChunkKind::Stable;
                            let bg = |line: bool, bg: Option<gpui::Hsla>| if line { bg } else if changed { pad } else { None };
                            let mid_side = row.mid.map(|(src, _)| match src {
                                Src::Ours => &data.ours,
                                Src::Theirs => &data.theirs,
                                Src::Base => &data.base,
                            });
                            let chunk_ix = row.chunk;
                            let left_gutter = div().flex_none().w(px(GUTTER_W)).h_full().flex().items_center().justify_center().when(conflict && row.first, |d| {
                                d.child(arrow(("merge-take-left", chunk_ix), "»", "Take this side").on_click(cx.listener(move |this, _, _, cx| this.take_left(chunk_ix, cx))))
                            });
                            let right_gutter = div().flex_none().w(px(GUTTER_W)).h_full().flex().items_center().justify_center().when(conflict && row.first, |d| {
                                d.child(arrow(("merge-take-right", chunk_ix), "«", "Take this side").on_click(cx.listener(move |this, _, _, cx| this.take_right(chunk_ix, cx))))
                            });
                            // Undo a choice from the result's first row.
                            let reset = (conflict && row.first && pick.is_some()).then(|| {
                                div()
                                    .id(("merge-reset", chunk_ix))
                                    .px(px(4.))
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .text_color(color(c::TEXT_MUTED))
                                    .hover(|s| s.bg(color(c::HOVER)).text_color(color(c::TEXT)))
                                    .child("↺")
                                    .tooltip(tooltip("Undo the choice", None))
                                    .on_click(cx.listener(move |this, _, _, cx| this.set_pick(chunk_ix, None, cx)))
                                    .into_any_element()
                            });
                            div()
                                .id(ix)
                                .flex()
                                .w_full()
                                .h(px(ROW_H))
                                .child(cell(Some(&data.ours), row.left, row.left, bg(row.left.is_some(), left_bg), scroll_x, None))
                                .child(left_gutter)
                                .child(cell(mid_side, row.mid.map(|(_, l)| l), row.mid_no, bg(row.mid.is_some(), mid_bg).or(if conflict && pick.is_none() { mid_bg } else { None }), scroll_x, reset))
                                .child(right_gutter)
                                .child(cell(Some(&data.theirs), row.right, row.right, bg(row.right.is_some(), right_bg), scroll_x, None))
                        })
                        .collect()
                }))
                .track_scroll(self.scroll.clone())
                .flex_1()
                .into_any_element()
            }
        };
        div()
            .id("merge-view")
            .key_context("MergeView")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .font_family(theme::fonts().code)
            .text_size(px(theme::code_size()))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .child(header)
            .child(titles)
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_lines_follow_the_picks() {
        let chunk = Chunk { kind: ChunkKind::Conflict, base: 0..1, ours: 0..1, theirs: 0..2 };
        assert!(MergeView::result_lines(&chunk, None).is_empty());
        assert_eq!(MergeView::result_lines(&chunk, Some(Pick::Theirs)), [(Src::Theirs, 0), (Src::Theirs, 1)]);
        assert_eq!(MergeView::result_lines(&chunk, Some(Pick::OursThenTheirs)), [(Src::Ours, 0), (Src::Theirs, 0), (Src::Theirs, 1)]);
    }
}
