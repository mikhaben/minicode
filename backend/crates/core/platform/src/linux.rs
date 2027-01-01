use std::collections::{HashMap, HashSet};
use std::io;

const GPU_TOOL_DEADLINE: std::time::Duration = std::time::Duration::from_secs(1);
const GPU_TOOL_MAX_BYTES: usize = 1 << 20;

pub(crate) async fn read_gpus() -> Result<Vec<crate::gpu::GpuReading>, crate::gpu::GpuReadError> {
    let mut readings = if std::path::Path::new("/usr/bin/nvidia-smi").is_file() {
        let csv = gpu_tool(
            "/usr/bin/nvidia-smi",
            &[
                "--query-gpu=name,utilization.gpu,memory.used,memory.total",
                "--format=csv,noheader,nounits",
            ],
        )
        .await?;
        crate::gpu::parse_nvidia_smi(&csv)
    } else {
        vec![]
    };
    readings.extend(crate::gpu::read_amd_sysfs(std::path::Path::new(
        "/sys/class/drm",
    )));
    Ok(readings)
}

pub(crate) fn bonjour_label() -> Option<String> {
    None
}

pub(crate) fn interface_addresses() -> io::Result<Vec<crate::lan::InterfaceAddress>> {
    Ok(Vec::new())
}

pub(crate) fn disk_purgeable(_path: &std::path::Path) -> io::Result<u64> {
    Ok(0)
}

async fn gpu_tool(program: &str, args: &[&str]) -> Result<String, crate::gpu::GpuReadError> {
    use crate::gpu::GpuReadError;
    use crate::process::command::{CommandError, RunOptions, run_command};

    let cancel = tokio_util::sync::CancellationToken::new();
    let mut options = RunOptions {
        input: None,
        max_bytes: GPU_TOOL_MAX_BYTES,
        env: minicode_kernel::EnvMap::default(),
        cancel: cancel.clone(),
        guard: None,
        user_umask: 0o077,
        on_chunk: None,
    };
    let args = args
        .iter()
        .map(std::ffi::OsString::from)
        .collect::<Vec<_>>();
    let command = run_command(
        std::ffi::OsStr::new(program),
        std::path::Path::new("/"),
        &args,
        &mut options,
    );
    tokio::pin!(command);
    let failed = |error: CommandError| match error {
        CommandError::Cancelled => GpuReadError::Timeout,
        other => GpuReadError::Io(other.to_string()),
    };
    let output = tokio::select! {
        output = &mut command => output,
        _ = tokio::time::sleep(GPU_TOOL_DEADLINE) => {
            cancel.cancel();
            command.await.map_err(failed)?;
            return Err(GpuReadError::Timeout);
        }
    }
    .map_err(failed)?;
    if output.truncated {
        return Err(GpuReadError::Limit {
            limit: GPU_TOOL_MAX_BYTES as u64,
            actual: output.stdout_bytes,
        });
    }
    if output.code != Some(0) {
        return Err(GpuReadError::Exit(output.code.unwrap_or(-1)));
    }
    String::from_utf8(output.stdout).map_err(|error| GpuReadError::Io(error.to_string()))
}

pub const TAILSCALE_APP_BINARY: Option<&str> = None;

pub(crate) fn create_private_file(path: &std::path::Path, mode: u32) -> io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
}

pub(crate) fn create_private_dir(path: &std::path::Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path)
}

pub(crate) fn private_acl(_file: &std::fs::File) -> io::Result<bool> {
    Ok(true)
}

pub(crate) fn copy_user_acl(_source: &std::fs::File, _target: &std::fs::File) -> io::Result<()> {
    Ok(())
}

pub const DEFAULT_LOGIN_SHELL: &str = "/bin/bash";
pub(crate) const NOFILE_SOFT_TARGET: Option<u64> = None;
pub(crate) const HOST_OS: super::HostOs = super::HostOs::Linux;
pub(crate) const CONSENT_DATABASE: Option<&str> = None;
pub(crate) const NO_REPLACE_UNSUPPORTED: [i32; 1] = [libc::ENOSYS];
pub(crate) const EXCHANGE_UNSUPPORTED: [i32; 2] = [libc::ENOSYS, libc::EINVAL];

#[derive(Debug, Clone)]
pub(crate) struct Proc {
    pub(crate) pid: u32,
    ppid: u32,
    pub(crate) pgid: u32,
    pub(crate) started_at: String,
}

pub(crate) fn walk(root: u32, pgid: u32, seen: &[Proc], bare: &[u32]) -> io::Result<super::Walk> {
    if root <= 1 || pgid <= 1 {
        return Ok(super::Walk::default());
    }
    let bare: Vec<u32> = bare
        .iter()
        .copied()
        .filter(|pid| *pid > 1 && *pid != root)
        .collect();
    let Snapshot {
        mut procs,
        mut unread,
    } = snapshot()?;
    procs.retain(|proc| !bare.contains(&proc.pid));
    unread.retain(|(pid, _)| !bare.contains(pid));
    let mut listed: HashSet<u32> = procs
        .iter()
        .map(|proc| proc.pid)
        .chain(unread.iter().map(|(pid, _)| *pid))
        .collect();
    let known = std::iter::once((root, None)).chain(
        seen.iter()
            .map(|proc| (proc.pid, Some(proc.started_at.as_str()))),
    );
    for (pid, started_at) in known {
        if !listed.insert(pid) {
            continue;
        }
        match read_proc(pid) {
            Ok(Some(proc)) if started_at.is_none_or(|then| then == proc.started_at) => {
                procs.push(proc);
            }
            Ok(_) => {}
            Err(error) => unread.push((pid, error)),
        }
    }
    let mut walk = members(&procs, unread, root, pgid, seen);
    for pid in bare {
        if let Some(error) = super::bare_unread(pid, read_proc(pid)) {
            walk.unread.push((pid, error));
        }
    }
    Ok(walk)
}

fn members(
    procs: &[Proc],
    unread: Vec<(u32, io::Error)>,
    root: u32,
    pgid: u32,
    seen: &[Proc],
) -> super::Walk {
    if root <= 1 || pgid <= 1 {
        return super::Walk::default();
    }
    let seen: HashMap<u32, &str> = seen
        .iter()
        .map(|proc| (proc.pid, proc.started_at.as_str()))
        .collect();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for proc in procs {
        children.entry(proc.ppid).or_default().push(proc.pid);
    }
    let mut queue: Vec<u32> = procs
        .iter()
        .filter(|proc| proc.pgid == pgid || seen.get(&proc.pid) == Some(&proc.started_at.as_str()))
        .map(|proc| proc.pid)
        .collect();
    queue.push(root);
    let mut picked = HashSet::new();
    while let Some(pid) = queue.pop() {
        if picked.insert(pid)
            && let Some(kids) = children.get(&pid)
        {
            queue.extend(kids);
        }
    }
    let me = std::process::id();
    let live = procs
        .iter()
        .filter(|proc| picked.contains(&proc.pid) && proc.pid != me && proc.pid > 1)
        .cloned()
        .collect();
    let unread = unread
        .into_iter()
        .filter(|(pid, _)| *pid == root || seen.contains_key(pid))
        .collect();
    super::Walk { live, unread }
}

pub(crate) fn group_members(pgid: u32) -> io::Result<Vec<u32>> {
    let Snapshot { procs, .. } = snapshot()?;
    Ok(procs
        .into_iter()
        .filter(|proc| proc.pgid == pgid)
        .map(|proc| proc.pid)
        .collect())
}

pub(crate) fn process_args(pid: u32) -> Option<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStrExt;
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let cmdline = cmdline.strip_suffix(&[0]).unwrap_or(&cmdline);
    if cmdline.is_empty() {
        return None;
    }
    Some(
        cmdline
            .split(|byte| *byte == 0)
            .map(|arg| std::ffi::OsStr::from_bytes(arg).to_owned())
            .collect(),
    )
}

pub(crate) fn adopt_orphans() -> io::Result<bool> {
    let on: libc::c_ulong = 1;
    let unused: libc::c_ulong = 0;
    let result = unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, on, unused, unused, unused) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(true)
}

pub(crate) fn reap_adopted(program: Option<u32>) -> io::Result<bool> {
    loop {
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let looked = unsafe {
            libc::waitid(
                libc::P_ALL,
                0,
                &raw mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT | libc::__WALL,
            )
        };
        if looked == -1 {
            let error = io::Error::last_os_error();
            match error.raw_os_error() {
                Some(libc::ECHILD) => return Ok(true),
                Some(libc::EINTR) => continue,
                _ => return Err(error),
            }
        }
        let pid = unsafe { info.si_pid() };
        if pid <= 0 || u32::try_from(pid).ok() == program {
            return Ok(false);
        }
        let reaped =
            unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG | libc::__WALL) };
        if reaped != pid {
            return Err(if reaped == -1 {
                io::Error::last_os_error()
            } else {
                io::Error::other(format!("exited child {pid} was not reaped"))
            });
        }
    }
}

struct Snapshot {
    procs: Vec<Proc>,
    unread: Vec<(u32, io::Error)>,
}

fn snapshot() -> io::Result<Snapshot> {
    let mut procs = Vec::new();
    let mut unread = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        match read_stat(pid) {
            Ok(Stat::Live(proc)) => procs.push(proc),
            Ok(Stat::Dead | Stat::Missing) => {}
            Err(error) => unread.push((pid, error)),
        }
    }
    Ok(Snapshot { procs, unread })
}

pub(crate) fn read_proc(pid: u32) -> io::Result<Option<Proc>> {
    match read_stat(pid)? {
        Stat::Live(proc) => Ok(Some(proc)),
        Stat::Dead => Ok(None),
        Stat::Missing => present(pid),
    }
}

pub(crate) fn working_in(root: &std::path::Path) -> io::Result<Vec<(u32, u32, String)>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(cwd) = std::fs::read_link(entry.path().join("cwd")) else {
            continue;
        };
        if !cwd.starts_with(root) {
            continue;
        }
        let Ok(Stat::Live(proc)) = read_stat(pid) else {
            continue;
        };
        let name = std::fs::read_to_string(entry.path().join("comm")).unwrap_or_default();
        found.push((pid, proc.ppid, name.trim_end().to_owned()));
    }
    Ok(found)
}

enum Stat {
    Live(Proc),
    Dead,
    Missing,
}

fn present(pid: u32) -> io::Result<Option<Proc>> {
    let raw = libc::pid_t::try_from(pid).map_err(io::Error::other)?;
    let id = rustix::process::Pid::from_raw(raw)
        .ok_or_else(|| io::Error::other(format!("invalid process id {pid}")))?;
    let hidden = |kind: io::ErrorKind, detail: &str| {
        Err(io::Error::new(
            kind,
            format!("process {pid} exists but /proc doesn't show it{detail}"),
        ))
    };
    match rustix::process::test_kill_process(id) {
        Err(errno) if errno == rustix::io::Errno::SRCH => Ok(None),
        Ok(()) => hidden(io::ErrorKind::Other, ""),
        Err(errno) => hidden(io::Error::from(errno).kind(), &format!(": {errno}")),
    }
}

fn read_stat(pid: u32) -> io::Result<Stat> {
    let stat = match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => stat,
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            return Ok(Stat::Missing);
        }
        Err(error) => return Err(error),
    };
    let unparsable = || {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("cannot parse /proc/{pid}/stat"),
        )
    };
    let (_, rest) = stat.rsplit_once(')').ok_or_else(unparsable)?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    if matches!(fields.first(), Some(&"Z" | &"X")) {
        return Ok(Stat::Dead);
    }
    let field = |index: usize| fields.get(index).copied().ok_or_else(unparsable);
    Ok(Stat::Live(Proc {
        pid,
        ppid: field(1)?.parse().map_err(|_| unparsable())?,
        pgid: field(2)?.parse().map_err(|_| unparsable())?,
        started_at: format!("{}+{}", boot_id(), field(19)?),
    }))
}

fn boot_id() -> &'static str {
    static BOOT_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    BOOT_ID.get_or_init(|| {
        std::fs::read_to_string("/proc/sys/kernel/random/boot_id")
            .map(|id| id.trim().to_owned())
            .unwrap_or_default()
    })
}

pub(crate) fn owned_group_sigkill_completion(_pid: u32) -> super::GroupCompletion {
    super::GroupCompletion::Refused {
        reason: io::Error::other("no Linux zombie-only-group exception"),
        ownership_unknown: false,
    }
}

pub(crate) fn confirm_exited_group(_anchor: super::GroupExitAnchor) -> super::GroupCompletion {
    super::GroupCompletion::Refused {
        reason: io::Error::other("no Linux zombie-only-group exception"),
        ownership_unknown: false,
    }
}
