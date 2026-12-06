//! Unpacking .zip / .vsix archives without the system's tar: Windows' tar (bsdtar) reads them,
//! GNU tar on Linux does not. Stored and deflated entries, Zip64 sizes, Unix permissions and
//! symbolic links. Entries that would land outside the target folder are refused. The archive's
//! SHA-256 is checked before this runs, so entry checksums are not checked again.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

/// Whether the file starts like a zip archive.
pub fn is_zip(path: &Path) -> bool {
    let mut head = [0u8; 4];
    File::open(path).and_then(|mut f| f.read_exact(&mut head)).is_ok() && head == *b"PK\x03\x04"
}

struct Entry {
    name: String,
    method: u16,
    compressed: u64,
    offset: u64,
    /// Unix mode bits, when the archive was made on Unix.
    mode: Option<u32>,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap())
}

fn read_at(file: &mut File, at: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    file.seek(SeekFrom::Start(at)).and_then(|_| file.read_exact(&mut buf)).map_err(|e| format!("reading the archive: {e}"))?;
    Ok(buf)
}

/// The central directory: (number of entries, where it starts, its size).
fn directory(file: &mut File) -> Result<(u64, u64, u64), String> {
    let len = file.metadata().map_err(|e| e.to_string())?.len();
    // The end record is 22 bytes plus a comment of up to 64 KB.
    let tail_len = len.min(22 + 65_535);
    let tail = read_at(file, len - tail_len, tail_len as usize)?;
    let end = (0..tail.len().saturating_sub(21)).rev().find(|&i| tail[i..i + 4] == *b"PK\x05\x06").ok_or("not a zip archive (no central directory)")?;
    let (mut count, mut size, mut start) = (u16_at(&tail, end + 10) as u64, u32_at(&tail, end + 12) as u64, u32_at(&tail, end + 16) as u64);
    // Zip64: a locator right before the end record points to the 64-bit end record.
    if (count == 0xFFFF || size == 0xFFFF_FFFF || start == 0xFFFF_FFFF) && end >= 20 && tail[end - 20..end - 16] == *b"PK\x06\x07" {
        let at = u64_at(&tail, end - 20 + 8);
        let rec = read_at(file, at, 56)?;
        if rec[..4] != *b"PK\x06\x06" {
            return Err("broken Zip64 archive".into());
        }
        (count, size, start) = (u64_at(&rec, 32), u64_at(&rec, 40), u64_at(&rec, 48));
    }
    Ok((count, start, size))
}

fn entries(file: &mut File) -> Result<Vec<Entry>, String> {
    let (count, start, size) = directory(file)?;
    let dir = read_at(file, start, usize::try_from(size).map_err(|_| "archive too large")?)?;
    let mut out = Vec::new();
    let mut at = 0usize;
    for _ in 0..count {
        if at + 46 > dir.len() || dir[at..at + 4] != *b"PK\x01\x02" {
            return Err("broken zip archive (central directory)".into());
        }
        let made_on = u16_at(&dir, at + 4) >> 8;
        let method = u16_at(&dir, at + 10);
        let mut compressed = u32_at(&dir, at + 20) as u64;
        let uncompressed = u32_at(&dir, at + 24);
        let (name_len, extra_len, comment_len) = (u16_at(&dir, at + 28) as usize, u16_at(&dir, at + 30) as usize, u16_at(&dir, at + 32) as usize);
        let external = u32_at(&dir, at + 38);
        let mut offset = u32_at(&dir, at + 42) as u64;
        let name_end = at + 46 + name_len;
        if name_end + extra_len > dir.len() {
            return Err("broken zip archive (entry name)".into());
        }
        let name = String::from_utf8_lossy(&dir[at + 46..name_end]).replace('\\', "/");
        // Zip64 extra field: the 64-bit values, in this order, of the fields that are all ones.
        let mut extra = &dir[name_end..name_end + extra_len];
        while extra.len() >= 4 {
            let (id, len) = (u16_at(extra, 0), u16_at(extra, 2) as usize);
            let data = &extra[4..(4 + len).min(extra.len())];
            if id == 1 {
                let mut values = data.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap()));
                if uncompressed == 0xFFFF_FFFF {
                    values.next();
                }
                if compressed == 0xFFFF_FFFF {
                    compressed = values.next().unwrap_or(compressed);
                }
                if offset == 0xFFFF_FFFF {
                    offset = values.next().unwrap_or(offset);
                }
            }
            extra = &extra[(4 + len).min(extra.len())..];
        }
        out.push(Entry { name, method, compressed, offset, mode: (made_on == 3).then_some(external >> 16) });
        at = name_end + extra_len + comment_len;
    }
    Ok(out)
}

/// The entry's place inside `into`, or None for a name that would leave it.
fn target(into: &Path, name: &str) -> Option<PathBuf> {
    let mut out = into.to_path_buf();
    for part in Path::new(name.trim_end_matches('/')).components() {
        match part {
            Component::Normal(p) => out.push(p),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (out != into).then_some(out)
}

/// Unpack `archive` into the folder `into` (which exists).
pub fn extract(archive: &Path, into: &Path) -> Result<(), String> {
    let mut file = File::open(archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    for entry in entries(&mut file)? {
        let Some(dest) = target(into, &entry.name) else {
            if entry.name.trim_matches('/').is_empty() {
                continue;
            }
            return Err(format!("the archive has an entry outside its folder: {}", entry.name));
        };
        if entry.name.ends_with('/') {
            std::fs::create_dir_all(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
            continue;
        }
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let local = read_at(&mut file, entry.offset, 30)?;
        if local[..4] != *b"PK\x03\x04" {
            return Err(format!("broken zip archive (entry {})", entry.name));
        }
        let data = entry.offset + 30 + u16_at(&local, 26) as u64 + u16_at(&local, 28) as u64;
        file.seek(SeekFrom::Start(data)).map_err(|e| e.to_string())?;
        let raw = BufReader::new((&mut file).take(entry.compressed));
        let mut reader: Box<dyn Read + '_> = match entry.method {
            0 => Box::new(raw),
            8 => Box::new(flate2::read::DeflateDecoder::new(raw)),
            m => return Err(format!("{}: compression method {m} is not supported", entry.name)),
        };
        let mode = entry.mode.unwrap_or(0);
        if mode & 0o170000 == 0o120000 {
            let mut link = String::new();
            reader.read_to_string(&mut link).map_err(|e| format!("{}: {e}", entry.name))?;
            symlink(&link, &dest, into)?;
            continue;
        }
        let mut out = File::create(&dest).map_err(|e| format!("{}: {e}", dest.display()))?;
        std::io::copy(&mut reader, &mut out).map_err(|e| format!("{}: {e}", entry.name))?;
        set_mode(&dest, mode);
    }
    Ok(())
}

/// Whether a link at `dest` pointing to `link` stays inside `into`.
#[cfg_attr(not(unix), allow(dead_code))]
fn link_inside(link: &str, dest: &Path, into: &Path) -> bool {
    let Some(mut at) = dest.parent().map(Path::to_path_buf) else { return false };
    for part in Path::new(link).components() {
        match part {
            Component::Normal(p) => at.push(p),
            Component::CurDir => {}
            Component::ParentDir => {
                if !at.pop() {
                    return false;
                }
            }
            _ => return false,
        }
    }
    at.starts_with(into)
}

#[cfg(unix)]
fn symlink(link: &str, dest: &Path, into: &Path) -> Result<(), String> {
    if !link_inside(link, dest, into) {
        return Err(format!("the archive has a link outside its folder: {link}"));
    }
    let _ = std::fs::remove_file(dest);
    std::os::unix::fs::symlink(link, dest).map_err(|e| format!("{}: {e}", dest.display()))
}

#[cfg(not(unix))]
fn symlink(_link: &str, dest: &Path, _into: &Path) -> Result<(), String> {
    Err(format!("{}: symbolic links in archives are not supported here", dest.display()))
}

#[cfg(unix)]
fn set_mode(dest: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    if mode & 0o111 != 0 {
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755));
    }
}

#[cfg(not(unix))]
fn set_mode(_dest: &Path, _mode: u32) {}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// A zip with the given (name, data, deflated, unix mode) entries.
    fn zip(entries: &[(&str, &[u8], bool, u32)]) -> Vec<u8> {
        let (mut out, mut dir) = (Vec::new(), Vec::new());
        for &(name, data, deflate, mode) in entries {
            let body = if deflate {
                let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
                enc.write_all(data).unwrap();
                enc.finish().unwrap()
            } else {
                data.to_vec()
            };
            let offset = out.len() as u32;
            let method: u16 = if deflate { 8 } else { 0 };
            out.extend_from_slice(b"PK\x03\x04");
            out.extend_from_slice(&[20, 0, 0, 0]);
            out.extend_from_slice(&method.to_le_bytes());
            out.extend_from_slice(&[0; 8]); // time, date, crc
            out.extend_from_slice(&(body.len() as u32).to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&(name.len() as u16).to_le_bytes());
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(name.as_bytes());
            out.extend_from_slice(&body);
            dir.extend_from_slice(b"PK\x01\x02");
            dir.extend_from_slice(&[20, 3, 20, 0, 0, 0]); // made on Unix
            dir.extend_from_slice(&method.to_le_bytes());
            dir.extend_from_slice(&[0; 8]);
            dir.extend_from_slice(&(body.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(data.len() as u32).to_le_bytes());
            dir.extend_from_slice(&(name.len() as u16).to_le_bytes());
            dir.extend_from_slice(&[0; 8]); // extra, comment, disk, internal
            dir.extend_from_slice(&(mode << 16).to_le_bytes());
            dir.extend_from_slice(&offset.to_le_bytes());
            dir.extend_from_slice(name.as_bytes());
        }
        let start = out.len() as u32;
        out.extend_from_slice(&dir);
        out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        out.extend_from_slice(&(dir.len() as u32).to_le_bytes());
        out.extend_from_slice(&start.to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("graphyne-unzip-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn unpacks_stored_and_deflated_entries() {
        let dir = temp("ok");
        let archive = dir.join("a.vsix");
        let text = "fn main() {}\n".repeat(50);
        std::fs::write(&archive, zip(&[("extension/", b"", false, 0o40755), ("extension/adapter/codelldb", text.as_bytes(), true, 0o100755), ("extension/README.md", b"hi", false, 0o100644)])).unwrap();
        assert!(is_zip(&archive));
        let into = dir.join("out");
        std::fs::create_dir_all(&into).unwrap();
        extract(&archive, &into).unwrap();
        assert_eq!(std::fs::read_to_string(into.join("extension/adapter/codelldb")).unwrap(), text);
        assert_eq!(std::fs::read_to_string(into.join("extension/README.md")).unwrap(), "hi");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &str| std::fs::metadata(into.join(p)).unwrap().permissions().mode() & 0o111;
            assert_ne!(mode("extension/adapter/codelldb"), 0);
            assert_eq!(mode("extension/README.md"), 0);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refuses_entries_outside_the_folder() {
        let dir = temp("slip");
        let archive = dir.join("bad.zip");
        std::fs::write(&archive, zip(&[("../evil.txt", b"x", false, 0o100644)])).unwrap();
        let into = dir.join("out");
        std::fs::create_dir_all(&into).unwrap();
        assert!(extract(&archive, &into).unwrap_err().contains("outside"));
        assert!(!dir.join("evil.txt").exists());
        let tar = dir.join("x.tar.gz");
        std::fs::write(&tar, b"\x1f\x8b\x08\0").unwrap();
        assert!(!is_zip(&tar));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn links_stay_inside() {
        let into = Path::new("/t/out");
        assert!(link_inside("liblldb.so.20", Path::new("/t/out/lib/liblldb.so"), into));
        assert!(link_inside("../lib/x", Path::new("/t/out/bin/x"), into));
        assert!(!link_inside("../../x", Path::new("/t/out/bin/x"), into));
        assert!(!link_inside("/etc/passwd", Path::new("/t/out/x"), into));
    }
}
