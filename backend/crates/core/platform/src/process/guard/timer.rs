use std::io;
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::ptr;
use std::time::Duration;

use rustix::event::kqueue::{Event, EventFilter, EventFlags, kevent, kqueue};
use rustix::io::{FdFlags, fcntl_setfd};
use tokio::io::Interest;
use tokio::io::unix::AsyncFd;
use tokio::time::{Instant, sleep_until};

use super::{TRACK_INTERVAL, report};

const MISSED_TICK_TOLERANCE: Duration = Duration::from_millis(5);

pub(super) struct Tracking {
    deadline: Instant,
    timer: Option<AsyncFd<OwnedFd>>,
}

impl Tracking {
    pub(super) fn new(deadline: Instant) -> Self {
        let timer = open_timer().inspect_err(log_timer_error).ok();
        Self { deadline, timer }
    }

    pub(super) async fn tick(&mut self) {
        if let Some(timer) = &self.timer
            && let Err(error) = wait(timer, self.deadline).await
        {
            log_timer_error(&error);
            self.timer = None;
        }
        if self.timer.is_none() {
            sleep_until(self.deadline).await;
        }
        let now = Instant::now();
        let base = if now > self.deadline + MISSED_TICK_TOLERANCE {
            now
        } else {
            self.deadline
        };
        self.deadline = base + TRACK_INTERVAL;
    }
}

fn log_timer_error(error: &io::Error) {
    report(&format!("cannot use the tracking timer: {error}"));
}

fn open_timer() -> io::Result<AsyncFd<OwnedFd>> {
    let queue = kqueue()?;
    fcntl_setfd(&queue, FdFlags::CLOEXEC)?;
    AsyncFd::with_interest(queue, Interest::READABLE)
}

#[allow(
    unsafe_code,
    reason = "the guard's private kqueue contains only a timer event"
)]
async fn wait(timer: &AsyncFd<OwnedFd>, deadline: Instant) -> io::Result<()> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Ok(());
    }
    let event = Event::new(
        EventFilter::Timer {
            ident: 1,
            timer: Some(remaining),
        },
        EventFlags::ADD | EventFlags::ONESHOT,
        ptr::null_mut(),
    );
    let no_events: &mut [Event] = &mut [];
    unsafe { kevent(timer.get_ref(), &[event], no_events, Some(Duration::ZERO)) }?;
    loop {
        let mut ready = timer.readable().await?;
        let mut events = [MaybeUninit::<Event>::uninit()];
        let (events, _) =
            unsafe { kevent(timer.get_ref(), &[], &mut events[..], Some(Duration::ZERO)) }?;
        ready.clear_ready();
        if !events.is_empty() {
            return Ok(());
        }
    }
}
