//! `.http` files in the editor: completion of `{{variables}}`, methods, headers and their
//! values. What the caret is in the middle of comes from its line's kind, told apart by the
//! rules requests are sent by (`graphyne_core::http_client`).

use super::{Completion, CompletionEntry, Editor, Selection};
use gpui::Context;
use graphyne_core::LanguageId;
use graphyne_core::fuzzy::fuzzy_filter;
use graphyne_core::http_client::{self as http, Classifier, Completing, LineKind};

/// How far up the caret's request's `###` line is looked for.
const MAX_LOOKBACK: usize = 5_000;

// LSP completion kinds: the badges of the list.
const KIND_VARIABLE: u8 = 6;
const KIND_PROPERTY: u8 = 10;
const KIND_KEYWORD: u8 = 14;
const KIND_VALUE: u8 = 20;

impl Editor {
    /// The kind of line `row` and its text.
    fn http_line(&self, row: usize) -> (LineKind, String) {
        let top = (row.saturating_sub(MAX_LOOKBACK)..=row).rev().find(|&i| self.buffer.line_prefix(i, 16).trim_start().starts_with("###")).unwrap_or(row.saturating_sub(MAX_LOOKBACK));
        let mut classifier = Classifier::default();
        for i in top..row {
            classifier.next(&self.buffer.line_prefix(i, 1_024));
        }
        let line = self.buffer.line_text(row);
        (classifier.next(&line), line)
    }

    /// The completion list for the caret in a `.http` file. `false`: nothing of the file's
    /// own here (the usual words of the file are offered instead).
    pub(super) fn http_completion(&mut self, explicit: bool, cx: &mut Context<Self>) -> bool {
        if self.language != LanguageId::Http || !self.carets.is_empty() || !self.sel.range().is_empty() {
            return false;
        }
        let pos = self.sel.head;
        let (row, col) = self.buffer.row_col(pos);
        let (kind, line) = self.http_line(row);
        let before: String = line.chars().take(col).collect();
        let Some((what, start)) = http::completing(kind, &before) else { return false };
        let prefix = &before[start..];
        if prefix.is_empty() && !explicit && what != Completing::Variable {
            self.completion = None;
            cx.notify();
            return true;
        }
        // (label, detail, text put in, badge)
        let candidates: Vec<(String, Option<String>, String, u8)> = match &what {
            Completing::Variable => self
                .http_variables
                .iter()
                .map(|(name, from)| {
                    // `$env.` goes on with the name of the system's variable.
                    let insert = if name.ends_with('.') { name.clone() } else { format!("{name}}}}}") };
                    (name.clone(), Some(from.clone()), insert, KIND_VARIABLE)
                })
                .collect(),
            // Methods by their start only: a URL typed in place of one isn't a method.
            Completing::Method => http::methods()
                .iter()
                .filter(|m| m.len() > prefix.len() && m.starts_with(&prefix.to_ascii_uppercase()))
                .map(|m| (m.to_string(), None, format!("{m} "), KIND_KEYWORD))
                .collect(),
            Completing::HeaderName => http::HEADER_NAMES.iter().map(|h| (h.to_string(), None, format!("{h}: "), KIND_PROPERTY)).collect(),
            Completing::HeaderValue(header) => http::header_values(header).iter().map(|v| (v.trim_end().to_string(), None, v.to_string(), KIND_VALUE)).collect(),
        };
        let labels: Vec<&str> = candidates.iter().map(|c| c.0.as_str()).collect();
        // What starts with the typed text first, in the list's own order (POST before PUT,
        // application/json first); then the other matches.
        let lower = prefix.to_lowercase();
        let mut matches = fuzzy_filter(&labels, prefix, 50, false);
        matches.sort_by_key(|m| match labels[m.index].to_lowercase().starts_with(&lower) {
            true => (0, m.index),
            false => (1, 0),
        });
        let items: Vec<CompletionEntry> = matches
            .into_iter()
            .map(|m| {
                let (label, detail, insert, kind) = candidates[m.index].clone();
                CompletionEntry { label, indices: m.indices, detail, kind, lsp: None, insert: Some(insert) }
            })
            .collect();
        let word_start = self.buffer.line_to_char(row) + before[..start].chars().count();
        self.completion = (!items.is_empty()).then_some(Completion { word_start, items, selected: 0 });
        cx.notify();
        true
    }

    /// `{{` (which the auto-pairs make `{{}}`) and `$` after it open the variables.
    pub(super) fn http_char_typed(&mut self, ch: char, cx: &mut Context<Self>) {
        if self.language != LanguageId::Http {
            return;
        }
        let pos = self.sel.head;
        let typed_braces = ch == '{' && pos >= 2 && self.buffer.slice_to_string(pos - 2..pos) == "{{";
        if typed_braces || (ch == '$' && self.completion.is_none()) {
            self.http_completion(true, cx);
        }
    }

    /// Put in a `.http` completion: over the rest of the word at the caret, and over the
    /// `}}` / `:` / space that is already there.
    pub(super) fn accept_http_completion(&mut self, insert: String, word_start: usize, cx: &mut Context<Self>) {
        let rope = self.buffer.rope();
        let len = rope.len_chars();
        let mut end = self.sel.head;
        while end < len && {
            let c = rope.char(end);
            c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '$' | '/')
        } {
            end += 1;
        }
        let next = |n: usize| self.buffer.slice_to_string(end..(end + n).min(len));
        let mut insert = insert;
        if insert.ends_with("}}") && next(2) == "}}" {
            end += 2;
        } else if insert.ends_with(": ") && next(1) == ":" {
            insert.truncate(insert.len() - 2);
        } else if insert.ends_with(' ') && next(1) == " " {
            insert.pop();
        }
        let caret = word_start + insert.chars().count();
        self.replace(word_start..end, &insert, Selection::caret(caret), cx);
    }
}

impl Editor {
    /// Look at the variables again (an environment file was saved).
    pub fn refresh_http(&mut self, cx: &mut Context<Self>) {
        if self.language == LanguageId::Http {
            self.schedule_analysis(std::time::Duration::ZERO, cx);
        }
    }
}
