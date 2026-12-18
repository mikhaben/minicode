use std::ffi::CString;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

pub(crate) use libc::{SIGCONT, SIGHUP, SIGKILL, SIGTERM};

pub(crate) fn send(pid: u32, signal: i32) {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return;
    };
    if pid <= 1 {
        return;
    }
    unsafe { libc::kill(pid, signal) };
}

pub(crate) fn send_group(pgid: u32, signal: i32) {
    let Ok(pgid) = libc::pid_t::try_from(pgid) else {
        return;
    };
    if pgid <= 1 {
        return;
    }
    unsafe { libc::killpg(pgid, signal) };
}

pub(crate) fn die_by(signal: i32) -> ! {
    let no_core = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    unsafe {
        libc::setrlimit(libc::RLIMIT_CORE, &no_core);
        libc::signal(signal, libc::SIG_DFL);
        libc::raise(signal);
    }
    std::process::exit(128 + signal)
}

pub(crate) fn absorb(signals: &[i32]) -> io::Result<()> {
    extern "C" fn nothing(_: libc::c_int) {}
    let handler: extern "C" fn(libc::c_int) = nothing;
    for &signal in signals {
        let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
        action.sa_sigaction = handler as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        unsafe { libc::sigemptyset(&raw mut action.sa_mask) };
        if unsafe { libc::sigaction(signal, &raw const action, std::ptr::null_mut()) } == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

pub(crate) fn unblock(signals: &[i32]) -> io::Result<()> {
    set_mask(libc::SIG_UNBLOCK, signals)
}

pub(crate) fn set_mask(how: libc::c_int, signals: &[i32]) -> io::Result<()> {
    let mut set: libc::sigset_t = unsafe { std::mem::zeroed() };
    unsafe { libc::sigemptyset(&raw mut set) };
    for &signal in signals {
        unsafe { libc::sigaddset(&raw mut set, signal) };
    }
    match unsafe { libc::pthread_sigmask(how, &raw const set, std::ptr::null_mut()) } {
        0 => Ok(()),
        error => Err(io::Error::from_raw_os_error(error)),
    }
}

pub(crate) fn pathconf(path: &Path, name: libc::c_int) -> Option<u64> {
    let path = CString::new(path.as_os_str().as_bytes()).ok()?;
    let value = unsafe { libc::pathconf(path.as_ptr(), name) };
    u64::try_from(value).ok().filter(|value| *value > 0)
}

const HOST_ZONE_FILE: &str = "/etc/localtime";

#[derive(Debug, Clone)]
pub struct ZoneFile {
    pub path: PathBuf,
    pub link: Option<PathBuf>,
    pub bytes: Vec<u8>,
}

pub fn read_host_zone() -> io::Result<ZoneFile> {
    read_zone_file(Path::new(HOST_ZONE_FILE))
}

pub fn read_zone_file(path: &Path) -> io::Result<ZoneFile> {
    minicode_kernel::testing::require_contained(path).map_err(io::Error::other)?;
    let link = std::fs::read_link(path).ok();
    let bytes = std::fs::read(path)?;
    Ok(ZoneFile {
        path: path.to_owned(),
        link,
        bytes,
    })
}
