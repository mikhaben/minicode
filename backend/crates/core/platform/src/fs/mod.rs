mod lock;
pub mod paths;
mod user_file;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

pub use lock::{FileLock, LockError};
pub use user_file::{NewFileMode, StagedUserFile, stage_user_file};

#[derive(Debug, thiserror::Error)]
pub enum FsError {
    #[error("{path} is a symbolic link, which the data directory refuses", path = path.display())]
    Symlink { path: PathBuf },
    #[error("{path} is owned by uid {owner}, not by this user (uid {expected})", path = path.display())]
    NotOwner {
        path: PathBuf,
        owner: u32,
        expected: u32,
    },
    #[error("{path} has mode {mode:o}, open to group or others", path = path.display())]
    InsecurePermissions { path: PathBuf, mode: u32 },
    #[error("{path} has an ACL granting access to another principal", path = path.display())]
    InsecureAcl { path: PathBuf },
    #[error("{path} is not a regular file", path = path.display())]
    NotRegular { path: PathBuf },
    #[error("cannot inspect {path}: {source}", path = path.display())]
    Io { path: PathBuf, source: io::Error },
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, create_private_file)
}

fn write_atomic_with(
    path: &Path,
    bytes: &[u8],
    create: fn(&Path) -> io::Result<File>,
) -> io::Result<()> {
    let temp = path.with_file_name(format!(".minicode-{}.tmp", uuid::Uuid::new_v4()));
    let mut file = create(&temp)?;
    let written = file.write_all(bytes).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written.and_then(|()| fs::rename(&temp, path)) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    let folder = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    sync_dir(folder)
}

pub fn link_atomic(path: &Path, target: &Path) -> io::Result<()> {
    if fs::read_link(path).is_ok_and(|current| current == target) {
        return Ok(());
    }
    let temp = path.with_file_name(format!(".minicode-{}.tmp", uuid::Uuid::new_v4()));
    std::os::unix::fs::symlink(target, &temp)?;
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    Ok(())
}

pub fn sync_dir(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

pub fn open_private_rw_no_follow(path: &Path) -> io::Result<(File, bool)> {
    let mut options = OpenOptions::new();
    options
        .read(true)
        .write(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW);
    let (file, created) = match options.clone().create_new(true).open(path) {
        Ok(file) => (file, true),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (options.open(path)?, false),
        Err(error) => return Err(error),
    };
    if file.metadata()?.is_file() {
        Ok((file, created))
    } else {
        Err(io::Error::other("not a regular file"))
    }
}

pub fn open_read_no_follow(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path)
}

pub fn ensure_private_dir(path: &Path) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => return Ok(()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                path.display().to_string(),
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        ensure_private_dir(parent)?;
    }
    match crate::os::create_private_dir(path) {
        Err(error)
            if error.kind() == io::ErrorKind::AlreadyExists && fs::metadata(path)?.is_dir() =>
        {
            Ok(())
        }
        result => result,
    }
}

pub fn create_private_file(path: &Path) -> io::Result<File> {
    crate::os::create_private_file(path, 0o600)
}

pub fn create_private_executable(path: &Path) -> io::Result<File> {
    crate::os::create_private_file(path, 0o700)
}

pub fn write_atomic_executable(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, create_private_executable)
}

pub fn open_regular(path: &Path) -> io::Result<Option<File>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) if error.raw_os_error() == Some(libc::ELOOP) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{} is a symbolic link", path.display()),
            ));
        }
        Err(error) => return Err(error),
    };
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{} is not a regular file", path.display()),
        ));
    }
    Ok(Some(file))
}

pub fn open_regular_nonblocking(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} is not a regular file", path.display()),
        ));
    }
    Ok(file)
}

#[allow(
    unsafe_code,
    reason = "libc::mkfifo creates the contained test fixture"
)]
pub fn test_fifo(root: &Path, path: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    if !minicode_kernel::testing::test_mode() {
        return Err(io::Error::other("FIFO fixtures require test mode"));
    }
    if !path
        .parent()
        .ok_or_else(|| io::Error::other("FIFO needs a parent"))?
        .canonicalize()?
        .starts_with(root.canonicalize()?)
    {
        return Err(io::Error::other("FIFO fixture is outside its root"));
    }
    let path = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    if unsafe { libc::mkfifo(path.as_ptr(), 0o600) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub fn read_repository_file(
    root: &Path,
    relative: &str,
    limit: u64,
) -> io::Result<Option<Vec<u8>>> {
    use rustix::fs::{AtFlags, FileType, Mode, OFlags};
    use std::io::Read;
    let parts: Vec<_> = relative.split('/').collect();
    if relative.is_empty()
        || parts
            .iter()
            .any(|part| part.is_empty() || *part == "." || *part == ".." || part.contains('\0'))
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid repository path",
        ));
    }
    let mut directory = rustix::fs::open(
        root,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    for part in &parts[..parts.len() - 1] {
        directory = match rustix::fs::openat(
            &directory,
            *part,
            OFlags::RDONLY
                | OFlags::DIRECTORY
                | OFlags::NOFOLLOW
                | OFlags::CLOEXEC
                | OFlags::NONBLOCK,
            Mode::empty(),
        ) {
            Ok(fd) => fd,
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(error.into()),
        };
    }
    let leaf = parts[parts.len() - 1];
    let stat = match rustix::fs::statat(&directory, leaf, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    if FileType::from_raw_mode(stat.st_mode) == FileType::Symlink {
        return rustix::fs::readlinkat(&directory, leaf, Vec::new())
            .map(|link| Some(link.into_bytes()))
            .map_err(Into::into);
    }
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
        return Ok(None);
    }
    let fd = rustix::fs::openat(
        &directory,
        leaf,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOCTTY,
        Mode::empty(),
    )?;
    let file = File::from(fd);
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "repository file changed type",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

pub fn check_private(path: &Path) -> Result<(), FsError> {
    let meta = fs::symlink_metadata(path).map_err(|source| FsError::Io {
        path: path.to_owned(),
        source,
    })?;
    if meta.file_type().is_symlink() {
        return Err(FsError::Symlink {
            path: path.to_owned(),
        });
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .map_err(|source| FsError::Io {
            path: path.to_owned(),
            source,
        })?;
    check_private_handle(path, &file)
}

pub(crate) fn check_private_handle(path: &Path, file: &File) -> Result<(), FsError> {
    let meta = file.metadata().map_err(|source| FsError::Io {
        path: path.to_owned(),
        source,
    })?;
    let expected = rustix::process::geteuid().as_raw();
    if meta.uid() != expected {
        return Err(FsError::NotOwner {
            path: path.to_owned(),
            owner: meta.uid(),
            expected,
        });
    }
    let mode = meta.mode() & 0o777;
    if mode & 0o077 != 0 {
        return Err(FsError::InsecurePermissions {
            path: path.to_owned(),
            mode,
        });
    }
    if !crate::os::private_acl(file).map_err(|source| FsError::Io {
        path: path.to_owned(),
        source,
    })? {
        return Err(FsError::InsecureAcl {
            path: path.to_owned(),
        });
    }
    Ok(())
}

pub fn open_private_file(path: &Path) -> Result<Option<File>, FsError> {
    let file = open_regular(path).map_err(|source| {
        if fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink()) {
            FsError::Symlink {
                path: path.to_owned(),
            }
        } else if source.kind() == io::ErrorKind::InvalidData {
            FsError::NotRegular {
                path: path.to_owned(),
            }
        } else {
            FsError::Io {
                path: path.to_owned(),
                source,
            }
        }
    })?;
    if let Some(file) = &file {
        check_private_handle(path, file)?;
    }
    Ok(file)
}

pub fn peer_uid(stream: &tokio::net::UnixStream) -> io::Result<u32> {
    Ok(stream.peer_cred()?.uid())
}

pub fn current_uid() -> u32 {
    rustix::process::getuid().as_raw()
}

pub fn is_socket(path: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(path).is_ok_and(|meta| meta.file_type().is_socket())
}

#[allow(
    clippy::useless_conversion,
    reason = "st_dev and st_ino are i32 and u64 on macOS, u64 on Linux"
)]
pub fn restart_stderr_file(path: &Path) -> io::Result<bool> {
    use std::os::fd::AsFd;
    let stderr = io::stderr();
    let fd = stderr.as_fd();
    let Ok(opened) = rustix::fs::fstat(fd) else {
        return Ok(false);
    };
    let named = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    let same = named.is_file()
        && u64::try_from(opened.st_dev).ok() == Some(named.dev())
        && u64::try_from(opened.st_ino).ok() == Some(named.ino());
    if !same {
        return Ok(false);
    }
    rustix::fs::ftruncate(fd, 0)?;
    rustix::fs::seek(fd, rustix::fs::SeekFrom::Start(0))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::mpsc;

    use super::*;

    #[test]
    #[allow(
        unsafe_code,
        reason = "mkfifo creates only the FIFO fixture under this test's temporary directory"
    )]
    fn rh_regular_open_refuses_an_unconnected_fifo() {
        use std::os::unix::ffi::OsStrExt;
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("fifo");
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
        let error = open_regular(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("not a regular file"));
        assert!(
            open_regular(&root.path().join("missing"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn rh_existing_external_directory_links_are_accepted_without_widening_policy() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir().unwrap();
        let external = root.path().join("external");
        fs::create_dir(&external).unwrap();
        fs::set_permissions(&external, fs::Permissions::from_mode(0o755)).unwrap();
        let alias = root.path().join("alias");
        symlink(&external, &alias).unwrap();
        ensure_private_dir(&alias).unwrap();
        ensure_private_dir(&alias.join("child")).unwrap();
        assert_eq!(fs::metadata(&external).unwrap().mode() & 0o777, 0o755);
        check_private(&external.join("child")).unwrap();
        assert!(matches!(
            check_private(&alias),
            Err(FsError::Symlink { .. })
        ));
    }

    #[test]
    fn rh_atomic_writers_support_long_target_names() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("x".repeat(240));
        write_atomic(&path, b"private").unwrap();
        stage_user_file(&path, b"user", NewFileMode::Private)
            .unwrap()
            .commit()
            .unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"user");
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
    }

    static HELD: Mutex<Option<(mpsc::Sender<PathBuf>, mpsc::Receiver<()>)>> = Mutex::new(None);

    fn create_and_hold(path: &Path) -> io::Result<File> {
        let file = create_private_file(path)?;
        let held = HELD.lock().unwrap().take();
        if let Some((created, release)) = held {
            created.send(path.to_owned()).unwrap();
            release.recv().unwrap();
        }
        Ok(file)
    }

    #[test]
    fn a_write_beside_a_held_one_neither_fails_nor_disturbs_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("secret.json");
        let (created, created_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        *HELD.lock().unwrap() = Some((created, release_rx));
        let first = {
            let path = path.clone();
            std::thread::spawn(move || write_atomic_with(&path, &[b'a'; 4096], create_and_hold))
        };
        let held = created_rx.recv().unwrap();

        write_atomic(&path, &[b'b'; 4096]).unwrap();
        assert_eq!(fs::read(&path).unwrap(), [b'b'; 4096]);
        assert!(
            held.exists(),
            "the second write took the first one's temporary file"
        );

        release.send(()).unwrap();
        first.join().unwrap().unwrap();
        assert_eq!(fs::read(&path).unwrap(), [b'a'; 4096]);
        let names: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["secret.json"]);
    }
}
