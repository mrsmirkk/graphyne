//! More than one caret: Alt+J selects the next occurrence of the selection (the word at the
//! caret first), Alt+Shift+J drops the last one, Ctrl+Alt+Shift+J selects them all, Alt+click
//! adds a caret (on a caret, removes it). Typing, Backspace / Delete and Left / Right / Home / End act on every caret,
//! as one undo step; anything else (a click, Up / Down, Paste, Esc) goes back to one caret.

use super::*;

#[derive(Clone, Copy)]
pub(super) enum CaretMove {
    Left,
    Right,
    Home,
    End,
}

/// The positions of carets after `edits` (sorted by start, not overlapping) replace their
/// ranges: each caret ends after its own replacement.
pub(crate) fn carets_after(edits: &[(Range<usize>, usize)]) -> Vec<usize> {
    let mut shift: isize = 0;
    edits
        .iter()
        .map(|(r, new_len)| {
            let caret = (r.start as isize + shift) as usize + new_len;
            shift += *new_len as isize - r.len() as isize;
            caret
        })
        .collect()
}

/// Byte ranges of `needle` in `text`; whole words only when the needle is one word.
pub(crate) fn occurrences(text: &str, needle: &str) -> Vec<Range<usize>> {
    if needle.is_empty() {
        return Vec::new();
    }
    let whole_word = needle.chars().all(is_word_char);
    let pattern = if whole_word { format!(r"\b{}\b", regex::escape(needle)) } else { regex::escape(needle) };
    regex::Regex::new(&pattern).map(|re| re.find_iter(text).map(|m| m.range()).collect()).unwrap_or_default()
}

impl Editor {
    /// Every selection, the primary one last-added: (selection, is primary), by position.
    fn all_selections(&self) -> Vec<(Selection, bool)> {
        let mut all: Vec<(Selection, bool)> = self.carets.iter().map(|s| (*s, false)).collect();
        all.push((self.sel, true));
        all.sort_by_key(|(s, _)| s.range().start);
        all
    }

    /// Set the selections back, merging carets that met.
    fn set_selections(&mut self, mut all: Vec<(Selection, bool)>, cx: &mut Context<Self>) {
        all.sort_by_key(|(s, _)| s.range().start);
        let mut merged: Vec<(Selection, bool)> = Vec::with_capacity(all.len());
        for (s, primary) in all {
            match merged.last_mut() {
                Some((last, p)) if last.range() == s.range() || last.range().end > s.range().start => *p |= primary,
                _ => merged.push((s, primary)),
            }
        }
        let primary = merged.iter().position(|(_, p)| *p).unwrap_or(merged.len() - 1);
        self.sel = merged[primary].0;
        self.carets = merged.into_iter().enumerate().filter(|(i, _)| *i != primary).map(|(_, (s, _))| s).collect();
        self.autoscroll = true;
        self.pause_blink(cx);
        cx.notify();
    }

    /// The same text in place of every selection.
    pub(super) fn multi_insert(&mut self, text: &str, cx: &mut Context<Self>) {
        let all = self.all_selections();
        let n = text.chars().count();
        let edits: Vec<(Range<usize>, usize)> = all.iter().map(|(s, _)| (s.range(), n)).collect();
        let after = carets_after(&edits);
        let primary = all.iter().position(|(_, p)| *p).unwrap_or(0);
        self.completion = None;
        let typing = n == 1 && text != "\n";
        self.apply_edits(edits.iter().map(|(r, _)| (r.clone(), text.to_string())).collect(), Selection::caret(after[primary]), typing, cx);
        let next = after.into_iter().zip(all).map(|(c, (_, p))| (Selection::caret(c), p)).collect();
        self.set_selections(next, cx);
    }

    /// Backspace (`back`) or Delete at every caret (or of every selection).
    pub(super) fn multi_delete(&mut self, back: bool, cx: &mut Context<Self>) {
        let len = self.buffer.len_chars();
        let all = self.all_selections();
        let ranges: Vec<Range<usize>> = all
            .iter()
            .map(|(s, _)| {
                let r = s.range();
                match (r.is_empty(), back) {
                    (false, _) => r,
                    (true, true) => r.start.saturating_sub(1)..r.start,
                    (true, false) => r.start..(r.start + 1).min(len),
                }
            })
            .collect();
        let edits: Vec<(Range<usize>, usize)> = ranges.iter().map(|r| (r.clone(), 0)).collect();
        let after = carets_after(&edits);
        let primary = all.iter().position(|(_, p)| *p).unwrap_or(0);
        let batch: Vec<(Range<usize>, String)> = ranges.iter().filter(|r| !r.is_empty()).map(|r| (r.clone(), String::new())).collect();
        if !batch.is_empty() {
            self.apply_batch(batch, Selection::caret(after[primary]), cx);
        }
        let next = after.into_iter().zip(all).map(|(c, (_, p))| (Selection::caret(c), p)).collect();
        self.set_selections(next, cx);
    }

    pub(super) fn multi_move(&mut self, how: CaretMove, cx: &mut Context<Self>) {
        let len = self.buffer.len_chars();
        let next = self
            .all_selections()
            .into_iter()
            .map(|(s, p)| {
                let r = s.range();
                let row = self.buffer.char_to_line(s.head);
                let pos = match how {
                    CaretMove::Left if !r.is_empty() => r.start,
                    CaretMove::Right if !r.is_empty() => r.end,
                    CaretMove::Left => r.start.saturating_sub(1),
                    CaretMove::Right => (r.end + 1).min(len),
                    CaretMove::Home => self.buffer.line_to_char(row) + self.buffer.indentation(row).chars().count(),
                    CaretMove::End => self.buffer.char_at(row, usize::MAX),
                };
                (Selection::caret(pos), p)
            })
            .collect();
        self.set_selections(next, cx);
    }

    /// Alt+J.
    pub(super) fn select_next_occurrence(&mut self, _: &SelectNextOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        if self.sel.is_empty() {
            let w = self.buffer.word_range_at(self.sel.head);
            if !w.is_empty() {
                self.sel = Selection::new(w.start, w.end);
                cx.notify();
            }
            return;
        }
        let needle = self.buffer.slice_to_string(self.sel.range());
        let text = self.buffer.rope().to_string();
        let rope = self.buffer.rope();
        let found: Vec<Range<usize>> = occurrences(&text, &needle).into_iter().map(|r| rope.byte_to_char(r.start)..rope.byte_to_char(r.end)).collect();
        let taken: Vec<Range<usize>> = self.all_selections().iter().map(|(s, _)| s.range()).collect();
        let last_end = self.sel.range().end;
        // The next one after the newest selection, wrapping around.
        let pick = found.iter().find(|r| r.start >= last_end && !taken.contains(r)).or_else(|| found.iter().find(|r| !taken.contains(r))).cloned();
        let Some(r) = pick else {
            cx.emit(EditorEvent::Notify(format!("No more occurrences of {needle}")));
            return;
        };
        self.carets.push(self.sel);
        self.sel = Selection::new(r.start, r.end);
        self.autoscroll = true;
        cx.notify();
    }

    /// Alt+Shift+J: the newest occurrence is dropped.
    pub(super) fn unselect_occurrence(&mut self, _: &UnselectOccurrence, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(prev) = self.carets.pop() {
            self.sel = prev;
            self.autoscroll = true;
            cx.notify();
        }
    }

    /// Ctrl+Alt+Shift+J: every occurrence of the selection (or of the word at the caret).
    pub(super) fn select_all_occurrences(&mut self, _: &SelectAllOccurrences, _: &mut Window, cx: &mut Context<Self>) {
        let range = if self.sel.is_empty() { self.buffer.word_range_at(self.sel.head) } else { self.sel.range() };
        if range.is_empty() {
            return;
        }
        let needle = self.buffer.slice_to_string(range.clone());
        let text = self.buffer.rope().to_string();
        let rope = self.buffer.rope();
        let all: Vec<(Selection, bool)> = occurrences(&text, &needle)
            .into_iter()
            .map(|r| {
                let r = rope.byte_to_char(r.start)..rope.byte_to_char(r.end);
                (Selection::new(r.start, r.end), r == range)
            })
            .collect();
        if all.is_empty() {
            return;
        }
        let count = all.len();
        self.set_selections(all, cx);
        cx.emit(EditorEvent::Notify(format!("{count} occurrence{} of {needle} selected", if count == 1 { "" } else { "s" })));
    }

    /// Alt+click: one more caret, or one less when it lands on a caret (not the last one).
    pub(super) fn add_caret(&mut self, pos: usize, cx: &mut Context<Self>) {
        let mut all = self.all_selections();
        if all.len() > 1 {
            if let Some(i) = all.iter().position(|(s, _)| s.is_empty() && s.head == pos) {
                all.remove(i);
                self.set_selections(all, cx);
                return;
            }
        }
        for s in all.iter_mut() {
            s.1 = false;
        }
        all.push((Selection::caret(pos), true));
        self.set_selections(all, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caret_positions_after_edits() {
        // "ab|cd|ef" with carets at 2 and 4, typing "XY" at both.
        assert_eq!(carets_after(&[(2..2, 2), (4..4, 2)]), vec![4, 8]);
        // Backspace at 2 and 4.
        assert_eq!(carets_after(&[(1..2, 0), (3..4, 0)]), vec![1, 2]);
        // Selections "bc" and "ef" replaced by one char.
        assert_eq!(carets_after(&[(1..3, 1), (4..6, 1)]), vec![2, 4]);
    }

    #[test]
    fn words_match_whole() {
        assert_eq!(occurrences("item items item_x item", "item").len(), 2);
        assert_eq!(occurrences("a.b a.b", "a.b").len(), 2);
    }
}
