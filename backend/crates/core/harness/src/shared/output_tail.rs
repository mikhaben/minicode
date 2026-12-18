use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Mutex, PoisonError};

use tokio::io::AsyncRead;

use super::jsonl::{HARNESS_LINE_BYTES, LineReader};

use minicode_platform::process::ExitInfo;

const TAIL_LINES: usize = 6;
const TAIL_CHARS: usize = 700;

#[derive(Default)]
pub struct Tail {
    lines: VecDeque<String>,
}

impl Tail {
    pub fn push(&mut self, line: &str) {
        let text = line.trim();
        if text.is_empty() {
            return;
        }
        self.lines
            .push_back(text.chars().take(TAIL_CHARS).collect());
        if self.lines.len() > TAIL_LINES {
            self.lines.pop_front();
        }
    }

    pub fn contains(&self, needle: &str) -> bool {
        self.lines.iter().any(|line| line.contains(needle))
    }

    pub fn text(&self) -> Option<String> {
        if self.lines.is_empty() {
            return None;
        }
        let joined: Vec<&str> = self.lines.iter().map(String::as_str).collect();
        Some(redact(&joined.join("\n")))
    }
}

pub fn exit_message(name: &str, exit: ExitInfo, tail: &Tail) -> String {
    format!("{name} exited{}", exit_detail(exit, tail))
}

pub fn exit_detail(exit: ExitInfo, tail: &Tail) -> String {
    let mut detail = match (exit.code, exit.signal) {
        (Some(code), _) => format!(" (code {code})"),
        (None, Some(signal)) => format!(" (signal {signal})"),
        (None, None) => String::new(),
    };
    if let Some(text) = tail.text() {
        detail.push_str(": ");
        detail.push_str(&text);
    }
    detail
}

pub async fn with_stderr<T>(
    stderr: impl AsyncRead + Unpin,
    work: impl Future<Output = T>,
) -> (T, Tail) {
    let tail = Mutex::new(Tail::default());
    let result = with_stderr_into(stderr, work, &tail).await;
    (
        result,
        tail.into_inner().unwrap_or_else(PoisonError::into_inner),
    )
}

pub async fn with_stderr_into<T>(
    stderr: impl AsyncRead + Unpin,
    work: impl Future<Output = T>,
    tail: &Mutex<Tail>,
) -> T {
    let mut reader = LineReader::new(stderr, HARNESS_LINE_BYTES);
    let mut open = true;
    tokio::pin!(work);
    loop {
        tokio::select! {
            result = &mut work => return result,
            line = reader.next_line(), if open => match line {
                Ok(Some(Ok(line))) => tail.lock().unwrap_or_else(PoisonError::into_inner).push(&String::from_utf8_lossy(line.bytes)),
                Ok(Some(Err(error))) => tail.lock().unwrap_or_else(PoisonError::into_inner).push(&format!("stderr {error}")),
                Ok(None) | Err(_) => open = false,
            },
        }
    }
}

fn ends_value(c: char) -> bool {
    c.is_whitespace() || "\"',;&<>".contains(c)
}

fn redact(text: &str) -> String {
    const PREFIXES: [&str; 11] = [
        "sk-",
        "ghp_",
        "gho_",
        "ghu_",
        "ghs_",
        "ghr_",
        "github_pat_",
        "xox",
        "eyJ",
        "ya29.",
        "AIza",
    ];
    const FIELDS: [&str; 4] = ["api_key", "access_token", "refresh_token", "id_token"];
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let rest = &text[at..];
        let lower_rest = &lower[at..];
        let word_start = text[..at]
            .chars()
            .next_back()
            .is_none_or(|c| !(c.is_alphanumeric() || c == '_' || c == '-'));
        let prefixed = PREFIXES.iter().any(|p| {
            rest.strip_prefix(p)
                .and_then(|after| after.chars().next())
                .is_some_and(|c| !ends_value(c))
        });
        let keep = if word_start && prefixed {
            Some(0)
        } else if word_start
            && let Some(scheme) = ["bearer", "basic"]
                .iter()
                .find(|s| lower_rest.starts_with(*s))
        {
            let spaces = rest[scheme.len()..]
                .chars()
                .take_while(|c| c.is_whitespace())
                .map(char::len_utf8)
                .sum::<usize>();
            (spaces > 0).then(|| skip_quote(rest, scheme.len() + spaces))
        } else if let Some(field) = FIELDS.iter().find(|f| lower_rest.starts_with(*f)) {
            field_value_start(rest, field.len())
        } else {
            None
        };
        let value_start = keep.map(|keep| at + keep);
        let value_len = value_start.map_or(0, |start| {
            text[start..]
                .chars()
                .take_while(|c| !ends_value(*c))
                .map(char::len_utf8)
                .sum::<usize>()
        });
        match value_start {
            Some(start) if value_len > 0 => {
                out.push_str(&text[at..start]);
                out.push_str("[REDACTED]");
                at = start + value_len;
            }
            _ => {
                let c = rest.chars().next().unwrap_or_default();
                out.push(c);
                at += c.len_utf8().max(1);
            }
        }
    }
    out
}

fn skip_quote(text: &str, at: usize) -> usize {
    match text[at..].chars().next() {
        Some('"' | '\'') => at + 1,
        _ => at,
    }
}

fn field_value_start(text: &str, name_len: usize) -> Option<usize> {
    let skip_spaces = |at: usize| {
        at + text[at..]
            .chars()
            .take_while(|c| c.is_whitespace())
            .map(char::len_utf8)
            .sum::<usize>()
    };
    let at = skip_spaces(skip_quote(text, name_len));
    match text[at..].chars().next() {
        Some(':' | '=') => Some(skip_quote(text, skip_spaces(at + 1))),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[tokio::test]
    async fn probe_work_progresses_while_stderr_exceeds_pipe_capacity() {
        let (reader, mut writer) = tokio::io::duplex(1024);
        let (done, received) = tokio::sync::oneshot::channel();
        let producer = tokio::spawn(async move {
            writer
                .write_all(&vec![b'x'; 512 * 1024])
                .await
                .expect("burst");
            writer
                .write_all(b"\nBearer secret-value\n")
                .await
                .expect("diagnostic");
            writer.shutdown().await.expect("close");
            done.send("initialized").expect("work still waiting");
        });
        let (result, tail) =
            with_stderr(reader, async { received.await.expect("stdout answer") }).await;
        assert_eq!(result, "initialized");
        producer.await.expect("producer");
        if let Some(text) = tail.text() {
            assert!(!text.contains("secret-value"));
            assert!(text.len() <= 6 * 700 + 5);
        }
    }
}
