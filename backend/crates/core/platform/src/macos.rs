use std::collections::HashSet;
use std::io;

use super::still_runs;

pub(crate) async fn read_gpus() -> Result<Vec<crate::gpu::GpuReading>, crate::gpu::GpuReadError> {
    registry::accelerators()
}

pub(crate) fn disk_purgeable(path: &std::path::Path) -> io::Result<u64> {
    let important = registry::important_capacity(path)?;
    let (_, available) = crate::disk_usage(path)?;
    Ok(important.saturating_sub(available))
}

pub(crate) fn bonjour_label() -> Option<String> {
    names::bonjour_label()
}

#[allow(unsafe_code, reason = "SystemConfiguration's Bonjour name is a C call")]
mod names {
    use std::ffi::c_void;
    use std::ptr::{self, NonNull};

    use objc2_core_foundation::{CFRetained, CFString};

    #[link(name = "SystemConfiguration", kind = "framework")]
    unsafe extern "C" {
        fn SCDynamicStoreCopyLocalHostName(store: *const c_void) -> *mut CFString;
    }

    pub(super) fn bonjour_label() -> Option<String> {
        let name = NonNull::new(unsafe { SCDynamicStoreCopyLocalHostName(ptr::null()) })?;
        Some(unsafe { CFRetained::from_raw(name) }.to_string())
    }
}

#[allow(
    unsafe_code,
    reason = "IOKit's registry and CoreFoundation's URL resource properties are C calls"
)]
mod registry {
    use std::ffi::c_void;
    use std::io;
    use std::path::Path;
    use std::ptr::{self, NonNull};

    use objc2_core_foundation::{
        CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL,
        kCFURLVolumeAvailableCapacityForImportantUsageKey,
    };
    use objc2_io_kit::{
        IOIteratorNext, IOObjectRelease, IORegistryEntryCreateCFProperty,
        IOServiceGetMatchingServices, IOServiceMatching, io_object_t, kIOMainPortDefault,
        kIOReturnSuccess,
    };

    use crate::gpu::{GpuReadError, GpuReading};

    struct Held(io_object_t);

    impl Drop for Held {
        fn drop(&mut self) {
            IOObjectRelease(self.0);
        }
    }

    pub(super) fn accelerators() -> Result<Vec<GpuReading>, GpuReadError> {
        let matching = unsafe { IOServiceMatching(c"IOAccelerator".as_ptr()) }
            .ok_or_else(|| GpuReadError::Io("IOServiceMatching(IOAccelerator) failed".into()))?;
        let mut iterator = 0;
        let status = unsafe {
            IOServiceGetMatchingServices(
                kIOMainPortDefault,
                Some(CFRetained::<CFDictionary>::from(&*matching)),
                &mut iterator,
            )
        };
        if status != kIOReturnSuccess {
            return Err(GpuReadError::Io(format!(
                "IOServiceGetMatchingServices(IOAccelerator) returned {status}"
            )));
        }
        let iterator = Held(iterator);
        let model = CFString::from_static_str("model");
        let statistics = CFString::from_static_str("PerformanceStatistics");
        let utilization = CFString::from_static_str("Device Utilization %");
        let mut readings = Vec::new();
        loop {
            let entry = IOIteratorNext(iterator.0);
            if entry == 0 {
                break;
            }
            let entry = Held(entry);
            let Some(name) =
                property(&entry, &model).and_then(|name| name.downcast::<CFString>().ok())
            else {
                continue;
            };
            let usage = property(&entry, &statistics)
                .and_then(|value| value.downcast::<CFDictionary>().ok())
                .and_then(|statistics| {
                    let statistics: &CFDictionary<CFString, CFType> =
                        unsafe { statistics.cast_unchecked() };
                    statistics.get(&utilization)
                })
                .and_then(|value| value.downcast::<CFNumber>().ok())
                .and_then(|value| value.as_i64())
                .and_then(|value| u8::try_from(value.clamp(0, 100)).ok());
            readings.push(GpuReading {
                name: name.to_string(),
                usage_percent: usage,
                memory_used_bytes: None,
                memory_total_bytes: None,
            });
        }
        Ok(readings)
    }

    fn property(entry: &Held, key: &CFString) -> Option<CFRetained<CFType>> {
        unsafe { IORegistryEntryCreateCFProperty(entry.0, Some(key), None, 0) }
    }

    pub(super) fn important_capacity(path: &Path) -> io::Result<u64> {
        let missing = || io::Error::other("the volume reports no capacity for important usage");
        let url = CFURL::from_directory_path(path)
            .ok_or_else(|| io::Error::other("the path has no file URL"))?;
        let key =
            unsafe { kCFURLVolumeAvailableCapacityForImportantUsageKey }.ok_or_else(missing)?;
        let mut value: *const CFType = ptr::null();
        let found = unsafe {
            url.resource_property_for_key(
                Some(key),
                (&raw mut value).cast::<c_void>(),
                ptr::null_mut(),
            )
        };
        let value =
            NonNull::new(value.cast_mut()).map(|value| unsafe { CFRetained::from_raw(value) });
        if !found {
            return Err(missing());
        }
        value
            .and_then(|value| value.downcast::<CFNumber>().ok())
            .and_then(|value| value.as_i64())
            .and_then(|value| u64::try_from(value).ok())
            .ok_or_else(missing)
    }
}

pub const TAILSCALE_APP_BINARY: Option<&str> =
    Some("/Applications/Tailscale.app/Contents/MacOS/Tailscale");

#[allow(
    unsafe_code,
    reason = "Darwin ACL/filesec APIs create private objects without inherited grants and inspect/copy opened-file ACLs"
)]
mod access {
    use std::ffi::{CString, c_void};
    use std::fs::File;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    const FILESEC_MODE: i32 = 4;
    const FILESEC_ACL: i32 = 5;
    const ACL_FLAG_NO_INHERIT: u32 = 1 << 17;
    const ACL_TYPE_EXTENDED: i32 = 0x100;
    const ACL_EXTENDED_ALLOW: i32 = 1;
    unsafe extern "C" {
        fn acl_init(count: i32) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> i32;
        fn acl_get_flagset_np(acl: *mut c_void, flags: *mut *mut c_void) -> i32;
        fn acl_add_flag_np(flags: *mut c_void, flag: u32) -> i32;
        fn acl_get_fd_np(fd: i32, kind: i32) -> *mut c_void;
        fn acl_get_entry(acl: *mut c_void, id: i32, entry: *mut *mut c_void) -> i32;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut i32) -> i32;
        fn acl_get_qualifier(entry: *mut c_void) -> *mut c_void;
        fn acl_create_entry(acl: *mut *mut c_void, entry: *mut *mut c_void) -> i32;
        fn acl_set_tag_type(entry: *mut c_void, tag: i32) -> i32;
        fn acl_set_qualifier(entry: *mut c_void, qualifier: *const c_void) -> i32;
        fn acl_get_permset(entry: *mut c_void, permissions: *mut *mut c_void) -> i32;
        fn acl_add_perm(permissions: *mut c_void, permission: u32) -> i32;
        fn acl_set_fd_np(fd: i32, acl: *mut c_void, kind: i32) -> i32;
        fn mbr_uid_to_uuid(uid: libc::uid_t, uuid: *mut u8) -> i32;
        fn filesec_init() -> *mut c_void;
        fn filesec_free(security: *mut c_void);
        fn filesec_set_property(security: *mut c_void, property: i32, value: *const c_void) -> i32;
        fn openx_np(path: *const libc::c_char, flags: i32, security: *mut c_void) -> i32;
        fn mkdirx_np(path: *const libc::c_char, security: *mut c_void) -> i32;
    }

    struct Acl(*mut c_void);
    impl Drop for Acl {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    acl_free(self.0);
                }
            }
        }
    }
    struct Security(*mut c_void);
    impl Drop for Security {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    filesec_free(self.0);
                }
            }
        }
    }

    fn empty_security(mode: u32) -> io::Result<Security> {
        let acl = Acl(unsafe { acl_init(0) });
        if acl.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        let security = Security(unsafe { filesec_init() });
        if security.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mode = mode as libc::mode_t;
        let mut flags = std::ptr::null_mut();
        if unsafe { acl_get_flagset_np(acl.0, &mut flags) } != 0
            || unsafe { acl_add_flag_np(flags, ACL_FLAG_NO_INHERIT) } != 0
            || unsafe {
                filesec_set_property(security.0, FILESEC_MODE, std::ptr::from_ref(&mode).cast())
            } != 0
            || unsafe {
                filesec_set_property(security.0, FILESEC_ACL, std::ptr::from_ref(&acl.0).cast())
            } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(security)
    }

    pub(super) fn create_file(path: &Path, mode: u32) -> io::Result<File> {
        let security = empty_security(mode)?;
        let path = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
        let fd = unsafe {
            openx_np(
                path.as_ptr(),
                libc::O_WRONLY
                    | libc::O_CREAT
                    | libc::O_EXCL
                    | libc::O_CLOEXEC
                    | libc::O_NOFOLLOW
                    | libc::O_NONBLOCK
                    | libc::O_NOCTTY,
                security.0,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub(super) fn create_dir(path: &Path) -> io::Result<()> {
        let security = empty_security(0o700)?;
        let path = CString::new(path.as_os_str().as_bytes()).map_err(io::Error::other)?;
        if unsafe { mkdirx_np(path.as_ptr(), security.0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn private_acl(file: &File) -> io::Result<bool> {
        let acl = Acl(unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) });
        if acl.0.is_null() {
            let error = io::Error::last_os_error();
            return if error.raw_os_error() == Some(libc::ENOENT) {
                Ok(true)
            } else {
                Err(error)
            };
        }
        let mut id = 0;
        loop {
            let mut entry = std::ptr::null_mut();
            if unsafe { acl_get_entry(acl.0, id, &mut entry) } != 0 {
                let error = io::Error::last_os_error();
                return if error.raw_os_error() == Some(libc::EINVAL) {
                    Ok(true)
                } else {
                    Err(error)
                };
            }
            id = -1;
            let mut tag = 0;
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if tag != ACL_EXTENDED_ALLOW {
                continue;
            }
            let mut owner = [0u8; 16];
            let status = unsafe { mbr_uid_to_uuid(libc::geteuid(), owner.as_mut_ptr()) };
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status));
            }
            let qualifier = Acl(unsafe { acl_get_qualifier(entry) });
            if qualifier.0.is_null() {
                return Err(io::Error::last_os_error());
            }
            let principal = unsafe { std::slice::from_raw_parts(qualifier.0.cast::<u8>(), 16) };
            if principal != owner {
                return Ok(false);
            }
        }
    }

    pub(super) fn grant_test_foreign_read_acl(path: &Path) -> io::Result<()> {
        let file = crate::fs::open_private_file(path)
            .map_err(io::Error::other)?
            .ok_or_else(|| io::Error::other("ACL test file is missing"))?;
        let mut principal = [0u8; 16];
        let uid = if crate::fs::current_uid() == 0 {
            u32::MAX - 1
        } else {
            0
        };
        let status = unsafe { mbr_uid_to_uuid(uid, principal.as_mut_ptr()) };
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status));
        }
        let mut acl = Acl(unsafe { acl_init(1) });
        if acl.0.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut entry = std::ptr::null_mut();
        let mut permissions = std::ptr::null_mut();
        if unsafe { acl_create_entry(&mut acl.0, &mut entry) } != 0
            || unsafe { acl_set_tag_type(entry, ACL_EXTENDED_ALLOW) } != 0
            || unsafe { acl_set_qualifier(entry, principal.as_ptr().cast()) } != 0
            || unsafe { acl_get_permset(entry, &mut permissions) } != 0
            || unsafe { acl_add_perm(permissions, 1 << 1) } != 0
            || unsafe { acl_set_fd_np(file.as_raw_fd(), acl.0, ACL_TYPE_EXTENDED) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn copy_acl(source: &File, target: &File) -> io::Result<()> {
        if unsafe {
            libc::fcopyfile(
                source.as_raw_fd(),
                target.as_raw_fd(),
                std::ptr::null_mut(),
                libc::COPYFILE_ACL,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

pub(crate) fn create_private_file(path: &std::path::Path, mode: u32) -> io::Result<std::fs::File> {
    access::create_file(path, mode)
}
pub(crate) fn create_private_dir(path: &std::path::Path) -> io::Result<()> {
    access::create_dir(path)
}
pub(crate) fn private_acl(file: &std::fs::File) -> io::Result<bool> {
    access::private_acl(file)
}
pub(crate) fn copy_user_acl(source: &std::fs::File, target: &std::fs::File) -> io::Result<()> {
    access::copy_acl(source, target)
}

pub(crate) fn grant_test_foreign_read_acl(path: &std::path::Path) -> io::Result<()> {
    access::grant_test_foreign_read_acl(path)
}

pub const DEFAULT_LOGIN_SHELL: &str = "/bin/zsh";
pub(crate) const NOFILE_SOFT_TARGET: Option<u64> = Some(8192);
pub(crate) const HOST_OS: super::HostOs = super::HostOs::MacOs;
pub(crate) const CONSENT_DATABASE: Option<&str> =
    Some("Library/Application Support/com.apple.TCC/TCC.db");
pub(crate) const NO_REPLACE_UNSUPPORTED: [i32; 2] = [libc::ENOTSUP, libc::ENOSYS];
pub(crate) const EXCHANGE_UNSUPPORTED: [i32; 2] = [libc::ENOTSUP, libc::ENOSYS];

#[derive(Debug, Clone)]
pub(crate) struct Proc {
    pub(crate) pid: u32,
    pub(crate) pgid: u32,
    pub(crate) started_at: String,
}

pub(crate) fn read_proc(pid: u32) -> io::Result<Option<Proc>> {
    let raw = libc::c_int::try_from(pid).map_err(io::Error::other)?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).map_err(io::Error::other)?;
    let written = unsafe {
        libc::proc_pidinfo(
            raw,
            libc::PROC_PIDTBSDINFO,
            0,
            std::ptr::from_mut(&mut info).cast(),
            size,
        )
    };
    if written != size {
        let error = io::Error::last_os_error();
        return match (written, error.raw_os_error()) {
            (0, Some(libc::ESRCH)) => Ok(None),
            (0, Some(libc::EPERM)) => read_other_uid(pid).map_err(|other| {
                io::Error::new(
                    error.kind(),
                    format!("cannot read process {pid}: {error}; {other}"),
                )
            }),
            (0, _) => Err(io::Error::new(
                error.kind(),
                format!("cannot read process {pid}: {error}"),
            )),
            _ => Err(io::Error::other(format!(
                "cannot read process {pid}: {written} of {size} bytes"
            ))),
        };
    }
    if info.pbi_status == libc::SZOMB {
        return Ok(None);
    }
    Ok(Some(Proc {
        pid,
        pgid: info.pbi_pgid,
        started_at: start_identity(info.pbi_start_tvsec, info.pbi_start_tvusec),
    }))
}

fn start_identity(seconds: u64, microseconds: u64) -> String {
    format!("{seconds}.{microseconds:06}")
}

fn read_other_uid(pid: u32) -> io::Result<Option<Proc>> {
    let Some(started_at) = sysctl_start(pid)? else {
        return Ok(None);
    };
    let Some(short) = short_info(pid, false)? else {
        return Ok(None);
    };
    match sysctl_start(pid)? {
        None => Ok(None),
        Some(again) if again != started_at => Err(io::Error::other(format!(
            "process {pid} changed while it was read"
        ))),
        Some(_) if short.pbsi_status == libc::SZOMB => Ok(None),
        Some(_) => Ok(Some(Proc {
            pid,
            pgid: short.pbsi_pgid,
            started_at,
        })),
    }
}

const KINFO_PROC_WORDS: usize = 128;

fn sysctl_start(pid: u32) -> io::Result<Option<String>> {
    let raw = libc::c_int::try_from(pid).map_err(io::Error::other)?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, raw];
    let mut buffer = [0u64; KINFO_PROC_WORDS];
    let mut size = size_of_val(&buffer);
    let status = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            4,
            buffer.as_mut_ptr().cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    if size == 0 {
        return Ok(None);
    }
    if size < size_of::<libc::timeval>() {
        return Err(io::Error::other(format!(
            "cannot read process {pid}'s start: {size} bytes"
        )));
    }
    let start = unsafe { buffer.as_ptr().cast::<libc::timeval>().read() };
    let seconds = u64::try_from(start.tv_sec).map_err(io::Error::other)?;
    let microseconds = u64::try_from(start.tv_usec).map_err(io::Error::other)?;
    Ok(Some(start_identity(seconds, microseconds)))
}

fn short_info(pid: u32, zombies: bool) -> io::Result<Option<libc::proc_bsdshortinfo>> {
    let raw = libc::c_int::try_from(pid).map_err(io::Error::other)?;
    let mut info: libc::proc_bsdshortinfo = unsafe { std::mem::zeroed() };
    let size =
        libc::c_int::try_from(size_of::<libc::proc_bsdshortinfo>()).map_err(io::Error::other)?;
    let written = unsafe {
        libc::proc_pidinfo(
            raw,
            libc::PROC_PIDT_SHORTBSDINFO,
            u64::from(zombies),
            std::ptr::from_mut(&mut info).cast(),
            size,
        )
    };
    if written == size {
        return Ok(Some(info));
    }
    let error = io::Error::last_os_error();
    match (written, error.raw_os_error()) {
        (0, Some(libc::ESRCH)) => Ok(None),
        _ => Err(io::Error::new(
            error.kind(),
            format!("cannot read process {pid}'s group: {error}"),
        )),
    }
}

pub(crate) fn working_in(root: &std::path::Path) -> io::Result<Vec<(u32, u32, String)>> {
    use std::os::unix::ffi::OsStrExt;
    let mut capacity = 1024;
    let pids = loop {
        let mut pids: Vec<libc::pid_t> = vec![0; capacity];
        let bytes =
            libc::c_int::try_from(capacity * size_of::<libc::pid_t>()).map_err(io::Error::other)?;
        let filled = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), bytes) };
        let filled = usize::try_from(filled).map_err(|_| io::Error::last_os_error())?;
        if filled < capacity {
            pids.truncate(filled);
            break pids;
        }
        capacity *= 2;
    };
    let size =
        libc::c_int::try_from(size_of::<libc::proc_vnodepathinfo>()).map_err(io::Error::other)?;
    let mut found = Vec::new();
    for pid in pids {
        let Ok(id) = u32::try_from(pid) else {
            continue;
        };
        let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
        let written = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDVNODEPATHINFO,
                0,
                std::ptr::from_mut(&mut info).cast(),
                size,
            )
        };
        if written != size {
            continue;
        }
        let cwd: Vec<u8> = info
            .pvi_cdir
            .vip_path
            .iter()
            .flatten()
            .map(|byte| byte.to_ne_bytes()[0])
            .take_while(|byte| *byte != 0)
            .collect();
        if !std::path::Path::new(std::ffi::OsStr::from_bytes(&cwd)).starts_with(root) {
            continue;
        }
        let Ok(Some(short)) = short_info(id, false) else {
            continue;
        };
        let name: Vec<u8> = short
            .pbsi_comm
            .iter()
            .map(|byte| byte.to_ne_bytes()[0])
            .take_while(|byte| *byte != 0)
            .collect();
        found.push((
            id,
            short.pbsi_ppid,
            String::from_utf8_lossy(&name).into_owned(),
        ));
    }
    Ok(found)
}

pub(crate) fn walk(root: u32, pgid: u32, seen: &[Proc], bare: &[u32]) -> io::Result<super::Walk> {
    let mut walk = super::Walk::default();
    if root <= 1 || pgid <= 1 {
        return Ok(walk);
    }
    let mut queue: Vec<_> = list_pids(libc::proc_listpgrppids, pgid)?
        .into_iter()
        .map(|pid| (pid, None))
        .collect();
    queue.push((root, None));
    for proc in seen {
        match still_runs(proc) {
            Ok(true) => queue.push((proc.pid, Some(proc.started_at.clone()))),
            Ok(false) => {}
            Err(error) => walk.unread.push((proc.pid, error)),
        }
    }
    let me = std::process::id();
    let mut picked = HashSet::new();
    while let Some((pid, expected)) = queue.pop() {
        if pid <= 1 || !picked.insert(pid) {
            continue;
        }
        let read = read_proc(pid);
        if bare.contains(&pid) && matches!(read, Ok(Some(_))) {
            if let Some(error) = super::bare_unread(pid, read) {
                walk.unread.push((pid, error));
            }
            continue;
        }
        match read {
            Ok(None) => continue,
            Ok(Some(proc)) => {
                if expected
                    .as_ref()
                    .is_some_and(|start| *start != proc.started_at)
                {
                    continue;
                }
                if pid != me {
                    walk.live.push(proc);
                }
            }
            Err(error) => walk.unread.push((pid, error)),
        }
        queue.extend(
            list_pids(libc::proc_listchildpids, pid)?
                .into_iter()
                .map(|pid| (pid, None)),
        );
    }
    for &pid in bare {
        if pid <= 1 || !picked.insert(pid) {
            continue;
        }
        if let Some(error) = super::bare_unread(pid, read_proc(pid)) {
            walk.unread.push((pid, error));
        }
    }
    Ok(walk)
}

fn list_pids(
    list: unsafe extern "C" fn(libc::pid_t, *mut libc::c_void, libc::c_int) -> libc::c_int,
    of: u32,
) -> io::Result<Vec<u32>> {
    let of = libc::pid_t::try_from(of).map_err(io::Error::other)?;
    let mut capacity = 16;
    loop {
        let mut pids: Vec<libc::pid_t> = vec![0; capacity];
        let bytes =
            libc::c_int::try_from(capacity * size_of::<libc::pid_t>()).map_err(io::Error::other)?;
        let filled = unsafe { list(of, pids.as_mut_ptr().cast(), bytes) };
        let filled = usize::try_from(filled).map_err(|_| io::Error::last_os_error())?;
        if filled < capacity {
            pids.truncate(filled);
            return Ok(pids
                .into_iter()
                .filter_map(|pid| u32::try_from(pid).ok())
                .collect());
        }
        capacity *= 2;
    }
}

pub(crate) fn group_members(pgid: u32) -> io::Result<Vec<u32>> {
    list_pids(libc::proc_listpgrppids, pgid)
}

pub(crate) fn process_args(pid: u32) -> Option<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStrExt;
    let raw = libc::c_int::try_from(pid).ok()?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, raw];
    let mut size: libc::size_t = 0;
    let sized = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            std::ptr::null_mut(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if sized != 0 || size == 0 {
        return None;
    }
    let mut buffer = vec![0u8; size];
    let read = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buffer.as_mut_ptr().cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    if read != 0 {
        return None;
    }
    buffer.truncate(size);
    let argc = usize::try_from(i32::from_ne_bytes(buffer.get(..4)?.try_into().ok()?)).ok()?;
    let rest = &buffer[4..];
    let path_end = rest.iter().position(|byte| *byte == 0)?;
    let start = path_end + rest[path_end..].iter().position(|byte| *byte != 0)?;
    let args: Vec<std::ffi::OsString> = rest[start..]
        .split(|byte| *byte == 0)
        .take(argc)
        .map(|arg| std::ffi::OsStr::from_bytes(arg).to_owned())
        .collect();
    (!args.is_empty()).then_some(args)
}

pub(crate) fn adopt_orphans() -> io::Result<bool> {
    Ok(false)
}

pub(crate) fn reap_adopted(_program: Option<u32>) -> io::Result<bool> {
    Ok(false)
}

pub(crate) fn owned_group_sigkill_completion(pid: u32) -> super::GroupCompletion {
    probe_owned_group(pid).unwrap_or_else(|reason| super::GroupCompletion::Refused {
        reason,
        ownership_unknown: true,
    })
}

fn probe_owned_group(pid: u32) -> io::Result<super::GroupCompletion> {
    use super::{GroupCompletion, GroupExitAnchor};
    let raw = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    let id = rustix::process::Pid::from_raw(raw)
        .ok_or_else(|| io::Error::other("invalid owned leader"))?;
    let observed = rustix::process::waitid(
        rustix::process::WaitId::Pid(id),
        rustix::process::WaitIdOptions::EXITED
            | rustix::process::WaitIdOptions::NOWAIT
            | rustix::process::WaitIdOptions::NOHANG,
    );
    match observed {
        Ok(Some(status)) if status.exited() || status.killed() || status.dumped() => {}
        Ok(None) => {}
        Ok(Some(status)) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("unknown owned exit status: code={}", status.raw_code()),
            ));
        }
        Err(error) => return Err(error.into()),
    }
    let root = group_root_info(pid)?;
    let anchor = GroupExitAnchor {
        pid,
        started_at: (root.pbi_start_tvsec, root.pbi_start_tvusec),
    };
    Ok(match root_exit_progress(root.pbi_status, root.pbi_flags) {
        RootExitProgress::Zombie => confirm_exited_group(anchor),
        RootExitProgress::InExit => GroupCompletion::AwaitExit(anchor),
        RootExitProgress::Live => GroupCompletion::Refused {
            reason: io::Error::other(format!(
                "owned root remains live: status={}, flags={}",
                root.pbi_status, root.pbi_flags
            )),
            ownership_unknown: false,
        },
        RootExitProgress::Unknown => GroupCompletion::Refused {
            reason: io::Error::other(format!(
                "unknown owned root status: status={}, flags={}",
                root.pbi_status, root.pbi_flags
            )),
            ownership_unknown: true,
        },
    })
}

const PROC_FLAG_INEXIT: u32 = 4;

#[derive(Debug, PartialEq, Eq)]
enum RootExitProgress {
    Zombie,
    InExit,
    Live,
    Unknown,
}

fn root_exit_progress(status: u32, flags: u32) -> RootExitProgress {
    if status == libc::SZOMB {
        return RootExitProgress::Zombie;
    }
    if !matches!(status, libc::SIDL | libc::SRUN | libc::SSLEEP | libc::SSTOP) {
        return RootExitProgress::Unknown;
    }
    if flags & PROC_FLAG_INEXIT != 0 {
        RootExitProgress::InExit
    } else {
        RootExitProgress::Live
    }
}

pub(crate) fn confirm_exited_group(anchor: super::GroupExitAnchor) -> super::GroupCompletion {
    use super::GroupCompletion;
    let before = match group_root_info(anchor.pid) {
        Ok(root)
            if root.pbi_status == libc::SZOMB
                && (root.pbi_start_tvsec, root.pbi_start_tvusec) == anchor.started_at =>
        {
            anchor.started_at
        }
        result => {
            let observed = result.as_ref().map(|root| {
                (
                    root.pbi_status,
                    root.pbi_pid,
                    root.pbi_pgid,
                    root.pbi_ppid,
                    root.pbi_start_tvsec,
                    root.pbi_start_tvusec,
                )
            });
            return GroupCompletion::Refused {
                reason: io::Error::other(format!(
                    "pre-snapshot zombie/identity refused: anchor={anchor:?}, result={observed:?}"
                )),
                ownership_unknown: true,
            };
        }
    };
    let raw = match libc::pid_t::try_from(anchor.pid) {
        Ok(raw) => raw,
        Err(error) => {
            return GroupCompletion::Refused {
                reason: io::Error::other(error),
                ownership_unknown: true,
            };
        }
    };
    let census = group_census(raw);
    let others: Vec<(u32, io::Result<MemberExit>)> = census
        .as_deref()
        .unwrap_or_default()
        .iter()
        .filter(|&&member| member != anchor.pid)
        .map(|&member| (member, member_exit(member)))
        .collect();
    let after = group_root_info(anchor.pid);
    let after_cookie = after
        .as_ref()
        .ok()
        .filter(|root| root.pbi_status == libc::SZOMB)
        .map(|root| (root.pbi_start_tvsec, root.pbi_start_tvusec));
    let after_state = after.as_ref().map(|root| {
        (
            root.pbi_status,
            root.pbi_pid,
            root.pbi_pgid,
            root.pbi_ppid,
            root.pbi_start_tvsec,
            root.pbi_start_tvusec,
        )
    });
    let reason = format!(
        "census/unchanged anchor refused: census={census:?}, others={others:?}, \
         before={before:?}, after={after_state:?}"
    );
    match others_exited(anchor.pid, Some(before), &census, &others, after_cookie) {
        Some(true) => GroupCompletion::Complete,
        Some(false) => GroupCompletion::MembersExiting(anchor),
        None => GroupCompletion::Refused {
            reason: io::Error::other(reason),
            ownership_unknown: after_cookie != Some(before),
        },
    }
}

#[derive(Debug, PartialEq, Eq)]
enum MemberExit {
    Done,
    Exiting,
    Running,
}

fn others_exited(
    pid: u32,
    before: Option<(u64, u64)>,
    census: &io::Result<Vec<u32>>,
    others: &[(u32, io::Result<MemberExit>)],
    after: Option<(u64, u64)>,
) -> Option<bool> {
    let listed = census
        .as_ref()
        .is_ok_and(|members| members.contains(&pid) && members.len() == others.len() + 1);
    if before.is_none() || before != after || !listed {
        return None;
    }
    let mut done = true;
    for (_, exit) in others {
        match exit {
            Ok(MemberExit::Done) => {}
            Ok(MemberExit::Exiting) => done = false,
            Ok(MemberExit::Running) | Err(_) => return None,
        }
    }
    Some(done)
}

fn member_exit(pid: u32) -> io::Result<MemberExit> {
    Ok(match short_info(pid, true)? {
        None => MemberExit::Done,
        Some(info) if info.pbsi_status == libc::SZOMB => MemberExit::Done,
        Some(info) if info.pbsi_flags & PROC_FLAG_INEXIT != 0 => MemberExit::Exiting,
        Some(_) => MemberExit::Running,
    })
}

fn group_root_info(pid: u32) -> io::Result<libc::proc_bsdinfo> {
    let raw = libc::c_int::try_from(pid).map_err(io::Error::other)?;
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).map_err(io::Error::other)?;
    let written = unsafe {
        libc::proc_pidinfo(
            raw,
            libc::PROC_PIDTBSDINFO,
            1,
            std::ptr::from_mut(&mut info).cast(),
            size,
        )
    };
    if written != size
        || info.pbi_pid != pid
        || info.pbi_pgid != pid
        || info.pbi_ppid != std::process::id()
    {
        let errno = if written != size {
            io::Error::last_os_error().raw_os_error()
        } else {
            None
        };
        return Err(io::Error::other(format!(
            "written={written}/{size}, errno={errno:?}, status={}, flags={}, pid={}, pgid={}, ppid={}, caller={}",
            info.pbi_status,
            info.pbi_flags,
            info.pbi_pid,
            info.pbi_pgid,
            info.pbi_ppid,
            std::process::id()
        )));
    }
    Ok(info)
}

fn group_census(pgid: libc::pid_t) -> io::Result<Vec<u32>> {
    let slots = unsafe { libc::proc_listpgrppids(pgid, std::ptr::null_mut(), 0) };
    let slots = usize::try_from(slots).map_err(|_| io::Error::last_os_error())?;
    let mut pids: Vec<libc::pid_t> = vec![0; slots];
    let size = libc::c_int::try_from(size_of_val(pids.as_slice())).map_err(io::Error::other)?;
    let copied = unsafe { libc::proc_listpgrppids(pgid, pids.as_mut_ptr().cast(), size) };
    if copied == -1 {
        return Err(io::Error::last_os_error());
    }
    if usize::try_from(copied).is_ok_and(|copied| copied >= slots) {
        return Err(io::Error::other(format!(
            "the group census filled all {slots} slots, so it may be incomplete"
        )));
    }
    census_pids(copied, &pids)
}

fn census_pids(copied: libc::c_int, pids: &[libc::pid_t]) -> io::Result<Vec<u32>> {
    let copied = usize::try_from(copied)
        .ok()
        .and_then(|copied| pids.get(..copied))
        .ok_or_else(|| io::Error::other(format!("unknown group census size: {copied}")))?;
    copied
        .iter()
        .map(|&pid| u32::try_from(pid).map_err(io::Error::other))
        .collect()
}

#[cfg(test)]
mod tests;
