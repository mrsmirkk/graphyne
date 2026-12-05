//! HTTP client: requests written in `.http` / `.rest` files (the format of JetBrains' HTTP
//! Client and VS Code's REST Client), sent with the system's curl.
//!
//! ```text
//! @host = https://api.example.com
//!
//! ### Users
//! GET {{host}}/users?page=1
//! Accept: application/json
//!
//! ### Create one
//! POST {{host}}/users
//! Content-Type: application/json
//!
//! {"name": "Ann", "token": "{{token}}"}
//! ```
//!
//! `{{name}}` comes from `@name = value` lines of the file, else from the chosen environment
//! of `http-client.env.json` / `http-client.private.env.json` (next to the file or in a folder
//! above it, up to the project), else from their `$shared` one. `{{$uuid}}`, `{{$timestamp}}`,
//! `{{$isoTimestamp}}`, `{{$randomInt}}` and `{{$env.NAME}}` are made up on the spot.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

const METHODS: &[&str] = &["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT"];
pub const ENV_FILE: &str = "http-client.env.json";
pub const PRIVATE_ENV_FILE: &str = "http-client.private.env.json";

pub fn is_http_file(path: &Path) -> bool {
    matches!(path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("http" | "rest"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    /// From `### Name` or `# @name Name`.
    pub name: Option<String>,
    /// The request line (0-based): where its ▶ goes.
    pub line: usize,
    /// The lines of its block, `###` to `###`.
    pub block: Range<usize>,
    pub method: String,
    /// As written: `{{variables}}` aren't filled in yet.
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// The body's lines; a `< path` line stands for that file's contents.
    pub body: Vec<String>,
    /// `# @no-redirect`: show a redirect instead of following it.
    pub no_redirect: bool,
}

impl Request {
    /// "GET /users" or the request's name.
    pub fn title(&self) -> String {
        match &self.name {
            Some(n) => n.clone(),
            None => format!("{} {}", self.method, self.url),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct HttpFile {
    pub requests: Vec<Request>,
    /// `@name = value` lines, in order.
    pub variables: Vec<(String, String)>,
}

impl HttpFile {
    /// The request whose block has `line` (0-based) in it.
    pub fn at_line(&self, line: usize) -> Option<&Request> {
        self.requests.iter().find(|r| r.block.contains(&line))
    }
}

fn is_comment(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('#') || t.starts_with("//")
}

/// `@name = value` (not `@name` alone: that's a directive in a comment).
fn variable_line(line: &str) -> Option<(String, String)> {
    let rest = line.trim().strip_prefix('@')?;
    let (name, value) = rest.split_once('=')?;
    let name = name.trim();
    (!name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-' || c == '.')).then(|| (name.to_string(), value.trim().to_string()))
}

/// "GET url", "url" (a GET), with an optional trailing "HTTP/1.1".
fn request_line(line: &str) -> Option<(String, String)> {
    let t = line.trim();
    if t.is_empty() {
        return None;
    }
    let (first, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
    let (method, url) = if METHODS.contains(&first.to_ascii_uppercase().as_str()) && !rest.trim().is_empty() {
        (first.to_ascii_uppercase(), rest.trim())
    } else {
        ("GET".to_string(), t)
    };
    let url = match url.rsplit_once(char::is_whitespace) {
        Some((u, v)) if v.starts_with("HTTP/") => u.trim(),
        _ => url,
    };
    Some((method, url.to_string()))
}

/// What a line of a `.http` file is, by the rules [`parse`] reads requests with: the editor
/// colours lines and offers completions by it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Blank,
    /// `### Name`: a new request starts.
    Separator,
    /// `# …` / `// …`, maybe a directive (`# @name create`).
    Comment,
    /// `@name = value`
    Variable,
    /// `GET {{host}}/users HTTP/1.1`
    Request,
    /// `    ?page=1` / `    &size=10` right under the request line.
    Query,
    Header,
    /// A line of the body; `json` when the body is JSON (by its Content-Type, or because it
    /// starts with `{` or `[`).
    Body { json: bool },
    /// `< ./data.json`: the body comes from that file.
    BodyFile,
    /// `> {% … %}`, `>> file`, `<> response.json` and what follows them: Graphyne doesn't
    /// run response handlers.
    Handler,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Stage {
    #[default]
    Before,
    Headers,
    Body,
    Handler,
}

/// Tells the lines of a `.http` file apart, one after another, from the start of the file or
/// from any `###` line.
#[derive(Clone, Debug, Default)]
pub struct Classifier {
    stage: Stage,
    /// Right after the request line: indented `?` / `&` lines still belong to its URL.
    query: bool,
    json: bool,
    body_started: bool,
}

impl Classifier {
    pub fn next(&mut self, line: &str) -> LineKind {
        let t = line.trim();
        if line.trim_start().starts_with("###") {
            *self = Self::default();
            return LineKind::Separator;
        }
        match self.stage {
            Stage::Before => {
                if t.is_empty() {
                    LineKind::Blank
                } else if is_comment(line) {
                    LineKind::Comment
                } else if variable_line(line).is_some() {
                    LineKind::Variable
                } else {
                    *self = Self { stage: Stage::Headers, query: true, ..Self::default() };
                    LineKind::Request
                }
            }
            Stage::Headers => {
                let query = std::mem::take(&mut self.query);
                if query && (line.starts_with(' ') || line.starts_with('\t')) && matches!(t.chars().next(), Some('?' | '&')) {
                    self.query = true;
                    LineKind::Query
                } else if t.is_empty() {
                    self.stage = Stage::Body;
                    LineKind::Blank
                } else if is_comment(line) {
                    LineKind::Comment
                } else {
                    if let Some((k, v)) = t.split_once(':')
                        && k.trim().eq_ignore_ascii_case("content-type")
                    {
                        self.json = v.to_ascii_lowercase().contains("json");
                    }
                    LineKind::Header
                }
            }
            Stage::Body => {
                if line.starts_with('>') || line.starts_with("<>") {
                    self.stage = Stage::Handler;
                    LineKind::Handler
                } else if line.starts_with("< ") {
                    LineKind::BodyFile
                } else if t.is_empty() {
                    LineKind::Blank
                } else {
                    if !self.body_started && (t.starts_with('{') || t.starts_with('[')) {
                        self.json = true;
                    }
                    self.body_started = true;
                    LineKind::Body { json: self.json }
                }
            }
            Stage::Handler if t.is_empty() => LineKind::Blank,
            Stage::Handler => LineKind::Handler,
        }
    }
}

/// The `{{…}}` in a line: byte ranges of the whole `{{name}}`, and the name.
pub fn variable_uses(line: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find("{{").map(|i| from + i) {
        let Some(close) = line[open + 2..].find("}}").map(|i| open + 2 + i) else { break };
        out.push((open..close + 2, line[open + 2..close].trim()));
        from = close + 2;
    }
    out
}

/// The requests of a `.http` file.
pub fn parse(text: &str) -> HttpFile {
    let lines: Vec<&str> = text.lines().collect();
    let mut file = HttpFile::default();
    // Blocks: from a `###` line (or the start) to the next one.
    let mut starts: Vec<(usize, Option<String>)> = vec![(0, None)];
    for (i, l) in lines.iter().enumerate() {
        if let Some(name) = l.trim_start().strip_prefix("###") {
            let name = name.trim();
            starts.push((i, (!name.is_empty()).then(|| name.to_string())));
        }
    }
    for (k, (start, name)) in starts.iter().enumerate() {
        let end = starts.get(k + 1).map(|s| s.0).unwrap_or(lines.len());
        let first = if k == 0 { *start } else { start + 1 };
        let mut name = name.clone();
        let mut no_redirect = false;
        let mut i = first;
        // Before the request line: blank lines, comments (with directives), variables.
        let mut found = None;
        while i < end {
            let l = lines[i];
            if l.trim().is_empty() {
            } else if is_comment(l) {
                let t = l.trim_start().trim_start_matches(['#', '/']).trim();
                if let Some(n) = t.strip_prefix("@name") {
                    let n = n.trim().trim_start_matches('=').trim();
                    if !n.is_empty() {
                        name = Some(n.to_string());
                    }
                } else if t.starts_with("@no-redirect") {
                    no_redirect = true;
                }
            } else if let Some(v) = variable_line(l) {
                file.variables.push(v);
            } else {
                found = request_line(l);
                break;
            }
            i += 1;
        }
        let Some((method, mut url)) = found else { continue };
        let line = i;
        i += 1;
        // A long query over several lines: "    ?page=1" / "    &size=10".
        while i < end && (lines[i].starts_with(' ') || lines[i].starts_with('\t')) && matches!(lines[i].trim_start().chars().next(), Some('?' | '&')) {
            url.push_str(lines[i].trim());
            i += 1;
        }
        let mut headers = Vec::new();
        while i < end && !lines[i].trim().is_empty() {
            let l = lines[i];
            if !is_comment(l)
                && let Some((k, v)) = l.split_once(':')
            {
                headers.push((k.trim().to_string(), v.trim().to_string()));
            }
            i += 1;
        }
        let mut body: Vec<String> = Vec::new();
        for l in lines.iter().take(end).skip(i + 1) {
            // A response handler (`> {% … %}`, `> file.js`) or a redirect to a file (`>> f`)
            // ends the body: Graphyne doesn't run them.
            if l.starts_with('>') || l.starts_with("<>") {
                break;
            }
            body.push(l.to_string());
        }
        while body.last().is_some_and(|l| l.trim().is_empty() || l.trim_start().starts_with("###")) {
            body.pop();
        }
        while body.first().is_some_and(|l| l.trim().is_empty()) {
            body.remove(0);
        }
        file.requests.push(Request { name, line, block: *start..end, method, url, headers, body, no_redirect });
    }
    file
}

/// The environments of `http-client.env.json` and `http-client.private.env.json` (which wins).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Environments {
    /// Where they were found.
    pub dir: Option<PathBuf>,
    /// Sorted, without `$shared`.
    pub names: Vec<String>,
    values: HashMap<String, HashMap<String, String>>,
}

impl Environments {
    /// From the first folder that has an environment file: `start` (the `.http` file's
    /// folder), then the folders above it up to `root`.
    pub fn find(start: &Path, root: &Path) -> Self {
        let mut dir = Some(start);
        while let Some(d) = dir {
            if d.join(ENV_FILE).is_file() || d.join(PRIVATE_ENV_FILE).is_file() {
                return Self::read(d);
            }
            if d == root {
                break;
            }
            dir = d.parent().filter(|p| p.starts_with(root));
        }
        Self::default()
    }

    pub fn read(dir: &Path) -> Self {
        let mut env = Environments { dir: Some(dir.to_path_buf()), ..Default::default() };
        for file in [ENV_FILE, PRIVATE_ENV_FILE] {
            let Ok(text) = std::fs::read_to_string(dir.join(file)) else { continue };
            let Ok(serde_json::Value::Object(map)) = serde_json::from_str::<serde_json::Value>(&text) else { continue };
            for (name, vars) in map {
                let serde_json::Value::Object(vars) = vars else { continue };
                let slot = env.values.entry(name).or_default();
                for (k, v) in vars {
                    let value = match v {
                        serde_json::Value::String(s) => s,
                        serde_json::Value::Number(n) => n.to_string(),
                        serde_json::Value::Bool(b) => b.to_string(),
                        _ => continue,
                    };
                    slot.insert(k, value);
                }
            }
        }
        env.names = env.values.keys().filter(|k| *k != "$shared").cloned().collect();
        env.names.sort();
        env
    }

    fn get(&self, env: Option<&str>, name: &str) -> Option<&str> {
        env.and_then(|e| self.values.get(e)?.get(name)).or_else(|| self.values.get("$shared")?.get(name)).map(String::as_str)
    }

    /// Every variable of every environment, sorted, with the environments that have it
    /// (`$shared` for the ones every environment has).
    pub fn variables(&self) -> Vec<(String, Vec<String>)> {
        let mut out: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        let mut envs: Vec<&String> = self.values.keys().collect();
        envs.sort();
        for env in envs {
            for name in self.values[env].keys() {
                out.entry(name.clone()).or_default().push(env.clone());
            }
        }
        out.into_iter().collect()
    }

    fn defines(&self, name: &str) -> bool {
        self.values.values().any(|vars| vars.contains_key(name))
    }
}

/// A random 64-bit number (std's hasher keys are random per instance).
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.finish()
}

fn uuid_v4() -> String {
    let (a, b) = (random_u64(), random_u64());
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&a.to_le_bytes());
    bytes[8..].copy_from_slice(&b.to_le_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// "2026-12-05T09:30:00Z" for Unix seconds.
fn iso_utc(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// What fills in `{{…}}`.
pub struct Variables<'a> {
    pub file: &'a [(String, String)],
    pub environments: &'a Environments,
    pub environment: Option<&'a str>,
}

impl Variables<'_> {
    fn dynamic(name: &str) -> Option<String> {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        Some(match name {
            "$uuid" | "$random.uuid" | "$guid" => uuid_v4(),
            "$timestamp" => now.to_string(),
            "$isoTimestamp" => iso_utc(now),
            "$randomInt" => (random_u64() % 1000).to_string(),
            _ => {
                let var = name.strip_prefix("$env.").or_else(|| name.strip_prefix("$processEnv").map(str::trim))?;
                std::env::var(var).unwrap_or_default()
            }
        })
    }

    /// `text` with every `{{name}}` filled in.
    pub fn fill(&self, text: &str) -> Result<String, String> {
        self.fill_depth(text, 0)
    }

    fn fill_depth(&self, text: &str, depth: usize) -> Result<String, String> {
        let mut out = String::new();
        let mut rest = text;
        while let Some(open) = rest.find("{{") {
            out.push_str(&rest[..open]);
            let after = &rest[open + 2..];
            let Some(close) = after.find("}}") else {
                out.push_str(&rest[open..]);
                return Ok(out);
            };
            let name = after[..close].trim();
            let value = if name.starts_with('$') {
                Self::dynamic(name).ok_or_else(|| format!("Unknown variable {{{{{name}}}}}"))?
            } else if let Some((_, v)) = self.file.iter().rev().find(|(k, _)| k == name) {
                // A file variable may use others: `@url = {{host}}/api`.
                if depth > 8 {
                    return Err(format!("{{{{{name}}}}} refers to itself"));
                }
                self.fill_depth(v, depth + 1)?
            } else if let Some(v) = self.environments.get(self.environment, name) {
                v.to_string()
            } else {
                let hint = match (self.environment, self.environments.names.is_empty()) {
                    (Some(e), _) => format!("it isn't in the \"{e}\" environment or the file"),
                    (None, false) => "pick an environment, or add it to the file".to_string(),
                    (None, true) => format!("add @{name} = … to the file or to {ENV_FILE}"),
                };
                return Err(format!("Unknown variable {{{{{name}}}}}: {hint}"));
            };
            out.push_str(&value);
            rest = &after[close + 2..];
        }
        out.push_str(rest);
        Ok(out)
    }
}

/// The variables Graphyne makes up when a request is sent, with what they are.
pub const DYNAMIC_VARIABLES: &[(&str, &str)] = &[
    ("$uuid", "a random UUID"),
    ("$timestamp", "Unix time in seconds"),
    ("$isoTimestamp", "the time, ISO 8601 (UTC)"),
    ("$randomInt", "a random number, 0–999"),
    ("$env.", "a variable of the system: $env.NAME"),
];

fn is_dynamic(name: &str) -> bool {
    matches!(name, "$uuid" | "$random.uuid" | "$guid" | "$timestamp" | "$isoTimestamp" | "$randomInt")
        || name.strip_prefix("$env.").is_some_and(|v| !v.is_empty())
        || name.strip_prefix("$processEnv").is_some_and(|v| !v.trim().is_empty())
}

/// A `{{name}}` that nothing defines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnknownVariable {
    pub line: usize,
    /// Of the `{{`, in chars.
    pub column: usize,
    /// Of the whole `{{name}}`, in chars.
    pub len: usize,
    pub message: String,
}

/// What the editor shows of a `.http` file besides its colours.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Insight {
    /// The request lines (for ▶).
    pub requests: Vec<usize>,
    /// What `{{` can be followed by: (name, where it comes from).
    pub variables: Vec<(String, String)>,
    pub unknown: Vec<UnknownVariable>,
}

/// The requests, the variables there are and the uses of ones there aren't. A variable that
/// only some environments have isn't "unknown": sending says so if the chosen one lacks it.
pub fn insight(text: &str, environments: &Environments) -> Insight {
    let file = parse(text);
    let mut variables: Vec<(String, String)> = Vec::new();
    for (name, value) in &file.variables {
        variables.retain(|(n, _)| n != name);
        variables.push((name.clone(), format!("= {value}")));
    }
    for (name, envs) in environments.variables() {
        if variables.iter().any(|(n, _)| *n == name) {
            continue;
        }
        let from = if envs.iter().any(|e| e == "$shared") { "every environment".to_string() } else { envs.join(", ") };
        variables.push((name, from));
    }
    variables.extend(DYNAMIC_VARIABLES.iter().map(|(n, d)| (n.to_string(), d.to_string())));

    let mut unknown = Vec::new();
    let mut classifier = Classifier::default();
    for (i, line) in text.lines().enumerate() {
        let kind = classifier.next(line);
        if matches!(kind, LineKind::Blank | LineKind::Separator | LineKind::Comment | LineKind::Handler) {
            continue;
        }
        for (range, name) in variable_uses(line) {
            // `{{}}`: being typed (the auto-pairs make it).
            if name.is_empty() {
                continue;
            }
            let known =if name.starts_with('$') { is_dynamic(name) } else { file.variables.iter().any(|(n, _)| n == name) || environments.defines(name) };
            if known {
                continue;
            }
            let message = if name.starts_with('$') {
                format!("Unknown variable {{{{{name}}}}}: Graphyne makes up $uuid, $timestamp, $isoTimestamp, $randomInt and $env.NAME")
            } else if environments.dir.is_some() {
                format!("Unknown variable {{{{{name}}}}}: it isn't in this file or in any environment")
            } else {
                format!("Unknown variable {{{{{name}}}}}: add @{name} = … to the file, or an environment file ({ENV_FILE})")
            };
            unknown.push(UnknownVariable {
                line: i,
                column: line[..range.start].chars().count(),
                len: line[range].chars().count(),
                message,
            });
        }
    }
    Insight { requests: file.requests.iter().map(|r| r.line).collect(), variables, unknown }
}

/// Headers offered when one is typed.
pub const HEADER_NAMES: &[&str] = &[
    "Accept",
    "Accept-Encoding",
    "Accept-Language",
    "Authorization",
    "Cache-Control",
    "Connection",
    "Content-Type",
    "Cookie",
    "If-Match",
    "If-Modified-Since",
    "If-None-Match",
    "Origin",
    "Prefer",
    "Range",
    "Referer",
    "User-Agent",
    "X-Api-Key",
    "X-Requested-With",
];

/// Values offered for a header (none for most).
pub fn header_values(header: &str) -> &'static [&'static str] {
    const TYPES: &[&str] = &[
        "application/json",
        "application/x-www-form-urlencoded",
        "multipart/form-data; boundary=boundary",
        "text/plain",
        "text/html",
        "application/xml",
        "text/csv",
        "application/octet-stream",
    ];
    match header.to_ascii_lowercase().as_str() {
        "content-type" => TYPES,
        "accept" => &["application/json", "*/*", "text/html", "application/xml", "text/plain"],
        "authorization" => &["Bearer ", "Basic "],
        "accept-encoding" => &["gzip, deflate, br", "gzip", "identity"],
        "cache-control" => &["no-cache", "no-store", "max-age=0"],
        "connection" => &["keep-alive", "close"],
        _ => &[],
    }
}

pub fn methods() -> &'static [&'static str] {
    METHODS
}

/// What the caret is in the middle of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Completing {
    /// A name after `{{`.
    Variable,
    /// The method at the start of a request line.
    Method,
    HeaderName,
    /// The value of this header.
    HeaderValue(String),
}

/// What to offer at the caret, from its line's kind and the text before it on that line, and
/// where the word being completed starts (a byte offset into `before`).
pub fn completing(kind: LineKind, before: &str) -> Option<(Completing, usize)> {
    if matches!(kind, LineKind::Separator | LineKind::Comment | LineKind::Handler) {
        return None;
    }
    if let Some(open) = before.rfind("{{") {
        let name = &before[open + 2..];
        if !name.contains("}}") && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '$')) {
            return Some((Completing::Variable, open + 2));
        }
    }
    let start = before.len() - before.trim_start().len();
    let word = &before[start..];
    match kind {
        LineKind::Request if word.chars().all(|c| c.is_ascii_alphabetic()) => Some((Completing::Method, start)),
        LineKind::Header => match word.split_once(':') {
            None if word.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => Some((Completing::HeaderName, start)),
            None => None,
            Some((name, value)) => {
                let lead = value.len() - value.trim_start().len();
                Some((Completing::HeaderValue(name.trim().to_string()), start + name.len() + 1 + lead))
            }
        },
        _ => None,
    }
}

/// A request ready to send: variables filled in, the body put together.
#[derive(Clone, Debug, PartialEq)]
pub struct Prepared {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<Vec<u8>>,
    pub no_redirect: bool,
}

impl Prepared {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    /// The same request as a curl command line, to copy.
    pub fn to_curl(&self) -> String {
        let q = |s: &str| format!("'{}'", s.replace('\'', r"'\''"));
        let mut parts = vec!["curl".to_string()];
        if self.method != "GET" {
            parts.push(format!("-X {}", self.method));
        }
        parts.push(q(&self.url));
        for (k, v) in &self.headers {
            parts.push(format!("-H {}", q(&format!("{k}: {v}"))));
        }
        if let Some(b) = &self.body {
            parts.push(format!("--data-binary {}", q(&String::from_utf8_lossy(b))));
        }
        parts.join(" ")
    }
}

/// Fill in `request`'s variables and read the files its body points to (`< path`, relative
/// to `dir`, the `.http` file's folder).
pub fn prepare(request: &Request, vars: &Variables, dir: &Path) -> Result<Prepared, String> {
    let mut url = vars.fill(request.url.trim())?;
    if !url.contains("://") {
        url = format!("http://{url}");
    }
    let mut headers = Vec::new();
    for (k, v) in &request.headers {
        headers.push((vars.fill(k)?, vars.fill(v)?));
    }
    let multipart = headers.iter().any(|(k, v)| k.eq_ignore_ascii_case("content-type") && v.to_ascii_lowercase().starts_with("multipart/"));
    let newline: &[u8] = if multipart { b"\r\n" } else { b"\n" };
    let body = if request.body.is_empty() {
        None
    } else {
        let mut out: Vec<u8> = Vec::new();
        for (i, l) in request.body.iter().enumerate() {
            if i > 0 {
                out.extend_from_slice(newline);
            }
            match l.strip_prefix("< ") {
                Some(path) => {
                    let p = dir.join(vars.fill(path.trim())?);
                    let data = std::fs::read(&p).map_err(|e| format!("Couldn't read {}: {e}", p.display()))?;
                    out.extend_from_slice(&data);
                }
                None => out.extend_from_slice(vars.fill(l)?.as_bytes()),
            }
        }
        if multipart {
            out.extend_from_slice(newline);
        }
        Some(out)
    };
    let mut prepared = Prepared { method: request.method.clone(), url, headers, body, no_redirect: request.no_redirect };
    // Without one curl would say form-urlencoded.
    if let Some(b) = &prepared.body
        && prepared.header("Content-Type").is_none()
    {
        let t = String::from_utf8_lossy(b);
        let kind = if matches!(t.trim_start().chars().next(), Some('{' | '[')) { "application/json" } else { "text/plain; charset=utf-8" };
        prepared.headers.push(("Content-Type".into(), kind.into()));
    }
    Ok(prepared)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    /// "OK", "Not Found".
    pub reason: String,
    /// "HTTP/1.1", "HTTP/2".
    pub version: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    pub millis: u64,
    /// Where it came from at last (after redirects).
    pub url: String,
    pub redirects: u32,
}

/// How a body is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyKind {
    Json,
    Html,
    Xml,
    Text,
    Binary,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }

    pub fn kind(&self) -> BodyKind {
        let ct = self.header("Content-Type").unwrap_or("").to_ascii_lowercase();
        let text = std::str::from_utf8(&self.body).ok();
        if ct.contains("json") {
            return BodyKind::Json;
        }
        if ct.contains("html") {
            return BodyKind::Html;
        }
        if ct.contains("xml") {
            return BodyKind::Xml;
        }
        match text {
            None => BodyKind::Binary,
            Some(t) if ct.is_empty() && serde_json::from_str::<serde_json::Value>(t).is_ok() && matches!(t.trim_start().chars().next(), Some('{' | '[')) => BodyKind::Json,
            Some(t) if ct.starts_with("text/") || ct.is_empty() || !t.contains('\0') => BodyKind::Text,
            _ => BodyKind::Binary,
        }
    }

    /// The body to show: JSON indented, text as it is, a line for binary data.
    pub fn display_body(&self) -> String {
        match self.kind() {
            BodyKind::Binary => format!("({} of binary data)", human_size(self.body.len() as u64)),
            BodyKind::Json => {
                let text = String::from_utf8_lossy(&self.body);
                pretty_json(&text).unwrap_or_else(|| text.into_owned())
            }
            _ => String::from_utf8_lossy(&self.body).into_owned(),
        }
    }
}

pub fn human_size(n: u64) -> String {
    match n {
        0..1024 => format!("{n} B"),
        1024..1_048_576 => format!("{:.1} KB", n as f64 / 1024.),
        _ => format!("{:.1} MB", n as f64 / 1_048_576.),
    }
}

fn reason_for(status: u16) -> &'static str {
    match status {
        100 => "Continue",
        101 => "Switching Protocols",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        206 => "Partial Content",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        415 => "Unsupported Media Type",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "",
    }
}

/// JSON indented by two spaces, keys in their own order (unlike a round trip through
/// serde_json). `None` when it isn't JSON.
pub fn pretty_json(text: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(text).ok()?;
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut chars = text.chars().peekable();
    let newline = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    while let Some(ch) = chars.next() {
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => {
                in_string = true;
                out.push(ch);
            }
            '{' | '[' => {
                out.push(ch);
                // An empty object / array stays "{}" / "[]".
                while chars.peek().is_some_and(|c| c.is_whitespace()) {
                    chars.next();
                }
                if matches!(chars.peek(), Some('}' | ']')) {
                    out.push(chars.next().unwrap_or(' '));
                } else {
                    depth += 1;
                    newline(&mut out, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                newline(&mut out, depth);
                out.push(ch);
            }
            ',' => {
                out.push(ch);
                newline(&mut out, depth);
            }
            ':' => out.push_str(": "),
            c if c.is_whitespace() => {}
            c => out.push(c),
        }
    }
    Some(out)
}

/// Send `request` with the system's curl and wait for the answer; `cancel` stops it.
pub fn send(request: &Prepared, cancel: &AtomicBool) -> Result<Response, String> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let work = std::env::temp_dir().join(format!("graphyne-http-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&work).map_err(|e| format!("Couldn't write {}: {e}", work.display()))?;
    let result = send_in(request, cancel, &work);
    let _ = std::fs::remove_dir_all(&work);
    result
}

fn send_in(request: &Prepared, cancel: &AtomicBool, work: &Path) -> Result<Response, String> {
    let (head_file, body_file) = (work.join("headers"), work.join("body"));
    let mut cmd = std::process::Command::new(crate::download::system_tool("curl"));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.args(["-sS", "--connect-timeout", "30", "--max-time", "600"]);
    if !request.no_redirect {
        cmd.args(["-L", "--max-redirs", "20"]);
    }
    if request.header("Accept-Encoding").is_none() {
        cmd.arg("--compressed");
    }
    match (request.method.as_str(), &request.body) {
        ("HEAD", _) => {
            cmd.arg("--head");
        }
        ("GET", None) | ("POST", Some(_)) => {}
        (m, _) => {
            cmd.args(["-X", m]);
        }
    }
    for (k, v) in &request.headers {
        // "Name;" sends a header with no value (curl drops "Name:").
        cmd.arg("-H").arg(if v.is_empty() { format!("{k};") } else { format!("{k}: {v}") });
    }
    if let Some(body) = &request.body {
        let file = work.join("request");
        std::fs::write(&file, body).map_err(|e| format!("Couldn't write {}: {e}", file.display()))?;
        cmd.arg("--data-binary").arg(format!("@{}", file.display()));
    }
    cmd.arg("-D").arg(&head_file).arg("-o").arg(&body_file);
    cmd.args(["-w", "%{http_code}\t%{time_total}\t%{num_redirects}\t%{url_effective}"]);
    cmd.arg("--url").arg(&request.url);
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start curl: {e}"))?;
    let status = loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled".into());
        }
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) => std::thread::sleep(Duration::from_millis(30)),
            Err(e) => return Err(format!("curl: {e}")),
        }
    };
    let read = |p: Option<std::process::ChildStdout>| {
        let mut s = String::new();
        if let Some(mut p) = p {
            let _ = std::io::Read::read_to_string(&mut p, &mut s);
        }
        s
    };
    let out = read(child.stdout.take());
    let mut err = String::new();
    if let Some(mut e) = child.stderr.take() {
        let _ = std::io::Read::read_to_string(&mut e, &mut err);
    }
    if !status.success() {
        // "curl: (7) Failed to connect to localhost port 8080 after 2 ms: Couldn't connect to server"
        let line = err.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        let msg = line.strip_prefix("curl: ").map(|m| m.split_once(") ").map(|(_, r)| r).unwrap_or(m)).unwrap_or(line);
        return Err(if msg.is_empty() { format!("curl failed ({status})") } else { msg.to_string() });
    }
    let mut w = out.split('\t');
    let status: u16 = w.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let millis = w.next().and_then(|s| s.trim().replace(',', ".").parse::<f64>().ok()).map(|s| (s * 1000.).round() as u64).unwrap_or(0);
    let redirects: u32 = w.next().and_then(|s| s.trim().parse().ok()).unwrap_or(0);
    let url = w.next().unwrap_or(&request.url).trim().to_string();
    let head = std::fs::read(&head_file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    // With redirects the file has every answer's headers: the last block is the final one.
    let block = head.replace("\r\n", "\n").split("\n\n").filter(|b| b.trim_start().starts_with("HTTP/")).last().unwrap_or("").to_string();
    let mut lines = block.lines();
    let status_line = lines.next().unwrap_or("").trim();
    let mut parts = status_line.splitn(3, ' ');
    let version = parts.next().unwrap_or("").to_string();
    let _code = parts.next();
    let reason = parts.next().map(str::trim).filter(|r| !r.is_empty()).unwrap_or_else(|| reason_for(status)).to_string();
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_string(), v.trim().to_string())).collect();
    let body = std::fs::read(&body_file).unwrap_or_default();
    Ok(Response { status, reason, version, headers, body, millis, url, redirects })
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\
@host = localhost:{{port}}
@api = {{host}}/api

### List users
GET {{api}}/users
    ?page=1
    &size=10
Accept: application/json
# a comment
X-Empty:

###
# @name create
POST {{api}}/users HTTP/1.1
Content-Type: application/json

{
  \"name\": \"Ann\",
  \"id\": \"{{$uuid}}\"
}

> {% client.global.set(\"id\", response.body.id); %}

### Just a URL
https://example.com/health

### Upload
PUT {{api}}/files
Content-Type: text/plain

< ./data.txt
";

    #[test]
    fn parses_requests_and_variables() {
        let f = parse(FILE);
        assert_eq!(f.variables, [("host".to_string(), "localhost:{{port}}".to_string()), ("api".to_string(), "{{host}}/api".to_string())]);
        assert_eq!(f.requests.len(), 4);
        let list = &f.requests[0];
        assert_eq!((list.name.as_deref(), list.method.as_str(), list.url.as_str(), list.line), (Some("List users"), "GET", "{{api}}/users?page=1&size=10", 4));
        assert_eq!(list.headers, [("Accept".to_string(), "application/json".to_string()), ("X-Empty".to_string(), String::new())]);
        assert!(list.body.is_empty());
        let create = &f.requests[1];
        assert_eq!((create.name.as_deref(), create.method.as_str(), create.url.as_str()), (Some("create"), "POST", "{{api}}/users"));
        assert_eq!(create.body.first().map(String::as_str), Some("{"));
        assert_eq!(create.body.last().map(String::as_str), Some("}"), "the response handler isn't body");
        let health = &f.requests[2];
        assert_eq!((health.method.as_str(), health.url.as_str(), health.title()), ("GET", "https://example.com/health", "Just a URL".to_string()));
        assert_eq!(f.requests[3].body, ["< ./data.txt"]);
        // Any line of a block finds its request; the variables above the first don't.
        assert_eq!(f.at_line(13).map(|r| r.method.as_str()), Some("POST"));
        assert_eq!(f.at_line(5).map(|r| r.line), Some(4));
        assert_eq!(f.at_line(3).map(|r| r.line), Some(4), "the ### line is its block's");
        assert_eq!(f.at_line(0), None);
        assert_eq!(parse("GET http://a/
").at_line(0).map(|r| r.url.as_str()), Some("http://a/"), "no ### at all");
    }

    #[test]
    fn tells_lines_apart_as_the_parser_reads_them() {
        use LineKind::*;
        let mut c = Classifier::default();
        let kinds: Vec<LineKind> = FILE.lines().map(|l| c.next(l)).collect();
        #[rustfmt::skip]
        assert_eq!(kinds, [
            Variable, Variable, Blank,
            Separator, Request, Query, Query, Header, Comment, Header, Blank,
            Separator, Comment, Request, Header, Blank,
            Body { json: true }, Body { json: true }, Body { json: true }, Body { json: true }, Blank,
            Handler, Blank,
            Separator, Request, Blank,
            Separator, Request, Header, Blank, BodyFile,
        ]);
        // The request lines are the ones the parser found.
        let lines: Vec<usize> = kinds.iter().enumerate().filter(|(_, k)| **k == Request).map(|(i, _)| i).collect();
        assert_eq!(lines, parse(FILE).requests.iter().map(|r| r.line).collect::<Vec<_>>());
        // A body that starts with `[` is JSON without a Content-Type; a text one isn't.
        let mut c = Classifier::default();
        let kinds: Vec<LineKind> = "POST http://a/\n\n[1, 2]\n### \nPOST http://a/\n\nname=Ann".lines().map(|l| c.next(l)).collect();
        assert_eq!(kinds[2], Body { json: true });
        assert_eq!(kinds[6], Body { json: false });
    }

    #[test]
    fn finds_unknown_variables() {
        let envs = Environments { dir: Some(PathBuf::from("x")), names: vec!["dev".into()], values: HashMap::from([("dev".to_string(), HashMap::from([("port".to_string(), "1".to_string())]))]) };
        let text = "@host = localhost:{{port}}\n### One\nGET {{host}}/{{nope}}?id={{$uuid}}&t={{$bad}}\n# {{in a comment}}\nX-Env: {{$env.HOME}}\n";
        let insight = insight(text, &envs);
        assert_eq!(insight.requests, [2]);
        let unknown: Vec<(usize, usize, usize)> = insight.unknown.iter().map(|u| (u.line, u.column, u.len)).collect();
        assert_eq!(unknown, [(2, 13, 8), (2, 37, 8)], "{:?}", insight.unknown);
        assert!(insight.unknown[0].message.contains("{{nope}}") && insight.unknown[0].message.contains("any environment"));
        // Completion: the file's variables first (with their value), then the environments'.
        assert_eq!(insight.variables[0], ("host".to_string(), "= localhost:{{port}}".to_string()));
        assert_eq!(insight.variables[1], ("port".to_string(), "dev".to_string()));
        assert!(insight.variables.iter().any(|(n, _)| n == "$uuid"));
        // Without an environment file the message says where to add one.
        assert!(super::insight("GET {{a}}", &Environments::default()).unknown[0].message.contains(ENV_FILE));
    }

    #[test]
    fn knows_what_the_caret_is_completing() {
        use Completing::*;
        assert_eq!(completing(LineKind::Header, "Authorization: Bearer {{to"), Some((Variable, 24)));
        assert_eq!(completing(LineKind::Body { json: true }, "  \"id\": \"{{"), Some((Variable, 11)));
        assert_eq!(completing(LineKind::Body { json: true }, "  \"id\": \"{{x}} "), None);
        assert_eq!(completing(LineKind::Request, "PO"), Some((Method, 0)));
        assert_eq!(completing(LineKind::Request, "POST http"), None);
        assert_eq!(completing(LineKind::Header, "Content-Ty"), Some((HeaderName, 0)));
        assert_eq!(completing(LineKind::Header, "Content-Type: app"), Some((HeaderValue("Content-Type".into()), 14)));
        assert_eq!(completing(LineKind::Comment, "# {{"), None);
        assert_eq!(header_values("content-type")[0], "application/json");
    }

    #[test]
    fn fills_in_variables_from_the_file_and_environments() {
        let dir = std::env::temp_dir().join(format!("graphyne-http-env-{}", std::process::id()));
        let sub = dir.join("requests");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(dir.join(ENV_FILE), r#"{"$shared": {"port": 1, "who": "shared"}, "dev": {"port": 8080, "token": "public"}, "prod": {"port": 443}}"#).unwrap();
        std::fs::write(dir.join(PRIVATE_ENV_FILE), r#"{"dev": {"token": "secret"}}"#).unwrap();
        std::fs::write(sub.join("data.txt"), "file contents").unwrap();
        let envs = Environments::find(&sub, &dir);
        assert_eq!(envs.names, ["dev", "prod"]);
        let f = parse(FILE);
        let vars = Variables { file: &f.variables, environments: &envs, environment: Some("dev") };
        assert_eq!(vars.fill("{{api}} {{token}} {{ who }}").unwrap(), "localhost:8080/api secret shared");
        let prod = Variables { file: &f.variables, environments: &envs, environment: Some("prod") };
        assert!(prod.fill("{{token}}").unwrap_err().contains("\"prod\" environment"));
        let none = Variables { file: &f.variables, environments: &envs, environment: None };
        assert_eq!(none.fill("{{host}}").unwrap(), "localhost:1");
        assert!(vars.fill("{{$uuid}}").unwrap().len() == 36 && vars.fill("{{$uuid}}").unwrap() != vars.fill("{{$uuid}}").unwrap());
        assert!(vars.fill("{{$timestamp}}").unwrap().parse::<u64>().is_ok());

        let list = prepare(&f.requests[0], &vars, &sub).unwrap();
        assert_eq!(list.url, "http://localhost:8080/api/users?page=1&size=10");
        assert!(list.body.is_none());
        let create = prepare(&f.requests[1], &vars, &sub).unwrap();
        let body = String::from_utf8(create.body.clone().unwrap()).unwrap();
        assert!(body.starts_with("{\n  \"name\": \"Ann\",\n  \"id\": \"") && body.ends_with("\"\n}"), "{body}");
        let upload = prepare(&f.requests[3], &vars, &sub).unwrap();
        assert_eq!(upload.body.as_deref(), Some(&b"file contents"[..]));
        // A body without a Content-Type gets one.
        let plain = parse("POST http://x/\n\n[1, 2]\n");
        let p = prepare(&plain.requests[0], &vars, &sub).unwrap();
        assert_eq!(p.header("Content-Type"), Some("application/json"));
        assert!(p.to_curl().starts_with("curl -X POST 'http://x/' -H 'Content-Type: application/json' --data-binary '[1, 2]'"), "{}", p.to_curl());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn indents_json_in_its_own_order() {
        assert_eq!(pretty_json(r#"{"z":1,"a":[1,{"b":"x, {y}: \"q\""}],"e":{},"f":[]}"#).unwrap(), "{\n  \"z\": 1,\n  \"a\": [\n    1,\n    {\n      \"b\": \"x, {y}: \\\"q\\\"\"\n    }\n  ],\n  \"e\": {},\n  \"f\": []\n}");
        assert_eq!(pretty_json("not json"), None);
        assert_eq!(iso_utc(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso_utc(1_764_927_000), "2025-12-05T09:30:00Z");
    }

    /// A real round trip to a little server on 127.0.0.1: a redirect, then JSON back.
    #[test]
    fn sends_with_curl() {
        use std::io::{BufRead, BufReader, Read, Write};
        if !crate::download::system_tool("curl").exists() && cfg!(windows) {
            return;
        }
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                // No try_clone: see live_server.
                let mut reader = BufReader::new(&stream);
                let mut head = String::new();
                let mut len = 0usize;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if let Some(v) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        len = v.trim().parse().unwrap();
                    }
                    head.push_str(&line);
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                }
                let mut body = vec![0; len];
                reader.read_exact(&mut body).unwrap();
                let first = head.lines().next().unwrap_or("").to_string();
                let mut stream = &stream;
                if first.starts_with("POST /old") {
                    write!(stream, "HTTP/1.1 307 Temporary Redirect\r\nLocation: /new\r\nContent-Length: 0\r\n\r\n").unwrap();
                } else {
                    let answer = r#"{"ok":true,"items":[1,2]}"#;
                    write!(stream, "HTTP/1.1 201 Created\r\nContent-Type: application/json\r\nX-Test: yes\r\nContent-Length: {}\r\n\r\n{answer}", answer.len()).unwrap();
                }
                seen.push((head, String::from_utf8(body).unwrap()));
            }
            seen
        });
        let f = parse(&format!("POST http://127.0.0.1:{port}/old\nAuthorization: Bearer {{{{token}}}}\n\n{{\"a\": 1}}\n"));
        let envs = Environments::default();
        let file_vars = vec![("token".to_string(), "abc".to_string())];
        let vars = Variables { file: &file_vars, environments: &envs, environment: None };
        let p = prepare(&f.requests[0], &vars, Path::new(".")).unwrap();
        let r = send(&p, &AtomicBool::new(false)).unwrap();
        assert_eq!((r.status, r.reason.as_str(), r.redirects), (201, "Created", 1));
        assert_eq!(r.header("x-test"), Some("yes"));
        assert!(r.url.ends_with("/new"), "{}", r.url);
        assert_eq!(r.kind(), BodyKind::Json);
        assert_eq!(r.display_body(), "{\n  \"ok\": true,\n  \"items\": [\n    1,\n    2\n  ]\n}");
        let seen = server.join().unwrap();
        // 307 keeps the method and the body.
        for (head, body) in &seen {
            assert!(head.contains("Authorization: Bearer abc") && head.contains("Content-Type: application/json"), "{head}");
            assert_eq!(body, "{\"a\": 1}");
        }
        assert!(seen[1].0.starts_with("POST /new"));

        // Nobody listening: curl's own words.
        drop(seen);
        let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = closed.local_addr().unwrap().port();
        drop(closed);
        let p = prepare(&parse(&format!("GET http://127.0.0.1:{dead}/")).requests[0], &vars, Path::new(".")).unwrap();
        let err = send(&p, &AtomicBool::new(false)).unwrap_err();
        assert!(err.contains("connect"), "{err}");
    }
}
