//! Language → language-server matrix (spec §6.3) and executable discovery.

use graphyne_core::LanguageId;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct ServerSpec {
    /// Stable key; one server instance per key per project.
    pub name: &'static str,
    pub program: &'static str,
    pub args: &'static [&'static str],
    /// Shown when the server is missing.
    pub install_hint: &'static str,
}

macro_rules! spec {
    ($name:expr, $prog:expr, [$($arg:expr),*], $hint:expr) => {
        ServerSpec { name: $name, program: $prog, args: &[$($arg),*], install_hint: $hint }
    };
}

static RUST: &[ServerSpec] = &[spec!("rust-analyzer", "rust-analyzer", [], "rustup component add rust-analyzer")];
static PYTHON: &[ServerSpec] = &[
    spec!("pyright", "pyright-langserver", ["--stdio"], "pip install pyright"),
    spec!("basedpyright", "basedpyright-langserver", ["--stdio"], "pip install basedpyright"),
    spec!("pylsp", "pylsp", [], "pip install python-lsp-server"),
    spec!("jedi", "jedi-language-server", [], "pip install jedi-language-server"),
];
/// TypeScript 7 and newer (written in Go) has the server built in; older versions need one of
/// the other two. [`find_typescript`] picks between them.
static TS: &[ServerSpec] = &[
    spec!("typescript", "tsc", ["--lsp", "--stdio"], "npm i -g typescript (version 7 or newer has the language server built in)"),
    spec!("vtsls", "vtsls", ["--stdio"], "npm i -g @vtsls/language-server"),
    spec!("tsserver", "typescript-language-server", ["--stdio"], "npm i -g typescript-language-server typescript@6"),
];
static GO: &[ServerSpec] = &[spec!("gopls", "gopls", [], "go install golang.org/x/tools/gopls@latest")];
static C_FAMILY: &[ServerSpec] = &[spec!("clangd", "clangd", [], "install LLVM (clangd)")];
static CSHARP: &[ServerSpec] = &[
    // Without --autoLoadProjects it opens files outside any project (no compiler errors);
    // its telemetry is on unless told otherwise, and Graphyne has none.
    spec!("roslyn-ls", "roslyn-language-server", ["--stdio", "--autoLoadProjects", "--telemetryLevel", "off"], "dotnet tool install -g roslyn-language-server --prerelease"),
    spec!("csharp-ls", "csharp-ls", [], "dotnet tool install -g csharp-ls"),
];
static JAVA: &[ServerSpec] = &[spec!("jdtls", "jdtls", [], "install Eclipse JDT LS")];
static KOTLIN: &[ServerSpec] = &[
    spec!("kotlin-lsp", "kotlin-lsp", ["--stdio"], "install JetBrains' Kotlin LSP (github.com/Kotlin/kotlin-lsp)"),
    spec!("kotlin-ls", "kotlin-language-server", [], "install kotlin-language-server"),
];
static PHP: &[ServerSpec] = &[spec!("intelephense", "intelephense", ["--stdio"], "npm i -g intelephense")];
static DART: &[ServerSpec] = &[spec!("dart", "dart", ["language-server"], "install the Dart SDK")];
static LUA: &[ServerSpec] = &[spec!("lua-ls", "lua-language-server", [], "install lua-language-server")];
static RUBY: &[ServerSpec] = &[spec!("ruby-lsp", "ruby-lsp", [], "gem install ruby-lsp")];
static SCALA: &[ServerSpec] = &[spec!("metals", "metals", [], "cs install metals")];
static SWIFT: &[ServerSpec] = &[spec!("sourcekit-lsp", "sourcekit-lsp", [], "install the Swift toolchain")];
static HTML: &[ServerSpec] = &[spec!("html-ls", "vscode-html-language-server", ["--stdio"], "npm i -g vscode-langservers-extracted")];
static CSS: &[ServerSpec] = &[spec!("css-ls", "vscode-css-language-server", ["--stdio"], "npm i -g vscode-langservers-extracted")];
static JSON: &[ServerSpec] = &[spec!("json-ls", "vscode-json-language-server", ["--stdio"], "npm i -g vscode-langservers-extracted")];
static SQL: &[ServerSpec] = &[spec!("sqls", "sqls", [], "go install github.com/sqls-server/sqls@latest")];
static TOML: &[ServerSpec] = &[spec!("taplo", "taplo", ["lsp", "stdio"], "cargo install taplo-cli --features lsp")];
static SHELL: &[ServerSpec] = &[spec!("bash-ls", "bash-language-server", ["start"], "npm i -g bash-language-server")];

pub fn specs_for(lang: LanguageId) -> &'static [ServerSpec] {
    use LanguageId::*;
    match lang {
        Rust => RUST,
        Python => PYTHON,
        TypeScript | Tsx | JavaScript => TS,
        Go => GO,
        C | Cpp => C_FAMILY,
        CSharp => CSHARP,
        Java => JAVA,
        Kotlin => KOTLIN,
        Php => PHP,
        Dart => DART,
        Lua => LUA,
        Ruby => RUBY,
        Scala => SCALA,
        Swift => SWIFT,
        Html => HTML,
        Css => CSS,
        Json => JSON,
        Sql => SQL,
        Toml => TOML,
        Shell => SHELL,
        Yaml | Markdown | PowerShell | Http | PlainText => &[],
        Plugin(ix) => PLUGIN_SERVERS.read().unwrap_or_else(|e| e.into_inner()).get(&ix).map(|(s, _)| *s).unwrap_or(&[]),
    }
}

/// Language servers declared by extensions, with the LSP languageId (lower-case name).
static PLUGIN_SERVERS: std::sync::RwLock<std::collections::BTreeMap<u16, (&'static [ServerSpec], &'static str)>> = std::sync::RwLock::new(std::collections::BTreeMap::new());

/// `graphyne.languages.register{ lsp = { command, args } }`.
pub fn register_plugin_server(lang: LanguageId, command: &str, args: &[String]) {
    let LanguageId::Plugin(ix) = lang else { return };
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let args: Vec<&'static str> = args.iter().map(|a| leak(a.clone())).collect();
    let spec = ServerSpec {
        name: leak(format!("{}-{command}", lang.name())),
        program: leak(command.to_string()),
        args: Box::leak(args.into_boxed_slice()),
        install_hint: "see the extension's description",
    };
    let id = leak(lang.name().to_ascii_lowercase());
    PLUGIN_SERVERS.write().unwrap_or_else(|e| e.into_inner()).insert(ix, (Box::leak(vec![spec].into_boxed_slice()), id));
}

/// LSP `languageId` for `textDocument/didOpen`.
pub fn language_id(lang: LanguageId) -> &'static str {
    use LanguageId::*;
    match lang {
        Rust => "rust",
        C => "c",
        Cpp => "cpp",
        Python => "python",
        Go => "go",
        TypeScript => "typescript",
        Tsx => "typescriptreact",
        JavaScript => "javascript",
        CSharp => "csharp",
        Java => "java",
        Kotlin => "kotlin",
        Php => "php",
        Dart => "dart",
        Lua => "lua",
        Ruby => "ruby",
        Scala => "scala",
        Swift => "swift",
        Html => "html",
        Css => "css",
        Sql => "sql",
        Json => "json",
        Toml => "toml",
        Yaml => "yaml",
        Markdown => "markdown",
        Shell => "shellscript",
        PowerShell => "powershell",
        Http => "http",
        PlainText => "plaintext",
        Plugin(ix) => PLUGIN_SERVERS.read().unwrap_or_else(|e| e.into_inner()).get(&ix).map(|(_, id)| *id).unwrap_or("plaintext"),
    }
}

/// Locate an executable on PATH (plus `~/.cargo/bin`), honouring Windows extensions.
pub fn which(program: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        dirs.push(home.join(".cargo").join("bin"));
    }
    for dir in dirs {
        for ext in exts {
            let candidate = dir.join(format!("{program}{ext}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// How to start a server: the program, its arguments and extra environment.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    /// `initializationOptions` for `initialize`.
    pub init_options: Option<serde_json::Value>,
}

/// First installed server for a language: one on PATH (the user's own) wins over the copy
/// Graphyne installed (`managed`). Blocking (filesystem probing, sometimes a version check).
pub fn find(lang: LanguageId, root: &Path) -> Result<(&'static ServerSpec, Launch), Option<&'static ServerSpec>> {
    let specs = specs_for(lang);
    if std::ptr::eq(specs, TS) {
        return find_typescript(root).ok_or(specs.first());
    }
    for spec in specs {
        if let Some(path) = which(spec.program) {
            return Ok((spec, plain(spec, path)));
        }
    }
    for spec in specs {
        if let Some(launch) = crate::managed::launch(spec.name, root) {
            return Ok((spec, launch));
        }
    }
    Err(specs.first())
}

/// Servers told that Graphyne asks for problems (`textDocument.diagnostic`): Roslyn reports
/// them no other way. Telling every server could change how the others report (some then wait
/// to be asked about open files only); a server that declares `diagnosticProvider` on its own
/// (TypeScript 7) is asked anyway.
pub fn asks_for_diagnostics(server: &str) -> bool {
    server == "roslyn-ls"
}

/// SchemaStore schemas of common TOML files, for taplo: keys are regular expressions over the
/// document's URI, as in Even Better TOML's `schema.associations`.
const TOML_SCHEMAS: &[(&str, &str)] = &[
    (r"(^|/)Cargo\.toml$", "https://json.schemastore.org/cargo.json"),
    (r"(^|/)pyproject\.toml$", "https://json.schemastore.org/pyproject.json"),
    (r"(^|/)\.?rustfmt\.toml$", "https://json.schemastore.org/rustfmt.json"),
    (r"(^|/)\.?ruff\.toml$", "https://json.schemastore.org/ruff.json"),
];

/// taplo's settings (section `evenBetterToml`): the schemas above instead of SchemaStore's
/// catalog, which taplo 0.10.0 can't read.
pub fn taplo_settings() -> serde_json::Value {
    let associations: serde_json::Map<String, serde_json::Value> = TOML_SCHEMAS.iter().map(|(file, url)| (file.to_string(), (*url).into())).collect();
    serde_json::json!({ "schema": { "enabled": true, "catalogs": [], "associations": associations } })
}

fn plain(spec: &ServerSpec, program: PathBuf) -> Launch {
    Launch { program, args: spec.args.iter().map(|a| a.to_string()).collect(), env: Vec::new(), init_options: None }
}

/// The project's own TypeScript when it is 7 or newer; else, for a project without TypeScript,
/// a global TypeScript 7; else vtsls or typescript-language-server (they use the project's
/// TypeScript 6 or older, which TypeScript 7 can't stand in for: it has no `tsserver`); a global
/// TypeScript 7 as the last resort.
fn find_typescript(root: &Path) -> Option<(&'static ServerSpec, Launch)> {
    let [native, vtsls, tsls] = TS else { return None };
    let project = root.join("node_modules").join("typescript");
    let project_major = typescript_major(&project);
    if project_major.is_some_and(|m| m >= 7)
        && let Some(exe) = typescript_exe(&project)
    {
        return Some((native, plain(native, exe)));
    }
    let global = which("tsc").and_then(|tsc| typescript_package(&tsc)).filter(|dir| typescript_major(dir).is_some_and(|m| m >= 7)).and_then(|dir| typescript_exe(&dir));
    if project_major.is_none()
        && let Some(exe) = &global
    {
        return Some((native, plain(native, exe.clone())));
    }
    for spec in [vtsls, tsls] {
        if let Some(path) = which(spec.program) {
            return Some((spec, plain(spec, path)));
        }
    }
    global.map(|exe| (native, plain(native, exe)))
}

/// Major version of the `typescript` package in `dir`.
fn typescript_major(dir: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let json: serde_json::Value = serde_json::from_str(&text).ok()?;
    if json["name"] != "typescript" {
        return None;
    }
    json["version"].as_str()?.split('.').next()?.parse().ok()
}

/// The `typescript` package a `tsc` on PATH belongs to: npm's Windows shim sits next to
/// `node_modules`, elsewhere `tsc` is a link to the package's `bin/tsc`.
fn typescript_package(tsc: &Path) -> Option<PathBuf> {
    let beside = tsc.parent()?.join("node_modules").join("typescript");
    if typescript_major(&beside).is_some() {
        return Some(beside);
    }
    let real = std::fs::canonicalize(tsc).ok()?;
    let dir = real.parent()?.parent()?.to_path_buf();
    typescript_major(&dir).is_some().then_some(dir)
}

/// TypeScript 7's own executable (`@typescript/typescript-<os>-<arch>`), which `bin/tsc`
/// starts through Node; started directly, no Node process sits in between.
fn typescript_exe(package: &Path) -> Option<PathBuf> {
    let os = match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        other => other,
    };
    let arch = match graphyne_core::toolchain::machine_arch() {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    let platform = format!("typescript-{os}-{arch}");
    let exe = if cfg!(windows) { "tsc.exe" } else { "tsc" };
    // Nested under the package, or hoisted next to it (`node_modules/@typescript/...`).
    [package.join("node_modules").join("@typescript"), package.parent()?.join("@typescript")]
        .into_iter()
        .map(|scope| scope.join(&platform).join("lib").join(exe))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taplo_gets_schemas_for_common_files() {
        let settings = taplo_settings();
        let associations = settings["schema"]["associations"].as_object().unwrap();
        let schema_of = |uri: &str| associations.iter().find(|(re, _)| regex::Regex::new(re).unwrap().is_match(uri)).map(|(_, url)| url.as_str().unwrap().to_string());
        assert_eq!(schema_of("file:///d%3A/work/app/Cargo.toml").as_deref(), Some("https://json.schemastore.org/cargo.json"));
        assert_eq!(schema_of("file:///home/me/app/.rustfmt.toml").as_deref(), Some("https://json.schemastore.org/rustfmt.json"));
        assert_eq!(schema_of("file:///home/me/app/NotCargo.toml"), None);
        assert_eq!(settings["schema"]["catalogs"], serde_json::json!([]));
    }

    fn package(dir: &Path, version: &str, nested: bool) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("package.json"), format!(r#"{{ "name": "typescript", "version": "{version}" }}"#)).unwrap();
        let os = match std::env::consts::OS {
            "windows" => "win32",
            "macos" => "darwin",
            o => o,
        };
        let arch = if std::env::consts::ARCH == "aarch64" { "arm64" } else { "x64" };
        let scope = if nested { dir.join("node_modules").join("@typescript") } else { dir.parent().unwrap().join("@typescript") };
        let lib = scope.join(format!("typescript-{os}-{arch}")).join("lib");
        std::fs::create_dir_all(&lib).unwrap();
        std::fs::write(lib.join(if cfg!(windows) { "tsc.exe" } else { "tsc" }), "").unwrap();
    }

    #[test]
    fn typescript_7_runs_its_own_server() {
        let root = std::env::temp_dir().join(format!("graphyne-ts7-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let ts = root.join("node_modules").join("typescript");
        // Hoisted platform package (npm's usual layout in a project).
        package(&ts, "7.0.2", false);
        assert_eq!(typescript_major(&ts), Some(7));
        let (spec, launch) = find_typescript(&root).expect("the project's TypeScript 7");
        assert_eq!(spec.name, "typescript");
        assert!(launch.program.starts_with(root.join("node_modules").join("@typescript")), "{:?}", launch.program);
        assert_eq!(launch.args, ["--lsp", "--stdio"]);
        // TypeScript 6 has no such executable: never started as the native server.
        let old = root.join("old").join("node_modules").join("typescript");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("package.json"), r#"{ "name": "typescript", "version": "6.0.3" }"#).unwrap();
        assert_eq!(typescript_major(&old), Some(6));
        assert_eq!(typescript_exe(&old), None);
        // A global install made by npm on Windows: the shim beside `node_modules`.
        let prefix = root.join("prefix");
        package(&prefix.join("node_modules").join("typescript"), "7.1.0", true);
        std::fs::write(prefix.join("tsc.cmd"), "").unwrap();
        let found = typescript_package(&prefix.join("tsc.cmd")).unwrap();
        assert!(typescript_exe(&found).unwrap().starts_with(found.join("node_modules")));
        let _ = std::fs::remove_dir_all(&root);
    }
}
