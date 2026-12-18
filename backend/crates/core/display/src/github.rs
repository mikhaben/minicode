use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};

pub const MAX_NUMBER: u64 = (1 << 53) - 1;

pub fn parse_github_work_item_url(message: &str) -> Option<LinkedWorkItem> {
    let bytes = message.as_bytes();
    (0..bytes.len())
        .find_map(|start| match_at(&bytes[start..]))
        .flatten()
}

fn match_at(text: &[u8]) -> Option<Option<LinkedWorkItem>> {
    let rest = strip_ignoring_case(text, b"http")?;
    let rest = strip_ignoring_case(rest, b"s").unwrap_or(rest);
    let rest = strip_ignoring_case(rest, b"://github.com/")?;
    let (owner, rest) = segment(rest)?;
    let rest = rest.strip_prefix(b"/")?;
    let (name, rest) = segment(rest)?;
    let rest = rest.strip_prefix(b"/")?;
    let (kind, rest) = match strip_ignoring_case(rest, b"pull/") {
        Some(rest) => (WorkItemKind::Pr, rest),
        None => (WorkItemKind::Issue, strip_ignoring_case(rest, b"issues/")?),
    };
    let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
    let after = rest.get(digits);
    if digits == 0 || after.is_some_and(|byte| byte.is_ascii_alphanumeric() || *byte == b'_') {
        return None;
    }
    let number = std::str::from_utf8(&rest[..digits])
        .ok()
        .and_then(|digits| digits.parse::<u64>().ok())
        .filter(|number| (1..=MAX_NUMBER).contains(number));
    Some(number.map(|number| {
        let repo = format!(
            "{}/{}",
            String::from_utf8_lossy(owner),
            String::from_utf8_lossy(name)
        );
        let path = match kind {
            WorkItemKind::Pr => "pull",
            _ => "issues",
        };
        LinkedWorkItem {
            url: format!("https://github.com/{repo}/{path}/{number}"),
            kind,
            repo,
            number,
        }
    }))
}

fn strip_ignoring_case<'a>(text: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn segment(text: &[u8]) -> Option<(&[u8], &[u8])> {
    let length = text
        .iter()
        .take_while(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
        .count();
    (length > 0).then(|| text.split_at(length))
}

pub fn valid_number(number: u64) -> bool {
    number > 0 && number <= MAX_NUMBER
}

pub fn valid_repo(repo: &str) -> bool {
    let allowed = |part: &str| {
        !part.is_empty()
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    };
    matches!(repo.split_once('/'), Some((owner, name)) if allowed(owner) && allowed(name))
}

pub fn github_url(repo: &str, kind: WorkItemKind, number: u64) -> String {
    let path = match kind {
        WorkItemKind::Pr => "pull",
        _ => "issues",
    };
    format!("https://github.com/{repo}/{path}/{number}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(kind: WorkItemKind, repo: &str, number: u64) -> LinkedWorkItem {
        LinkedWorkItem {
            kind,
            repo: repo.to_owned(),
            number,
            url: format!(
                "https://github.com/{repo}/{}/{number}",
                if kind == WorkItemKind::Pr {
                    "pull"
                } else {
                    "issues"
                }
            ),
        }
    }

    #[test]
    fn finds_the_first_github_issue_or_pull_request() {
        let pr = item(WorkItemKind::Pr, "acme/app", 7);
        assert_eq!(
            parse_github_work_item_url("Review https://github.com/acme/app/pull/7 please"),
            Some(pr.clone())
        );
        assert_eq!(
            parse_github_work_item_url("HTTP://GitHub.COM/acme/app/PULL/7/files"),
            Some(pr)
        );
        assert_eq!(
            parse_github_work_item_url("see https://github.com/a.b/c_d-e/issues/0042#top"),
            Some(item(WorkItemKind::Issue, "a.b/c_d-e", 42))
        );
        assert_eq!(
            parse_github_work_item_url(
                "https://github.com/a/b/pull/7x then https://github.com/c/d/issues/3"
            ),
            Some(item(WorkItemKind::Issue, "c/d", 3))
        );
        assert_eq!(
            parse_github_work_item_url("ünïcode https://github.com/o/r/issues/1"),
            Some(item(WorkItemKind::Issue, "o/r", 1))
        );
        for none in [
            "fix issue #123 please",
            "https://github.com/acme/app/pull/",
            "https://github.com/acme/pull/7",
            "https://gitlab.com/acme/app/pull/7",
            "https://github.com/acme/app/commits/7",
            "https://github.com/acme/app/tree/7",
            "github.com/acme/app/pull/7",
            "https://github.com/acme/app/pull/0 https://github.com/acme/app/pull/8",
            "https://github.com/acme/app/pull/9007199254740992",
            "https://github.com/acme/app/pull/99999999999999999999999",
        ] {
            assert_eq!(parse_github_work_item_url(none), None, "{none}");
        }
        assert_eq!(
            parse_github_work_item_url("https://github.com/acme/app/pull/9007199254740991")
                .map(|item| item.number),
            Some(MAX_NUMBER)
        );
    }
}
