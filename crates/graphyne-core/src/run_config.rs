//! Run configurations: named ways to run the project, beyond "the file in the editor" —
//! a file with arguments, environment variables and a working folder, or any command line
//! (`npm run dev`). Kept in the project's `.graphyne/run.json`, so they can go into Git.

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct RunConfig {
    pub name: String,
    /// A file run the usual way for its language (path in the project), or empty for `command`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub file: String,
    /// A command line run as it is in the terminal, when there is no `file`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// Arguments after the program (`--port 8000 "two words"`).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub args: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    /// A `.env` file read first (`env` wins over it).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub env_file: String,
    /// Working folder in the project; empty: the usual one for the file.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub cwd: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct RunConfigs {
    pub configurations: Vec<RunConfig>,
}

/// What a configuration adds to a run.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunSettings {
    /// The terminal tab's title (the configuration's name).
    pub label: String,
    pub args: String,
    pub env: Vec<(String, String)>,
    pub cwd: Option<PathBuf>,
}

pub fn file_path(root: &Path) -> PathBuf {
    root.join(".graphyne").join("run.json")
}

pub fn load(root: &Path) -> RunConfigs {
    std::fs::read_to_string(file_path(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save(root: &Path, configs: &RunConfigs) -> Result<()> {
    let path = file_path(root);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    crate::fs_util::atomic_write(&path, format!("{}\n", serde_json::to_string_pretty(configs)?).as_bytes())
}

impl RunConfig {
    /// The variables: the `.env` file's, then the configuration's own.
    pub fn env_vars(&self, root: &Path) -> Vec<(String, String)> {
        let mut vars: BTreeMap<String, String> = BTreeMap::new();
        if !self.env_file.trim().is_empty() {
            if let Ok(text) = std::fs::read_to_string(root.join(self.env_file.trim())) {
                vars.extend(parse_dotenv(&text));
            }
        }
        vars.extend(self.env.iter().map(|(k, v)| (k.clone(), v.clone())));
        vars.into_iter().collect()
    }

    pub fn settings(&self, root: &Path) -> RunSettings {
        RunSettings {
            label: self.name.clone(),
            args: self.args.trim().to_string(),
            env: self.env_vars(root),
            cwd: (!self.cwd.trim().is_empty()).then(|| root.join(self.cwd.trim())),
        }
    }

    /// Why this configuration can't be saved, if it can't.
    pub fn problem(&self, others: &[RunConfig]) -> Option<String> {
        if self.name.trim().is_empty() {
            return Some("Give it a name".into());
        }
        if others.iter().any(|o| o.name.trim().eq_ignore_ascii_case(self.name.trim())) {
            return Some("Another configuration has this name".into());
        }
        if self.file.trim().is_empty() && self.command.trim().is_empty() {
            return Some("Choose a file to run, or write a command".into());
        }
        None
    }
}

/// `KEY=value` lines; `#` comments, `export`, quotes around values.
pub fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim();
        if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            continue;
        }
        let v = v.trim();
        let v = if v.len() >= 2 && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\''))) {
            v[1..v.len() - 1].to_string()
        } else {
            // An unquoted value ends at a ` #` comment.
            v.split(" #").next().unwrap_or(v).trim().to_string()
        };
        out.push((k.to_string(), v));
    }
    out
}

/// "KEY=value; OTHER=x" (the form's one-line field) to pairs, and back.
pub fn parse_env_line(text: &str) -> BTreeMap<String, String> {
    text.split(';')
        .filter_map(|part| {
            let (k, v) = part.split_once('=')?;
            let k = k.trim();
            (!k.is_empty()).then(|| (k.to_string(), v.trim().to_string()))
        })
        .collect()
}

pub fn env_line(env: &BTreeMap<String, String>) -> String {
    env.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join("; ")
}

/// Arguments as a shell would split them: spaces separate, quotes group.
pub fn split_args(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut has = false;
    for ch in text.chars() {
        match (quote, ch) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"' | '\'') => {
                quote = Some(ch);
                has = true;
            }
            (None, c) if c.is_whitespace() => {
                if has || !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                    has = false;
                }
            }
            (None, c) => cur.push(c),
        }
    }
    if has || !cur.is_empty() {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dotenv_and_env_lines() {
        let vars = parse_dotenv("# db\nexport DB_URL=\"postgres://x\"\nPORT=8000 # web\nEMPTY=\nbad line\nNAME='Ann Lee'\n");
        assert_eq!(vars, [("DB_URL".into(), "postgres://x".into()), ("PORT".into(), "8000".into()), ("EMPTY".into(), "".into()), ("NAME".into(), "Ann Lee".into())]);
        let env = parse_env_line("DEBUG=1; MODE = dev ;;x");
        assert_eq!(env_line(&env), "DEBUG=1; MODE=dev");
    }

    #[test]
    fn arguments_split_like_a_shell() {
        assert_eq!(split_args(r#"--port 8000 "two words" 'a b' """#), ["--port", "8000", "two words", "a b", ""]);
        assert!(split_args("   ").is_empty());
    }

    #[test]
    fn configurations_round_trip_and_checks() {
        let root = std::env::temp_dir().join(format!("graphyne-runcfg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join(".env"), "A=1\nB=2\n").unwrap();
        let cfg = RunConfig { name: "Server".into(), file: "app.py".into(), args: "--port 8000".into(), env: parse_env_line("B=3"), env_file: ".env".into(), ..Default::default() };
        assert_eq!(cfg.env_vars(&root), [("A".into(), "1".into()), ("B".into(), "3".into())]);
        save(&root, &RunConfigs { configurations: vec![cfg.clone()] }).unwrap();
        assert_eq!(load(&root).configurations, [cfg.clone()]);
        assert!(cfg.problem(&[]).is_none());
        assert!(cfg.problem(std::slice::from_ref(&cfg)).is_some());
        assert!(RunConfig { name: "x".into(), ..Default::default() }.problem(&[]).is_some());
        let _ = std::fs::remove_dir_all(&root);
    }
}
