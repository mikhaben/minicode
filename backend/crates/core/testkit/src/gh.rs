use std::ffi::OsString;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use minicode_kernel::testing;
use minicode_platform::user_files::mode;

pub const SCENARIO_ENV: &str = "MINICODE_FAKE_GH_SCENARIO";

pub use super::scenario::LOG_ENV;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhRule {
    pub args: Vec<String>,
    #[serde(default)]
    pub stdout: String,
    #[serde(default)]
    pub stderr: String,
    #[serde(default)]
    pub exit: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GhCall {
    pub args: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body_mode: Option<u32>,
}

pub fn run(args: &[OsString]) -> i32 {
    match answer(args) {
        Ok(code) => code,
        Err(error) => {
            let _ = writeln!(std::io::stderr(), "fake gh: {error}");
            2
        }
    }
}

fn answer(args: &[OsString]) -> Result<i32, String> {
    if !testing::test_mode() {
        return Err("runs only with MINICODE_TEST=1".to_owned());
    }
    let args: Vec<String> = args
        .iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect();
    let scenario = owned_path(SCENARIO_ENV)?;
    let log = owned_path(LOG_ENV)?;
    let body_file = args
        .iter()
        .position(|arg| arg == "--body-file")
        .and_then(|at| args.get(at + 1))
        .map(PathBuf::from);
    let (body, body_mode) = match &body_file {
        Some(path) => {
            testing::require_under_root(path).map_err(|error| error.to_string())?;
            let body = std::fs::read_to_string(path).ok();
            let body_mode = std::fs::metadata(path).ok().map(|meta| mode(&meta));
            (body, body_mode)
        }
        None => (None, None),
    };
    let call = GhCall {
        args: args.clone(),
        body,
        body_mode,
    };
    let mut line = serde_json::to_vec(&call).map_err(|error| error.to_string())?;
    line.push(b'\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log)
        .and_then(|mut file| file.write_all(&line))
        .map_err(|error| format!("{LOG_ENV}={}: {error}", log.display()))?;
    let text = std::fs::read_to_string(&scenario)
        .map_err(|error| format!("{SCENARIO_ENV}={}: {error}", scenario.display()))?;
    let rules: Vec<GhRule> = serde_json::from_str(&text)
        .map_err(|error| format!("{SCENARIO_ENV}={}: {error}", scenario.display()))?;
    let Some(rule) = rules.iter().find(|rule| args.starts_with(&rule.args)) else {
        return Err(format!("no rule answers {args:?}"));
    };
    let _ = std::io::stdout().write_all(rule.stdout.as_bytes());
    let _ = std::io::stderr().write_all(rule.stderr.as_bytes());
    Ok(rule.exit)
}

fn owned_path(name: &str) -> Result<PathBuf, String> {
    let path = std::env::var_os(name)
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} is not set"))?;
    testing::require_under_root(Path::new(&path)).map_err(|error| format!("{name}: {error}"))?;
    Ok(path)
}
