use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use super::ssh::SSH_OUTPUT_BYTES;

pub const LOG_TAIL_LINES: usize = 40;

pub const LOG_TAIL_BYTES: u64 = SSH_OUTPUT_BYTES / 2;

pub fn log_tail(path: &Path) -> Vec<String> {
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let Ok(length) = file.metadata().map(|metadata| metadata.len()) else {
        return Vec::new();
    };
    let from = length.saturating_sub(LOG_TAIL_BYTES + 1);
    let mut bytes = Vec::new();
    let read = file
        .seek(SeekFrom::Start(from))
        .and_then(|_| file.take(LOG_TAIL_BYTES + 1).read_to_end(&mut bytes));
    if read.is_err() {
        return Vec::new();
    }
    let window = if from == 0 {
        &bytes[..]
    } else {
        match bytes.iter().position(|&byte| byte == b'\n') {
            Some(newline) => &bytes[newline + 1..],
            None => &[],
        }
    };
    let text = String::from_utf8_lossy(window);
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    let skip = lines.len().saturating_sub(LOG_TAIL_LINES);
    lines[skip..]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new() -> Scratch {
            let path = std::env::temp_dir()
                .join(format!("mc-remote-log-{}", uuid::Uuid::new_v4().simple()));
            std::fs::create_dir(&path).unwrap();
            Scratch(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn the_last_lines_of_a_short_log_and_none_of_a_missing_one() {
        let scratch = Scratch::new();
        let path = scratch.0.join("host.log");
        assert!(log_tail(&path).is_empty());
        std::fs::write(&path, "one\ntwo\n").unwrap();
        assert_eq!(log_tail(&path), ["one", "two"]);
        let many: String = (1..=50).map(|line| format!("{line}\n")).collect();
        std::fs::write(&path, many).unwrap();
        let expected: Vec<String> = (11..=50).map(|line| line.to_string()).collect();
        assert_eq!(log_tail(&path), expected);
    }

    #[test]
    fn a_long_log_is_read_only_from_its_end_and_prints_whole_lines() {
        let scratch = Scratch::new();
        let path = scratch.0.join("host.log");
        let bound = usize::try_from(LOG_TAIL_BYTES).unwrap();
        let mut log = vec![b'x'; 4 * bound];
        log.extend_from_slice(b"\nlast\n");
        std::fs::write(&path, &log).unwrap();
        assert_eq!(log_tail(&path), ["last"]);

        let whole = format!("{}\n", "w".repeat(bound - 1));
        let mut log = b"cut\n".repeat(bound);
        log.extend_from_slice(whole.as_bytes());
        std::fs::write(&path, &log).unwrap();
        assert_eq!(log_tail(&path), [whole.trim_end()]);
    }
}
