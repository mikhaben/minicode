use std::collections::HashMap;

use gpui::{Context, Task};
use minicode_connection::minicode_protocol::git::{
    GitCommit, GitCommitAuthor, GitCommitAuthorsMethod, GitCommitAuthorsParams,
};

use super::HistoryGraph;

const EMAILS_PER_ASK: usize = 500;

#[derive(Default)]
pub(super) struct Authors {
    asked: Vec<String>,
    resolved: HashMap<String, GitCommitAuthor>,
    _asking: Option<Task<()>>,
}

pub(super) fn author_emails<'a>(commits: impl Iterator<Item = &'a GitCommit>) -> Vec<String> {
    let mut emails: Vec<String> = Vec::new();
    for email in commits.map(|commit| commit.author_email.as_str()) {
        if !email.is_empty() && !emails.iter().any(|known| known == email) {
            emails.push(email.to_owned());
        }
    }
    emails
}

impl HistoryGraph {
    pub(super) fn ask_authors(&mut self, again: bool, cx: &mut Context<Self>) {
        let emails = author_emails(self.rows.iter().map(|row| &row.commit));
        if !again && emails == self.authors.asked {
            return;
        }
        self.authors.asked = emails.clone();
        if emails.is_empty() {
            self.authors._asking = None;
            return;
        }
        let asks: Vec<_> = emails
            .chunks(EMAILS_PER_ASK)
            .map(|emails| {
                self.machine.request::<GitCommitAuthorsMethod>(
                    GitCommitAuthorsParams {
                        cwd: self.cwd.clone(),
                        emails: emails.to_vec(),
                    },
                    cx,
                )
            })
            .collect();
        self.authors._asking = Some(cx.spawn(async move |graph, cx| {
            let mut resolved = Vec::new();
            for asked in asks {
                if let Ok(answer) = asked.await {
                    resolved.extend(answer.authors);
                }
            }
            let _ = graph.update(cx, |graph, cx| {
                graph.authors.resolved = resolved
                    .into_iter()
                    .map(|author| (author.email.clone(), author))
                    .collect();
                cx.notify();
            });
        }));
    }

    pub(super) fn known_author(&self, commit: &GitCommit) -> Option<&GitCommitAuthor> {
        self.authors
            .resolved
            .get(&commit.author_email.trim().to_lowercase())
    }

    pub(super) fn author_avatar(&self, commit: &GitCommit) -> &str {
        self.known_author(commit)
            .map_or("", |author| author.avatar_url.as_str())
    }
}
