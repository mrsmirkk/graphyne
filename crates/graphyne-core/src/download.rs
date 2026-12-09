//! Pinned downloads of helper tools (the JavaScript debugger, uv): the file is checked
//! against a known SHA-256 and unpacked next to its final place, so a broken or tampered
//! download leaves nothing behind. Uses the system's own curl and tar (Windows 10+, which
//! unpack both .tar.gz and .zip; elsewhere Graphyne unpacks zips itself). Blocking — call from
//! background threads.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// A program that ships with the OS (`%SystemRoot%\System32\<name>.exe` on Windows), so a
/// same-named file elsewhere on PATH is never picked up.
pub fn system_tool(name: &str) -> PathBuf {
    if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        root.join("System32").join(format!("{name}.exe"))
    } else {
        PathBuf::from(name)
    }
}

/// Why curl didn't start: not installed (a minimal Linux has none; Windows 10+ and macOS
/// always do) says so and what to install, anything else as it is.
pub fn curl_error(e: std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::NotFound {
        "curl isn't installed, and Graphyne downloads with it: install the curl package (sudo apt install curl, sudo dnf install curl)".to_string()
    } else {
        format!("curl: {e}")
    }
}

pub fn sha256_hex(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
    Ok(format!("{:x}", Sha256::digest(&bytes)))
}

fn hidden(program: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.stdin(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd
}

/// `url` into `to` with the system's curl. A connection the server drops halfway (Eclipse's
/// mirrors do) is resumed, a few times, from where it stopped.
fn curl(url: &str, to: &Path) -> Result<(), String> {
    let _ = std::fs::remove_file(to);
    let mut last = String::new();
    for _ in 0..4 {
        let out = hidden(&system_tool("curl"))
            .args(["-fsSL", "--retry", "2", "--connect-timeout", "15", "-C", "-", "-o"])
            .arg(to)
            .arg(url)
            .output()
            .map_err(curl_error)?;
        if out.status.success() {
            return Ok(());
        }
        last = String::from_utf8_lossy(&out.stderr).trim().to_string();
        // 22: an HTTP error (404…), which trying again won't fix.
        if out.status.code() == Some(22) {
            break;
        }
    }
    let _ = std::fs::remove_file(to);
    Err(last)
}

/// Download `url` to `to` as it is, with nothing to check it against (a file the user pointed
/// to themselves).
pub fn fetch_unchecked(url: &str, to: &Path) -> Result<(), String> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    curl(url, to)
}

/// The body of `url` (an API answer or a checksum file: small) with the system's curl.
pub fn get_text(url: &str, headers: &[&str]) -> Result<String, String> {
    let mut cmd = hidden(&system_tool("curl"));
    cmd.args(["-fsSL", "--retry", "2", "--connect-timeout", "15", "--max-time", "60"]);
    for header in headers {
        cmd.arg("-H").arg(header);
    }
    let out = cmd.arg(url).output().map_err(curl_error)?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(if err.is_empty() { format!("curl failed ({})", out.status) } else { err });
    }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

/// Download one file (no archive) to `dest`, checked against its SHA-256 first.
pub fn fetch_file(url: &str, sha256: &str, dest: &Path) -> Result<(), String> {
    let dir = dest.parent().ok_or("no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let part = dest.with_extension("part");
    curl(url, &part)?;
    let hash = sha256_hex(&part)?;
    if hash != sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("the file's SHA-256 is {hash}, expected {sha256}"));
    }
    std::fs::rename(&part, dest).map_err(|e| format!("{}: {e}", dest.display()))
}

/// Download `url` into `dir`, check its SHA-256 and unpack it into `dir/unpacking` (emptied
/// first). Returns that folder: the caller moves what it needs out of it and removes it.
pub fn fetch_unpacked(url: &str, sha256: &str, dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let archive = dir.join("download.part");
    curl(url, &archive)?;
    let hash = sha256_hex(&archive)?;
    if hash != sha256 {
        let _ = std::fs::remove_file(&archive);
        return Err(format!("the file's SHA-256 is {hash}, expected {sha256}"));
    }
    let staging = dir.join("unpacking");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let unpacked = unpack(&archive, &staging);
    let _ = std::fs::remove_file(&archive);
    if let Err(e) = unpacked {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("unpacking failed: {e}"));
    }
    Ok(staging)
}

/// Unpack a .zip / .vsix / .tar.gz `archive` into the existing folder `into`. Windows' tar reads
/// all of them; GNU tar has no zip support, so zips are unpacked by Graphyne itself there.
pub fn unpack(archive: &Path, into: &Path) -> Result<(), String> {
    if !cfg!(windows) && crate::unzip::is_zip(archive) {
        return crate::unzip::extract(archive, into);
    }
    let out = hidden(&system_tool("tar")).arg("-xf").arg(archive).arg("-C").arg(into).output().map_err(|e| format!("tar: {e}"))?;
    if out.status.success() { Ok(()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_missing_curl_says_what_to_install() {
        let e = super::curl_error(std::io::Error::from(std::io::ErrorKind::NotFound));
        assert!(e.contains("install the curl package"), "{e}");
        assert_eq!(super::curl_error(std::io::Error::other("busy")), "curl: busy");
    }
}
