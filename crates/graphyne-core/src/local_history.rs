//! Local History: versions of the project's files kept by Graphyne itself, without Git.
//!
//! A version is taken when a file is opened, saved, changed outside Graphyne, renamed,
//! deleted, or about to be rolled back. Saves within a minute of each other are one version
//! (autosave would otherwise make hundreds). Versions live in the project's state folder,
//! never in the project: `history/index.jsonl` lists them, `history/blobs/<sha256>` holds
//! each distinct content once, deflated. Kept for 30 days and at most 300 MB.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Files larger than this have no history.
pub const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_DAYS: i64 = 30;
const MAX_TOTAL_BYTES: u64 = 300 * 1024 * 1024;
/// Saves of a file this close together are one version.
const MERGE_SAVES: i64 = 60;
/// A deleted folder: at most this many of its files are kept.
const MAX_FOLDER_FILES: usize = 500;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Unix seconds.
    pub time: i64,
    /// Path in the project, with `/`.
    pub path: String,
    /// The content's hash; `None`: the file was deleted.
    pub blob: Option<String>,
    /// What happened: "Opened", "Saved", "Changed on disk", "Deleted", "Before rollback"…
    pub label: String,
    /// This save replaces the file's previous save (they were less than a minute apart).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub merge: bool,
}

pub struct LocalHistory {
    root: PathBuf,
    dir: PathBuf,
    entries: Mutex<Vec<Entry>>,
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn hash(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Text worth keeping: not too big, no NUL bytes.
fn keepable(data: &[u8]) -> bool {
    data.len() as u64 <= MAX_FILE_BYTES && !data[..data.len().min(8000)].contains(&0)
}

impl LocalHistory {
    /// The history of the project at `root`, kept in `state_dir` (the project's state folder).
    pub fn open(root: &Path, state_dir: &Path) -> Self {
        let dir = state_dir.join("history");
        let entries = std::fs::read_to_string(dir.join("index.jsonl")).map(|t| Self::parse(&t)).unwrap_or_default();
        Self { root: root.to_path_buf(), dir, entries: Mutex::new(entries) }
    }

    /// Index lines to entries; a merged save takes the place of the file's previous save.
    fn parse(text: &str) -> Vec<Entry> {
        let mut out: Vec<Entry> = Vec::new();
        for line in text.lines() {
            let Ok(e) = serde_json::from_str::<Entry>(line) else { continue };
            if e.merge {
                if let Some(ix) = out.iter().rposition(|p| p.path == e.path) {
                    if out[ix].label == "Saved" {
                        out.remove(ix);
                    }
                }
            }
            out.push(Entry { merge: false, ..e });
        }
        out
    }

    pub fn rel(&self, path: &Path) -> Option<String> {
        let rel = path.strip_prefix(&self.root).ok()?;
        Some(rel.to_string_lossy().replace('\\', "/"))
    }

    pub fn abs(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Entry>> {
        self.entries.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn write_blob(&self, data: &[u8]) -> Result<String> {
        let id = hash(data);
        let path = self.dir.join("blobs").join(&id);
        if !path.exists() {
            std::fs::create_dir_all(path.parent().unwrap_or(&self.dir))?;
            let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::fast());
            enc.write_all(data)?;
            crate::fs_util::atomic_write(&path, &enc.finish()?)?;
        }
        Ok(id)
    }

    pub fn read_blob(&self, id: &str) -> Option<Vec<u8>> {
        let raw = std::fs::read(self.dir.join("blobs").join(id)).ok()?;
        let mut out = Vec::new();
        flate2::read::DeflateDecoder::new(&raw[..]).read_to_end(&mut out).ok()?;
        Some(out)
    }

    fn append(&self, entry: &Entry) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(self.dir.join("index.jsonl"))?;
        writeln!(f, "{}", serde_json::to_string(entry)?)?;
        Ok(())
    }

    /// Keep `content` (`None`: the file is gone) as the newest version of `path`, unless it is
    /// the same as that. Blocking.
    pub fn record(&self, path: &Path, content: Option<&[u8]>, label: &str) -> Result<()> {
        let Some(rel) = self.rel(path) else { return Ok(()) };
        if content.is_some_and(|c| !keepable(c)) {
            return Ok(());
        }
        let blob = content.map(|c| self.write_blob(c)).transpose()?;
        let time = now();
        let mut entries = self.lock();
        let last = entries.iter().rposition(|e| e.path == rel);
        if let Some(ix) = last {
            if entries[ix].blob == blob {
                return Ok(());
            }
        }
        let merge = label == "Saved" && last.is_some_and(|ix| entries[ix].label == "Saved" && time - entries[ix].time < MERGE_SAVES);
        let entry = Entry { time, path: rel, blob, label: label.to_string(), merge };
        self.append(&entry)?;
        if merge {
            if let Some(ix) = last {
                entries.remove(ix);
            }
        }
        entries.push(Entry { merge: false, ..entry });
        Ok(())
    }

    /// Read `path` from disk and keep it.
    pub fn record_file(&self, path: &Path, label: &str) -> Result<()> {
        match std::fs::metadata(path) {
            Ok(m) if m.is_file() && m.len() <= MAX_FILE_BYTES => {
                let data = std::fs::read(path).with_context(|| path.display().to_string())?;
                self.record(path, Some(&data), label)
            }
            _ => Ok(()),
        }
    }

    /// A file or folder about to be deleted: keep what is in it, then mark it gone.
    pub fn record_deleted(&self, path: &Path) -> Result<()> {
        let files: Vec<PathBuf> = if path.is_dir() {
            walk(path).into_iter().take(MAX_FOLDER_FILES).collect()
        } else {
            vec![path.to_path_buf()]
        };
        for f in files {
            self.record_file(&f, "Before delete")?;
            self.record(&f, None, "Deleted")?;
        }
        Ok(())
    }

    /// A file or folder was renamed / moved: its history goes with it.
    pub fn moved(&self, from: &Path, to: &Path) -> Result<()> {
        let (Some(from), Some(to)) = (self.rel(from), self.rel(to)) else { return Ok(()) };
        let mut entries = self.lock();
        let mut changed = false;
        for e in entries.iter_mut() {
            let new = if e.path == from {
                Some(to.clone())
            } else {
                e.path.strip_prefix(&format!("{from}/")).map(|rest| format!("{to}/{rest}"))
            };
            if let Some(new) = new {
                e.path = new;
                changed = true;
            }
        }
        if changed {
            self.rewrite(&entries)?;
        }
        Ok(())
    }

    fn rewrite(&self, entries: &[Entry]) -> Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        let mut text = String::new();
        for e in entries {
            text.push_str(&serde_json::to_string(e)?);
            text.push('\n');
        }
        crate::fs_util::atomic_write(&self.dir.join("index.jsonl"), text.as_bytes())
    }

    /// Every version, newest first.
    pub fn entries(&self) -> Vec<Entry> {
        let mut out = self.lock().clone();
        out.reverse();
        out
    }

    /// The versions of one file (`/`-separated path in the project), newest first.
    pub fn entries_for(&self, rel: &str) -> Vec<Entry> {
        self.entries().into_iter().filter(|e| e.path == rel).collect()
    }

    /// The versions of the files in a folder, newest first.
    pub fn entries_under(&self, rel: &str) -> Vec<Entry> {
        let prefix = format!("{}/", rel.trim_end_matches('/'));
        self.entries().into_iter().filter(|e| rel.is_empty() || e.path.starts_with(&prefix)).collect()
    }

    /// Drop versions older than 30 days, then the oldest until the blobs fit 300 MB, and
    /// delete blobs nothing refers to. The newest version of each file always stays.
    pub fn prune(&self) -> Result<()> {
        let mut entries = self.lock();
        let cutoff = now() - KEEP_DAYS * 86_400;
        let newest: std::collections::HashMap<String, usize> = entries.iter().enumerate().map(|(i, e)| (e.path.clone(), i)).collect();
        let before = entries.len();
        let mut i = 0;
        entries.retain(|e| {
            let keep = e.time >= cutoff || newest.get(&e.path) == Some(&i);
            i += 1;
            keep
        });
        // Size: oldest first.
        let size = |id: &str| std::fs::metadata(self.dir.join("blobs").join(id)).map(|m| m.len()).unwrap_or(0);
        let mut total: u64 = {
            let mut seen = std::collections::HashSet::new();
            entries.iter().filter_map(|e| e.blob.as_deref()).filter(|b| seen.insert(b.to_string())).map(size).sum()
        };
        while total > MAX_TOTAL_BYTES && entries.len() > 1 {
            let e = entries.remove(0);
            if let Some(b) = e.blob {
                if !entries.iter().any(|o| o.blob.as_deref() == Some(&b)) {
                    total = total.saturating_sub(size(&b));
                }
            }
        }
        if entries.len() != before {
            self.rewrite(&entries)?;
        }
        let used: std::collections::HashSet<&str> = entries.iter().filter_map(|e| e.blob.as_deref()).collect();
        if let Ok(dir) = std::fs::read_dir(self.dir.join("blobs")) {
            for f in dir.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                // Blobs written in the last minute may belong to a record in progress.
                let fresh = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age < Duration::from_secs(60));
                if !used.contains(name.as_str()) && !fresh {
                    let _ = std::fs::remove_file(f.path());
                }
            }
        }
        Ok(())
    }
}

/// Files under `dir`, skipping what version control and builds keep.
fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&d) else { continue };
        for e in read.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if !matches!(name.as_str(), ".git" | "node_modules" | "target" | ".venv" | "__pycache__") {
                    stack.push(p);
                }
            } else {
                out.push(p);
            }
            if out.len() >= MAX_FOLDER_FILES {
                return out;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("graphyne-history-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn versions_are_kept_deduplicated_and_merged() {
        let root = temp("root");
        let state = temp("state");
        let h = LocalHistory::open(&root, &state);
        let f = root.join("src").join("a.txt");
        h.record(&f, Some(b"one"), "Opened").unwrap();
        // The same content again is no new version.
        h.record(&f, Some(b"one"), "Saved").unwrap();
        h.record(&f, Some(b"two"), "Saved").unwrap();
        // A save right after another replaces it.
        h.record(&f, Some(b"three"), "Saved").unwrap();
        let list = h.entries_for("src/a.txt");
        assert_eq!(list.iter().map(|e| e.label.as_str()).collect::<Vec<_>>(), ["Saved", "Opened"]);
        assert_eq!(h.read_blob(list[0].blob.as_deref().unwrap()).unwrap(), b"three");
        assert_eq!(h.read_blob(list[1].blob.as_deref().unwrap()).unwrap(), b"one");
        // The index read back gives the same versions.
        let again = LocalHistory::open(&root, &state);
        assert_eq!(again.entries_for("src/a.txt"), list);
        // Renames carry the history; deletes are kept as versions.
        again.moved(&root.join("src"), &root.join("lib")).unwrap();
        assert_eq!(again.entries_for("lib/a.txt").len(), 2);
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::write(root.join("lib").join("a.txt"), "on disk").unwrap();
        again.record_deleted(&root.join("lib")).unwrap();
        let list = again.entries_for("lib/a.txt");
        assert_eq!(list[0].label, "Deleted");
        assert_eq!(list[0].blob, None);
        assert_eq!(again.read_blob(list[1].blob.as_deref().unwrap()).unwrap(), b"on disk");
        assert_eq!(again.entries_under("lib").len(), 4);
        // Binary and huge files have no history.
        again.record(&root.join("b.bin"), Some(&[0u8, 1, 2]), "Saved").unwrap();
        assert!(again.entries_for("b.bin").is_empty());
        again.prune().unwrap();
        assert_eq!(again.entries_for("lib/a.txt").len(), 4);
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&state);
    }
}
