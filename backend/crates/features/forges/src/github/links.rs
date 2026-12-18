use std::path::Path;

use tokio_util::sync::CancellationToken;

use super::GithubForge;
use crate::CodeHost;
use minicode_display::github::{github_url, parse_github_work_item_url, valid_number, valid_repo};
use minicode_protocol::sessions::{LinkedWorkItem, WorkItemKind};
use minicode_transcript::session_title::{WorkItemHint, WorkItemHintKind};

pub(crate) trait WorkItemLookups {
    async fn repo(&self, cwd: &Path) -> Option<String>;
    async fn current_pr(&self, cwd: &Path) -> Option<(u64, String)>;
}

impl WorkItemLookups for GithubForge {
    async fn repo(&self, cwd: &Path) -> Option<String> {
        CodeHost::repo(self, cwd).await.ok()
    }

    async fn current_pr(&self, cwd: &Path) -> Option<(u64, String)> {
        let pr = CodeHost::current_pr(self, cwd, &CancellationToken::new())
            .await
            .ok()
            .flatten()?;
        Some((pr.number, pr.url))
    }
}

pub(crate) async fn resolve_with(
    message: &str,
    cwd: &Path,
    hint: Option<WorkItemHint>,
    lookups: &impl WorkItemLookups,
) -> Option<LinkedWorkItem> {
    if let Some(item) = parse_github_work_item_url(message) {
        return Some(item);
    }
    if let Some(hint) = explicit_hint(message)
        .or(hint)
        .filter(|hint| valid_number(hint.number))
    {
        let repo = lookups.repo(cwd).await.filter(|repo| valid_repo(repo))?;
        let kind = match hint.kind {
            WorkItemHintKind::Issue => WorkItemKind::Issue,
            WorkItemHintKind::Pr => WorkItemKind::Pr,
        };
        return Some(LinkedWorkItem {
            url: github_url(&repo, kind, hint.number),
            kind,
            repo,
            number: hint.number,
        });
    }
    if !references_current_pr(message) {
        return None;
    }
    let (number, url) = lookups.current_pr(cwd).await?;
    if !valid_number(number) {
        return None;
    }
    let repo = match parse_github_work_item_url(&url) {
        Some(item) => item.repo,
        None => lookups.repo(cwd).await?,
    };
    if !valid_repo(&repo) {
        return None;
    }
    Some(LinkedWorkItem {
        url: if url.is_empty() {
            github_url(&repo, WorkItemKind::Pr, number)
        } else {
            url
        },
        kind: WorkItemKind::Pr,
        repo,
        number,
    })
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn after_keyword<'a>(text: &'a str, at: usize, keyword: &[&str]) -> Option<&'a str> {
    if text[..at].chars().next_back().is_some_and(is_word) {
        return None;
    }
    let mut rest = &text[at..];
    for (index, word) in keyword.iter().enumerate() {
        if index > 0 {
            let trimmed = rest.trim_start();
            if trimmed.len() == rest.len() {
                return None;
            }
            rest = trimmed;
        }
        let head = rest.get(..word.len())?;
        if !head.eq_ignore_ascii_case(word) {
            return None;
        }
        rest = &rest[word.len()..];
    }
    Some(rest)
}

fn number_after(rest: &str) -> Option<&str> {
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('#').unwrap_or(rest).trim_start();
    let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    if digits == 0 || rest[digits..].chars().next().is_some_and(is_word) {
        return None;
    }
    Some(&rest[..digits])
}

fn leftmost(message: &str, keywords: &[&[&str]]) -> Option<u64> {
    for (at, _) in message.char_indices() {
        for keyword in keywords {
            if let Some(rest) = after_keyword(message, at, keyword)
                && let Some(digits) = number_after(rest)
            {
                return Some(digits.parse().unwrap_or(0));
            }
        }
    }
    None
}

fn explicit_hint(message: &str) -> Option<WorkItemHint> {
    let patterns: [(WorkItemHintKind, &[&[&str]]); 2] = [
        (
            WorkItemHintKind::Pr,
            &[&["pr"][..], &["pull", "request"][..]],
        ),
        (WorkItemHintKind::Issue, &[&["issue"][..]]),
    ];
    patterns.into_iter().find_map(|(kind, keywords)| {
        leftmost(message, keywords)
            .filter(|number| valid_number(*number))
            .map(|number| WorkItemHint { kind, number })
    })
}

fn references_current_pr(message: &str) -> bool {
    message.char_indices().any(|(at, _)| {
        ["this", "the", "current"].iter().any(|lead| {
            [&["pr"][..], &["pull", "request"][..]].iter().any(|item| {
                let mut words = vec![*lead];
                words.extend_from_slice(item);
                after_keyword(message, at, &words)
                    .is_some_and(|rest| !rest.chars().next().is_some_and(is_word))
            })
        })
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    struct Lookups {
        repo: Option<String>,
        pr: Option<(u64, String)>,
        asked: RefCell<Vec<&'static str>>,
    }

    impl Lookups {
        fn new(repo: Option<&str>, pr: Option<(u64, &str)>) -> Self {
            Self {
                repo: repo.map(str::to_owned),
                pr: pr.map(|(number, url)| (number, url.to_owned())),
                asked: RefCell::new(Vec::new()),
            }
        }
    }

    impl WorkItemLookups for Lookups {
        async fn repo(&self, _cwd: &Path) -> Option<String> {
            self.asked.borrow_mut().push("repo");
            self.repo.clone()
        }

        async fn current_pr(&self, _cwd: &Path) -> Option<(u64, String)> {
            self.asked.borrow_mut().push("pr");
            self.pr.clone()
        }
    }

    fn resolve(
        message: &str,
        hint: Option<WorkItemHint>,
        lookups: &Lookups,
    ) -> Option<LinkedWorkItem> {
        futures::executor::block_on(resolve_with(message, Path::new("/repo"), hint, lookups))
    }

    #[test]
    fn a_url_wins_then_a_mention_then_the_hint() {
        let lookups = Lookups::new(Some("acme/app"), None);
        let issue = Some(WorkItemHint {
            kind: WorkItemHintKind::Issue,
            number: 3,
        });
        let url = resolve("Fix https://github.com/o/r/pull/9 now", issue, &lookups).unwrap();
        assert_eq!((url.repo.as_str(), url.number), ("o/r", 9));
        assert!(lookups.asked.borrow().is_empty(), "a URL needs no lookup");

        let mention = resolve("Review PR #12 please", issue, &lookups).unwrap();
        assert_eq!(
            (mention.kind, mention.number, mention.url.as_str()),
            (WorkItemKind::Pr, 12, "https://github.com/acme/app/pull/12")
        );
        let hinted = resolve("Fix the login bug", issue, &lookups).unwrap();
        assert_eq!(
            (hinted.kind, hinted.url.as_str()),
            (WorkItemKind::Issue, "https://github.com/acme/app/issues/3")
        );
        assert_eq!(
            resolve("pull   request 7", None, &lookups).map(|item| item.number),
            Some(7)
        );
        assert_eq!(
            resolve("see issue 5", None, &lookups).map(|item| item.kind),
            Some(WorkItemKind::Issue)
        );
    }

    #[test]
    fn this_pr_means_the_branchs_pull_request_and_failures_link_nothing() {
        let lookups = Lookups::new(None, Some((41, "https://github.com/acme/app/pull/41")));
        let item = resolve("Address the review on this PR", None, &lookups).unwrap();
        assert_eq!(
            (item.kind, item.repo.as_str(), item.number),
            (WorkItemKind::Pr, "acme/app", 41)
        );
        let nothing = Lookups::new(None, None);
        assert_eq!(resolve("Address this PR", None, &nothing), None);
        assert_eq!(resolve("Fix issue 4", None, &nothing), None);
        assert_eq!(resolve("Fix the bug", None, &nothing), None);
        let bad_repo = Lookups::new(Some("not a repo"), None);
        assert_eq!(resolve("Fix issue 4", None, &bad_repo), None);
    }

    #[test]
    fn mentions_need_whole_words_and_valid_numbers() {
        assert_eq!(explicit_hint("print 5"), None);
        assert_eq!(explicit_hint("sprint 5"), None);
        assert_eq!(explicit_hint("issues 5"), None);
        assert_eq!(explicit_hint("PR 12a"), None);
        assert_eq!(
            explicit_hint("pr12, then issue 3"),
            Some(WorkItemHint {
                kind: WorkItemHintKind::Pr,
                number: 12
            })
        );
        assert_eq!(
            explicit_hint("PR 0 but issue 3"),
            Some(WorkItemHint {
                kind: WorkItemHintKind::Issue,
                number: 3
            })
        );
        assert!(references_current_pr("look at the current pull request"));
        assert!(!references_current_pr("the press release"));
        assert!(!references_current_pr("this prompt"));
    }
}
