//! "Annotate with Git Blame": a column left of the line numbers with who last changed each
//! line and when; hovering it shows the commit. Lines changed in the editor and not committed
//! show nothing. The blame is of the text in the editor (unsaved edits included) and is taken
//! again shortly after each edit; until then the rows shift with the edit.

use super::*;
use graphyne_git::cli::BlameCommit;

/// Characters in the blame column: an author of up to 12 and a date.
pub(super) const BLAME_CHARS: usize = 24;
const AUTHOR_CHARS: usize = 12;

pub(super) struct Blame {
    pub lines: Vec<Arc<BlameCommit>>,
    /// The row whose commit the mouse is over in the blame column.
    pub hover: Option<usize>,
    task: Option<Task<()>>,
}

fn uncommitted() -> Arc<BlameCommit> {
    Arc::new(BlameCommit { id: "0".repeat(40), author: String::new(), time: 0, summary: String::new() })
}

/// "2026-11-28" for Unix seconds (UTC).
pub(super) fn date(secs: i64) -> String {
    // Howard Hinnant's days-to-civil.
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

/// "Ann Author    2026-11-28": the author cut or padded to a fixed width.
pub(super) fn label(c: &BlameCommit) -> String {
    let mut author: String = c.author.chars().take(AUTHOR_CHARS).collect();
    if c.author.chars().count() > AUTHOR_CHARS {
        author.pop();
        author.push('…');
    }
    let pad = AUTHOR_CHARS.saturating_sub(author.chars().count());
    format!("{author}{}  {}", " ".repeat(pad), date(c.time))
}

impl Editor {
    pub fn toggle_blame(&mut self, cx: &mut Context<Self>) {
        if self.blame.take().is_some() {
            cx.notify();
            return;
        }
        if self.path.is_none() {
            cx.emit(EditorEvent::Notify("Save the file to see who changed its lines".into()));
            return;
        }
        self.blame = Some(Blame { lines: Vec::new(), hover: None, task: None });
        self.refresh_blame(Duration::ZERO, cx);
    }

    /// The repository changed (a commit, a pull, another branch): blame again if shown.
    pub fn git_changed(&mut self, cx: &mut Context<Self>) {
        if self.blame.is_some() {
            self.refresh_blame(Duration::ZERO, cx);
        }
    }

    pub(super) fn toggle_blame_action(&mut self, _: &ToggleBlame, _: &mut Window, cx: &mut Context<Self>) {
        self.toggle_blame(cx);
    }

    pub(super) fn refresh_blame(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else { return };
        if self.blame.is_none() {
            return;
        }
        let text = self.buffer.text_for_save();
        let task = cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            let result = cx
                .background_spawn(async move {
                    let dir = path.parent().unwrap_or(&path);
                    let info = graphyne_git::discover(dir).ok_or_else(|| anyhow::anyhow!("This file isn't in a Git repository"))?;
                    let rel = graphyne_git::rel_path(&info.root, &path).ok_or_else(|| anyhow::anyhow!("This file isn't in the repository"))?;
                    graphyne_git::cli::blame(&info.root, &rel, &text)
                })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(lines) => {
                        if let Some(b) = this.blame.as_mut() {
                            b.lines = lines;
                        }
                    }
                    Err(e) => {
                        this.blame = None;
                        cx.emit(EditorEvent::Notify(format!("{e:#}")));
                    }
                }
                cx.notify();
            })
            .ok();
        });
        if let Some(b) = self.blame.as_mut() {
            b.task = Some(task);
        }
    }

    /// Keep the annotations on their lines through an edit (rows `start..=old_end` became
    /// `start..=new_end`), until the next blame.
    pub(super) fn shift_blame(&mut self, start: usize, old_end: usize, new_end: usize) {
        let Some(b) = self.blame.as_mut() else { return };
        if b.lines.is_empty() {
            return;
        }
        let len = b.lines.len();
        if new_end > old_end {
            let at = (old_end + 1).min(len);
            let added = std::iter::repeat_with(uncommitted).take(new_end - old_end);
            b.lines.splice(at..at, added);
        } else if old_end > new_end {
            b.lines.drain((new_end + 1).min(len)..(old_end + 1).min(len));
        }
        if let Some(line) = b.lines.get_mut(start) {
            *line = uncommitted();
        }
    }

    /// The commit details shown while the mouse is over the blame column.
    pub(super) fn render_blame_hover(&self) -> Option<impl IntoElement + use<>> {
        let b = self.blame.as_ref()?;
        let row = b.hover?;
        let commit = b.lines.get(row)?.clone();
        if commit.is_uncommitted() {
            return None;
        }
        let layout = self.layout.as_ref()?;
        let y = layout.rows.iter().find_map(|r| match &r.kind {
            RowKind::Line { row: rr, .. } if *rr == row => Some(r.y),
            _ => None,
        })?;
        let x = layout.bounds.left() + layout.char_width * BLAME_CHARS as f32;
        Some(
            deferred(
                anchored().position(point(x, y + layout.line_height)).snap_to_window_with_margin(px(8.)).child(
                    div()
                        .w(px(380.))
                        .p(px(10.))
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .rounded(px(8.))
                        .bg(color(c::POPUP))
                        .border_1()
                        .border_color(color(c::POPUP_BORDER))
                        .shadow_lg()
                        .font_family(theme::fonts().ui)
                        .text_size(px(theme::UI_SMALL))
                        .child(div().text_color(color(c::TEXT)).child(commit.summary.clone()))
                        .child(div().text_color(color(c::TEXT_MUTED)).child(format!("{} · {} · {}", commit.author, date(commit.time), &commit.id[..commit.id.len().min(8)]))),
                ),
            )
            .with_priority(2),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_and_labels() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_764_288_000), "2025-11-28");
        assert_eq!(date(951_782_400), "2000-02-29");
        let c = BlameCommit { id: "1".repeat(40), author: "Ann".into(), time: 0, summary: String::new() };
        assert_eq!(label(&c), "Ann           1970-01-01");
        let long = BlameCommit { author: "Bartholomew Smith".into(), ..c };
        assert_eq!(label(&long), "Bartholomew…  1970-01-01");
        assert_eq!(label(&long).chars().count(), BLAME_CHARS);
    }
}
