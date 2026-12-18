use std::time::Duration;

use minicode_host::internals::fault::{
    Starts, begin_start, note_failure, read_starts, reset, reset_after_serving,
};

fn data_dir() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    minicode_platform::fs::ensure_private_dir(&dir.path().join("server")).unwrap();
    dir
}

#[test]
fn the_sixth_start_after_five_failures_is_refused_naming_the_last_reason() {
    let dir = data_dir();
    for attempt in 1..=5 {
        assert_eq!(begin_start(dir.path(), i64::from(attempt)).unwrap(), None);
        note_failure(dir.path(), "lock_held").unwrap();
    }
    let fault = begin_start(dir.path(), 99).unwrap().unwrap();
    assert_eq!(fault.reason, "restart_cap");
    assert!(
        fault.message.contains("last reason: lock_held"),
        "{}",
        fault.message
    );
    assert!(
        fault.message.contains(&format!(
            "fix the cause, then use Start or Update in the app, or run `{} service install`, \
             which resets the count",
            dir.path().join("bin/minicode-host").display()
        )),
        "{}",
        fault.message
    );
    let starts = read_starts(dir.path());
    assert_eq!((starts.failures, starts.first_at), (5, Some(1)));

    reset(dir.path()).unwrap();
    assert_eq!(begin_start(dir.path(), 100).unwrap(), None);
    assert_eq!(read_starts(dir.path()).failures, 1);
}

#[tokio::test(start_paused = true)]
async fn the_count_resets_only_after_60_s_of_serving() {
    let dir = data_dir();
    begin_start(dir.path(), 1).unwrap();
    let started = tokio::time::Instant::now();
    let reset = tokio::spawn(reset_after_serving(dir.path().to_owned()));
    tokio::task::yield_now().await;

    tokio::time::advance(Duration::from_secs(59)).await;
    tokio::task::yield_now().await;
    assert_eq!(read_starts(dir.path()).failures, 1);

    reset.await.unwrap();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_secs(60) && elapsed < Duration::from_secs(61),
        "{elapsed:?}"
    );
    assert_eq!(read_starts(dir.path()), Starts::default());
}
