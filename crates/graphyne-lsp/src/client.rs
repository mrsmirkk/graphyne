//! JSON-RPC 2.0 language-server client over stdio.

use crate::convert::{path_to_uri, uri_to_path};
use crate::model::{Diag, parse_diagnostics, parse_workspace_edit, FileEdits};
use anyhow::{Context, Result, anyhow};
use parking_lot::{Mutex, RwLock};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProgressKind {
    Begin,
    Report,
    End,
}

/// Everything the server pushes to us.
#[derive(Debug)]
pub enum ServerEvent {
    Diagnostics { path: PathBuf, version: Option<i64>, diagnostics: Vec<Diag> },
    Progress { token: String, kind: ProgressKind, title: Option<String>, message: Option<String>, percentage: Option<u32> },
    /// `window/showMessage` (1 = error … 4 = log).
    Message { level: u8, text: String },
    /// `workspace/applyEdit`: apply, then answer with [`LspClient::respond`].
    ApplyEdit { id: Value, edits: Vec<FileEdits> },
    Exited,
}

type Pending = Arc<Mutex<HashMap<i64, flume::Sender<Result<Value, RpcError>>>>>;

/// JSON-RPC `MethodNotFound`.
const METHOD_NOT_FOUND: i64 = -32601;

/// A request's error answer.
#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

pub struct LspClient {
    pub name: String,
    pub root: PathBuf,
    tx: flume::Sender<Value>,
    pending: Pending,
    next_id: Arc<AtomicI64>,
    caps: RwLock<Value>,
    pull: Arc<Pull>,
    init_options: Option<Value>,
    events: flume::Receiver<ServerEvent>,
    child: Mutex<Option<Child>>,
    alive: Arc<AtomicBool>,
}

/// `GRAPHYNE_LSP_TRACE=1`: every message to and from language servers on stderr.
fn trace_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("GRAPHYNE_LSP_TRACE").is_some())
}

fn read_message(reader: &mut impl BufRead) -> Result<Option<Value>> {
    let mut content_length: Option<usize> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(None);
        }
        let line = line.trim_end();
        if line.is_empty() {
            if content_length.is_some() {
                break;
            }
            continue;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            content_length = Some(v.trim().parse().context("bad Content-Length")?);
        }
    }
    let mut body = vec![0u8; content_length.unwrap_or(0)];
    reader.read_exact(&mut body)?;
    Ok(Some(serde_json::from_slice(&body)?))
}

impl LspClient {
    /// Spawn the server process and its I/O threads. Blocking (process creation):
    /// call from a background executor.
    pub fn spawn(name: &str, launch: &crate::servers::Launch, root: &Path) -> Result<Arc<Self>> {
        let program = &launch.program;
        let mut cmd = Command::new(program);
        cmd.args(&launch.args).envs(launch.env.iter().map(|(k, v)| (k, v))).current_dir(root).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        let mut child = cmd.spawn().with_context(|| format!("starting {}", program.display()))?;
        let mut stdin = child.stdin.take().context("no stdin")?;
        let stdout = child.stdout.take().context("no stdout")?;
        let stderr = child.stderr.take().context("no stderr")?;

        let (tx, out_rx) = flume::unbounded::<Value>();
        let (ev_tx, ev_rx) = flume::unbounded::<ServerEvent>();
        let pending: Pending = Arc::default();
        let alive = Arc::new(AtomicBool::new(true));
        let next_id = Arc::new(AtomicI64::new(1));
        let (wake_tx, wake_rx) = flume::unbounded::<Wake>();
        let pull = Arc::new(Pull { open: Mutex::default(), providers: Mutex::default(), inter_file: AtomicBool::new(false), wake: wake_tx });
        let pull_events = ev_tx.clone();

        let label = name.to_string();
        std::thread::Builder::new().name(format!("lsp-{label}-write")).spawn(move || {
            let trace = trace_enabled();
            for msg in out_rx.iter() {
                let Ok(body) = serde_json::to_string(&msg) else { continue };
                if trace {
                    eprintln!("lsp -> {body}");
                }
                if write!(stdin, "Content-Length: {}\r\n\r\n{}", body.len(), body).and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        })?;

        let label = name.to_string();
        std::thread::Builder::new().name(format!("lsp-{label}-stderr")).spawn(move || {
            let trace = trace_enabled();
            for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                if trace {
                    eprintln!("lsp stderr [{label}] {line}");
                }
                log::debug!("[{label}] {line}");
            }
        })?;

        {
            let label = name.to_string();
            let pending = pending.clone();
            let alive = alive.clone();
            let reply_tx = tx.clone();
            let root = root.to_path_buf();
            let pull = pull.clone();
            std::thread::Builder::new().name(format!("lsp-{label}-read")).spawn(move || {
                let mut reader = BufReader::new(stdout);
                loop {
                    let msg = match read_message(&mut reader) {
                        Ok(Some(m)) => {
                            if trace_enabled() {
                                eprintln!("lsp <- {m}");
                            }
                            m
                        }
                        Ok(None) => break,
                        Err(e) => {
                            log::warn!("[{label}] protocol error: {e:#}");
                            break;
                        }
                    };
                    let method = msg.get("method").and_then(Value::as_str).map(str::to_string);
                    let id = msg.get("id").cloned();
                    match (method, id) {
                        // Response to one of our requests.
                        (None, Some(id)) => {
                            let Some(id) = id.as_i64() else { continue };
                            if let Some(waiter) = pending.lock().remove(&id) {
                                let result = match msg.get("error") {
                                    Some(err) => Err(RpcError { code: err["code"].as_i64().unwrap_or(0), message: err.get("message").and_then(Value::as_str).unwrap_or("request failed").to_string() }),
                                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                                };
                                let _ = waiter.send(result);
                            }
                        }
                        // Server → client request: we must always answer.
                        (Some(method), Some(id)) => {
                            let params = msg.get("params").cloned().unwrap_or(Value::Null);
                            let result = match method.as_str() {
                                "workspace/configuration" => {
                                    // Python servers ask for section "python": point them at the project's interpreter.
                                    let items = params.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                                    let venv = graphyne_core::python_env::interpreter(&root);
                                    Some(Value::Array(
                                        items
                                            .iter()
                                            .map(|item| match (item.get("section").and_then(Value::as_str), &venv) {
                                                // The interpreter, and problems of every file of the project (not
                                                // only the open ones): pyright reads `python.analysis` from here.
                                                (Some("python"), python) => {
                                                    let mut v = json!({ "analysis": { "diagnosticMode": "workspace" } });
                                                    if let Some(python) = python {
                                                        v["pythonPath"] = json!(python);
                                                    }
                                                    v
                                                }
                                                (Some("python.analysis"), _) => json!({ "diagnosticMode": "workspace" }),
                                                // vscode-css-language-server reads `lint` from it and fails on null.
                                                (Some("css" | "scss" | "less"), _) => json!({}),
                                                // taplo (TOML) can't read SchemaStore's current catalog (0.10.0:
                                                // "data did not match any variant of untagged enum SchemaCatalog")
                                                // and is left without schemas: name the common files' schemas.
                                                (Some("evenBetterToml"), _) => crate::servers::taplo_settings(),
                                                _ => Value::Null,
                                            })
                                            .collect(),
                                    ))
                                }
                                "workspace/workspaceFolders" => Some(json!([{ "uri": path_to_uri(&root), "name": crate::convert::path_key(&root) }])),
                                // Roslyn says only now that it answers `textDocument/diagnostic`.
                                "client/registerCapability" => {
                                    for r in params["registrations"].as_array().into_iter().flatten().filter(|r| r["method"] == "textDocument/diagnostic") {
                                        pull.add(&r["registerOptions"]);
                                    }
                                    Some(Value::Null)
                                }
                                "workspace/diagnostic/refresh" => {
                                    pull.wake(Wake::All);
                                    Some(Value::Null)
                                }
                                "workspace/applyEdit" => {
                                    let edits = parse_workspace_edit(params.get("edit").unwrap_or(&Value::Null));
                                    let _ = ev_tx.send(ServerEvent::ApplyEdit { id: id.clone(), edits });
                                    None // answered by the UI via `respond`
                                }
                                _ => Some(Value::Null),
                            };
                            if let Some(result) = result {
                                let _ = reply_tx.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
                            }
                        }
                        // Notification.
                        (Some(method), None) => {
                            let params = msg.get("params").cloned().unwrap_or(Value::Null);
                            match method.as_str() {
                                "textDocument/publishDiagnostics" => {
                                    if let Some((uri, version, diagnostics)) = parse_diagnostics(&params) {
                                        if let Some(path) = uri_to_path(&uri) {
                                            let _ = ev_tx.send(ServerEvent::Diagnostics { path, version, diagnostics });
                                        }
                                    }
                                }
                                "$/progress" => {
                                    let token = match &params["token"] {
                                        Value::String(s) => s.clone(),
                                        other => other.to_string(),
                                    };
                                    let v = &params["value"];
                                    let kind = match v["kind"].as_str() {
                                        Some("begin") => ProgressKind::Begin,
                                        Some("end") => ProgressKind::End,
                                        _ => ProgressKind::Report,
                                    };
                                    let _ = ev_tx.send(ServerEvent::Progress {
                                        token,
                                        kind,
                                        title: v["title"].as_str().map(str::to_string),
                                        message: v["message"].as_str().map(str::to_string),
                                        percentage: v["percentage"].as_u64().map(|p| p as u32),
                                    });
                                }
                                "window/showMessage" => {
                                    let _ = ev_tx.send(ServerEvent::Message {
                                        level: params["type"].as_u64().unwrap_or(3) as u8,
                                        text: params["message"].as_str().unwrap_or_default().to_string(),
                                    });
                                }
                                "window/logMessage" => log::debug!("[{label}] {}", params["message"].as_str().unwrap_or_default()),
                                _ => {}
                            }
                        }
                        (None, None) => {}
                    }
                }
                alive.store(false, Ordering::SeqCst);
                for (_, waiter) in pending.lock().drain() {
                    let _ = waiter.send(Err(RpcError { code: 0, message: "language server exited".into() }));
                }
                let _ = pull.wake.send(Wake::Stop);
                let _ = ev_tx.send(ServerEvent::Exited);
            })?;
        }

        {
            let (pull, pending, tx, next_id, alive) = (pull.clone(), pending.clone(), tx.clone(), next_id.clone(), alive.clone());
            std::thread::Builder::new().name(format!("lsp-{name}-pull")).spawn(move || pull_loop(&pull, &wake_rx, &pending, &tx, &next_id, &alive, &pull_events))?;
        }

        Ok(Arc::new(Self {
            name: name.to_string(),
            root: root.to_path_buf(),
            tx,
            pending,
            next_id,
            caps: RwLock::new(Value::Null),
            pull,
            init_options: launch.init_options.clone(),
            events: ev_rx,
            child: Mutex::new(Some(child)),
            alive,
        }))
    }

    pub fn events(&self) -> flume::Receiver<ServerEvent> {
        self.events.clone()
    }

    pub fn is_alive(&self) -> bool {
        self.alive.load(Ordering::SeqCst)
    }

    /// Send a request; the returned future resolves on any executor.
    pub fn request(&self, method: &str, params: Value) -> impl Future<Output = Result<Value>> + Send + 'static {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (stx, srx) = flume::bounded(1);
        self.pending.lock().insert(id, stx);
        let sent = self.tx.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).is_ok();
        let method = method.to_string();
        // Dropped before the answer (a newer completion replaced it, the editor closed): the
        // server is told to stop working on it.
        let guard = CancelOnDrop { id, tx: self.tx.clone(), pending: self.pending.clone(), armed: sent };
        async move {
            // The whole guard (a closure would capture only `guard.armed`).
            let mut guard = guard;
            if !sent {
                return Err(anyhow!("language server is not running"));
            }
            let answer = srx.recv_async().await;
            guard.armed = false;
            match answer {
                Ok(Ok(v)) => Ok(v),
                Ok(Err(e)) => Err(anyhow!("{method}: {e}")),
                Err(_) => Err(anyhow!("{method}: no response")),
            }
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.pull.document(method, &params);
        let _ = self.tx.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn respond(&self, id: Value, result: Value) {
        let _ = self.tx.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    /// `initialize` + `initialized` handshake.
    pub async fn initialize(self: Arc<Self>) -> Result<()> {
        let root_uri = path_to_uri(&self.root);
        let name = self.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let mut params = json!({
            "processId": std::process::id(),
            "clientInfo": { "name": "Graphyne", "version": env!("CARGO_PKG_VERSION") },
            "rootUri": root_uri,
            "rootPath": self.root.to_string_lossy(),
            "workspaceFolders": [{ "uri": root_uri, "name": name }],
            "capabilities": client_capabilities(&self.name),
        });
        if let Some(options) = &self.init_options {
            params["initializationOptions"] = options.clone();
        }
        let result = self.request("initialize", params).await?;
        let caps = result.get("capabilities").cloned().unwrap_or(Value::Null);
        if let Some(provider) = caps.get("diagnosticProvider").filter(|p| p.is_object()) {
            self.pull.add(provider);
        }
        *self.caps.write() = caps;
        self.notify("initialized", json!({}));
        Ok(())
    }

    pub fn capabilities(&self) -> Value {
        self.caps.read().clone()
    }

    fn cap(&self, path: &[&str]) -> Value {
        let caps = self.caps.read();
        let mut v = &*caps;
        for p in path {
            v = &v[*p];
        }
        v.clone()
    }

    /// A provider is advertised if present and not `false`.
    pub fn supports(&self, provider: &str) -> bool {
        !matches!(self.cap(&[provider]), Value::Null | Value::Bool(false))
    }

    fn string_list(&self, path: &[&str]) -> Vec<String> {
        self.cap(path).as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
    }

    pub fn completion_triggers(&self) -> Vec<String> {
        self.string_list(&["completionProvider", "triggerCharacters"])
    }

    pub fn signature_triggers(&self) -> Vec<String> {
        let mut v = self.string_list(&["signatureHelpProvider", "triggerCharacters"]);
        v.extend(self.string_list(&["signatureHelpProvider", "retriggerCharacters"]));
        v
    }

    pub fn completion_resolve(&self) -> bool {
        self.cap(&["completionProvider", "resolveProvider"]).as_bool().unwrap_or(false)
    }

    pub fn code_action_resolve(&self) -> bool {
        self.cap(&["codeActionProvider", "resolveProvider"]).as_bool().unwrap_or(false)
    }

    /// Full (1) or incremental (2) document sync.
    pub fn sync_kind(&self) -> u64 {
        match self.cap(&["textDocumentSync"]) {
            Value::Number(n) => n.as_u64().unwrap_or(1),
            v => v["change"].as_u64().unwrap_or(1),
        }
    }

    /// Graceful shutdown (fire and forget); the process is killed on drop anyway.
    pub fn shutdown(&self) {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let _ = self.tx.send(json!({ "jsonrpc": "2.0", "id": id, "method": "shutdown", "params": Value::Null }));
        self.notify("exit", Value::Null);
    }
}

/// Pull diagnostics: servers that report problems only when asked (`textDocument/diagnostic`:
/// TypeScript 7, Roslyn) are asked about every open document after it opens or changes; the
/// answers arrive as [`ServerEvent::Diagnostics`], like pushed ones.
struct Pull {
    /// Documents the server was told are open: URI and language.
    open: Mutex<Vec<(String, String)>>,
    /// What to ask: one provider, or several by `identifier` (Roslyn: syntax, compiler,
    /// analyzers…), each answering for part of the problems. Empty: the server pushes them.
    providers: Mutex<Vec<Provider>>,
    /// A change in one file can change other files' problems: ask about all open ones.
    inter_file: AtomicBool,
    wake: flume::Sender<Wake>,
}

#[derive(Clone, Debug, PartialEq)]
struct Provider {
    identifier: Option<String>,
    /// Languages it answers for; `None`: every document.
    languages: Option<Vec<String>>,
}

impl Provider {
    /// From `diagnosticProvider` or a registration's `registerOptions`.
    fn from_options(options: &Value) -> Self {
        let languages = options["documentSelector"].as_array().and_then(|filters| filters.iter().map(|f| f["language"].as_str().map(str::to_string)).collect::<Option<Vec<_>>>());
        Provider { identifier: options["identifier"].as_str().map(str::to_string), languages }
    }

    fn serves(&self, language: &str) -> bool {
        self.languages.as_ref().is_none_or(|l| l.iter().any(|x| x == language))
    }
}

enum Wake {
    Document(String),
    /// Every open document.
    All,
    /// The server exited.
    Stop,
}

impl Pull {
    fn add(&self, options: &Value) {
        self.inter_file.fetch_or(options["interFileDependencies"].as_bool().unwrap_or(false), Ordering::SeqCst);
        self.providers.lock().push(Provider::from_options(options));
        self.wake(Wake::All);
    }

    fn document(&self, method: &str, params: &Value) {
        let Some(uri) = params["textDocument"]["uri"].as_str().map(str::to_string) else { return };
        match method {
            "textDocument/didOpen" => {
                let language = params["textDocument"]["languageId"].as_str().unwrap_or_default().to_string();
                self.open.lock().push((uri.clone(), language));
                self.wake(Wake::Document(uri));
            }
            "textDocument/didChange" | "textDocument/didSave" => {
                let all = self.inter_file.load(Ordering::SeqCst);
                self.wake(if all { Wake::All } else { Wake::Document(uri) });
            }
            "textDocument/didClose" => self.open.lock().retain(|(u, _)| *u != uri),
            _ => {}
        }
    }

    fn wake(&self, wake: Wake) {
        if !self.providers.lock().is_empty() {
            let _ = self.wake.send(wake);
        }
    }
}

/// Wait for a reason to ask, let typing settle, then ask about each document in turn. Ends
/// when the server exits (the events channel then closes, and the client can go).
#[allow(clippy::too_many_arguments)]
fn pull_loop(pull: &Pull, wake: &flume::Receiver<Wake>, pending: &Pending, tx: &flume::Sender<Value>, next_id: &AtomicI64, alive: &AtomicBool, events: &flume::Sender<ServerEvent>) {
    while let Ok(first) = wake.recv() {
        if !matches!(first, Wake::Stop) {
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        let mut all = false;
        let mut asked: Vec<String> = Vec::new();
        for w in std::iter::once(first).chain(wake.try_iter()) {
            match w {
                Wake::Stop => return,
                Wake::All => all = true,
                Wake::Document(u) if !asked.contains(&u) => asked.push(u),
                Wake::Document(_) => {}
            }
        }
        let open = pull.open.lock().clone();
        let docs: Vec<(String, String)> = open.into_iter().filter(|(u, _)| all || asked.contains(u)).collect();
        for (uri, language) in docs {
            let providers: Vec<Provider> = pull.providers.lock().iter().filter(|p| p.serves(&language)).cloned().collect();
            let mut found: Vec<(PathBuf, Vec<Diag>)> = Vec::new();
            let mut answered = false;
            for provider in providers {
                if !alive.load(Ordering::SeqCst) {
                    return;
                }
                let id = next_id.fetch_add(1, Ordering::SeqCst);
                let (stx, srx) = flume::bounded(1);
                pending.lock().insert(id, stx);
                let mut params = json!({ "textDocument": { "uri": uri } });
                if let Some(identifier) = &provider.identifier {
                    params["identifier"] = json!(identifier);
                }
                if tx.send(json!({ "jsonrpc": "2.0", "id": id, "method": "textDocument/diagnostic", "params": params })).is_err() {
                    return;
                }
                match srx.recv_timeout(std::time::Duration::from_secs(60)) {
                    Ok(Ok(report)) => {
                        answered = true;
                        for (path, diagnostics) in pulled_diagnostics(&uri, &report) {
                            match found.iter_mut().find(|(p, _)| *p == path) {
                                Some((_, all)) => all.extend(diagnostics),
                                None => found.push((path, diagnostics)),
                            }
                        }
                    }
                    // Declared but not answered (vscode-css-language-server does so when the
                    // client doesn't say it asks): it pushes instead, so stop asking.
                    Ok(Err(e)) if e.code == METHOD_NOT_FOUND => {
                        pull.providers.lock().retain(|p| *p != provider);
                    }
                    Ok(Err(e)) => log::debug!("textDocument/diagnostic {uri}: {e}"),
                    Err(_) => {
                        pending.lock().remove(&id);
                    }
                }
            }
            if answered {
                for (path, diagnostics) in found {
                    let _ = events.send(ServerEvent::Diagnostics { path, version: None, diagnostics });
                }
            }
        }
    }
}

/// A `DocumentDiagnosticReport` → problems per file (the document's own, plus any related
/// documents the server reported in full). `unchanged` reports carry none.
fn pulled_diagnostics(uri: &str, report: &Value) -> Vec<(PathBuf, Vec<Diag>)> {
    let mut out = Vec::new();
    let mut add = |uri: &str, report: &Value| {
        if report["kind"] != "full" {
            return;
        }
        let params = json!({ "uri": uri, "diagnostics": report["items"] });
        if let (Some((_, _, diagnostics)), Some(path)) = (parse_diagnostics(&params), uri_to_path(uri)) {
            out.push((path, diagnostics));
        }
    };
    add(uri, report);
    if let Some(related) = report["relatedDocuments"].as_object() {
        for (uri, report) in related {
            add(uri, report);
        }
    }
    out
}

struct CancelOnDrop {
    id: i64,
    tx: flume::Sender<Value>,
    pending: Pending,
    armed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed && self.pending.lock().remove(&self.id).is_some() {
            let _ = self.tx.send(json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": self.id } }));
        }
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.lock().take() {
            let _ = child.kill();
        }
    }
}

fn client_capabilities(server: &str) -> Value {
    let mut caps = json!({
        "general": { "positionEncodings": ["utf-16"] },
        // rust-analyzer: code-action edits may carry `$0` / `${0:name}` caret markers.
        "experimental": { "snippetTextEdit": true },
        "window": { "workDoneProgress": true, "showMessage": {} },
        "workspace": {
            "configuration": true,
            "workspaceFolders": true,
            "applyEdit": true,
            "workspaceEdit": { "documentChanges": true },
            "didChangeWatchedFiles": { "dynamicRegistration": false },
            // A pulling server says when to ask again (Roslyn: once the project has loaded).
            "diagnostics": { "refreshSupport": true }
        },
        "textDocument": {
            "synchronization": { "didSave": true, "willSave": false, "dynamicRegistration": false },
            "completion": {
                "contextSupport": true,
                "completionItem": {
                    "snippetSupport": true,
                    "labelDetailsSupport": true,
                    "documentationFormat": ["markdown", "plaintext"],
                    "resolveSupport": { "properties": ["documentation", "detail", "additionalTextEdits"] },
                    "insertReplaceSupport": false,
                    "deprecatedSupport": true
                },
                "completionItemKind": { "valueSet": (1..=25).collect::<Vec<u32>>() }
            },
            "hover": { "contentFormat": ["markdown", "plaintext"] },
            "signatureHelp": {
                "contextSupport": true,
                "signatureInformation": {
                    "documentationFormat": ["markdown", "plaintext"],
                    "parameterInformation": { "labelOffsetSupport": true },
                    "activeParameterSupport": true
                }
            },
            "definition": { "linkSupport": true },
            "declaration": { "linkSupport": true },
            "references": {},
            "publishDiagnostics": { "relatedInformation": false, "versionSupport": true, "codeDescriptionSupport": true, "dataSupport": true },
            "inlayHint": { "dynamicRegistration": false },
            "codeAction": {
                "codeActionLiteralSupport": {
                    "codeActionKind": { "valueSet": ["", "quickfix", "refactor", "refactor.extract", "refactor.inline", "refactor.rewrite", "source", "source.organizeImports", "source.fixAll"] }
                },
                "isPreferredSupport": true,
                "disabledSupport": true,
                "dataSupport": true,
                "resolveSupport": { "properties": ["edit"] }
            }
        }
    });
    if crate::servers::asks_for_diagnostics(server) {
        caps["textDocument"]["diagnostic"] = json!({ "dynamicRegistration": true, "relatedDocumentSupport": false });
    }
    caps
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pulled_reports_become_diagnostics() {
        let uri = if cfg!(windows) { "file:///C:/p/app.ts" } else { "file:///p/app.ts" };
        let other = if cfg!(windows) { "file:///C:/p/lib.ts" } else { "file:///p/lib.ts" };
        let item = json!({ "range": { "start": { "line": 4, "character": 6 }, "end": { "line": 4, "character": 12 } }, "message": "Type 'number' is not assignable to type 'string'.", "severity": 1 });
        let report = json!({ "kind": "full", "items": [item], "relatedDocuments": { other: { "kind": "full", "items": [] } } });
        let got = pulled_diagnostics(uri, &report);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, uri_to_path(uri).unwrap());
        assert_eq!(got[0].1[0].message, "Type 'number' is not assignable to type 'string'.");
        assert!(got[1].1.is_empty(), "a related document reported clean is cleared");
        // Nothing new: the problems shown stay.
        assert!(pulled_diagnostics(uri, &json!({ "kind": "unchanged", "resultId": "1" })).is_empty());
    }

    #[test]
    fn providers_answer_for_their_languages() {
        // Roslyn's Razor provider, and its C# ones without a selector.
        let razor = Provider::from_options(&json!({ "identifier": "razor", "documentSelector": [{ "language": "aspnetcorerazor", "pattern": "**/*.razor" }] }));
        assert!(razor.serves("aspnetcorerazor") && !razor.serves("csharp"));
        let syntax = Provider::from_options(&json!({ "identifier": "syntax", "interFileDependencies": true }));
        assert_eq!(syntax.identifier.as_deref(), Some("syntax"));
        assert!(syntax.serves("csharp"));
    }

    #[test]
    fn only_roslyn_is_told_problems_are_asked_for() {
        assert_eq!(client_capabilities("roslyn-ls")["textDocument"]["diagnostic"]["dynamicRegistration"], true);
        assert!(client_capabilities("pyright")["textDocument"].get("diagnostic").is_none());
    }
}
