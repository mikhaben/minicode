use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use tracing_subscriber::fmt::MakeWriter;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub max_bytes: u64,
    pub rotated: usize,
    pub max_age: Duration,
}

pub type WallClock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

#[derive(Clone)]
pub struct RotatingFile {
    state: Arc<Mutex<State>>,
}

struct State {
    path: PathBuf,
    limits: Limits,
    clock: WallClock,
    file: Option<File>,
    size: u64,
    since: Option<SystemTime>,
    dropped: u64,
}

impl RotatingFile {
    pub fn open(path: PathBuf, limits: Limits, clock: WallClock) -> io::Result<RotatingFile> {
        let file = open_private(&path)?;
        let size = file.metadata()?.len();
        let since = (size > 0).then(|| oldest_record(&path)).flatten();
        let state = State {
            path,
            limits,
            clock,
            file: Some(file),
            size,
            since,
            dropped: 0,
        };
        state.prune();
        Ok(RotatingFile {
            state: Arc::new(Mutex::new(state)),
        })
    }

    pub fn maintain(&self) {
        let mut state = self.lock();
        let now = (state.clock)();
        if state.expired(now) {
            state.rotate_now();
        }
        state.prune();
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn write(&mut self, record: &[u8]) {
        let len = record.len() as u64;
        let now = (self.clock)();
        if self.size > 0
            && (self.size.saturating_add(len) > self.limits.max_bytes || self.expired(now))
        {
            self.rotate_now();
            self.prune();
        }
        if self.file.is_none() {
            match open_private(&self.path) {
                Ok(file) => {
                    self.size = file.metadata().map_or(0, |meta| meta.len());
                    self.since = (self.size > 0).then_some(now);
                    self.file = Some(file);
                }
                Err(_) => {
                    self.dropped += 1;
                    return;
                }
            }
        }
        if self.dropped > 0 {
            let marker = dropped_record(self.dropped, record);
            if !self.append(&marker, now) {
                self.dropped += 1;
                return;
            }
            self.dropped = 0;
        }
        if !self.append(record, now) {
            self.dropped += 1;
        }
    }

    fn append(&mut self, record: &[u8], now: SystemTime) -> bool {
        let Some(file) = self.file.as_mut() else {
            return false;
        };
        if file.write_all(record).is_err() {
            return false;
        }
        if self.size == 0 {
            self.since = Some(now);
        }
        self.size = self.size.saturating_add(record.len() as u64);
        true
    }

    fn expired(&self, now: SystemTime) -> bool {
        self.since.is_some_and(|since| {
            now.duration_since(since)
                .is_ok_and(|age| age >= self.limits.max_age)
        })
    }

    fn rotate_now(&mut self) {
        self.file = None;
        self.size = 0;
        self.since = None;
        let _ = self.rotate();
    }

    fn rotate(&self) -> io::Result<()> {
        remove_if_present(&rotated_path(&self.path, self.limits.rotated))?;
        for index in (1..=self.limits.rotated).rev() {
            let from = if index == 1 {
                self.path.clone()
            } else {
                rotated_path(&self.path, index - 1)
            };
            match std::fs::rename(&from, rotated_path(&self.path, index)) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    fn prune(&self) {
        let now = (self.clock)();
        for index in 1..=self.limits.rotated {
            let path = rotated_path(&self.path, index);
            let Ok(modified) = std::fs::metadata(&path).and_then(|meta| meta.modified()) else {
                continue;
            };
            if now
                .duration_since(modified)
                .is_ok_and(|age| age >= self.limits.max_age)
            {
                let _ = remove_if_present(&path);
            }
        }
    }
}

fn dropped_record(dropped: u64, following: &[u8]) -> Vec<u8> {
    let mut marker = serde_json::Map::new();
    if let Ok(serde_json::Value::Object(next)) = serde_json::from_slice(following) {
        for key in [
            "v",
            "mono_ms",
            "daemon_pid",
            "build",
            "boot_id",
            "environment_id",
        ] {
            if let Some(value) = next.get(key) {
                marker.insert(key.to_owned(), value.clone());
            }
        }
    }
    marker
        .entry("v")
        .or_insert_with(|| super::FORMAT_VERSION.into());
    marker
        .entry("daemon_pid")
        .or_insert_with(|| std::process::id().into());
    marker.insert("ts".to_owned(), super::record::now_text().into());
    marker.insert("level".to_owned(), "warn".into());
    marker.insert("component".to_owned(), module_path!().into());
    marker.insert("event".to_owned(), "logging.dropped".into());
    marker.insert("at".to_owned(), format!("{}:{}", file!(), line!()).into());
    marker.insert("dropped".to_owned(), dropped.into());
    let mut line = serde_json::Value::Object(marker).to_string();
    line.push('\n');
    line.into_bytes()
}

fn oldest_record(path: &Path) -> Option<SystemTime> {
    let file = File::open(path).ok()?;
    let mut first = String::new();
    BufReader::new(file).read_line(&mut first).ok()?;
    serde_json::from_str::<serde_json::Value>(&first)
        .ok()
        .and_then(|record| record.get("ts")?.as_str()?.parse::<jiff::Timestamp>().ok())
        .map(SystemTime::from)
        .or_else(|| {
            std::fs::metadata(path)
                .and_then(|meta| meta.modified())
                .ok()
        })
}

pub(crate) fn rotated_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

fn open_private(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

fn remove_if_present(path: &Path) -> io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

pub struct Guard {
    state: Arc<Mutex<State>>,
}

impl<'a> MakeWriter<'a> for RotatingFile {
    type Writer = Guard;

    fn make_writer(&'a self) -> Guard {
        Guard {
            state: Arc::clone(&self.state),
        }
    }
}

impl Write for Guard {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .write(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = state.file.as_mut() {
            let _ = file.flush();
        }
        Ok(())
    }
}
