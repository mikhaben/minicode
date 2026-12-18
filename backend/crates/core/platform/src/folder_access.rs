use std::io;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FullDiskAccess {
    On,
    Off,
    Unknown,
}

pub fn full_disk_access(home: &Path) -> io::Result<Option<FullDiskAccess>> {
    let Some(relative) = crate::CONSENT_DATABASE else {
        return Ok(None);
    };
    let path = home.join(relative);
    minicode_kernel::testing::require_contained(&path).map_err(io::Error::other)?;
    Ok(Some(open_access(&path)))
}

fn open_access(database: &Path) -> FullDiskAccess {
    match std::fs::File::open(database) {
        Ok(_) => FullDiskAccess::On,
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => FullDiskAccess::Off,
        Err(_) => FullDiskAccess::Unknown,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_disk_access_follows_opening_the_consent_database() {
        let home = tempfile::tempdir().unwrap();
        let database = home.path().join("TCC.db");
        assert_eq!(open_access(&database), FullDiskAccess::Unknown);
        std::fs::write(&database, b"").unwrap();
        assert_eq!(open_access(&database), FullDiskAccess::On);
        assert_eq!(
            crate::CONSENT_DATABASE.is_some(),
            crate::host_os() == crate::HostOs::MacOs
        );
    }
}
