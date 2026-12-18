use std::backtrace::Backtrace;
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::{Mutex, Once, PoisonError};

const FILE_NAME: &str = "panics.log";
const MAX_BYTES: usize = 1024 * 1024;
static INSTALLED: Once = Once::new();
static WRITING: Mutex<()> = Mutex::new(());

pub(super) fn install(root: &Path) {
    INSTALLED.call_once(|| {
        let root = root.to_owned();
        let previous = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let message = info
                .payload()
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| info.payload().downcast_ref::<String>().map(String::as_str))
                .unwrap_or("<non-string panic payload>");
            let location = info
                .location()
                .map(|location| location.to_string())
                .unwrap_or_else(|| "<unknown>".into());
            let thread = std::thread::current();
            let name = thread.name().unwrap_or("<unnamed>");
            let report = format!(
                "--- panic ---\nlocation: {location}\nthread: {name}\nbacktrace:\n{}\nmessage: {message}\n",
                Backtrace::force_capture()
            );
            if let Err(error) = append(&root, &report) {
                eprintln!("cannot write panic log {}: {error}", root.join(FILE_NAME).display());
            }
            previous(info);
        }));
    });
}

fn bounded_report(report: &str) -> String {
    if report.len() <= MAX_BYTES {
        return report.to_owned();
    }
    let suffix = format!(
        "\n[panic report truncated: actual {} bytes, panics.log limit {MAX_BYTES} bytes]\n",
        report.len()
    );
    let mut end = MAX_BYTES - suffix.len();
    while !report.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{suffix}", &report[..end])
}

fn append(root: &Path, report: &str) -> io::Result<()> {
    let _writing = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    fs::create_dir_all(root)?;
    let path = root.join(FILE_NAME);
    if fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
        return Err(io::Error::other("panics.log must not be a symbolic link"));
    }
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    file.try_lock().map_err(io::Error::other)?;
    let report = bounded_report(report);
    let budget = MAX_BYTES - report.len();
    let start = file.metadata()?.len().saturating_sub(budget as u64);
    file.seek(SeekFrom::Start(start))?;
    let mut kept = Vec::new();
    (&mut file).take(budget as u64).read_to_end(&mut kept)?;
    if start > 0 {
        let first_line = kept
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(kept.len(), |at| at + 1);
        kept.drain(..first_line);
    }
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(&kept)?;
    file.write_all(report.as_bytes())?;
    file.sync_data()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::process::Command;

    const CHILD: &str = "MINICODE_PANIC_LOG_TEST_CHILD";

    #[test]
    fn a_spawned_threads_panic_is_logged_under_an_isolated_data_root() {
        if std::env::var_os(CHILD).is_some() {
            let root = tempfile::tempdir().expect("an isolated panic data root");
            install(root.path());
            let panicked = std::thread::Builder::new()
                .name("panic-log-probe".into())
                .spawn(|| panic!("synthetic startup panic"))
                .expect("the isolated panic thread")
                .join();
            assert!(panicked.is_err(), "the hook must not swallow the panic");
            let log = fs::read_to_string(root.path().join(FILE_NAME)).expect("the panic log");
            assert!(log.contains("synthetic startup panic"), "{log}");
            assert!(log.contains("thread: panic-log-probe"), "{log}");
            assert!(log.contains(&format!("location: {}:", file!())), "{log}");
            let backtrace = log
                .split_once("backtrace:\n")
                .expect("a forced backtrace")
                .1;
            assert!(backtrace.contains("panic_log::"), "{log}");
            return;
        }
        let output = Command::new(std::env::current_exe().expect("the test executable"))
            .args([
                "--exact",
                "panic_log::tests::a_spawned_threads_panic_is_logged_under_an_isolated_data_root",
                "--nocapture",
            ])
            .env(CHILD, "1")
            .env("RUST_BACKTRACE", "0")
            .output()
            .expect("the isolated hook subprocess");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(
            stderr.contains("synthetic startup panic"),
            "the previous hook still runs: {stderr}"
        );
    }

    #[test]
    fn the_log_appends_until_full_then_keeps_the_newest_bytes_within_its_named_limit() {
        let root = tempfile::tempdir().expect("an isolated bounded panic data root");
        append(root.path(), "first panic\n").expect("first panic");
        append(root.path(), "second panic\n").expect("second panic");
        let path = root.path().join(FILE_NAME);
        assert_eq!(
            fs::read_to_string(&path).expect("both panics"),
            "first panic\nsecond panic\n"
        );
        let huge = format!("oldest panic\n{}\n", "ø".repeat(MAX_BYTES));
        append(root.path(), &huge).expect("bounded oversized panic");
        let log = fs::read_to_string(&path).expect("oversized panic stays valid UTF-8");
        assert!(
            log.len() <= MAX_BYTES,
            "actual={}, limit={MAX_BYTES}",
            log.len()
        );
        assert!(log.contains("truncated"), "{log}");
        append(root.path(), "newest panic\n").expect("newest panic");
        let log = fs::read_to_string(&path).expect("bounded panic history");
        assert!(
            log.len() <= MAX_BYTES,
            "actual={}, limit={MAX_BYTES}",
            log.len()
        );
        assert!(log.ends_with("newest panic\n"));
        assert!(!log.contains("oldest panic"));
    }
}
