use super::*;

#[test]
fn a_successful_direct_group_signal_is_not_repeated() {
    let mut group = DirectGroupSignal { pgid: Some(42) };
    group
        .signal_with(|pid, grouped, signal| {
            assert_eq!((pid, grouped, signal), (42, true, SIGKILL));
            Ok(())
        })
        .unwrap();
    group
        .signal_with(|_, _, _| panic!("an acknowledged group must not be signalled again"))
        .unwrap();
}

#[test]
fn a_failed_direct_group_signal_keeps_its_cleanup_obligation() {
    let mut group = DirectGroupSignal { pgid: Some(42) };
    let denied = group.signal_with(|_, _, _| Err(io::Error::from_raw_os_error(libc::EPERM)));
    assert_eq!(denied.unwrap_err().raw_os_error(), Some(libc::EPERM));
    group
        .signal_with(|pid, grouped, signal| {
            assert_eq!((pid, grouped, signal), (42, true, SIGKILL));
            Ok(())
        })
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn busy_spawns_are_attempted_again_a_few_times() {
    let busy = || io::Error::from_raw_os_error(libc::ETXTBSY);
    let mut attempts = 0;
    let started = Instant::now();
    let spawned = retry_text_file_busy(|| {
        attempts += 1;
        if attempts < 3 {
            Err(busy())
        } else {
            Ok(attempts)
        }
    })
    .await;
    assert_eq!(spawned.unwrap(), 3);
    assert_eq!(started.elapsed(), Duration::from_millis(60));
    let mut attempts = 0;
    let error = retry_text_file_busy(|| -> io::Result<()> {
        attempts += 1;
        Err(busy())
    })
    .await
    .unwrap_err();
    assert_eq!((error.raw_os_error(), attempts), (Some(libc::ETXTBSY), 4));
    let mut attempts = 0;
    let error = retry_text_file_busy(|| -> io::Result<()> {
        attempts += 1;
        Err(io::Error::from_raw_os_error(libc::ENOENT))
    })
    .await
    .unwrap_err();
    assert_eq!((error.raw_os_error(), attempts), (Some(libc::ENOENT), 1));
}

#[test]
fn rh_descendant_signals_require_a_fresh_confirmed_identity() {
    let proc = read_proc(std::process::id()).unwrap().unwrap();
    signal_proc_with(
        &proc,
        SIGKILL,
        |_| Ok(false),
        |_, _, _| panic!("reused pid signalled"),
    )
    .unwrap();
    let unknown = signal_proc_with(
        &proc,
        SIGKILL,
        |_| Err(io::Error::from_raw_os_error(libc::EACCES)),
        |_, _, _| panic!("unknown pid signalled"),
    );
    assert_eq!(unknown.unwrap_err().raw_os_error(), Some(libc::EACCES));
    let denied = signal_proc_with(
        &proc,
        SIGKILL,
        |_| Ok(true),
        |pid, group, signal| {
            assert_eq!((pid, group, signal), (proc.pid, false, SIGKILL));
            Err(io::Error::from_raw_os_error(libc::EPERM))
        },
    );
    assert_eq!(denied.unwrap_err().raw_os_error(), Some(libc::EPERM));

    let mut stale = proc.clone();
    stale.started_at = Default::default();
    signal_proc(&stale, -999).unwrap();
    assert!(
        signal_proc(&proc, -999).is_err(),
        "matching identity reaches the syscall"
    );
}

#[test]
fn only_confirmed_group_sigkill_eperm_can_complete() {
    let denied = io::Error::from_raw_os_error(libc::EPERM);
    assert!(group_failure_completed(true, SIGKILL, &denied, || true));
    assert!(!group_failure_completed(true, SIGKILL, &denied, || false));
    assert!(!group_failure_completed(
        false,
        SIGKILL,
        &denied,
        || panic!("positive pid must not be classified")
    ));
    assert!(!group_failure_completed(true, SIGTERM, &denied, || panic!(
        "TERM must not be classified"
    )));
    assert!(!group_failure_completed(
        true,
        SIGKILL,
        &io::Error::from_raw_os_error(libc::EACCES),
        || panic!("other error must not be classified")
    ));
}

fn modeled_pending_signal() -> io::Result<()> {
    let anchor = crate::GroupExitAnchor {
        pid: 42,
        started_at: (1, 2),
    };
    let source = io::Error::from_raw_os_error(libc::EPERM);
    Err(io::Error::new(
        source.kind(),
        SignalFailure::new(
            42,
            true,
            SIGKILL,
            source,
            Some(crate::GroupCompletion::AwaitExit(anchor)),
        ),
    ))
}

#[tokio::test]
async fn modeled_await_exit_observes_once_then_confirms_once() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    use tokio::sync::Notify;
    let started = Arc::new(Notify::new());
    let release = Arc::new(Notify::new());
    let confirmed = Arc::new(AtomicUsize::new(0));
    let ready = started.clone();
    let gate = release.clone();
    let count = confirmed.clone();
    let task = tokio::spawn(settle_group_signal_with(
        modeled_pending_signal(),
        move |pid| async move {
            assert_eq!(pid, 42);
            ready.notify_one();
            gate.notified().await;
            Ok(())
        },
        move |anchor| {
            assert_eq!(
                anchor,
                crate::GroupExitAnchor {
                    pid: 42,
                    started_at: (1, 2)
                }
            );
            count.fetch_add(1, Ordering::Relaxed);
            crate::GroupCompletion::Complete
        },
    ));
    started.notified().await;
    assert_eq!(confirmed.load(Ordering::Relaxed), 0);
    release.notify_one();
    assert!(task.await.unwrap().is_ok());
    assert_eq!(confirmed.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn modeled_live_or_unknown_refusal_never_waits_or_confirms() {
    for ownership_unknown in [false, true] {
        let source = io::Error::from_raw_os_error(libc::EPERM);
        let failure = SignalFailure::new(
            42,
            true,
            SIGKILL,
            source,
            Some(crate::GroupCompletion::Refused {
                reason: io::Error::other("modeled live/unknown root"),
                ownership_unknown,
            }),
        );
        let error = settle_group_signal_with(
            Err(io::Error::new(failure.source.kind(), failure)),
            |_| async { panic!("live/unknown root must not enter deferred observation") },
            |_| panic!("live/unknown root must not confirm"),
        )
        .await
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(signal_ownership_unknown(&error), ownership_unknown);
        assert_eq!(
            error
                .get_ref()
                .unwrap()
                .downcast_ref::<SignalFailure>()
                .unwrap()
                .source
                .raw_os_error(),
            Some(libc::EPERM)
        );
    }
}

#[tokio::test]
async fn modeled_other_group_member_keeps_original_permission_error() {
    let error = settle_group_signal_with(
        modeled_pending_signal(),
        |_| async { Ok(()) },
        |_| crate::GroupCompletion::Refused {
            reason: io::Error::other("modeled other group member"),
            ownership_unknown: false,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    let source = error
        .get_ref()
        .unwrap()
        .downcast_ref::<SignalFailure>()
        .unwrap();
    assert_eq!(source.source.raw_os_error(), Some(libc::EPERM));
    assert!(!signal_ownership_unknown(&error));
}

fn modeled_members_exiting() -> io::Result<()> {
    let anchor = crate::GroupExitAnchor {
        pid: 42,
        started_at: (1, 2),
    };
    let source = io::Error::from_raw_os_error(libc::EPERM);
    Err(io::Error::new(
        source.kind(),
        SignalFailure::new(
            42,
            true,
            SIGKILL,
            source,
            Some(crate::GroupCompletion::MembersExiting(anchor)),
        ),
    ))
}

#[tokio::test(start_paused = true)]
async fn modeled_members_in_their_exit_are_waited_for_within_the_bound() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let anchor = crate::GroupExitAnchor {
        pid: 42,
        started_at: (1, 2),
    };
    let looks = AtomicUsize::new(0);
    let settled = settle_group_signal_with(
        modeled_members_exiting(),
        |_| async { Ok(()) },
        |_| {
            if looks.fetch_add(1, Ordering::Relaxed) < 2 {
                crate::GroupCompletion::MembersExiting(anchor)
            } else {
                crate::GroupCompletion::Complete
            }
        },
    )
    .await;
    assert!(settled.is_ok(), "{settled:?}");
    assert_eq!(looks.load(Ordering::Relaxed), 3);

    let started = Instant::now();
    let error = settle_group_signal_with(
        modeled_members_exiting(),
        |_| async { Ok(()) },
        |_| crate::GroupCompletion::MembersExiting(anchor),
    )
    .await
    .unwrap_err();
    assert!(started.elapsed() >= MEMBERS_EXIT_WITHIN);
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(!signal_ownership_unknown(&error));
    assert!(
        error
            .to_string()
            .contains("members_exit_ms=1000, asked for"),
        "{error}"
    );
}

#[tokio::test]
async fn modeled_exit_observation_error_never_confirms_or_retains_ownership() {
    let error = settle_group_signal_with(
        modeled_pending_signal(),
        |_| async { Err(io::Error::from_raw_os_error(libc::ECHILD)) },
        |_| panic!("failed observation must not confirm"),
    )
    .await
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    assert!(signal_ownership_unknown(&error));
    let source = error
        .get_ref()
        .unwrap()
        .downcast_ref::<SignalFailure>()
        .unwrap();
    assert_eq!(source.source.raw_os_error(), Some(libc::EPERM));
}

#[tokio::test]
async fn modeled_drop_during_deferred_observation_drops_waiter_without_confirmation() {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    use tokio::sync::Notify;
    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let started = Arc::new(Notify::new());
    let gate = Arc::new(Notify::new());
    let dropped = Arc::new(AtomicBool::new(false));
    let ready = started.clone();
    let flag = dropped.clone();
    let task = tokio::spawn(settle_group_signal_with(
        modeled_pending_signal(),
        |_| async move {
            let _owned = Dropped(flag);
            ready.notify_one();
            gate.notified().await;
            Ok(())
        },
        |_| panic!("dropped observation must not confirm"),
    ));
    started.notified().await;
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    assert!(dropped.load(Ordering::Relaxed));
}
