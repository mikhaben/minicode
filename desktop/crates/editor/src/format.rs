use rquickjs::{Context, Function, Promise, Runtime};
use serde::Deserialize;
use std::sync::mpsc;
use std::sync::{Arc, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

pub use minicode_syntax::editor::MAX_FORMAT_CHARS;
pub const FORMAT_DEADLINE: Duration = Duration::from_millis(DEADLINE_MS);
const DEADLINE_MS: u64 = 23_000;
const BUNDLE: &str = include_str!("../assets/native-format.js");
const MEMORY_LIMIT: usize = 512 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FormatOutcome {
    Formatted { text: String, cursor: usize },
    TooLarge { limit: usize, actual: usize },
    Skipped,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
enum Wire {
    Formatted { text: String, cursor: usize },
    TooLarge { limit: usize, actual: usize },
    Skipped,
}

pub type Log = Arc<dyn Fn(&str) + Send + Sync>;

struct Job {
    path: String,
    text: String,
    cursor: usize,
    reply: mpsc::Sender<FormatOutcome>,
}

pub struct Formatter {
    jobs: Mutex<mpsc::Sender<Job>>,
}

impl Formatter {
    pub fn new(bundle: &'static str, deadline: Duration, log: Log) -> Self {
        let (jobs, receiver) = mpsc::channel::<Job>();
        let spawned = thread::Builder::new()
            .name("minicode-format".into())
            .spawn(move || worker(bundle, deadline, log, receiver));
        if let Err(error) = spawned {
            tracing::warn!("format worker failed to start: {error}");
        }
        Self {
            jobs: Mutex::new(jobs),
        }
    }

    pub fn shared() -> &'static Formatter {
        static SHARED: OnceLock<Formatter> = OnceLock::new();
        SHARED.get_or_init(|| {
            Formatter::new(
                BUNDLE,
                FORMAT_DEADLINE,
                Arc::new(|line| tracing::warn!("{line}")),
            )
        })
    }

    pub fn format(&self, path: &str, text: &str, cursor: usize) -> FormatOutcome {
        let actual = text.encode_utf16().count();
        if actual > MAX_FORMAT_CHARS {
            return FormatOutcome::TooLarge {
                limit: MAX_FORMAT_CHARS,
                actual,
            };
        }
        let (reply, answer) = mpsc::channel();
        let job = Job {
            path: path.to_owned(),
            text: text.to_owned(),
            cursor: utf16_of(text, cursor),
            reply,
        };
        let sent = self
            .jobs
            .lock()
            .map(|jobs| jobs.send(job).is_ok())
            .unwrap_or(false);
        if !sent {
            return FormatOutcome::Skipped;
        }
        answer.recv().unwrap_or(FormatOutcome::Skipped)
    }
}

pub fn format(path: &str, text: &str, cursor: usize) -> FormatOutcome {
    Formatter::shared().format(path, text, cursor)
}

pub fn deadline_message(deadline: Duration, path: &str) -> String {
    format!(
        "format skipped: no result within {} ms for {path}",
        deadline.as_millis()
    )
}

struct Engine {
    _runtime: Runtime,
    context: Context,
    started: Arc<Mutex<Instant>>,
}

fn engine(bundle: &str, deadline: Duration) -> Option<Engine> {
    let runtime = Runtime::new().ok()?;
    runtime.set_memory_limit(MEMORY_LIMIT);
    runtime.set_max_stack_size(8 * 1024 * 1024);
    let started = Arc::new(Mutex::new(Instant::now()));
    let clock = started.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        clock
            .lock()
            .map(|at| at.elapsed() > deadline)
            .unwrap_or(true)
    })));
    let context = Context::full(&runtime).ok()?;
    context
        .with(|ctx| ctx.eval::<(), _>(bundle))
        .map_err(|error| tracing::warn!("format bundle failed to load: {error}"))
        .ok()?;
    Some(Engine {
        _runtime: runtime,
        context,
        started,
    })
}

fn worker(bundle: &'static str, deadline: Duration, log: Log, jobs: mpsc::Receiver<Job>) {
    let mut current: Option<Engine> = None;
    for job in jobs {
        if current.is_none() {
            current = engine(bundle, deadline);
        }
        let Some(engine) = current.as_ref() else {
            let _ = job.reply.send(FormatOutcome::Skipped);
            continue;
        };
        if let Ok(mut started) = engine.started.lock() {
            *started = Instant::now();
        }
        let begun = Instant::now();
        let result = engine.context.with(|ctx| -> rquickjs::Result<String> {
            let function: Function = ctx.globals().get("minicodeFormat")?;
            let promise: Promise =
                function.call((job.path.as_str(), job.text.as_str(), job.cursor))?;
            let value: rquickjs::Value = promise.finish()?;
            let json: Function = ctx.eval("(value) => JSON.stringify(value)")?;
            json.call((value,))
        });
        let outcome = match result {
            Ok(json) => match serde_json::from_str::<Wire>(&json) {
                Ok(Wire::Formatted { text, cursor }) => FormatOutcome::Formatted {
                    cursor: byte_of(&text, cursor),
                    text,
                },
                Ok(Wire::TooLarge { limit, actual }) => FormatOutcome::TooLarge { limit, actual },
                Ok(Wire::Skipped) | Err(_) => FormatOutcome::Skipped,
            },
            Err(_) => {
                if begun.elapsed() >= deadline {
                    log(&deadline_message(deadline, &job.path));
                }
                current = None;
                FormatOutcome::Skipped
            }
        };
        let _ = job.reply.send(outcome);
    }
}

fn utf16_of(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    let byte = (0..=byte)
        .rev()
        .find(|at| text.is_char_boundary(*at))
        .unwrap_or(0);
    text[..byte].encode_utf16().count()
}

fn byte_of(text: &str, unit: usize) -> usize {
    let mut units = 0;
    for (at, ch) in text.char_indices() {
        if units >= unit {
            return at;
        }
        units += ch.len_utf16();
    }
    text.len()
}
