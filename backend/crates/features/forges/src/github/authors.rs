use std::collections::HashSet;

use serde_json::Value;

use super::Github;
use super::parse::avatar_url;
use crate::forge::{CommitAuthor, ForgeResult};

const PAGE_SIZE: usize = 100;
const PAGES: usize = 2;

impl Github {
    pub(crate) async fn commit_authors(&self, repo: &str) -> ForgeResult<Vec<CommitAuthor>> {
        let mut seen = HashSet::new();
        let mut authors = Vec::new();
        for page in 1..=PAGES {
            let path = format!("repos/{repo}/commits?per_page={PAGE_SIZE}&page={page}");
            let listed = self.api("", &path).await?;
            let commits = listed.as_array().map_or(&[][..], Vec::as_slice);
            for author in commits.iter().filter_map(commit_author) {
                if seen.insert(author.email.clone()) {
                    authors.push(author);
                }
            }
            if commits.len() < PAGE_SIZE {
                break;
            }
        }
        Ok(authors)
    }
}

fn commit_author(commit: &Value) -> Option<CommitAuthor> {
    let email = commit["commit"]["author"]["email"].as_str()?.trim();
    let login = commit["author"]["login"].as_str()?.trim();
    if email.is_empty() || login.is_empty() {
        return None;
    }
    Some(CommitAuthor {
        email: email.to_lowercase(),
        login: Some(login.to_owned()),
        avatar_url: avatar_url(login),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn an_author_without_a_github_account_is_skipped_and_every_avatar_asks_for_64_pixels() {
        let commits = json!([
            {"commit": {"author": {"email": "Maya@Example.com"}}, "author": {"login": "maya", "avatar_url": "https://avatars.githubusercontent.com/u/1?v=4"}},
            {"commit": {"author": {"email": "ghost@example.com"}}, "author": null},
            {"commit": {"author": {"email": "empty@example.com"}}, "author": {}},
            {"commit": {"author": {"email": "nologin@example.com"}}, "author": {"avatar_url": "https://x"}},
            {"commit": {"author": {}}, "author": {"login": "noemail"}},
            {"commit": {"author": {"email": "jonas@example.com"}}, "author": {"login": "jonas"}}
        ]);
        let authors: Vec<CommitAuthor> = commits
            .as_array()
            .unwrap()
            .iter()
            .filter_map(commit_author)
            .collect();
        assert_eq!(
            authors,
            [
                CommitAuthor {
                    email: "maya@example.com".into(),
                    login: Some("maya".into()),
                    avatar_url: "https://avatars.githubusercontent.com/maya?s=64".into(),
                },
                CommitAuthor {
                    email: "jonas@example.com".into(),
                    login: Some("jonas".into()),
                    avatar_url: "https://avatars.githubusercontent.com/jonas?s=64".into(),
                },
            ]
        );
    }
}
