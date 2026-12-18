use minicode_protocol::backend::{FullDiskAccess, PermissionsReport};

const APP_BINARY: &str = ".app/Contents/MacOS/";

pub fn granted_path(executable: &str) -> &str {
    match executable.rfind(APP_BINARY) {
        Some(at) => &executable[..at + ".app".len()],
        None => executable,
    }
}

pub fn full_disk_access_holder(report: &PermissionsReport) -> String {
    let path = granted_path(&report.executable);
    report
        .listed_as
        .clone()
        .unwrap_or_else(|| path.rsplit('/').next().unwrap_or(path).to_owned())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FullDiskAccessBadge {
    pub label: &'static str,
    pub granted: bool,
}

pub fn full_disk_access_badge(value: Option<FullDiskAccess>) -> FullDiskAccessBadge {
    match value {
        Some(FullDiskAccess::On) => FullDiskAccessBadge {
            label: "On",
            granted: true,
        },
        Some(FullDiskAccess::Off) => FullDiskAccessBadge {
            label: "Off",
            granted: false,
        },
        Some(FullDiskAccess::Unknown) | None => FullDiskAccessBadge {
            label: "Unknown",
            granted: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_disk_access_badge_reads_as_reacts_on_off_and_unknown() {
        let labels = [
            Some(FullDiskAccess::On),
            Some(FullDiskAccess::Off),
            Some(FullDiskAccess::Unknown),
            None,
        ]
        .map(|value| {
            let badge = full_disk_access_badge(value);
            (badge.label, badge.granted)
        });
        assert_eq!(
            labels,
            [
                ("On", true),
                ("Off", false),
                ("Unknown", false),
                ("Unknown", false)
            ]
        );
    }
}
