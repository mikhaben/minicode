use super::*;
use serde_json::json;

fn search_row(user: serde_json::Value) -> InboxItem {
    let answer = json!({ "total_count": 1, "items": [{
        "number": 1, "title": "T", "html_url": "https://github.com/o/r/pull/1", "state": "open",
        "repository_url": "https://api.github.com/repos/o/r", "user": user,
    }]});
    parse_search(answer).unwrap().0.remove(0)
}

fn query_of(search: &RepoSearch, query: &InboxQuery) -> String {
    let args = search_args(search, &["o/r".to_owned()], query, 1);
    args.iter()
        .find_map(|arg| arg.strip_prefix("q="))
        .unwrap()
        .to_owned()
}

#[test]
fn a_review_search_is_one_open_pull_request_search_naming_the_account() {
    let query = InboxQuery {
        assigned_to_me: false,
        state: StateFilter::Open,
        search: String::new(),
        review_requested: true,
    };
    let searches = repo_searches(&query);
    assert_eq!(searches.len(), 1);
    assert_eq!(
        query_of(&searches[0], &query),
        "is:pr is:open user-review-requested:@me repo:o/r"
    );
}

#[test]
fn an_assigned_search_lists_open_pull_requests_and_issues() {
    let query = InboxQuery {
        assigned_to_me: true,
        state: StateFilter::Open,
        search: String::new(),
        review_requested: false,
    };
    let terms: Vec<String> = repo_searches(&query)
        .iter()
        .map(|search| query_of(search, &query))
        .collect();
    assert_eq!(
        terms,
        [
            "is:pr is:open assignee:@me repo:o/r",
            "is:issue is:open assignee:@me repo:o/r"
        ]
    );
}

#[test]
fn a_search_row_says_its_author_and_whether_a_bot_wrote_it() {
    let person = search_row(json!({ "login": "Alice", "type": "User" }));
    assert_eq!(person.author.as_deref(), Some("Alice"));
    assert_eq!(person.author_bot, Some(false));
    let bot = search_row(json!({ "login": "dependabot[bot]", "type": "Bot" }));
    assert_eq!(bot.author.as_deref(), Some("dependabot[bot]"));
    assert_eq!(bot.author_bot, Some(true));
    let unknown = search_row(serde_json::Value::Null);
    assert_eq!(unknown.author, None);
    assert_eq!(unknown.author_bot, None);
}

#[test]
fn a_gh_list_row_has_no_author() {
    let rows = json!([{
        "number": 1, "title": "T", "url": "https://github.com/o/r/issues/1", "state": "OPEN",
    }]);
    let item = parse_work_items(rows, WorkItemKind::Issue, "o/r").unwrap()[0].to_item("");
    assert_eq!(item.author, None);
    assert_eq!(item.author_bot, None);
}

#[test]
fn nested_review_comments_report_provider_truncation() {
    for total in [8, 9] {
        for minimized in [false, true] {
            let comments: Vec<_> = (0..8)
                .map(|id| {
                    json!({
                        "id": format!("c{id}"), "body": "reply", "createdAt": "2026-10-31",
                        "isMinimized": minimized
                    })
                })
                .collect();
            let response = json!({"data":{"repository":{"pullRequest":{
                "reviewThreads":{"totalCount":1,"nodes":[{
                    "id":"thread", "comments":{"totalCount":total,"nodes":comments}
                }]}
            }}}});
            let thread = parse_thread(&response, WorkItemKind::Pr).unwrap();
            assert_eq!(
                thread.truncated,
                total == 9,
                "total={total}, minimized={minimized}"
            );
        }
    }
}
