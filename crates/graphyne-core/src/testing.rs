//! Tests: finding them in a file (pytest, cargo test, Jest / Vitest, go test), the command
//! that runs some of them, and reading what the runner reports back.

use crate::run::find_up;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Framework {
    Pytest,
    Cargo,
    Jest,
    Vitest,
    Go,
}

impl Framework {
    pub fn name(self) -> &'static str {
        match self {
            Framework::Pytest => "pytest",
            Framework::Cargo => "cargo test",
            Framework::Jest => "Jest",
            Framework::Vitest => "Vitest",
            Framework::Go => "go test",
        }
    }
}

/// A test, or a group of them (a class, a module, a `describe`), in a file.
#[derive(Clone, Debug, PartialEq)]
pub struct TestItem {
    pub name: String,
    /// What the runner calls it: pytest's node id ("tests/test_a.py::TestX::test_y"), the
    /// test's path in its crate ("parser::tests::reads"), Jest's full name ("math adds"), the
    /// Go function.
    pub key: String,
    /// 0-based.
    pub line: usize,
    pub group: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Passed,
    Failed,
    Skipped,
}

/// One test's result.
#[derive(Clone, Debug, PartialEq)]
pub struct TestResult {
    /// The same key as the test's [`TestItem`] (parameters stripped: "test_x[1]" → "test_x").
    pub key: String,
    /// Shown in the results ("test_x[1]").
    pub name: String,
    /// Where it belongs in the results tree: the file or the module.
    pub group: String,
    pub outcome: Outcome,
    pub ms: Option<u64>,
    /// Why it failed (assertion, traceback) or its output.
    pub message: String,
    /// Where it failed (or is), path in the project and 0-based line, when the runner says.
    pub file: Option<String>,
    pub line: Option<usize>,
    /// cargo: the test target ("" for a crate's unit tests, "api" for tests/api.rs).
    pub target: String,
}

/// A name for a test that the editor and the results agree on across runs: its key, made
/// unique in the project (by the file for Jest, the crate and test target for cargo, the
/// package for Go). `scope` comes from [`scope_of_file`] or [`scope_of_result`].
pub fn status_key(scope: &str, key: &str) -> String {
    format!("{scope}\u{1f}{key}")
}

/// The scope of the tests in `file` (see [`status_key`]).
pub fn scope_of_file(fw: Framework, file: &Path, root: &Path) -> String {
    match fw {
        Framework::Pytest => String::new(),
        Framework::Jest | Framework::Vitest => rel(file, root),
        Framework::Go => file.parent().map(|d| rel(d, root)).unwrap_or_default(),
        Framework::Cargo => {
            let Some(crate_dir) = find_up(file, root, "Cargo.toml") else { return String::new() };
            format!("{}#{}", rel(&crate_dir, root), cargo_target(file, root))
        }
    }
}

/// The cargo test target a file's tests are in: "api" for tests/api.rs, "" for the crate's
/// own unit tests.
pub fn cargo_target(file: &Path, root: &Path) -> String {
    let Some(crate_dir) = find_up(file, root, "Cargo.toml") else { return String::new() };
    match file.strip_prefix(crate_dir.join("tests")) {
        Ok(r) if r.components().count() == 1 => file.file_stem().unwrap_or_default().to_string_lossy().to_string(),
        _ => String::new(),
    }
}

/// The scope of a result of `cmd` (see [`status_key`]).
pub fn scope_of_result(cmd: &TestCommand, r: &TestResult) -> String {
    match cmd.framework {
        Framework::Pytest => String::new(),
        Framework::Jest | Framework::Vitest => r.file.clone().unwrap_or_default(),
        Framework::Go => rel(&cmd.cwd, &cmd.root),
        Framework::Cargo => format!("{}#{}", rel(&cmd.cwd, &cmd.root), r.target),
    }
}

/// Whether the test `key` is in the group `group` (a class, a module, a `describe`).
pub fn in_group(fw: Framework, group: &str, key: &str) -> bool {
    let sep = match fw {
        Framework::Jest | Framework::Vitest => " ",
        Framework::Go => "/",
        _ => "::",
    };
    key.len() > group.len() && key.starts_with(group) && key[group.len()..].starts_with(sep)
}

/// Which runner a file's tests are for, if it has any.
pub fn framework_for(path: &Path, root: &Path) -> Option<Framework> {
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "py" if name.starts_with("test_") || name.ends_with("_test.py") || name == "conftest.py" => Some(Framework::Pytest),
        "py" => None,
        "rs" => find_up(path, root, "Cargo.toml").map(|_| Framework::Cargo),
        "go" if name.ends_with("_test.go") => Some(Framework::Go),
        "js" | "jsx" | "ts" | "tsx" | "mjs" | "cjs" | "mts" | "cts" => {
            let is_test = name.contains(".test.") || name.contains(".spec.") || path.components().any(|c| c.as_os_str() == "__tests__");
            if !is_test {
                return None;
            }
            let pkg = find_up(path, root, "package.json")?;
            let text = std::fs::read_to_string(pkg.join("package.json")).unwrap_or_default();
            Some(if text.contains("\"vitest\"") { Framework::Vitest } else { Framework::Jest })
        }
        _ => None,
    }
}

/// The tests in `text` (the file at `path`).
pub fn discover(fw: Framework, path: &Path, root: &Path, text: &str) -> Vec<TestItem> {
    match fw {
        Framework::Pytest => discover_pytest(&rel(path, root), text),
        Framework::Cargo => discover_cargo(&rust_module_path(path, root), text),
        Framework::Jest | Framework::Vitest => discover_js(text),
        Framework::Go => discover_go(text),
    }
}

fn rel(path: &Path, root: &Path) -> String {
    path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

fn indent(line: &str) -> usize {
    line.chars().take_while(|c| *c == ' ' || *c == '\t').map(|c| if c == '\t' { 4 } else { 1 }).sum()
}

fn ident(s: &str) -> &str {
    let end = s.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(s.len());
    &s[..end]
}

fn discover_pytest(rel: &str, text: &str) -> Vec<TestItem> {
    let mut out = Vec::new();
    // (class indent, class name) of the class the lines are in.
    let mut class: Option<(usize, String)> = None;
    for (n, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let ind = indent(line);
        if class.as_ref().is_some_and(|(ci, _)| ind <= *ci) {
            class = None;
        }
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("class ") {
            let name = ident(rest);
            if name.starts_with("Test") && ind == 0 {
                out.push(TestItem { name: name.to_string(), key: format!("{rel}::{name}"), line: n, group: true });
                class = Some((ind, name.to_string()));
            }
            continue;
        }
        let def = t.strip_prefix("async def ").or_else(|| t.strip_prefix("def "));
        if let Some(rest) = def {
            let name = ident(rest);
            if !name.starts_with("test") {
                continue;
            }
            match &class {
                Some((_, c)) => out.push(TestItem { name: name.to_string(), key: format!("{rel}::{c}::{name}"), line: n, group: false }),
                None if ind == 0 => out.push(TestItem { name: name.to_string(), key: format!("{rel}::{name}"), line: n, group: false }),
                None => {}
            }
        }
    }
    out
}

/// "parser::lexer" for src/parser/lexer.rs, "" for a crate root (lib.rs, main.rs, a file in
/// tests/ or examples/).
pub fn rust_module_path(path: &Path, root: &Path) -> String {
    let Some(crate_dir) = find_up(path, root, "Cargo.toml") else { return String::new() };
    let Ok(rel) = path.strip_prefix(crate_dir.join("src")) else { return String::new() };
    let mut parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().to_string()).collect();
    let Some(last) = parts.pop() else { return String::new() };
    let stem = last.trim_end_matches(".rs");
    if parts.is_empty() && (stem == "lib" || stem == "main") {
        return String::new();
    }
    if stem != "mod" {
        parts.push(stem.to_string());
    }
    parts.join("::")
}

fn discover_cargo(module: &str, text: &str) -> Vec<TestItem> {
    let mut out = Vec::new();
    // Open `mod name {` blocks: (name, brace depth inside it).
    let mut mods: Vec<(String, i32)> = Vec::new();
    let mut depth = 0i32;
    let mut pending_test = false;
    let path = |mods: &[(String, i32)], name: &str| {
        let mut parts: Vec<&str> = Vec::new();
        if !module.is_empty() {
            parts.push(module);
        }
        parts.extend(mods.iter().map(|(m, _)| m.as_str()));
        parts.push(name);
        parts.join("::")
    };
    for (n, line) in text.lines().enumerate() {
        let t = line.trim();
        if t.starts_with("//") {
            continue;
        }
        if t.starts_with("#[") {
            let attr = t.trim_start_matches("#[");
            if attr.starts_with("test]") || attr.starts_with("tokio::test") || attr.starts_with("rstest") || attr.contains("::test]") || attr.starts_with("test(") {
                pending_test = true;
            }
        } else if pending_test {
            let sig = t.trim_start_matches("pub ").trim_start_matches("async ");
            if let Some(rest) = sig.strip_prefix("fn ") {
                let name = ident(rest);
                out.push(TestItem { name: name.to_string(), key: path(&mods, name), line: n, group: false });
                pending_test = false;
            }
        }
        let opens = t.matches('{').count() as i32;
        let closes = t.matches('}').count() as i32;
        let mod_decl = t.trim_start_matches("pub ").trim_start_matches("pub(crate) ");
        if let Some(rest) = mod_decl.strip_prefix("mod ") {
            if t.contains('{') {
                let name = ident(rest).to_string();
                mods.push((name.clone(), depth + 1));
                // The module is a group once a test is found in it (see below).
                out.push(TestItem { name: name.clone(), key: path(&mods[..mods.len() - 1], &name), line: n, group: true });
            }
        }
        depth += opens - closes;
        while mods.last().is_some_and(|(_, d)| depth < *d) {
            mods.pop();
        }
    }
    // Keep only the modules with tests in them.
    let tests: Vec<String> = out.iter().filter(|i| !i.group).map(|i| i.key.clone()).collect();
    out.retain(|i| !i.group || tests.iter().any(|t| t.starts_with(&format!("{}::", i.key))));
    out
}

fn discover_js(text: &str) -> Vec<TestItem> {
    let mut out = Vec::new();
    // Open `describe` blocks: (name, brace depth inside it).
    let mut groups: Vec<(String, i32)> = Vec::new();
    let mut depth = 0i32;
    for (n, line) in text.lines().enumerate() {
        let t = line.trim_start();
        for (word, group) in [("describe", true), ("test", false), ("it", false)] {
            let Some(rest) = t.strip_prefix(word) else { continue };
            // describe( / describe.only( / test.skip( / it.each(...)(
            let rest = rest.strip_prefix(".only").or_else(|| rest.strip_prefix(".skip")).or_else(|| rest.strip_prefix(".concurrent")).unwrap_or(rest);
            let Some(rest) = rest.strip_prefix('(') else { continue };
            let rest = rest.trim_start();
            let Some(q) = rest.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')) else { continue };
            let Some(end) = rest[1..].find(q) else { continue };
            let title = rest[1..1 + end].to_string();
            let mut full: Vec<&str> = groups.iter().map(|(g, _)| g.as_str()).collect();
            full.push(&title);
            let key = full.join(" ");
            out.push(TestItem { name: title.clone(), key, line: n, group });
            if group {
                groups.push((title, depth + 1));
            }
            break;
        }
        depth += t.matches('{').count() as i32 - t.matches('}').count() as i32;
        while groups.last().is_some_and(|(_, d)| depth < *d) {
            groups.pop();
        }
    }
    out
}

fn discover_go(text: &str) -> Vec<TestItem> {
    text.lines()
        .enumerate()
        .filter_map(|(n, line)| {
            let rest = line.strip_prefix("func Test")?;
            let name = format!("Test{}", ident(rest));
            line.contains("*testing.T").then(|| TestItem { name: name.clone(), key: name, line: n, group: false })
        })
        .collect()
}

/// The innermost test or group whose block holds line `row` of `text`. A block is found by
/// indentation: it runs until a line indented no more than its first one (a `}` or `)` there
/// is its last line).
pub fn item_at<'a>(items: &'a [TestItem], text: &str, row: usize) -> Option<&'a TestItem> {
    let lines: Vec<&str> = text.lines().collect();
    let end_of = |start: usize| -> usize {
        let first = lines.get(start).map(|l| indent(l)).unwrap_or(0);
        for (n, l) in lines.iter().enumerate().skip(start + 1) {
            if l.trim().is_empty() || indent(l) > first {
                continue;
            }
            let t = l.trim_start();
            return if indent(l) == first && (t.starts_with('}') || t.starts_with(')')) { n } else { n - 1 };
        }
        lines.len().saturating_sub(1)
    };
    items.iter().filter(|i| i.line <= row && row <= end_of(i.line)).max_by_key(|i| i.line)
}

/// How to run tests and read their results.
#[derive(Clone, Debug, PartialEq)]
pub struct TestCommand {
    pub framework: Framework,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub cwd: PathBuf,
    pub env: Vec<(String, String)>,
    /// The report the runner writes (JUnit XML, Jest JSON), when not its output.
    pub report: Option<PathBuf>,
    /// The project root the results' paths are relative to.
    pub root: PathBuf,
    /// The file whose tests these are.
    pub file: PathBuf,
}

impl TestCommand {
    /// cargo: what picks the test binary (`--test api`, `--lib`), before `--`.
    pub fn cargo_build_args(&self) -> Vec<String> {
        self.args.iter().skip(1).take_while(|a| *a != "--").cloned().collect()
    }

    /// cargo: what the test binary gets (the tests' names, `--exact`), after `--`.
    pub fn filter_args(&self) -> Vec<String> {
        self.args.iter().skip_while(|a| *a != "--").skip(1).cloned().collect()
    }

    /// go: the `-run` pattern, if the run picks tests.
    pub fn go_run_pattern(&self) -> Option<String> {
        self.args.iter().skip_while(|a| *a != "-run").nth(1).cloned()
    }
}

/// The command for `items` of `file` (all of the file's tests when empty). `report` is a
/// fresh file name the runner may write its report to.
pub fn command(fw: Framework, file: &Path, root: &Path, items: &[TestItem], report: &Path) -> Result<TestCommand, String> {
    let rel = rel(file, root);
    let base = |program: PathBuf, args: Vec<String>, cwd: PathBuf, report: Option<PathBuf>| TestCommand {
        framework: fw,
        program,
        args,
        cwd,
        env: Vec::new(),
        report,
        root: root.to_path_buf(),
        file: file.to_path_buf(),
    };
    match fw {
        Framework::Pytest => {
            let python = crate::python_env::interpreter(root).unwrap_or_else(|| PathBuf::from(if cfg!(windows) { "python" } else { "python3" }));
            // `--rootdir`: node ids relative to the project (without a config file pytest would
            // take the tests' own folder, and the ids wouldn't match the editor's).
            let mut args = vec![
                "-m".into(),
                "pytest".into(),
                // It runs in the project folder.
                "--rootdir=.".into(),
                "-o".into(),
                "junit_family=xunit1".into(),
                format!("--junitxml={}", report.display()),
                "-q".into(),
                "-p".into(),
                "no:cacheprovider".into(),
            ];
            if items.is_empty() {
                args.push(rel);
            } else {
                args.extend(items.iter().map(|i| i.key.clone()));
            }
            Ok(base(python, args, root.to_path_buf(), Some(report.to_path_buf())))
        }
        Framework::Cargo => {
            let crate_dir = find_up(file, root, "Cargo.toml").ok_or("No Cargo.toml above this file")?;
            let mut args = vec!["test".to_string()];
            // A file in tests/ is a test target of its own.
            if let Ok(r) = file.strip_prefix(crate_dir.join("tests")) {
                if r.components().count() == 1 {
                    args.extend(["--test".into(), file.file_stem().unwrap_or_default().to_string_lossy().to_string()]);
                }
            }
            let module = rust_module_path(file, root);
            let in_tests = args.len() > 1;
            match items {
                [] if !module.is_empty() => args.extend(["--".into(), format!("{module}::")]),
                // The crate root: its unit tests (lib.rs) or the binary's (main.rs).
                [] if !in_tests && file.file_name().is_some_and(|n| n == "lib.rs") => args.push("--lib".into()),
                [] if !in_tests && file.file_name().is_some_and(|n| n == "main.rs") => args.push("--bins".into()),
                [] => {}
                many => {
                    args.push("--".into());
                    // A group is a prefix ("tests::"), a test its exact path.
                    args.extend(many.iter().map(|i| if i.group { format!("{}::", i.key) } else { i.key.clone() }));
                    if many.iter().all(|i| !i.group) {
                        args.push("--exact".into());
                    }
                }
            }
            Ok(base(PathBuf::from("cargo"), args, crate_dir, None))
        }
        Framework::Jest | Framework::Vitest => {
            let pkg = find_up(file, root, "package.json").ok_or("No package.json above this file")?;
            let script = if fw == Framework::Jest { pkg.join("node_modules").join("jest").join("bin").join("jest.js") } else { pkg.join("node_modules").join("vitest").join("vitest.mjs") };
            if !script.is_file() {
                return Err(format!("{} isn't installed in this project: npm install --save-dev {}", fw.name(), fw.name().to_lowercase()));
            }
            let file_arg = file.strip_prefix(&pkg).unwrap_or(file).to_string_lossy().replace('\\', "/");
            let mut args = vec![script.to_string_lossy().to_string()];
            if fw == Framework::Vitest {
                args.push("run".into());
            }
            args.push(file_arg);
            if fw == Framework::Jest {
                args.extend(["--json".into(), format!("--outputFile={}", report.display()), "--colors=false".into()]);
            } else {
                args.extend(["--reporter=json".into(), format!("--outputFile={}", report.display())]);
            }
            if !items.is_empty() {
                args.extend(["-t".into(), js_name_pattern(fw, items)]);
            }
            Ok(base(PathBuf::from("node"), args, pkg, Some(report.to_path_buf())))
        }
        Framework::Go => {
            let dir = file.parent().unwrap_or(root).to_path_buf();
            let mut args = vec!["test".to_string(), "-json".into()];
            if !items.is_empty() {
                let names: Vec<&str> = items.iter().map(|i| i.key.as_str()).collect();
                args.extend(["-run".into(), format!("^({})$", names.join("|"))]);
            }
            args.push(".".into());
            Ok(base(PathBuf::from("go"), args, dir, None))
        }
    }
}

/// Jest's / Vitest's `-t`: a test by its exact full name, a group as the start of the names of
/// its tests ("math" → "math adds", not "mathematics adds"). Vitest 5 matches the names joined
/// by " > " ("math > adds"), though its report joins them by a space as Jest and older Vitest
/// do: for Vitest a space may be either.
fn js_name_pattern(fw: Framework, items: &[TestItem]) -> String {
    let names: Vec<String> = items
        .iter()
        .map(|i| {
            let name = regex::escape(&i.key);
            let name = if fw == Framework::Vitest { name.replace(' ', "(?: | > )") } else { name };
            format!("{name}{}", if i.group { "( |$)" } else { "$" })
        })
        .collect();
    format!("^(?:{})", names.join("|"))
}

/// The results of a run: from its report file, or its output (`stdout` + `stderr`).
pub fn parse(cmd: &TestCommand, output: &str) -> Vec<TestResult> {
    match cmd.framework {
        Framework::Pytest => cmd.report.as_ref().and_then(|r| std::fs::read_to_string(r).ok()).map(|x| parse_junit(&x)).unwrap_or_default(),
        Framework::Cargo => parse_cargo(output),
        Framework::Jest | Framework::Vitest => cmd.report.as_ref().and_then(|r| std::fs::read_to_string(r).ok()).map(|j| parse_jest(&j, &cmd.root)).unwrap_or_default(),
        Framework::Go => parse_go(output),
    }
}

/// pytest's JUnit XML (`junit_family=xunit1`: each case has its file and line).
pub fn parse_junit(xml: &str) -> Vec<TestResult> {
    let Ok(doc) = roxmltree::Document::parse(xml) else { return Vec::new() };
    let mut out = Vec::new();
    for case in doc.descendants().filter(|n| n.has_tag_name("testcase")) {
        let name = case.attribute("name").unwrap_or("").to_string();
        let file = case.attribute("file").map(|f| f.replace('\\', "/"));
        let classname = case.attribute("classname").unwrap_or("");
        // "tests.test_a.TestUser" for tests/test_a.py: the class is what follows the module.
        let module = file.as_deref().map(|f| f.trim_end_matches(".py").replace('/', ".")).unwrap_or_default();
        let class = classname.strip_prefix(&module).map(|c| c.trim_start_matches('.')).unwrap_or("").to_string();
        let base = name.split('[').next().unwrap_or(&name).to_string();
        let key = match (&file, class.is_empty()) {
            (Some(f), true) => format!("{f}::{base}"),
            (Some(f), false) => format!("{f}::{class}::{base}"),
            (None, _) => format!("{classname}::{base}"),
        };
        let child = case.children().find(|c| c.is_element() && matches!(c.tag_name().name(), "failure" | "error" | "skipped"));
        let (outcome, message) = match child {
            Some(c) if c.has_tag_name("skipped") => (Outcome::Skipped, c.attribute("message").unwrap_or("").to_string()),
            Some(c) => (Outcome::Failed, c.text().map(str::to_string).filter(|t| !t.trim().is_empty()).unwrap_or_else(|| c.attribute("message").unwrap_or("").to_string())),
            None => (Outcome::Passed, String::new()),
        };
        let ms = case.attribute("time").and_then(|t| t.parse::<f64>().ok()).map(|s| (s * 1000.0).round() as u64);
        let mut line = case.attribute("line").and_then(|l| l.parse().ok());
        let group = match (&file, class.is_empty()) {
            (Some(f), false) => format!("{f} › {class}"),
            (Some(f), true) => f.clone(),
            (None, _) => classname.to_string(),
        };
        let mut file = file;
        // A failure: where it failed ("tests\test_a.py:12: AssertionError", the last such line
        // in the test's own file), not where the test (or its first decorator) starts.
        if outcome == Outcome::Failed {
            let at = |l: &str| -> Option<(String, usize)> {
                let (path, rest) = l.split_once(".py:")?;
                let n: usize = rest.split(':').next()?.parse().ok()?;
                rest.contains(": ").then(|| (format!("{}.py", path.trim()).replace('\\', "/"), n.saturating_sub(1)))
            };
            let spots: Vec<(String, usize)> = message.lines().filter_map(at).collect();
            let own = spots.iter().rev().find(|(f, _)| file.as_deref() == Some(f.as_str()));
            if let Some((f, n)) = own.or(spots.last()) {
                file = Some(f.clone());
                line = Some(*n);
            }
        }
        out.push(TestResult { key, name, group, outcome, ms, message, file, line, target: String::new() });
    }
    out
}

/// `cargo test`'s text: "test a::b ... ok" lines, then the failures' output.
pub fn parse_cargo(output: &str) -> Vec<TestResult> {
    let mut out: Vec<TestResult> = Vec::new();
    // Which test binary the lines are from: "Running unittests src\lib.rs (…)" → "",
    // "Running tests\api.rs (…)" → "api", "Doc-tests demo" → "doc".
    let mut target = String::new();
    for line in output.lines() {
        let t = line.trim_start();
        if let Some(rest) = t.strip_prefix("Running ") {
            let path = rest.split(" (").next().unwrap_or("").trim();
            // `tests\api.rs` on Windows, `tests/api.rs` elsewhere.
            target = if path.starts_with("unittests ") {
                String::new()
            } else {
                let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
                Path::new(name).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default()
            };
            continue;
        }
        if t.starts_with("Doc-tests ") {
            target = "doc".into();
            continue;
        }
        let Some(rest) = line.strip_prefix("test ") else { continue };
        let Some((key, verdict)) = rest.rsplit_once(" ... ") else { continue };
        let outcome = match verdict.trim() {
            "ok" => Outcome::Passed,
            "FAILED" => Outcome::Failed,
            v if v.starts_with("ignored") => Outcome::Skipped,
            _ => continue,
        };
        // Doc tests: "src/lib.rs - add (line 5)".
        let key = key.trim().to_string();
        let (group, name) = match key.rsplit_once("::") {
            Some((g, n)) => (g.to_string(), n.to_string()),
            None => (String::new(), key.clone()),
        };
        out.push(TestResult { key, name, group, outcome, ms: None, message: String::new(), file: None, line: None, target: target.clone() });
    }
    // "---- a::b stdout ----" … up to the next block or the summary.
    let mut current: Option<(String, String)> = None;
    let mut blocks: Vec<(String, String)> = Vec::new();
    for line in output.lines() {
        if let Some(name) = line.strip_prefix("---- ").and_then(|l| l.strip_suffix(" stdout ----")) {
            if let Some(b) = current.take() {
                blocks.push(b);
            }
            current = Some((name.to_string(), String::new()));
            continue;
        }
        if line.trim() == "failures:" || line.starts_with("test result:") {
            if let Some(b) = current.take() {
                blocks.push(b);
            }
            continue;
        }
        if let Some((_, text)) = current.as_mut() {
            text.push_str(line);
            text.push('\n');
        }
    }
    if let Some(b) = current.take() {
        blocks.push(b);
    }
    for (key, text) in blocks {
        if let Some(r) = out.iter_mut().find(|r| r.key == key) {
            r.message = text.trim_start_matches(['\r', '\n']).trim_end().to_string();
            // "panicked at src/parser.rs:42:9:"
            if let Some(at) = text.find("panicked at ") {
                let loc = text[at + 12..].split(|c: char| c.is_whitespace()).next().unwrap_or("").trim_end_matches(':');
                let mut parts = loc.rsplitn(3, ':');
                let (_col, line, file) = (parts.next(), parts.next(), parts.next());
                if let (Some(file), Some(line)) = (file, line.and_then(|l| l.parse::<usize>().ok())) {
                    r.file = Some(file.replace('\\', "/"));
                    r.line = Some(line.saturating_sub(1));
                }
            }
        }
    }
    out
}

/// `path` under `root` with `/` separators (Jest on Windows writes `\`, Vitest `/`), else all of it.
fn relative_to(path: &str, root: &Path) -> String {
    if let Ok(rel) = Path::new(path).strip_prefix(root) {
        return rel.to_string_lossy().replace('\\', "/");
    }
    let (path, root) = (path.replace('\\', "/"), root.to_string_lossy().replace('\\', "/"));
    match path.strip_prefix(root.trim_end_matches('/')).and_then(|rest| rest.strip_prefix('/')) {
        Some(rest) => rest.to_string(),
        None => path,
    }
}

/// Jest's `--json` report (Vitest writes the same shape).
pub fn parse_jest(json: &str, root: &Path) -> Vec<TestResult> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let mut out = Vec::new();
    for file in v["testResults"].as_array().into_iter().flatten() {
        let path = file["name"].as_str().unwrap_or("");
        let rel = relative_to(path, root);
        for a in file["assertionResults"].as_array().into_iter().flatten() {
            let ancestors: Vec<&str> = a["ancestorTitles"].as_array().into_iter().flatten().filter_map(|t| t.as_str()).collect();
            let title = a["title"].as_str().unwrap_or("").to_string();
            let key = a["fullName"].as_str().map(str::to_string).unwrap_or_else(|| [ancestors.clone(), vec![title.as_str()]].concat().join(" "));
            let outcome = match a["status"].as_str() {
                Some("passed") => Outcome::Passed,
                Some("failed") => Outcome::Failed,
                _ => Outcome::Skipped,
            };
            let message = a["failureMessages"].as_array().into_iter().flatten().filter_map(|m| m.as_str()).collect::<Vec<_>>().join("\n");
            let group = if ancestors.is_empty() { rel.clone() } else { format!("{rel} › {}", ancestors.join(" › ")) };
            // A failure: where it failed, else where the test is (Jest gives that only with
            // --testLocationInResults).
            let defined = a["location"]["line"].as_u64().map(|l| (l as usize).saturating_sub(1));
            let line = if outcome == Outcome::Failed { js_failure_line(&message, path).or(defined) } else { defined };
            out.push(TestResult {
                key,
                name: title,
                group,
                outcome,
                ms: a["duration"].as_f64().map(|d| d.round() as u64),
                message,
                file: Some(rel.clone()),
                line,
                target: String::new(),
            });
        }
        // A file that failed to run at all (a syntax error) has its message here.
        if file["assertionResults"].as_array().is_none_or(|a| a.is_empty()) && file["status"].as_str() == Some("failed") {
            out.push(TestResult {
                key: rel.clone(),
                name: rel.clone(),
                group: rel.clone(),
                outcome: Outcome::Failed,
                ms: None,
                message: file["message"].as_str().unwrap_or("").to_string(),
                file: Some(rel.clone()),
                line: None,
                target: String::new(),
            });
        }
    }
    out
}

/// The results of a run of `items` (some of a file's tests) without the tests it left out: Jest
/// and Vitest report those (`-t` didn't match them) as skipped, which would hide their last
/// outcomes. A test skipped in the code among the picked ones stays.
pub fn without_left_out(fw: Framework, items: &[TestItem], results: Vec<TestResult>) -> Vec<TestResult> {
    if !matches!(fw, Framework::Jest | Framework::Vitest) || items.is_empty() {
        return results;
    }
    let picked = |key: &str| items.iter().any(|i| i.key == key || (i.group && in_group(fw, &i.key, key)));
    results.into_iter().filter(|r| r.outcome != Outcome::Skipped || picked(&r.key)).collect()
}

/// The line (from 0) of the first stack frame in the test file `file` (its full path) of a Jest
/// or Vitest failure: "at Object.toBe (C:\p\math.test.js:10:25)", "at C:/p/strings.test.ts:11:26".
fn js_failure_line(message: &str, file: &str) -> Option<usize> {
    let file = file.replace('\\', "/").to_ascii_lowercase();
    if file.is_empty() {
        return None;
    }
    let needle = format!("{file}:");
    message.lines().filter(|l| l.trim_start().starts_with("at ")).find_map(|l| {
        let l = l.replace('\\', "/").to_ascii_lowercase();
        let rest = &l[l.find(&needle)? + needle.len()..];
        let n: usize = rest.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()?;
        Some(n.saturating_sub(1))
    })
}

/// The results of a run under the debugger: from the report file (pytest, Jest, Vitest), else
/// from the program's output in the debug console (the test binary's text for cargo, `go
/// test -v`'s for Go).
pub fn parse_debug(cmd: &TestCommand, output: &str) -> Vec<TestResult> {
    match cmd.framework {
        Framework::Cargo => {
            // The binary runs alone: no "Running tests\api.rs" line names its target. Its output
            // is in the report file when the debugger could put it there.
            let target = cargo_target(&cmd.file, &cmd.root);
            let read = |p: PathBuf| std::fs::read_to_string(p).ok().filter(|t| !t.trim().is_empty());
            let text = cmd.report.clone().and_then(read).unwrap_or_else(|| output.to_string());
            let mut results = parse_cargo(&text);
            if results.is_empty() {
                // Only libtest's `--logfile`: outcomes without messages.
                results = cmd.report.as_ref().and_then(|r| read(r.with_extension("log"))).map(|l| parse_cargo_logfile(&l)).unwrap_or_default();
            }
            results.into_iter().map(|r| TestResult { target: target.clone(), ..r }).collect()
        }
        Framework::Go => parse_go_verbose(output),
        _ => parse(cmd, output),
    }
}

/// libtest's `--logfile`: "ok a::b", "failed a::c", "ignored a::d".
pub fn parse_cargo_logfile(text: &str) -> Vec<TestResult> {
    text.lines()
        .filter_map(|line| {
            let (verdict, key) = line.trim().split_once(' ')?;
            let outcome = match verdict {
                "ok" => Outcome::Passed,
                "failed" => Outcome::Failed,
                "ignored" => Outcome::Skipped,
                _ => return None,
            };
            let key = key.trim().to_string();
            let (group, name) = key.rsplit_once("::").map(|(g, n)| (g.to_string(), n.to_string())).unwrap_or_else(|| (String::new(), key.clone()));
            Some(TestResult { key, name, group, outcome, ms: None, message: String::new(), file: None, line: None, target: String::new() })
        })
        .collect()
}

/// Where a Go test's output points: its last "    math_test.go:12: got 3, want 4" line. `t.Log`
/// and `t.Error` write alike; the failure is mostly the last (`t.Fatal` always is), the logs
/// before it.
fn go_location(output: &str) -> Option<(String, usize)> {
    output
        .lines()
        .filter_map(|l| {
            let (file, rest) = l.trim().split_once(".go:")?;
            let line: usize = rest.split(':').next()?.parse().ok()?;
            Some((format!("{file}.go"), line.saturating_sub(1)))
        })
        .last()
}

/// `go test -v`'s text: "=== RUN   TestX", the test's log lines, "--- FAIL: TestX (0.01s)".
pub fn parse_go_verbose(output: &str) -> Vec<TestResult> {
    let mut out: Vec<TestResult> = Vec::new();
    let mut logs: std::collections::HashMap<String, String> = Default::default();
    let mut current: Option<String> = None;
    for line in output.lines() {
        let t = line.trim_start();
        if let Some(name) = t.strip_prefix("=== RUN").or_else(|| t.strip_prefix("=== CONT")).or_else(|| t.strip_prefix("=== PAUSE")) {
            current = Some(name.trim().to_string());
            continue;
        }
        let verdict = [("--- PASS: ", Outcome::Passed), ("--- FAIL: ", Outcome::Failed), ("--- SKIP: ", Outcome::Skipped)].into_iter().find_map(|(p, o)| t.strip_prefix(p).map(|rest| (rest, o)));
        if let Some((rest, outcome)) = verdict {
            let (name, time) = rest.split_once(" (").unwrap_or((rest, ""));
            let name = name.trim().to_string();
            let ms = time.trim_end_matches(')').trim_end_matches('s').parse::<f64>().ok().map(|s| (s * 1000.0).round() as u64);
            let message = logs.remove(&name).unwrap_or_default().trim_end().to_string();
            let loc = go_location(&message);
            let group = name.split_once('/').map(|(p, _)| p.to_string()).unwrap_or_default();
            out.push(TestResult {
                key: name.clone(),
                name,
                group,
                outcome,
                ms,
                message,
                file: loc.as_ref().map(|(f, _)| f.clone()),
                line: loc.map(|(_, l)| l),
                target: String::new(),
            });
            continue;
        }
        if matches!(t, "PASS" | "FAIL") || t.starts_with("ok ") || t.starts_with("FAIL\t") || t.starts_with("exit status") {
            current = None;
            continue;
        }
        if let Some(name) = &current {
            let log = logs.entry(name.clone()).or_default();
            log.push_str(line);
            log.push('\n');
        }
    }
    out
}

/// `go test -json`: one event per line.
pub fn parse_go(output: &str) -> Vec<TestResult> {
    let mut out: Vec<TestResult> = Vec::new();
    let mut logs: std::collections::HashMap<String, String> = Default::default();
    for line in output.lines() {
        let Ok(e) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let Some(test) = e["Test"].as_str() else { continue };
        let pkg = e["Package"].as_str().unwrap_or("").to_string();
        match e["Action"].as_str() {
            Some("output") => logs.entry(test.to_string()).or_default().push_str(e["Output"].as_str().unwrap_or("")),
            Some(action @ ("pass" | "fail" | "skip")) => {
                let outcome = match action {
                    "pass" => Outcome::Passed,
                    "fail" => Outcome::Failed,
                    _ => Outcome::Skipped,
                };
                let message = logs.get(test).cloned().unwrap_or_default();
                let loc = go_location(&message);
                let (group, name) = match test.split_once('/') {
                    Some((parent, _)) => (format!("{pkg} › {parent}"), test.to_string()),
                    None => (pkg.clone(), test.to_string()),
                };
                out.push(TestResult {
                    key: test.to_string(),
                    name,
                    group,
                    outcome,
                    ms: e["Elapsed"].as_f64().map(|s| (s * 1000.0).round() as u64),
                    message: message.trim_end().to_string(),
                    file: loc.as_ref().map(|(f, _)| f.clone()),
                    line: loc.map(|(_, l)| l),
                    target: String::new(),
                });
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_pytest_tests() {
        let text = "import pytest\n\ndef helper():\n    pass\n\ndef test_add():\n    assert 1 + 1 == 2\n\nclass TestUser:\n    def test_name(self):\n        pass\n\n    def make(self):\n        pass\n\nasync def test_async():\n    pass\n";
        let items = discover_pytest("tests/test_a.py", text);
        let keys: Vec<(&str, usize, bool)> = items.iter().map(|i| (i.key.as_str(), i.line, i.group)).collect();
        assert_eq!(
            keys,
            [("tests/test_a.py::test_add", 5, false), ("tests/test_a.py::TestUser", 8, true), ("tests/test_a.py::TestUser::test_name", 9, false), ("tests/test_a.py::test_async", 15, false)]
        );
    }

    #[test]
    fn finds_rust_tests_with_their_paths() {
        let text = "pub fn add(a: i32, b: i32) -> i32 { a + b }\n\n#[cfg(test)]\nmod tests {\n    use super::*;\n\n    #[test]\n    fn adds() {\n        assert_eq!(add(1, 2), 3);\n    }\n\n    mod deep {\n        #[tokio::test]\n        async fn waits() {}\n    }\n}\n\nmod no_tests {\n    fn x() {}\n}\n";
        let items = discover_cargo("math", text);
        let keys: Vec<(&str, usize, bool)> = items.iter().map(|i| (i.key.as_str(), i.line, i.group)).collect();
        assert_eq!(keys, [("math::tests", 3, true), ("math::tests::adds", 7, false), ("math::tests::deep", 11, true), ("math::tests::deep::waits", 13, false)]);
    }

    #[test]
    fn rust_module_paths() {
        let root = std::env::temp_dir().join(format!("graphyne-modpath-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src").join("parser")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(rust_module_path(&root.join("src").join("lib.rs"), &root), "");
        assert_eq!(rust_module_path(&root.join("src").join("parser").join("mod.rs"), &root), "parser");
        assert_eq!(rust_module_path(&root.join("src").join("parser").join("lexer.rs"), &root), "parser::lexer");
        assert_eq!(rust_module_path(&root.join("tests").join("api.rs"), &root), "");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_js_and_go_tests() {
        let js = "import { add } from './math';\n\ndescribe('math', () => {\n  test('adds', () => {\n    expect(add(1, 2)).toBe(3);\n  });\n  it.skip(\"subtracts\", () => {});\n});\n\ntest(`top level`, () => {});\n";
        let keys: Vec<(String, usize, bool)> = discover_js(js).into_iter().map(|i| (i.key, i.line, i.group)).collect();
        assert_eq!(keys, [("math".into(), 2, true), ("math adds".into(), 3, false), ("math subtracts".into(), 6, false), ("top level".into(), 9, false)]);
        let go = "package math\n\nimport \"testing\"\n\nfunc TestAdd(t *testing.T) {\n}\n\nfunc helper() {}\n";
        assert_eq!(discover_go(go).iter().map(|i| (i.key.as_str(), i.line)).collect::<Vec<_>>(), [("TestAdd", 4)]);
    }

    #[test]
    fn finds_the_test_at_a_line() {
        let py = "class TestUser:\n    def test_name(self):\n        x = 1\n\n        assert x\n\n    def test_age(self):\n        pass\n\ndef helper():\n    pass\n";
        let items = discover_pytest("t.py", py);
        let at = |row| item_at(&items, py, row).map(|i| i.key.as_str());
        assert_eq!((at(0), at(4), at(7), at(9)), (Some("t.py::TestUser"), Some("t.py::TestUser::test_name"), Some("t.py::TestUser::test_age"), None));
        let js = "describe('math', () => {\n  test('adds', () => {\n    expect(1).toBe(1);\n  });\n\n  test('subs', () => {});\n});\nconst x = 1;\n";
        let items = discover_js(js);
        let at = |row| item_at(&items, js, row).map(|i| i.key.as_str());
        assert_eq!((at(2), at(3), at(4), at(6), at(7)), (Some("math adds"), Some("math adds"), Some("math"), Some("math"), None));
    }

    #[test]
    fn reads_pytest_junit() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?><testsuites><testsuite name="pytest" errors="0" failures="1" skipped="1" tests="3">
<testcase classname="tests.test_a" name="test_add" file="tests/test_a.py" line="5" time="0.001" />
<testcase classname="tests.test_a.TestUser" name="test_name[2]" file="tests/test_a.py" line="9" time="0.010"><failure message="assert 1 == 2">def test_name(self):
&gt;       assert 1 == 2
E       assert 1 == 2

tests\test_a.py:11: AssertionError</failure></testcase>
<testcase classname="tests.test_a" name="test_skip" file="tests/test_a.py" line="20" time="0"><skipped type="pytest.skip" message="not now">skipped</skipped></testcase>
</testsuite></testsuites>"#;
        let r = parse_junit(xml);
        assert_eq!(r.iter().map(|t| (t.key.as_str(), t.outcome)).collect::<Vec<_>>(), [
            ("tests/test_a.py::test_add", Outcome::Passed),
            ("tests/test_a.py::TestUser::test_name", Outcome::Failed),
            ("tests/test_a.py::test_skip", Outcome::Skipped),
        ]);
        assert!(r[1].message.contains("> ") && r[1].message.contains("assert 1 == 2"));
        // The failure's line from the traceback, not the test's.
        assert_eq!((r[1].file.as_deref(), r[1].line, r[1].ms, r[1].group.as_str()), (Some("tests/test_a.py"), Some(10), Some(10), "tests/test_a.py › TestUser"));
        assert_eq!(r[0].line, Some(5));
    }

    #[test]
    fn reads_cargo_output() {
        let out = "   Compiling demo v0.1.0\n    Finished `test` profile\n     Running unittests src/lib.rs (target/debug/deps/demo-1)\n\nrunning 3 tests\ntest math::tests::adds ... ok\ntest math::tests::fails ... FAILED\ntest math::tests::later ... ignored, slow\n\nfailures:\n\n---- math::tests::fails stdout ----\n\nthread 'math::tests::fails' panicked at src/math.rs:14:9:\nassertion `left == right` failed\n  left: 3\n right: 4\nnote: run with `RUST_BACKTRACE=1`\n\n\nfailures:\n    math::tests::fails\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored\n";
        let r = parse_cargo(out);
        assert_eq!(r.iter().map(|t| (t.key.as_str(), t.outcome)).collect::<Vec<_>>(), [("math::tests::adds", Outcome::Passed), ("math::tests::fails", Outcome::Failed), ("math::tests::later", Outcome::Skipped)]);
        assert!(r[1].message.starts_with("thread ") && r[1].message.contains("left: 3"));
        assert_eq!((r[1].file.as_deref(), r[1].line), (Some("src/math.rs"), Some(13)));
        assert_eq!((r[0].group.as_str(), r[0].name.as_str(), r[0].target.as_str()), ("math::tests", "adds", ""));
        let api = parse_cargo("     Running tests\\api.rs (target\\debug\\deps\\api-2.exe)\ntest round_trip ... ok\n");
        assert_eq!((api[0].key.as_str(), api[0].target.as_str()), ("round_trip", "api"));
    }

    #[test]
    fn reads_go_verbose_and_debug_output() {
        let text = "=== RUN   TestAdd\n    math_test.go:12: got 3, want 4\n--- FAIL: TestAdd (0.01s)\n=== RUN   TestSub\n--- PASS: TestSub (0.00s)\n=== RUN   TestLater\n    math_test.go:20: not now\n--- SKIP: TestLater (0.00s)\nFAIL\n";
        let r = parse_go_verbose(text);
        assert_eq!(r.iter().map(|t| (t.key.as_str(), t.outcome)).collect::<Vec<_>>(), [("TestAdd", Outcome::Failed), ("TestSub", Outcome::Passed), ("TestLater", Outcome::Skipped)]);
        assert_eq!((r[0].file.as_deref(), r[0].line, r[0].ms, r[0].message.trim()), (Some("math_test.go"), Some(11), Some(10), "math_test.go:12: got 3, want 4"));
        // cargo under the debugger: the test binary's own output, its target from the file.
        let root = std::env::temp_dir().join(format!("graphyne-dbgparse-{}", std::process::id()));
        std::fs::create_dir_all(root.join("tests")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let cmd = command(Framework::Cargo, &root.join("tests").join("api.rs"), &root, &[], &root.join("r")).unwrap();
        assert_eq!((cmd.cargo_build_args(), cmd.filter_args()), (vec!["--test".to_string(), "api".to_string()], Vec::<String>::new()));
        let r = parse_debug(&cmd, "running 1 test\ntest round_trip ... ok\n");
        assert_eq!((r[0].key.as_str(), r[0].target.as_str()), ("round_trip", "api"));
        let one = TestItem { name: "adds".into(), key: "math::tests::adds".into(), line: 0, group: false };
        let lib = command(Framework::Cargo, &root.join("src").join("math.rs"), &root, &[one], &root.join("r")).unwrap();
        assert_eq!((lib.cargo_build_args(), lib.filter_args()), (Vec::<String>::new(), vec!["math::tests::adds".to_string(), "--exact".to_string()]));
        let go = command(Framework::Go, &root.join("m_test.go"), &root, &[TestItem { name: "TestA".into(), key: "TestA".into(), line: 0, group: false }], &root.join("r")).unwrap();
        assert_eq!(go.go_run_pattern().as_deref(), Some("^(TestA)$"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn reads_jest_and_go_reports() {
        let root = Path::new("C:/p");
        let json = r#"{"testResults":[{"name":"C:/p/src/math.test.js","status":"failed","assertionResults":[
            {"ancestorTitles":["math"],"title":"adds","fullName":"math adds","status":"passed","duration":3,"failureMessages":[]},
            {"ancestorTitles":["math"],"title":"subtracts","fullName":"math subtracts","status":"failed","duration":1,"failureMessages":["Error: expect(received).toBe(expected)\n    at src/math.test.js:9:20"],"location":{"line":8,"column":3}}]}]}"#;
        let r = parse_jest(json, root);
        assert_eq!(r.iter().map(|t| (t.key.as_str(), t.outcome)).collect::<Vec<_>>(), [("math adds", Outcome::Passed), ("math subtracts", Outcome::Failed)]);
        assert_eq!((r[1].file.as_deref(), r[1].line, r[1].group.as_str()), (Some("src/math.test.js"), Some(7), "src/math.test.js › math"));
        // Without a location, a failure is placed by its stack: the first frame in the test file
        // (Jest writes `\`, Vitest `/`); a passed test has no line (the editor knows where it is).
        let json = r#"{"testResults":[{"name":"C:\\p\\src\\math.test.js","status":"failed","assertionResults":[
            {"ancestorTitles":[],"title":"a","fullName":"a","status":"failed","failureMessages":["Error: x\n    at Object.toBe (C:\\p\\src\\math.test.js:10:25)\n    at callAsyncCircusFn (C:\\p\\node_modules\\jest-circus\\build\\jestAdapterInit.js:1774:10)"]},
            {"ancestorTitles":[],"title":"b","fullName":"b","status":"passed","failureMessages":[]}]},
            {"name":"C:/p/src/s.test.ts","status":"failed","assertionResults":[
            {"ancestorTitles":[],"title":"c","fullName":"c","status":"failed","failureMessages":["AssertionError: y\n    at file:///C:/p/node_modules/vitest/dist/chunks/run.js:1695:35\n    at C:/p/src/s.test.ts:11:26"]}]}]}"#;
        let r = parse_jest(json, root);
        assert_eq!(r.iter().map(|t| (t.file.as_deref(), t.line)).collect::<Vec<_>>(), [(Some("src/math.test.js"), Some(9)), (Some("src/math.test.js"), None), (Some("src/s.test.ts"), Some(10))]);
        // The failure is the last line of the test's output that points to its file (a log comes first).
        let go = "{\"Action\":\"run\",\"Package\":\"demo\",\"Test\":\"TestAdd\"}\n{\"Action\":\"output\",\"Package\":\"demo\",\"Test\":\"TestAdd\",\"Output\":\"    math_test.go:10: checking\\n\"}\n{\"Action\":\"output\",\"Package\":\"demo\",\"Test\":\"TestAdd\",\"Output\":\"    math_test.go:12: got 3, want 4\\n\"}\n{\"Action\":\"fail\",\"Package\":\"demo\",\"Test\":\"TestAdd\",\"Elapsed\":0.01}\n{\"Action\":\"pass\",\"Package\":\"demo\",\"Test\":\"TestSub\",\"Elapsed\":0}\n";
        let r = parse_go(go);
        assert_eq!(r.iter().map(|t| (t.key.as_str(), t.outcome)).collect::<Vec<_>>(), [("TestAdd", Outcome::Failed), ("TestSub", Outcome::Passed)]);
        assert_eq!((r[0].file.as_deref(), r[0].line, r[0].ms), (Some("math_test.go"), Some(11), Some(10)));
    }

    #[test]
    fn a_run_of_some_js_tests_drops_the_rest() {
        let result = |key: &str, outcome| TestResult { key: key.into(), name: key.into(), group: String::new(), outcome, ms: None, message: String::new(), file: None, line: None, target: String::new() };
        let results = || vec![result("math adds", Outcome::Skipped), result("math subtracts", Outcome::Failed), result("math later", Outcome::Skipped), result("other", Outcome::Skipped)];
        let item = |key: &str, group| TestItem { name: key.into(), key: key.into(), line: 0, group };
        let keys = |r: Vec<TestResult>| r.into_iter().map(|r| r.key).collect::<Vec<_>>();
        // One test: the others weren't part of the run.
        assert_eq!(keys(without_left_out(Framework::Jest, &[item("math subtracts", false)], results())), ["math subtracts"]);
        // A group: its skipped tests are skipped in the code, the rest of the file wasn't run.
        assert_eq!(keys(without_left_out(Framework::Vitest, &[item("math", true)], results())), ["math adds", "math subtracts", "math later"]);
        // The whole file, or another runner: everything stays.
        assert_eq!(without_left_out(Framework::Jest, &[], results()).len(), 4);
        assert_eq!(without_left_out(Framework::Pytest, &[item("math subtracts", false)], results()).len(), 4);
    }

    #[test]
    fn commands_pick_the_tests() {
        let root = std::env::temp_dir().join(format!("graphyne-testcmd-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        let file = root.join("src").join("math.rs");
        let one = TestItem { name: "adds".into(), key: "math::tests::adds".into(), line: 0, group: false };
        let c = command(Framework::Cargo, &file, &root, std::slice::from_ref(&one), &root.join("r")).unwrap();
        assert_eq!(c.args, ["test", "--", "math::tests::adds", "--exact"]);
        assert_eq!(command(Framework::Cargo, &file, &root, &[], &root.join("r")).unwrap().args, ["test", "--", "math::"]);
        assert_eq!(command(Framework::Cargo, &root.join("src").join("lib.rs"), &root, &[], &root.join("r")).unwrap().args, ["test", "--lib"]);
        let two = [one.clone(), TestItem { name: "subs".into(), key: "math::tests::subs".into(), line: 0, group: false }];
        assert_eq!(command(Framework::Cargo, &file, &root, &two, &root.join("r")).unwrap().args, ["test", "--", "math::tests::adds", "math::tests::subs", "--exact"]);
        let api = command(Framework::Cargo, &root.join("tests").join("api.rs"), &root, &[], &root.join("r")).unwrap();
        assert_eq!(api.args, ["test", "--test", "api"]);
        assert_eq!(scope_of_file(Framework::Cargo, &root.join("tests").join("api.rs"), &root), "#api");
        assert!(in_group(Framework::Cargo, "math::tests", "math::tests::adds") && !in_group(Framework::Cargo, "math::test", "math::tests::adds"));
        let py = command(Framework::Pytest, &root.join("test_a.py"), &root, &[], &root.join("r.xml")).unwrap();
        assert!(py.args.contains(&"test_a.py".to_string()) && py.args.iter().any(|a| a.starts_with("--junitxml=")) && py.args.iter().any(|a| a.starts_with("--rootdir=")));
        let js = [TestItem { name: "math".into(), key: "math".into(), line: 0, group: true }, TestItem { name: "adds".into(), key: "util adds (x)".into(), line: 0, group: false }];
        let re = regex::Regex::new(&js_name_pattern(Framework::Jest, &js)).unwrap();
        assert!(re.is_match("math adds") && re.is_match("util adds (x)") && !re.is_match("mathematics adds") && !re.is_match("util adds (x) more"));
        assert!(!re.is_match("util > adds (x)"));
        let re = regex::Regex::new(&js_name_pattern(Framework::Vitest, &js)).unwrap();
        assert!(re.is_match("math > adds") && re.is_match("math adds") && re.is_match("util > adds (x)") && re.is_match("util adds (x)"));
        assert!(!re.is_match("mathematics > adds") && !re.is_match("util > adds (x) > more"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
