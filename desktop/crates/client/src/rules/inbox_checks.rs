use minicode_protocol::inbox::{CheckState, GithubCheck};

use super::inbox::parse_time_ms;

pub const ORDER: [CheckState; 6] = [
    CheckState::Fail,
    CheckState::Pending,
    CheckState::Cancel,
    CheckState::Unknown,
    CheckState::Pass,
    CheckState::Skipping,
];

fn rank(state: CheckState) -> usize {
    ORDER
        .iter()
        .position(|known| *known == state)
        .unwrap_or(ORDER.len())
}

fn word(state: CheckState) -> &'static str {
    match state {
        CheckState::Pass => "passed",
        CheckState::Fail => "failed",
        CheckState::Pending => "in progress",
        CheckState::Cancel => "cancelled",
        CheckState::Skipping => "skipped",
        CheckState::Unknown => "unknown",
    }
}

pub fn state_label(state: CheckState) -> String {
    let word = word(state);
    let mut chars = word.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

pub fn sort_checks(checks: &[GithubCheck]) -> Vec<GithubCheck> {
    let mut sorted = checks.to_vec();
    sorted.sort_by_key(|check| rank(check.state));
    sorted
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub pass: usize,
    pub fail: usize,
    pub pending: usize,
    pub skipping: usize,
    pub cancel: usize,
    pub unknown: usize,
}

impl Counts {
    pub fn of(states: impl IntoIterator<Item = CheckState>) -> Counts {
        let mut counts = Counts::default();
        for state in states {
            *counts.slot(state) += 1;
        }
        counts
    }

    fn slot(&mut self, state: CheckState) -> &mut usize {
        match state {
            CheckState::Pass => &mut self.pass,
            CheckState::Fail => &mut self.fail,
            CheckState::Pending => &mut self.pending,
            CheckState::Skipping => &mut self.skipping,
            CheckState::Cancel => &mut self.cancel,
            CheckState::Unknown => &mut self.unknown,
        }
    }

    pub fn get(&self, state: CheckState) -> usize {
        let mut copy = *self;
        *copy.slot(state)
    }

    pub fn attention(&self) -> usize {
        self.fail + self.pending + self.cancel + self.unknown
    }
}

pub fn describe_counts(counts: Counts) -> Option<String> {
    let parts = ORDER
        .iter()
        .filter(|state| counts.get(**state) > 0)
        .map(|state| format!("{} {}", counts.get(*state), word(*state)))
        .collect::<Vec<_>>();
    (!parts.is_empty()).then(|| parts.join(", "))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Overall {
    Loading,
    Error,
    Fail(usize),
    Pending,
    Neutral,
    Pass,
}

pub fn summarize(
    loading: bool,
    error: Option<&str>,
    checks: Option<&[GithubCheck]>,
) -> (Overall, String) {
    if loading {
        return (Overall::Loading, "Loading checks".to_owned());
    }
    let counts = Counts::of(checks.unwrap_or_default().iter().map(|check| check.state));
    if error.is_some() {
        let saved = checks.and_then(|_| describe_counts(counts));
        return (
            Overall::Error,
            saved.map_or_else(
                || "Checks failed to load".to_owned(),
                |saved| {
                    format!(
                        "Checks failed to load, showing saved results that may be out of date: {saved}"
                    )
                },
            ),
        );
    }
    let description = describe_counts(counts).unwrap_or_else(|| "No checks reported".to_owned());
    let overall = if counts.fail > 0 {
        Overall::Fail(counts.fail)
    } else if counts.pending > 0 {
        Overall::Pending
    } else if counts.cancel > 0 || counts.unknown > 0 || counts.pass == 0 {
        Overall::Neutral
    } else {
        Overall::Pass
    };
    (overall, description)
}

pub fn headline(counts: Counts) -> String {
    let attention = counts.attention();
    let plural = |count: usize, one: &str, many: &str| {
        format!("{count} {}", if count == 1 { one } else { many })
    };
    if counts.fail > 0 {
        format!(
            "{} a fix",
            plural(counts.fail, "check needs", "checks need")
        )
    } else if counts.pending > 0 {
        format!(
            "{} running",
            plural(counts.pending, "check is", "checks are")
        )
    } else if attention > 0 {
        format!(
            "{} attention",
            plural(attention, "check needs", "checks need")
        )
    } else if counts.pass > 0 {
        "Checks passed".to_owned()
    } else {
        "No checks ran".to_owned()
    }
}

pub fn duration(started_at: Option<&str>, completed_at: Option<&str>) -> Option<String> {
    let start = parse_time_ms(started_at?)?;
    let end = parse_time_ms(completed_at?)?;
    if end < start {
        return None;
    }
    let total = ((end - start) as f64 / 1000.).round() as i64;
    if total < 60 {
        return Some(format!("{total}s"));
    }
    let minutes = total / 60;
    if minutes < 60 {
        return Some(format!("{minutes}m {:02}s", total % 60));
    }
    Some(format!("{}h {:02}m", minutes / 60, minutes % 60))
}

pub fn is_http_url(url: Option<&str>) -> bool {
    url.and_then(|url| url::Url::parse(url).ok())
        .is_some_and(|url| matches!(url.scheme(), "http" | "https"))
}

pub fn actions_job_id(url: Option<&str>, repo: &str) -> Option<String> {
    let url = url::Url::parse(url?).ok()?;
    if url.origin().ascii_serialization() != "https://github.com" {
        return None;
    }
    let path = url.path();
    let prefix = format!("/{}/", repo.to_lowercase());
    if !path.to_lowercase().starts_with(&prefix) {
        return None;
    }
    let tail = &path[prefix.len()..];
    let tail = tail.strip_suffix('/').unwrap_or(tail);
    let parts = tail.split('/').collect::<Vec<_>>();
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    let job = match parts.as_slice() {
        ["actions", "runs", run, "job", job] | ["runs", run, "jobs", job] if digits(run) => *job,
        _ => return None,
    };
    (digits(job) && !job.starts_with('0')).then(|| job.to_owned())
}

pub fn evidence_path(path: &str) -> Option<String> {
    let relative = path.strip_prefix("./").unwrap_or(path);
    let valid = !relative.is_empty()
        && !relative
            .chars()
            .any(|char| char == '\\' || char == ':' || (char as u32) < 0x20)
        && relative
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..");
    valid.then(|| relative.to_owned())
}

pub fn is_commit(oid: &str) -> bool {
    matches!(oid.len(), 40 | 64) && oid.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    [owner, name].iter().all(|part| {
        !part.is_empty()
            && *part != "."
            && *part != ".."
            && part
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
    })
}

fn encode_segment(segment: &str) -> String {
    segment
        .bytes()
        .map(|byte| match byte {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => (byte as char).to_string(),
            _ => format!("%{byte:02X}"),
        })
        .collect()
}

pub fn evidence_url(repo: &str, path: &str, head: &str, line: i64) -> Option<String> {
    let relative = evidence_path(path)?;
    if !valid_repo(repo) || !is_commit(head) {
        return None;
    }
    let encoded = relative
        .split('/')
        .map(encode_segment)
        .collect::<Vec<_>>()
        .join("/");
    let anchor = if line > 0 {
        format!("#L{line}")
    } else {
        String::new()
    };
    Some(format!(
        "https://github.com/{repo}/blob/{head}/{encoded}{anchor}"
    ))
}

pub fn excerpt(text: &str, line: i64) -> (usize, Vec<String>) {
    let lines = text
        .split('\n')
        .map(|line| line.trim_end_matches('\r'))
        .collect::<Vec<_>>();
    let Ok(line) = usize::try_from(line) else {
        return (1, Vec::new());
    };
    let first = line.saturating_sub(1).max(1);
    if line == 0 || line > lines.len() {
        return (first, Vec::new());
    }
    let end = (line + 1).min(lines.len());
    (
        first,
        lines[first - 1..end]
            .iter()
            .map(|line| (*line).to_owned())
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(state: CheckState) -> GithubCheck {
        GithubCheck {
            name: "build".into(),
            workflow: "ci".into(),
            state,
            url: None,
            started_at: None,
            completed_at: None,
        }
    }

    #[test]
    fn checks_sort_failures_first_and_summaries_read_as_react_words_them() {
        let checks = [
            CheckState::Pass,
            CheckState::Fail,
            CheckState::Skipping,
            CheckState::Pending,
        ]
        .map(check);
        let sorted = sort_checks(&checks);
        assert_eq!(
            sorted.iter().map(|check| check.state).collect::<Vec<_>>(),
            [
                CheckState::Fail,
                CheckState::Pending,
                CheckState::Pass,
                CheckState::Skipping
            ]
        );
        assert_eq!(
            summarize(false, None, Some(&checks)),
            (
                Overall::Fail(1),
                "1 failed, 1 in progress, 1 passed, 1 skipped".to_owned()
            )
        );
        assert_eq!(summarize(true, None, None).0, Overall::Loading);
        assert_eq!(
            summarize(false, Some("boom"), Some(&checks[..1])).1,
            "Checks failed to load, showing saved results that may be out of date: 1 passed"
        );
        assert_eq!(
            summarize(false, Some("boom"), None).1,
            "Checks failed to load"
        );
        assert_eq!(
            summarize(false, None, Some(&[])),
            (Overall::Neutral, "No checks reported".to_owned())
        );
        assert_eq!(summarize(false, None, Some(&checks[..1])).0, Overall::Pass);
        let counts = Counts::of(checks.iter().map(|check| check.state));
        assert_eq!(headline(counts), "1 check needs a fix");
        assert_eq!(
            headline(Counts {
                pending: 2,
                ..Counts::default()
            }),
            "2 checks are running"
        );
        assert_eq!(
            headline(Counts {
                cancel: 1,
                ..Counts::default()
            }),
            "1 check needs attention"
        );
        assert_eq!(headline(Counts::default()), "No checks ran");
        assert_eq!(state_label(CheckState::Pending), "In progress");
    }

    #[test]
    fn durations_and_job_links_follow_githubs_shapes() {
        let at = |time: &str| Some(time.to_owned());
        assert_eq!(
            duration(
                at("2026-01-01T00:00:00Z").as_deref(),
                at("2026-01-01T00:00:42Z").as_deref()
            )
            .as_deref(),
            Some("42s")
        );
        assert_eq!(
            duration(Some("2026-01-01T00:00:00Z"), Some("2026-01-01T00:03:05Z")).as_deref(),
            Some("3m 05s")
        );
        assert_eq!(
            duration(Some("2026-01-01T00:00:00Z"), Some("2026-01-01T02:07:00Z")).as_deref(),
            Some("2h 07m")
        );
        assert_eq!(
            duration(Some("2026-01-01T00:01:00Z"), Some("2026-01-01T00:00:00Z")),
            None
        );
        assert_eq!(duration(None, Some("2026-01-01T00:00:00Z")), None);
        assert_eq!(
            actions_job_id(
                Some("https://github.com/Acme/Web/actions/runs/12/job/345"),
                "acme/web"
            )
            .as_deref(),
            Some("345")
        );
        assert_eq!(
            actions_job_id(
                Some("https://github.com/acme/web/runs/12/jobs/9/"),
                "acme/web"
            )
            .as_deref(),
            Some("9")
        );
        assert_eq!(
            actions_job_id(
                Some("https://github.com/acme/web/actions/runs/12/job/0"),
                "acme/web"
            ),
            None
        );
        assert_eq!(
            actions_job_id(
                Some("https://github.com/other/web/actions/runs/12/job/3"),
                "acme/web"
            ),
            None
        );
        assert_eq!(
            actions_job_id(
                Some("https://example.com/acme/web/runs/1/jobs/2"),
                "acme/web"
            ),
            None
        );
        assert!(is_http_url(Some("https://x.y/z")));
        assert!(!is_http_url(Some("ftp://x")));
        assert!(!is_http_url(None));
    }

    #[test]
    fn evidence_reads_only_safe_paths_at_a_full_commit_and_shows_the_line_with_its_neighbours() {
        let head = "a".repeat(40);
        assert_eq!(
            evidence_path("./src/main.rs").as_deref(),
            Some("src/main.rs")
        );
        assert_eq!(evidence_path("src/../etc"), None);
        assert_eq!(evidence_path("C:\\x"), None);
        assert!(is_commit(&head));
        assert!(!is_commit("abc123"));
        assert_eq!(
            evidence_url("acme/web", "src/a b.rs", &head, 7).as_deref(),
            Some(format!("https://github.com/acme/web/blob/{head}/src/a%20b.rs#L7").as_str())
        );
        assert_eq!(evidence_url("acme/../web", "src/a.rs", &head, 7), None);
        assert_eq!(
            excerpt("one\r\ntwo\nthree\nfour", 3),
            (
                2,
                vec!["two".to_owned(), "three".to_owned(), "four".to_owned()]
            )
        );
        assert_eq!(
            excerpt("one\ntwo", 1),
            (1, vec!["one".to_owned(), "two".to_owned()])
        );
        assert_eq!(excerpt("one", 5).1, Vec::<String>::new());
    }
}
