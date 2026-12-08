//! One debug session the way the IDE runs it, without a window: resolve the adapter, build,
//! stop at a breakpoint, read a variable, evaluate it, step one line, run to the end and look
//! for the program's output. The program runs here instead of a terminal tab (runInTerminal,
//! a program that serves DAP itself). CI runs it for every language (.github/scripts).
//!
//! `cargo run -p graphyne-dap --example dap_check -- <root> <file> <line> <variable> <value> <output>`
//!
//! `line` counts from 1; `value` must appear in the variable's value and in `evaluate`;
//! `output` in what the program printed. Exit code 0 when everything held. Set
//! GRAPHYNE_STATE_DIR: downloaded adapters go there.

use graphyne_dap::{DapClient, DapEvent, Transport, adapters, model};
use serde_json::json;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

struct W(std::thread::Thread);
impl Wake for W {
    fn wake(self: Arc<Self>) {
        self.0.unpark();
    }
}

/// Poll `f` on this thread, at most `limit`.
fn wait<T>(f: impl Future<Output = anyhow::Result<T>>, limit: Duration) -> anyhow::Result<T> {
    let mut f = std::pin::pin!(f);
    let waker = Waker::from(Arc::new(W(std::thread::current())));
    let mut cx = Context::from_waker(&waker);
    let end = Instant::now() + limit;
    loop {
        if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
            return v;
        }
        if Instant::now() > end {
            anyhow::bail!("no answer in {} s", limit.as_secs());
        }
        std::thread::park_timeout(Duration::from_millis(20));
    }
}

const ANSWER: Duration = Duration::from_secs(60);

/// What the program printed, from every process started here.
#[derive(Clone, Default)]
struct Output(Arc<Mutex<String>>);

impl Output {
    fn collect(&self, stream: impl Read + Send + 'static) {
        let out = self.0.clone();
        std::thread::spawn(move || {
            let mut stream = stream;
            let mut buf = [0u8; 4096];
            while let Ok(n) = stream.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                eprint!("{text}");
                out.lock().unwrap().push_str(&text);
            }
        });
    }

    fn push(&self, text: &str) {
        self.0.lock().unwrap().push_str(text);
    }

    fn text(&self) -> String {
        self.0.lock().unwrap().clone()
    }
}

/// Start what the IDE would run in a terminal tab.
fn run_program(args: &[String], cwd: &Path, env: &[(String, String)], output: &Output) -> anyhow::Result<Child> {
    let (program, rest) = args.split_first().ok_or_else(|| anyhow::anyhow!("empty command"))?;
    eprintln!("· runs {}", args.join(" "));
    let mut cmd = Command::new(program);
    cmd.args(rest).current_dir(cwd).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().map_err(|e| anyhow::anyhow!("{program}: {e}"))?;
    output.collect(child.stdout.take().unwrap());
    output.collect(child.stderr.take().unwrap());
    Ok(child)
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a.file_name() == b.file_name(),
    }
}

/// Logs (the adapter's stderr among them) when DAP_CHECK_VERBOSE is set.
struct Log;
impl log::Log for Log {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, r: &log::Record) {
        eprintln!("[{}] {}", r.level(), r.args());
    }
    fn flush(&self) {}
}

fn main() {
    // The JVM and PHP adapters are Graphyne itself (`--dap-bridge`): here, this program.
    if graphyne_dap::bridge::serve_if_asked() {
        return;
    }
    if std::env::var_os("DAP_CHECK_VERBOSE").is_some() {
        let _ = log::set_logger(&Log);
        log::set_max_level(log::LevelFilter::Debug);
    }
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 7 {
        eprintln!("usage: dap_check <root> <file> <line> <variable> <value> <output>");
        std::process::exit(2);
    }
    let mut children = Vec::new();
    let result = check(&a[1..], &mut children);
    for mut c in children {
        let _ = c.kill();
        let _ = c.wait();
    }
    match result {
        Ok(()) => println!("PASS"),
        Err(e) => {
            println!("FAIL: {e:#}");
            std::process::exit(1);
        }
    }
}

fn check(a: &[String], children: &mut Vec<Child>) -> anyhow::Result<()> {
    let root = PathBuf::from(&a[0]);
    let file = PathBuf::from(&a[1]);
    let line: usize = a[2].parse()?;
    let (var, value, expected_output) = (&a[3], &a[4], &a[5]);
    let output = Output::default();

    let started = Instant::now();
    let r = adapters::resolve_with_progress(&file, &root, &|p| eprintln!("· {p}")).map_err(anyhow::Error::msg)?;
    eprintln!("· adapter {} ({}), resolved in {:.1} s", r.name, r.program.display(), started.elapsed().as_secs_f32());
    if matches!(r.transport, Transport::Terminal { .. }) {
        let args: Vec<String> = std::iter::once(r.program.to_string_lossy().to_string()).chain(r.args.iter().cloned()).collect();
        children.push(run_program(&args, &r.cwd, &r.env, &output)?);
    }
    let client = DapClient::spawn(r.name, &r.program, &r.args, &r.env, &r.cwd, r.transport.clone())?;
    wait(client.clone().initialize(r.adapter_id), ANSWER)?;
    let events = client.events();
    let start_launch = |client: &Arc<DapClient>| {
        let launch = client.request("launch", r.launch.clone());
        std::thread::spawn(move || wait(launch, Duration::from_secs(300)).map(|_| ()))
    };
    let mut launch = (!r.launch_after_breakpoints()).then(|| start_launch(&client));

    let mut stops = 0;
    let mut checked_var = false;
    let mut stepped_to = None;
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let ev = match events.recv_timeout(left) {
            Ok(ev) => ev,
            Err(_) => anyhow::bail!("the session didn't end in time (stops so far: {stops})"),
        };
        match ev {
            DapEvent::Initialized => {
                let b = wait(client.request("setBreakpoints", json!({ "source": { "path": file }, "breakpoints": model::source_breakpoints(&[model::BreakpointSpec::at(line - 1)]) })), ANSWER)?;
                eprintln!("· breakpoints {}", b["breakpoints"]);
                if launch.is_none() {
                    launch = Some(start_launch(&client));
                }
                // As in the IDE: an error here doesn't end the session.
                for (command, args) in [("setExceptionBreakpoints", json!({ "filters": [] })), ("configurationDone", json!({}))] {
                    if let Err(e) = wait(client.request(command, args), ANSWER) {
                        eprintln!("· {e:#} (ignored, as in the IDE)");
                    }
                }
            }
            DapEvent::RunInTerminal { request_seq, cwd, args, env, .. } => {
                let cwd = cwd.filter(|c| !c.is_empty()).map(PathBuf::from).unwrap_or_else(|| r.cwd.clone());
                children.push(run_program(&args, &cwd, &env, &output)?);
                client.respond(request_seq, "runInTerminal", true, json!({}));
            }
            DapEvent::Stopped { reason, thread_id, .. } if (reason == "entry" && stops == 0) || reason == "exit" => {
                // Dart pauses each isolate at its start and end and resumes it itself.
                eprintln!("· stopped ({reason}) on thread {thread_id:?}: left to the adapter");
            }
            DapEvent::Stopped { reason, thread_id, .. } => {
                stops += 1;
                let tid = match thread_id {
                    Some(t) => t,
                    None => model::parse_threads(&wait(client.request("threads", json!({})), ANSWER)?).first().map(|t| t.id).unwrap_or(1),
                };
                let frames = model::parse_stack(&wait(client.request("stackTrace", json!({ "threadId": tid, "startFrame": 0, "levels": 20 })), ANSWER)?);
                let top = frames.first().ok_or_else(|| anyhow::anyhow!("stopped ({reason}) with no frames"))?;
                let at = top.line + 1;
                eprintln!("· stopped ({reason}) at {}:{at} in {}", top.path.as_ref().map(|p| p.display().to_string()).unwrap_or_default(), top.name);
                match stops {
                    1 => {
                        anyhow::ensure!(at == line, "first stop at line {at}, the breakpoint is on {line} ({reason})");
                        anyhow::ensure!(top.path.as_deref().is_some_and(|p| same_file(p, &file)), "first stop in {:?}, not {}", top.path, file.display());
                        let scopes = model::parse_scopes(&wait(client.request("scopes", json!({ "frameId": top.id })), ANSWER)?);
                        let mut seen = Vec::new();
                        for scope in scopes.iter().filter(|s| !s.expensive) {
                            let vars = model::parse_variables(&wait(client.request("variables", json!({ "variablesReference": scope.reference })), ANSWER)?);
                            eprintln!("· {}: {}", scope.name, vars.iter().map(|v| format!("{}={}", v.name, v.value)).collect::<Vec<_>>().join(", "));
                            seen.extend(vars);
                        }
                        let found = seen.iter().find(|v| v.name == *var || v.name == format!("${var}")).ok_or_else(|| anyhow::anyhow!("no variable {var} in the frame's scopes"))?;
                        anyhow::ensure!(found.value.contains(value.as_str()), "{var} = {}, expected {value}", found.value);
                        // As shown in the scopes (PHP: `$total`).
                        let name = found.name.clone();
                        let ev = wait(client.request("evaluate", json!({ "expression": name, "frameId": top.id, "context": "watch" })), ANSWER)?;
                        let shown = ev["result"].as_str().unwrap_or_default();
                        eprintln!("· evaluate {name} → {shown}");
                        anyhow::ensure!(shown.contains(value.as_str()), "evaluate {name} gave {shown}, expected {value}");
                        checked_var = true;
                        wait(client.request("next", json!({ "threadId": tid })), ANSWER)?;
                    }
                    // Dart stops again on the same line (its print and the interpolation).
                    2..=3 if at == line => {
                        wait(client.request("next", json!({ "threadId": tid })), ANSWER)?;
                    }
                    2..=4 => {
                        stepped_to = Some(at);
                        anyhow::ensure!(at != line && top.path.as_deref().is_some_and(|p| same_file(p, &file)), "a step from line {line} stopped at {:?}:{at}", top.path);
                        wait(client.request("continue", json!({ "threadId": tid })), ANSWER)?;
                    }
                    _ => anyhow::bail!("unexpected stop #{stops} ({reason}) at line {at}"),
                }
            }
            DapEvent::Output { category, text } => {
                if category != "telemetry" {
                    eprint!("[{category}] {text}");
                    output.push(&text);
                }
            }
            DapEvent::Exited { code } => eprintln!("· exited with {code}"),
            DapEvent::Terminated | DapEvent::AdapterExited => {
                eprintln!("· {ev:?}");
                break;
            }
            DapEvent::Continued { .. } | DapEvent::Thread { .. } | DapEvent::Breakpoint { .. } => {}
        }
    }
    if let Some(Ok(Err(e))) = launch.map(|l| l.join()) {
        eprintln!("· launch: {e:#}");
    }
    let _ = wait(client.request("disconnect", json!({ "terminateDebuggee": true })), Duration::from_secs(5));
    // The last output can arrive after the session's end.
    let end = Instant::now() + Duration::from_secs(5);
    while !output.text().contains(expected_output.as_str()) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    client.kill();
    anyhow::ensure!(checked_var, "never stopped at the breakpoint");
    anyhow::ensure!(stepped_to.is_some(), "the step didn't stop");
    if !output.text().contains(expected_output.as_str()) {
        // CodeLLDB on Windows puts the program on a console of its own (its launcher needs a
        // real terminal, as in the IDE's terminal tab); here there is only a pipe.
        anyhow::ensure!(std::env::var_os("DAP_CHECK_OUTPUT_OPTIONAL").is_some(), "the program's output has no {expected_output:?}");
        eprintln!("· the program's output wasn't checked (it needs a real terminal here)");
    }
    eprintln!("· done in {:.1} s", started.elapsed().as_secs_f32());
    Ok(())
}
