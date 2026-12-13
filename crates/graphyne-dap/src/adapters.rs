//! Language → debug adapter matrix and `launch` configurations (spec §6.3, DAP column).
//! Everything here may block (PATH probing, `cargo build`): background executors only.

use crate::client::Transport;
use graphyne_core::LanguageId;
use graphyne_core::testing::{Framework, TestCommand};
use graphyne_core::toolchain::hidden_command;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// A ready-to-start adapter plus the `launch` request arguments.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub name: &'static str,
    pub adapter_id: &'static str,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub transport: Transport,
    pub cwd: PathBuf,
    pub launch: Value,
}

impl Resolved {
    /// The adapter starts the program as soon as `launch` arrives and says `initialized`
    /// before it (GDB): breakpoints go first, then `launch`, then `configurationDone`.
    /// Others wait for `configurationDone` and some say `initialized` only after `launch`.
    pub fn launch_after_breakpoints(&self) -> bool {
        self.name == "gdb"
    }
}

/// Locate an executable on PATH (Windows extensions honoured).
pub fn which(program: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".cargo").join("bin"));
    }
    if cfg!(windows) {
        dirs.push(PathBuf::from(r"C:\Program Files\LLVM\bin"));
    }
    dirs.into_iter().flat_map(|d| exts.iter().map(move |e| d.join(format!("{program}{e}")))).find(|c| c.is_file())
}

/// `program` (installed since Graphyne started counts too), or what to install to debug `lang`.
fn need(program: &'static str, lang: LanguageId) -> Result<PathBuf, String> {
    if let Some(p) = graphyne_core::toolchain::find(program) {
        return Ok(p);
    }
    Err(match graphyne_core::toolchain::missing(program) {
        Some(m) => m.debug_message(lang),
        None => format!("{program} isn't installed, so {} can't be debugged", lang.name()),
    })
}

/// A folder in the user's temp directory for one file's debug build (emptied first).
fn build_dir(kind: &str, file: &Path) -> Result<PathBuf, String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    file.hash(&mut h);
    let dir = graphyne_core::fs_util::user_temp_dir().join(format!("graphyne-debug-{kind}")).join(format!("{:016x}", h.finish()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir)
}

/// The compiler's errors, at most 12 lines.
fn compile_errors(tool: &str, out: &std::process::Output) -> String {
    let all = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    let lines: Vec<&str> = all.lines().filter(|l| !l.trim().is_empty()).collect();
    let errors: Vec<&str> = lines.iter().copied().filter(|l| l.contains("error")).take(12).collect();
    let shown = if errors.is_empty() { lines.iter().rev().take(12).rev().copied().collect::<Vec<_>>().join("\n") } else { errors.join("\n") };
    format!("{tool} failed:\n{shown}")
}

/// `package a.b;` (Java, Kotlin, Scala) at the top of a file.
fn source_package(text: &str) -> Option<String> {
    text.lines().map(str::trim).find(|l| l.starts_with("package ")).map(|l| l["package ".len()..].trim().trim_end_matches(';').trim().to_string()).filter(|p| !p.is_empty())
}

/// A JVM program for Graphyne's own debugger (`bridge::jvm`): the `java` command it runs in a
/// terminal tab under JDWP, and where its sources are.
fn jvm(title: &str, command: Vec<String>, cwd: &Path, source_roots: Vec<PathBuf>, root: &Path, adapter_id: &'static str) -> Result<Resolved, String> {
    let me = std::env::current_exe().map_err(|e| format!("Graphyne's own path: {e}"))?;
    Ok(Resolved {
        name: "jvm",
        adapter_id,
        program: me,
        args: vec![crate::bridge::ARG.into(), "jvm".into()],
        env: Vec::new(),
        transport: Transport::Stdio,
        cwd: cwd.to_path_buf(),
        launch: json!({ "type": "jvm", "request": "launch", "name": format!("Graphyne: {title}"), "command": command, "cwd": cwd, "sourceRoots": source_roots, "project": root }),
    })
}

/// Java: the file and the sources it uses (`-sourcepath`, its package's root folder) built
/// with `javac -g` into the temp folder.
fn java(file: &Path, dir: &Path, title: &str, root: &Path, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let java = need("java", LanguageId::Java)?;
    let next_to_java = java.parent().map(|d| d.join(if cfg!(windows) { "javac.exe" } else { "javac" })).filter(|p| p.is_file());
    let javac = next_to_java
        .or_else(|| graphyne_core::toolchain::find("javac"))
        .ok_or("javac isn't installed (only a JRE, without the compiler): install a JDK, e.g. from adoptium.net")?;
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let package = source_package(&text);
    let depth = package.as_deref().map(|p| p.split('.').count()).unwrap_or(0);
    let source_root = (0..depth).try_fold(dir.to_path_buf(), |d, _| d.parent().map(Path::to_path_buf)).unwrap_or_else(|| dir.to_path_buf());
    let out = build_dir("java", file)?;
    progress("Compiling with javac…");
    let result = hidden_command(&javac.to_string_lossy())
        .args(["-g", "-encoding", "UTF-8", "-d"])
        .arg(&out)
        .arg("-sourcepath")
        .arg(&source_root)
        .arg(file)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("javac: {e}"))?;
    if !result.status.success() {
        return Err(compile_errors("javac", &result));
    }
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let main = match &package {
        Some(p) => format!("{p}.{stem}"),
        None => stem,
    };
    let command = vec![java.to_string_lossy().to_string(), "-cp".into(), out.to_string_lossy().to_string(), main];
    jvm(title, command, dir, vec![source_root, dir.to_path_buf()], root, "java")
}

/// The JVM class Kotlin puts a file's top-level functions in: `main.kt` → `MainKt`, or the
/// name given with `@file:JvmName("…")`.
fn kotlin_file_class(file: &Path, text: &str) -> String {
    if let Some(rest) = text.lines().map(str::trim).find_map(|l| l.strip_prefix("@file:JvmName(\"")) {
        if let Some(name) = rest.split('"').next() {
            return name.to_string();
        }
    }
    let stem = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut chars = stem.chars();
    let first = chars.next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default();
    let rest: String = chars.map(|c| if c.is_alphanumeric() || c == '_' { c } else { '_' }).collect();
    format!("{first}{rest}Kt")
}

/// Kotlin: the file compiled with `kotlinc` into a jar with Kotlin's runtime, run with `java`.
fn kotlin(file: &Path, dir: &Path, title: &str, root: &Path, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let kotlinc = need("kotlinc", LanguageId::Kotlin)?;
    let java = need("java", LanguageId::Kotlin)?;
    let text = std::fs::read_to_string(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let out = build_dir("kotlin", file)?;
    let jar = out.join("app.jar");
    progress("Compiling with kotlinc…");
    let result = hidden_command(&kotlinc.to_string_lossy())
        .arg(file)
        .args(["-include-runtime", "-d"])
        .arg(&jar)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("kotlinc: {e}"))?;
    if !result.status.success() || !jar.is_file() {
        return Err(compile_errors("kotlinc", &result));
    }
    let class = kotlin_file_class(file, &text);
    let main = match source_package(&text) {
        Some(p) => format!("{p}.{class}"),
        None => class,
    };
    let command = vec![java.to_string_lossy().to_string(), "-cp".into(), jar.to_string_lossy().to_string(), main];
    jvm(title, command, dir, vec![dir.to_path_buf()], root, "kotlin")
}

/// Scala through scala-cli: it compiles the file and prints the `java` command that runs it
/// (`--command`); Graphyne runs that under its debugger.
fn scala(file: &Path, dir: &Path, title: &str, root: &Path, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let scala_cli = need("scala-cli", LanguageId::Scala)?;
    progress("Compiling with scala-cli…");
    // No build server left running (Bloop): compile in this process.
    let result = hidden_command(&scala_cli.to_string_lossy())
        .args(["run", "--server=false", "--command"])
        .arg(file)
        .current_dir(dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("scala-cli: {e}"))?;
    if !result.status.success() {
        return Err(compile_errors("scala-cli", &result));
    }
    let command: Vec<String> = String::from_utf8_lossy(&result.stdout).lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect();
    if command.first().is_none_or(|j| !j.to_lowercase().contains("java")) {
        return Err(format!("scala-cli didn't print the java command: {}", command.join(" ")));
    }
    jvm(title, command, dir, vec![dir.to_path_buf()], root, "scala")
}

/// Dart through the SDK's own debug adapter (`dart debug_adapter`). The program runs in a
/// terminal tab (`console: terminal` → runInTerminal), from its package folder.
fn dart(file: &Path, dir: &Path, title: &str, root: &Path) -> Result<Resolved, String> {
    let dart = need("dart", LanguageId::Dart)?;
    let cwd = graphyne_core::run::find_up(file, root, "pubspec.yaml").unwrap_or_else(|| dir.to_path_buf());
    Ok(Resolved {
        name: "dart",
        adapter_id: "dart",
        program: dart,
        args: vec!["debug_adapter".into()],
        env: Vec::new(),
        transport: Transport::Stdio,
        cwd: cwd.clone(),
        launch: json!({
            "type": "dart", "request": "launch", "name": format!("Graphyne: {title}"),
            "program": file, "cwd": cwd, "console": "terminal",
            "debugSdkLibraries": false, "debugExternalPackageLibraries": false, "evaluateGettersInDebugViews": true,
        }),
    })
}

/// netcoredbg (Samsung, MIT): the .NET debugger Graphyne downloads on first use.
const NETCOREDBG_VERSION: &str = "3.2.0-1092";

/// netcoredbg's package for this computer and its SHA-256 (as GitHub lists it).
fn netcoredbg_package() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, graphyne_core::toolchain::machine_arch()) {
        ("windows", "x86_64") => Some(("netcoredbg-win64.zip", "3c410a45fa502415203a94fcb88654af65bf8e3dac158a5527a722e7a6b9274a")),
        ("linux", "x86_64") => Some(("netcoredbg-linux-amd64.tar.gz", "080eb3b2d2152465f599d3b33d1ee6e747794e11cc0a3773ec689f5e5f2c5afa")),
        ("macos", "aarch64") => Some(("netcoredbg-osx-arm64.zip", "f4fa33b3ff874910cc184b4bb3b9c56d0abdf5c6521cee0b144d7c6e4a6e59ea")),
        _ => None,
    }
}

/// `netcoredbg.exe`: `GRAPHYNE_NETCOREDBG_PATH`, `netcoredbg` on PATH, else Graphyne's copy
/// (about 3 MB, once).
fn netcoredbg(progress: &dyn Fn(&str)) -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("GRAPHYNE_NETCOREDBG_PATH").filter(|p| !p.is_empty()).map(PathBuf::from) {
        return if p.is_file() { Ok(p) } else { Err(format!("GRAPHYNE_NETCOREDBG_PATH: {} not found", p.display())) };
    }
    if let Some(p) = which("netcoredbg") {
        return Ok(p);
    }
    let dir = graphyne_core::session::state_dir().ok_or("no folder for Graphyne's state")?.join("adapters").join(format!("netcoredbg-{NETCOREDBG_VERSION}"));
    let exe = dir.join("netcoredbg").join(if cfg!(windows) { "netcoredbg.exe" } else { "netcoredbg" });
    if exe.is_file() {
        return Ok(exe);
    }
    let (package, sha256) = netcoredbg_package().ok_or("Install netcoredbg (github.com/Samsung/netcoredbg) to debug C#")?;
    progress(&format!("Downloading the .NET debugger (netcoredbg {NETCOREDBG_VERSION}, about 3 MB, once)…"));
    let url = format!("https://github.com/Samsung/netcoredbg/releases/download/{NETCOREDBG_VERSION}/{package}");
    let staging = graphyne_core::download::fetch_unpacked(&url, sha256, &dir)
        .map_err(|e| format!("Could not download the .NET debugger (netcoredbg {NETCOREDBG_VERSION}) from {url}: {e}. Check the connection"))?;
    let moved = std::fs::rename(staging.join("netcoredbg"), dir.join("netcoredbg"));
    let _ = std::fs::remove_dir_all(&staging);
    moved.map_err(|e| format!("installing netcoredbg: {e}"))?;
    if exe.is_file() { Ok(exe) } else { Err("the netcoredbg package has no netcoredbg program".into()) }
}

/// C# through netcoredbg: the project (or, .NET 10, the single file) is built with `dotnet
/// build` first. netcoredbg runs the program itself; its output goes to the debug console.
fn csharp(file: &Path, dir: &Path, title: &str, root: &Path, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let dotnet = need("dotnet", LanguageId::CSharp)?;
    let project = graphyne_core::run::find_project_file(file, root, "csproj");
    let target = project.as_deref().unwrap_or(file);
    let cwd = project.as_ref().and_then(|p| p.parent()).unwrap_or(dir).to_path_buf();
    progress("Building with dotnet…");
    let out = hidden_command(&dotnet.to_string_lossy())
        .arg("build")
        .arg(target)
        // `-t:Build`: with -getProperty alone dotnet only evaluates the project.
        .args(["-c", "Debug", "-nologo", "-t:Build", "-getProperty:TargetPath"])
        .env("DOTNET_NOLOGO", "1")
        .current_dir(&cwd)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("dotnet: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if !out.status.success() {
        let all = format!("{text}{}", String::from_utf8_lossy(&out.stderr));
        let errors: Vec<&str> = all.lines().filter(|l| l.contains("error")).take(12).collect();
        let shown = if errors.is_empty() { all.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n") } else { errors.join("\n") };
        return Err(format!("dotnet build failed:\n{shown}"));
    }
    let dll = text.lines().map(str::trim).filter(|l| l.to_ascii_lowercase().ends_with(".dll") || l.to_ascii_lowercase().ends_with(".exe")).last().map(PathBuf::from);
    let dll = dll.filter(|p| p.is_file()).ok_or_else(|| format!("dotnet build didn't say where the program is ({})", text.trim()))?;
    let adapter = netcoredbg(progress)?;
    Ok(Resolved {
        name: "netcoredbg",
        adapter_id: "coreclr",
        program: adapter,
        args: vec!["--interpreter=vscode".into()],
        env: Vec::new(),
        transport: Transport::Stdio,
        cwd: cwd.clone(),
        launch: json!({ "type": "coreclr", "request": "launch", "name": format!("Graphyne: {title}"), "program": dll, "args": [], "cwd": cwd, "stopAtEntry": false, "justMyCode": true }),
    })
}

/// PHP through Xdebug, which Graphyne talks to itself (`bridge::dbgp`): Graphyne runs as the
/// debug adapter, the script runs in a terminal tab with Xdebug loaded for this session.
fn php(file: &Path, dir: &Path, title: &str, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let php = need("php", LanguageId::Php)?;
    let info = crate::php::inspect(&php)?;
    let mut php_args: Vec<String> = Vec::new();
    if !info.xdebug {
        let dll = crate::php::xdebug_for(&info, progress)?;
        php_args.extend(["-d".into(), format!("zend_extension={}", dll.display())]);
    }
    for setting in ["xdebug.mode=debug", "xdebug.start_with_request=yes", "xdebug.client_host=127.0.0.1"] {
        php_args.extend(["-d".into(), setting.into()]);
    }
    let me = std::env::current_exe().map_err(|e| format!("Graphyne's own path: {e}"))?;
    Ok(Resolved {
        name: "xdebug",
        adapter_id: "php",
        program: me,
        args: vec![crate::bridge::ARG.into(), "php".into()],
        env: Vec::new(),
        transport: Transport::Stdio,
        cwd: dir.to_path_buf(),
        launch: json!({ "type": "php", "request": "launch", "name": format!("Graphyne: {title}"), "program": file, "cwd": dir, "php": php, "phpArgs": php_args }),
    })
}

/// Ruby through its debug gem (rdbg; part of Ruby since 3.1). The program opens the DAP port
/// itself (`-r debug/open`, waiting at its first line) in a terminal tab; Graphyne connects.
fn ruby(file: &Path, dir: &Path, title: &str) -> Result<Resolved, String> {
    let ruby = need("ruby", LanguageId::Ruby)?;
    let has_debug = hidden_command(&ruby.to_string_lossy())
        .args(["-e", "require 'debug/version'"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !has_debug {
        return Err("Ruby's debugger isn't installed: run `gem install debug` (it comes with Ruby 3.1 and newer)".into());
    }
    let port = free_port().ok_or("no free TCP port")?;
    Ok(Resolved {
        name: "rdbg",
        adapter_id: "rdbg",
        program: ruby,
        args: vec!["-r".into(), "debug/open".into(), file.to_string_lossy().to_string()],
        // ERROR: no "DEBUGGER: Connected." lines between the program's output.
        env: vec![("RUBY_DEBUG_HOST".into(), "127.0.0.1".into()), ("RUBY_DEBUG_PORT".into(), port.to_string()), ("RUBY_DEBUG_LOG_LEVEL".into(), "ERROR".into())],
        transport: Transport::Terminal { port },
        cwd: dir.to_path_buf(),
        launch: json!({ "type": "rdbg", "request": "launch", "name": format!("Graphyne: {title}"), "script": file, "cwd": dir, "localfs": true }),
    })
}

/// Lua through lua-debug (downloaded on first use). The program runs on lua-debug's own Lua of
/// the computer's Lua version (5.4 without one), in a terminal tab.
fn lua(file: &Path, dir: &Path, title: &str, root: &Path, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    use graphyne_core::lua;
    let ext = lua::lua_debug(progress)?;
    let runtime = lua::system_lua().and_then(|l| lua::runtime_of(&l)).unwrap_or("lua54");
    let program = ext.join("bin").join(if cfg!(windows) { "lua-debug.exe" } else { "lua-debug" });
    let d = dir.to_string_lossy().replace('\\', "/");
    Ok(Resolved {
        name: "lua-debug",
        adapter_id: "lua",
        program,
        args: Vec::new(),
        env: Vec::new(),
        transport: Transport::Stdio,
        cwd: dir.to_path_buf(),
        // What lua-debug's VS Code extension fills in (configurationProvider.js).
        launch: json!({
            "type": "lua", "request": "launch", "name": format!("Graphyne: {title}"),
            "program": file, "cwd": dir, "workspaceFolder": root,
            "stopOnEntry": false, "stopOnThreadEntry": false,
            "luaVersion": runtime, "luaArch": "x86_64",
            "console": "integratedTerminal", "outputCapture": [],
            "sourceCoding": if cfg!(windows) { "ansi" } else { "utf8" }, "pathFormat": "path",
            "path": [format!("{d}/?.lua")], "cpath": [format!("{d}/?.{}", if cfg!(windows) { "dll" } else { "so" })],
            "configuration": { "variables": { "showIntegerAsHex": false } },
        }),
    })
}

/// Get `lang`'s debugger ready ahead of time (the installer's language page,
/// `graphyne --install-tools`): what debugging would download on first use is downloaded now.
/// Returns what is ready ("CodeLLDB 1.12.3"), or `None` when the language needs nothing.
/// The language's toolchain has to be installed first where the debugger comes from it.
pub fn prefetch(lang: LanguageId, progress: &dyn Fn(&str)) -> Result<Option<String>, String> {
    match lang {
        LanguageId::Rust => codelldb_ready(progress).map(Some),
        LanguageId::C | LanguageId::Cpp => {
            // GDB with DAP is used when it is there; LLDB otherwise.
            if let Some(gdb) = which("gdb").filter(|g| gdb_speaks_dap(g)) {
                return Ok(Some(format!("GDB ({})", gdb.display())));
            }
            codelldb_ready(progress).map(Some)
        }
        LanguageId::JavaScript | LanguageId::TypeScript => {
            progress(&format!("Downloading the JavaScript debugger (js-debug {JS_DEBUG_VERSION})…"));
            js_debug_server().map(|_| Some(format!("js-debug {JS_DEBUG_VERSION}")))
        }
        LanguageId::Go => delve(progress).map(|p| Some(format!("Delve ({})", p.display()))),
        LanguageId::CSharp => netcoredbg(progress).map(|_| Some(format!("netcoredbg {NETCOREDBG_VERSION}"))),
        LanguageId::Php => {
            let php = need("php", LanguageId::Php)?;
            let info = crate::php::inspect(&php)?;
            if info.xdebug {
                return Ok(Some("Xdebug (PHP's own)".into()));
            }
            crate::php::xdebug_for(&info, progress).map(|_| Some("Xdebug".into()))
        }
        LanguageId::Lua => graphyne_core::lua::lua_debug(progress).map(|_| Some("lua-debug".into())),
        LanguageId::Python => {
            use graphyne_core::python_env::{self, Step};
            let python = python_env::base_python().ok_or("Python isn't installed")?;
            let step = |s: Step| {
                progress(match s {
                    Step::DownloadingUv => "Downloading uv (about 15 MB)…",
                    _ => "Installing the Python debugger (debugpy)…",
                })
            };
            python_env::private_debugpy(&python, &step).map(|_| Some("debugpy".into()))
        }
        _ => Ok(None),
    }
}

fn codelldb_ready(progress: &dyn Fn(&str)) -> Result<String, String> {
    match which("codelldb") {
        Some(p) => Ok(format!("CodeLLDB ({})", p.display())),
        None => codelldb(progress).map(|_| format!("CodeLLDB {CODELLDB_VERSION}")),
    }
}

fn free_port() -> Option<u16> {
    std::net::TcpListener::bind(("127.0.0.1", 0)).ok()?.local_addr().ok().map(|a| a.port())
}

/// Resolve the adapter and launch configuration for debugging `file`.
pub fn resolve(file: &Path, root: &Path) -> Result<Resolved, String> {
    resolve_with_progress(file, root, &|_| {})
}

/// [`resolve`], telling `progress` about the slow steps (building, downloading an adapter).
pub fn resolve_with_progress(file: &Path, root: &Path, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let lang = LanguageId::from_path(file);
    let dir = file.parent().unwrap_or(root).to_path_buf();
    let title = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    match lang {
        LanguageId::Python => python(file, &dir, &title, root, progress),
        LanguageId::Rust => rust(file, root, &title, progress),
        LanguageId::C | LanguageId::Cpp => native(file, &dir, &title, lang, progress),
        LanguageId::Go => go(file, &dir, &title, progress),
        LanguageId::JavaScript | LanguageId::TypeScript => node(file, &dir, &title, lang),
        LanguageId::Lua => lua(file, &dir, &title, root, progress),
        LanguageId::Ruby => ruby(file, &dir, &title),
        LanguageId::Php => php(file, &dir, &title, progress),
        LanguageId::CSharp => csharp(file, &dir, &title, root, progress),
        LanguageId::Dart => dart(file, &dir, &title, root),
        LanguageId::Java => java(file, &dir, &title, root, progress),
        LanguageId::Kotlin => kotlin(file, &dir, &title, root, progress),
        LanguageId::Scala => scala(file, &dir, &title, root, progress),
        other => Err(format!("No debugger configured for {} yet", other.name())),
    }
}

/// Debug tests: the test runner itself under the language's debugger, picked down to `cmd`'s
/// tests (`graphyne_core::testing::command`). pytest runs as debugpy's module, Jest / Vitest
/// under js-debug, cargo's test binary under LLDB (its output in the debug console, where the
/// results are read from), `go test` through Delve's test mode. Timeouts are off: a test that
/// waits at a breakpoint mustn't fail for it.
pub fn resolve_test(cmd: &TestCommand, title: &str, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    if let Some(report) = &cmd.report {
        let _ = std::fs::remove_file(report);
    }
    let mut r = match cmd.framework {
        Framework::Pytest => {
            let mut r = python(&cmd.file, &cmd.cwd, title, &cmd.root, progress)?;
            let launch = r.launch.as_object_mut().ok_or("bad launch")?;
            launch.remove("program");
            launch.insert("module".into(), json!("pytest"));
            launch.insert("args".into(), json!(cmd.args.iter().skip(2).collect::<Vec<_>>()));
            r
        }
        Framework::Jest | Framework::Vitest => {
            let lang = if cmd.file.extension().is_some_and(|e| e.to_string_lossy().starts_with('t')) { LanguageId::TypeScript } else { LanguageId::JavaScript };
            let mut r = node(&cmd.file, &cmd.cwd, title, lang)?;
            let (script, rest) = cmd.args.split_first().ok_or("no test runner script")?;
            let mut args: Vec<String> = rest.to_vec();
            if cmd.framework == Framework::Jest {
                // One process (no workers) and no 5-second limit while paused.
                args.extend(["--runInBand".into(), "--testTimeout=86400000".into()]);
            } else {
                args.push("--testTimeout=0".into());
            }
            let launch = r.launch.as_object_mut().ok_or("bad launch")?;
            launch.insert("program".into(), json!(script));
            launch.insert("args".into(), json!(args));
            // Vitest runs the tests in child processes.
            launch.insert("autoAttachChildProcesses".into(), json!(true));
            r
        }
        Framework::Cargo => {
            need("cargo", LanguageId::Rust)?;
            progress("Building the tests with cargo…");
            let exe = cargo_test_binary(&cmd.cwd, &cmd.cargo_build_args())?;
            let (name, program, args, transport) = lldb_adapter(progress)?;
            let mut launch = lldb_launch(name, title, &exe, &cmd.cwd, "rust");
            let mut test_args = cmd.filter_args();
            test_args.push("--test-threads=1".into());
            if let Some(report) = &cmd.report {
                // libtest's own list of outcomes ("ok a::b", "failed a::c"): the results, whatever
                // happens to the program's output.
                let log = report.with_extension("log");
                let _ = std::fs::remove_file(&log);
                test_args.extend(["--logfile".into(), log.to_string_lossy().to_string()]);
            }
            if let Some(l) = launch.as_object_mut() {
                l.insert("args".into(), json!(test_args));
                // The report (with the failures' messages) to a file when the debugger can.
                if let (Some(report), true) = (&cmd.report, name == "codelldb") {
                    l.insert("stdio".into(), json!([null, report, null]));
                }
            }
            Resolved { name, adapter_id: "lldb", program, args, env: Vec::new(), transport, cwd: cmd.cwd.clone(), launch }
        }
        Framework::Go => {
            let mut r = go(&cmd.file, &cmd.cwd, title, progress)?;
            let mut args = vec!["-test.v".to_string(), "-test.timeout=0".into()];
            if let Some(pattern) = cmd.go_run_pattern() {
                args.extend(["-test.run".into(), pattern]);
            }
            let launch = r.launch.as_object_mut().ok_or("bad launch")?;
            launch.insert("mode".into(), json!("test"));
            launch.insert("program".into(), json!(cmd.cwd));
            launch.insert("args".into(), json!(args));
            r
        }
    };
    if let Some(launch) = r.launch.as_object_mut() {
        launch.insert("cwd".into(), json!(cmd.cwd));
        if !cmd.env.is_empty() {
            let env = launch.entry("env").or_insert_with(|| json!({}));
            if let Some(env) = env.as_object_mut() {
                for (k, v) in &cmd.env {
                    env.insert(k.clone(), json!(v));
                }
            }
        }
    }
    Ok(r)
}

/// `cargo test --no-run`: build the test binaries and pick the one `build_args` mean (`--test
/// api` → api's; else the library's unit tests, then a binary's).
fn cargo_test_binary(crate_dir: &Path, build_args: &[String]) -> Result<PathBuf, String> {
    let out = hidden_command("cargo")
        .args(["test", "--no-run", "--message-format=json-render-diagnostics"])
        .args(build_args)
        .current_dir(crate_dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cargo: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("cargo test --no-run failed:\n{}", err.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")));
    }
    pick_test_binary(&String::from_utf8_lossy(&out.stdout), build_args).ok_or_else(|| "cargo built no test binary for this file".to_string())
}

fn pick_test_binary(json_lines: &str, build_args: &[String]) -> Option<PathBuf> {
    // (target name, kinds, executable) of the test builds.
    let tests: Vec<(String, Vec<String>, PathBuf)> = json_lines
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["reason"] == "compiler-artifact" && v["profile"]["test"] == true)
        .filter_map(|v| {
            let exe = PathBuf::from(v["executable"].as_str()?);
            let name = v["target"]["name"].as_str()?.to_string();
            let kinds = v["target"]["kind"].as_array()?.iter().filter_map(|k| k.as_str().map(str::to_string)).collect();
            Some((name, kinds, exe))
        })
        .collect();
    let wanted = build_args.iter().skip_while(|a| *a != "--test").nth(1);
    let pick = match wanted {
        Some(name) => tests.iter().find(|(n, k, _)| n == name && k.iter().any(|k| k == "test")),
        None => tests.iter().find(|(_, k, _)| k.iter().any(|k| k.ends_with("lib"))).or_else(|| tests.iter().find(|(_, k, _)| k.iter().any(|k| k == "bin"))),
    };
    pick.map(|(_, _, exe)| exe.clone())
}

/// The CodeLLDB release Graphyne downloads on first use (Vadim Chugunov, MIT: LLDB with Rust
/// support and a DAP adapter, from its VS Code package).
const CODELLDB_VERSION: &str = "1.12.3";

/// CodeLLDB's package for this computer and its SHA-256 (as GitHub lists it).
fn codelldb_package() -> Option<(&'static str, &'static str)> {
    match (std::env::consts::OS, graphyne_core::toolchain::machine_arch()) {
        ("windows", "x86_64") => Some(("codelldb-win32-x64.vsix", "a916e509308dac817732f63ca604a8b93ed29cd16f38a2fa9f0b64ed58e8f51a")),
        ("linux", "x86_64") => Some(("codelldb-linux-x64.vsix", "1cd7f386598022b51a5b93b9ffa23e812b23f519cfe1833384ec4bef4bfd1be1")),
        ("macos", "aarch64") => Some(("codelldb-darwin-arm64.vsix", "2f114a990e1b368dd1dbd33c80c0e719767af2d228391ec0df0571c957f9ac91")),
        ("macos", "x86_64") => Some(("codelldb-darwin-x64.vsix", "e25cc716b94c62c07fec268ff2785d2b797245b160502baef8b9c970a0c4d8e8")),
        _ => None,
    }
}

/// `codelldb.exe`: `GRAPHYNE_CODELLDB_PATH` (the unpacked `extension` folder or the exe itself),
/// else Graphyne's copy, downloaded (about 50 MB) and checked on first use.
fn codelldb(progress: &dyn Fn(&str)) -> Result<PathBuf, String> {
    let exe_in = |ext: &Path| ext.join("adapter").join(if cfg!(windows) { "codelldb.exe" } else { "codelldb" });
    if let Some(p) = std::env::var_os("GRAPHYNE_CODELLDB_PATH").filter(|p| !p.is_empty()).map(PathBuf::from) {
        let exe = if p.is_dir() { exe_in(&p) } else { p };
        return if exe.is_file() { Ok(exe) } else { Err(format!("GRAPHYNE_CODELLDB_PATH: {} not found", exe.display())) };
    }
    let dir = graphyne_core::session::state_dir().ok_or("no folder for Graphyne's state")?.join("adapters").join(format!("codelldb-{CODELLDB_VERSION}"));
    let exe = exe_in(&dir.join("extension"));
    if exe.is_file() {
        return Ok(exe);
    }
    let (package, sha256) = codelldb_package().ok_or("No LLDB debug adapter found: install lldb-dap (LLVM) or CodeLLDB")?;
    progress(&format!("Downloading the LLDB debugger for Rust, C and C++ (CodeLLDB {CODELLDB_VERSION}, about 50 MB, once)…"));
    let url = format!("https://github.com/vadimcn/codelldb/releases/download/v{CODELLDB_VERSION}/{package}");
    let staging = graphyne_core::download::fetch_unpacked(&url, sha256, &dir)
        .map_err(|e| format!("Could not download the LLDB debugger (CodeLLDB {CODELLDB_VERSION}) from {url}: {e}. Check the connection, or install lldb-dap (LLVM)"))?;
    let moved = std::fs::rename(staging.join("extension"), dir.join("extension"));
    let _ = std::fs::remove_dir_all(&staging);
    moved.map_err(|e| format!("installing CodeLLDB: {e}"))?;
    if exe.is_file() { Ok(exe) } else { Err("the CodeLLDB package has no adapter/codelldb".into()) }
}

/// The js-debug release Graphyne downloads on first use (Microsoft, MIT), and its SHA-256.
const JS_DEBUG_VERSION: &str = "1.140.1";
const JS_DEBUG_SHA256: &str = "c72fab31bcbfdce6ad1f42adfd28eff8d4681dd3b03b5e2e6f9e72e6f9927faf";

/// A Windows system tool by full path: `tar` and `curl` from Git or MSYS on PATH take
/// `C:\…` for a remote host.
use graphyne_core::download::{curl_error, sha256_hex, system_tool};

/// `dapDebugServer.js` of js-debug: `GRAPHYNE_JS_DEBUG_PATH` (the unpacked `js-debug` folder or
/// the script itself), else Graphyne's copy, downloaded and checked on first use.
fn js_debug_server() -> Result<PathBuf, String> {
    if let Some(p) = std::env::var_os("GRAPHYNE_JS_DEBUG_PATH").map(PathBuf::from) {
        let script = if p.is_dir() { p.join("src").join("dapDebugServer.js") } else { p };
        return if script.is_file() { Ok(script) } else { Err(format!("GRAPHYNE_JS_DEBUG_PATH: {} not found", script.display())) };
    }
    let dir = graphyne_core::session::state_dir().ok_or("no folder for Graphyne's state")?.join("adapters").join(format!("js-debug-{JS_DEBUG_VERSION}"));
    let script = dir.join("js-debug").join("src").join("dapDebugServer.js");
    if script.is_file() {
        return Ok(script);
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let archive = dir.join("js-debug.tar.gz.part");
    let url = format!("https://github.com/microsoft/vscode-js-debug/releases/download/v{JS_DEBUG_VERSION}/js-debug-dap-v{JS_DEBUG_VERSION}.tar.gz");
    let failed = |what: &str| format!("Could not download the JavaScript debugger (js-debug {JS_DEBUG_VERSION}) from {url}: {what}. Check the connection, or unpack it yourself and set GRAPHYNE_JS_DEBUG_PATH");
    let out = hidden_command(&system_tool("curl").to_string_lossy())
        .args(["-fsSL", "--retry", "2", "--connect-timeout", "15", "-o"])
        .arg(&archive)
        .arg(&url)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| failed(&curl_error(e)))?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&archive);
        return Err(failed(String::from_utf8_lossy(&out.stderr).trim()));
    }
    let hash = sha256_hex(&archive)?;
    if hash != JS_DEBUG_SHA256 {
        let _ = std::fs::remove_file(&archive);
        return Err(failed(&format!("the file's SHA-256 is {hash}, expected {JS_DEBUG_SHA256}")));
    }
    // Unpack next to the final place, then move it in: a broken unpack leaves nothing behind.
    let staging = dir.join("unpacking");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| e.to_string())?;
    let out = hidden_command(&system_tool("tar").to_string_lossy())
        .arg("-xzf")
        .arg(&archive)
        .arg("-C")
        .arg(&staging)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("tar: {e}"))?;
    let _ = std::fs::remove_file(&archive);
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("unpacking js-debug failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
    }
    std::fs::rename(staging.join("js-debug"), dir.join("js-debug")).map_err(|e| format!("installing js-debug: {e}"))?;
    let _ = std::fs::remove_dir_all(&staging);
    if script.is_file() { Ok(script) } else { Err("the js-debug archive has no src/dapDebugServer.js".into()) }
}

/// Node.js through js-debug, which runs as a DAP server on a TCP port. The program runs in a
/// terminal tab; js-debug attaches to it in a child session (`startDebugging`). TypeScript
/// runs as is on Node ≥ 23.6 (types are stripped without moving code, so lines match).
fn node(file: &Path, dir: &Path, title: &str, lang: LanguageId) -> Result<Resolved, String> {
    let node = need("node", lang)?;
    let server = js_debug_server()?;
    let port = free_port().ok_or("no free TCP port")?;
    Ok(Resolved {
        name: "js-debug",
        adapter_id: "pwa-node",
        program: node.clone(),
        args: vec![server.to_string_lossy().to_string(), port.to_string(), "127.0.0.1".into()],
        env: Vec::new(),
        transport: Transport::Tcp { port },
        cwd: dir.to_path_buf(),
        launch: json!({
            "type": "pwa-node", "request": "launch", "name": format!("Graphyne: {title}"),
            "program": file, "cwd": dir, "runtimeExecutable": node,
            "console": "integratedTerminal", "skipFiles": ["<node_internals>/**"]
        }),
    })
}

fn python(file: &Path, dir: &Path, title: &str, root: &Path, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    use graphyne_core::python_env::{self, Step};
    // The project's interpreter (picked in the status bar, or its .venv), then the computer's
    // Python (a real one, not the Microsoft Store placeholder).
    let python = python_env::interpreter(root).or_else(python_env::base_python).ok_or_else(|| {
        graphyne_core::toolchain::missing_for_run(LanguageId::Python, file, root).map(|m| m.debug_message(LanguageId::Python)).unwrap_or_else(|| "Python isn't installed".into())
    })?;
    let mut env = Vec::new();
    // Explicit location (e.g. an isolated `pip install --target` folder) wins.
    if let Some(extra) = std::env::var_os("GRAPHYNE_DEBUGPY_PATH") {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let mut pp = extra.to_string_lossy().to_string();
        if let Some(existing) = std::env::var_os("PYTHONPATH") {
            pp = format!("{pp}{sep}{}", existing.to_string_lossy());
        }
        env.push(("PYTHONPATH".to_string(), pp));
    } else {
        let ok = hidden_command(&python.to_string_lossy())
            .args(["-c", "import debugpy"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            // Not in this environment (a system Python, conda, Poetry…): Graphyne's own copy,
            // installed once per Python version; the environment itself stays as it is.
            let step = |s: Step| {
                progress(match s {
                    Step::DownloadingUv => "Downloading uv (about 15 MB, once)…",
                    _ => "Installing the Python debugger (debugpy, once for this Python version)…",
                })
            };
            let own = python_env::private_debugpy(&python, &step)?;
            let sep = if cfg!(windows) { ";" } else { ":" };
            let mut pp = own.to_string_lossy().to_string();
            if let Some(existing) = std::env::var_os("PYTHONPATH").filter(|p| !p.is_empty()) {
                pp = format!("{pp}{sep}{}", existing.to_string_lossy());
            }
            env.push(("PYTHONPATH".to_string(), pp));
        }
    }
    Ok(Resolved {
        name: "debugpy",
        adapter_id: "debugpy",
        program: python,
        args: vec!["-m".into(), "debugpy.adapter".into()],
        env,
        transport: Transport::Stdio,
        cwd: dir.to_path_buf(),
        launch: json!({
            "type": "python", "request": "launch", "name": format!("Graphyne: {title}"),
            "program": file, "cwd": dir, "console": "integratedTerminal",
            // Program I/O lives in the terminal tab (runInTerminal); don't echo it to the console.
            "justMyCode": true, "redirectOutput": false, "showReturnValue": true
        }),
    })
}

/// lldb-dap (stdio) or CodeLLDB (TCP).
/// lldb-dap (LLVM; on macOS also Xcode's) or CodeLLDB on PATH, else Graphyne's CodeLLDB
/// (downloaded on first use).
fn lldb_adapter(progress: &dyn Fn(&str)) -> Result<(&'static str, PathBuf, Vec<String>, Transport), String> {
    let lldb_dap = which("lldb-dap").or_else(|| which("lldb-vscode")).or_else(xcode_lldb_dap);
    if let Some(p) = lldb_dap.filter(|p| lldb_dap_starts(p)) {
        return Ok(("lldb-dap", p, Vec::new(), Transport::Stdio));
    }
    let p = match which("codelldb") {
        Some(p) => p,
        None => codelldb(progress)?,
    };
    let port = free_port().ok_or("no free TCP port")?;
    // No disassembly view: stepping into code without sources (std on MSVC) steps over it.
    // The console evaluates expressions (`p.x + p.y`), not LLDB commands.
    let settings = json!({ "showDisassembly": "never", "consoleMode": "evaluate" }).to_string();
    Ok(("codelldb", p, vec!["--port".into(), port.to_string(), "--settings".into(), settings], Transport::Tcp { port }))
}

/// Xcode's lldb-dap (Xcode 16 and newer), which isn't on PATH: `xcrun --find lldb-dap`.
fn xcode_lldb_dap() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = hidden_command("xcrun").args(["--find", "lldb-dap"]).stdin(std::process::Stdio::null()).output().ok()?;
    let path = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    (out.status.success() && path.is_file()).then_some(path)
}

/// lldb-dap runs at all: LLVM's Windows build needs the Python DLL its LLDB was built with and,
/// without it, exits at once and silently (then Graphyne's CodeLLDB is used instead).
fn lldb_dap_starts(p: &Path) -> bool {
    hidden_command(&p.to_string_lossy())
        .arg("--help")
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() || String::from_utf8_lossy(&out.stdout).to_ascii_uppercase().contains("USAGE"))
}

/// `cargo build --message-format=json` and pick the produced binary.
fn cargo_build(crate_dir: &Path) -> Result<PathBuf, String> {
    let out = hidden_command("cargo")
        .args(["build", "--message-format=json-render-diagnostics"])
        .current_dir(crate_dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("cargo: {e}"))?;
    let mut exe = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v["reason"] == "compiler-artifact" {
            if let Some(path) = v["executable"].as_str() {
                exe = Some(PathBuf::from(path));
            }
        }
    }
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!("cargo build failed:\n{}", err.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n")));
    }
    exe.ok_or_else(|| "cargo build produced no executable (library crate?)".to_string())
}

fn rust(file: &Path, root: &Path, title: &str, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let crate_dir = graphyne_core::run::find_up(file, root, "Cargo.toml").ok_or("Cargo.toml not found for this file")?;
    need("cargo", LanguageId::Rust)?;
    progress("Building with cargo…");
    let exe = cargo_build(&crate_dir)?;
    let (name, program, args, transport) = lldb_adapter(progress)?;
    let launch = lldb_launch(name, title, &exe, &crate_dir, "rust");
    Ok(Resolved { name, adapter_id: "lldb", program, args, env: Vec::new(), transport, cwd: crate_dir.clone(), launch })
}

/// LLDB's launch request. The program runs in a terminal tab (it can read input): CodeLLDB's
/// "terminal", lldb-dap's "runInTerminal". `sourceLanguages` turns on CodeLLDB's formatting
/// of the language's types (Rust: String, Vec, Option…).
fn lldb_launch(adapter: &str, title: &str, exe: &Path, cwd: &Path, language: &str) -> Value {
    if adapter == "codelldb" {
        json!({
            "type": "lldb", "request": "launch", "name": format!("Graphyne: {title}"), "program": exe, "args": [], "cwd": cwd,
            "stopOnEntry": false, "terminal": "integrated", "sourceLanguages": [language]
        })
    } else {
        json!({ "type": "lldb-dap", "request": "launch", "name": format!("Graphyne: {title}"), "program": exe, "args": [], "cwd": cwd, "stopOnEntry": false, "runInTerminal": true })
    }
}

/// GDB's DAP mode (`gdb -i dap`) needs GDB 14+ built with Python; MinGW / w64devkit builds
/// often have no Python and answer "Interpreter `dap' unrecognized".
fn gdb_speaks_dap(gdb: &Path) -> bool {
    hidden_command(&gdb.to_string_lossy())
        .args(["-nx", "--batch", "-i", "dap"])
        .stdin(std::process::Stdio::null())
        .output()
        .is_ok_and(|out| out.status.success() && !String::from_utf8_lossy(&out.stderr).contains("unrecognized"))
}

fn native(file: &Path, dir: &Path, title: &str, lang: LanguageId, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let exe = graphyne_core::fs_util::user_temp_dir().join(if cfg!(windows) { "graphyne-debug.exe" } else { "graphyne-debug" });
    let compiler = if lang == LanguageId::Cpp { "g++" } else { "gcc" };
    need(compiler, lang)?;
    progress(&format!("Compiling with {compiler}…"));
    let out = hidden_command(compiler)
        .args(["-g", "-O0"])
        .arg(file)
        .arg("-o")
        .arg(&exe)
        .current_dir(dir)
        .output()
        .map_err(|e| format!("{compiler}: {e}"))?;
    if !out.status.success() {
        return Err(format!("{compiler} failed:\n{}", String::from_utf8_lossy(&out.stderr)));
    }
    // GDB ≥ 14 built with Python speaks DAP; otherwise LLDB. GRAPHYNE_C_DEBUGGER=lldb skips GDB.
    let lldb_wanted = std::env::var("GRAPHYNE_C_DEBUGGER").is_ok_and(|v| v.eq_ignore_ascii_case("lldb"));
    if let Some(gdb) = which("gdb").filter(|g| !lldb_wanted && gdb_speaks_dap(g)) {
        return Ok(Resolved {
            name: "gdb",
            adapter_id: "gdb",
            program: gdb,
            args: vec!["-q".into(), "-i".into(), "dap".into()],
            env: Vec::new(),
            transport: Transport::Stdio,
            cwd: dir.to_path_buf(),
            launch: json!({ "request": "launch", "name": format!("Graphyne: {title}"), "program": exe, "cwd": dir, "stopAtBeginningOfMainSubprogram": false }),
        });
    }
    let (name, program, args, transport) = lldb_adapter(progress)?;
    let launch = lldb_launch(name, title, &exe, dir, if lang == LanguageId::Cpp { "cpp" } else { "c" });
    Ok(Resolved { name, adapter_id: "lldb", program, args, env: Vec::new(), transport, cwd: dir.to_path_buf(), launch })
}

/// The delve release Graphyne installs with `go install` when `dlv` isn't there (MIT).
const DELVE_VERSION: &str = "v1.27.2";

/// `dlv`: `GRAPHYNE_DLV_PATH`, on PATH, in GOPATH/bin (where `go install` puts it), else
/// Graphyne's own copy, built with `go install` on first use — the Go toolchain checks the
/// download against its checksum database.
fn delve(progress: &dyn Fn(&str)) -> Result<PathBuf, String> {
    let exe_name = if cfg!(windows) { "dlv.exe" } else { "dlv" };
    if let Some(p) = std::env::var_os("GRAPHYNE_DLV_PATH").filter(|p| !p.is_empty()).map(PathBuf::from) {
        return if p.is_file() { Ok(p) } else { Err(format!("GRAPHYNE_DLV_PATH: {} not found", p.display())) };
    }
    if let Some(p) = which("dlv") {
        return Ok(p);
    }
    let go = need("go", LanguageId::Go)?;
    let gopath = hidden_command(&go.to_string_lossy()).args(["env", "GOPATH"]).stdin(std::process::Stdio::null()).output().ok();
    if let Some(bin) = gopath.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).filter(|g| !g.is_empty()) {
        let p = Path::new(&bin).join("bin").join(exe_name);
        if p.is_file() {
            return Ok(p);
        }
    }
    let dir = graphyne_core::session::state_dir().ok_or("no folder for Graphyne's state")?.join("tools").join(format!("delve-{DELVE_VERSION}"));
    let exe = dir.join(exe_name);
    if exe.is_file() {
        return Ok(exe);
    }
    progress(&format!("Installing the Go debugger (delve {DELVE_VERSION}, once)…"));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let out = hidden_command(&go.to_string_lossy())
        .args(["install", &format!("github.com/go-delve/delve/cmd/dlv@{DELVE_VERSION}")])
        .env("GOBIN", &dir)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|e| format!("go install: {e}"))?;
    if !out.status.success() || !exe.is_file() {
        let err = String::from_utf8_lossy(&out.stderr);
        let last = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim();
        return Err(format!("Could not install the Go debugger (go install github.com/go-delve/delve/cmd/dlv@{DELVE_VERSION}): {last}"));
    }
    Ok(exe)
}

fn go(file: &Path, dir: &Path, title: &str, progress: &dyn Fn(&str)) -> Result<Resolved, String> {
    let dlv = delve(progress)?;
    let port = free_port().ok_or("no free TCP port")?;
    let program = graphyne_core::run::find_up(file, dir, "go.mod").unwrap_or_else(|| file.to_path_buf());
    Ok(Resolved {
        name: "delve",
        adapter_id: "go",
        program: dlv,
        args: vec!["dap".into(), format!("--listen=127.0.0.1:{port}")],
        env: Vec::new(),
        transport: Transport::Tcp { port },
        cwd: dir.to_path_buf(),
        // Delve sends the program's output to the debug console ("remote"; it has no terminal
        // tab on Windows) and builds into the temp folder, not `__debug_bin.exe` in the project.
        launch: json!({
            "request": "launch", "name": format!("Graphyne: {title}"), "mode": "debug", "program": program, "cwd": dir,
            "outputMode": "remote", "output": graphyne_core::fs_util::user_temp_dir().join(if cfg!(windows) { "graphyne-debug-go.exe" } else { "graphyne-debug-go" })
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_test_binary_of_the_file() {
        let lines = [
            r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"demo"},"profile":{"test":false},"executable":null}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["lib"],"name":"demo"},"profile":{"test":true},"executable":"t/demo-1.exe"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["bin"],"name":"demo"},"profile":{"test":true},"executable":"t/demo-2.exe"}"#,
            r#"{"reason":"compiler-artifact","target":{"kind":["test"],"name":"api"},"profile":{"test":true},"executable":"t/api-3.exe"}"#,
            r#"{"reason":"build-finished","success":true}"#,
        ]
        .join("\n");
        assert_eq!(pick_test_binary(&lines, &["--test".into(), "api".into()]), Some(PathBuf::from("t/api-3.exe")));
        assert_eq!(pick_test_binary(&lines, &["--lib".into()]), Some(PathBuf::from("t/demo-1.exe")));
        assert_eq!(pick_test_binary(&lines, &[]), Some(PathBuf::from("t/demo-1.exe")));
        assert_eq!(pick_test_binary(&lines, &["--test".into(), "other".into()]), None);
    }
}
