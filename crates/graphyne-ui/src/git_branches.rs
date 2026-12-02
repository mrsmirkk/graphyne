//! The branch popup (the branch name in the title bar or the Git tab): Pull, Push, Fetch, New
//! Branch, then every local and remote branch: click to switch, the bin deletes a local one.
//! Typing filters the branches; ↑ / ↓ and Enter work as in Search Everywhere.

use crate::assets::Icon;
use crate::components::{icon, tooltip};
use crate::panels::{GitOp, GitPanel};
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, ScrollHandle, SharedString, Subscription, Window, div, px};
use graphyne_git::BranchInfo;

pub enum BranchesEvent {
    Dismiss,
    /// Compare this branch with the current one.
    Compare(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Action {
    Pull,
    Push,
    Fetch,
    NewBranch,
}

#[derive(Clone, PartialEq, Debug)]
enum Row {
    Action(Action),
    Header(&'static str),
    Branch(usize),
    /// Remote branches left out of the list (type to find them).
    More(usize),
}

impl Row {
    fn selectable(&self) -> bool {
        matches!(self, Row::Action(_) | Row::Branch(_))
    }
}

/// Remote branches listed while nothing is typed (VS Code's repository has thousands).
const MAX_REMOTE: usize = 300;

pub struct BranchesPopup {
    git: Entity<GitPanel>,
    input: Entity<TextInput>,
    branches: Vec<BranchInfo>,
    loaded: bool,
    selected: usize,
    /// The field holds a new branch's name instead of the filter.
    creating: bool,
    scroll: ScrollHandle,
    /// The panel was running a Git command at the last look: when it stops, the list reloads.
    was_busy: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<BranchesEvent> for BranchesPopup {}

impl Focusable for BranchesPopup {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl BranchesPopup {
    pub fn new(git: Entity<GitPanel>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new("Filter branches", cx));
        let subs = vec![
            cx.subscribe(&input, |this, _, ev, cx| match ev {
                TextInputEvent::Changed(_) => {
                    if !this.creating {
                        this.selected = this.first_selectable(cx);
                    }
                    cx.notify();
                }
                TextInputEvent::Submit => this.submit(cx),
                TextInputEvent::Cancel => {
                    if this.creating {
                        this.stop_creating(cx);
                    } else {
                        cx.emit(BranchesEvent::Dismiss);
                    }
                }
                TextInputEvent::Up => this.move_selection(-1, cx),
                TextInputEvent::Down => this.move_selection(1, cx),
            }),
            cx.observe(&git, |this, git, cx| {
                let busy = git.read(cx).op.is_some();
                if this.was_busy && !busy {
                    this.load(cx);
                }
                this.was_busy = busy;
                cx.notify();
            }),
        ];
        let was_busy = git.read(cx).op.is_some();
        let mut popup = Self { git, input, branches: Vec::new(), loaded: false, selected: 0, creating: false, scroll: ScrollHandle::new(), was_busy, _subs: subs };
        popup.load(cx);
        popup
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.git.read(cx).info.as_ref().map(|i| i.root.clone()) else {
            self.loaded = true;
            return;
        };
        cx.spawn(async move |this, cx| {
            let branches = cx.background_spawn(async move { graphyne_git::branches(&root).unwrap_or_default() }).await;
            this.update(cx, |this, cx| {
                this.branches = branches;
                this.loaded = true;
                this.selected = this.selected.min(this.rows(cx).len().saturating_sub(1));
                if !this.rows(cx).get(this.selected).is_some_and(Row::selectable) {
                    this.selected = this.first_selectable(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let mut rows = Vec::new();
        if self.creating {
            return rows;
        }
        let query = self.input.read(cx).text().trim().to_lowercase();
        if query.is_empty() {
            if self.git.read(cx).info.as_ref().is_some_and(|i| i.remote.is_some()) {
                rows.extend([Row::Action(Action::Pull), Row::Action(Action::Push), Row::Action(Action::Fetch)]);
            }
            rows.push(Row::Action(Action::NewBranch));
        }
        let matches = |b: &BranchInfo| query.is_empty() || b.name.to_lowercase().contains(&query);
        let local: Vec<usize> = self.branches.iter().enumerate().filter(|(_, b)| !b.remote && matches(b)).map(|(i, _)| i).collect();
        let remote: Vec<usize> = self.branches.iter().enumerate().filter(|(_, b)| b.remote && matches(b)).map(|(i, _)| i).collect();
        if !local.is_empty() {
            rows.push(Row::Header("Local"));
            rows.extend(local.into_iter().map(Row::Branch));
        }
        if !remote.is_empty() {
            rows.push(Row::Header("Remote"));
            let more = remote.len().saturating_sub(MAX_REMOTE);
            rows.extend(remote.into_iter().take(MAX_REMOTE).map(Row::Branch));
            if more > 0 {
                rows.push(Row::More(more));
            }
        }
        rows
    }

    fn first_selectable(&self, cx: &App) -> usize {
        self.rows(cx).iter().position(Row::selectable).unwrap_or(0)
    }

    fn move_selection(&mut self, step: isize, cx: &mut Context<Self>) {
        let rows = self.rows(cx);
        let mut ix = self.selected as isize;
        loop {
            ix += step;
            if ix < 0 || ix as usize >= rows.len() {
                return;
            }
            if rows[ix as usize].selectable() {
                break;
            }
        }
        self.selected = ix as usize;
        self.scroll.scroll_to_item(self.selected);
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.creating {
            let name = self.input.read(cx).text().trim().to_string();
            if !name.is_empty() {
                self.git.update(cx, |g, cx| g.run_op(GitOp::NewBranch(name), cx));
                cx.emit(BranchesEvent::Dismiss);
            }
            return;
        }
        if let Some(row) = self.rows(cx).get(self.selected).cloned() {
            self.activate(row, cx);
        }
    }

    fn activate(&mut self, row: Row, cx: &mut Context<Self>) {
        let op = match row {
            Row::Action(Action::Pull) => GitOp::Pull,
            Row::Action(Action::Push) => GitOp::Push,
            Row::Action(Action::Fetch) => GitOp::Fetch,
            Row::Action(Action::NewBranch) => {
                self.creating = true;
                self.input.update(cx, |i, cx| {
                    i.set_text("", cx);
                    i.set_placeholder("New branch name, then Enter", cx);
                });
                cx.notify();
                return;
            }
            Row::Branch(ix) => {
                let Some(b) = self.branches.get(ix) else { return };
                if b.current {
                    cx.emit(BranchesEvent::Dismiss);
                    return;
                }
                GitOp::Switch { name: b.name.clone(), remote: b.remote }
            }
            Row::Header(_) | Row::More(_) => return,
        };
        self.git.update(cx, |g, cx| g.run_op(op, cx));
        cx.emit(BranchesEvent::Dismiss);
    }

    fn stop_creating(&mut self, cx: &mut Context<Self>) {
        self.creating = false;
        self.input.update(cx, |i, cx| {
            i.set_text("", cx);
            i.set_placeholder("Filter branches", cx);
        });
        self.selected = self.first_selectable(cx);
        cx.notify();
    }

    fn delete(&mut self, name: String, force: bool, cx: &mut Context<Self>) {
        self.git.update(cx, |g, cx| g.run_op(GitOp::DeleteBranch { name, force }, cx));
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &Context<Self>) -> gpui::AnyElement {
        let git = self.git.read(cx);
        let info = git.info.clone();
        let is_sel = ix == self.selected;
        let line = |id: SharedString| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(10.))
                .rounded(px(6.))
                .cursor_pointer()
                .when(is_sel, |d| d.bg(color(c::ACCENT_SOFT)))
                .when(!is_sel, |d| d.hover(|s| s.bg(color(c::HOVER))))
        };
        let counts = |ahead: usize, behind: usize| {
            div()
                .flex()
                .gap(px(6.))
                .text_size(px(11.5))
                .text_color(color(c::ACCENT))
                .when(ahead > 0, |d| d.child(format!("↑{ahead}")))
                .when(behind > 0, |d| d.child(format!("↓{behind}")))
        };
        let dim = |text: String| div().text_size(px(11.5)).text_color(color(c::TEXT_DIM)).whitespace_nowrap().child(text);
        match row {
            Row::Header(label) => div()
                .px(px(10.))
                .pt(px(8.))
                .pb(px(2.))
                .text_size(px(11.))
                .text_color(color(c::TEXT_FAINT))
                .child(label.to_uppercase())
                .into_any_element(),
            Row::More(n) => div().px(px(10.)).py(px(6.)).text_size(px(11.5)).text_color(color(c::TEXT_DIM)).child(format!("{n} more remote branches: type to find them")).into_any_element(),
            Row::Action(action) => {
                let (ic, label, detail): (Icon, &str, Option<String>) = match action {
                    Action::Pull => (Icon::ArrowDown, "Pull", crate::keymap::shortcut("git_pull", cx)),
                    Action::Push => (Icon::ArrowUp, "Push", info.as_ref().and_then(|i| i.upstream.is_none().then(|| format!("to {} (first time)", i.remote.clone().unwrap_or_default())))),
                    Action::Fetch => (Icon::Refresh, "Fetch", Some("see what's new, change nothing".into())),
                    Action::NewBranch => (Icon::Plus, "New Branch…", Some(format!("from {}", git.branch.clone().unwrap_or_default()))),
                };
                let (ahead, behind) = info.as_ref().map(|i| (i.ahead, i.behind)).unwrap_or((0, 0));
                let action = *action;
                line(SharedString::from(format!("branch-action-{ix}")))
                    .child(icon(ic, 14., color(c::TEXT_MUTED)))
                    .child(div().flex_1().text_color(color(c::TEXT)).child(label))
                    .when(action == Action::Pull && behind > 0, |d| d.child(counts(0, behind)))
                    .when(action == Action::Push && ahead > 0, |d| d.child(counts(ahead, 0)))
                    .when_some(detail, |d, t| d.child(dim(t)))
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(Row::Action(action), cx)))
                    .into_any_element()
            }
            Row::Branch(bix) => {
                let Some(b) = self.branches.get(*bix).cloned() else { return div().into_any_element() };
                let row = row.clone();
                let deletable = !b.remote && !b.current;
                let name = b.name.clone();
                let compare_name = b.name.clone();
                line(SharedString::from(format!("branch-{ix}")))
                    .child(if b.current { icon(Icon::Check, 14., color(c::ACCENT)) } else { icon(Icon::Branch, 14., color(c::TEXT_FAINT)) })
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_hidden()
                            .text_ellipsis()
                            .whitespace_nowrap()
                            .text_color(color(c::TEXT))
                            .when(b.current, |d| d.font_weight(gpui::FontWeight::MEDIUM))
                            .child(b.name.clone()),
                    )
                    .child(counts(b.ahead, b.behind))
                    .when(!b.current, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("branch-compare-{ix}")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(20.))
                                .rounded(px(4.))
                                .hover(|s| s.bg(color(c::HOVER)))
                                .child(icon(Icon::Compare, 12., color(c::TEXT_FAINT)))
                                .tooltip(tooltip("Compare with Current", None))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.emit(BranchesEvent::Compare(compare_name.clone()));
                                })),
                        )
                    })
                    .when(deletable, |d| {
                        d.child(
                            div()
                                .id(SharedString::from(format!("branch-delete-{ix}")))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(20.))
                                .rounded(px(4.))
                                .hover(|s| s.bg(color_a(c::RED, 0.15)))
                                .child(icon(Icon::Trash, 12., color(c::TEXT_FAINT)))
                                .tooltip(tooltip("Delete Branch", None))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete(name.clone(), false, cx);
                                })),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.activate(row.clone(), cx)))
                    .into_any_element()
            }
        }
    }
}

impl Render for BranchesPopup {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let cx: &Context<Self> = cx;
        let rows = self.rows(cx);
        let git = self.git.read(cx);
        let busy = git.op.clone();
        let confirm = git.confirm_delete.clone();
        let branch_name = git.branch.clone().unwrap_or_default();
        let mut list = div().id("branch-list").flex().flex_col().flex_1().min_h(px(0.)).overflow_y_scroll().track_scroll(&self.scroll).p(px(5.));
        for (ix, row) in rows.iter().enumerate() {
            list = list.child(self.render_row(ix, row, cx));
        }
        if self.loaded && rows.iter().all(|r| !matches!(r, Row::Branch(_))) && !self.creating {
            list = list.child(div().px(px(10.)).py(px(6.)).text_color(color(c::TEXT_DIM)).child("No branches match"));
        }
        div()
            .id("branches-popup")
            .occlude()
            .key_context("BranchesPopup")
            .w(px(440.))
            .max_h(px(480.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_TEXT))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(BranchesEvent::Dismiss)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(34.))
                    .m(px(6.))
                    .mb(px(0.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .bg(color(c::CANVAS))
                    .border_1()
                    .border_color(if self.creating { color(c::ACCENT) } else { color(c::BORDER) })
                    .child(icon(if self.creating { Icon::Plus } else { Icon::Search }, 13., color(c::TEXT_DIM)))
                    .child(div().flex_1().child(self.input.clone())),
            )
            .when_some(busy, |d, op| d.child(div().px(px(14.)).pt(px(8.)).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_MUTED)).child(op)))
            .when_some(confirm, |d, name| {
                let force_name = name.clone();
                d.child(
                    div()
                        .m(px(6.))
                        .mb(px(0.))
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .rounded(px(6.))
                        .bg(color_a(c::RED, 0.06))
                        .border_1()
                        .border_color(color_a(c::RED, 0.3))
                        .text_size(px(theme::UI_SMALL))
                        .child(div().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child(format!("{name} isn't merged")))
                        .child(div().text_color(color(c::TEXT_MUTED)).child("Some of its commits are on no other branch: deleting it loses them."))
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("branch-force-delete")
                                        .px(px(12.))
                                        .h(px(26.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .bg(color(c::RED))
                                        .text_color(color(0xFFFFFF))
                                        .hover(|s| s.bg(color_a(c::RED, 0.85)))
                                        .child("Delete anyway")
                                        .on_click(cx.listener(move |this, _, _, cx| this.delete(force_name.clone(), true, cx))),
                                )
                                .child(
                                    div()
                                        .id("branch-keep")
                                        .px(px(12.))
                                        .h(px(26.))
                                        .flex()
                                        .items_center()
                                        .rounded(px(6.))
                                        .cursor_pointer()
                                        .border_1()
                                        .border_color(color(c::POPUP_BORDER))
                                        .hover(|s| s.bg(color(c::HOVER)))
                                        .child("Keep it")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.git.update(cx, |g, cx| {
                                                g.confirm_delete = None;
                                                cx.notify();
                                            });
                                        })),
                                ),
                        ),
                )
            })
            .when(!self.loaded, |d| d.child(div().px(px(14.)).py(px(10.)).text_color(color(c::TEXT_DIM)).child("Loading branches…")))
            .when(self.creating, |d| {
                d.child(div().px(px(14.)).py(px(10.)).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(format!(
                    "Starts at the current commit of {branch_name} and is switched to. Esc to go back."
                )))
            })
            .child(list)
    }
}
