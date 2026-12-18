const TEMPORARY_PREFIX: &str = "mc/";
const TOKEN_LENGTH: usize = 8;
const RADIX: u32 = 36;

fn base36(mut value: u64) -> String {
    let mut digits = Vec::new();
    loop {
        let digit = u32::try_from(value % u64::from(RADIX)).unwrap_or_default();
        digits.push(char::from_digit(digit, RADIX).unwrap_or('0'));
        value /= u64::from(RADIX);
        if value == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

pub fn temporary_worktree_branch_name(id: &str, now_ms: u64) -> String {
    let token: String = id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(TOKEN_LENGTH)
        .collect::<String>()
        .to_lowercase();
    if token.is_empty() {
        format!("{TEMPORARY_PREFIX}{}", base36(now_ms))
    } else {
        format!("{TEMPORARY_PREFIX}{token}")
    }
}

pub const INACTIVE_DAYS_DEFAULT: u32 = 30;
pub const SETTLED_DAYS_DEFAULT: u32 = 7;
const MOST_DAYS: u32 = 3650;

pub fn worktree_days(text: &str, settled: bool) -> Result<u32, String> {
    let fewest = u32::from(!settled);
    match text.trim().parse::<u32>() {
        Ok(days) if (fewest..=MOST_DAYS).contains(&days) => Ok(days),
        _ => Err(format!(
            "Enter {fewest}–{MOST_DAYS} whole days; asked for {}.",
            text.trim()
        )),
    }
}

pub fn cleanup_name<'a>(path: &'a str, branch: Option<&'a str>) -> &'a str {
    branch
        .filter(|branch| !branch.is_empty())
        .unwrap_or_else(|| {
            path.trim_end_matches(['/', '\\'])
                .rsplit(['/', '\\'])
                .next()
                .filter(|name| !name.is_empty())
                .unwrap_or(path)
        })
}

pub fn cleanup_outcome(outcome: &str) -> &str {
    match outcome {
        "removed" => "Removed",
        "kept" => "Kept",
        "wouldRemove" => "Would remove",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cleanup_entry_is_named_by_its_branch_or_its_folder() {
        let path = "/Users/synthetic/.minicode/worktrees/-Users-synthetic-minicode/fix-accounts";
        assert_eq!(
            cleanup_name(path, Some("mc/fix-accounts")),
            "mc/fix-accounts"
        );
        assert_eq!(cleanup_name(path, None), "fix-accounts");
        assert_eq!(cleanup_name(&format!("{path}/"), Some("")), "fix-accounts");
        assert_eq!(cleanup_name("/", None), "/");
    }

    #[test]
    fn cleanup_outcomes_read_as_words_and_unknown_ones_pass_through() {
        assert_eq!(cleanup_outcome("wouldRemove"), "Would remove");
        assert_eq!(cleanup_outcome("removed"), "Removed");
        assert_eq!(cleanup_outcome("quarantined"), "quarantined");
    }

    #[test]
    fn days_take_whole_numbers_and_only_settled_takes_zero() {
        assert_eq!(worktree_days(" 14 ", false), Ok(14));
        assert_eq!(worktree_days("0", true), Ok(0));
        assert_eq!(
            worktree_days("0", false),
            Err("Enter 1–3650 whole days; asked for 0.".into())
        );
        assert!(worktree_days("3651", true).is_err());
        assert!(worktree_days("two", true).is_err());
        assert!(worktree_days("", false).is_err());
    }
}
