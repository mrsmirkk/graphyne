//! Soft wrap: a line longer than the editor is wide goes on in the rows below it instead of
//! running off to the right. Rows are cut by columns (the code font is monospaced), after
//! the last space that fits when there is one. On for Markdown and text files by default
//! (Settings → Editor), per file with Alt+Z. Files over 1 MB are never wrapped.

use super::*;

/// Files larger than this are not wrapped (every line's rows are counted on each edit).
const WRAP_MAX_BYTES: usize = 1024 * 1024;

/// Extensions wrapped when the setting says "text files".
const TEXT_EXTENSIONS: &[&str] = &["md", "markdown", "mdx", "txt", "text", "rst", "adoc", "asciidoc", "org", "log"];

/// Columns a wrapped line's later rows are indented by: the line's own indentation (tabs
/// as drawn), at most half a row.
pub(super) fn indent_cols(line: &str, cols: usize) -> usize {
    let mut col = 0;
    for ch in line.chars() {
        match ch {
            ' ' => col += 1,
            '\t' => col += TAB_WIDTH - col % TAB_WIDTH,
            _ => break,
        }
    }
    col.min(cols / 2)
}

/// Char columns where the rows of `line` begin (the first is 0), for `cols` columns a row;
/// the later rows are indented like the line and hold that many columns less.
pub(super) fn wrap_starts(line: &str, cols: usize) -> Vec<usize> {
    let mut starts = vec![0usize];
    if cols == 0 {
        return starts;
    }
    let indent = indent_cols(line, cols);
    let mut col = 0usize; // display column in the line (tabs expanded, as drawn)
    let mut row_col = 0usize; // display column where the current row begins
    let mut last_space: Option<(usize, usize)> = None; // (char after a space, its column)
    for (ix, ch) in line.chars().take(MAX_RENDER_COLS).enumerate() {
        let w = if ch == '\t' { TAB_WIDTH - col % TAB_WIDTH } else { 1 };
        let row_start = *starts.last().unwrap_or(&0);
        let room = if starts.len() == 1 { cols } else { cols - indent };
        if col + w - row_col > room && ix > row_start {
            let (cut, cut_col) = match last_space {
                Some((i, c)) if i > row_start && i <= ix => (i, c),
                _ => (ix, col),
            };
            starts.push(cut);
            row_col = cut_col;
            last_space = None;
        }
        col += w;
        if ch == ' ' || ch == '\t' {
            last_space = Some((ix + 1, col));
        }
    }
    starts
}

/// How many rows each line takes at the current width.
pub(super) struct WrapCache {
    pub cols: usize,
    version: u64,
    /// Rows of each line beyond its first.
    extra: Vec<u32>,
    /// `prefix[r]`: extra rows of the lines before `r` (one more entry than lines).
    prefix: Vec<u32>,
}

impl Editor {
    /// Whether this file wraps: its own choice (Alt+Z), else the setting.
    pub(super) fn wrap_wanted(&self, setting: &str) -> bool {
        if self.buffer.len_bytes() > WRAP_MAX_BYTES {
            return false;
        }
        self.wrap_override.unwrap_or_else(|| match setting {
            "all" => true,
            "off" => false,
            _ => self.path.as_deref().and_then(|p| p.extension()).and_then(|e| e.to_str()).is_some_and(|e| TEXT_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())),
        })
    }

    /// Columns per row while wrapping.
    pub(super) fn wrap_cols(&self) -> Option<usize> {
        self.wrap.as_ref().map(|w| w.cols)
    }

    /// Count the rows again when the width or the text changed (`None`: no wrapping).
    pub(super) fn update_wrap(&mut self, cols: Option<usize>) {
        let Some(cols) = cols else {
            self.wrap = None;
            return;
        };
        let version = self.buffer.version();
        if self.wrap.as_ref().is_some_and(|w| w.cols == cols && w.version == version) {
            return;
        }
        let lines = self.buffer.len_lines();
        let mut extra = Vec::with_capacity(lines);
        let mut prefix = Vec::with_capacity(lines + 1);
        let mut sum = 0u32;
        for row in 0..lines {
            prefix.push(sum);
            // Most lines fit: count their columns before cutting them into rows.
            let n = if self.buffer.line_len(row) <= cols / TAB_WIDTH.max(1) {
                0
            } else {
                (wrap_starts(&self.buffer.line_prefix(row, MAX_RENDER_COLS), cols).len() - 1) as u32
            };
            extra.push(n);
            sum += n;
        }
        prefix.push(sum);
        self.wrap = Some(WrapCache { cols, version, extra, prefix });
    }

    /// The rows of `row`: char columns where each begins.
    pub(super) fn line_starts(&self, row: usize) -> Vec<usize> {
        match &self.wrap {
            Some(w) if w.extra.get(row).is_some_and(|n| *n > 0) => wrap_starts(&self.buffer.line_prefix(row, MAX_RENDER_COLS), w.cols),
            _ => vec![0],
        }
    }

    /// Which row of its line column `col` is on.
    pub(super) fn row_of_col(starts: &[usize], col: usize) -> usize {
        starts.partition_point(|s| *s <= col).saturating_sub(1)
    }

    /// Extra rows of the shown (not folded away) lines before `row`.
    pub(super) fn wrap_extra_before(&self, row: usize) -> usize {
        let Some(w) = &self.wrap else { return 0 };
        let at = |r: usize| w.prefix.get(r).copied().unwrap_or(*w.prefix.last().unwrap_or(&0)) as usize;
        let hidden: usize = self.hidden.iter().take_while(|(_, e)| *e < row).map(|(s, e)| at(e + 1) - at(s + 1)).sum();
        at(row) - hidden
    }

    pub(super) fn wrap_extra_total(&self) -> usize {
        self.wrap_extra_before(usize::MAX)
    }

    /// Alt+Z: wrap this file or not (the setting decides again for files opened later).
    pub(super) fn toggle_soft_wrap(&mut self, _: &ToggleSoftWrap, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_wrap(cx);
    }

    /// Soft wrap on / off for this file (Search Everywhere's action).
    pub fn toggle_wrap(&mut self, cx: &mut Context<Self>) {
        let now = self.wrap.is_some();
        self.wrap_override = Some(!now);
        if now {
            self.wrap = None;
        }
        self.autoscroll = true;
        cx.emit(EditorEvent::Notify(if now { "Soft wrap off for this file".into() } else { "Soft wrap on for this file".into() }));
        cx.notify();
    }

    /// Up / Down while wrapping: by rows on screen, keeping the column within the row.
    pub(super) fn vertical_wrapped(&mut self, delta: isize, select: bool, cx: &mut Context<Self>) {
        let (mut row, col) = self.buffer.row_col(self.sel.head);
        let mut starts = self.line_starts(row);
        let mut k = Self::row_of_col(&starts, col);
        let goal = self.goal_col.unwrap_or(col - starts[k]);
        let last = self.buffer.len_lines().saturating_sub(1);
        let mut pos = None;
        for _ in 0..delta.unsigned_abs() {
            if delta > 0 {
                if k + 1 < starts.len() {
                    k += 1;
                    continue;
                }
                let mut next = row + 1;
                if let Some((_, last_hidden)) = self.hidden_span(next) {
                    next = last_hidden + 1;
                }
                if next > last {
                    pos = Some(self.buffer.len_chars());
                    break;
                }
                row = next;
                starts = self.line_starts(row);
                k = 0;
            } else {
                if k > 0 {
                    k -= 1;
                    continue;
                }
                if row == 0 {
                    pos = Some(0);
                    break;
                }
                let mut prev = row - 1;
                if let Some((header, _)) = self.hidden_span(prev) {
                    prev = header;
                }
                row = prev;
                starts = self.line_starts(row);
                k = starts.len() - 1;
            }
        }
        let pos = pos.unwrap_or_else(|| {
            let len = self.buffer.line_len(row);
            // A row that isn't the line's last ends before the next row's first char.
            let end = starts.get(k + 1).map(|s| s.saturating_sub(1)).unwrap_or(len);
            self.buffer.line_to_char(row) + (starts[k] + goal).min(end).min(len)
        });
        let sel = if select { Selection::new(self.sel.anchor, pos) } else { Selection::caret(pos) };
        self.expand_stack.clear();
        self.goal_col = Some(goal);
        self.set_selection(sel, true, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_break_after_spaces() {
        // 10 columns: "the quick " fits, "brown fox " fits, then "jumps".
        assert_eq!(wrap_starts("the quick brown fox jumps", 10), [0, 10, 20]);
        // A word longer than a row is cut where the row ends.
        assert_eq!(wrap_starts("abcdefghijklmnop", 6), [0, 6, 12]);
        assert_eq!(wrap_starts("short", 10), [0]);
        assert_eq!(wrap_starts("", 10), [0]);
        // Exactly full rows don't start an empty one.
        assert_eq!(wrap_starts("abcdefghij", 10), [0]);
        // Tabs count as the columns they take (and a row may end after them).
        assert_eq!(wrap_starts("\t\tab cd", 9), [0, 2]);
        // Later rows are indented like the line: 4 columns less room.
        assert_eq!(wrap_starts("    aaaa bbbb cccc dddd", 12), [0, 9, 14, 19]);
    }

    #[test]
    fn row_of_a_column() {
        let starts = [0, 10, 20];
        assert_eq!(Editor::row_of_col(&starts, 0), 0);
        assert_eq!(Editor::row_of_col(&starts, 9), 0);
        assert_eq!(Editor::row_of_col(&starts, 10), 1);
        assert_eq!(Editor::row_of_col(&starts, 25), 2);
    }
}
