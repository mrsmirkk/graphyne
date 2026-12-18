//! Updates from the project's GitHub releases: is there a newer Graphyne, download and check
//! its package, and put it in place of the running copy. Windows lets a running exe (or a
//! loaded DLL) be renamed but not overwritten, so every file the package replaces is renamed
//! to `<name>.old-update` first; the next start removes those. On macOS the whole
//! `Graphyne.app` is swapped for the new one (the old bundle becomes `Graphyne.app.old-update`
//! next to it). An AppImage is replaced by the new one; a copy the Windows installer or the
//! Linux `.deb` put in place is updated by running the new version's installer or package.
//! Blocking — call from background threads.

use crate::download;
use std::path::{Path, PathBuf};

pub const REPO: &str = "mrsmirkk/graphyne";
pub const RELEASES_PAGE: &str = "https://github.com/mrsmirkk/graphyne/releases";
/// What a replaced file is renamed to until the next start removes it.
const OLD_SUFFIX: &str = ".old-update";
const HEADERS: [&str; 3] = ["Accept: application/vnd.github+json", "X-GitHub-Api-Version: 2022-11-28", "User-Agent: Graphyne-Updater"];

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    /// "0.1.0-alpha.19" (the tag without its "v").
    pub version: String,
    /// The release's page (its notes).
    pub page: String,
    pub zip_url: String,
    pub zip_name: String,
    pub size: u64,
    /// The package's SHA-256 as GitHub lists it, or the URL of its `.sha256` file.
    pub sha256: Option<String>,
    pub sha256_url: Option<String>,
}

/// A new bug report on GitHub with this copy's version and system filled in (nothing else:
/// no paths, no names). The fields are those of `.github/ISSUE_TEMPLATE/bug_report.yml`.
pub fn problem_report_url() -> String {
    let system = format!("{} {}", std::env::consts::OS, std::env::consts::ARCH);
    format!(
        "https://github.com/{REPO}/issues/new?template=bug_report.yml&version={}&system={}",
        query_value(&current_version()),
        query_value(&system)
    )
}

/// `text` as a URL query value: letters, digits and `-._~` as they are, the rest as `%XX`.
fn query_value(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The running version (`GRAPHYNE_UPDATE_CURRENT` pretends another one, for tests).
pub fn current_version() -> String {
    std::env::var("GRAPHYNE_UPDATE_CURRENT").ok().filter(|v| !v.trim().is_empty()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// The package of this computer's build: `Graphyne-<version>-<suffix>`. A copy the Windows
/// installer or the `.deb` put in place updates through the new installer or package; an
/// AppImage through the new AppImage.
fn package_suffix() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64" | "x86") if app_dir().is_some_and(|d| installed_by_setup(&d)) => Some(SETUP_SUFFIX),
        ("windows", "x86_64") => Some("-windows-x64.zip"),
        ("windows", "x86") => Some("-windows-x86.zip"),
        ("linux", "x86_64") if appimage().is_some() => Some(APPIMAGE_SUFFIX),
        ("linux", "x86_64") if app_dir().is_some_and(|d| installed_by_deb(&d)) => Some(DEB_SUFFIX),
        ("linux", "x86_64") => Some("-linux-x64.tar.gz"),
        ("macos", "aarch64") => Some("-macos-arm64.zip"),
        ("macos", "x86_64") => Some("-macos-x64.zip"),
        _ => None,
    }
}

/// This computer has a package Graphyne can download and put over itself (on macOS: Graphyne
/// runs from its `.app`, not as a bare program).
pub fn can_update_itself() -> bool {
    package_suffix().is_some() && (!cfg!(target_os = "macos") || app_dir().as_deref().and_then(bundle_of).is_some())
}

/// The `.app` bundle whose `Contents/MacOS` is `app_dir`.
pub fn bundle_of(app_dir: &Path) -> Option<PathBuf> {
    let contents = app_dir.parent()?;
    let bundle = contents.parent()?;
    let is_bundle = app_dir.file_name()? == "MacOS" && contents.file_name()? == "Contents" && bundle.extension().is_some_and(|e| e.eq_ignore_ascii_case("app"));
    is_bundle.then(|| bundle.to_path_buf())
}

/// The installer of this build: 32-bit Graphyne updates to the 32-bit one.
const SETUP_SUFFIX: &str = if cfg!(target_arch = "x86") { "-windows-x86-setup.exe" } else { "-windows-x64-setup.exe" };

/// The installer (`Graphyne-<version>-windows-x64-setup.exe`) put this copy in `app_dir`: its
/// uninstaller is next to graphyne.exe.
pub fn installed_by_setup(app_dir: &Path) -> bool {
    cfg!(windows) && app_dir.join("unins000.exe").is_file()
}

const DEB_SUFFIX: &str = "-linux-x64.deb";
const APPIMAGE_SUFFIX: &str = "-linux-x64.AppImage";
/// Where the `.deb` installs Graphyne.
pub const DEB_DIR: &str = "/opt/graphyne";

/// The `.deb` put this copy in `app_dir` (`/opt/graphyne`, owned by the package manager).
pub fn installed_by_deb(app_dir: &Path) -> bool {
    cfg!(target_os = "linux") && app_dir == Path::new(DEB_DIR) && Path::new("/var/lib/dpkg/info/graphyne.list").is_file()
}

/// The AppImage this copy runs from (its runtime says so in `APPIMAGE`).
pub fn appimage() -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    std::env::var_os("APPIMAGE").filter(|p| !p.is_empty()).map(PathBuf::from).filter(|p| p.is_file())
}

/// `release` is an installer or a package for the system's package manager: it is run (by
/// Restart now) rather than put over the folder.
pub fn is_setup(release: &Release) -> bool {
    // Any build's installer (x64 or x86): what matters is how the package is used.
    release.zip_name.ends_with("-setup.exe") || release.zip_name.ends_with(DEB_SUFFIX)
}

/// The package is one file used as it is (an installer, a `.deb`, an AppImage), not an archive
/// to unpack.
fn is_single_file(release: &Release) -> bool {
    is_setup(release) || release.zip_name.ends_with(APPIMAGE_SUFFIX)
}

/// What starts Graphyne again after an update: the AppImage itself (its program runs from a
/// mount that goes with this process), else graphyne next to this one.
pub fn restart_exe() -> Option<PathBuf> {
    appimage().or_else(|| app_dir().map(|d| d.join(exe_name())))
}

/// Run the downloaded installer or package `setup` over this installed copy, once this process
/// has quit, and start Graphyne again with the session's projects.
/// - Windows: the installer runs silently and keeps the folder, the choices and the per-user or
///   all-users mode of the first install (asking for administrator rights for an all-users one).
/// - Linux: the system asks for the user's password (pkexec; `GRAPHYNE_UPDATE_ELEVATE` gives
///   another command, for tests) and apt installs the package with what it needs.
pub fn start_setup(setup: &Path) -> Result<(), String> {
    if setup.to_string_lossy().ends_with(DEB_SUFFIX) {
        return start_deb(setup);
    }
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(setup);
    cmd.args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/UPDATE=1", "/RELAUNCH=1"])
        .arg(format!("/WAITPID={}", std::process::id()))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP: nothing ties it to this process.
        cmd.creation_flags(0x0000_0008 | 0x0000_0200);
    }
    cmd.spawn().map(drop).map_err(|e| format!("{}: {e}", setup.display()))
}

/// The last line of `update.log` when the `.deb` wasn't installed, followed by the kept package.
const DEB_FAILED: &str = "graphyne-update-failed ";

/// The `.deb` update: a shell that outlives Graphyne waits for it to quit, installs the package
/// as root and starts Graphyne again. apt's output goes to `update.log` in the state folder. If
/// the install was refused or failed, the old version starts and the package is kept in the
/// state folder: [`failed_deb_install`] tells the user how to install it themselves.
fn start_deb(deb: &Path) -> Result<(), String> {
    use std::process::{Command, Stdio};
    const SCRIPT: &str = r#"pid=$1 deb=$2 elevate=$3
while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done
state="$(cd "${deb%/*}/.." && pwd)"
log="$state/update.log"
if ! $elevate env DEBIAN_FRONTEND=noninteractive apt-get install -y --allow-downgrades "$deb" >"$log" 2>&1; then
    mv -f "$deb" "$state/" && deb="$state/${deb##*/}"
    echo "graphyne-update-failed $deb" >>"$log"
fi
exec /usr/bin/graphyne --reopen-session"#;
    let elevate = std::env::var("GRAPHYNE_UPDATE_ELEVATE").ok().filter(|e| !e.trim().is_empty()).unwrap_or_else(|| "pkexec".into());
    let mut cmd = Command::new("sh");
    cmd.args(["-c", SCRIPT, "graphyne-update"])
        .arg(std::process::id().to_string())
        .arg(deb)
        .arg(elevate)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own process group: closing the terminal Graphyne was started from doesn't stop it.
        cmd.process_group(0);
    }
    cmd.spawn().map(drop).map_err(|e| format!("sh: {e}"))
}

/// The `.deb` update that Restart now couldn't install (see [`start_deb`]): why, in a few words,
/// and the package, kept in the state folder. Said once: the log is set aside.
pub fn failed_deb_install(state: &Path) -> Option<(String, PathBuf)> {
    let log = state.join("update.log");
    let text = std::fs::read_to_string(&log).ok()?;
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).rev();
    let deb = PathBuf::from(lines.next()?.strip_prefix(DEB_FAILED)?);
    let _ = std::fs::rename(&log, state.join("update.log.old"));
    let last = lines.next().unwrap_or_default();
    let lower = last.to_lowercase();
    let reason = if lower.contains("pkexec") && lower.contains("not found") {
        "the system has no pkexec to ask for your password".to_string()
    } else if lower.contains("authentication agent") {
        "there is no password prompt on this desktop (no polkit agent)".to_string()
    } else if lower.contains("dismissed") || lower.contains("not authorized") {
        "the password prompt was closed".to_string()
    } else if last.is_empty() {
        "apt failed".to_string()
    } else {
        last.trim_start_matches("E: ").to_string()
    };
    deb.is_file().then_some((reason, deb))
}

/// Packages kept by [`start_deb`] for versions this copy already is (or is newer than): installed
/// by hand since, or superseded.
pub fn clean_kept_debs(state: &Path) {
    let Ok(current) = semver::Version::parse(&current_version()) else { return };
    let Ok(entries) = std::fs::read_dir(state) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(version) = name.strip_prefix("Graphyne-").and_then(|n| n.strip_suffix(DEB_SUFFIX)) else { continue };
        if semver::Version::parse(version).is_ok_and(|v| v <= current) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

pub fn exe_name() -> &'static str {
    if cfg!(windows) { "graphyne.exe" } else { "graphyne" }
}

/// The folder of the running graphyne.exe.
pub fn app_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// Graphyne runs from a cargo build folder (`target/release`): an update would overwrite the
/// build, so it is only pointed to.
pub fn is_dev_build(app_dir: &Path) -> bool {
    app_dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "target")
}

/// Ask GitHub (or `GRAPHYNE_UPDATE_URL`, for tests) for the releases: the newest one above the
/// running version that has a package for this computer.
pub fn check() -> Result<Option<Release>, String> {
    let url = std::env::var("GRAPHYNE_UPDATE_URL")
        .ok()
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| format!("https://api.github.com/repos/{REPO}/releases?per_page=20"));
    let json = download::get_text(&url, &HEADERS)?;
    newest(&json, &current_version())
}

/// The newest release in GitHub's release list `json` above `current` with a package for this
/// computer that can be checked (a SHA-256). Pre-releases count while `current` is one.
pub fn newest(json: &str, current: &str) -> Result<Option<Release>, String> {
    let Some(suffix) = package_suffix() else { return Ok(None) };
    newest_for(json, current, suffix)
}

fn newest_for(json: &str, current: &str, suffix: &str) -> Result<Option<Release>, String> {
    let current = semver::Version::parse(current.trim().trim_start_matches('v')).map_err(|e| format!("version {current}: {e}"))?;
    let list: Vec<serde_json::Value> = serde_json::from_str(json).map_err(|e| format!("the list of releases can't be read: {e}"))?;
    let mut best: Option<(semver::Version, Release)> = None;
    for r in &list {
        if r["draft"].as_bool() == Some(true) {
            continue;
        }
        let tag = r["tag_name"].as_str().unwrap_or_default();
        let Ok(version) = semver::Version::parse(tag.trim_start_matches('v')) else { continue };
        if version <= current || (!version.pre.is_empty() && current.pre.is_empty()) || best.as_ref().is_some_and(|(b, _)| *b >= version) {
            continue;
        }
        let assets = r["assets"].as_array().map(Vec::as_slice).unwrap_or_default();
        let name = |a: &serde_json::Value| a["name"].as_str().unwrap_or_default().to_string();
        let Some(zip) = assets.iter().find(|a| name(a).starts_with("Graphyne-") && name(a).ends_with(suffix)) else { continue };
        let zip_name = name(zip);
        let Some(zip_url) = zip["browser_download_url"].as_str() else { continue };
        let sha256 = zip["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase).filter(|h| is_sha256(h));
        let sha256_url = assets.iter().find(|a| name(a) == format!("{zip_name}.sha256")).and_then(|a| a["browser_download_url"].as_str()).map(str::to_string);
        if sha256.is_none() && sha256_url.is_none() {
            continue;
        }
        let release = Release {
            version: version.to_string(),
            page: r["html_url"].as_str().unwrap_or(RELEASES_PAGE).to_string(),
            zip_url: zip_url.to_string(),
            zip_name,
            size: zip["size"].as_u64().unwrap_or(0),
            sha256,
            sha256_url,
        };
        best = Some((version, release));
    }
    Ok(best.map(|(_, r)| r))
}

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Download `release` into `dir` (emptied first), check its SHA-256 and unpack it. Returns the
/// unpacked folder that holds graphyne.exe — or, for the installer, the checked installer.
pub fn download(release: &Release, dir: &Path) -> Result<PathBuf, String> {
    let sha256 = match (&release.sha256, &release.sha256_url) {
        (Some(h), _) => h.clone(),
        (None, Some(url)) => {
            let text = download::get_text(url, &HEADERS[2..])?;
            let h = text.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
            if !is_sha256(&h) {
                return Err(format!("{url} doesn't hold a SHA-256"));
            }
            h
        }
        (None, None) => return Err("the release has no SHA-256 to check the package against".into()),
    };
    let _ = std::fs::remove_dir_all(dir);
    if is_single_file(release) {
        let setup = dir.join(&release.zip_name);
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        return download::fetch_file(&release.zip_url, &sha256, &setup).map(|_| setup).map_err(|e| {
            if e.starts_with("the file's SHA-256") {
                log::warn!("update {}: {e}", release.version);
                "the download doesn't match the SHA-256 the release lists (damaged or changed on the way)".to_string()
            } else {
                e
            }
        });
    }
    let staging = download::fetch_unpacked(&release.zip_url, &sha256, dir).map_err(|e| {
        if e.starts_with("the file's SHA-256") {
            log::warn!("update {}: {e}", release.version);
            "the download doesn't match the SHA-256 the release lists (damaged or changed on the way)".to_string()
        } else {
            e
        }
    })?;
    app_folder_in(&staging).ok_or_else(|| format!("{} has no {}", release.zip_name, exe_name()))
}

/// graphyne.exe at the top of the unpacked package or in its single folder; on macOS the
/// package's `.app`.
fn app_folder_in(staging: &Path) -> Option<PathBuf> {
    if cfg!(target_os = "macos") { bundle_in(staging) } else { folder_with_exe(staging) }
}

fn folder_with_exe(staging: &Path) -> Option<PathBuf> {
    if staging.join(exe_name()).is_file() {
        return Some(staging.to_path_buf());
    }
    let dirs: Vec<PathBuf> = std::fs::read_dir(staging).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
    match dirs.as_slice() {
        [one] if one.join(exe_name()).is_file() => Some(one.clone()),
        _ => None,
    }
}

/// The `.app` at the top of an unpacked macOS package.
fn bundle_in(staging: &Path) -> Option<PathBuf> {
    std::fs::read_dir(staging)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) && p.join("Contents").join("MacOS").join("graphyne").is_file())
}

/// Put the downloaded package in place of the copy in `app_dir`: the whole bundle on macOS, the
/// AppImage for the AppImage this copy runs from, the package's files over the folder elsewhere.
pub fn put_in_place(staged: &Path, app_dir: &Path) -> Result<(), String> {
    if staged.is_file() && staged.to_string_lossy().ends_with(APPIMAGE_SUFFIX) {
        let target = appimage().ok_or("this copy doesn't run from an AppImage")?;
        return replace_file(staged, &target);
    }
    match bundle_of(app_dir) {
        Some(bundle) if cfg!(target_os = "macos") => install_bundle(staged, &bundle),
        _ => install(staged, app_dir).map(drop),
    }
}

/// Swap the bundle `bundle` for `new_app`: the old one is renamed to `<name>.app.old-update`
/// (the running program keeps its files) and removed at the next start. A failure puts the old
/// bundle back.
pub fn install_bundle(new_app: &Path, bundle: &Path) -> Result<(), String> {
    // A downloaded app that was never moved runs from a read-only copy (Gatekeeper's
    // translocation), which can't be replaced.
    if bundle.components().any(|c| c.as_os_str() == "AppTranslocation") {
        return Err("macOS runs this copy from a read-only place because it wasn't moved after the download: move Graphyne.app to Applications, start it from there and update again".into());
    }
    let old = old_name(bundle);
    let _ = std::fs::remove_dir_all(&old);
    std::fs::rename(bundle, &old).map_err(|e| format!("Graphyne can't replace {}: {e}", bundle.display()))?;
    // The download is usually on the same disk; else it is copied.
    let moved = std::fs::rename(new_app, bundle).or_else(|_| copy_tree(new_app, bundle));
    if let Err(e) = moved {
        let _ = std::fs::remove_dir_all(bundle);
        let _ = std::fs::rename(&old, bundle);
        return Err(format!("{}: {e}", bundle.display()));
    }
    Ok(())
}

/// Put `new` in place of the file `target` (an AppImage, running or not: the running program
/// keeps the old file's contents until it quits), executable, under the same name. Copied next
/// to it first, so `target` is never half-written.
fn replace_file(new: &Path, target: &Path) -> Result<(), String> {
    let name = target.file_name().ok_or("no file name")?.to_string_lossy().into_owned();
    let temp = target.with_file_name(format!(".{name}.new-update"));
    let fail = |e: std::io::Error| format!("Graphyne can't replace {}: {e}", target.display());
    std::fs::copy(new, &temp).map_err(fail)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o755)).map_err(fail)?;
    }
    std::fs::rename(&temp, target).map_err(|e| {
        let _ = std::fs::remove_file(&temp);
        fail(e)
    })
}

/// Copies a folder with its permissions and symbolic links.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let (src, dst) = (entry.path(), to.join(entry.file_name()));
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&src, &dst)?;
        } else if kind.is_symlink() {
            #[cfg(unix)]
            std::os::unix::fs::symlink(std::fs::read_link(&src)?, &dst)?;
            #[cfg(not(unix))]
            std::fs::copy(&src, &dst).map(drop)?;
        } else {
            std::fs::copy(&src, &dst)?;
        }
    }
    Ok(())
}

fn old_name(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(OLD_SUFFIX);
    path.with_file_name(name)
}

fn files_under(root: &Path, at: &Path, out: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in std::fs::read_dir(at)? {
        let path = entry?.path();
        if path.is_dir() {
            files_under(root, &path, out)?;
        } else if let Ok(rel) = path.strip_prefix(root) {
            out.push(rel.to_path_buf());
        }
    }
    Ok(())
}

/// Put the unpacked package `from` over the app folder `to`: each of its files replaces its
/// namesake (renamed to `<name>.old-update` first), new ones are added, and files only `to`
/// has (plugins you installed) stay. Anything failing halfway puts the old files back.
/// Returns how many files were put in place.
pub fn install(from: &Path, to: &Path) -> Result<usize, String> {
    let mut files = Vec::new();
    files_under(from, from, &mut files).map_err(|e| format!("{}: {e}", from.display()))?;
    if !files.iter().any(|f| f.as_path() == Path::new(exe_name())) {
        return Err(format!("the package has no {}", exe_name()));
    }
    // An extension the package brings that is here in the same or a newer version (updated
    // from the gallery since) stays as it is.
    let version = |dir: &Path| {
        let text = std::fs::read_to_string(dir.join("plugin.json")).ok()?;
        let v = serde_json::from_str::<serde_json::Value>(&text).ok()?["version"].as_str()?.trim().to_string();
        semver::Version::parse(&v).ok()
    };
    let kept: std::collections::BTreeSet<std::ffi::OsString> = files
        .iter()
        .filter_map(|f| {
            let mut parts = f.components();
            let (first, id) = (parts.next()?, parts.next()?);
            (first.as_os_str() == "plugins" && parts.next().is_some()).then(|| id.as_os_str().to_os_string())
        })
        .filter(|id| {
            let (here, theirs) = (version(&to.join("plugins").join(id)), version(&from.join("plugins").join(id)));
            matches!((here, theirs), (Some(here), Some(theirs)) if here >= theirs)
        })
        .collect();
    files.retain(|f| {
        let mut parts = f.components();
        !(parts.next().is_some_and(|c| c.as_os_str() == "plugins") && parts.next().is_some_and(|id| kept.contains(id.as_os_str())))
    });
    // A folder Graphyne can't write to (Program Files) fails here, before anything changed.
    let probe = to.join(".graphyne-update-probe");
    std::fs::write(&probe, b"").map_err(|e| format!("Graphyne can't write to {}: {e}", to.display()))?;
    let _ = std::fs::remove_file(&probe);

    let mut renamed: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut added: Vec<PathBuf> = Vec::new();
    let undo = |renamed: &[(PathBuf, PathBuf)], added: &[PathBuf]| {
        for path in added {
            let _ = std::fs::remove_file(path);
        }
        for (path, old) in renamed.iter().rev() {
            let _ = std::fs::remove_file(path);
            let _ = std::fs::rename(old, path);
        }
    };
    for rel in &files {
        let (src, dst) = (from.join(rel), to.join(rel));
        let step = (|| -> Result<(), String> {
            if let Some(dir) = dst.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            }
            if dst.exists() {
                let old = old_name(&dst);
                let _ = std::fs::remove_file(&old);
                std::fs::rename(&dst, &old).map_err(|e| format!("{}: {e}", dst.display()))?;
                renamed.push((dst.clone(), old));
            } else {
                added.push(dst.clone());
            }
            std::fs::copy(&src, &dst).map(drop).map_err(|e| format!("{}: {e}", dst.display()))
        })();
        if let Err(e) = step {
            undo(&renamed, &added);
            return Err(e);
        }
    }
    // What isn't running can go now; graphyne.exe itself waits for the next start.
    for (_, old) in &renamed {
        let _ = std::fs::remove_file(old);
    }
    Ok(files.len())
}

/// Remove what the last update left: the replaced files that were running then (on macOS the
/// old bundle). False while some are still there: the copy that started this one may not have
/// exited yet, and Windows keeps a running program's file.
pub fn clean_up(app_dir: &Path) -> bool {
    if let Some(bundle) = bundle_of(app_dir) {
        let old = old_name(&bundle);
        return !old.exists() || std::fs::remove_dir_all(old).is_ok();
    }
    fn walk(dir: &Path, depth: usize) -> bool {
        let Ok(entries) = std::fs::read_dir(dir) else { return true };
        let mut all = true;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < 4 {
                    all &= walk(&path, depth + 1);
                }
            } else if path.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(OLD_SUFFIX)) {
                all &= std::fs::remove_file(&path).is_ok();
            }
        }
        all
    }
    walk(app_dir, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A replaced graphyne.exe still in use (the old copy exiting): not removed yet, and
    /// clean_up says so; once it is free, it goes.
    #[cfg(windows)]
    #[test]
    fn a_leftover_in_use_is_reported_and_goes_later() {
        use std::os::windows::fs::OpenOptionsExt;
        let app = std::env::temp_dir().join(format!("graphyne-cleanup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&app);
        std::fs::create_dir_all(&app).unwrap();
        let old = app.join("graphyne.exe.old-update");
        std::fs::write(&old, "old exe").unwrap();
        // No sharing, as for a running program's file.
        let in_use = std::fs::OpenOptions::new().read(true).share_mode(0).open(&old).unwrap();
        assert!(!clean_up(&app));
        assert!(old.exists());
        drop(in_use);
        assert!(clean_up(&app));
        assert!(!old.exists());
        std::fs::remove_dir_all(&app).unwrap();
    }

    #[test]
    fn a_problem_report_carries_the_version_and_system() {
        assert_eq!(query_value("0.1.0-beta.3"), "0.1.0-beta.3");
        assert_eq!(query_value("windows x86_64"), "windows%20x86_64");
        assert_eq!(query_value("a&b=c#ü"), "a%26b%3Dc%23%C3%BC");
        let url = problem_report_url();
        assert!(url.starts_with("https://github.com/mrsmirkk/graphyne/issues/new?template=bug_report.yml&version="), "{url}");
        assert!(url.ends_with(&format!("&system={}%20{}", std::env::consts::OS, std::env::consts::ARCH)), "{url}");
    }

    const LIST: &str = r#"[
      {"tag_name":"v0.1.0-alpha.20","draft":true,"html_url":"d","assets":[{"name":"Graphyne-0.1.0-alpha.20-windows-x64.zip","browser_download_url":"z20","size":1,"digest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]},
      {"tag_name":"v0.1.0-alpha.19","draft":false,"html_url":"p19","assets":[
        {"name":"Graphyne-0.1.0-alpha.19-windows-x64.zip","browser_download_url":"z19","size":16000000,"digest":"sha256:ABCDEFabcdef0123456789abcdef0123456789abcdef0123456789abcdef0123"},
        {"name":"Graphyne-0.1.0-alpha.19-windows-x64.zip.sha256","browser_download_url":"s19","size":107}]},
      {"tag_name":"v0.1.0-alpha.18","draft":false,"html_url":"p18","assets":[
        {"name":"Graphyne-0.1.0-alpha.18-windows-x64.zip","browser_download_url":"z18","size":15000000},
        {"name":"Graphyne-0.1.0-alpha.18-windows-x64.zip.sha256","browser_download_url":"s18","size":107}]},
      {"tag_name":"v0.1.0-alpha.9","draft":false,"html_url":"p9","assets":[]}
    ]"#;

    #[test]
    fn picks_the_newest_published_release_with_a_package() {
        let r = newest_for(LIST, "0.1.0-alpha.17", "-windows-x64.zip").unwrap().unwrap();
        // alpha.20 is a draft; alpha.19 > alpha.18 (numbers, not text: 19 > 9 too).
        assert_eq!(r.version, "0.1.0-alpha.19");
        assert_eq!(r.page, "p19");
        assert_eq!(r.zip_url, "z19");
        assert_eq!(r.size, 16_000_000);
        assert_eq!(r.sha256.as_deref(), Some("abcdefabcdef0123456789abcdef0123456789abcdef0123456789abcdef0123"));
        assert_eq!(r.sha256_url.as_deref(), Some("s19"));
        // Without GitHub's digest the .sha256 file is used.
        let only18 = LIST.replace("v0.1.0-alpha.19", "v0.1.0-alpha.16");
        let r = newest_for(&only18, "0.1.0-alpha.17", "-windows-x64.zip").unwrap().unwrap();
        assert_eq!((r.version.as_str(), r.sha256.as_deref(), r.sha256_url.as_deref()), ("0.1.0-alpha.18", None, Some("s18")));
    }

    #[test]
    fn nothing_newer_or_no_package() {
        assert_eq!(newest_for(LIST, "0.1.0-alpha.19", "-windows-x64.zip").unwrap(), None);
        assert_eq!(newest_for(LIST, "v0.1.0-alpha.19", "-windows-x64.zip").unwrap(), None);
        assert_eq!(newest_for(LIST, "0.1.0-alpha.17", "-linux-x64.tar.gz").unwrap(), None);
        // A stable version isn't offered pre-releases.
        assert_eq!(newest_for(LIST, "0.0.9", "-windows-x64.zip").unwrap(), None);
        assert!(newest_for("{}", "0.1.0", "-windows-x64.zip").is_err());
        assert!(newest_for(LIST, "not a version", "-windows-x64.zip").is_err());
    }

    /// A copy the installer put in place gets the installer of the new version; a portable
    /// copy the zip, from the same release.
    #[test]
    fn an_installed_copy_updates_through_the_installer() {
        // The installer of this build (x64, or x86 in the 32-bit build).
        let list = LIST.replace(
            r#"{"name":"Graphyne-0.1.0-alpha.19-windows-x64.zip.sha256","browser_download_url":"s19","size":107}"#,
            &format!(
                r#"{{"name":"Graphyne-0.1.0-alpha.19-windows-x64.zip.sha256","browser_download_url":"s19","size":107}},
               {{"name":"Graphyne-0.1.0-alpha.19{SETUP_SUFFIX}","browser_download_url":"e19","size":19000000,"digest":"sha256:1111111111111111111111111111111111111111111111111111111111111111"}}"#
            ),
        );
        let setup = newest_for(&list, "0.1.0-alpha.17", SETUP_SUFFIX).unwrap().unwrap();
        assert_eq!((setup.version.as_str(), setup.zip_url.as_str(), setup.size), ("0.1.0-alpha.19", "e19", 19_000_000));
        assert!(is_setup(&setup));
        let zip = newest_for(&list, "0.1.0-alpha.17", "-windows-x64.zip").unwrap().unwrap();
        assert_eq!(zip.zip_url, "z19");
        assert!(!is_setup(&zip));
        // alpha.18 has no installer: an installed copy isn't offered its zip.
        assert_eq!(newest_for(&LIST.replace("v0.1.0-alpha.19", "v0.1.0-alpha.16"), "0.1.0-alpha.17", SETUP_SUFFIX).unwrap(), None);

        let dir = std::env::temp_dir().join(format!("graphyne-setup-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!installed_by_setup(&dir));
        std::fs::write(dir.join("unins000.exe"), "x").unwrap();
        assert_eq!(installed_by_setup(&dir), cfg!(windows));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn linux_packages_update_through_their_own_kind() {
        let list = LIST.replace(
            r#"{"name":"Graphyne-0.1.0-alpha.19-windows-x64.zip.sha256","browser_download_url":"s19","size":107}"#,
            r#"{"name":"Graphyne-0.1.0-alpha.19-windows-x64.zip.sha256","browser_download_url":"s19","size":107},
               {"name":"Graphyne-0.1.0-alpha.19-linux-x64.deb","browser_download_url":"d19","size":17000000,"digest":"sha256:2222222222222222222222222222222222222222222222222222222222222222"},
               {"name":"Graphyne-0.1.0-alpha.19-linux-x64.AppImage","browser_download_url":"a19","size":18000000,"digest":"sha256:3333333333333333333333333333333333333333333333333333333333333333"}"#,
        );
        let deb = newest_for(&list, "0.1.0-alpha.17", DEB_SUFFIX).unwrap().unwrap();
        assert_eq!((deb.zip_url.as_str(), is_setup(&deb), is_single_file(&deb)), ("d19", true, true));
        let appimage = newest_for(&list, "0.1.0-alpha.17", APPIMAGE_SUFFIX).unwrap().unwrap();
        // Put in place by the running copy, not run as an installer; downloaded as it is.
        assert_eq!((appimage.zip_url.as_str(), is_setup(&appimage), is_single_file(&appimage)), ("a19", false, true));
        // Not /opt/graphyne, or no dpkg record of it: not the .deb's copy.
        assert!(!installed_by_deb(&std::env::temp_dir()));
    }

    #[test]
    fn a_refused_deb_install_is_told_once() {
        let state = std::env::temp_dir().join(format!("graphyne-deb-failed-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        std::fs::create_dir_all(&state).unwrap();
        let deb = state.join("Graphyne-9.9.9-linux-x64.deb");
        std::fs::write(&deb, "deb").unwrap();
        assert_eq!(failed_deb_install(&state), None);
        std::fs::write(state.join("update.log"), format!("graphyne-update: 6: pkexec: not found\n{DEB_FAILED}{}\n", deb.display())).unwrap();
        assert_eq!(failed_deb_install(&state), Some(("the system has no pkexec to ask for your password".into(), deb.clone())));
        // Once.
        assert_eq!(failed_deb_install(&state), None);
        std::fs::write(state.join("update.log"), format!("Error executing command as another user: Request dismissed\n{DEB_FAILED}{}\n", deb.display())).unwrap();
        assert_eq!(failed_deb_install(&state).unwrap().0, "the password prompt was closed");
        // Installed: nothing to say.
        std::fs::write(state.join("update.log"), "Setting up graphyne (9.9.9) ...\n").unwrap();
        assert_eq!(failed_deb_install(&state), None);
        let _ = std::fs::remove_dir_all(&state);
    }

    #[test]
    fn an_appimage_is_replaced_under_its_own_name() {
        let dir = std::env::temp_dir().join(format!("graphyne-appimage-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("update")).unwrap();
        let target = dir.join("Graphyne.AppImage");
        std::fs::write(&target, "old").unwrap();
        let new = dir.join("update").join("Graphyne-9.9.9-linux-x64.AppImage");
        std::fs::write(&new, "new").unwrap();
        replace_file(&new, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        }
        // Nothing left next to it.
        let names: Vec<String> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(names.len(), 2, "{names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_macos_update_swaps_the_whole_bundle() {
        let base = std::env::temp_dir().join(format!("graphyne-bundle-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let make = |root: &Path, text: &str| {
            let macos = root.join("Graphyne.app").join("Contents").join("MacOS");
            std::fs::create_dir_all(&macos).unwrap();
            std::fs::write(macos.join("graphyne"), text).unwrap();
            macos
        };
        let app_dir = make(&base.join("Applications"), "old");
        let staging = base.join("staging");
        make(&staging, "new");
        std::fs::create_dir_all(staging.join("__MACOSX")).unwrap();
        let bundle = bundle_of(&app_dir).unwrap();
        assert_eq!(bundle, base.join("Applications").join("Graphyne.app"));
        assert!(bundle_of(&base).is_none());
        let new_app = bundle_in(&staging).unwrap();
        assert_eq!(new_app, staging.join("Graphyne.app"));

        install_bundle(&new_app, &bundle).unwrap();
        assert_eq!(std::fs::read_to_string(app_dir.join("graphyne")).unwrap(), "new");
        let old = base.join("Applications").join("Graphyne.app.old-update");
        assert_eq!(std::fs::read_to_string(old.join("Contents").join("MacOS").join("graphyne")).unwrap(), "old");
        assert!(clean_up(&app_dir));
        assert!(!old.exists());
        assert!(app_dir.join("graphyne").is_file());

        // A copy run from Gatekeeper's read-only place isn't touched.
        let translocated = base.join("AppTranslocation").join("Graphyne.app");
        assert!(install_bundle(&new_app, &translocated).unwrap_err().contains("move Graphyne.app to Applications"));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn install_replaces_keeps_and_cleans_up() {
        let base = std::env::temp_dir().join(format!("graphyne-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (pkg, app) = (base.join("pkg"), base.join("app"));
        let exe = exe_name();
        for (dir, files) in [(&pkg, &[(exe, "new exe"), ("README.md", "new readme"), ("plugins/zig/init.lua", "new zig")][..]), (&app, &[(exe, "old exe"), ("README.md", "old readme"), ("plugins/mine/init.lua", "mine")][..])] {
            for (rel, text) in files {
                let p = dir.join(rel);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, text).unwrap();
            }
        }
        // graphyne.exe "running": its old copy can't be removed after the swap on Windows; here
        // it can, so make the leftover by hand for clean_up.
        assert_eq!(install(&pkg, &app).unwrap(), 3);
        let read = |rel: &str| std::fs::read_to_string(app.join(rel)).unwrap();
        assert_eq!(read(exe), "new exe");
        assert_eq!(read("README.md"), "new readme");
        assert_eq!(read("plugins/zig/init.lua"), "new zig");
        assert_eq!(read("plugins/mine/init.lua"), "mine");
        assert!(!app.join("README.md.old-update").exists());
        std::fs::write(app.join(format!("{exe}.old-update")), "old exe").unwrap();
        std::fs::write(app.join("plugins/zig/grammar.dll.old-update"), "old dll").unwrap();
        assert!(clean_up(&app));
        assert!(!app.join(format!("{exe}.old-update")).exists());
        assert!(!app.join("plugins/zig/grammar.dll.old-update").exists());
        assert_eq!(read("plugins/mine/init.lua"), "mine");

        // Zig updated from the gallery (0.2.0) isn't taken back by the package's 0.1.0; the theme
        // in a newer version than the one here is replaced.
        for (dir, zig, nord) in [(&pkg, "0.1.0", "1.1.0"), (&app, "0.2.0", "1.0.0")] {
            for (id, v) in [("zig", zig), ("nord-theme", nord)] {
                std::fs::create_dir_all(dir.join("plugins").join(id)).unwrap();
                std::fs::write(dir.join("plugins").join(id).join("plugin.json"), format!(r#"{{ "version": "{v}" }}"#)).unwrap();
                std::fs::write(dir.join("plugins").join(id).join("init.lua"), format!("{id} {v}")).unwrap();
            }
        }
        // exe, README, nord-theme's two files: 4.
        assert_eq!(install(&pkg, &app).unwrap(), 4);
        assert_eq!(read("plugins/zig/init.lua"), "zig 0.2.0");
        assert_eq!(read("plugins/nord-theme/init.lua"), "nord-theme 1.1.0");

        // A package without graphyne.exe changes nothing.
        std::fs::remove_file(pkg.join(exe)).unwrap();
        assert!(install(&pkg, &app).is_err());
        assert_eq!(read(exe), "new exe");
        assert_eq!(app_folder_in(&base), None);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The real GitHub API (run by hand: `cargo test -p graphyne-core update -- --ignored`).
    #[test]
    #[ignore]
    fn github_lists_a_newer_release() {
        let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=20");
        let json = download::get_text(&url, &HEADERS).unwrap();
        let r = newest(&json, "0.1.0-alpha.1").unwrap().unwrap();
        assert!(r.zip_name.ends_with("-windows-x64.zip"), "{r:?}");
        assert!(r.sha256.is_some(), "GitHub lists the package's digest: {r:?}");
        println!("{r:?}");
    }

    #[test]
    fn finds_the_app_folder_in_a_package() {
        let base = std::env::temp_dir().join(format!("graphyne-update-folder-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let inner = base.join("Graphyne-0.1.0-alpha.19-windows-x64");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join(exe_name()), "x").unwrap();
        assert_eq!(folder_with_exe(&base), Some(inner.clone()));
        std::fs::write(base.join(exe_name()), "x").unwrap();
        assert_eq!(folder_with_exe(&base), Some(base.clone()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(is_dev_build(&Path::new("src").join("graphyne").join("target").join("release")));
        assert!(!is_dev_build(&Path::new("Tools").join("Graphyne-0.1.0-alpha.18-windows-x64")));
    }
}
