use minicode_kernel::LimitExceeded;
use minicode_protocol::settings::{BranchNamingMode, SettingChange, WorktreeKeepWhen};

pub(super) fn invalid(change: &SettingChange) -> Option<&'static str> {
    match change {
        SettingChange::WorktreesBranchNamingMode(BranchNamingMode::Unknown) => {
            Some("static, semantic or custom")
        }
        SettingChange::WorktreesKeepLocalChanges(WorktreeKeepWhen::Unknown) => {
            Some("any-local-files, uncommitted-changes or tracked-changes")
        }
        SettingChange::WorktreesInactiveDays(Some(0)) => Some("1 or more, or null for off"),
        SettingChange::WorktreesBranchPrefix(prefix) if !valid_prefix(prefix) => {
            Some("a valid Git branch namespace, or empty for no prefix")
        }
        _ => None,
    }
}

fn valid_prefix(value: &str) -> bool {
    let prefix = value.strip_suffix('/').unwrap_or(value);
    value.is_empty()
        || (!prefix.starts_with(['-', '@'])
            && !prefix.contains("..")
            && !prefix.contains("@{")
            && !prefix
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c))
            && prefix.split('/').all(|part| {
                !part.is_empty()
                    && !part.starts_with('.')
                    && !part.ends_with('.')
                    && !part.ends_with(".lock")
            }))
}

pub(super) fn limit(change: &SettingChange) -> Option<(LimitExceeded, &'static str)> {
    let (name, max, actual, what) = match change {
        SettingChange::WorktreesInactiveDays(Some(days))
        | SettingChange::WorktreesSettledDays(Some(days)) => {
            ("worktree_retention_days", 3650, u64::from(*days), "days")
        }
        SettingChange::WorktreesBranchInstructions(value) => (
            "worktree_branch_instruction_chars",
            8000,
            value.chars().count() as u64,
            "characters",
        ),
        _ => return None,
    };
    (actual > max).then_some((
        LimitExceeded {
            name,
            limit: max,
            actual,
        },
        what,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_settings_reject_unsafe_names_unknown_modes_and_invalid_ages() {
        for prefix in ["../x", "feat//x", "a.lock", "a b", "-x", "@x", "x\\y", "/"] {
            assert!(
                invalid(&SettingChange::WorktreesBranchPrefix(prefix.into())).is_some(),
                "{prefix}"
            );
        }
        for prefix in ["", "mc", "team/mc/", "feature.names"] {
            assert!(
                invalid(&SettingChange::WorktreesBranchPrefix(prefix.into())).is_none(),
                "{prefix}"
            );
        }
        assert!(
            invalid(&SettingChange::WorktreesBranchNamingMode(
                BranchNamingMode::Unknown
            ))
            .is_some()
        );
        assert!(
            invalid(&SettingChange::WorktreesKeepLocalChanges(
                WorktreeKeepWhen::Unknown
            ))
            .is_some()
        );
        assert!(invalid(&SettingChange::WorktreesInactiveDays(Some(0))).is_some());
        assert!(invalid(&SettingChange::WorktreesSettledDays(Some(0))).is_none());
        assert_eq!(
            limit(&SettingChange::WorktreesInactiveDays(Some(3651)))
                .unwrap()
                .0
                .actual,
            3651
        );
        assert!(limit(&SettingChange::WorktreesSettledDays(Some(3650))).is_none());
        assert!(
            limit(&SettingChange::WorktreesBranchInstructions(
                "é".repeat(8000)
            ))
            .is_none()
        );
        assert_eq!(
            limit(&SettingChange::WorktreesBranchInstructions(
                "é".repeat(8001)
            ))
            .unwrap()
            .0
            .actual,
            8001
        );
    }
}
