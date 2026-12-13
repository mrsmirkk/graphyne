//! The extension gallery: a catalog (`extensions.json`) of extensions to install from the
//! Plugins page — by default the one in github.com/mrsmirkk/graphyne-extensions, which anyone
//! adds to with a pull request. Each entry names a zip per platform and its SHA-256; the zip is
//! checked against it, and its plugin.json against the entry (the same id, version and
//! permissions), before the usual install confirmation. Blocking — call from background
//! threads.

use crate::{download, update};
use std::path::{Path, PathBuf};

pub const CATALOG_URL: &str = "https://raw.githubusercontent.com/mrsmirkk/graphyne-extensions/main/extensions.json";
pub const CATALOG_PAGE: &str = "https://github.com/mrsmirkk/graphyne-extensions";
/// What an extension may ask for (plugin.json "permissions").
pub const PERMISSIONS: [&str; 4] = ["os", "io", "ffi", "native"];
const HEADERS: [&str; 1] = ["User-Agent: Graphyne-Gallery"];

#[derive(Clone, Debug, PartialEq)]
pub struct Download {
    pub url: String,
    pub sha256: String,
    pub size: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// The extension's folder in `plugins/`: its name made a slug ("Nord Theme" → nord-theme).
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub description: Option<String>,
    /// Its source (a repository).
    pub homepage: Option<String>,
    pub permissions: Vec<String>,
    /// The package for this computer: its own, or the one for every platform ("any").
    pub download: Option<Download>,
    /// Why it can't be installed here (no package for this computer, a newer Graphyne needed).
    pub unavailable: Option<String>,
}

/// The catalog's address: `GRAPHYNE_GALLERY_URL` (tests), else the setting, else Graphyne's own.
pub fn catalog_url(setting: &str) -> String {
    let env = std::env::var("GRAPHYNE_GALLERY_URL").ok().filter(|u| !u.trim().is_empty());
    env.unwrap_or_else(|| if setting.trim().is_empty() { CATALOG_URL.to_string() } else { setting.trim().to_string() })
}

/// This computer's packages in the catalog: "windows-x64", "linux-x64", "macos-arm64"…
pub fn platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => "windows-x64",
        ("windows", "x86") => "windows-x86",
        ("windows", "aarch64") => "windows-arm64",
        ("linux", "x86_64") => "linux-x64",
        ("linux", "aarch64") => "linux-arm64",
        ("macos", "x86_64") => "macos-x64",
        ("macos", "aarch64") => "macos-arm64",
        _ => "other",
    }
}

fn platform_name(platform: &str) -> &str {
    match platform.split('-').next() {
        Some("windows") => "Windows",
        Some("linux") => "Linux",
        Some("macos") => "macOS",
        _ => platform,
    }
}

/// Download the catalog at `url` and read it.
pub fn fetch(url: &str) -> Result<Vec<Entry>, String> {
    let text = download::get_text(url, &HEADERS)?;
    parse(&text, platform(), &update::current_version())
}

/// "nord-theme": lowercase letters and digits, words joined by single hyphens.
fn is_id(id: &str) -> bool {
    !id.is_empty() && id.split('-').all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit()))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn version(v: &str) -> Option<semver::Version> {
    semver::Version::parse(v.trim().trim_start_matches('v')).ok()
}

/// The catalog `json` for a computer of `platform` running Graphyne `current`, by name. An entry
/// that can't be read is left out (and logged), not the whole catalog.
pub fn parse(json: &str, platform: &str, current: &str) -> Result<Vec<Entry>, String> {
    let root: serde_json::Value = serde_json::from_str(json).map_err(|e| format!("the catalog can't be read: {e}"))?;
    let list = root["extensions"].as_array().ok_or("the catalog has no \"extensions\" list")?;
    let current = version(current);
    let mut out = Vec::new();
    for e in list {
        match entry(e, platform, current.as_ref()) {
            // The first of two with one id counts.
            Ok(entry) if out.iter().any(|o: &Entry| o.id == entry.id) => log::warn!("gallery: {} is listed twice", entry.id),
            Ok(entry) => out.push(entry),
            Err(why) => log::warn!("gallery: {} left out: {why}", e["id"].as_str().unwrap_or("an entry")),
        }
    }
    // By name; what can't be installed here last.
    out.sort_by_key(|e| (e.unavailable.is_some(), e.name.to_lowercase()));
    Ok(out)
}

fn entry(e: &serde_json::Value, platform: &str, current: Option<&semver::Version>) -> Result<Entry, String> {
    let text = |k: &str| e[k].as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let id = text("id").ok_or("no id")?;
    if !is_id(&id) {
        return Err(format!("the id {id:?} isn't a folder name like \"nord-theme\""));
    }
    let name = text("name").ok_or("no name")?;
    let version = text("version").filter(|v| self::version(v).is_some()).ok_or("no version (like 1.0.0)")?;
    let permissions: Vec<String> = e["permissions"].as_array().map(|a| a.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
    if let Some(p) = permissions.iter().find(|p| !PERMISSIONS.contains(&p.as_str())) {
        return Err(format!("unknown permission {p:?}"));
    }
    let downloads = &e["downloads"];
    let package = [platform, "any"].into_iter().find_map(|key| downloads.get(key));
    let download = match package {
        Some(d) => {
            let url = d["url"].as_str().filter(|u| u.starts_with("https://") || u.starts_with("file://")).ok_or("a download without an https:// url")?;
            let sha256 = d["sha256"].as_str().map(str::to_ascii_lowercase).filter(|h| is_sha256(h)).ok_or("a download without its sha256")?;
            Some(Download { url: url.to_string(), sha256, size: d["size"].as_u64() })
        }
        None => None,
    };
    let needs = text("min_graphyne").filter(|min| matches!((self::version(min), current), (Some(min), Some(cur)) if *cur < min));
    let unavailable = match (&download, needs) {
        (_, Some(min)) => Some(format!("Needs Graphyne {min} or newer")),
        (None, None) => Some(format!("No package for {}", platform_name(platform))),
        _ => None,
    };
    Ok(Entry { id, name, version, author: text("author"), description: text("description"), homepage: text("homepage").filter(|h| h.starts_with("https://")), permissions, download, unavailable })
}

/// The catalog offers a newer version than the installed one (`None`: installed without one).
pub fn is_newer(offered: &str, installed: Option<&str>) -> bool {
    let Some(installed) = installed else { return true };
    match (version(offered), version(installed)) {
        (Some(o), Some(i)) => o > i,
        _ => offered.trim() != installed.trim(),
    }
}

/// Download `entry`'s package into `dir` (emptied first), check it against its SHA-256 and
/// unpack it. Returns the unpacked folder.
pub fn download(entry: &Entry, dir: &Path) -> Result<PathBuf, String> {
    let d = entry.download.as_ref().ok_or_else(|| entry.unavailable.clone().unwrap_or_else(|| "no package".into()))?;
    let _ = std::fs::remove_dir_all(dir);
    download::fetch_unpacked(&d.url, &d.sha256, dir).map_err(|e| {
        if e.starts_with("the file's SHA-256") {
            log::warn!("gallery {} {}: {e}", entry.id, entry.version);
            "the download doesn't match the SHA-256 in the catalog (damaged or changed since it was listed)".to_string()
        } else {
            e
        }
    })
}

/// The unpacked package is what the catalog says it is: the same folder name, version and
/// permissions (it may ask for fewer, never for more).
pub fn check_package(entry: &Entry, id: &str, version: Option<&str>, requested: &[String]) -> Result<(), String> {
    if id != entry.id {
        return Err(format!("the package is {id}, the catalog lists {}", entry.id));
    }
    if version.map(str::trim) != Some(entry.version.as_str()) {
        return Err(format!("the package is version {}, the catalog lists {}", version.unwrap_or("(none)"), entry.version));
    }
    if let Some(p) = requested.iter().find(|p| !entry.permissions.contains(p)) {
        return Err(format!("the package asks for \"{p}\", which the catalog doesn't list"));
    }
    Ok(())
}

/// Download a zip from an address the user typed into `dir` (emptied first). Returns the zip.
pub fn fetch_zip(url: &str, dir: &Path) -> Result<PathBuf, String> {
    let url = url.trim();
    if url.starts_with("http://") {
        return Err("use an https:// address (a plain http download can be changed on the way)".into());
    }
    if !(url.starts_with("https://") || url.starts_with("file://")) {
        return Err("that isn't an address of a .zip (https://…)".into());
    }
    let last = url.split(['?', '#']).next().unwrap_or_default().rsplit('/').next().unwrap_or_default();
    let stem: String = last.trim_end_matches(".zip").chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).collect();
    let stem = if stem.is_empty() { "extension".to_string() } else { stem };
    let _ = std::fs::remove_dir_all(dir);
    let zip = dir.join(format!("{stem}.zip"));
    download::fetch_unchecked(url, &zip)?;
    Ok(zip)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn catalog() -> String {
        format!(
            r#"{{ "schema": 1, "extensions": [
              {{ "id": "zig", "name": "Zig", "version": "0.2.0", "author": "Graphyne examples", "permissions": ["native"],
                 "homepage": "https://github.com/mrsmirkk/graphyne/tree/main/extensions/zig",
                 "downloads": {{ "windows-x64": {{ "url": "https://example.com/zig.zip", "sha256": "{}", "size": 300000 }} }} }},
              {{ "id": "nord-theme", "name": "Nord Theme", "version": "1.0.0", "description": "Arctic",
                 "downloads": {{ "any": {{ "url": "https://example.com/nord.zip", "sha256": "{SHA}" }} }} }},
              {{ "id": "future", "name": "Future", "version": "1.0.0", "min_graphyne": "0.2.0",
                 "downloads": {{ "any": {{ "url": "https://example.com/f.zip", "sha256": "{SHA}" }} }} }},
              {{ "id": "Bad Id", "name": "Bad", "version": "1.0.0" }},
              {{ "id": "rooty", "name": "Rooty", "version": "1.0.0", "permissions": ["root"] }},
              {{ "id": "plain", "name": "Plain", "version": "1.0.0", "downloads": {{ "any": {{ "url": "http://example.com/p.zip", "sha256": "{SHA}" }} }} }}
            ] }}"#,
            SHA.to_uppercase()
        )
    }

    #[test]
    fn reads_the_catalog_for_this_computer() {
        let list = parse(&catalog(), "windows-x64", "0.1.0-alpha.21").unwrap();
        let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
        // By name, what can't be installed here last; a bad id, an unknown permission and a
        // plain-http download are left out.
        assert_eq!(ids, ["nord-theme", "zig", "future"]);
        let zig = &list[1];
        assert_eq!(zig.permissions, ["native"]);
        assert_eq!(zig.download, Some(Download { url: "https://example.com/zig.zip".into(), sha256: SHA.into(), size: Some(300_000) }));
        assert_eq!(zig.unavailable, None);
        assert_eq!(list[0].download.as_ref().map(|d| d.url.as_str()), Some("https://example.com/nord.zip"));
        assert_eq!(list[2].unavailable.as_deref(), Some("Needs Graphyne 0.2.0 or newer"));
        assert_eq!(parse(&catalog(), "windows-x64", "0.2.0").unwrap()[0].unavailable, None);

        // Zig has no package for Linux; the theme ("any") has.
        let linux = parse(&catalog(), "linux-x64", "0.1.0-alpha.21").unwrap();
        let linux: Vec<(&str, Option<&str>)> = linux.iter().map(|e| (e.id.as_str(), e.unavailable.as_deref())).collect();
        assert_eq!(linux, [("nord-theme", None), ("future", Some("Needs Graphyne 0.2.0 or newer")), ("zig", Some("No package for Linux"))]);
        assert!(parse("[]", "windows-x64", "0.1.0").is_err());
    }

    #[test]
    fn compares_versions_and_checks_packages() {
        assert!(is_newer("0.2.0", Some("0.1.0")));
        assert!(is_newer("0.10.0", Some("0.9.0")));
        assert!(!is_newer("0.1.0", Some("0.1.0")));
        assert!(!is_newer("0.1.0", Some("0.2.0")));
        assert!(is_newer("1.0.0", None));
        assert!(is_newer("2024.1", Some("2023.9")), "not semver: any other version");

        let zig = parse(&catalog(), "windows-x64", "0.1.0").unwrap().remove(1);
        assert!(check_package(&zig, "zig", Some("0.2.0"), &["native".into()]).is_ok());
        assert!(check_package(&zig, "zig", Some("0.2.0"), &[]).is_ok(), "fewer permissions are fine");
        assert!(check_package(&zig, "zig", Some("0.1.0"), &[]).unwrap_err().contains("version 0.1.0"));
        assert!(check_package(&zig, "zag", Some("0.2.0"), &[]).unwrap_err().contains("zag"));
        assert!(check_package(&zig, "zig", Some("0.2.0"), &["os".into()]).unwrap_err().contains("\"os\""));
    }

    #[test]
    fn addresses_and_ids() {
        assert!(is_id("nord-theme") && is_id("zig") && is_id("c2"));
        assert!(!is_id("Nord") && !is_id("a--b") && !is_id("-a") && !is_id("") && !is_id("a_b"));
        let dir = std::env::temp_dir().join(format!("graphyne-gallery-test-{}", std::process::id()));
        assert!(fetch_zip("http://example.com/x.zip", &dir).unwrap_err().contains("https://"));
        assert!(fetch_zip("C:\\x.zip", &dir).is_err());
        assert_eq!(catalog_url(""), std::env::var("GRAPHYNE_GALLERY_URL").unwrap_or_else(|_| CATALOG_URL.into()));
    }

    /// The published catalog and its packages (run by hand:
    /// `cargo test -p graphyne-core gallery -- --ignored`).
    #[test]
    #[ignore]
    fn the_published_catalog_installs() {
        let list = fetch(CATALOG_URL).unwrap();
        let nord = list.iter().find(|e| e.id == "nord-theme").expect("nord-theme is listed");
        assert_eq!(nord.unavailable, None);
        let dir = std::env::temp_dir().join(format!("graphyne-gallery-live-{}", std::process::id()));
        let unpacked = download(nord, &dir).unwrap();
        assert!(unpacked.join("nord-theme").join("init.lua").is_file());
        let _ = std::fs::remove_dir_all(&dir);
        println!("{list:#?}");
    }

    #[test]
    fn downloads_and_unpacks_a_file_url() {
        let base = std::env::temp_dir().join(format!("graphyne-gallery-dl-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src").join("hello");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(src.join("init.lua"), "-- hi").unwrap();
        let zip = base.join("hello-1.0.0.zip");
        let out = std::process::Command::new(download::system_tool("tar")).arg("-a").arg("-cf").arg(&zip).arg("-C").arg(base.join("src")).arg("hello").output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let url = format!("file:///{}", zip.display().to_string().replace('\\', "/"));
        let sha256 = download::sha256_hex(&zip).unwrap();
        let mut entry = Entry {
            id: "hello".into(),
            name: "Hello".into(),
            version: "1.0.0".into(),
            author: None,
            description: None,
            homepage: None,
            permissions: vec![],
            download: Some(Download { url: url.clone(), sha256, size: None }),
            unavailable: None,
        };
        let unpacked = download(&entry, &base.join("dl")).unwrap();
        assert!(unpacked.join("hello").join("init.lua").is_file());
        // Changed since it was listed.
        entry.download.as_mut().unwrap().sha256 = SHA.into();
        assert!(download(&entry, &base.join("dl")).unwrap_err().contains("SHA-256"));
        // Typed by the user: no check, kept as a zip.
        let got = fetch_zip(&url, &base.join("typed")).unwrap();
        assert_eq!(got.file_name().unwrap(), "hello-1.0.0.zip");
        let _ = std::fs::remove_dir_all(&base);
    }
}
