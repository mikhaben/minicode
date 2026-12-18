use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{AsyncApp, BackgroundExecutor, ForegroundExecutor, Task};
use minicode_client::Step;
use minicode_protocol::binary::InputKind;
use minicode_protocol::terminals::{TerminalTopic, TerminalTopicParams};
use minicode_protocol::{ErrorCode, WireError};

use crate::link::{CommandError, Link, LinkInput};
use crate::terminal_input::{AttachmentSink, Scheduler, TerminalLink, TerminalOpener};

pub struct GpuiScheduler {
    foreground: ForegroundExecutor,
    background: BackgroundExecutor,
    timers: Rc<RefCell<HashMap<u64, Task<()>>>>,
}

impl GpuiScheduler {
    pub fn new(foreground: ForegroundExecutor, background: BackgroundExecutor) -> Self {
        Self {
            foreground,
            background,
            timers: Rc::default(),
        }
    }
}

impl Scheduler for GpuiScheduler {
    fn set_timeout(&self, id: u64, delay: Duration, fire: Box<dyn FnOnce()>) {
        let background = self.background.clone();
        let timers = self.timers.clone();
        let task = self.foreground.spawn(async move {
            background.timer(delay).await;
            timers.borrow_mut().remove(&id);
            fire();
        });
        self.timers.borrow_mut().insert(id, task);
    }

    fn clear_timeout(&self, id: u64) {
        self.timers.borrow_mut().remove(&id);
    }
}

fn wire(error: CommandError) -> WireError {
    match error {
        CommandError::Server(error) => error,
        other => WireError {
            code: ErrorCode::Unavailable,
            reason: None,
            message: other.to_string(),
            retryable: true,
            uncertain: false,
            limit: None,
            current: None,
        },
    }
}

pub struct LinkOpener {
    pub link: Link,
    pub cx: AsyncApp,
}

struct LinkTerminal {
    input: LinkInput,
    follow: RefCell<Option<Task<()>>>,
}

impl TerminalLink for LinkTerminal {
    fn input(&self, bytes: &[u8], kind: InputKind) {
        self.input.send(bytes, kind);
    }

    fn close(&self) {
        self.follow.borrow_mut().take();
    }
}

impl TerminalOpener for LinkOpener {
    fn open(&self, params: TerminalTopicParams, sink: AttachmentSink) -> Rc<dyn TerminalLink> {
        let (mut steps, input) = match self.link.subscribe_with_input::<TerminalTopic>(params) {
            Ok(opened) => opened,
            Err(error) => {
                sink.error(wire(error));
                let (input, _) = tokio::sync::mpsc::unbounded_channel();
                return Rc::new(LinkTerminal {
                    input: LinkInput::from(input),
                    follow: RefCell::default(),
                });
            }
        };
        let follow = self.cx.spawn(async move |_| {
            while let Some(step) = steps.next().await {
                match step {
                    Ok(Step::Snapshot { data, cursor }) => sink.snapshot(data, cursor),
                    Ok(Step::Event { data, cursor }) => sink.event(data, cursor),
                    Ok(Step::Bytes { offset, bytes }) => sink.output(offset, bytes.to_vec()),
                    Ok(Step::Replay { bytes }) => sink.replay(bytes.to_vec()),
                    Ok(Step::End {
                        reason,
                        resume_cursor,
                        ..
                    }) => sink.end(reason, resume_cursor),
                    Err(error) => sink.error(wire(error)),
                }
            }
        });
        Rc::new(LinkTerminal {
            input,
            follow: RefCell::new(Some(follow)),
        })
    }
}
