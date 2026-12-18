use super::*;

#[test]
fn private_files_without_extended_acls_are_accepted() {
    let root = tempfile::tempdir().unwrap();
    let ordinary = root.path().join("ordinary");
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&ordinary)
        .unwrap();
    assert!(private_acl(&file).unwrap());
    let private = root.path().join("private");
    let file = crate::fs::create_private_file(&private).unwrap();
    assert!(private_acl(&file).unwrap());
    crate::fs::check_private(&private).unwrap();
}

fn chmod_acl(path: &std::path::Path, entry: &str) {
    let output = std::process::Command::new("/bin/chmod")
        .args(["+a", entry])
        .arg(path)
        .output()
        .unwrap();
    assert!(output.status.success(), "{:?}", output);
}

#[test]
fn private_creators_block_inherited_acl_grants_and_checks_refuse_existing_grants() {
    let root = tempfile::tempdir().unwrap();
    chmod_acl(
        root.path(),
        "everyone allow read,readattr,search,file_inherit,directory_inherit",
    );
    let file = root.path().join("secret");
    crate::fs::write_atomic(&file, b"secret").unwrap();
    crate::fs::check_private(&file).unwrap();
    let executable = root.path().join("executable");
    crate::fs::create_private_executable(&executable).unwrap();
    crate::fs::check_private(&executable).unwrap();
    let directory = root.path().join("private-dir");
    crate::fs::ensure_private_dir(&directory).unwrap();
    crate::fs::check_private(&directory).unwrap();
    let lock = root.path().join("private-lock");
    let held = crate::fs::FileLock::acquire(&lock).unwrap();
    crate::fs::check_private(&lock).unwrap();
    held.release();
    chmod_acl(&file, "everyone allow read");
    assert!(matches!(
        crate::fs::check_private(&file),
        Err(crate::fs::FsError::InsecureAcl { .. })
    ));
    assert_eq!(std::fs::read(&file).unwrap(), b"secret");
}

#[test]
fn user_replacement_keeps_existing_acls() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("config");
    std::fs::write(&path, b"before").unwrap();
    chmod_acl(&path, "everyone deny write");
    let before = std::process::Command::new("/bin/ls")
        .args(["-le"])
        .arg(&path)
        .output()
        .unwrap();
    crate::fs::stage_user_file(&path, b"after", crate::fs::NewFileMode::Private)
        .unwrap()
        .commit()
        .unwrap();
    let after = std::process::Command::new("/bin/ls")
        .args(["-le"])
        .arg(&path)
        .output()
        .unwrap();
    let acl_lines = |bytes: &[u8]| {
        String::from_utf8_lossy(bytes)
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(acl_lines(&before.stdout), acl_lines(&after.stdout));
    assert!(acl_lines(&after.stdout).contains("everyone deny write"));
    assert_eq!(std::fs::read(&path).unwrap(), b"after");
}

#[test]
fn in_exit_is_only_await_evidence_and_live_or_unknown_is_not() {
    assert_eq!(
        root_exit_progress(libc::SRUN, PROC_FLAG_INEXIT),
        RootExitProgress::InExit
    );
    assert_eq!(root_exit_progress(libc::SZOMB, 0), RootExitProgress::Zombie);
    assert_eq!(root_exit_progress(libc::SRUN, 0), RootExitProgress::Live);
    assert_eq!(
        root_exit_progress(0, PROC_FLAG_INEXIT),
        RootExitProgress::Unknown
    );
}

#[test]
fn owned_zombie_anchor_as_sole_member_confirms_completion() {
    assert_eq!(
        others_exited(42, Some((1, 2)), &Ok(vec![42]), &[], Some((1, 2))),
        Some(true)
    );
}

#[test]
fn other_members_count_once_exited_and_wait_while_exiting() {
    let census = Ok(vec![42, 43, 44]);
    let exits = |a, b| [(43, Ok(a)), (44, Ok(b))];
    let done = exits(MemberExit::Done, MemberExit::Done);
    assert_eq!(
        others_exited(42, Some((1, 2)), &census, &done, Some((1, 2))),
        Some(true)
    );
    let exiting = exits(MemberExit::Done, MemberExit::Exiting);
    assert_eq!(
        others_exited(42, Some((1, 2)), &census, &exiting, Some((1, 2))),
        Some(false)
    );
    let running = exits(MemberExit::Exiting, MemberExit::Running);
    assert_eq!(
        others_exited(42, Some((1, 2)), &census, &running, Some((1, 2))),
        None
    );
    let unreadable = [
        (43, Ok(MemberExit::Done)),
        (44, Err(io::Error::from_raw_os_error(libc::EPERM))),
    ];
    assert_eq!(
        others_exited(42, Some((1, 2)), &census, &unreadable, Some((1, 2))),
        None
    );
    assert_eq!(
        others_exited(42, Some((1, 2)), &census, &done[..1], Some((1, 2))),
        None
    );
}

#[test]
fn this_process_reads_as_a_running_member() {
    assert_eq!(
        member_exit(std::process::id()).unwrap(),
        MemberExit::Running
    );
}

#[test]
fn census_sizes_beyond_the_buffer_fail_closed() {
    assert_eq!(census_pids(1, &[42, 0]).unwrap(), vec![42]);
    assert!(census_pids(3, &[42, 43]).is_err());
    assert!(census_pids(-2, &[42, 43]).is_err());
    assert!(census_pids(1, &[-1, 0]).is_err());
}

#[test]
fn other_member_absent_anchor_and_unknown_identity_fail_closed() {
    let gone = [(43, Ok(MemberExit::Done))];
    let refused =
        |census: io::Result<Vec<u32>>, others: &[(u32, io::Result<MemberExit>)], before, after| {
            others_exited(42, before, &census, others, after).is_none()
        };
    assert!(refused(Ok(vec![43]), &gone, Some((1, 2)), Some((1, 2))));
    assert!(refused(Ok(vec![]), &[], Some((1, 2)), Some((1, 2))));
    assert!(refused(Ok(vec![42]), &[], None, Some((1, 2))));
    assert!(refused(Ok(vec![42]), &[], Some((1, 2)), None));
    assert!(refused(Ok(vec![42]), &[], Some((1, 2)), Some((1, 3))));
    assert!(refused(
        Err(io::Error::from_raw_os_error(libc::EPERM)),
        &[],
        Some((1, 2)),
        Some((1, 2))
    ));
}

fn primary_refusal(pid: u32) -> Option<i32> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(size_of::<libc::proc_bsdinfo>()).unwrap();
    let written = unsafe {
        libc::proc_pidinfo(
            libc::c_int::try_from(pid).unwrap(),
            libc::PROC_PIDTBSDINFO,
            0,
            std::ptr::from_mut(&mut info).cast(),
            size,
        )
    };
    (written != size).then(|| io::Error::last_os_error().raw_os_error().unwrap())
}

#[test]
fn a_setuid_helper_keeps_the_identity_it_had_before_its_exec() {
    use std::io::Write;
    struct Reaped(std::process::Child);
    impl Drop for Reaped {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let mut child = Reaped(
        std::process::Command::new("/bin/sh")
            .args(["-c", "read go; exec /usr/bin/top -l 0 -s 1"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let pid = child.0.id();
    let before = read_proc(pid).unwrap().expect("the shell runs");
    assert_eq!(primary_refusal(pid), None);
    child.0.stdin.take().unwrap().write_all(b"go\n").unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while primary_refusal(pid) != Some(libc::EPERM) {
        assert!(
            std::time::Instant::now() < deadline,
            "top never ran as root"
        );
        std::thread::yield_now();
    }
    let after = read_proc(pid).unwrap().expect("the helper reads");
    assert_eq!(
        (after.pgid, &after.started_at),
        (before.pgid, &before.started_at)
    );
    assert!(still_runs(&before).unwrap());
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    assert!(!still_runs(&before).unwrap());
}

#[test]
fn the_fallback_reads_a_zombie_as_gone() {
    let mut child = std::process::Command::new("/usr/bin/true").spawn().unwrap();
    let id = rustix::process::Pid::from_raw(i32::try_from(child.id()).unwrap()).unwrap();
    rustix::process::waitid(
        rustix::process::WaitId::Pid(id),
        rustix::process::WaitIdOptions::EXITED | rustix::process::WaitIdOptions::NOWAIT,
    )
    .unwrap();
    assert!(read_other_uid(child.id()).unwrap().is_none());
    child.wait().unwrap();
}
