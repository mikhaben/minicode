use minicode_platform::fs::{FileLock, LockError};

#[test]
fn a_held_lock_refuses_a_second_holder_and_names_the_first() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lock");
    assert!(!FileLock::is_held(&path).unwrap());

    let lock = FileLock::acquire(&path).unwrap();
    assert!(FileLock::is_held(&path).unwrap());
    match FileLock::acquire(&path) {
        Err(error @ LockError::Held { .. }) => {
            assert!(
                matches!(error, LockError::Held { pid: Some(pid) } if pid == std::process::id())
            );
            assert_eq!(
                error.to_string(),
                format!("the lock is held by pid {}", std::process::id())
            );
        }
        other => panic!("expected Held, got {other:?}"),
    }

    lock.release();
    assert!(!FileLock::is_held(&path).unwrap());
    let _again = FileLock::acquire(&path).unwrap();
}

#[test]
fn a_noted_lock_names_its_holder_and_note() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("credentials.lock");

    let noted = FileLock::acquire_noted(&path, "dev").unwrap();
    assert_eq!(FileLock::holder(&path), Some(std::process::id()));
    assert_eq!(FileLock::holder_note(&path).as_deref(), Some("dev"));
    noted.release();

    let _plain = FileLock::acquire(&path).unwrap();
    assert_eq!(FileLock::holder(&path), Some(std::process::id()));
    assert_eq!(FileLock::holder_note(&path), None);
}
