use std::io;
use std::sync::LazyLock;

use minicode_kernel::error::{BackendError, ErrorCode};
use tokio::sync::watch;

pub const STORAGE_FULL: &str = "storage_full";

static SIGHTINGS: LazyLock<watch::Sender<u64>> = LazyLock::new(|| watch::Sender::new(0));

pub fn io_full(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

pub fn sqlite_full(error: &rusqlite::Error) -> bool {
    error.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull)
}

pub fn storage_full(message: impl Into<String>) -> BackendError {
    seen();
    refused(message)
}

pub fn refused(message: impl Into<String>) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).with_reason(STORAGE_FULL)
}

pub fn seen() {
    SIGHTINGS.send_modify(|count| *count = count.wrapping_add(1));
}

pub fn sightings() -> watch::Receiver<u64> {
    SIGHTINGS.subscribe()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capacity_errors_are_known_by_their_kind_and_code_not_their_text() {
        assert!(io_full(&io::Error::from_raw_os_error(libc::ENOSPC)));
        assert!(io_full(&io::Error::from_raw_os_error(libc::EDQUOT)));
        assert!(!io_full(&io::Error::other("No space left on device")));
        assert!(!io_full(&io::Error::from_raw_os_error(libc::EACCES)));
        let full = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_FULL),
            None,
        );
        assert!(sqlite_full(&full));
        let busy = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            Some("database or disk is full".to_owned()),
        );
        assert!(!sqlite_full(&busy));
    }

    #[test]
    fn a_storage_full_error_is_typed_and_wakes_the_sampler() {
        let mut sightings = sightings();
        sightings.borrow_and_update();
        let error = storage_full("cannot write the blob");
        assert_eq!(
            (error.code, error.reason.as_deref(), error.message.as_str()),
            (
                ErrorCode::Unavailable,
                Some(STORAGE_FULL),
                "cannot write the blob"
            )
        );
        assert!(sightings.has_changed().unwrap());
    }

    #[test]
    fn a_refusal_is_typed_but_is_not_a_sighting() {
        let mut sightings = sightings();
        sightings.borrow_and_update();
        let error = refused("the disk is full there");
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Unavailable, Some(STORAGE_FULL))
        );
        assert!(!sightings.has_changed().unwrap());
    }
}
