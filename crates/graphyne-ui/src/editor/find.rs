//! Find and replace in the current file: Ctrl+F opens a bar at the top right of the editor
//! (Ctrl+H with the replace row). Every match is highlighted, the current one stronger;
//! Enter / F3 go to the next, Shift+Enter / Shift+F3 to the previous, Esc closes.

use super::*;
use gpui::{Div, Subscription};

/// More matches than this are not collected (the count says "10000+").
const MAX_MATCHES: usize = 10_000;

pub(super) struct FindBar {
    pub query: Entity<TextInput>,
    pub replacement: Entity<TextInput>,
    pub show_replace: bool,
    pub case: bool,
    pub word: bool,
    pub regex: bool,
    /// Char ranges in document order.
    pub matches: Arc<Vec<Range<usize>>>,
    pub current: Option<usize>,
    /// The query isn't a valid regular expression.
    pub error: Option<String>,
    _subs: Vec<Subscription>,
}

/// The search as a regex: the literal query (escaped) unless `regex`, whole words when
/// `word`, case-insensitive unless `case`.
pub(crate) fn build_matcher(query: &str, case: bool, word: bool, regex: bool) -> Result<regex::Regex, String> {
    let pattern = if regex { query.to_string() } else { regex::escape(query) };
    let pattern = if word { format!(r"\b(?:{pattern})\b") } else { pattern };
    regex::RegexBuilder::new(&pattern).case_insensitive(!case).multi_line(true).build().map_err(|e| {
        // The first line says what's wrong; the rest repeats the pattern with a caret.
        e.to_string().lines().rev().find(|l| l.starts_with("error:")).unwrap_or("invalid regular expression").trim_start_matches("error: ").to_string()
    })
}

/// Byte ranges of the (non-empty) matches of `matcher` in `text`, at most `limit`.
pub(crate) fn find_all(text: &str, matcher: &regex::Regex, limit: usize) -> Vec<Range<usize>> {
    matcher.find_iter(text).filter(|m| !m.is_empty()).take(limit).map(|m| m.range()).collect()
}

/// What replaces the match at `range` of `text`: `$1`, `${name}` expand in regex mode.
pub(crate) fn replacement_for(text: &str, range: Range<usize>, matcher: &regex::Regex, replacement: &str, regex: bool) -> String {
    if !regex {
        return replacement.to_string();
    }
    match matcher.captures_at(text, range.start).filter(|c| c.get(0).is_some_and(|m| m.start() == range.start)) {
        Some(caps) => {
            let mut out = String::new();
            caps.expand(replacement, &mut out);
            out
        }
        None => replacement.to_string(),
    }
}

impl Editor {
    /// Replace in Files on an open file: matches found on disk as (line, column, old text,
    /// new text), made here as one undo step (the caller saves). A match no longer where it
    /// was is left alone. Returns how many were replaced.
    pub fn replace_found(&mut self, edits: &[(usize, usize, String, String)], cx: &mut Context<Self>) -> usize {
        let len = self.buffer.len_chars();
        let mut batch: Vec<(Range<usize>, String)> = Vec::new();
        for (line, col, old, new) in edits {
            if *line >= self.buffer.len_lines() {
                continue;
            }
            let old = old.replace("\r\n", "\n");
            let start = self.buffer.line_to_char(*line) + col;
            let end = start + old.chars().count();
            if end > len || self.buffer.slice_to_string(start..end) != old || batch.iter().any(|(r, _)| r.start < end && start < r.end) {
                continue;
            }
            batch.push((start..end, new.replace("\r\n", "\n")));
        }
        let n = batch.len();
        if n > 0 {
            let sel = self.sel;
            self.apply_batch(batch, sel, cx);
        }
        n
    }

    /// Ctrl+F: open the bar (the selected text, if on one line, becomes the query) or go back
    /// to its field.
    pub(super) fn find(&mut self, _: &Find, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(false, window, cx);
    }

    /// Ctrl+H: the bar with the replace row.
    pub(super) fn find_replace(&mut self, _: &FindReplace, window: &mut Window, cx: &mut Context<Self>) {
        self.open_find(true, window, cx);
    }

    fn open_find(&mut self, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let selected = {
            let r = self.sel.range();
            let text = self.buffer.slice_to_string(r.clone());
            Some(text).filter(|t| !t.is_empty() && !t.contains('\n'))
        };
        if self.find_bar.is_none() {
            let query = cx.new(|cx| TextInput::new("Find", cx));
            let replacement = cx.new(|cx| TextInput::new("Replace with", cx));
            let mut subs = Vec::new();
            subs.push(cx.subscribe_in(&query, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
                TextInputEvent::Changed(_) => this.refresh_find(true, cx),
                TextInputEvent::Submit => this.step_find(1, window, cx),
                TextInputEvent::Cancel => this.close_find(window, cx),
                TextInputEvent::Down => this.step_find(1, window, cx),
                TextInputEvent::Up => this.step_find(-1, window, cx),
            }));
            subs.push(cx.subscribe_in(&replacement, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
                TextInputEvent::Submit => this.replace_current(window, cx),
                TextInputEvent::Cancel => this.close_find(window, cx),
                _ => {}
            }));
            self.find_bar = Some(FindBar {
                query,
                replacement,
                show_replace: replace,
                case: false,
                word: false,
                regex: false,
                matches: Arc::new(Vec::new()),
                current: None,
                error: None,
                _subs: subs,
            });
        }
        let Some(bar) = self.find_bar.as_mut() else { return };
        bar.show_replace |= replace;
        let query = bar.query.clone();
        if let Some(text) = selected {
            query.update(cx, |q, cx| q.set_text(text, cx));
        }
        query.update(cx, |q, cx| q.select_all_text(cx));
        window.focus(&query.focus_handle(cx));
        self.refresh_find(true, cx);
    }

    /// Search again (the query, an option or the text changed). `jump`: make the first match
    /// at or after the caret the current one and show it.
    pub(super) fn refresh_find(&mut self, jump: bool, cx: &mut Context<Self>) {
        let Some(bar) = self.find_bar.as_mut() else { return };
        let query = bar.query.read(cx).text().to_string();
        bar.error = None;
        if query.is_empty() {
            bar.matches = Arc::new(Vec::new());
            bar.current = None;
            cx.notify();
            return;
        }
        let matcher = match build_matcher(&query, bar.case, bar.word, bar.regex) {
            Ok(m) => m,
            Err(e) => {
                bar.error = Some(e);
                bar.matches = Arc::new(Vec::new());
                bar.current = None;
                cx.notify();
                return;
            }
        };
        let text = self.buffer.rope().to_string();
        let rope = self.buffer.rope();
        let matches: Vec<Range<usize>> = find_all(&text, &matcher, MAX_MATCHES).into_iter().map(|r| rope.byte_to_char(r.start)..rope.byte_to_char(r.end)).collect();
        let caret = self.sel.range().start;
        let current = if matches.is_empty() {
            None
        } else if jump {
            Some(matches.iter().position(|m| m.start >= caret).unwrap_or(0))
        } else {
            // Edits elsewhere keep the current match where it was.
            bar.current.map(|c| c.min(matches.len() - 1))
        };
        bar.matches = Arc::new(matches);
        bar.current = current;
        if jump {
            if let Some(m) = current.and_then(|i| bar.matches.get(i)).cloned() {
                self.show_match(m, cx);
            }
        }
        cx.notify();
    }

    /// Select a match and scroll to it (keeping focus where it is: in the bar while typing).
    fn show_match(&mut self, m: Range<usize>, cx: &mut Context<Self>) {
        self.sel = Selection::new(m.start, m.end);
        self.goal_col = None;
        self.autoscroll = true;
        self.center_on_cursor = !self.caret_on_screen();
        cx.notify();
    }

    fn caret_on_screen(&self) -> bool {
        let Some(layout) = self.layout.as_ref() else { return false };
        let row = self.buffer.char_to_line(self.sel.head);
        layout.rows.iter().any(|r| matches!(&r.kind, RowKind::Line { row: rr, .. } if *rr == row))
    }

    /// The next (`dir` 1) or previous (-1) match, wrapping around.
    pub(super) fn step_find(&mut self, dir: isize, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find_bar.as_mut() else { return };
        let n = bar.matches.len();
        if n == 0 {
            return;
        }
        // From the caret when it moved away from the current match.
        let caret = self.sel.range();
        let on_current = bar.current.and_then(|i| bar.matches.get(i)).is_some_and(|m| *m == caret);
        let next = match (bar.current, on_current) {
            (Some(i), true) => (i as isize + dir).rem_euclid(n as isize) as usize,
            _ if dir > 0 => bar.matches.iter().position(|m| m.start >= caret.end).unwrap_or(0),
            _ => bar.matches.iter().rposition(|m| m.end <= caret.start).unwrap_or(n - 1),
        };
        bar.current = Some(next);
        let m = bar.matches[next].clone();
        self.show_match(m, cx);
    }

    pub(super) fn find_next(&mut self, _: &FindNext, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_bar.is_none() {
            return self.open_find(false, window, cx);
        }
        self.step_find(1, window, cx);
    }

    pub(super) fn find_previous(&mut self, _: &FindPrevious, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_bar.is_none() {
            return self.open_find(false, window, cx);
        }
        self.step_find(-1, window, cx);
    }

    pub(super) fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find_bar.take().is_some() {
            window.focus(&self.focus_handle);
            cx.notify();
        }
    }

    fn toggle_find_option(&mut self, option: fn(&mut FindBar) -> &mut bool, cx: &mut Context<Self>) {
        if let Some(bar) = self.find_bar.as_mut() {
            let flag = option(bar);
            *flag = !*flag;
            self.refresh_find(true, cx);
        }
    }

    /// Replace the current match (when the selection is on it) and go to the next one.
    pub(super) fn replace_current(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bar) = self.find_bar.as_ref() else { return };
        let Some(m) = bar.current.and_then(|i| bar.matches.get(i)).cloned() else { return };
        if self.sel.range() != m {
            // First press: show the match that will be replaced.
            return self.step_find(1, window, cx);
        }
        let query = bar.query.read(cx).text().to_string();
        let replacement = bar.replacement.read(cx).text().to_string();
        let Ok(matcher) = build_matcher(&query, bar.case, bar.word, bar.regex) else { return };
        let text = self.buffer.rope().to_string();
        let rope = self.buffer.rope();
        let bytes = rope.char_to_byte(m.start)..rope.char_to_byte(m.end);
        let new = replacement_for(&text, bytes, &matcher, &replacement, bar.regex);
        let end = m.start + new.chars().count();
        self.replace(m, &new, Selection::caret(end), cx);
        self.refresh_find(false, cx);
        // On to the first match after the replacement.
        if let Some(bar) = self.find_bar.as_mut() {
            if let Some(next) = bar.matches.iter().position(|r| r.start >= end).or((!bar.matches.is_empty()).then_some(0)) {
                bar.current = Some(next);
                let m = bar.matches[next].clone();
                self.show_match(m, cx);
            }
        }
    }

    /// Replace every match, as one undo step.
    pub(super) fn replace_all(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = self.find_bar.as_ref() else { return };
        if bar.matches.is_empty() {
            return;
        }
        let query = bar.query.read(cx).text().to_string();
        let replacement = bar.replacement.read(cx).text().to_string();
        let Ok(matcher) = build_matcher(&query, bar.case, bar.word, bar.regex) else { return };
        let text = self.buffer.rope().to_string();
        let rope = self.buffer.rope();
        let edits: Vec<(Range<usize>, String)> = bar
            .matches
            .iter()
            .map(|m| {
                let bytes = rope.char_to_byte(m.start)..rope.char_to_byte(m.end);
                (m.clone(), replacement_for(&text, bytes, &matcher, &replacement, bar.regex))
            })
            .collect();
        let count = edits.len();
        let caret = Selection::caret(edits[0].0.start);
        self.apply_batch(edits, caret, cx);
        self.refresh_find(false, cx);
        cx.emit(EditorEvent::Notify(format!("Replaced {count} occurrence{}", if count == 1 { "" } else { "s" })));
    }

    /// Visible matches for painting: (range, is the current one).
    pub(super) fn find_matches_in(&self, visible: Range<usize>) -> Vec<(Range<usize>, bool)> {
        let Some(bar) = self.find_bar.as_ref() else { return Vec::new() };
        let first = bar.matches.partition_point(|m| m.end <= visible.start);
        bar.matches[first..]
            .iter()
            .enumerate()
            .take_while(|(_, m)| m.start < visible.end)
            .map(|(i, m)| (m.clone(), bar.current == Some(first + i)))
            .collect()
    }

    pub(super) fn render_find_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let bar = self.find_bar.as_ref()?;
        let entity = cx.entity();
        let toggle = |id: &'static str, label: &'static str, tip: &'static str, on: bool, option: fn(&mut FindBar) -> &mut bool| {
            let entity = entity.clone();
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .h(px(22.))
                .min_w(px(24.))
                .px(px(4.))
                .rounded(px(4.))
                .cursor_pointer()
                .font_family(theme::fonts().code)
                .text_size(px(12.))
                .when(on, |d| d.bg(color(c::ACCENT_SOFT)).text_color(color(c::TEXT)))
                .when(!on, |d| d.text_color(color(c::TEXT_DIM)).hover(|s| s.bg(color(c::HOVER))))
                .child(label)
                .tooltip(crate::components::tooltip(tip, None))
                .on_click(move |_, _, cx| entity.update(cx, |e, cx| e.toggle_find_option(option, cx)))
        };
        let button = |id: &'static str, label: &'static str, tip: &'static str, action: fn(&mut Editor, &mut Window, &mut Context<Editor>)| {
            let entity = entity.clone();
            div()
                .id(id)
                .flex()
                .items_center()
                .h(px(22.))
                .px(px(6.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(color(c::TEXT_MUTED))
                .hover(|s| s.bg(color(c::HOVER)).text_color(color(c::TEXT)))
                .child(label)
                .tooltip(crate::components::tooltip(tip, None))
                .on_click(move |_, window, cx| entity.update(cx, |e, cx| action(e, window, cx)))
        };
        let field = |input: Entity<TextInput>, error: bool| {
            div()
                .flex_1()
                .h(px(26.))
                .px(px(8.))
                .flex()
                .items_center()
                .rounded(px(5.))
                .bg(color(c::ISLAND))
                .border_1()
                .border_color(color(if error { c::RED } else { c::POPUP_BORDER }))
                .font_family(theme::fonts().code)
                .child(input)
        };
        let count: SharedString = match (&bar.error, bar.matches.len(), bar.current) {
            (Some(_), _, _) => "Invalid".into(),
            (None, 0, _) if bar.query.read(cx).text().is_empty() => "".into(),
            (None, 0, _) => "No results".into(),
            (None, n, Some(i)) => format!("{}/{}{}", i + 1, n, if n >= MAX_MATCHES { "+" } else { "" }).into(),
            (None, n, None) => format!("{n}").into(),
        };
        let no_results = bar.error.is_some() || (bar.matches.is_empty() && !bar.query.read(cx).text().is_empty());
        let expander = {
            let entity = entity.clone();
            div()
                .id("find-expand")
                .flex()
                .items_center()
                .justify_center()
                .w(px(18.))
                .h(px(26.))
                .rounded(px(4.))
                .cursor_pointer()
                .hover(|s| s.bg(color(c::HOVER)))
                .child(icon(if bar.show_replace { Icon::ChevronDown } else { Icon::ChevronRight }, 12., color(c::TEXT_DIM)))
                .tooltip(crate::components::command_tooltip("Toggle Replace", "replace"))
                .on_click(move |_, _, cx| {
                    entity.update(cx, |e, cx| {
                        if let Some(bar) = e.find_bar.as_mut() {
                            bar.show_replace = !bar.show_replace;
                            cx.notify();
                        }
                    })
                })
        };
        Some(
            div()
                .absolute()
                // Left of the problems badge in the editor's top right corner.
                .top(px(6.))
                .right(px(72.))
                .w(px(460.))
                .occlude()
                .key_context("FindBar")
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_action(cx.listener(|e, _: &FindPrevious, window, cx| e.step_find(-1, window, cx)))
                .on_action(cx.listener(|e, _: &FindNext, window, cx| e.step_find(1, window, cx)))
                .on_action(cx.listener(|e, _: &FindReplace, _, cx| {
                    if let Some(bar) = e.find_bar.as_mut() {
                        bar.show_replace = true;
                        cx.notify();
                    }
                }))
                .p(px(6.))
                .flex()
                .gap(px(4.))
                .bg(color(c::POPUP))
                .border_1()
                .border_color(color(c::POPUP_BORDER))
                .rounded(px(8.))
                .shadow_lg()
                .font_family(theme::fonts().ui)
                .text_size(px(theme::UI_SMALL))
                .text_color(color(c::TEXT))
                .child(expander)
                .child(
                    shield_editor(div())
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.))
                                .child(field(bar.query.clone(), no_results))
                                .child(toggle("find-case", "Aa", "Match Case", bar.case, |b| &mut b.case))
                                .child(toggle("find-word", "W", "Whole Words", bar.word, |b| &mut b.word))
                                .child(toggle("find-regex", ".*", "Regular Expression", bar.regex, |b| &mut b.regex))
                                .child(div().w(px(64.)).text_color(color(if no_results { c::RED } else { c::TEXT_DIM })).child(count))
                                .child(button("find-prev", "↑", "Previous Match (Shift+Enter, Shift+F3)", |e, w, cx| e.step_find(-1, w, cx)))
                                .child(button("find-next", "↓", "Next Match (Enter, F3)", |e, w, cx| e.step_find(1, w, cx)))
                                .child(button("find-close", "✕", "Close (Esc)", |e, w, cx| e.close_find(w, cx))),
                        )
                        .when(bar.show_replace, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(4.))
                                    .child(field(bar.replacement.clone(), false))
                                    .child(button("find-replace", "Replace", "Replace this match and go to the next (Enter)", |e, w, cx| e.replace_current(w, cx)))
                                    .child(button("find-replace-all", "All", "Replace All", |e, _, cx| e.replace_all(cx))),
                            )
                        }),
                ),
        )
    }
}

/// Keys that a text field doesn't use and the editor around it would act on (Tab, Ctrl+Z,
/// Ctrl+D…): inside a popup field they must not change the file.
pub(super) fn shield_editor(d: Div) -> Div {
    fn stop<A: gpui::Action>(d: Div) -> Div {
        d.on_action(|_: &A, _, _| {})
    }
    let d = stop::<Tab>(d);
    let d = stop::<Outdent>(d);
    let d = stop::<Newline>(d);
    let d = stop::<NewlineBelow>(d);
    let d = stop::<Undo>(d);
    let d = stop::<Redo>(d);
    let d = stop::<DuplicateLine>(d);
    let d = stop::<DeleteLine>(d);
    let d = stop::<DeleteWordRight>(d);
    let d = stop::<MoveLineUp>(d);
    let d = stop::<MoveLineDown>(d);
    let d = stop::<ToggleComment>(d);
    let d = stop::<ExtendSelection>(d);
    let d = stop::<ShrinkSelection>(d);
    let d = stop::<ShowCompletions>(d);
    let d = stop::<SelectUp>(d);
    let d = stop::<SelectDown>(d);
    stop::<PageUp>(stop::<PageDown>(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found<'a>(text: &'a str, q: &str, case: bool, word: bool, regex: bool) -> Vec<&'a str> {
        let m = build_matcher(q, case, word, regex).unwrap();
        find_all(text, &m, 100).into_iter().map(|r| &text[r]).collect()
    }

    #[test]
    fn matching_options() {
        let text = "Total total TOTAL subtotal (total)";
        assert_eq!(found(text, "total", false, false, false).len(), 5);
        assert_eq!(found(text, "total", true, false, false).len(), 3);
        assert_eq!(found(text, "total", false, true, false).len(), 4);
        assert_eq!(found(text, "t.tal", false, false, false).len(), 0);
        assert_eq!(found(text, "t.tal", false, false, true).len(), 5);
        assert_eq!(found("a(b) a(b)", "a(b)", false, false, false), vec!["a(b)", "a(b)"]);
        assert!(build_matcher("(", false, false, true).is_err());
        assert_eq!(found("Привет привет", "ПРИВЕТ", false, false, false).len(), 2);
    }

    #[test]
    fn replacement_expands_groups_in_regex_mode() {
        let text = "let x = 1; let y = 2;";
        let m = build_matcher(r"let (\w+)", true, false, true).unwrap();
        let r = find_all(text, &m, 10);
        assert_eq!(replacement_for(text, r[1].clone(), &m, "const $1", true), "const y");
        assert_eq!(replacement_for(text, r[0].clone(), &m, "const $1", false), "const $1");
    }
}
