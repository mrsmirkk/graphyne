//! Go to Line (Ctrl+G), Rename (Shift+F6), Find Usages (Alt+F7) and Reformat Code
//! (Ctrl+Alt+L). Rename, Find Usages and Reformat go through the language server; without
//! one, Rename and Find Usages work on the open file.

use super::find::shield_editor;
use super::*;
use gpui::Subscription;
use graphyne_lsp::convert::{char_to_position, path_key, path_to_uri};
use graphyne_lsp::lsp_types;
use graphyne_lsp::model;
use serde_json::json;
use std::path::Path;

pub(super) enum PromptKind {
    GoToLine,
    Rename { word: Range<usize> },
}

/// A one-field popup: the line to go to, the new name.
pub(super) struct Prompt {
    pub kind: PromptKind,
    pub input: Entity<TextInput>,
    pub anchor: Point<Pixels>,
    pub error: Option<String>,
    _sub: Subscription,
}

#[derive(Clone, Debug)]
pub(super) struct Usage {
    pub path: PathBuf,
    /// 0-based line and UTF-16 column (as the language server says).
    pub line: usize,
    pub col: usize,
    pub text: String,
}

pub(super) struct UsagesPopup {
    pub anchor: Point<Pixels>,
    pub name: String,
    pub items: Vec<Usage>,
    pub selected: usize,
    /// Only the open file was searched (no language server).
    pub local: bool,
}

/// "120", "120:8" or "120,8" (1-based, as shown) → 0-based (row, column).
pub(crate) fn parse_line_col(s: &str) -> Option<(usize, usize)> {
    let s = s.trim();
    let (line, col) = match s.split_once([':', ',']) {
        Some((l, c)) => (l.trim(), c.trim()),
        None => (s, ""),
    };
    let line: usize = line.parse().ok().filter(|n| *n >= 1)?;
    let col: usize = if col.is_empty() { 1 } else { col.parse().ok().filter(|n| *n >= 1)? };
    Some((line - 1, col - 1))
}

/// Whole-word occurrences of `word` in `text` as byte ranges.
pub(crate) fn word_occurrences(text: &str, word: &str) -> Vec<Range<usize>> {
    match regex::Regex::new(&format!(r"\b{}\b", regex::escape(word))) {
        Ok(re) => re.find_iter(text).map(|m| m.range()).collect(),
        Err(_) => Vec::new(),
    }
}

impl Editor {
    /// The identifier around `pos` (or just before it).
    fn word_range_at(&self, pos: usize) -> Option<Range<usize>> {
        let rope = self.buffer.rope();
        let len = rope.len_chars();
        let mut start = pos.min(len);
        let mut end = start;
        while start > 0 && is_word_char(rope.char(start - 1)) {
            start -= 1;
        }
        while end < len && is_word_char(rope.char(end)) {
            end += 1;
        }
        (end > start).then_some(start..end)
    }

    fn open_prompt(&mut self, kind: PromptKind, text: String, placeholder: &'static str, anchor: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let mut t = TextInput::new(placeholder, cx);
            t.set_text(text, cx);
            t.select_all_text(cx);
            t
        });
        let sub = cx.subscribe_in(&input, window, |this, _, ev: &TextInputEvent, window, cx| match ev {
            TextInputEvent::Submit => this.submit_prompt(window, cx),
            TextInputEvent::Cancel => this.close_prompt(window, cx),
            TextInputEvent::Changed(_) => {
                if let Some(p) = this.prompt.as_mut() {
                    p.error = None;
                    cx.notify();
                }
            }
            _ => {}
        });
        window.focus(&input.focus_handle(cx));
        self.prompt = Some(Prompt { kind, input, anchor, error: None, _sub: sub });
        cx.notify();
    }

    fn close_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.prompt.take().is_some() {
            window.focus(&self.focus_handle);
            cx.notify();
        }
    }

    fn submit_prompt(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(p) = self.prompt.as_ref() else { return };
        let text = p.input.read(cx).text().to_string();
        match &p.kind {
            PromptKind::GoToLine => match parse_line_col(&text) {
                Some((row, col)) => {
                    self.prompt = None;
                    let (from_row, from_col) = self.caret_row_col();
                    cx.emit(EditorEvent::Jumped(from_row, from_col));
                    self.go_to(row, col, window, cx);
                }
                None => {
                    if let Some(p) = self.prompt.as_mut() {
                        p.error = Some("Type a line, or line:column — e.g. 120 or 120:8".into());
                    }
                    cx.notify();
                }
            },
            PromptKind::Rename { word } => {
                let word = word.clone();
                let new_name = text.trim().to_string();
                if new_name.is_empty() || new_name.chars().any(char::is_whitespace) {
                    if let Some(p) = self.prompt.as_mut() {
                        p.error = Some("A name without spaces".into());
                    }
                    cx.notify();
                    return;
                }
                self.close_prompt(window, cx);
                self.rename_to(word, new_name, cx);
            }
        }
    }

    /// Ctrl+G: "line:column" (the current position, selected, to type over).
    pub(super) fn go_to_line(&mut self, _: &GoToLine, window: &mut Window, cx: &mut Context<Self>) {
        let (row, col) = self.buffer.row_col(self.sel.head);
        self.open_prompt(PromptKind::GoToLine, format!("{}:{}", row + 1, col + 1), "Line[:column]", Point::default(), window, cx);
    }

    /// Shift+F6: a new name for the identifier at the caret.
    pub(super) fn rename_symbol(&mut self, _: &RenameSymbol, window: &mut Window, cx: &mut Context<Self>) {
        let Some(word) = self.word_range_at(self.sel.head) else {
            cx.emit(EditorEvent::Notify("Put the caret on a name to rename it".into()));
            return;
        };
        let name = self.buffer.slice_to_string(word.clone());
        let anchor = self.caret_point().unwrap_or_default();
        self.open_prompt(PromptKind::Rename { word }, name, "New name", anchor, window, cx);
    }

    fn rename_to(&mut self, word: Range<usize>, new_name: String, cx: &mut Context<Self>) {
        let old = self.buffer.slice_to_string(word.clone());
        if old == new_name {
            return;
        }
        match self.lsp.client.clone().filter(|c| c.supports("renameProvider")) {
            Some(client) => {
                self.lsp_flush();
                let Some(mut params) = self.pos_params(word.start) else { return };
                params["newName"] = json!(new_name);
                cx.spawn(async move |this, cx| {
                    let result = client.request("textDocument/rename", params).await;
                    this.update(cx, |e, cx| {
                        let message = match result {
                            Ok(v) if !v.is_null() => {
                                let files = model::parse_workspace_edit(&v);
                                let edits: usize = files.iter().map(|f| f.edits.len()).sum();
                                let file_count = files.len();
                                let mut others = Vec::new();
                                for f in files {
                                    if e.is_my_path(&f.path) {
                                        e.apply_lsp_text_edits(&f.edits, cx);
                                    } else {
                                        others.push(f);
                                    }
                                }
                                if !others.is_empty() {
                                    cx.emit(EditorEvent::ApplyEdits(others));
                                }
                                format!("Renamed {old} to {new_name}: {edits} place{} in {file_count} file{}", plural(edits), plural(file_count))
                            }
                            Ok(_) => format!("The language server can't rename {old}"),
                            Err(err) => format!("Rename failed: {err:#}"),
                        };
                        cx.emit(EditorEvent::Notify(message));
                    })
                    .ok();
                })
                .detach();
            }
            None => {
                let text = self.buffer.rope().to_string();
                let rope = self.buffer.rope();
                let edits: Vec<(Range<usize>, String)> =
                    word_occurrences(&text, &old).into_iter().map(|r| (rope.byte_to_char(r.start)..rope.byte_to_char(r.end), new_name.clone())).collect();
                let n = edits.len();
                let caret = Selection::caret(word.start);
                self.apply_batch(edits, caret, cx);
                cx.emit(EditorEvent::Notify(format!(
                    "Renamed {old} to {new_name} in this file ({n} place{}): there is no language server for other files",
                    plural(n)
                )));
            }
        }
    }

    /// Alt+F7: where the identifier at the caret is used.
    pub(super) fn find_usages(&mut self, _: &FindUsages, _: &mut Window, cx: &mut Context<Self>) {
        let Some(word) = self.word_range_at(self.sel.head) else {
            cx.emit(EditorEvent::Notify("Put the caret on a name to find its usages".into()));
            return;
        };
        let name = self.buffer.slice_to_string(word.clone());
        let anchor = self.caret_point().unwrap_or_default();
        let Some(path) = self.path.clone() else { return };
        // The open file's lines come from the buffer (it may have unsaved edits).
        let own_text = self.buffer.rope().to_string();
        match self.lsp.client.clone().filter(|c| c.supports("referencesProvider")) {
            Some(client) => {
                self.lsp_flush();
                let Some(mut params) = self.pos_params(word.start) else { return };
                params["context"] = json!({ "includeDeclaration": true });
                cx.spawn(async move |this, cx| {
                    let result = client.request("textDocument/references", params).await;
                    let items = match result {
                        Ok(v) => {
                            let locations = model::parse_locations(&v);
                            cx.background_spawn(async move { usages_with_text(locations, &path, &own_text) }).await
                        }
                        Err(_) => Vec::new(),
                    };
                    this.update(cx, |e, cx| e.show_usages(name, items, anchor, false, cx)).ok();
                })
                .detach();
            }
            None => {
                let rope = self.buffer.rope();
                let items = word_occurrences(&own_text, &name)
                    .into_iter()
                    .map(|r| {
                        let c = rope.byte_to_char(r.start);
                        let p = char_to_position(rope, c);
                        let line = p.line as usize;
                        Usage { path: path.clone(), line, col: p.character as usize, text: self.buffer.line_text(line).trim().to_string() }
                    })
                    .collect();
                self.show_usages(name, items, anchor, true, cx);
            }
        }
    }

    fn show_usages(&mut self, name: String, items: Vec<Usage>, anchor: Point<Pixels>, local: bool, cx: &mut Context<Self>) {
        if items.is_empty() {
            cx.emit(EditorEvent::Notify(format!("No usages of {name} found")));
            return;
        }
        // The caret's own line first selected: the next usage is one Down away.
        let caret_line = self.buffer.char_to_line(self.sel.head);
        let selected = items.iter().position(|u| self.is_my_path(&u.path) && u.line == caret_line).unwrap_or(0);
        self.usages = Some(UsagesPopup { anchor, name, items, selected, local });
        cx.notify();
    }

    /// Arrow keys / Enter / Esc while the usages list is open (true: handled).
    pub(super) fn usages_key(&mut self, key: UsagesKey, cx: &mut Context<Self>) -> bool {
        let Some(popup) = self.usages.as_mut() else { return false };
        let n = popup.items.len();
        match key {
            UsagesKey::Up => popup.selected = popup.selected.checked_sub(1).unwrap_or(n - 1),
            UsagesKey::Down => popup.selected = (popup.selected + 1) % n,
            UsagesKey::Open => {
                let usage = popup.items[popup.selected].clone();
                self.usages = None;
                cx.emit(EditorEvent::OpenLocation(usage.path, usage.line, usage.col));
            }
            UsagesKey::Close => self.usages = None,
        }
        cx.notify();
        true
    }

    /// Ctrl+Alt+L: the language server formats the file (or the selection).
    pub(super) fn reformat_code(&mut self, _: &ReformatCode, _: &mut Window, cx: &mut Context<Self>) {
        let Some(client) = self.lsp.client.clone() else {
            cx.emit(EditorEvent::Notify(format!("Reformat Code needs a language server for {} files", self.language.name())));
            return;
        };
        let Some(path) = self.path.clone() else { return };
        let range = !self.sel.is_empty() && client.supports("documentRangeFormattingProvider");
        if !range && !client.supports("documentFormattingProvider") {
            cx.emit(EditorEvent::Notify(format!("{} can't format code", client.name)));
            return;
        }
        self.lsp_flush();
        let rope = self.buffer.rope();
        let options = json!({ "tabSize": TAB_WIDTH, "insertSpaces": true, "trimTrailingWhitespace": true, "insertFinalNewline": true });
        let (method, params) = if range {
            let r = self.sel.range();
            let lsp_range = json!({ "start": char_to_position(rope, r.start), "end": char_to_position(rope, r.end) });
            ("textDocument/rangeFormatting", json!({ "textDocument": { "uri": path_to_uri(&path) }, "range": lsp_range, "options": options }))
        } else {
            ("textDocument/formatting", json!({ "textDocument": { "uri": path_to_uri(&path) }, "options": options }))
        };
        let version = self.buffer.version();
        cx.spawn(async move |this, cx| {
            let result = client.request(method, params).await;
            this.update(cx, |e, cx| match result {
                // Typing meanwhile made the edits stale.
                Ok(_) if e.buffer.version() != version => {}
                Ok(v) => {
                    let edits = model::parse_text_edits(&v);
                    if edits.is_empty() {
                        cx.emit(EditorEvent::Notify("Already formatted".into()));
                    } else {
                        e.apply_lsp_text_edits(&edits, cx);
                    }
                }
                Err(err) => cx.emit(EditorEvent::Notify(format!("Reformat failed: {err:#}"))),
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_prompt(&self, _cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let p = self.prompt.as_ref()?;
        let (title, hint) = match &p.kind {
            PromptKind::GoToLine => ("Go to Line", "line[:column]".to_string()),
            PromptKind::Rename { .. } => (
                "Rename",
                if self.lsp.client.as_ref().is_some_and(|c| c.supports("renameProvider")) { "in every file".to_string() } else { "in this file".to_string() },
            ),
        };
        let body = shield_editor(div())
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .w(px(320.))
            .p(px(10.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .bg(color(c::POPUP))
            .border_1()
            .border_color(color(c::POPUP_BORDER))
            .rounded(px(8.))
            .shadow_lg()
            .font_family(theme::fonts().ui)
            .text_size(px(theme::UI_SMALL))
            .text_color(color(c::TEXT))
            .child(div().flex().gap(px(6.)).child(div().child(title)).child(div().text_color(color(c::TEXT_DIM)).child(hint)))
            .child(
                div()
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(5.))
                    .bg(color(c::ISLAND))
                    .border_1()
                    .border_color(color(if p.error.is_some() { c::RED } else { c::POPUP_BORDER }))
                    .font_family(theme::fonts().code)
                    .child(p.input.clone()),
            )
            .children(p.error.clone().map(|e| div().text_color(color(c::RED)).child(e)))
            .child(div().text_color(color(c::TEXT_DIM)).child("Enter — apply · Esc — cancel"));
        Some(match p.kind {
            // At the top, in the middle of the editor.
            PromptKind::GoToLine => div().absolute().top(px(6.)).left_0().right_0().flex().justify_center().child(body).into_any_element(),
            PromptKind::Rename { .. } => {
                deferred(anchored().position(p.anchor + point(px(0.), px(4.))).snap_to_window_with_margin(px(8.)).child(body)).with_priority(2).into_any_element()
            }
        })
    }

    pub(super) fn render_usages(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        let popup = self.usages.as_ref()?;
        let entity = cx.entity();
        let selected = popup.selected;
        let root = self.project_root.clone();
        let rows: Vec<(String, String)> = popup
            .items
            .iter()
            .map(|u| {
                let file = u.path.strip_prefix(&root).unwrap_or(&u.path).to_string_lossy().replace('\\', "/");
                (format!("{file}:{}", u.line + 1), u.text.clone())
            })
            .collect();
        let title = format!(
            "Usages of {} · {}{}",
            popup.name,
            popup.items.len(),
            if popup.local { " in this file (no language server)" } else { "" }
        );
        Some(
            deferred(
                anchored().position(popup.anchor + point(px(0.), px(4.))).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .occlude()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .w(px(620.))
                        .flex()
                        .flex_col()
                        .rounded(px(8.))
                        .bg(color(c::POPUP))
                        .border_1()
                        .border_color(color(c::POPUP_BORDER))
                        .shadow_lg()
                        .overflow_hidden()
                        .font_family(theme::fonts().ui)
                        .text_size(px(12.5))
                        .child(div().px(px(10.)).py(px(6.)).text_color(color(c::TEXT_DIM)).border_b_1().border_color(color(c::BORDER)).child(title))
                        .child(
                            div().id("usages-list").max_h(px(360.)).overflow_y_scroll().p(px(4.)).flex().flex_col().children(rows.into_iter().enumerate().map(
                                move |(ix, (place, text))| {
                                    let entity = entity.clone();
                                    div()
                                        .id(ix)
                                        .flex()
                                        .items_center()
                                        .gap(px(10.))
                                        .h(px(24.))
                                        .px(px(8.))
                                        .rounded(px(5.))
                                        .cursor_pointer()
                                        .when(ix == selected, |d| d.bg(color(c::ACCENT_SOFT)))
                                        .hover(|d| d.bg(color(c::HOVER)))
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |e, cx| {
                                                if let Some(p) = e.usages.as_mut() {
                                                    p.selected = ix;
                                                }
                                                e.usages_key(UsagesKey::Open, cx);
                                            })
                                        })
                                        .child(div().flex_none().w(px(200.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).child(place))
                                        .child(
                                            div()
                                                .flex_1()
                                                .whitespace_nowrap()
                                                .overflow_hidden()
                                                .text_ellipsis()
                                                .font_family(theme::fonts().code)
                                                .text_size(px(12.))
                                                .text_color(color(c::TEXT))
                                                .child(text),
                                        )
                                },
                            )),
                        )
                        .child(div().px(px(10.)).py(px(5.)).text_color(color(c::TEXT_DIM)).border_t_1().border_color(color(c::BORDER)).child("↑↓ — choose · Enter — go · Esc — close")),
                ),
            )
            .with_priority(2),
        )
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum UsagesKey {
    Up,
    Down,
    Open,
    Close,
}

fn plural(n: usize) -> &'static str {
    if n == 1 { "" } else { "s" }
}

/// Each location with its line's text: the open file from `own_text`, others read from disk
/// (once per file). Open file first, then by path and line.
fn usages_with_text(locations: Vec<(PathBuf, lsp_types::Position)>, own: &Path, own_text: &str) -> Vec<Usage> {
    let mut texts: HashMap<String, Vec<String>> = HashMap::new();
    texts.insert(path_key(own), own_text.lines().map(str::to_string).collect());
    let mut out: Vec<Usage> = locations
        .into_iter()
        .map(|(path, pos)| {
            let key = path_key(&path);
            let lines = texts.entry(key).or_insert_with(|| graphyne_core::fs_util::read_text_lossy(&path).map(|t| t.lines().map(str::to_string).collect()).unwrap_or_default());
            let text = lines.get(pos.line as usize).map(|l| l.trim().to_string()).unwrap_or_default();
            Usage { path, line: pos.line as usize, col: pos.character as usize, text }
        })
        .collect();
    let own_key = path_key(own);
    out.sort_by(|a, b| (path_key(&a.path) != own_key, &a.path, a.line).cmp(&(path_key(&b.path) != own_key, &b.path, b.line)));
    out.dedup_by(|a, b| a.path == b.path && a.line == b.line && a.col == b.col);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_and_column() {
        assert_eq!(parse_line_col("120"), Some((119, 0)));
        assert_eq!(parse_line_col(" 12:8 "), Some((11, 7)));
        assert_eq!(parse_line_col("12,8"), Some((11, 7)));
        assert_eq!(parse_line_col("12:"), Some((11, 0)));
        assert_eq!(parse_line_col("0"), None);
        assert_eq!(parse_line_col("abc"), None);
    }

    #[test]
    fn whole_word_occurrences() {
        let text = "total = total + subtotal; total_x = totalé";
        assert_eq!(word_occurrences(text, "total").len(), 2);
    }
}
