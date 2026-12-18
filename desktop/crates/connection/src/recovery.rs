use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{FutureExt, StreamExt, select_biased};
use gpui::{App, AsyncApp, Task};
use minicode_client::{ClientOptions, Observed};
use tokio::task::JoinHandle;

use crate::link::{Link, MachineStatus};

pub(crate) const PROBE_WITHIN: Duration = Duration::from_secs(6);
const IDLE: Duration = Duration::from_secs(10);
const PAUSED_FACTOR: u32 = 3;

pub(crate) type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

pub(crate) fn wall_clock() -> Clock {
    let epoch = std::time::SystemTime::now();
    let start = Instant::now();
    Arc::new(
        move || match std::time::SystemTime::now().duration_since(epoch) {
            Ok(elapsed) => start + elapsed,
            Err(before) => start - before.duration(),
        },
    )
}

#[derive(serde::Deserialize)]
struct FrameTag<'a> {
    #[serde(borrow)]
    t: std::borrow::Cow<'a, str>,
}

fn answers_probe(text: &str) -> bool {
    if let Some(rest) = text.strip_prefix(r#"{"t":""#)
        && let Some((tag, _)) = rest.split_once('"')
        && !tag.contains('\\')
    {
        return tag != "bye";
    }
    serde_json::from_str::<FrameTag>(text).is_ok_and(|frame| frame.t != "bye")
}

pub(crate) enum Event {
    Inbound(Instant),
    Wake(bool),
    Online(bool),
}

struct Probe(JoinHandle<()>);

impl Drop for Probe {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(crate) struct Recovery {
    sender: UnboundedSender<Event>,
    _task: Task<()>,
}

struct Health {
    received: Instant,
    probe: Option<Instant>,
}

impl Health {
    fn new(now: Instant) -> Self {
        Self {
            received: now,
            probe: None,
        }
    }

    fn due(&self) -> Instant {
        self.probe
            .map_or(self.received + IDLE, |armed| armed + PROBE_WITHIN)
    }

    fn probe(&mut self, now: Instant, short: bool) -> bool {
        if self.probe.is_some() || (!short && now.saturating_duration_since(self.received) < IDLE) {
            return false;
        }
        self.probe = Some(now);
        true
    }

    fn expired(&mut self, now: Instant) -> bool {
        let Some(armed) = self.probe else {
            return false;
        };
        if now.saturating_duration_since(armed) > PROBE_WITHIN * PAUSED_FACTOR {
            self.probe = Some(now);
            return false;
        }
        now >= self.due()
    }
}

impl Recovery {
    pub(crate) fn prepare(options: &mut ClientOptions, now: Clock) -> UnboundedReceiver<Event> {
        let (sender, receiver) = unbounded();
        let previous = options.observer.take();
        options.observer = Some(std::sync::Arc::new(move |frame| {
            let answer = match frame {
                Observed::Received(text) => answers_probe(text),
                Observed::ReceivedBinary(_) => true,
                _ => false,
            };
            if answer {
                let _ = sender.unbounded_send(Event::Inbound(now()));
            }
            if let Some(previous) = &previous {
                previous(frame);
            }
        }));
        receiver
    }

    pub(crate) fn new(
        link: Link,
        mut inbound: UnboundedReceiver<Event>,
        now: Clock,
        checking: impl Fn(bool, &mut AsyncApp) + 'static,
        cx: &mut App,
    ) -> Self {
        let (sender, mut events) = unbounded();
        let clock = cx.background_executor().clone();
        let task = cx.spawn(async move |cx| {
            let mut status = link.status();
            let mut health = matches!(status, MachineStatus::Open { .. }).then(|| Health::new(now()));
            let mut _probe: Option<Probe> = None;
            let mut reported = false;
            let mut online = true;
            loop {
                if _probe.is_some() && !reported {
                    reported = true;
                    checking(true, cx);
                }
                let timer = async {
                    match &health {
                        Some(health) => clock.timer(health.due().saturating_duration_since(now())).await,
                        None => std::future::pending().await,
                    }
                };
                let event = select_biased! {
                    inbound = inbound.next().fuse() => {
                        let Some(inbound) = inbound else { return };
                        inbound
                    },
                    status_changed = link.status_changed(&status).fuse() => {
                        if status_changed == status { return; }
                        status = status_changed;
                        health = matches!(status, MachineStatus::Open { .. }).then(|| Health::new(now()));
                        _probe = None;
                        reported = false;
                        continue;
                    },
                    event = events.next().fuse() => {
                        let Some(event) = event else { return };
                        event
                    },
                    () = timer.fuse() => {
                        let health = health.as_mut().expect("an open link armed the timer");
                        if health.expired(now()) {
                            link.expire_probe();
                            health.probe = None;
                            health.received = now();
                            _probe = None;
                        } else if health.probe(now(), false) {
                            _probe = link.probe().map(Probe);
                        }
                        continue;
                    },
                };
                match event {
                    Event::Inbound(now) => {
                        if let Some(health) = &mut health {
                            health.received = now;
                            health.probe = None;
                            _probe = None;
                        }
                        if reported {
                            reported = false;
                            checking(false, cx);
                        }
                    }
                    Event::Online(value) => {
                        online = value;
                        link.set_online(value);
                        if let Some(health) = &mut health
                            && health.probe(now(), !value) {
                                _probe = link.probe().map(Probe);
                            }
                    }
                    Event::Wake(short) => {
                        link.wake(short);
                        if online && let Some(health) = &mut health
                            && health.probe(now(), short) {
                                _probe = link.probe().map(Probe);
                            }
                    }
                }
            }
        });
        Self {
            sender,
            _task: task,
        }
    }

    pub(crate) fn wake(&self, short: bool) {
        let _ = self.sender.unbounded_send(Event::Wake(short));
    }

    pub(crate) fn set_online(&self, online: bool) {
        let _ = self.sender.unbounded_send(Event::Online(online));
    }
}

#[cfg(test)]
mod tests {
    use super::answers_probe;

    #[test]
    fn a_goodbye_in_any_valid_json_layout_never_answers_a_probe() {
        for goodbye in [
            r#"{"t":"bye","reason":"shutdown","message":"stopping","supported":[1]}"#,
            r#"{"reason":"shutdown","t":"bye","message":"stopping","supported":[1]}"#,
            r#" { "t" : "bye", "reason": "shutdown", "message": "stopping", "supported": [1] }"#,
            "{\n  \"supported\": [1],\n  \"message\": \"newer app\",\n  \"reason\": \"protocol_mismatch\",\n  \"t\": \"bye\"\n}",
            r#"{"message":"a second hello","reason":"duplicate_hello","t":"bye"}"#,
        ] {
            assert!(!answers_probe(goodbye), "{goodbye}");
        }
    }

    #[test]
    fn an_ordinary_frame_in_any_layout_answers_a_probe_and_text_that_is_not_json_does_not() {
        for answer in [
            r#"{"t":"res","id":3,"ok":{}}"#,
            r#"{"id":3,"t":"res","ok":{"text":"{\"t\":\"bye\"}"}}"#,
            r#" { "t" : "evt", "id": 4, "data": {"t":"bye"} }"#,
            r#"{"t":"part","of":2,"seq":0,"data":"{\"t\":\"bye\""}"#,
            r#"{"t":"snap","id":5,"data":{"reason":"bye"}}"#,
        ] {
            assert!(answers_probe(answer), "{answer}");
        }
        for garbage in ["", "not json", r#"{"t":"bye""#, r#"["t","res"]"#] {
            assert!(!answers_probe(garbage), "{garbage:?}");
        }
    }
}
