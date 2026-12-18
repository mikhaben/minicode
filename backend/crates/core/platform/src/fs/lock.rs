use minicode_kernel::LogCause;
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

#[derive(Debug, thiserror::Error)]
pub enum LockError {
    #[error("the lock is held by {}", pid.map_or_else(|| "another process".to_owned(), |pid| format!("pid {pid}")))]
    Held { pid: Option<u32> },
    #[error("cannot lock {path}: {source}", path = path.display())]
    Io { path: PathBuf, source: io::Error },
}

impl LogCause for LockError {
    fn cause(&self) -> std::borrow::Cow<'static, str> {
        match self {
            LockError::Held { .. } => "lock.held".into(),
            LockError::Io { source, .. } => source.cause(),
        }
    }
}

type Identity = (u64, u64);
type LocalLocks = HashMap<Identity, Vec<File>>;

fn local() -> MutexGuard<'static, LocalLocks> {
    static LOCKS: OnceLock<Mutex<LocalLocks>> = OnceLock::new();
    LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
}

fn identity(meta: &std::fs::Metadata) -> Identity {
    (meta.dev(), meta.ino())
}

fn owner_path(path: &Path) -> PathBuf {
    let mut owner = path.as_os_str().to_owned();
    owner.push(".owner");
    owner.into()
}

#[derive(Debug)]
pub struct FileLock {
    file: Option<File>,
    identity: Identity,
}

impl FileLock {
    pub fn acquire(path: &Path) -> Result<FileLock, LockError> {
        Self::take(path, None)
    }

    pub fn acquire_noted(path: &Path, note: &str) -> Result<FileLock, LockError> {
        Self::take(path, Some(note))
    }

    pub fn release(self) {
        drop(self);
    }

    pub fn is_held(path: &Path) -> io::Result<bool> {
        let owner = owner_path(path);
        let mut local = local();
        if named_local(&owner, &local) {
            return Ok(true);
        }
        let file = match open(&owner, false) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error),
        };
        if let Some(duplicates) = local.get_mut(&identity(&file.metadata()?)) {
            duplicates.push(file);
            return Ok(true);
        }
        record_lock(&file, libc::F_GETLK).map(|lock| i64::from(lock.l_type) != libc::F_UNLCK as i64)
    }

    pub fn holder(path: &Path) -> Option<u32> {
        let text = std::fs::read_to_string(path).ok()?;
        text.lines().next()?.trim().parse().ok()
    }

    pub fn holder_note(path: &Path) -> Option<String> {
        let text = std::fs::read_to_string(path).ok()?;
        let note = text.lines().nth(1)?;
        (!note.is_empty()).then(|| note.to_owned())
    }

    fn take(path: &Path, note: Option<&str>) -> Result<FileLock, LockError> {
        let io_error = |source| LockError::Io {
            path: path.to_owned(),
            source,
        };
        let mut metadata = open(path, true).map_err(io_error)?;
        let owner = owner_path(path);
        let mut local = local();
        if named_local(&owner, &local) {
            return Err(LockError::Held {
                pid: Some(std::process::id()),
            });
        }
        let file = open(&owner, true).map_err(io_error)?;
        let id = identity(&file.metadata().map_err(io_error)?);
        if let Some(duplicates) = local.get_mut(&id) {
            duplicates.push(file);
            return Err(LockError::Held {
                pid: Some(std::process::id()),
            });
        }
        match record_lock(&file, libc::F_SETLK) {
            Ok(_) => {}
            Err(error) if matches!(error.raw_os_error(), Some(libc::EACCES | libc::EAGAIN)) => {
                return Err(LockError::Held {
                    pid: Self::holder(path),
                });
            }
            Err(error) => return Err(io_error(error)),
        }
        local.insert(id, Vec::new());
        let held = FileLock {
            file: Some(file),
            identity: id,
        };
        drop(local);
        let mut contents = format!("{}\n", std::process::id());
        if let Some(note) = note {
            contents.push_str(note);
            contents.push('\n');
        }
        metadata.set_len(0).map_err(io_error)?;
        metadata.write_all(contents.as_bytes()).map_err(io_error)?;
        Ok(held)
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let mut local = local();
        local.remove(&self.identity);
        drop(self.file.take());
    }
}

fn named_local(path: &Path, local: &LocalLocks) -> bool {
    std::fs::symlink_metadata(path)
        .is_ok_and(|meta| !meta.file_type().is_symlink() && local.contains_key(&identity(&meta)))
}

#[allow(
    unsafe_code,
    reason = "POSIX process-owned record locks are not inherited across fork"
)]
#[allow(
    clippy::unnecessary_cast,
    reason = "libc F_WRLCK is i16 on macOS and i32 on Linux, while flock.l_type is i16 on both"
)]
fn record_lock(file: &File, command: i32) -> io::Result<libc::flock> {
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as i16;
    lock.l_whence = libc::SEEK_SET as i16;
    if unsafe { libc::fcntl(file.as_raw_fd(), command, &mut lock) } == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(lock)
    }
}

fn open(path: &Path, create: bool) -> io::Result<File> {
    if create {
        match super::create_private_file(path) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY | libc::O_CLOEXEC)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "lock is not a regular file",
        ));
    }
    super::check_private_handle(path, &file).map_err(io::Error::other)?;
    Ok(file)
}

#[cfg(test)]
#[allow(
    unsafe_code,
    reason = "the regression holds an inherited descriptor before exec using only async-signal-safe calls after fork"
)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::os::fd::{AsRawFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    struct Owner(std::process::Child);

    impl Drop for Owner {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[test]
    fn metadata_reads_preserve_exclusion_and_exec_closes_lock_descriptors() {
        const PROBE: &str = "MINICODE_LOCK_EXEC_PROBE";
        if let Some(path) = std::env::var_os(PROBE) {
            let path = Path::new(&path);
            let fd: i32 = std::env::var("MINICODE_LOCK_FD").unwrap().parse().unwrap();
            let expected = std::fs::metadata(owner_path(path)).unwrap();
            let mut stat: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(fd, &mut stat) } == 0 {
                assert_ne!(
                    (i128::from(stat.st_dev), stat.st_ino),
                    (i128::from(expected.dev()), expected.ino())
                );
            }
            assert!(FileLock::is_held(path).unwrap());
            assert!(matches!(
                FileLock::acquire(path),
                Err(LockError::Held { .. })
            ));
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("lock");
        let held = FileLock::acquire_noted(&path, "test").unwrap();
        assert_eq!(FileLock::holder(&path), Some(std::process::id()));
        assert_eq!(FileLock::holder_note(&path).as_deref(), Some("test"));
        assert!(FileLock::is_held(&path).unwrap());
        assert!(FileLock::acquire(&path).is_err());
        super::super::check_private(&path).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fs::lock::tests::metadata_reads_preserve_exclusion_and_exec_closes_lock_descriptors", "--nocapture"])
            .env(PROBE, &path)
            .env("MINICODE_LOCK_FD", held.file.as_ref().unwrap().as_raw_fd().to_string())
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", root.path())
            .env("HOME", root.path())
            .output().unwrap();
        assert!(output.status.success(), "{output:?}");
        held.release();
        assert!(!FileLock::is_held(&path).unwrap());
    }

    #[test]
    fn a_killed_owner_releases_its_lock_while_a_forked_child_is_held_before_exec() {
        const ROLE: &str = "MINICODE_LOCK_OWNER";
        if let Some(path) = std::env::var_os(ROLE) {
            let held = FileLock::acquire(Path::new(&path)).unwrap();
            let flags =
                unsafe { libc::fcntl(held.file.as_ref().unwrap().as_raw_fd(), libc::F_GETFD) };
            assert_ne!(flags & libc::FD_CLOEXEC, 0, "lock must close at exec");
            let child = unsafe { libc::fork() };
            assert_ne!(child, -1);
            if child == 0 {
                unsafe {
                    let pid = libc::getpid().to_ne_bytes();
                    if libc::write(2, pid.as_ptr().cast(), pid.len()) != pid.len() as isize {
                        libc::_exit(1);
                    }
                    let mut release = 0_u8;
                    libc::read(0, (&mut release as *mut u8).cast(), 1);
                    libc::_exit(0);
                }
            }
            loop {
                std::thread::park();
            }
        }

        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("lock");
        let (mut control, child_control) = UnixStream::pair().unwrap();
        control
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut owner = Owner(Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "fs::lock::tests::a_killed_owner_releases_its_lock_while_a_forked_child_is_held_before_exec", "--nocapture"])
            .env(ROLE, &path)
            .env("MINICODE_TEST", "1")
            .env("MINICODE_TEST_ROOT", root.path())
            .env("HOME", root.path())
            .stdin(Stdio::from(OwnedFd::from(child_control.try_clone().unwrap())))
            .stderr(Stdio::from(OwnedFd::from(child_control)))
            .stdout(Stdio::null())
            .spawn().unwrap());
        let mut pid = [0; 4];
        control.read_exact(&mut pid).unwrap();
        let forked = i32::from_ne_bytes(pid);
        assert!(forked > 0);
        assert!(matches!(
            FileLock::acquire(&path),
            Err(LockError::Held { .. })
        ));
        owner.0.kill().unwrap();
        owner.0.wait().unwrap();
        let acquired = FileLock::acquire(&path);
        control.write_all(&[1]).unwrap();
        assert_eq!(
            control.read(&mut [0]).unwrap(),
            0,
            "forked child did not close its control socket"
        );
        assert!(
            acquired.is_ok(),
            "forked child {forked} kept dead owner's lock: {acquired:?}"
        );
    }
}
