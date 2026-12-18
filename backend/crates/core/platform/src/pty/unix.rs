use std::collections::VecDeque;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use bytes::Bytes;
use portable_pty::{MasterPty, SlavePty};
use rustix::event::{PollFd, PollFlags, Timespec};
use rustix::fs::{Mode, OFlags};
use rustix::io::{Errno, FdFlags};
use rustix::termios::Winsize;

use super::{
    Batcher, OUTPUT_BATCH_BYTES, OUTPUT_BATCH_DELAY, PtyError, PtyEvents, PtyHandle, PtyPair,
    PtySize, READ_CHUNK_BYTES, ResizeError, ResizeOutcome, State, lock,
};
use minicode_kernel::testing::pause;

pub struct PtyMaster {
    fd: OwnedFd,
    size: PtySize,
    portable: Box<dyn MasterPty + Send>,
}

pub struct PtySlave {
    name: Option<PathBuf>,
    _portable: Box<dyn SlavePty + Send>,
}

pub(crate) fn open(size: PtySize) -> Result<PtyPair, PtyError> {
    let pair = portable_pty::native_pty_system()
        .openpty(size.to_portable())
        .map_err(|err| PtyError::Unavailable(format!("{err:#}")))?;
    let fd = duplicate_master(pair.master.as_ref())?;
    let name = pair.master.tty_name();
    Ok(PtyPair {
        master: PtyMaster {
            fd,
            size,
            portable: pair.master,
        },
        slave: PtySlave {
            name,
            _portable: pair.slave,
        },
    })
}

#[allow(
    unsafe_code,
    reason = "portable-pty exposes its master only as a raw descriptor, borrowed here to duplicate it"
)]
fn duplicate_master(master: &dyn MasterPty) -> Result<OwnedFd, PtyError> {
    let raw = master
        .as_raw_fd()
        .ok_or_else(|| PtyError::Unavailable("the PTY master has no descriptor".to_owned()))?;
    let borrowed = unsafe { BorrowedFd::borrow_raw(raw) };
    let fd = rustix::io::fcntl_dupfd_cloexec(borrowed, 0)
        .map_err(|err| io_error("duplicating the PTY master", err))?;
    rustix::io::ioctl_fionbio(&fd, true)
        .map_err(|err| io_error("making the PTY master non-blocking", err))?;
    Ok(fd)
}

impl PtySlave {
    pub fn open_fd(&self) -> Result<OwnedFd, PtyError> {
        let name = self.name.as_ref().ok_or(PtyError::SlaveName)?;
        rustix::fs::open(
            name,
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|err| io_error("opening the PTY slave", err))
    }
}

impl PtyMaster {
    pub fn start(self, name: &str, events: PtyEvents) -> Result<PtyHandle, PtyError> {
        let PtyMaster { fd, size, portable } = self;
        drop(portable);
        let (wake_rx, wake_tx) = wake_pipe()?;
        let master = Arc::new(fd);
        let state = Arc::new(State::new(
            size,
            Shared {
                wake_tx: Mutex::new(Some(wake_tx)),
                master: Mutex::new(Some(Arc::clone(&master))),
            },
        ));
        let actor = Actor {
            state: Arc::clone(&state),
            master,
            wake_rx,
            events,
            batcher: Batcher::new(OUTPUT_BATCH_BYTES, OUTPUT_BATCH_DELAY),
            queue: VecDeque::new(),
            offset: 0,
            applied: size,
        };
        let thread = std::thread::Builder::new()
            .name(format!("mc-pty-{name}"))
            .spawn(move || actor.run())
            .map_err(|source| PtyError::Io {
                what: "starting the PTY thread",
                source,
            })?;
        Ok(PtyHandle::new(state, thread))
    }
}

pub(crate) struct Shared {
    wake_tx: Mutex<Option<OwnedFd>>,
    master: Mutex<Option<Arc<OwnedFd>>>,
}

impl Shared {
    pub(crate) fn wake_actor(&self) {
        if let Some(wake_tx) = lock(&self.wake_tx).as_ref() {
            let _ = rustix::io::write(wake_tx, &[1]);
        }
    }

    pub(crate) fn wake_input(&self) {
        self.wake_actor();
    }

    #[allow(
        unsafe_code,
        reason = "rustix's tcgetpgrp builds a non-zero Pid from the 0 macOS reports for a master with no foreground group"
    )]
    pub(crate) fn foreground_pgid(&self) -> Option<u32> {
        let master = lock(&self.master).clone()?;
        let pgid = unsafe { libc::tcgetpgrp(master.as_raw_fd()) };
        u32::try_from(pgid).ok().filter(|pgid| *pgid > 0)
    }
}

fn wake_pipe() -> Result<(OwnedFd, OwnedFd), PtyError> {
    let (rx, tx) =
        rustix::pipe::pipe().map_err(|err| io_error("creating the PTY wake pipe", err))?;
    for fd in [&rx, &tx] {
        rustix::io::fcntl_setfd(fd, FdFlags::CLOEXEC)
            .and_then(|()| rustix::io::ioctl_fionbio(fd, true))
            .map_err(|err| io_error("configuring the PTY wake pipe", err))?;
    }
    Ok((rx, tx))
}

struct Actor {
    state: Arc<State>,
    master: Arc<OwnedFd>,
    wake_rx: OwnedFd,
    events: PtyEvents,
    batcher: Batcher,
    queue: VecDeque<Bytes>,
    offset: usize,
    applied: PtySize,
}

enum Flow {
    Continue,
    End(Option<io::Error>),
}

struct Ready {
    read: bool,
    write: bool,
    wake: bool,
}

impl Actor {
    fn run(mut self) {
        let mut buf = vec![0u8; READ_CHUNK_BYTES];
        let end = loop {
            pause("pty.actor.before_controls");
            if self.state.shutdown_requested() {
                break None;
            }
            self.apply_resize();
            self.queue.append(&mut self.state.input.take_all());
            self.write_pending();
            if let Some(batch) = self.batcher.due(Instant::now()) {
                (self.events.output)(&batch);
            }
            let ready = match self.wait() {
                Ok(ready) => ready,
                Err(Errno::INTR) => continue,
                Err(err) => break Some(err.into()),
            };
            if ready.wake {
                self.drain_wake();
            }
            if ready.read
                && let Flow::End(end) = self.read(&mut buf)
            {
                break end;
            }
            if ready.write {
                self.write_pending();
            }
        };
        self.finish(end);
    }

    fn apply_resize(&mut self) {
        let Some((size, reply)) = lock(&self.state.resize).pending.take() else {
            return;
        };
        if size == self.applied {
            let _ = reply.send(Ok(ResizeOutcome::Applied));
            return;
        }
        let winsize = Winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        let result = loop {
            match rustix::termios::tcsetwinsize(&*self.master, winsize) {
                Err(Errno::INTR) => continue,
                Ok(()) => {
                    self.applied = size;
                    self.state
                        .applied_size
                        .store(size.pack(), Ordering::Release);
                    self.state.resizes_applied.fetch_add(1, Ordering::AcqRel);
                    break Ok(ResizeOutcome::Applied);
                }
                Err(error) => break Err(ResizeError::Io(error.into())),
            }
        };
        let _ = reply.send(result);
    }

    fn write_pending(&mut self) {
        while let Some(entry) = self.queue.front() {
            let result = rustix::io::write(&*self.master, &entry[self.offset..]);
            let len = entry.len();
            match result {
                Ok(0) => {
                    self.drop_queue();
                    return;
                }
                Ok(written) => {
                    self.state.input.release(written);
                    self.offset += written;
                    if self.offset == len {
                        self.queue.pop_front();
                        self.offset = 0;
                    }
                }
                Err(Errno::AGAIN | Errno::INTR) => return,
                Err(_) => {
                    self.drop_queue();
                    return;
                }
            }
        }
    }

    fn drop_queue(&mut self) {
        let queued: usize = self.queue.iter().map(Bytes::len).sum();
        self.state.input.release(queued - self.offset);
        self.queue.clear();
        self.offset = 0;
    }

    fn drain_wake(&self) {
        let mut buf = [0u8; 64];
        loop {
            match rustix::io::read(&self.wake_rx, &mut buf) {
                Ok(1..) | Err(Errno::INTR) => {}
                Ok(0) | Err(_) => return,
            }
        }
    }

    fn wait(&self) -> rustix::io::Result<Ready> {
        let mut master_flags = PollFlags::IN;
        if !self.queue.is_empty() {
            master_flags |= PollFlags::OUT;
        }
        let mut fds = [
            PollFd::new(&*self.master, master_flags),
            PollFd::new(&self.wake_rx, PollFlags::IN),
        ];
        let timeout = self.batcher.deadline().map(|deadline| {
            Timespec::try_from(deadline.saturating_duration_since(Instant::now())).unwrap_or(
                Timespec {
                    tv_sec: 0,
                    tv_nsec: 0,
                },
            )
        });
        rustix::event::poll(&mut fds, timeout.as_ref())?;
        let master = fds[0].revents();
        Ok(Ready {
            read: master
                .intersects(PollFlags::IN | PollFlags::HUP | PollFlags::ERR | PollFlags::NVAL),
            write: master.contains(PollFlags::OUT),
            wake: !fds[1].revents().is_empty(),
        })
    }

    fn read(&mut self, buf: &mut [u8]) -> Flow {
        match rustix::io::read(&*self.master, &mut *buf) {
            Ok(0) | Err(Errno::IO) => Flow::End(None),
            Ok(read) => {
                if let Some(batch) = self.batcher.push(&buf[..read], Instant::now()) {
                    (self.events.output)(&batch);
                }
                Flow::Continue
            }
            Err(Errno::AGAIN | Errno::INTR) => Flow::Continue,
            Err(err) => Flow::End(Some(err.into())),
        }
    }

    fn finish(mut self, end: Option<io::Error>) {
        while let Some(batch) = self.batcher.flush() {
            (self.events.output)(&batch);
        }
        self.drop_queue();
        self.state.input.close();
        let mut resize = lock(&self.state.resize);
        resize.closed = true;
        if let Some((_, reply)) = resize.pending.take() {
            let _ = reply.send(Err(ResizeError::Closed));
        }
        drop(resize);
        *lock(&self.state.sys.master) = None;
        *lock(&self.state.sys.wake_tx) = None;
        let Actor {
            master,
            wake_rx,
            events,
            ..
        } = self;
        drop(master);
        drop(wake_rx);
        (events.closed)(end);
    }
}

fn io_error(what: &'static str, err: Errno) -> PtyError {
    PtyError::Io {
        what,
        source: err.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rh_failed_resize_is_acknowledged_and_the_same_size_can_be_retried() {
        let initial = PtySize { cols: 80, rows: 24 };
        let target = PtySize {
            cols: 120,
            rows: 40,
        };
        let root = tempfile::tempdir().unwrap();
        let ordinary = std::fs::File::create(root.path().join("not-a-pty")).unwrap();
        let master = Arc::new(OwnedFd::from(ordinary));
        let (wake_rx, wake_tx) = wake_pipe().unwrap();
        let state = Arc::new(State::new(
            initial,
            Shared {
                wake_tx: Mutex::new(Some(wake_tx)),
                master: Mutex::new(Some(master.clone())),
            },
        ));
        let mut actor = Actor {
            state: state.clone(),
            master,
            wake_rx,
            events: PtyEvents {
                output: Box::new(|_| {}),
                closed: Box::new(|_| {}),
            },
            batcher: Batcher::new(OUTPUT_BATCH_BYTES, OUTPUT_BATCH_DELAY),
            queue: VecDeque::new(),
            offset: 0,
            applied: initial,
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        lock(&state.resize).pending = Some((target, tx));
        actor.apply_resize();
        assert!(matches!(rx.await.unwrap(), Err(ResizeError::Io(_))));
        assert_eq!(actor.applied, initial);
        assert_eq!(
            PtySize::unpack(state.applied_size.load(Ordering::Acquire)),
            initial
        );
        assert_eq!(state.resizes_applied.load(Ordering::Acquire), 0);

        let pair = open(initial).unwrap();
        actor.master = Arc::new(pair.master.fd);
        let (tx, rx) = tokio::sync::oneshot::channel();
        lock(&state.resize).pending = Some((target, tx));
        actor.apply_resize();
        assert_eq!(rx.await.unwrap().unwrap(), ResizeOutcome::Applied);
        assert_eq!(actor.applied, target);
        assert_eq!(
            PtySize::unpack(state.applied_size.load(Ordering::Acquire)),
            target
        );
        let actual = rustix::termios::tcgetwinsize(&*actor.master).unwrap();
        assert_eq!((actual.ws_col, actual.ws_row), (120, 40));
        assert_eq!(state.resizes_applied.load(Ordering::Acquire), 1);
    }
}
