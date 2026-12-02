//! Find and Replace in Files: every match in the project's text files with its exact place,
//! with match case / whole words / regular expressions, and what a replacement makes of it.

use std::ops::Range;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

/// What to look for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    pub text: String,
    /// `None`: case-insensitive unless the text has capitals.
    pub case: Option<bool>,
    pub whole_word: bool,
    pub regex: bool,
    /// Replace mode: what each match becomes (`$1`, `${name}` expand in regex mode).
    pub replace: Option<String>,
}

impl Query {
    /// The compiled pattern, or a short reason it doesn't compile.
    pub fn matcher(&self) -> Result<regex::bytes::Regex, String> {
        let pattern = if self.regex { self.text.clone() } else { regex::escape(&self.text) };
        let pattern = if self.whole_word { format!(r"\b(?:{pattern})\b") } else { pattern };
        let case = self.case.unwrap_or_else(|| self.text.chars().any(|c| c.is_uppercase()));
        regex::bytes::RegexBuilder::new(&pattern).case_insensitive(!case).multi_line(true).build().map_err(|e| {
            e.to_string().lines().rev().find(|l| l.starts_with("error:")).unwrap_or("invalid regular expression").trim_start_matches("error: ").to_string()
        })
    }
}

/// One match.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub rel_path: String,
    /// 0-based line, and characters before the match on it (a BOM counts, as in the editor).
    pub line: usize,
    pub column: usize,
    /// Byte range in the file.
    pub range: Range<usize>,
    /// The matched text.
    pub text: String,
    /// The line, cut around the match when long, and where the match is in it (bytes).
    pub preview: String,
    pub preview_match: Range<usize>,
    /// Replace mode: what the match becomes.
    pub replacement: Option<String>,
}

const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const PREVIEW_CHARS: usize = 160;

/// Every match in the project (first `limit`, files in path order), searched on several
/// threads; nothing once `cancel` is set.
pub fn search_project(root: &Path, query: &Query, limit: usize, cancel: &AtomicBool) -> Result<Vec<Found>, String> {
    use std::sync::Mutex;
    if query.text.is_empty() {
        return Ok(Vec::new());
    }
    let matcher = query.matcher()?;
    let files = crate::project::walk_project_files(root, 200_000);
    let next = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Vec<Found>)>> = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                if cancel.load(Ordering::Relaxed) || found.load(Ordering::Relaxed) >= limit {
                    break;
                }
                let ix = next.fetch_add(1, Ordering::Relaxed);
                let Some(rel) = files.get(ix) else { break };
                let Some(bytes) = read_text_file(&root.join(rel)) else { continue };
                let hits = search_bytes(&bytes, rel, &matcher, query, limit);
                if !hits.is_empty() {
                    found.fetch_add(hits.len(), Ordering::Relaxed);
                    results.lock().unwrap_or_else(|e| e.into_inner()).push((ix, hits));
                }
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Ok(Vec::new());
    }
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|(ix, _)| *ix);
    let mut hits: Vec<Found> = results.into_iter().flat_map(|(_, h)| h).collect();
    hits.truncate(limit);
    Ok(hits)
}

/// A text file's bytes (not too big, not binary).
pub(crate) fn read_text_file(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let bytes = std::fs::read(path).ok()?;
    (!bytes[..bytes.len().min(8192)].contains(&0)).then_some(bytes)
}

/// The matches in one file's bytes.
pub fn search_bytes(bytes: &[u8], rel: &str, matcher: &regex::bytes::Regex, query: &Query, limit: usize) -> Vec<Found> {
    let bom = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let mut out = Vec::new();
    let (mut line, mut counted_to) = (0usize, 0usize);
    for caps in matcher.captures_iter(bytes) {
        let Some(m) = caps.get(0) else { continue };
        if m.is_empty() || m.start() < bom {
            continue;
        }
        line += bytes[counted_to..m.start()].iter().filter(|b| **b == b'\n').count();
        counted_to = m.start();
        let line_start = bytes[..m.start()].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let line_end = bytes[m.start()..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| m.start() + i);
        let before = String::from_utf8_lossy(&bytes[line_start..m.start()]).into_owned();
        let text = String::from_utf8_lossy(m.as_bytes()).into_owned();
        let after = String::from_utf8_lossy(&bytes[m.end().min(line_end)..line_end]).trim_end_matches('\r').to_string();
        // The line around the match: up to 40 chars before it, the rest after.
        let lead = before.trim_start();
        let lead: String = if lead.chars().count() > 40 { format!("…{}", lead.chars().rev().take(39).collect::<Vec<_>>().into_iter().rev().collect::<String>()) } else { lead.to_string() };
        let shown: String = text.lines().next().unwrap_or("").to_string();
        let tail: String = after.chars().take(PREVIEW_CHARS.saturating_sub(lead.chars().count() + shown.chars().count())).collect();
        let preview = format!("{lead}{shown}{tail}");
        let preview_match = lead.len()..lead.len() + shown.len();
        let replacement = query.replace.as_ref().map(|rep| {
            if query.regex {
                let mut dst = Vec::new();
                caps.expand(rep.as_bytes(), &mut dst);
                String::from_utf8_lossy(&dst).into_owned()
            } else {
                rep.clone()
            }
        });
        out.push(Found { rel_path: rel.to_string(), line, column: before.chars().count(), range: m.range(), text, preview, preview_match, replacement });
        if out.len() >= limit {
            break;
        }
    }
    out
}

/// One replacement in a file: its byte range, the text expected there, the new text.
#[derive(Clone, Debug, PartialEq)]
pub struct Edit {
    pub range: Range<usize>,
    pub old: String,
    pub new: String,
}

/// `bytes` with `edits` (any order, not overlapping) made. Fails when the file changed since
/// the search (a match isn't where it was).
pub fn apply_edits(bytes: &[u8], edits: &[Edit]) -> Result<Vec<u8>, String> {
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by_key(|e| e.range.start);
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0usize;
    for e in sorted {
        if e.range.start < at || e.range.end > bytes.len() || &bytes[e.range.clone()] != e.old.as_bytes() {
            return Err("it changed since the search: search again".into());
        }
        out.extend_from_slice(&bytes[at..e.range.start]);
        out.extend_from_slice(e.new.as_bytes());
        at = e.range.end;
    }
    out.extend_from_slice(&bytes[at..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str) -> Query {
        Query { text: text.into(), ..Default::default() }
    }

    #[test]
    fn every_match_with_its_place() {
        let bytes = "\u{feff}let total = 1;\r\nprint(total, subtotal)\n".as_bytes();
        let query = q("total");
        let hits = search_bytes(bytes, "a.py", &query.matcher().unwrap(), &query, 100);
        // Three matches; the BOM is a column, as in the editor's text.
        assert_eq!(hits.iter().map(|h| (h.line, h.column)).collect::<Vec<_>>(), [(0, 5), (1, 6), (1, 16)]);
        assert_eq!(&hits[1].preview[hits[1].preview_match.clone()], "total");
        assert_eq!(&bytes[hits[2].range.clone()], b"total");
        // Whole words: "subtotal" no more.
        let word = Query { whole_word: true, ..q("total") };
        assert_eq!(search_bytes(bytes, "a.py", &word.matcher().unwrap(), &word, 100).len(), 2);
        // Case: capitals make it case-sensitive unless told otherwise.
        assert!(search_bytes(bytes, "a.py", &q("Total").matcher().unwrap(), &q("Total"), 100).is_empty());
        let insensitive = Query { case: Some(false), ..q("Total") };
        assert_eq!(search_bytes(bytes, "a.py", &insensitive.matcher().unwrap(), &insensitive, 100).len(), 3);
        // A bad regular expression says why.
        assert!(Query { regex: true, ..q("(") }.matcher().is_err());
    }

    #[test]
    fn replacements_and_edits() {
        let text = "a = get(x)\nb = get(yy)\n";
        let query = Query { regex: true, replace: Some("fetch($1, 0)".into()), ..q(r"get\((\w+)\)") };
        let hits = search_bytes(text.as_bytes(), "f", &query.matcher().unwrap(), &query, 100);
        assert_eq!(hits.iter().map(|h| h.replacement.clone().unwrap()).collect::<Vec<_>>(), ["fetch(x, 0)", "fetch(yy, 0)"]);
        let edits: Vec<Edit> = hits.iter().map(|h| Edit { range: h.range.clone(), old: h.text.clone(), new: h.replacement.clone().unwrap() }).collect();
        assert_eq!(apply_edits(text.as_bytes(), &edits).unwrap(), b"a = fetch(x, 0)\nb = fetch(yy, 0)\n");
        // Only the second one.
        assert_eq!(apply_edits(text.as_bytes(), &edits[1..]).unwrap(), b"a = get(x)\nb = fetch(yy, 0)\n");
        // The file changed since: nothing is written.
        assert!(apply_edits(b"a = got(x)\nb = get(yy)\n", &edits).is_err());
    }
}
