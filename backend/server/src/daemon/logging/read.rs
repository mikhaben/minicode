use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::Value;

use super::sink::rotated_path;
use super::{FILE_NAME, FORMAT_VERSION, MAX_AGE, ROTATED_LOGS};
use crate::daemon::cli::{CliError, Place};

const FOLLOW_POLL: Duration = Duration::from_millis(250);

pub(crate) struct Selection {
    pub follow: bool,
    pub since: Option<String>,
    pub component: Option<String>,
    pub session: Option<String>,
    pub json: bool,
}

struct Filter {
    after_ms: i64,
    component: Option<String>,
    session: Option<String>,
    json: bool,
}

impl Filter {
    fn keeps(&self, record: &Value) -> bool {
        if record.get("v").and_then(Value::as_u64) != Some(FORMAT_VERSION) {
            return false;
        }
        let Some(at) = record
            .get("ts")
            .and_then(Value::as_str)
            .and_then(|ts| ts.parse::<jiff::Timestamp>().ok())
        else {
            return false;
        };
        if at.as_millisecond() < self.after_ms {
            return false;
        }
        if let Some(component) = &self.component {
            let named = record
                .get("component")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if !named.split("::").any(|segment| segment == component)
                && !named.starts_with(&format!("{component}::"))
            {
                return false;
            }
        }
        if let Some(session) = &self.session {
            let of = |field: &str| record.get(field).and_then(Value::as_str) == Some(session);
            if !of("session_id") && !of("session") {
                return false;
            }
        }
        true
    }

    fn print(&self, line: &[u8], out: &mut impl Write) -> bool {
        let Ok(record) = serde_json::from_slice::<Value>(line) else {
            return true;
        };
        if !self.keeps(&record) {
            return true;
        }
        let text = if self.json {
            String::from_utf8_lossy(line).into_owned()
        } else {
            compact(&record)
        };
        writeln!(out, "{text}").and_then(|()| out.flush()).is_ok()
    }
}

const HEADER: [&str; 11] = [
    "v",
    "ts",
    "mono_ms",
    "level",
    "event",
    "component",
    "at",
    "daemon_pid",
    "build",
    "boot_id",
    "environment_id",
];

fn compact(record: &Value) -> String {
    let text = |key: &str| record.get(key).and_then(Value::as_str).unwrap_or_default();
    let mut line = format!(
        "{} {:<5} {}",
        text("ts"),
        text("level").to_uppercase(),
        text("event")
    );
    if let Some(fields) = record.as_object() {
        for (key, value) in fields {
            if HEADER.contains(&key.as_str()) {
                continue;
            }
            match value {
                Value::String(value) => line.push_str(&format!(" {key}={value}")),
                other => line.push_str(&format!(" {key}={other}")),
            }
        }
    }
    line
}

pub(crate) fn run(place: &Place, selection: Selection) -> Result<ExitCode, CliError> {
    let now_ms = jiff::Timestamp::now().as_millisecond();
    let oldest = now_ms - i64::try_from(MAX_AGE.as_millis()).unwrap_or(i64::MAX);
    let since = match selection.since.as_deref() {
        None => oldest,
        Some(text) => since_ms(text, now_ms).map_err(CliError::Usage)?.max(oldest),
    };
    let filter = Filter {
        after_ms: since,
        component: selection.component,
        session: selection.session,
        json: selection.json,
    };
    let active = place.data.logs().join(FILE_NAME);
    let stdout = io::stdout();
    let mut out = stdout.lock();
    for index in (1..=ROTATED_LOGS).rev() {
        if let Ok(bytes) = std::fs::read(rotated_path(&active, index)) {
            let (lines, _) = complete_lines(&bytes);
            for line in lines {
                if !filter.print(line, &mut out) {
                    return Ok(ExitCode::SUCCESS);
                }
            }
        }
    }
    let mut tail = Tail::open(&active);
    if !tail.drain(&filter, &mut out) || !selection.follow {
        return Ok(ExitCode::SUCCESS);
    }
    loop {
        std::thread::sleep(FOLLOW_POLL);
        if !tail.drain(&filter, &mut out) {
            return Ok(ExitCode::SUCCESS);
        }
        if tail.rotated() {
            if !tail.drain(&filter, &mut out) {
                return Ok(ExitCode::SUCCESS);
            }
            tail = Tail::open(&active);
            if !tail.drain(&filter, &mut out) {
                return Ok(ExitCode::SUCCESS);
            }
        }
    }
}

struct Tail {
    path: PathBuf,
    file: Option<File>,
    pending: Vec<u8>,
}

impl Tail {
    fn open(path: &Path) -> Tail {
        Tail {
            path: path.to_owned(),
            file: File::open(path).ok(),
            pending: Vec::new(),
        }
    }

    fn drain(&mut self, filter: &Filter, out: &mut impl Write) -> bool {
        let Some(file) = self.file.as_mut() else {
            self.file = File::open(&self.path).ok();
            return true;
        };
        let mut read = Vec::new();
        if file.read_to_end(&mut read).is_err() {
            return true;
        }
        self.pending.extend_from_slice(&read);
        let (lines, rest) = complete_lines(&self.pending);
        for line in lines {
            if !filter.print(line, out) {
                return false;
            }
        }
        self.pending = rest.to_vec();
        true
    }

    fn rotated(&mut self) -> bool {
        let Some(file) = self.file.as_mut() else {
            return false;
        };
        let held = file.metadata().map(|meta| (meta.dev(), meta.ino())).ok();
        let named = std::fs::metadata(&self.path)
            .map(|meta| (meta.dev(), meta.ino()))
            .ok();
        if named.is_some() && named != held {
            return true;
        }
        if let (Ok(position), Ok(meta)) = (file.stream_position(), file.metadata())
            && meta.len() < position
        {
            let _ = file.seek(SeekFrom::Start(0));
            self.pending.clear();
        }
        false
    }
}

fn complete_lines(bytes: &[u8]) -> (Vec<&[u8]>, &[u8]) {
    let end = bytes
        .iter()
        .rposition(|byte| *byte == b'\n')
        .map_or(0, |at| at + 1);
    let lines = bytes[..end]
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .collect();
    (lines, &bytes[end..])
}

fn since_ms(text: &str, now_ms: i64) -> Result<i64, String> {
    if let Ok(at) = text.parse::<jiff::Timestamp>() {
        return Ok(at.as_millisecond());
    }
    let back = parse_duration(text).map_err(|error| {
        format!("--since: {error}; use a duration such as 10m or an RFC 3339 time")
    })?;
    Ok(now_ms.saturating_sub(i64::try_from(back.as_millis()).unwrap_or(i64::MAX)))
}

fn parse_duration(text: &str) -> Result<Duration, String> {
    let split = text
        .find(|c: char| !c.is_ascii_digit())
        .ok_or_else(|| format!("{text} has no unit"))?;
    let (number, unit) = text.split_at(split);
    let number: u64 = number
        .parse()
        .map_err(|_| format!("{text} doesn't start with a whole number"))?;
    let unit_ms: u64 = match unit {
        "ms" => 1,
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        other => return Err(format!("{other} is not a unit; use ms, s, m, h or d")),
    };
    Ok(Duration::from_millis(number.saturating_mul(unit_ms)))
}
