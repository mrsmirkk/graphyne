//! TODO / FIXME / HACK / XXX / BUG comments of the project (the TODO panel).

use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

#[derive(Clone, Debug, PartialEq)]
pub struct Todo {
    pub rel_path: String,
    /// 0-based line, and characters before the tag on it.
    pub line: usize,
    pub column: usize,
    /// "TODO", "FIXME"…
    pub tag: String,
    /// What follows the tag ("check the cache"), else the whole comment.
    pub text: String,
}

fn tag_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| regex::Regex::new(r"\b(TODO|FIXME|HACK|XXX|BUG)\b").expect("valid regex"))
}

/// Whether the text before a tag starts or is in a comment (`//`, `#`, `/*`, `--`, `<!--`, a
/// block comment's `*` line, `;`, `%`): a tag in code ("const TODO = 1") isn't one.
fn in_comment(before: &str) -> bool {
    let t = before.trim_start();
    before.contains("//") || before.contains('#') || before.contains("/*") || before.contains("--") || before.contains("<!--") || t.starts_with('*') || t.starts_with(';') || t.starts_with('%')
}

/// The TODOs in one file's text.
pub fn scan_text(text: &str, rel: &str) -> Vec<Todo> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let Some(m) = tag_re().find(line) else { continue };
        let before = &line[..m.start()];
        if !in_comment(before) {
            continue;
        }
        // "TODO(alex): check" → "check"; closing "*/" / "-->" go.
        let mut rest = line[m.end()..].trim_start();
        if rest.starts_with('(') {
            if let Some(end) = rest.find(')') {
                rest = &rest[end + 1..];
            }
        }
        let rest = rest.trim_start_matches([':', '-', ' ', '\t']).trim_end().trim_end_matches("*/").trim_end_matches("-->").trim_end();
        let text = if rest.is_empty() { line.trim().to_string() } else { rest.to_string() };
        out.push(Todo { rel_path: rel.to_string(), line: n, column: before.chars().count(), tag: m.as_str().to_string(), text });
    }
    out
}

/// Every TODO of the project (first `limit`, files in path order), read on several threads;
/// nothing once `cancel` is set.
pub fn scan_project(root: &Path, limit: usize, cancel: &AtomicBool) -> Vec<Todo> {
    use std::sync::Mutex;
    let files = crate::project::walk_project_files(root, 200_000);
    let next = AtomicUsize::new(0);
    let found = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Vec<Todo>)>> = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8);
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                if cancel.load(Ordering::Relaxed) || found.load(Ordering::Relaxed) >= limit {
                    break;
                }
                let ix = next.fetch_add(1, Ordering::Relaxed);
                let Some(rel) = files.get(ix) else { break };
                let Some(bytes) = crate::search::read_text_file(&root.join(rel)) else { continue };
                let text = String::from_utf8_lossy(&bytes);
                // Most files have none: look for a tag before splitting lines.
                if !tag_re().is_match(&text) {
                    continue;
                }
                let todos = scan_text(&text, rel);
                if !todos.is_empty() {
                    found.fetch_add(todos.len(), Ordering::Relaxed);
                    results.lock().unwrap_or_else(|e| e.into_inner()).push((ix, todos));
                }
            });
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    let mut results = results.into_inner().unwrap_or_else(|e| e.into_inner());
    results.sort_by_key(|(ix, _)| *ix);
    let mut todos: Vec<Todo> = results.into_iter().flat_map(|(_, t)| t).collect();
    todos.truncate(limit);
    todos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_tags_in_comments_only() {
        let text = "fn a() {\n    // TODO: check the cache\n    let TODO = 1;\n    x(); /* FIXME(ann) wrong order */\n}\n# HACK\n<!-- XXX later -->\n * BUG - leaks\nlet s = \"TODO in a string\";\n";
        let t = scan_text(text, "src/a.rs");
        let got: Vec<(usize, usize, &str, &str)> = t.iter().map(|t| (t.line, t.column, t.tag.as_str(), t.text.as_str())).collect();
        assert_eq!(
            got,
            [
                (1, 7, "TODO", "check the cache"),
                (3, 12, "FIXME", "wrong order"),
                (5, 2, "HACK", "# HACK"),
                (6, 5, "XXX", "later"),
                (7, 3, "BUG", "leaks"),
            ]
        );
    }

    #[test]
    fn scans_a_project() {
        let root = std::env::temp_dir().join(format!("graphyne-todo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("src").join("a.py"), "x = 1  # TODO make it 2\n").unwrap();
        std::fs::write(root.join("b.js"), "// FIXME: b\nconst ok = true;\n").unwrap();
        std::fs::write(root.join("c.txt"), "nothing here\n").unwrap();
        let mut t = scan_project(&root, 100, &AtomicBool::new(false));
        t.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        assert_eq!(t.iter().map(|t| (t.rel_path.as_str(), t.tag.as_str(), t.text.as_str())).collect::<Vec<_>>(), [("b.js", "FIXME", "b"), ("src/a.py", "TODO", "make it 2")]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
