//! Project model helpers. Every function here does blocking I/O and must only be
//! called from background executors, never from a render / event handler.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct DirEntryInfo {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
}

const ALWAYS_HIDDEN: &[&str] = &[".git", ".hg", ".svn", ".DS_Store", "Thumbs.db"];
const HEAVY_DIRS: &[&str] = &["target", "node_modules", ".venv", "venv", "__pycache__", "dist", "build", ".gradle", ".idea"];

/// Sorted listing of one directory: folders first, then files, case-insensitive.
pub fn read_dir_sorted(path: &Path) -> Vec<DirEntryInfo> {
    let Ok(read) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut entries: Vec<DirEntryInfo> = read
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            if ALWAYS_HIDDEN.contains(&name.as_str()) {
                return None;
            }
            let is_dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
            Some(DirEntryInfo { path: e.path(), name, is_dir })
        })
        .collect();
    entries.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    entries
}

/// `.gitignore`-aware walk of all project files. Returns paths relative to `root`
/// using `/` separators (stable for fuzzy matching on every OS), sorted. Folders are read on
/// several threads (a big repository's 20 000 files took a second on one).
pub fn walk_project_files(root: &Path, limit: usize) -> Vec<String> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let out: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let count = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    ignore::WalkBuilder::new(root)
        .hidden(false)
        .git_ignore(true)
        .git_global(false)
        .parents(true)
        .threads(threads)
        .filter_entry(|e| {
            let name = e.file_name().to_string_lossy();
            !(ALWAYS_HIDDEN.contains(&name.as_ref()) || (e.depth() > 0 && HEAVY_DIRS.contains(&name.as_ref())))
        })
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                use ignore::WalkState;
                let Ok(entry) = entry else { return WalkState::Continue };
                if !entry.file_type().is_some_and(|t| t.is_file()) {
                    return WalkState::Continue;
                }
                let Ok(rel) = entry.path().strip_prefix(root) else { return WalkState::Continue };
                if count.fetch_add(1, Ordering::Relaxed) >= limit {
                    return WalkState::Quit;
                }
                out.lock().unwrap_or_else(|e| e.into_inner()).push(rel.to_string_lossy().replace('\\', "/"));
                WalkState::Continue
            })
        });
    let mut out = out.into_inner().unwrap_or_else(|e| e.into_inner());
    out.sort();
    out.truncate(limit);
    out
}

#[derive(Clone, Debug)]
pub struct SearchHit {
    pub rel_path: String,
    pub line: usize,
    pub column: usize,
    pub preview: String,
}

/// Plain-text find in files (case-insensitive unless the query has uppercase letters).
pub fn find_in_files(root: &Path, query: &str, limit: usize) -> Vec<SearchHit> {
    find_in_files_until(root, query, limit, &std::sync::atomic::AtomicBool::new(false))
}

/// [`find_in_files`] that stops early once `cancel` is set (a newer query replaced this
/// one). Files are searched on several threads but taken in path order, so the result is
/// the same as a sequential search: the first `limit` hits by path, one per line.
pub fn find_in_files_until(root: &Path, query: &str, limit: usize, cancel: &std::sync::atomic::AtomicBool) -> Vec<SearchHit> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    if query.is_empty() {
        return Vec::new();
    }
    let case_sensitive = query.chars().any(|c| c.is_uppercase());
    let Ok(matcher) = regex::bytes::RegexBuilder::new(&regex::escape(query)).case_insensitive(!case_sensitive).build() else {
        return Vec::new();
    };
    let files = walk_project_files(root, 200_000);
    let next = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Vec<SearchHit>)>> = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                if cancel.load(Ordering::Relaxed) || found.load(Ordering::Relaxed) >= limit {
                    break;
                }
                let ix = next.fetch_add(1, Ordering::Relaxed);
                let Some(rel) = files.get(ix) else { break };
                let hits = search_file(&root.join(rel), rel, &matcher, limit);
                if !hits.is_empty() {
                    found.fetch_add(hits.len(), Ordering::Relaxed);
                    results.lock().unwrap_or_else(|e| e.into_inner()).push((ix, hits));
                }
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|(ix, _)| *ix);
    let mut hits: Vec<SearchHit> = results.into_iter().flat_map(|(_, h)| h).collect();
    hits.truncate(limit);
    hits
}

/// The matching lines of one file (the first match on each), skipping big and binary files.
fn search_file(path: &Path, rel: &str, matcher: &regex::bytes::Regex, limit: usize) -> Vec<SearchHit> {
    let mut hits = Vec::new();
    let Ok(meta) = std::fs::metadata(path) else { return hits };
    if meta.len() > 4 * 1024 * 1024 {
        return hits;
    }
    let Ok(bytes) = std::fs::read(path) else { return hits };
    if bytes[..bytes.len().min(8192)].contains(&0) {
        return hits; // binary
    }
    let (mut line_ix, mut counted_to) = (0usize, 0usize);
    let mut from = 0;
    while let Some(m) = matcher.find_at(&bytes, from) {
        line_ix += bytes[counted_to..m.start()].iter().filter(|b| **b == b'\n').count();
        let line_start = bytes[..m.start()].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        let line_end = bytes[m.start()..].iter().position(|b| *b == b'\n').map_or(bytes.len(), |i| m.start() + i);
        let line = String::from_utf8_lossy(&bytes[line_start..line_end]);
        let line = line.trim_end_matches('\r');
        hits.push(SearchHit {
            rel_path: rel.to_string(),
            line: line_ix,
            column: String::from_utf8_lossy(&bytes[line_start..m.start()]).chars().count(),
            preview: line.trim().chars().take(160).collect(),
        });
        if hits.len() >= limit || line_end >= bytes.len() {
            break;
        }
        // One hit per line: go on from the next line.
        counted_to = m.start();
        from = line_end + 1;
    }
    hits
}

/// Display name for a project root.
pub fn project_name(root: &Path) -> String {
    root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| root.to_string_lossy().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> tempfile_dir::Dir {
        let dir = tempfile_dir::Dir::new("find");
        std::fs::create_dir_all(dir.0.join("src")).unwrap();
        std::fs::write(dir.0.join("a.txt"), "first Needle\nnothing\nneedle and NEEDLE again\n").unwrap();
        std::fs::write(dir.0.join("src/b.rs"), "fn main() {\r\n    let игла = \"Иголка\";\r\n}\r\n").unwrap();
        std::fs::write(dir.0.join("bin.dat"), b"needle\0\x01\x02").unwrap();
        std::fs::create_dir_all(dir.0.join("target")).unwrap();
        std::fs::write(dir.0.join("target/c.txt"), "needle in a build folder").unwrap();
        dir
    }

    #[test]
    fn finds_one_hit_per_line_in_path_order() {
        let dir = fixture();
        let hits = find_in_files(&dir.0, "needle", 100);
        let found: Vec<(&str, usize, usize)> = hits.iter().map(|h| (h.rel_path.as_str(), h.line, h.column)).collect();
        // Case-insensitive, first match per line, no binary files, no build folders.
        assert_eq!(found, vec![("a.txt", 0, 6), ("a.txt", 2, 0)]);
        assert_eq!(hits[1].preview, "needle and NEEDLE again");
        // Upper case in the query: case-sensitive.
        assert_eq!(find_in_files(&dir.0, "NEEDLE", 100).iter().map(|h| h.line).collect::<Vec<_>>(), vec![2]);
        // Unicode, CRLF lines, column in characters.
        let hits = find_in_files(&dir.0, "иголка", 100);
        assert_eq!((hits[0].rel_path.as_str(), hits[0].line, hits[0].column), ("src/b.rs", 1, 16));
        assert_eq!(hits[0].preview, "let игла = \"Иголка\";");
        // Limit keeps the first hits by path.
        assert_eq!(find_in_files(&dir.0, "needle", 1).len(), 1);
        assert!(find_in_files(&dir.0, "no such text", 100).is_empty());
    }

    #[test]
    fn cancelled_search_returns_nothing() {
        let dir = fixture();
        let cancel = std::sync::atomic::AtomicBool::new(true);
        assert!(find_in_files_until(&dir.0, "needle", 100, &cancel).is_empty());
    }

    mod tempfile_dir {
        pub struct Dir(pub std::path::PathBuf);
        impl Dir {
            pub fn new(tag: &str) -> Self {
                let path = std::env::temp_dir().join(format!("graphyne-{tag}-{}-{:?}", std::process::id(), std::thread::current().id()));
                let _ = std::fs::remove_dir_all(&path);
                std::fs::create_dir_all(&path).unwrap();
                Dir(path)
            }
        }
        impl Drop for Dir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
}
