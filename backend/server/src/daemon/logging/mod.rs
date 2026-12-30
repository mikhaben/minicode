pub(crate) mod catalog;
pub(crate) mod read;
mod record;
mod sink;

use std::io;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

use tracing_appender::non_blocking::{NonBlockingBuilder, WorkerGuard};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

pub use record::{FORMAT_VERSION, FirstParty, PrivateJson, RECORD_BYTES, Resource, safe_value};
pub use sink::{Limits, RotatingFile};

pub const FILE_NAME: &str = "host.log";

pub const MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;

pub const ROTATED_LOGS: usize = 3;

pub const MAX_AGE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

pub const QUEUE_RECORDS: usize = 256;

pub const MAINTAIN_EVERY: Duration = Duration::from_secs(24 * 60 * 60);

const FILTER_ENV: &str = "MINICODE_LOG";

pub const FIRST_PARTY: &[&str] = &[
    "minicode_host",
    "minicode_kernel",
    "minicode_protocol",
    "minicode_platform",
    "minicode_runtime",
    "minicode_client",
    "minicode_display",
    "minicode_harness",
    "minicode_integrations",
    "minicode_transcript",
    "minicode_sessions",
    "minicode_testkit",
    "minicode_monitor",
    "minicode_workspace",
    "minicode_git",
    "minicode_terminal",
    "minicode_accounts",
    "minicode_context",
    "minicode_forges",
    "minicode_notifications",
    "minicode_push",
    "minicode_remote",
    "minicode_artifacts",
    "minicode_automations",
    "minicode_inbox",
    "minicode_jobs",
    "minicode_naming",
    "minicode_remote_agents",
    "minicode_agents",
    "minicode_minibot",
    "minicode_organization",
    "minicode_plugins",
];

struct Logging {
    sink: RotatingFile,
    resource: Arc<Resource>,
    guard: Mutex<Option<WorkerGuard>>,
}

static LOGGING: OnceLock<Logging> = OnceLock::new();

pub struct Init<'a> {
    pub logs_dir: &'a Path,
    pub build: &'a str,
    pub boot_id: &'a str,
    pub quiet_stderr: bool,
}

pub fn init(init: Init<'_>) -> io::Result<()> {
    let sink = RotatingFile::open(
        init.logs_dir.join(FILE_NAME),
        Limits {
            max_bytes: MAX_LOG_BYTES,
            rotated: ROTATED_LOGS,
            max_age: MAX_AGE,
        },
        Arc::new(SystemTime::now),
    )?;
    use tracing_subscriber::fmt::MakeWriter as _;
    let (writer, guard) = NonBlockingBuilder::default()
        .buffered_lines_limit(QUEUE_RECORDS)
        .lossy(true)
        .thread_name("minicode-log")
        .finish(sink.make_writer());
    let requested = std::env::var(FILTER_ENV)
        .ok()
        .filter(|text| !text.trim().is_empty());
    let checked = requested.as_deref().map(check_requested);
    let valid = match &checked {
        Some(Ok(_)) => requested.clone(),
        _ => None,
    };
    let filter = build_filter(valid.as_deref()).map_err(io::Error::other)?;
    let resource = Arc::new(Resource {
        build: init.build.to_owned(),
        boot_id: init.boot_id.to_owned(),
        environment_id: OnceLock::new(),
    });
    let layer = PrivateJson::new(writer, Arc::clone(&resource)).with_filter(FirstParty);
    tracing_subscriber::registry()
        .with(filter)
        .with(layer)
        .try_init()
        .map_err(io::Error::other)?;
    let _ = LOGGING.set(Logging {
        sink,
        resource,
        guard: Mutex::new(Some(guard)),
    });
    install_panic_hook(init.quiet_stderr);
    tracing::info!(
        event = "logging.started",
        max_bytes = MAX_LOG_BYTES,
        rotated = ROTATED_LOGS as u64,
        max_age_ms = MAX_AGE.as_millis() as u64,
        queue_records = QUEUE_RECORDS as u64,
        record_bytes = RECORD_BYTES as u64,
        requested = requested.is_some(),
    );
    match checked {
        Some(Err(requested_bytes)) => tracing::warn!(
            event = "logging.filter_invalid",
            requested_bytes,
            "MINICODE_LOG doesn't parse; the baseline filter applies"
        ),
        Some(Ok(ignored)) if ignored > 0 => tracing::warn!(
            event = "logging.filter_ignored",
            directives = ignored,
            "MINICODE_LOG names targets outside Minicode, which are never logged"
        ),
        _ => {}
    }
    Ok(())
}

fn check_requested(text: &str) -> Result<u64, u64> {
    if EnvFilter::builder().with_regex(false).parse(text).is_err() {
        return Err(text.len() as u64);
    }
    let ignored = text
        .split(',')
        .map(str::trim)
        .filter(|directive| !directive.is_empty())
        .filter(|directive| {
            let target = directive
                .split(['=', '['])
                .next()
                .unwrap_or_default()
                .trim();
            let bare_level = target
                .parse::<tracing_subscriber::filter::LevelFilter>()
                .is_ok();
            !target.is_empty() && !bare_level && !record::first_party(target)
        })
        .count();
    Ok(ignored as u64)
}

fn build_filter(requested: Option<&str>) -> Result<EnvFilter, String> {
    let mut directives: Vec<String> = FIRST_PARTY
        .iter()
        .map(|target| format!("{target}=info"))
        .collect();
    if let Some(requested) = requested {
        for directive in requested
            .split(',')
            .map(str::trim)
            .filter(|d| !d.is_empty())
        {
            match directive.parse::<tracing_subscriber::filter::LevelFilter>() {
                Ok(level) => {
                    directives.extend(FIRST_PARTY.iter().map(|target| format!("{target}={level}")))
                }
                Err(_) => directives.push(directive.to_owned()),
            }
        }
    }
    EnvFilter::builder()
        .with_regex(false)
        .parse(directives.join(","))
        .map_err(|error| error.to_string())
}

pub fn set_environment(environment_id: &str) {
    if let Some(logging) = LOGGING.get() {
        let _ = logging
            .resource
            .environment_id
            .set(environment_id.to_owned());
    }
}

pub fn maintain() {
    if let Some(logging) = LOGGING.get() {
        logging.sink.maintain();
    }
}

pub fn shutdown() {
    if let Some(logging) = LOGGING.get() {
        let guard = logging
            .guard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        drop(guard);
    }
}

const PANIC_FRAMES: usize = 3;

fn install_panic_hook(quiet_stderr: bool) {
    std::panic::set_hook(Box::new(move |info| {
        let location = info
            .location()
            .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column()))
            .unwrap_or_default();
        let thread = std::thread::current().name().unwrap_or_default().to_owned();
        let frames = first_party_frames(&std::backtrace::Backtrace::force_capture().to_string());
        let frame = |index: usize| frames.get(index).map(String::as_str).unwrap_or_default();
        tracing::error!(
            event = "daemon.panic",
            location = location.as_str(),
            thread = thread.as_str(),
            frame_1 = frame(0),
            frame_2 = frame(1),
            frame_3 = frame(2),
        );
        if !quiet_stderr {
            eprintln!("minicode-host: panicked at {location}; see host.log");
        }
    }));
}

fn first_party_frames(backtrace: &str) -> Vec<String> {
    backtrace
        .lines()
        .filter_map(|line| line.trim().split_once(": ").map(|(_, name)| name))
        .map(|name| {
            let name = name.split("::{{closure}}").next().unwrap_or(name);
            match name.rsplit_once("::h") {
                Some((head, hash))
                    if hash.len() == 16 && hash.chars().all(|c| c.is_ascii_hexdigit()) =>
                {
                    head
                }
                _ => name,
            }
        })
        .filter(|name| {
            record::first_party(name) && !name.starts_with("minicode_host::daemon::logging")
        })
        .filter(|name| safe_value(name))
        .take(PANIC_FRAMES)
        .map(str::to_owned)
        .collect()
}
