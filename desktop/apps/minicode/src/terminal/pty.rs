use std::time::{Duration, Instant};

use minicode_connection::minicode_protocol::frames::EndReason;
use minicode_connection::minicode_protocol::terminals::{TerminalEvent, TerminalSnapshot};
use minicode_connection::terminal_input::{LossFate, TerminalInputLoss};

pub const RECONNECT_NOTICE_AFTER: Duration = Duration::from_millis(1000);
pub const RECONNECTING: &str = "Reconnecting…";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Shown {
    Clear { truncated: bool },
    Data(Vec<u8>),
    Replayed(Vec<u8>),
    Exit(Option<i32>),
    Error(String),
    Notice(String),
}

fn bytes(count: usize) -> String {
    if count == 1 {
        "1 byte".to_owned()
    } else {
        format!("{count} bytes")
    }
}

pub fn loss_message(loss: TerminalInputLoss) -> String {
    match loss.fate {
        LossFate::Undelivered => format!(
            "{} of input never reached the shell: the terminal is gone.",
            bytes(loss.bytes)
        ),
        LossFate::Unknown => format!(
            "{} of input may not have reached the shell: the terminal lost track of it while disconnected.",
            bytes(loss.bytes)
        ),
    }
}

#[derive(Debug)]
pub struct Feed {
    remote: bool,
    first_snapshot: bool,
    replay_remaining: u64,
    held_exit: Option<Option<i32>>,
    failure: Option<String>,
    exited: bool,
    reconnect_at: Option<Instant>,
    closed: bool,
}

impl Feed {
    pub fn new(remote: bool) -> Feed {
        Feed {
            remote,
            first_snapshot: true,
            replay_remaining: 0,
            held_exit: None,
            failure: None,
            exited: false,
            reconnect_at: None,
            closed: false,
        }
    }

    pub fn exited(&self) -> bool {
        self.exited
    }

    pub fn closed(&self) -> bool {
        self.closed
    }

    fn release_exit_after_replay(&mut self, shown: &mut Vec<Shown>) {
        if self.replay_remaining == 0
            && let Some(code) = self.held_exit.take()
        {
            shown.push(Shown::Exit(code));
        }
    }

    pub fn snapshot(&mut self, snapshot: &TerminalSnapshot) -> Vec<Shown> {
        self.failure = None;
        self.reconnect_at = None;
        self.replay_remaining = snapshot.replay_bytes;
        self.held_exit = snapshot.exit.map(|exit| exit.code);
        if snapshot.exit.is_some() {
            self.exited = true;
        }
        let mut shown = Vec::new();
        if self.first_snapshot || self.replay_remaining > 0 || snapshot.end == 0 {
            shown.push(Shown::Clear {
                truncated: snapshot.truncated,
            });
        }
        self.first_snapshot = false;
        self.release_exit_after_replay(&mut shown);
        shown
    }

    pub fn replay(&mut self, bytes: &[u8]) -> Vec<Shown> {
        let mut shown = vec![Shown::Replayed(bytes.to_vec())];
        self.replay_remaining = self.replay_remaining.saturating_sub(bytes.len() as u64);
        self.release_exit_after_replay(&mut shown);
        shown
    }

    pub fn output(&mut self, bytes: &[u8]) -> Vec<Shown> {
        vec![Shown::Data(bytes.to_vec())]
    }

    pub fn event(&mut self, event: &TerminalEvent) -> Vec<Shown> {
        match event.exit {
            Some(exit) => {
                self.exited = true;
                vec![Shown::Exit(exit.code)]
            }
            None => Vec::new(),
        }
    }

    pub fn lost(&mut self, loss: TerminalInputLoss) -> Vec<Shown> {
        if loss.fate == LossFate::Undelivered {
            self.exited = true;
        }
        vec![Shown::Error(loss_message(loss))]
    }

    pub fn error(&mut self, message: String) {
        self.failure = Some(message);
    }

    pub fn end(&mut self, reason: EndReason, now: Instant) -> Vec<Shown> {
        if self.remote && reason == EndReason::EnvironmentOffline {
            self.reconnect_at = Some(now + RECONNECT_NOTICE_AFTER);
            return Vec::new();
        }
        self.closed = true;
        self.reconnect_at = None;
        match reason {
            EndReason::NotFound => {
                self.exited = true;
                vec![Shown::Exit(None)]
            }
            EndReason::Unsubscribed => Vec::new(),
            other => vec![Shown::Error(format!(
                "Terminal ended: {}",
                self.failure.as_deref().unwrap_or(other.as_str())
            ))],
        }
    }

    pub fn next_wake(&self) -> Option<Instant> {
        self.reconnect_at
    }

    pub fn wake(&mut self, now: Instant) -> Vec<Shown> {
        match self.reconnect_at {
            Some(at) if now >= at => {
                self.reconnect_at = None;
                vec![Shown::Notice(RECONNECTING.to_owned())]
            }
            _ => Vec::new(),
        }
    }
}
