//! Merge conflicts: which operation stopped on them (merge, rebase, cherry-pick, revert), the
//! three versions of a conflicted file, and a three-way split of it into blocks — the same on
//! all sides, changed on one side only (taken as is), changed alike, or a conflict to decide.

use anyhow::{Result, anyhow};
use git2::{Repository, RepositoryState};
use std::ops::Range;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MergeKind {
    Merge,
    Rebase,
    CherryPick,
    Revert,
}

impl MergeKind {
    /// Column titles of the merge window: (left, right). In a rebase "ours" is the branch
    /// being rebased onto and "theirs" your own commit, the other way round from a merge.
    pub fn sides(self) -> (&'static str, &'static str) {
        match self {
            MergeKind::Rebase => ("Upstream", "Your commit"),
            _ => ("Yours", "Theirs"),
        }
    }

    pub fn noun(self) -> &'static str {
        match self {
            MergeKind::Merge => "Merge",
            MergeKind::Rebase => "Rebase",
            MergeKind::CherryPick => "Cherry-pick",
            MergeKind::Revert => "Revert",
        }
    }
}

/// An operation that stopped and waits: what it is and a line about it.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeInfo {
    pub kind: MergeKind,
    /// "Merge branch 'main' of github.com:me/app" (the prepared commit message's first line).
    pub title: String,
}

pub fn merge_info(root: &Path) -> Option<MergeInfo> {
    let repo = Repository::open(root).ok()?;
    let kind = match repo.state() {
        RepositoryState::Merge => MergeKind::Merge,
        RepositoryState::Rebase | RepositoryState::RebaseInteractive | RepositoryState::RebaseMerge => MergeKind::Rebase,
        RepositoryState::CherryPick | RepositoryState::CherryPickSequence => MergeKind::CherryPick,
        RepositoryState::Revert | RepositoryState::RevertSequence => MergeKind::Revert,
        _ => return None,
    };
    let message = std::fs::read_to_string(repo.path().join("MERGE_MSG")).unwrap_or_default();
    let title = message.lines().find(|l| !l.trim().is_empty() && !l.starts_with('#')).unwrap_or(kind.noun()).trim().to_string();
    Some(MergeInfo { kind, title })
}

/// The versions of a conflicted file in the index: the common ancestor, ours and theirs
/// (`None` where that side has no such file: added on one side only, or deleted).
#[derive(Clone, Debug, Default)]
pub struct ConflictSides {
    pub base: Option<String>,
    pub ours: Option<String>,
    pub theirs: Option<String>,
    /// The file used CRLF line endings (the texts here are LF).
    pub crlf: bool,
    /// Some side isn't text: only a whole side can be taken.
    pub binary: bool,
}

pub fn conflict_sides(root: &Path, rel_path: &str) -> Result<ConflictSides> {
    let repo = Repository::open(root)?;
    let index = repo.index()?;
    let mut sides = ConflictSides::default();
    let mut found = false;
    for stage in 1..=3 {
        let Some(entry) = index.get_path(Path::new(rel_path), stage) else { continue };
        found = true;
        let blob = repo.find_blob(entry.id)?;
        sides.binary |= blob.is_binary();
        let raw = String::from_utf8_lossy(blob.content()).into_owned();
        sides.crlf |= raw.contains("\r\n");
        let text = Some(raw.replace("\r\n", "\n"));
        match stage {
            1 => sides.base = text,
            2 => sides.ours = text,
            _ => sides.theirs = text,
        }
    }
    if !found {
        return Err(anyhow!("{rel_path} has no conflict any more"));
    }
    Ok(sides)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChunkKind {
    /// The same on all three sides.
    Stable,
    /// Changed on our side only: ours is taken.
    Ours,
    /// Changed on their side only: theirs is taken.
    Theirs,
    /// Changed on both sides the same way.
    Same,
    /// Changed on both sides differently: someone has to decide.
    Conflict,
}

/// A block of the three-way split, as line ranges of each version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub kind: ChunkKind,
    pub base: Range<usize>,
    pub ours: Range<usize>,
    pub theirs: Range<usize>,
}

/// Lines with their line breaks (the last one may have none).
pub fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// (base range, side range) of each change from `base` to `side`.
fn changes(base: &str, side: &str) -> Vec<(Range<usize>, Range<usize>)> {
    use imara_diff::intern::InternedInput;
    use imara_diff::{Algorithm, diff};
    let input = InternedInput::new(base, side);
    let mut out = Vec::new();
    diff(Algorithm::Histogram, &input, |before: Range<u32>, after: Range<u32>| {
        out.push((before.start as usize..before.end as usize, after.start as usize..after.end as usize));
    });
    out
}

/// Three-way split of `ours` and `theirs` against their common `base`. Changes of the two
/// sides that overlap or touch in the base form one block; where only one side changed a
/// block, that side wins.
pub fn chunks(base: &str, ours: &str, theirs: &str) -> Vec<Chunk> {
    let a = changes(base, ours);
    let b = changes(base, theirs);
    let (ours_lines, theirs_lines) = (lines(ours), lines(theirs));
    let base_len = lines(base).len();
    // Every change, tagged with its side, in base order.
    let mut all: Vec<(Range<usize>, bool)> = a.iter().map(|(r, _)| (r.clone(), true)).chain(b.iter().map(|(r, _)| (r.clone(), false))).collect();
    all.sort_by_key(|(r, ours)| (r.start, r.end, !*ours));
    // Group changes whose base ranges overlap or touch (as git does: changes on neighbouring
    // lines conflict too).
    let mut groups: Vec<(Range<usize>, bool, bool)> = Vec::new();
    for (r, is_ours) in all {
        match groups.last_mut() {
            Some((g, o, t)) if r.start <= g.end => {
                g.end = g.end.max(r.end);
                *o |= is_ours;
                *t |= !is_ours;
            }
            _ => groups.push((r, is_ours, !is_ours)),
        }
    }
    // Where the end of a group lands on a side. Every change of that side starting at or
    // before the group's end is in this group or an earlier one; the last of them gives the
    // offset between base and side lines.
    let side_end = |side: &[(Range<usize>, Range<usize>)], group: &Range<usize>| -> usize {
        let delta = side.iter().take_while(|(base_r, _)| base_r.start <= group.end).last().map(|(base_r, side_r)| side_r.end as isize - base_r.end as isize).unwrap_or(0);
        (group.end as isize + delta) as usize
    };
    let mut out = Vec::new();
    let (mut base_at, mut ours_at, mut theirs_at) = (0usize, 0usize, 0usize);
    for (g, o, t) in groups {
        if g.start > base_at {
            let n = g.start - base_at;
            out.push(Chunk { kind: ChunkKind::Stable, base: base_at..g.start, ours: ours_at..ours_at + n, theirs: theirs_at..theirs_at + n });
            ours_at += n;
            theirs_at += n;
        }
        let ours_r = ours_at..side_end(&a, &g);
        let theirs_r = theirs_at..side_end(&b, &g);
        let kind = match (o, t) {
            (true, false) => ChunkKind::Ours,
            (false, true) => ChunkKind::Theirs,
            _ if ours_lines[ours_r.clone()] == theirs_lines[theirs_r.clone()] => ChunkKind::Same,
            _ => ChunkKind::Conflict,
        };
        ours_at = ours_r.end;
        theirs_at = theirs_r.end;
        base_at = g.end;
        out.push(Chunk { kind, base: g, ours: ours_r, theirs: theirs_r });
    }
    if base_at < base_len {
        let n = base_len - base_at;
        out.push(Chunk { kind: ChunkKind::Stable, base: base_at..base_len, ours: ours_at..ours_at + n, theirs: theirs_at..theirs_at + n });
    }
    out
}

/// How a conflict is resolved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Ours,
    Theirs,
    OursThenTheirs,
    TheirsThenOurs,
    /// Neither change: the common ancestor's lines.
    Base,
}

/// The merged file: blocks changed on one side take that side, conflicts take `picks[i]`
/// (one per chunk; for a conflict without a pick the git conflict markers go in).
pub fn merged_text(base: &str, ours: &str, theirs: &str, chunks: &[Chunk], picks: &[Option<Pick>], labels: (&str, &str)) -> String {
    let (b, o, t) = (lines(base), lines(ours), lines(theirs));
    let mut out = String::new();
    let push = |ls: &[&str], out: &mut String| {
        for l in ls {
            out.push_str(l);
        }
    };
    for (i, ch) in chunks.iter().enumerate() {
        let (ours_l, theirs_l, base_l) = (&o[ch.ours.clone()], &t[ch.theirs.clone()], &b[ch.base.clone()]);
        match (ch.kind, picks.get(i).copied().flatten()) {
            (ChunkKind::Stable, _) | (ChunkKind::Ours, _) | (ChunkKind::Same, _) => push(ours_l, &mut out),
            (ChunkKind::Theirs, _) => push(theirs_l, &mut out),
            (ChunkKind::Conflict, Some(Pick::Ours)) => push(ours_l, &mut out),
            (ChunkKind::Conflict, Some(Pick::Theirs)) => push(theirs_l, &mut out),
            (ChunkKind::Conflict, Some(Pick::Base)) => push(base_l, &mut out),
            (ChunkKind::Conflict, Some(Pick::OursThenTheirs)) => {
                push(ours_l, &mut out);
                ensure_newline(&mut out);
                push(theirs_l, &mut out);
            }
            (ChunkKind::Conflict, Some(Pick::TheirsThenOurs)) => {
                push(theirs_l, &mut out);
                ensure_newline(&mut out);
                push(ours_l, &mut out);
            }
            (ChunkKind::Conflict, None) => {
                ensure_newline(&mut out);
                out.push_str(&format!("<<<<<<< {}\n", labels.0));
                push(ours_l, &mut out);
                ensure_newline(&mut out);
                out.push_str("=======\n");
                push(theirs_l, &mut out);
                ensure_newline(&mut out);
                out.push_str(&format!(">>>>>>> {}\n", labels.1));
            }
        }
    }
    out
}

fn ensure_newline(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(base: &str, ours: &str, theirs: &str) -> Vec<ChunkKind> {
        chunks(base, ours, theirs).into_iter().map(|c| c.kind).collect()
    }

    #[test]
    fn one_sided_changes_merge_by_themselves() {
        let base = "a\nb\nc\nd\ne\n";
        let ours = "a\nB\nc\nd\ne\n";
        let theirs = "a\nb\nc\nD\ne\n";
        assert_eq!(kinds(base, ours, theirs), [ChunkKind::Stable, ChunkKind::Ours, ChunkKind::Stable, ChunkKind::Theirs, ChunkKind::Stable]);
        let ch = chunks(base, ours, theirs);
        assert_eq!(merged_text(base, ours, theirs, &ch, &[], ("ours", "theirs")), "a\nB\nc\nD\ne\n");
    }

    #[test]
    fn both_sides_on_one_line_conflict() {
        let base = "x = 1\ny = 2\n";
        let ours = "x = 10\ny = 2\n";
        let theirs = "x = 100\ny = 2\n";
        let ch = chunks(base, ours, theirs);
        assert_eq!(ch.iter().map(|c| c.kind).collect::<Vec<_>>(), [ChunkKind::Conflict, ChunkKind::Stable]);
        assert_eq!((ch[0].ours.clone(), ch[0].theirs.clone(), ch[0].base.clone()), (0..1, 0..1, 0..1));
        let pick = |p| merged_text(base, ours, theirs, &ch, &[Some(p), None], ("ours", "theirs"));
        assert_eq!(pick(Pick::Ours), "x = 10\ny = 2\n");
        assert_eq!(pick(Pick::Theirs), "x = 100\ny = 2\n");
        assert_eq!(pick(Pick::OursThenTheirs), "x = 10\nx = 100\ny = 2\n");
        assert_eq!(pick(Pick::Base), "x = 1\ny = 2\n");
        assert_eq!(merged_text(base, ours, theirs, &ch, &[], ("main", "feature")), "<<<<<<< main\nx = 10\n=======\nx = 100\n>>>>>>> feature\ny = 2\n");
    }

    #[test]
    fn same_change_and_insertions() {
        // Both fixed the same line alike: no conflict.
        assert_eq!(kinds("a\nb\n", "a\nB\n", "a\nB\n"), [ChunkKind::Stable, ChunkKind::Same]);
        // Both appended different lines at the end: a conflict of two insertions.
        let ch = chunks("a\n", "a\nmine\n", "a\nyours\n");
        assert_eq!(ch.iter().map(|c| c.kind).collect::<Vec<_>>(), [ChunkKind::Stable, ChunkKind::Conflict]);
        assert_eq!((ch[1].ours.clone(), ch[1].theirs.clone(), ch[1].base.clone()), (1..2, 1..2, 1..1));
        // Line counts change on one side before a conflict further down.
        let base = "1\n2\n3\n4\n5\n";
        let ours = "1\nnew\nnew\n2\n3\n4\nX\n";
        let theirs = "1\n2\n3\n4\nY\n";
        let ch = chunks(base, ours, theirs);
        let conflict = ch.iter().find(|c| c.kind == ChunkKind::Conflict).unwrap();
        assert_eq!(&lines(ours)[conflict.ours.clone()], &["X\n"]);
        assert_eq!(&lines(theirs)[conflict.theirs.clone()], &["Y\n"]);
        let merged = merged_text(base, ours, theirs, &ch, &ch.iter().map(|c| (c.kind == ChunkKind::Conflict).then_some(Pick::Theirs)).collect::<Vec<_>>(), ("o", "t"));
        assert_eq!(merged, "1\nnew\nnew\n2\n3\n4\nY\n");
    }

    #[test]
    fn chunks_cover_every_line() {
        let base = "a\nb\nc\nd\ne\nf\ng\n";
        let ours = "a\nb2\nc\nd\nE\nf\ng\nh\n";
        let theirs = "a0\na\nb\nc\nd3\ne\nf\n";
        let ch = chunks(base, ours, theirs);
        for (field, text) in [(0, base), (1, ours), (2, theirs)] {
            let mut at = 0;
            for c in &ch {
                let r = [&c.base, &c.ours, &c.theirs][field];
                assert_eq!(r.start, at, "{ch:?}");
                at = r.end;
            }
            assert_eq!(at, lines(text).len(), "{ch:?}");
        }
    }
}
