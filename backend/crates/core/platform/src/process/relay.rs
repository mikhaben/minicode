use std::fs::File;
use std::io::{self, PipeWriter, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

use rustix::event::{PollFd, PollFlags};
use rustix::fs::FileType;
use rustix::io::Errno;

pub const RELAY_ARG: &str = "__relay";
const RELAY_BYTES: usize = 64 * 1024;

pub struct CommandOutput {
    pub(super) stdout: Stdio,
    pub(super) stderr: Stdio,
}

pub struct OutputTap {
    copy: UnixStream,
}

impl OutputTap {
    pub fn open(cli_exe: &Path) -> io::Result<Option<(CommandOutput, OutputTap)>> {
        let stdout = io::stdout();
        let stderr = io::stderr();
        let tap_stdout = is_pipe(&stdout)?;
        let tap_stderr = is_pipe(&stderr)?;
        if !tap_stdout && !tap_stderr {
            return Ok(None);
        }
        let (copy, relay_copy) = UnixStream::pair()?;
        let relay_to = |target: OwnedFd| -> io::Result<PipeWriter> {
            let (source, writer) = io::pipe()?;
            let mut relay = Command::new(cli_exe)
                .arg(RELAY_ARG)
                .stdin(source)
                .stdout(target)
                .stderr(OwnedFd::from(relay_copy.try_clone()?))
                .current_dir("/")
                .process_group(0)
                .spawn()?;
            std::thread::spawn(move || relay.wait());
            Ok(writer)
        };
        let output = if tap_stdout && tap_stderr && same_pipe(&stdout, &stderr)? {
            let writer = relay_to(stdout.as_fd().try_clone_to_owned()?)?;
            CommandOutput {
                stdout: writer.try_clone()?.into(),
                stderr: writer.into(),
            }
        } else {
            CommandOutput {
                stdout: if tap_stdout {
                    relay_to(stdout.as_fd().try_clone_to_owned()?)?.into()
                } else {
                    Stdio::inherit()
                },
                stderr: if tap_stderr {
                    relay_to(stderr.as_fd().try_clone_to_owned()?)?.into()
                } else {
                    Stdio::inherit()
                },
            }
        };
        Ok(Some((output, OutputTap { copy })))
    }

    pub fn read(&self, buf: &mut [u8]) -> io::Result<usize> {
        (&self.copy).read(buf)
    }

    pub fn command_ended(&self) {
        let _ = self.copy.shutdown(Shutdown::Write);
    }
}

fn is_pipe(fd: impl AsFd) -> io::Result<bool> {
    let stat = rustix::fs::fstat(fd)?;
    Ok(FileType::from_raw_mode(stat.st_mode) == FileType::Fifo)
}

fn same_pipe(a: impl AsFd, b: impl AsFd) -> io::Result<bool> {
    let a = rustix::fs::fstat(a)?;
    let b = rustix::fs::fstat(b)?;
    Ok((a.st_dev, a.st_ino) == (b.st_dev, b.st_ino))
}

pub fn run_relay() -> u8 {
    let take = |fd: RawFd| unsafe { OwnedFd::from_raw_fd(fd) };
    let source = File::from(take(libc::STDIN_FILENO));
    let target = File::from(take(libc::STDOUT_FILENO));
    let copy = UnixStream::from(take(libc::STDERR_FILENO));
    u8::from(relay(source, target, copy).is_err())
}

fn relay(mut source: File, mut target: File, copy: UnixStream) -> io::Result<()> {
    let mut copy = Some(copy);
    let mut owed: Option<usize> = None;
    let mut buf = vec![0_u8; RELAY_BYTES];
    loop {
        if owed == Some(0) {
            copy = None;
            owed = None;
        }
        if owed.is_none()
            && let Some(tap) = &copy
            && wait_for_output_or_end(&source, tap)?
        {
            let unread = rustix::io::ioctl_fionread(&source)?;
            owed = Some(usize::try_from(unread).unwrap_or(usize::MAX));
            continue;
        }
        let want = owed.map_or(buf.len(), |left| left.min(buf.len()));
        let read = match source.read(&mut buf[..want]) {
            Ok(0) => return Ok(()),
            Ok(read) => read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        let bytes = &buf[..read];
        owed = owed.map(|left| left - read);
        if let Some(tap) = &mut copy
            && tap.write_all(bytes).is_err()
        {
            copy = None;
            owed = None;
        }
        write_through(&mut target, bytes)?;
    }
}

fn wait_for_output_or_end(source: &File, tap: &UnixStream) -> io::Result<bool> {
    loop {
        let mut fds = [
            PollFd::new(source, PollFlags::IN),
            PollFd::new(tap, PollFlags::IN),
        ];
        match rustix::event::poll(&mut fds, None) {
            Ok(_) => return Ok(!fds[1].revents().is_empty()),
            Err(Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
    }
}

fn write_through(target: &mut File, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        match target.write(bytes) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(written) => bytes = &bytes[written..],
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                let mut fds = [PollFd::new(target, PollFlags::OUT)];
                match rustix::event::poll(&mut fds, None) {
                    Ok(_) | Err(Errno::INTR) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pipe() -> (File, File) {
        let (reader, writer) = io::pipe().unwrap();
        (
            File::from(OwnedFd::from(reader)),
            File::from(OwnedFd::from(writer)),
        )
    }

    #[test]
    fn the_copy_ends_with_the_command_while_a_detached_writer_still_reaches_the_target() {
        let (source, mut command) = pipe();
        let (mut caller, target) = pipe();
        let (mut cli, tap) = UnixStream::pair().unwrap();
        command.write_all(b"now ").unwrap();
        cli.shutdown(Shutdown::Write).unwrap();
        let running = std::thread::spawn(move || relay(source, target, tap));

        let mut copied = Vec::new();
        cli.read_to_end(&mut copied).unwrap();
        assert_eq!(copied, b"now ");

        command.write_all(b"late").unwrap();
        drop(command);
        let mut seen = Vec::new();
        caller.read_to_end(&mut seen).unwrap();
        assert_eq!(seen, b"now late");
        running.join().unwrap().unwrap();
    }

    #[test]
    fn output_keeps_flowing_when_the_cli_is_gone_and_stops_when_the_caller_is() {
        let (source, mut command) = pipe();
        let (mut caller, target) = pipe();
        let (cli, tap) = UnixStream::pair().unwrap();
        drop(cli);
        let running = std::thread::spawn(move || relay(source, target, tap));
        command.write_all(b"alone").unwrap();
        let mut seen = [0_u8; 5];
        caller.read_exact(&mut seen).unwrap();
        assert_eq!(&seen, b"alone");

        drop(caller);
        command.write_all(b"unread").unwrap();
        assert_eq!(
            running.join().unwrap().unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
        assert_eq!(
            command.write_all(b"more").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
