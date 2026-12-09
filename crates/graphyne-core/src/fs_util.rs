//! Filesystem helpers (blocking — call from background executors only).

use anyhow::{Context, Result};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// A folder for build outputs that only this user writes: the temp folder on Windows (already
/// per user), `~/.cache/graphyne/tmp` elsewhere — `/tmp` is shared, and a file another user left
/// there can't be replaced.
pub fn user_temp_dir() -> PathBuf {
    if cfg!(windows) {
        return std::env::temp_dir();
    }
    match dirs::cache_dir() {
        Some(cache) => {
            let dir = cache.join("graphyne").join("tmp");
            let _ = std::fs::create_dir_all(&dir);
            dir
        }
        None => std::env::temp_dir(),
    }
}

/// Atomically replace `path` with `contents`: write a sibling temp file, fsync, rename. Each
/// write has its own temp file, so two writers of one file (a project's layout saved in the
/// background while its window closes) never write into each other's: the last rename wins.
pub fn atomic_write(path: &Path, contents: &[u8]) -> Result<()> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let dir = path.parent().context("file has no parent directory")?;
    let file_name = path.file_name().context("file has no name")?.to_string_lossy();
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".{file_name}.{}-{n}.graphyne-tmp", std::process::id()));
    {
        let mut f = std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(contents)?;
        f.sync_all()?;
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(err).with_context(|| format!("replacing {}", path.display()));
    }
    Ok(())
}

/// Heuristic binary sniff: a NUL byte or a high ratio of control chars in the first 8 KiB.
pub fn is_probably_binary(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else { return false };
    let mut buf = [0u8; 8192];
    let Ok(n) = f.read(&mut buf) else { return false };
    let head = &buf[..n];
    if head.contains(&0) {
        return true;
    }
    if std::str::from_utf8(head).is_ok() {
        return false;
    }
    let control = head.iter().filter(|b| **b < 0x09 || (**b > 0x0D && **b < 0x20)).count();
    n > 0 && control * 10 > n
}

/// Read a text file, replacing invalid UTF-8.
pub fn read_text_lossy(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
    Ok(match String::from_utf8(bytes) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    })
}

/// Memory-map a file read-only (hex viewer).
pub fn map_file(path: &Path) -> Result<memmap2::Mmap> {
    let f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    // SAFETY: the mapping is read-only; concurrent external truncation is the only hazard
    // and is accepted for an inspection view (memmap2 documents this contract).
    let map = unsafe { memmap2::Mmap::map(&f)? };
    Ok(map)
}

/// Write bytes in place at `offset` (hex editor).
pub fn patch_bytes(path: &Path, offset: u64, bytes: &[u8]) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut f = std::fs::OpenOptions::new().write(true).open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two writers of one file at once (a layout saved in the background while the window
    /// closes): every write succeeds and the file ends up whole, one writer's contents.
    #[test]
    fn concurrent_atomic_writes_of_one_file() {
        let dir = std::env::temp_dir().join(format!("graphyne-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let writers: Vec<_> = (0..4u8)
            .map(|w| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let contents = vec![b'a' + w; 64 * 1024];
                    for _ in 0..50 {
                        atomic_write(&path, &contents).unwrap();
                    }
                })
            })
            .collect();
        for w in writers {
            w.join().unwrap();
        }
        let data = std::fs::read(&path).unwrap();
        assert_eq!(data.len(), 64 * 1024);
        assert!(data.iter().all(|&b| b == data[0]));
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).map(|e| e.file_name()).collect();
        assert_eq!(left.len(), 1, "temp files left: {left:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
