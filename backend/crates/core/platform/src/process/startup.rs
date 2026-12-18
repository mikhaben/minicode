use std::io::{self, Write};
use std::os::fd::{FromRawFd, OwnedFd, RawFd};

use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe::Receiver;

pub(super) const STATUS_FD_ENV: &str = "MINICODE_COMMAND_STATUS_FD";
const MAGIC: &[u8; 4] = b"MCS1";
const STATUS_BYTES: usize = 4 + 1 + 4;

pub(super) const DONE_FD_ENV: &str = "MINICODE_GUARD_DONE_FD";
const DONE: &[u8; 4] = b"MCD1";

pub(super) fn channel() -> io::Result<(Receiver, io::PipeWriter)> {
    let (reader, writer) = io::pipe()?;
    Ok((Receiver::from_owned_fd(reader.into())?, writer))
}

pub(super) fn inherited() -> io::Result<Option<OwnedFd>> {
    adopt(STATUS_FD_ENV, "command status")
}

pub(super) fn done_inherited() -> io::Result<Option<OwnedFd>> {
    adopt(DONE_FD_ENV, "guard completion")
}

#[allow(
    unsafe_code,
    reason = "the separately exec'd guard adopts its inherited receipt pipes"
)]
fn adopt(name: &str, what: &str) -> io::Result<Option<OwnedFd>> {
    let Some(value) = std::env::var_os(name) else {
        return Ok(None);
    };
    let fd: RawFd = value
        .to_str()
        .and_then(|text| text.parse().ok())
        .filter(|fd| *fd > 2)
        .ok_or_else(|| io::Error::other(format!("invalid {what} descriptor")))?;
    if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
}

pub(super) fn report(fd: OwnedFd, error: Option<&io::Error>) -> io::Result<()> {
    let mut bytes = [0; STATUS_BYTES];
    bytes[..4].copy_from_slice(MAGIC);
    if let Some(error) = error {
        bytes[4] = 1;
        bytes[5..].copy_from_slice(&error.raw_os_error().unwrap_or(libc::EIO).to_be_bytes());
    }
    std::fs::File::from(fd).write_all(&bytes)
}

pub(super) fn report_done(fd: OwnedFd) -> io::Result<()> {
    std::fs::File::from(fd).write_all(DONE)
}

pub(super) async fn receive_done(reader: &mut Receiver, got: &mut Vec<u8>) -> io::Result<()> {
    let mut chunk = [0; DONE.len() + 1];
    while got.len() <= DONE.len() {
        let read = reader.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        got.extend_from_slice(&chunk[..read]);
    }
    if got.as_slice() != DONE.as_slice() {
        return Err(io::Error::other(
            "the guard reported no completion receipt, so its tree may still run",
        ));
    }
    Ok(())
}

pub(super) async fn receive(reader: &mut Receiver) -> io::Result<Option<io::Error>> {
    let mut bytes = [0; STATUS_BYTES];
    reader.read_exact(&mut bytes).await?;
    let mut extra = [0];
    if reader.read(&mut extra).await? != 0 || &bytes[..4] != MAGIC {
        return Err(io::Error::other("malformed command startup status"));
    }
    let errno = i32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
    match (bytes[4], errno) {
        (0, 0) => Ok(None),
        (1, errno) if errno > 0 => Ok(Some(io::Error::from_raw_os_error(errno))),
        _ => Err(io::Error::other("malformed command startup outcome")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn malformed_or_absent_status_is_an_io_error() {
        for bytes in [
            vec![],
            vec![0; STATUS_BYTES],
            b"MCS1\x01\0\0\0\0".to_vec(),
            b"MCS1\x00\0\0\0\0x".to_vec(),
        ] {
            let (mut reader, mut writer) = channel().unwrap();
            writer.write_all(&bytes).unwrap();
            drop(writer);
            assert!(receive(&mut reader).await.is_err());
        }
    }
}
