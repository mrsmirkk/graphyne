//! `graphyne --install-tools python,rust,…`: get languages ready before the first project —
//! what the Windows installer's language page runs once the files are in place. For each
//! language: its compiler or runtime when the computer has none (through winget, Windows'
//! package manager), then the debugger and language server Graphyne would otherwise download
//! on first use (the same code, pinned versions and SHA-256 checks). Runs without a window;
//! prints to a console and exits with 1 when something couldn't be installed.

use graphyne_core::LanguageId;
use graphyne_core::toolchain::{find, hidden_command};
use std::path::{Path, PathBuf};
use std::process::Command;

pub const ARG: &str = "--install-tools";

/// A language as the installer lists it (`id`), and the languages it stands for.
struct Lang {
    id: &'static str,
    name: &'static str,
    langs: &'static [LanguageId],
    /// The compilers and runtimes it needs.
    packages: &'static [Package],
}

/// A compiler or runtime from winget, installed when `present` says the computer lacks it.
struct Package {
    what: &'static str,
    winget: &'static str,
    present: Present,
}

#[derive(Clone, Copy)]
enum Present {
    /// The program is on PATH.
    Program(&'static str),
    /// A Python that can make a .venv (not the Microsoft Store placeholder).
    Python,
    /// The .NET SDK (not only a runtime).
    DotnetSdk,
}

const JDK: Package = Package { what: "Java JDK 21 (Eclipse Temurin)", winget: "EclipseAdoptium.Temurin.21.JDK", present: Present::Program("javac") };
const NODE: Package = Package { what: "Node.js LTS", winget: "OpenJS.NodeJS.LTS", present: Present::Program("node") };

static LANGS: &[Lang] = &[
    Lang { id: "python", name: "Python", langs: &[LanguageId::Python], packages: &[Package { what: "Python 3.14", winget: "Python.Python.3.14", present: Present::Python }] },
    Lang { id: "javascript", name: "JavaScript / TypeScript", langs: &[LanguageId::JavaScript, LanguageId::TypeScript], packages: &[NODE] },
    Lang { id: "go", name: "Go", langs: &[LanguageId::Go], packages: &[Package { what: "Go", winget: "GoLang.Go", present: Present::Program("go") }] },
    Lang { id: "rust", name: "Rust", langs: &[LanguageId::Rust], packages: &[Package { what: "Rust (rustup)", winget: "Rustlang.Rustup", present: Present::Program("cargo") }] },
    Lang {
        id: "cpp",
        name: "C / C++",
        langs: &[LanguageId::C, LanguageId::Cpp],
        packages: &[
            Package { what: "GCC and GDB (MinGW-w64, WinLibs)", winget: "BrechtSanders.WinLibs.POSIX.UCRT", present: Present::Program("gcc") },
            Package { what: "clangd (LLVM)", winget: "LLVM.LLVM", present: Present::Program("clangd") },
        ],
    },
    Lang { id: "csharp", name: "C#", langs: &[LanguageId::CSharp], packages: &[Package { what: ".NET SDK 10", winget: "Microsoft.DotNet.SDK.10", present: Present::DotnetSdk }] },
    Lang { id: "java", name: "Java", langs: &[LanguageId::Java], packages: &[JDK] },
    Lang { id: "kotlin", name: "Kotlin", langs: &[LanguageId::Kotlin], packages: &[JDK] },
    Lang { id: "scala", name: "Scala", langs: &[LanguageId::Scala], packages: &[JDK, Package { what: "Scala CLI", winget: "VirtusLab.ScalaCLI", present: Present::Program("scala-cli") }] },
    // intelephense, PHP's language server, runs on Node.js.
    Lang { id: "php", name: "PHP", langs: &[LanguageId::Php], packages: &[Package { what: "PHP 8.4", winget: "PHP.PHP.8.4", present: Present::Program("php") }, NODE] },
    Lang { id: "ruby", name: "Ruby", langs: &[LanguageId::Ruby], packages: &[Package { what: "Ruby 3.4 with DevKit", winget: "RubyInstallerTeam.RubyWithDevKit.3.4", present: Present::Program("ruby") }] },
    Lang { id: "dart", name: "Dart", langs: &[LanguageId::Dart], packages: &[Package { what: "Dart SDK", winget: "Google.DartSDK", present: Present::Program("dart") }] },
    Lang { id: "lua", name: "Lua", langs: &[LanguageId::Lua], packages: &[Package { what: "lua-language-server", winget: "LuaLS.lua-language-server", present: Present::Program("lua-language-server") }] },
];

/// The ids `--install-tools` takes (the installer's list): "python", "rust"….
pub fn ids() -> impl Iterator<Item = &'static str> {
    LANGS.iter().map(|l| l.id)
}

fn lang(id: &str) -> Option<&'static Lang> {
    let id = id.trim().to_ascii_lowercase();
    let id = match id.as_str() {
        "js" | "ts" | "typescript" | "node" => "javascript",
        "c" | "c++" => "cpp",
        "c#" | "cs" | "dotnet" => "csharp",
        other => other,
    };
    LANGS.iter().find(|l| l.id == id)
}

/// The Kotlin compiler (not in winget): JetBrains' release, checked against its SHA-256.
const KOTLINC_VERSION: &str = "2.5.0";
const KOTLINC_SHA256: &str = "eed3e0c994d7588d27f74e80c5623a97118006d78ed2c5bb756af97903815a27";

/// What happened to one item.
struct Outcome {
    item: String,
    result: Result<String, String>,
}

/// After it, the console window Graphyne opened closes without waiting for Enter (a silent
/// install: nobody is there to press it).
const NO_WAIT: &str = "--no-wait";

/// Run `graphyne --install-tools <ids> [--no-wait]`; the process's exit code.
pub fn run(args: &[String]) -> i32 {
    let own_window = graphyne_core::console::attach("Graphyne: getting languages ready");
    let wait = !args.iter().any(|a| a == NO_WAIT);
    let args: Vec<String> = args.iter().filter(|a| *a != NO_WAIT).cloned().collect();
    let code = install(&args);
    if own_window && wait {
        if code == 0 {
            println!("\nDone. This window closes in a few seconds.");
            std::thread::sleep(std::time::Duration::from_secs(4));
        } else {
            graphyne_core::console::wait_for_enter("\nSome tools weren't installed (see above). Press Enter to close this window.");
        }
    }
    code
}

fn install(args: &[String]) -> i32 {
    let list: Vec<&str> = args.iter().flat_map(|a| a.split(',')).map(str::trim).filter(|a| !a.is_empty()).collect();
    if list.is_empty() || list.contains(&"--help") {
        println!("Usage: graphyne {ARG} <languages> [{NO_WAIT}]   (languages comma- or space-separated)");
        println!("Languages: {}", ids().collect::<Vec<_>>().join(", "));
        return if list.is_empty() { 2 } else { 0 };
    }
    let mut langs: Vec<&'static Lang> = Vec::new();
    for id in &list {
        match lang(id) {
            Some(l) if !langs.iter().any(|x| x.id == l.id) => langs.push(l),
            Some(_) => {}
            None => {
                println!("Unknown language \"{id}\". Languages: {}", ids().collect::<Vec<_>>().join(", "));
                return 2;
            }
        }
    }
    println!("Graphyne {}: getting {} ready.", env!("CARGO_PKG_VERSION"), langs.iter().map(|l| l.name).collect::<Vec<_>>().join(", "));
    let mut outcomes: Vec<Outcome> = Vec::new();

    // 1. Compilers and runtimes, each once (Java for Java, Kotlin and Scala).
    let mut seen: Vec<&str> = Vec::new();
    for package in langs.iter().flat_map(|l| l.packages.iter()) {
        if seen.contains(&package.winget) {
            continue;
        }
        seen.push(package.winget);
        if is_present(package.present) {
            outcomes.push(Outcome { item: package.what.into(), result: Ok("already installed".into()) });
            continue;
        }
        heading(&format!("Installing {} (winget {})", package.what, package.winget));
        let result = winget_install(package);
        graphyne_core::toolchain::refresh_path();
        outcomes.push(Outcome { item: package.what.into(), result });
    }

    // 2. What each language needs on top: debugger, language server.
    for l in &langs {
        heading(l.name);
        for item in extras(l) {
            outcomes.push(item);
        }
    }

    println!();
    println!("Summary:");
    let mut failed = 0;
    for o in &outcomes {
        match &o.result {
            Ok(note) => println!("  ok      {}: {note}", o.item),
            Err(e) => {
                failed += 1;
                println!("  FAILED  {}: {e}", o.item);
            }
        }
    }
    if failed > 0 { 1 } else { 0 }
}

fn heading(text: &str) {
    println!("\n== {text}");
}

fn progress(text: &str) {
    println!("   {text}");
}

fn is_present(p: Present) -> bool {
    match p {
        Present::Program(program) => find(program).is_some(),
        Present::Python => graphyne_core::python_env::base_python().is_some(),
        Present::DotnetSdk => find("dotnet").is_some_and(|d| {
            hidden_command(&d.to_string_lossy()).arg("--list-sdks").output().is_ok_and(|o| o.status.success() && !String::from_utf8_lossy(&o.stdout).trim().is_empty())
        }),
    }
}

/// winget's exit codes that aren't failures: already installed, nothing newer, a restart
/// finishes it.
const WINGET_OK: &[i32] = &[0, 0x8A15_002Bu32 as i32, 0x8A15_0061u32 as i32, 0x8A15_0109u32 as i32];

fn winget_install(package: &Package) -> Result<String, String> {
    let winget = find("winget").ok_or("winget isn't available on this computer (it comes with Windows 10 and 11 as \"App Installer\" from the Microsoft Store)")?;
    let mut cmd = Command::new(winget);
    cmd.args(["install", "--id", package.winget, "--exact", "--silent", "--accept-package-agreements", "--accept-source-agreements", "--disable-interactivity"]);
    if package.winget == "Rustlang.Rustup" && !msvc_installed() {
        // Without Visual Studio's C++ build tools, Rust's default (MSVC) toolchain can't link
        // programs, and rustup would offer a multi-GB Visual Studio install: use the GNU
        // toolchain, which brings its own linker.
        let host = if graphyne_core::toolchain::machine_arch() == "x86" { "i686-pc-windows-gnu" } else { "x86_64-pc-windows-gnu" };
        progress(&format!("No Visual Studio C++ build tools here: Rust gets its GNU toolchain ({host})."));
        cmd.args(["--override", &format!("-y --default-host {host}")]);
    }
    let status = cmd.status().map_err(|e| format!("winget: {e}"))?;
    let code = status.code().unwrap_or(-1);
    if !WINGET_OK.contains(&code) {
        return Err(format!("winget failed (exit code 0x{:08X})", code as u32));
    }
    if is_present(package.present) {
        Ok(if code == 0x8A15_0109u32 as i32 { "installed (finish it by restarting Windows)".into() } else { "installed".into() })
    } else {
        // Installed, but its folder isn't on PATH yet for this process (some installers only
        // announce it to new sessions).
        Ok("installed (open a new terminal or restart Graphyne if it isn't found)".into())
    }
}

/// Visual Studio (or its Build Tools) with the C++ compiler: Rust's MSVC toolchain links with it.
fn msvc_installed() -> bool {
    let Some(pf) = std::env::var_os("ProgramFiles(x86)") else { return false };
    let vswhere = PathBuf::from(pf).join("Microsoft Visual Studio").join("Installer").join("vswhere.exe");
    vswhere.is_file()
        && hidden_command(&vswhere.to_string_lossy())
            .args(["-latest", "-products", "*", "-requires", "Microsoft.VisualStudio.Component.VC.Tools.x86.x64", "-property", "installationPath"])
            .output()
            .is_ok_and(|o| !String::from_utf8_lossy(&o.stdout).trim().is_empty())
}

/// The language's debugger and language server.
fn extras(l: &Lang) -> Vec<Outcome> {
    let mut out = Vec::new();
    let first = l.langs[0];
    // The compiler Kotlin runs and debugs with.
    if l.id == "kotlin" {
        out.push(Outcome { item: "Kotlin compiler (kotlinc)".into(), result: kotlinc() });
    }
    let debugger = graphyne_dap::adapters::prefetch(first, &progress);
    match debugger {
        Ok(Some(what)) => out.push(Outcome { item: format!("{} debugger", l.name), result: Ok(what) }),
        Ok(None) => {}
        Err(e) => out.push(Outcome { item: format!("{} debugger", l.name), result: Err(e) }),
    }
    out.push(Outcome { item: format!("{} language server", l.name), result: language_server(first) });
    out
}

/// A language server for `lang` unless one is already there: Graphyne's own installs
/// (intelephense, ruby-lsp, csharp-ls, JDT LS, Kotlin LSP, Metals), else the usual command
/// for the language's own package manager.
fn language_server(lang: LanguageId) -> Result<String, String> {
    let probe = std::env::temp_dir();
    if let Ok((spec, _)) = graphyne_lsp::servers::find(lang, &probe) {
        return Ok(format!("{} (already there)", spec.name));
    }
    if let Some(offer) = graphyne_lsp::managed::offer_for(lang) {
        if let Some(why) = offer.blocked {
            return Err(format!("{} can't be installed: {why}", offer.title));
        }
        progress(&format!("Installing {} ({})…", offer.title, offer.size));
        return graphyne_lsp::managed::install(offer.server, &progress).map(|_| offer.title.to_string());
    }
    let (what, program, args): (&str, PathBuf, Vec<&str>) = match lang {
        LanguageId::Rust => ("rust-analyzer", find("rustup").ok_or("rustup isn't installed")?, vec!["component", "add", "rust-analyzer"]),
        LanguageId::Go => ("gopls", find("go").ok_or("Go isn't installed")?, vec!["install", "golang.org/x/tools/gopls@latest"]),
        LanguageId::JavaScript | LanguageId::TypeScript => ("TypeScript (tsc --lsp)", find("npm").ok_or("Node.js (npm) isn't installed")?, vec!["install", "-g", "typescript"]),
        LanguageId::Python => {
            // basedpyright from PyPI brings its own Node.js; uv puts its command in
            // ~/.local/bin and that folder on PATH.
            let uv = graphyne_core::python_env::get_uv(&|_| progress("Downloading uv (about 15 MB)…"))?;
            progress("Installing basedpyright (uv tool install basedpyright)…");
            run_tool(&uv, &["tool", "install", "basedpyright"])?;
            let _ = run_tool(&uv, &["tool", "update-shell"]);
            return Ok("basedpyright".into());
        }
        _ => return Ok("comes with the language's own tools".into()),
    };
    progress(&format!("Installing {what} ({} {})…", program.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(), args.join(" ")));
    run_tool(&program, &args)?;
    Ok(what.to_string())
}

fn run_tool(program: &Path, args: &[&str]) -> Result<(), String> {
    let status = Command::new(program).args(args).status().map_err(|e| format!("{}: {e}", program.display()))?;
    if status.success() { Ok(()) } else { Err(format!("{} {} failed ({status})", program.display(), args.join(" "))) }
}

/// JetBrains' Kotlin compiler into Graphyne's tools folder, its `bin` on the user's PATH
/// (Run and Debug call `kotlinc`).
fn kotlinc() -> Result<String, String> {
    if let Some(p) = find("kotlinc") {
        return Ok(format!("already installed ({})", p.display()));
    }
    let tools = graphyne_core::session::state_dir().ok_or("no folder for Graphyne's state")?.join("tools");
    let dir = tools.join(format!("kotlinc-{KOTLINC_VERSION}"));
    let bin = dir.join("kotlinc").join("bin");
    if !bin.join("kotlinc.bat").is_file() {
        progress(&format!("Downloading the Kotlin compiler {KOTLINC_VERSION} (about 90 MB)…"));
        let url = format!("https://github.com/JetBrains/kotlin/releases/download/v{KOTLINC_VERSION}/kotlin-compiler-{KOTLINC_VERSION}.zip");
        let work = tools.join(format!("kotlinc-{KOTLINC_VERSION}.download"));
        let staging = graphyne_core::download::fetch_unpacked(&url, KOTLINC_SHA256, &work)?;
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        std::fs::rename(staging.join("kotlinc"), dir.join("kotlinc")).map_err(|e| format!("{}: {e}", dir.display()))?;
        let _ = std::fs::remove_dir_all(&work);
    }
    if cfg!(windows) {
        graphyne_core::toolchain::add_to_user_path(&bin)?;
        graphyne_core::toolchain::refresh_path();
    }
    Ok(format!("Kotlin {KOTLINC_VERSION}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_aliases() {
        assert_eq!(lang("C++").map(|l| l.id), Some("cpp"));
        assert_eq!(lang(" ts ").map(|l| l.id), Some("javascript"));
        assert_eq!(lang("c#").map(|l| l.id), Some("csharp"));
        assert!(lang("cobol").is_none());
        // Every id is unique and every language has a winget id in winget's own form.
        let all: Vec<&str> = ids().collect();
        let mut dedup = all.clone();
        dedup.dedup();
        assert_eq!(all, dedup);
        for p in LANGS.iter().flat_map(|l| l.packages.iter()) {
            assert!(p.winget.contains('.') && !p.winget.contains(' '), "{}", p.winget);
        }
    }

    /// The installer's language page offers exactly these languages.
    #[test]
    fn the_installer_lists_the_same_languages() {
        let iss = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../packaging/windows/graphyne.iss")).unwrap();
        let ids_line = iss.lines().find(|l| l.trim_start().starts_with("LangIds =")).expect("LangIds in graphyne.iss");
        assert!(ids_line.contains(&format!("'{}'", ids().collect::<Vec<_>>().join(","))), "{ids_line}");
        for id in ids() {
            assert!(iss.contains(&format!(r#"Name: "langs\{id}""#)), "graphyne.iss has no component for {id}");
        }
    }

    #[test]
    fn a_wrong_language_is_refused_before_anything_is_installed() {
        assert_eq!(install(&["python,cobol".to_string()]), 2);
        assert_eq!(install(&[]), 2);
    }
}
