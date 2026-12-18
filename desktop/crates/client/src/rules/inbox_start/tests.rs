use minicode_protocol::ForgeId;

use super::*;

fn item(provider: &str, kind: InboxKind, url: &str) -> InboxItem {
    InboxItem {
        provider: ForgeId::new(provider),
        kind,
        number: 42,
        title: " Sidebar polish ".into(),
        url: url.into(),
        state: "open".into(),
        updated_at: "2026-11-05T00:00:00Z".into(),
        labels: vec![
            InboxLabel {
                name: "ui".into(),
                color: "0e8a16".into(),
            },
            InboxLabel {
                name: "a11y".into(),
                color: String::new(),
            },
            InboxLabel {
                name: "later".into(),
                color: String::new(),
            },
        ],
        assignees: Vec::new(),
        draft: false,
        repo: "minicode/minicode".into(),
        project_path: "/repo".into(),
        state_reason: None,
        created_at: None,
        attention_reason: None,
        unread: None,
        notification_id: None,
        author: None,
        author_bot: None,
    }
}

#[test]
fn the_start_prompt_names_the_provider_kind_number_and_link() {
    let pr = item(
        "github",
        InboxKind::Pr,
        "https://github.com/minicode/minicode/pull/42",
    );
    assert_eq!(
        start_draft(&pr),
        "Work on this GitHub pull request:\n\n#42 Sidebar polish\nhttps://github.com/minicode/minicode/pull/42\n"
    );
    let mut mr = item("gitlab", InboxKind::Pr, "");
    mr.title = "  ".into();
    assert_eq!(
        start_draft(&mr),
        "Work on this GitLab merge request:\n\n#42 GitLab merge request #42\n"
    );
    let card = composer_card(&pr);
    assert_eq!(card.labels.len(), 2);
    assert_eq!(card.title, "Sidebar polish");
    assert_eq!(card.open_label(), "Open Pull request #42 in GitHub");
    assert_eq!(
        compose_message(Some(&card), "  also fix focus "),
        format!("{}\n\nalso fix focus", card.prompt)
    );
    assert_eq!(compose_message(Some(&card), " "), card.prompt);
    assert_eq!(compose_message(None, " hi "), "hi");
}

#[test]
fn only_well_formed_github_items_link_to_a_session() {
    let pr = item("github", InboxKind::Pr, "");
    assert_eq!(
        linked_work_item(&pr),
        Some(LinkedWorkItem {
            kind: WorkItemKind::Pr,
            repo: "minicode/minicode".into(),
            number: 42,
            url: "https://github.com/minicode/minicode/pull/42".into(),
        })
    );
    assert_eq!(linked_work_item(&item("gitlab", InboxKind::Pr, "")), None);
    let mut bad = item("github", InboxKind::Issue, "");
    bad.repo = "no slash".into();
    assert_eq!(linked_work_item(&bad), None);
    let linked = linked_work_item(&pr).expect("linked");
    let mut other = pr.clone();
    other.repo = "MiniCode/MiniCode".into();
    assert!(matches_linked(&other, &linked));
    other.kind = InboxKind::Issue;
    assert!(!matches_linked(&other, &linked));
}

#[test]
fn a_linked_item_keys_like_the_inbox_row_it_matches() {
    let pr = item("github", InboxKind::Pr, "");
    let mut linked = linked_work_item(&pr).expect("linked");
    linked.repo = " MiniCode/MiniCode ".into();
    assert_eq!(linked_item_key(&linked), crate::rules::inbox::item_key(&pr));
}

#[test]
fn ask_keys_follow_the_link_and_fall_back_to_the_identity() {
    let pr = item(
        "github",
        InboxKind::Pr,
        "https://GitHub.com/Minicode/Minicode/pull/42/",
    );
    assert_eq!(ask_key(&pr), "github:github.com:/minicode/minicode/pull/42");
    let bare = item("gitlab", InboxKind::Issue, "not a url");
    assert_eq!(ask_key(&bare), "gitlab:minicode/minicode:issue:42");
}
