//! Interactive rebase: the commits from one up to HEAD, oldest first. Each is kept, given a
//! new message, squashed or fixed up into the one above it, or dropped, and they can be moved
//! up and down. Rebase hands the list to `git rebase -i`
//! ([`graphyne_git::cli::interactive_rebase`]).

use crate::assets::Icon;
use crate::components::{icon, small_icon_button, tooltip};
use crate::history_view::when;
use crate::text_input::{TextInput, TextInputEvent};
use crate::theme::{self, c, color, color_a};
use gpui::prelude::*;
use gpui::{App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Subscription, Window, div, px, relative};
use graphyne_git::cli::{RebaseAction, RebaseCommit, RebaseRange, RebaseStep};
use std::path::PathBuf;

pub enum RebaseEvent {
    Close,
    Run { base: Option<String>, steps: Vec<RebaseStep> },
}

struct Row {
    commit: RebaseCommit,
    action: RebaseAction,
    /// The new first line of a Reword.
    subject: String,
}

impl Row {
    /// The message after its first line: a Reword keeps it.
    fn body(&self) -> &str {
        self.commit.message.split_once('\n').map(|(_, b)| b.trim_matches('\n')).unwrap_or("")
    }

    fn new_message(&self) -> String {
        let body = self.body().trim_end();
        if body.is_empty() { self.subject.trim().to_string() } else { format!("{}\n\n{body}", self.subject.trim()) }
    }
}

pub struct RebaseView {
    from: String,
    /// Where the commits go back onto, the branch, where it's pushed (its commits are `rows`).
    range: Option<RebaseRange>,
    rows: Vec<Row>,
    /// The commits' ids in their order before any move.
    original: Vec<String>,
    error: Option<String>,
    selected: usize,
    subject: Entity<TextInput>,
    focus_handle: FocusHandle,
    _sub: Subscription,
}

impl EventEmitter<RebaseEvent> for RebaseView {}

impl Focusable for RebaseView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

fn action_color(a: RebaseAction) -> u32 {
    match a {
        RebaseAction::Pick => c::TEXT_MUTED,
        RebaseAction::Reword => c::BLUE,
        RebaseAction::Squash | RebaseAction::Fixup => c::YELLOW,
        RebaseAction::Drop => c::RED,
    }
}

fn action_help(a: RebaseAction) -> &'static str {
    match a {
        RebaseAction::Pick => "Keep the commit (P)",
        RebaseAction::Reword => "Keep it with a new message (R)",
        RebaseAction::Squash => "Join it into the commit above, keeping both messages (S)",
        RebaseAction::Fixup => "Join it into the commit above, dropping its own message (F)",
        RebaseAction::Drop => "Leave the commit out (D)",
    }
}

impl RebaseView {
    /// The commits from `from` up to HEAD of the repository in `root`.
    pub fn new(root: PathBuf, from: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let id = from.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { graphyne_git::cli::rebase_range(&root, &id) }).await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(mut range) => {
                        let commits = std::mem::take(&mut range.commits);
                        this.original = commits.iter().map(|c| c.entry.id.clone()).collect();
                        this.rows = commits.into_iter().map(|commit| Row { subject: commit.entry.summary.clone(), commit, action: RebaseAction::Pick }).collect();
                        this.range = Some(range);
                    }
                    Err(e) => this.error = Some(format!("{e:#}")),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        let subject = cx.new(|cx| TextInput::new("The new first line of the message", cx));
        let sub = cx.subscribe_in(&subject, window, |this, _, ev, window, cx| match ev {
            TextInputEvent::Changed(text) => {
                if let Some(row) = this.rows.get_mut(this.selected).filter(|r| r.action == RebaseAction::Reword) {
                    row.subject = text.clone();
                    cx.notify();
                }
            }
            TextInputEvent::Submit | TextInputEvent::Cancel => window.focus(&this.focus_handle),
            _ => {}
        });
        Self { from, range: None, rows: Vec::new(), original: Vec::new(), error: None, selected: 0, subject, focus_handle: cx.focus_handle(), _sub: sub }
    }

    fn select(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(ix) else { return };
        let reword = (row.action == RebaseAction::Reword).then(|| row.subject.clone());
        self.selected = ix;
        if let Some(text) = reword {
            self.subject.update(cx, |i, cx| i.set_text(text, cx));
        }
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn set_action(&mut self, ix: usize, action: RebaseAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get_mut(ix) else { return };
        row.action = action;
        let text = row.subject.clone();
        self.selected = ix;
        if action == RebaseAction::Reword {
            self.subject.update(cx, |i, cx| {
                i.set_text(text, cx);
                i.select_all_text(cx);
            });
            window.focus(&self.subject.focus_handle(cx));
        } else {
            window.focus(&self.focus_handle);
        }
        cx.notify();
    }

    /// Move the `ix`th commit one place up (`-1`) or down (`1`).
    fn move_row(&mut self, ix: usize, by: isize, cx: &mut Context<Self>) {
        let to = ix as isize + by;
        if to < 0 || to as usize >= self.rows.len() {
            return;
        }
        self.rows.swap(ix, to as usize);
        self.selected = to as usize;
        cx.notify();
    }

    fn reordered(&self) -> bool {
        self.rows.iter().map(|r| &r.commit.entry.id).ne(self.original.iter())
    }

    fn changed(&self) -> bool {
        self.reordered() || self.rows.iter().any(|r| r.action != RebaseAction::Pick)
    }

    /// What would stop the rebase, said before it starts.
    fn problem(&self) -> Option<String> {
        match self.rows.iter().find(|r| r.action != RebaseAction::Drop) {
            None if !self.rows.is_empty() => return Some("Every commit is dropped: keep at least one".into()),
            Some(r) if matches!(r.action, RebaseAction::Squash | RebaseAction::Fixup) => {
                return Some(format!("{} can't be squashed: no kept commit is above it", r.commit.entry.short_id));
            }
            _ => {}
        }
        self.rows.iter().find(|r| r.action == RebaseAction::Reword && r.subject.trim().is_empty()).map(|r| format!("Type the new message of {}", r.commit.entry.short_id))
    }

    /// "1 squashed · 1 reworded · order changed".
    fn summary(&self) -> String {
        let count = |a: &[RebaseAction]| self.rows.iter().filter(|r| a.contains(&r.action)).count();
        let mut parts: Vec<String> = [(count(&[RebaseAction::Squash, RebaseAction::Fixup]), "squashed"), (count(&[RebaseAction::Reword]), "reworded"), (count(&[RebaseAction::Drop]), "dropped")]
            .into_iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, what)| format!("{n} {what}"))
            .collect();
        if self.reordered() {
            parts.push("order changed".into());
        }
        if parts.is_empty() { "Nothing changed yet".into() } else { parts.join(" · ") }
    }

    fn run(&mut self, cx: &mut Context<Self>) {
        if !self.changed() || self.problem().is_some() {
            return;
        }
        let Some(range) = &self.range else { return };
        let steps = self.rows.iter().map(|r| RebaseStep { id: r.commit.entry.id.clone(), action: r.action, message: if r.action == RebaseAction::Reword { r.new_message() } else { String::new() } }).collect();
        cx.emit(RebaseEvent::Run { base: range.base.clone(), steps });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Typing a new message: the field has the keys.
        if self.subject.focus_handle(cx).is_focused(window) {
            return;
        }
        let m = &event.keystroke.modifiers;
        let count = self.rows.len();
        match event.keystroke.key.as_str() {
            "escape" => cx.emit(RebaseEvent::Close),
            "enter" if m.control => self.run(cx),
            "up" if m.alt => self.move_row(self.selected, -1, cx),
            "down" if m.alt => self.move_row(self.selected, 1, cx),
            "up" if count > 0 => self.select(self.selected.saturating_sub(1), window, cx),
            "down" if count > 0 => self.select((self.selected + 1).min(count - 1), window, cx),
            key if !m.control && !m.alt && !m.shift && !m.platform => {
                let action = match key {
                    "p" => RebaseAction::Pick,
                    "r" => RebaseAction::Reword,
                    "s" => RebaseAction::Squash,
                    "f" => RebaseAction::Fixup,
                    "d" => RebaseAction::Drop,
                    _ => return,
                };
                self.set_action(self.selected, action, window, cx);
            }
            _ => {}
        }
    }

    fn render_row(&self, ix: usize, row: &Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.selected == ix;
        let joined = matches!(row.action, RebaseAction::Squash | RebaseAction::Fixup);
        let dropped = row.action == RebaseAction::Drop;
        let chips = div().flex().flex_none().gap(px(2.)).p(px(2.)).rounded(px(6.)).bg(color(c::CANVAS)).children(RebaseAction::ALL.into_iter().map(|a| {
            let on = row.action == a;
            div()
                .id(("rebase-action", ix * 8 + a as usize))
                .h(px(20.))
                .px(px(7.))
                .flex()
                .items_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(11.))
                .when(on, |d| d.bg(color_a(action_color(a), 0.2)).text_color(color(if a == RebaseAction::Pick { c::TEXT } else { action_color(a) })))
                .when(!on, |d| d.text_color(color(c::TEXT_DIM)).hover(|s| s.text_color(color(c::TEXT)).bg(color(c::HOVER))))
                .tooltip(tooltip(action_help(a), None))
                .on_click(cx.listener(move |this, _, window, cx| {
                    // Not the row's click as well: it would take the focus from the message field.
                    cx.stop_propagation();
                    this.set_action(ix, a, window, cx);
                }))
                .child(a.label())
        }));
        let text = if row.action == RebaseAction::Reword { row.subject.clone() } else { row.commit.entry.summary.clone() };
        div()
            .id(("rebase-row", ix))
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .px(px(8.))
            .rounded(px(6.))
            .cursor_pointer()
            .when(selected, |d| d.bg(color(c::ACCENT_SOFT)))
            .when(!selected, |d| d.hover(|s| s.bg(color(c::HOVER))))
            .on_click(cx.listener(move |this, _, window, cx| this.select(ix, window, cx)))
            .child(chips)
            .child(div().flex_none().w(px(14.)).text_color(color(c::YELLOW)).when(joined, |d| d.child("↳")))
            .child(div().flex_none().w(px(58.)).font_family(theme::fonts().code).text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(row.commit.entry.short_id.clone()))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(px(theme::UI_TEXT))
                    .text_color(color(if dropped {
                        c::TEXT_FAINT
                    } else if joined {
                        c::TEXT_MUTED
                    } else {
                        c::TEXT
                    }))
                    .when(dropped, |d| d.line_through())
                    .child(text),
            )
            .child(div().flex_none().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(format!("{} · {}", row.commit.entry.author, when(row.commit.entry.time))))
            .child(
                // The move buttons show on the picked row; the place is kept on the others.
                div().flex().flex_none().gap(px(2.)).w(px(46.)).when(selected, |d| {
                    d.child(small_icon_button(("rebase-up", ix), Icon::ChevronUp, color(c::TEXT_MUTED)).tooltip(tooltip("Move Up (Alt+Up)", None)).on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.move_row(ix, -1, cx);
                    })))
                        .child(small_icon_button(("rebase-down", ix), Icon::ChevronDown, color(c::TEXT_MUTED)).tooltip(tooltip("Move Down (Alt+Down)", None)).on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.move_row(ix, 1, cx);
                        })))
                }),
            )
    }
}

impl Render for RebaseView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let short: String = self.from.chars().take(7).collect();
        let what = match &self.range {
            Some(r) => format!("{} · {} commit{} from {short}", r.branch, self.rows.len(), if self.rows.len() == 1 { "" } else { "s" }),
            None if self.error.is_none() => "Loading…".into(),
            None => String::new(),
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
            .child(icon(Icon::Pencil, 15., color(c::TEXT_MUTED)))
            .child(div().flex_none().text_color(color(c::TEXT)).font_weight(gpui::FontWeight::MEDIUM).child("Interactive Rebase"))
            .child(div().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_size(px(theme::UI_SMALL)).text_color(color(c::TEXT_DIM)).child(what))
            .child(div().flex_1())
            .child(small_icon_button("rebase-close", Icon::Close, color(c::TEXT_MUTED)).tooltip(tooltip("Close (Esc)", None)).on_click(cx.listener(|_, _, _, cx| cx.emit(RebaseEvent::Close))));

        let pushed = self.range.as_ref().map(|r| r.pushed_to.clone()).unwrap_or_default();
        let notes = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(4.))
            .px(px(14.))
            .pt(px(10.))
            .pb(px(6.))
            .text_size(px(theme::UI_SMALL))
            .when(!pushed.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .text_color(color(c::ORANGE))
                        .child(icon(Icon::Warning, 13., color(c::ORANGE)))
                        .child(format!("Some of these commits are on {} already: after rewriting them a plain push is rejected (git push --force-with-lease replaces them there)", pushed.join(", "))),
                )
            })
            .when(self.error.is_none(), |d| d.child(div().text_color(color(c::TEXT_DIM)).child("Oldest at the top. Squash and Fixup join a commit into the one above it. Keys: P R S F D, Alt+Up / Alt+Down to move.")));

        let mut list = div().flex().flex_col().p(px(6.));
        if let Some(e) = &self.error {
            list = list.child(div().p(px(8.)).text_color(color(c::RED)).child(e.clone()));
        }
        for (ix, row) in self.rows.iter().enumerate() {
            list = list.child(self.render_row(ix, row, cx));
        }

        let reword = self.rows.get(self.selected).filter(|r| r.action == RebaseAction::Reword).map(|r| (r.commit.entry.short_id.clone(), !r.body().trim().is_empty()));
        let editor = reword.map(|(short, body)| {
            div()
                .flex()
                .flex_col()
                .flex_none()
                .gap(px(6.))
                .px(px(14.))
                .py(px(10.))
                .border_t_1()
                .border_color(color(c::BORDER))
                .text_size(px(theme::UI_SMALL))
                .child(div().text_color(color(c::TEXT_MUTED)).child(format!("New message of {short}{}", if body { " (the lines after the first stay)" } else { "" })))
                .child(div().flex().items_center().h(px(28.)).px(px(8.)).rounded(px(5.)).bg(color(c::CANVAS)).border_1().border_color(color(c::BORDER)).child(self.subject.clone()))
        });

        let problem = self.problem();
        let ready = self.changed() && problem.is_none() && self.range.is_some();
        let button = |id: &'static str, label: &'static str, primary: bool, enabled: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(28.))
                .px(px(14.))
                .rounded(px(6.))
                .border_1()
                .text_size(px(theme::UI_SMALL))
                .when(primary && enabled, |d| d.cursor_pointer().bg(color(c::ACCENT)).border_color(color(c::ACCENT)).text_color(color(0xFFFFFF)).hover(|s| s.bg(color(0x5294F7))))
                .when(primary && !enabled, |d| d.bg(color_a(c::ACCENT, 0.35)).border_color(color_a(c::ACCENT, 0.0)).text_color(color_a(0xFFFFFF, 0.5)))
                .when(!primary, |d| d.cursor_pointer().border_color(color(c::POPUP_BORDER)).text_color(color(c::TEXT)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
        };
        let footer = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(52.))
            .px(px(14.))
            .border_t_1()
            .border_color(color(c::BORDER))
            .text_size(px(theme::UI_SMALL))
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_color(color(if problem.is_some() { c::RED } else { c::TEXT_MUTED }))
                    .child(problem.unwrap_or_else(|| self.summary())),
            )
            .child(button("rebase-cancel", "Cancel", false, true).on_click(cx.listener(|_, _, _, cx| cx.emit(RebaseEvent::Close))))
            .child(button("rebase-run", "Rebase", true, ready).tooltip(tooltip("Rewrite the commits as listed (Ctrl+Enter)", None)).on_click(cx.listener(|this, _, _, cx| this.run(cx))));

        div()
            .id("rebase")
            .key_context("Rebase")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .font_family(theme::fonts().ui)
            .child(header)
            .child(notes)
            .child(div().id("rebase-list").flex_1().min_h(px(0.)).overflow_y_scroll().child(list))
            .children(editor)
            .child(footer)
    }
}

/// How big the window is over the workspace: at most this, less in a small window.
pub fn sized(view: Entity<RebaseView>) -> impl IntoElement {
    div()
        .w(px(900.))
        .max_w(relative(1.))
        .h(px(600.))
        .max_h(relative(1.))
        .rounded(px(10.))
        .overflow_hidden()
        .bg(color(c::ISLAND))
        .border_1()
        .border_color(color(c::POPUP_BORDER))
        .shadow_lg()
        .child(view)
}
