//! Tests: running them (▶ in the editor's gutter, Ctrl+Shift+F10) and the Tests panel at the
//! bottom — the results as a tree with times, the selected failure with a link to its line,
//! the run's output, Rerun / Rerun Failed / Stop. The gutter's ✓ / ✗ come from [`TestRunner::status`].

use crate::assets::Icon;
use crate::components::{icon, island, island_header, tooltip};
use crate::debugger::{Debugger, Status, TestDebug};
use crate::theme::{self, c, color};
use gpui::prelude::*;
use gpui::{Context, Entity, EventEmitter, SharedString, Subscription, Task, UniformListScrollHandle, Window, div, px, uniform_list};
use graphyne_core::testing::{self, Framework, Outcome, TestCommand, TestItem, TestResult};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What to run.
#[derive(Clone, Debug)]
pub struct TestRequest {
    pub framework: Framework,
    pub file: PathBuf,
    /// Empty: all of the file's tests.
    pub items: Vec<TestItem>,
    /// The picked run configuration's variables (and the Python environment's).
    pub env: Vec<(String, String)>,
    /// Folders put first on PATH (the project's Python environment).
    pub path_dirs: Vec<PathBuf>,
    /// Under the debugger (it stops at breakpoints in the tests).
    pub debug: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum RunState {
    Running,
    Done,
    Stopped,
    /// It couldn't run, or ran without reporting a test (the output says why).
    Failed(String),
}

pub struct TestRun {
    pub title: String,
    pub request: TestRequest,
    pub command: Option<TestCommand>,
    pub state: RunState,
    pub results: Vec<TestResult>,
    pub output: Vec<SharedString>,
    started: Instant,
    pub elapsed: Option<Duration>,
    /// The tests in the run's file when it started: where a test without a location is.
    known: Vec<TestItem>,
    /// A Python package the run needs ("pytest"), when its absence is why it failed.
    pub missing_package: Option<&'static str>,
}

impl TestRun {
    pub fn count(&self, outcome: Outcome) -> usize {
        self.results.iter().filter(|r| r.outcome == outcome).count()
    }
}

pub enum TestRunnerEvent {
    /// A run started: show the panel.
    Started,
    OpenAt(PathBuf, usize),
    ShowTerminal,
    InstallPackage(String),
    /// A run under the debugger ended: show its results.
    ShowResults,
}

enum Msg {
    Line(String),
    Error(String),
    Exit(Option<i32>),
}

/// A row of the results tree.
#[derive(Clone)]
enum Row {
    /// The run itself: selecting it shows the output.
    Summary,
    Group { name: SharedString, failed: bool, passed: usize, total: usize, collapsed: bool },
    Test(usize),
}

pub struct TestRunner {
    root: PathBuf,
    pub run: Option<TestRun>,
    /// The last outcome of each test (by [`testing::status_key`]).
    statuses: HashMap<String, Outcome>,
    /// The selected result; `None`: the run's output.
    selected: Option<usize>,
    collapsed: HashSet<String>,
    /// The running process (to stop it).
    pid: Arc<Mutex<Option<u32>>>,
    stopping: bool,
    generation: u64,
    _task: Option<Task<()>>,
    output_scroll: UniformListScrollHandle,
    debugger: Option<Entity<Debugger>>,
    /// The run (generation) whose debug session is being watched.
    debug_run: Option<u64>,
    _debug_sub: Option<Subscription>,
}

impl EventEmitter<TestRunnerEvent> for TestRunner {}

impl TestRunner {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            run: None,
            statuses: HashMap::new(),
            selected: None,
            collapsed: HashSet::new(),
            pid: Arc::new(Mutex::new(None)),
            stopping: false,
            generation: 0,
            _task: None,
            output_scroll: UniformListScrollHandle::new(),
            debugger: None,
            debug_run: None,
            _debug_sub: None,
        }
    }

    /// The debugger that debugs tests (its session ending ends the run).
    pub fn set_debugger(&mut self, debugger: Entity<Debugger>, cx: &mut Context<Self>) {
        self._debug_sub = Some(cx.observe(&debugger, |t, d, cx| t.watch_debug(d, cx)));
        self.debugger = Some(debugger);
    }

    pub fn is_running(&self) -> bool {
        self.run.as_ref().is_some_and(|r| r.state == RunState::Running)
    }

    /// The last outcome of a test (`scope`: [`testing::scope_of_file`]).
    pub fn status(&self, scope: &str, key: &str) -> Option<Outcome> {
        self.statuses.get(&testing::status_key(scope, key)).copied()
    }

    /// A group's: failed if one of its tests failed, else passed if one passed.
    pub fn group_status(&self, fw: Framework, scope: &str, group: &str) -> Option<Outcome> {
        let prefix = testing::status_key(scope, "");
        let mut seen = None;
        for (k, o) in &self.statuses {
            let Some(key) = k.strip_prefix(&prefix) else { continue };
            if !testing::in_group(fw, group, key) {
                continue;
            }
            match o {
                Outcome::Failed => return Some(Outcome::Failed),
                Outcome::Passed => seen = Some(Outcome::Passed),
                Outcome::Skipped => seen = seen.or(Some(Outcome::Skipped)),
            }
        }
        seen
    }

    pub fn run(&mut self, request: TestRequest, cx: &mut Context<Self>) {
        self.kill();
        self.debug_run = None;
        self.generation += 1;
        let generation = self.generation;
        let fw = request.framework;
        let file_name = request.file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let title = match request.items.as_slice() {
            [one] if one.group => format!("{file_name} › {}", one.name),
            [one] => one.name.clone(),
            [] => file_name,
            many => format!("{} tests in {file_name}", many.len()),
        };
        let ext = if fw == Framework::Pytest { "xml" } else { "json" };
        let report = std::env::temp_dir().join(format!("graphyne-tests-{}-{generation}.{ext}", std::process::id()));
        let _ = std::fs::remove_file(&report);
        let known = std::fs::read_to_string(&request.file).map(|t| testing::discover(fw, &request.file, &self.root, &t)).unwrap_or_default();
        let mut run = TestRun {
            title,
            request: request.clone(),
            command: None,
            state: RunState::Running,
            results: Vec::new(),
            output: Vec::new(),
            started: Instant::now(),
            elapsed: None,
            known,
            missing_package: None,
        };
        self.selected = None;
        self.stopping = false;
        let mut cmd = match testing::command(fw, &request.file, &self.root, &request.items, &report) {
            Ok(cmd) => cmd,
            Err(e) => {
                run.state = RunState::Failed(e);
                run.elapsed = Some(Duration::ZERO);
                self.run = Some(run);
                cx.emit(TestRunnerEvent::Started);
                cx.notify();
                return;
            }
        };
        // Plain output: no colors, UTF-8 from Python.
        let plain = [("NO_COLOR", "1"), ("CARGO_TERM_COLOR", "never"), ("FORCE_COLOR", "0"), ("PYTHONIOENCODING", "utf-8"), ("PYTHONUTF8", "1")];
        cmd.env.extend(plain.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        cmd.env.extend(request.env.iter().cloned());
        run.output.push(format!("> {}", command_line(&cmd)).into());
        if request.debug {
            return self.start_debug(run, cmd, cx);
        }
        run.command = Some(cmd.clone());
        self.run = Some(run);
        cx.emit(TestRunnerEvent::Started);
        cx.notify();

        let (tx, rx) = flume::unbounded::<Msg>();
        let pid = Arc::new(Mutex::new(None));
        self.pid = pid.clone();
        let path_dirs = request.path_dirs.clone();
        std::thread::spawn(move || spawn_and_read(cmd, path_dirs, pid, tx));
        self._task = Some(cx.spawn(async move |this, cx| {
            // Both streams, as they came: cargo says which test binary runs on stderr ("Running
            // tests\api.rs"), the binary reports its tests on stdout.
            let mut output = String::new();
            let mut code = None;
            let mut error = None;
            while let Ok(first) = rx.recv_async().await {
                let mut batch = vec![first];
                batch.extend(rx.try_iter());
                let mut lines: Vec<SharedString> = Vec::new();
                let mut done = false;
                for m in batch {
                    match m {
                        Msg::Line(l) => {
                            output.push_str(&l);
                            output.push('\n');
                            lines.push(l.into());
                        }
                        Msg::Error(e) => {
                            lines.push(e.clone().into());
                            error = Some(e);
                        }
                        Msg::Exit(c) => {
                            code = c;
                            done = true;
                        }
                    }
                }
                let alive = this.update(cx, |t, cx| {
                    if t.generation == generation {
                        if let Some(r) = t.run.as_mut() {
                            r.output.extend(lines);
                            if t.selected.is_none() {
                                t.output_scroll.scroll_to_item(r.output.len().saturating_sub(1), gpui::ScrollStrategy::Top);
                            }
                        }
                        cx.notify();
                    }
                });
                if alive.is_err() || done {
                    break;
                }
            }
            let Ok(Some(cmd)) = this.update(cx, |t, _| t.run.as_ref().and_then(|r| r.command.clone())) else { return };
            let text = output;
            let results = cx
                .background_spawn(async move {
                    let results = testing::parse(&cmd, &text);
                    if let Some(report) = &cmd.report {
                        let _ = std::fs::remove_file(report);
                    }
                    results
                })
                .await;
            this.update(cx, |t, cx| t.finish(generation, results, code, error, cx)).ok();
        }));
    }

    /// The run's tests under the debugger: the Debug panel shows the session; its end (watched
    /// in [`Self::watch_debug`]) gives the results.
    fn start_debug(&mut self, mut run: TestRun, mut cmd: TestCommand, cx: &mut Context<Self>) {
        let Some(debugger) = self.debugger.clone() else { return };
        if !run.request.path_dirs.is_empty() {
            let path = std::env::var_os("PATH").unwrap_or_default();
            if let Ok(joined) = std::env::join_paths(run.request.path_dirs.iter().cloned().chain(std::env::split_paths(&path))) {
                cmd.env.push(("PATH".into(), joined.to_string_lossy().to_string()));
            }
        }
        // cargo: the test binary's report goes to a file (see `adapters::resolve_test`).
        if cmd.framework == Framework::Cargo && cmd.report.is_none() {
            cmd.report = Some(std::env::temp_dir().join(format!("graphyne-tests-{}-{}.txt", std::process::id(), self.generation)));
        }
        run.output.push("Under the debugger: the session is in the Debug panel.".into());
        run.command = Some(cmd.clone());
        let tests = TestDebug { run_id: self.generation, title: run.title.clone(), command: cmd };
        self.run = Some(run);
        self.debug_run = Some(self.generation);
        debugger.update(cx, |d, cx| d.start_tests(tests, cx));
        cx.notify();
    }

    /// The debug session of the run changed: restarted (from the Debug panel) or ended.
    fn watch_debug(&mut self, debugger: Entity<Debugger>, cx: &mut Context<Self>) {
        let Some(id) = self.debug_run else { return };
        let (live, status, output) = {
            let d = debugger.read(cx);
            match d.session.as_ref().filter(|s| s.tests.as_ref().is_some_and(|t| t.run_id == id)) {
                Some(s) => (s.status.is_live(), Some(s.status.clone()), d.program_output()),
                // Another session took its place.
                None => (false, None, String::new()),
            }
        };
        let running = self.is_running();
        if live && !running {
            if let Some(run) = self.run.as_mut() {
                run.state = RunState::Running;
                run.results.clear();
                run.started = Instant::now();
                run.elapsed = None;
            }
            cx.notify();
            return;
        }
        if live || !running {
            return;
        }
        let Some(cmd) = self.run.as_ref().and_then(|r| r.command.clone()) else { return };
        let results = testing::parse_debug(&cmd, &output);
        // What the output view shows: cargo's report file, else the debug console's output.
        let read = |p: PathBuf| std::fs::read_to_string(p).ok().filter(|t| !t.trim().is_empty());
        let shown = match (&cmd.report, cmd.framework) {
            (Some(report), Framework::Cargo) => read(report.clone()).or_else(|| read(report.with_extension("log"))).unwrap_or_default(),
            _ => output,
        };
        if let Some(report) = &cmd.report {
            let _ = std::fs::remove_file(report);
            let _ = std::fs::remove_file(report.with_extension("log"));
        }
        if let Some(run) = self.run.as_mut() {
            run.output.extend(shown.lines().map(|l| SharedString::from(l.to_string())));
        }
        let (code, error) = match status {
            Some(Status::Exited(c)) => (Some(c as i32), None),
            Some(Status::Failed(e)) => (None, Some(e)),
            _ => {
                self.stopping = true;
                (None, None)
            }
        };
        self.finish(id, results, code, error, cx);
        cx.emit(TestRunnerEvent::ShowResults);
    }

    fn finish(&mut self, generation: u64, results: Vec<TestResult>, code: Option<i32>, error: Option<String>, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        let stopped = std::mem::take(&mut self.stopping);
        let Some(run) = self.run.as_mut() else { return };
        run.elapsed = Some(run.started.elapsed());
        let results = testing::without_left_out(run.request.framework, &run.request.items, results);
        if let Some(cmd) = &run.command {
            // A parametrized test reports each case: it failed if one of them did.
            let mut this_run: HashMap<String, Outcome> = HashMap::new();
            for r in &results {
                let k = testing::status_key(&testing::scope_of_result(cmd, r), &r.key);
                let o = this_run.entry(k).or_insert(r.outcome);
                if r.outcome == Outcome::Failed || *o == Outcome::Skipped {
                    *o = r.outcome;
                }
            }
            self.statuses.extend(this_run);
        }
        run.results = results;
        let output = run.output.iter().map(|l| l.as_ref()).collect::<Vec<&str>>().join("\n");
        run.state = if stopped {
            RunState::Stopped
        } else if let Some(e) = error {
            RunState::Failed(e)
        } else if !run.results.is_empty() {
            RunState::Done
        } else if run.request.framework == Framework::Pytest && output.contains("No module named pytest") {
            run.missing_package = Some("pytest");
            RunState::Failed("pytest isn't installed in the project's Python".into())
        } else if run.request.framework == Framework::Cargo && (output.contains("could not compile") || output.contains("error[E")) {
            RunState::Failed("The tests didn't compile (see the output)".into())
        } else if run.request.debug {
            RunState::Failed("No test results: see the Debug panel and its terminal tab".into())
        } else {
            match code {
                Some(0) | None => RunState::Failed("No tests ran".into()),
                Some(code) => RunState::Failed(format!("Exited with code {code} before reporting a test (see the output)")),
            }
        };
        self.selected = run.results.iter().position(|r| r.outcome == Outcome::Failed);
        if self.selected.is_none() {
            self.output_scroll.scroll_to_item(run.output.len().saturating_sub(1), gpui::ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Run the last run's tests again.
    pub fn rerun(&mut self, cx: &mut Context<Self>) {
        if let Some(request) = self.run.as_ref().map(|r| r.request.clone()) {
            self.run(request, cx);
        }
    }

    /// Run the last run's failed tests again.
    pub fn rerun_failed(&mut self, cx: &mut Context<Self>) {
        let Some(run) = self.run.as_ref() else { return };
        let mut items: Vec<TestItem> = Vec::new();
        for r in run.results.iter().filter(|r| r.outcome == Outcome::Failed) {
            if !items.iter().any(|i| i.key == r.key) {
                items.push(TestItem { name: r.name.clone(), key: r.key.clone(), line: r.line.unwrap_or(0), group: false });
            }
        }
        if items.is_empty() {
            return;
        }
        let request = TestRequest { items, ..run.request.clone() };
        self.run(request, cx);
    }

    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if !self.is_running() {
            return;
        }
        if self.debug_run.is_some() {
            // The session's end finishes the run.
            if let Some(d) = self.debugger.clone() {
                d.update(cx, |d, cx| d.stop(cx));
            }
            return;
        }
        self.stopping = true;
        self.kill();
        cx.notify();
    }

    /// End the running process and what it started (cargo's test binaries).
    fn kill(&mut self) {
        let Some(pid) = self.pid.lock().unwrap_or_else(|e| e.into_inner()).take() else { return };
        std::thread::spawn(move || {
            #[cfg(windows)]
            let _ = graphyne_core::toolchain::hidden_command("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status();
            #[cfg(not(windows))]
            let _ = std::process::Command::new("kill").arg(pid.to_string()).status();
        });
    }

    /// A result's file, as the runner wrote it: relative to the folder it ran in, the project, or
    /// a folder between them (cargo writes paths relative to its workspace).
    fn resolve(&self, file: &str) -> Option<PathBuf> {
        let run = self.run.as_ref()?;
        let cwd = run.command.as_ref().map(|c| c.cwd.clone()).unwrap_or_else(|| self.root.clone());
        let p = Path::new(file);
        if p.is_absolute() {
            return p.is_file().then(|| p.to_path_buf());
        }
        cwd.ancestors().take_while(|d| d.starts_with(&self.root)).map(|d| d.join(p)).chain(std::iter::once(self.root.join(p))).find(|c| c.is_file())
    }

    /// Where a result failed (or where it is, for pytest), when the runner said.
    fn location(&self, r: &TestResult) -> Option<(PathBuf, usize)> {
        let line = r.line?;
        Some((self.resolve(r.file.as_deref()?)?, line))
    }

    /// Where the test is defined.
    fn definition(&self, r: &TestResult) -> Option<(PathBuf, usize)> {
        let run = self.run.as_ref()?;
        if let Some(item) = run.known.iter().find(|i| i.key == r.key) {
            return Some((run.request.file.clone(), item.line));
        }
        self.location(r)
    }

    fn rows(&self) -> Vec<Row> {
        let Some(run) = self.run.as_ref() else { return Vec::new() };
        let mut rows = vec![Row::Summary];
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (ix, r) in run.results.iter().enumerate() {
            match groups.iter_mut().find(|(g, _)| *g == r.group) {
                Some((_, list)) => list.push(ix),
                None => groups.push((r.group.clone(), vec![ix])),
            }
        }
        // One group without a name (a single module): its tests go right under the summary.
        let flat = groups.len() == 1 && groups[0].0.is_empty();
        for (name, list) in groups {
            if !flat {
                let collapsed = self.collapsed.contains(&name);
                let failed = list.iter().any(|&i| run.results[i].outcome == Outcome::Failed);
                let passed = list.iter().filter(|&&i| run.results[i].outcome == Outcome::Passed).count();
                let label = if name.is_empty() { "(top level)".to_string() } else { name.clone() };
                rows.push(Row::Group { name: label.into(), failed, passed, total: list.len(), collapsed });
                if collapsed {
                    continue;
                }
            }
            rows.extend(list.into_iter().map(Row::Test));
        }
        rows
    }

    fn toggle_group(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = if name == "(top level)" { String::new() } else { name.to_string() };
        if !self.collapsed.remove(&name) {
            self.collapsed.insert(name);
        }
        cx.notify();
    }
}

/// The command as it would be typed (shown at the top of the output).
fn command_line(cmd: &TestCommand) -> String {
    let program = cmd.program.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let quote = |a: &str| if a.contains(' ') || a.is_empty() { format!("\"{a}\"") } else { a.to_string() };
    // The report file is Graphyne's own temporary file: not worth a long path.
    let report = cmd.report.as_ref().map(|r| r.display().to_string());
    let arg = |a: &String| match &report {
        Some(r) if a.contains(r.as_str()) => a.replace(r.as_str(), "<report>"),
        _ => quote(a),
    };
    std::iter::once(program).chain(cmd.args.iter().map(arg)).collect::<Vec<_>>().join(" ")
}

fn strip_ansi(s: &str) -> String {
    static RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = RE.get_or_init(|| regex::Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").expect("valid regex"));
    re.replace_all(s, "").into_owned()
}

fn read_lines(reader: impl std::io::Read, tx: &flume::Sender<Msg>) {
    use std::io::BufRead;
    let mut reader = std::io::BufReader::new(reader);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        match reader.read_until(b'\n', &mut buf) {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                let line = String::from_utf8_lossy(&buf);
                if tx.send(Msg::Line(strip_ansi(line.trim_end_matches(['\r', '\n'])))).is_err() {
                    break;
                }
            }
        }
    }
}

/// Runs on a thread of its own: start the runner, send its output line by line, then its exit.
fn spawn_and_read(cmd: TestCommand, path_dirs: Vec<PathBuf>, pid: Arc<Mutex<Option<u32>>>, tx: flume::Sender<Msg>) {
    use std::process::Stdio;
    let name = cmd.program.to_string_lossy().to_string();
    let program = if cmd.program.components().count() > 1 { Some(cmd.program.clone()) } else { graphyne_core::toolchain::find(&name) };
    let Some(program) = program.filter(|p| p.is_file()) else {
        let _ = tx.send(Msg::Error(format!("{name} isn't installed, or isn't on PATH")));
        let _ = tx.send(Msg::Exit(None));
        return;
    };
    let mut command = graphyne_core::toolchain::hidden_command(&program.to_string_lossy());
    command.args(&cmd.args).current_dir(&cmd.cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    command.envs(cmd.env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    if !path_dirs.is_empty() {
        let path = std::env::var_os("PATH").unwrap_or_default();
        if let Ok(joined) = std::env::join_paths(path_dirs.iter().cloned().chain(std::env::split_paths(&path))) {
            command.env("PATH", joined);
        }
    }
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(e) => {
            let _ = tx.send(Msg::Error(format!("Couldn't start {name}: {e}")));
            let _ = tx.send(Msg::Exit(None));
            return;
        }
    };
    graphyne_core::process::end_with_graphyne(&child);
    *pid.lock().unwrap_or_else(|e| e.into_inner()) = Some(child.id());
    let err_thread = child.stderr.take().map(|s| {
        let tx = tx.clone();
        std::thread::spawn(move || read_lines(s, &tx))
    });
    if let Some(out) = child.stdout.take() {
        read_lines(out, &tx);
    }
    if let Some(t) = err_thread {
        let _ = t.join();
    }
    let code = child.wait().ok().and_then(|s| s.code());
    pid.lock().unwrap_or_else(|e| e.into_inner()).take();
    let _ = tx.send(Msg::Exit(code));
}

fn outcome_icon(outcome: Option<Outcome>, running: bool) -> gpui::Svg {
    match outcome {
        Some(Outcome::Passed) => icon(Icon::Check, 13., color(c::GREEN)),
        Some(Outcome::Failed) => icon(Icon::Close, 13., color(c::RED)),
        Some(Outcome::Skipped) => icon(Icon::Dot, 13., color(c::TEXT_DIM)),
        None if running => icon(Icon::Refresh, 13., color(c::YELLOW)),
        None => icon(Icon::Dot, 13., color(c::TEXT_FAINT)),
    }
}

fn duration_label(d: Duration) -> String {
    let ms = d.as_millis();
    if ms < 1000 { format!("{ms} ms") } else { format!("{:.1} s", d.as_secs_f64()) }
}

fn tool(id: &'static str, ic: Icon, tip: &'static str, key: Option<&'static str>, enabled: bool, tint: u32) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .size(px(26.))
        .rounded(px(6.))
        .when(enabled, |d| d.cursor_pointer().hover(|s| s.bg(color(c::HOVER))))
        .tooltip(tooltip(tip, key))
        .child(icon(ic, 15., if enabled { color(tint) } else { color(c::TEXT_FAINT) }))
}

impl Render for TestRunner {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(run) = self.run.as_ref() else {
            return island().size_full().child(div().p(px(16.)).text_color(color(c::TEXT_DIM)).child("No test run yet")).into_any_element();
        };
        let running = run.state == RunState::Running;
        let (passed, failed, skipped) = (run.count(Outcome::Passed), run.count(Outcome::Failed), run.count(Outcome::Skipped));
        let time = run.elapsed.map(duration_label);
        let (status_text, status_color) = match &run.state {
            RunState::Running if run.request.debug => ("Debugging…".to_string(), c::YELLOW),
            RunState::Running => ("Running…".to_string(), c::YELLOW),
            RunState::Stopped => ("Stopped".to_string(), c::TEXT_DIM),
            RunState::Failed(e) => (e.clone(), c::RED),
            RunState::Done => {
                let mut parts = Vec::new();
                if failed > 0 {
                    parts.push(format!("{failed} failed"));
                }
                if passed > 0 || failed == 0 {
                    parts.push(format!("{passed} passed"));
                }
                if skipped > 0 {
                    parts.push(format!("{skipped} skipped"));
                }
                if let Some(t) = &time {
                    parts.push(t.clone());
                }
                (parts.join(" · "), if failed > 0 { c::RED } else { c::GREEN })
            }
        };
        let title: SharedString = format!("Tests: {}", run.title).into();
        let framework = run.request.framework.name();
        let has_failed = failed > 0 && !running;

        let header = island_header()
            .child(
                div()
                    .id("tests-terminal-tab")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .text_size(px(theme::UI_TEXT))
                    .text_color(color(c::TEXT_MUTED))
                    .hover(|s| s.bg(color(c::HOVER)))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(TestRunnerEvent::ShowTerminal)))
                    .child(icon(Icon::Terminal, 13., color(c::TEXT_MUTED)))
                    .child("Terminal"),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .h(px(26.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(color(c::TAB_FOCUSED_BORDER))
                    .bg(color(c::TAB_FOCUSED))
                    .text_size(px(theme::UI_TEXT))
                    .text_color(color(c::TEXT))
                    .child(icon(Icon::Flask, 13., color(c::GREEN)))
                    .child(title),
            )
            .child(div().ml(px(10.)).min_w(px(0.)).text_size(px(theme::UI_SMALL)).text_color(color(status_color)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(status_text))
            .child(div().ml(px(8.)).flex_none().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(framework))
            .child(div().flex_1())
            .child(tool("tests-rerun-failed", Icon::Restart, "Rerun Failed Tests", None, has_failed, c::RED).when(has_failed, |d| d.on_click(cx.listener(|t, _, _, cx| t.rerun_failed(cx)))))
            .child(tool("tests-rerun", Icon::Play, "Rerun", None, !running, c::GREEN).when(!running, |d| d.on_click(cx.listener(|t, _, _, cx| t.rerun(cx)))))
            .child(tool("tests-stop", Icon::Stop, "Stop", None, running, c::RED).when(running, |d| d.on_click(cx.listener(|t, _, _, cx| t.stop(cx)))));

        // The results tree.
        let rows = self.rows();
        let selected = self.selected;
        let summary_outcome = match &run.state {
            RunState::Running => None,
            RunState::Done if failed == 0 => Some(Outcome::Passed),
            RunState::Stopped => Some(Outcome::Skipped),
            _ => Some(Outcome::Failed),
        };
        let results = run.results.clone();
        let summary_label: SharedString = run.title.clone().into();
        let entity = cx.entity();
        let tree = div()
            .flex()
            .flex_col()
            .w(px(360.))
            .flex_none()
            .border_r_1()
            .border_color(color(c::BORDER))
            .child(
                uniform_list("tests-tree", rows.len(), cx.processor(move |_, range: std::ops::Range<usize>, _, _cx| {
                    range
                        .map(|ix| {
                            let row = rows[ix].clone();
                            let base = div()
                                .id(("tests-row", ix))
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .h(px(24.))
                                .w_full()
                                .pr(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .text_size(px(12.5))
                                .hover(|s| s.bg(color(c::HOVER)));
                            match row {
                                Row::Summary => {
                                    let entity = entity.clone();
                                    base.pl(px(8.))
                                        .when(selected.is_none(), |d| d.bg(color(c::TAB_ACTIVE)))
                                        .on_click(move |_, _, cx| {
                                            entity.update(cx, |t, cx| {
                                                t.selected = None;
                                                if let Some(r) = t.run.as_ref() {
                                                    t.output_scroll.scroll_to_item(r.output.len().saturating_sub(1), gpui::ScrollStrategy::Top);
                                                }
                                                cx.notify();
                                            })
                                        })
                                        .child(outcome_icon(summary_outcome, running))
                                        .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT)).child(summary_label.clone()))
                                        .child(div().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child("Output"))
                                        .into_any_element()
                                }
                                Row::Group { name, failed, passed, total, collapsed } => {
                                    let entity = entity.clone();
                                    let key = name.clone();
                                    base.pl(px(8.))
                                        .on_click(move |_, _, cx| entity.update(cx, |t, cx| t.toggle_group(&key, cx)))
                                        .child(icon(if collapsed { Icon::ChevronRight } else { Icon::ChevronDown }, 11., color(c::TEXT_DIM)))
                                        .child(outcome_icon(Some(if failed { Outcome::Failed } else if passed > 0 { Outcome::Passed } else { Outcome::Skipped }), false))
                                        .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT_MUTED)).child(name))
                                        .child(div().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(format!("{passed}/{total}")))
                                        .into_any_element()
                                }
                                Row::Test(i) => {
                                    let r = &results[i];
                                    let entity = entity.clone();
                                    let indent = if rows.iter().any(|r| matches!(r, Row::Group { .. })) { 30. } else { 18. };
                                    base.pl(px(indent))
                                        .when(selected == Some(i), |d| d.bg(color(c::TAB_ACTIVE)))
                                        .on_click(move |ev, _, cx| {
                                            entity.update(cx, |t, cx| {
                                                t.selected = Some(i);
                                                cx.notify();
                                                if ev.click_count() >= 2 {
                                                    if let Some((path, line)) = t.run.as_ref().and_then(|r| r.results.get(i)).and_then(|r| t.definition(r)) {
                                                        cx.emit(TestRunnerEvent::OpenAt(path, line));
                                                    }
                                                }
                                            })
                                        })
                                        .child(outcome_icon(Some(r.outcome), false))
                                        .child(div().flex_1().min_w(px(0.)).whitespace_nowrap().overflow_hidden().text_ellipsis().text_color(color(c::TEXT)).child(r.name.clone()))
                                        .children(r.ms.map(|ms| div().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(duration_label(Duration::from_millis(ms)))))
                                        .into_any_element()
                                }
                            }
                        })
                        .collect()
                }))
                .flex_1()
                .p(px(4.)),
            );

        // The selected test, or the output.
        let detail = match selected.and_then(|i| run.results.get(i)) {
            Some(r) => {
                let location = self.location(r).or_else(|| self.definition(r));
                let link = location.map(|(path, line)| {
                    let shown = path.strip_prefix(&self.root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                    div()
                        .id("tests-location")
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(color(c::ACCENT))
                        .hover(|s| s.underline())
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(TestRunnerEvent::OpenAt(path.clone(), line))))
                        .child(format!("{shown}:{}", line + 1))
                });
                let message = if r.message.trim().is_empty() {
                    match r.outcome {
                        Outcome::Passed => "Passed".to_string(),
                        Outcome::Skipped => "Skipped".to_string(),
                        Outcome::Failed if run.request.debug => "Failed: its output is in the debug session's terminal tab".to_string(),
                        Outcome::Failed => "Failed (the runner gave no details)".to_string(),
                    }
                } else {
                    r.message.clone()
                };
                let heading = if r.group.is_empty() { r.name.clone() } else { format!("{} › {}", r.group, r.name) };
                div()
                    .id("tests-detail")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .overflow_y_scroll()
                    .p(px(12.))
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(outcome_icon(Some(r.outcome), false))
                            .child(div().min_w(px(0.)).text_size(px(theme::UI_TEXT)).text_color(color(c::TEXT)).child(heading))
                            .children(r.ms.map(|ms| div().text_size(px(11.)).text_color(color(c::TEXT_FAINT)).child(duration_label(Duration::from_millis(ms))))),
                    )
                    .children(link)
                    .child(
                        div()
                            .mt(px(4.))
                            .font_family(theme::fonts().code)
                            .text_size(px(12.5))
                            .text_color(color(if r.outcome == Outcome::Failed { c::TEXT } else { c::TEXT_DIM }))
                            .children(message.lines().map(|l| div().min_h(px(17.)).child(l.to_string())).collect::<Vec<_>>()),
                    )
                    .into_any_element()
            }
            None => {
                let lines = run.output.clone();
                let banner = run.missing_package.map(|package| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .mx(px(10.))
                        .mt(px(8.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .bg(color(c::POPUP))
                        .border_1()
                        .border_color(color(c::POPUP_BORDER))
                        .text_size(px(12.5))
                        .child(div().flex_1().child(format!("{package} isn't installed in the project's Python.")))
                        .child(
                            div()
                                .id("tests-install")
                                .px(px(10.))
                                .py(px(3.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .bg(color(c::ACCENT))
                                .text_color(gpui::white())
                                .on_click(cx.listener(move |_, _, _, cx| cx.emit(TestRunnerEvent::InstallPackage(package.to_string()))))
                                .child(format!("Install {package}")),
                        )
                });
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w(px(0.))
                    .children(banner)
                    .child(
                        uniform_list("tests-output", lines.len(), move |range: std::ops::Range<usize>, _, _| {
                            range.map(|ix| div().h(px(17.)).whitespace_nowrap().child(lines[ix].clone()).into_any_element()).collect()
                        })
                        .track_scroll(self.output_scroll.clone())
                        .flex_1()
                        .px(px(10.))
                        .py(px(6.))
                        .font_family(theme::fonts().code)
                        .text_size(px(12.5))
                        .text_color(color(c::TEXT_MUTED)),
                    )
                    .into_any_element()
            }
        };

        island()
            .size_full()
            .font_family(theme::fonts().ui)
            .child(header)
            .child(div().flex().flex_1().min_h(px(0.)).child(tree).child(detail))
            .into_any_element()
    }
}
