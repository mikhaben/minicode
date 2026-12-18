use super::*;
use minicode_connection::minicode_protocol::inbox::{
    InboxAssignee, InboxComment, InboxCommit, InboxLabel, InboxThread, ItemDetails,
};

pub(crate) const PROJECTS: [&str; 3] = [
    "/synthetic/working",
    "/synthetic/mobile",
    "/synthetic/backend",
];

const LABELS: [(&str, &str); 5] = [
    ("bug", "d73a4a"),
    ("enhancement", "a2eeef"),
    ("needs review", "fbca04"),
    ("performance", "0e8a16"),
    ("desktop", "5319e7"),
];

fn at(minutes_ago: usize) -> String {
    let at = jiff::Timestamp::now() - jiff::SignedDuration::from_mins(minutes_ago as i64);
    at.to_string()
}

pub(crate) fn item(index: usize) -> InboxItem {
    let pr = index % 3 != 2;
    let provider = if index % 5 == 4 { "gitlab" } else { "github" };
    let project = PROJECTS[index % PROJECTS.len()];
    InboxItem {
        provider: ForgeId::new(provider),
        kind: if pr { InboxKind::Pr } else { InboxKind::Issue },
        number: 1000 + index as u64,
        title: format!(
            "Synthetic {} {index}: keep the inbox list responsive while a long title wraps past one line",
            if pr { "change" } else { "report" }
        ),
        url: format!("https://example.invalid/{provider}/{index}"),
        state: match index % 7 {
            5 => "merged".into(),
            6 => "closed".into(),
            _ => "open".into(),
        },
        updated_at: at(index * 13),
        labels: (0..1 + index % 3)
            .map(|offset| {
                let (name, color) = LABELS[(index + offset) % LABELS.len()];
                InboxLabel {
                    name: name.into(),
                    color: color.into(),
                }
            })
            .collect(),
        assignees: (0..index % 3)
            .map(|offset| InboxAssignee {
                login: format!("person{}", (index + offset) % 11),
                avatar_url: String::new(),
            })
            .collect(),
        draft: pr && index.is_multiple_of(11),
        repo: format!("synthetic/{}", project_name(project)),
        project_path: project.into(),
        state_reason: None,
        created_at: Some(at(index * 13 + 600)),
        attention_reason: (provider == "gitlab").then(|| "review_requested".into()),
        unread: Some(index.is_multiple_of(4)),
        notification_id: index.is_multiple_of(4).then(|| format!("n{index}")),
        author: Some(format!("author{}", index % 9)),
        author_bot: Some(false),
    }
}

pub(crate) fn items(count: usize) -> Vec<InboxItem> {
    (0..count).map(item).collect()
}

const COMMITS: usize = 24;
const FENCE: &str = "```rust\nfn render_row(index: usize, rows: &[Row]) -> AnyElement {\n    let row = &rows[index];\n    div().child(row.title.clone()).into_any_element()\n}\n```";
const TABLE: &str = "| Case | Before | After |\n|---|---|---|\n| Swipe | 14.2 ms | 3.1 ms |\n| Open | 40.8 ms | 9.7 ms |\n| Update | 12.0 ms | 2.2 ms |";

pub(crate) fn description(sections: usize) -> String {
    let mut body = String::from(
        "## Summary\n\nThis synthetic pull request description is long, like a real one that walks through a change in several sections with code, tables, lists and screenshots.\n\n",
    );
    for section in 0..sections {
        body.push_str(&format!(
            "### Part {section}\n\nA paragraph of wrapped prose with `inline code`, a [link](https://example.invalid/{section}) and **emphasis**, long enough to take several lines at the detail's width and keep text shaping honest.\n\n- First point of part {section}\n- Second point, which is a little longer than the first\n- Third point\n\n"
        ));
        match section % 4 {
            0 => body.push_str(FENCE),
            1 => body.push_str(TABLE),
            2 => body.push_str(&format!(
                "![screenshot {section}](https://example.invalid/media/{section}.png)"
            )),
            _ => body.push_str("> A quoted note that explains why this part matters."),
        }
        body.push_str("\n\n");
    }
    body
}

fn comment(id: String, minutes_ago: usize, body: String) -> InboxComment {
    InboxComment {
        id: id.clone(),
        kind: "comment".into(),
        author: format!("reviewer{}", minutes_ago % 7),
        author_avatar_url: String::new(),
        body,
        created_at: at(minutes_ago),
        url: format!("https://example.invalid/comment/{id}"),
        state: String::new(),
        path: String::new(),
        line: None,
        resolved: false,
        thread_id: format!("thread-{id}"),
        replies: Vec::new(),
    }
}

pub(crate) fn thread(comments: usize) -> InboxThread {
    let comments = (0..comments)
        .map(|index| {
            let minutes = (comments - index) * 30;
            let body = if index % 5 == 0 {
                format!(
                    "Long review note {index}.\n\n{}\n\n{FENCE}\n\nAnd a closing paragraph that asks for one more change before this lands.",
                    "A paragraph that explains the concern in detail, wrapping across several lines of the comment card. ".repeat(4)
                )
            } else {
                format!(
                    "Comment {index}: a short reply that takes one or two lines, with `code` in it."
                )
            };
            let mut comment = comment(format!("c{index}"), minutes, body);
            if index % 4 == 0 {
                comment.kind = "review".into();
                comment.state = "COMMENTED".into();
                comment.path = format!("src/area_{index}.rs");
                comment.line = Some(index as i64 + 10);
                comment.replies = (0..3)
                    .map(|reply| {
                        comment_reply(format!("c{index}-r{reply}"), minutes - reply - 1, reply)
                    })
                    .collect();
            }
            comment
        })
        .collect();
    let commits = (0..COMMITS)
        .map(|index| InboxCommit {
            oid: format!("{index:07x}abcdef"),
            message_headline: format!("Synthetic commit {index} that tightens one more thing"),
            author: format!("author{}", index % 2),
            committed_date: at(index * 45 + 15),
            url: String::new(),
        })
        .collect();
    InboxThread {
        comments,
        truncated: false,
        review_decision: "REVIEW_REQUIRED".into(),
        base_ref_name: "main".into(),
        head_ref_name: "synthetic/inbox".into(),
        commits,
    }
}

fn comment_reply(id: String, minutes_ago: usize, index: usize) -> InboxComment {
    comment(
        id,
        minutes_ago,
        format!("Reply {index}: agreed, with one small follow-up about naming."),
    )
}

pub(crate) fn details(sections: usize) -> ItemDetails {
    ItemDetails {
        body: description(sections),
        author: "author0".into(),
        author_avatar_url: String::new(),
        base_ref_name: "main".into(),
        head_ref_name: "synthetic/inbox".into(),
        review_decision: "REVIEW_REQUIRED".into(),
    }
}

impl Inbox {
    pub(crate) fn seed(&mut self, items: Vec<InboxItem>, cx: &mut Context<Self>) {
        self.connections = SourceConnections {
            github: Some(true),
            gitlab: Some(true),
        };
        self.source = InboxSource::Github;
        let key = self.list_key();
        let list = InboxList {
            items: items.clone(),
            ..InboxList::default()
        };
        self.state
            .update(cx, |state, _| state.remember(key.clone(), list));
        self.items = items;
        self.loading = false;
        self.revalidating = false;
        self.shown_key = Some(key);
        cx.notify();
    }

    pub(crate) fn seed_reads(
        &mut self,
        item: &InboxItem,
        details: ItemDetails,
        thread: InboxThread,
        cx: &mut Context<Self>,
    ) {
        let key = {
            let machine = self.state.read(cx).machine().id.0.clone();
            read_cache::key(&machine, item, cx)
        };
        self.state.update(cx, |state, _| {
            state.details.remember(key.clone(), details);
            state.threads.remember(key, thread);
        });
    }

    pub(crate) fn add_item(&mut self, item: InboxItem, cx: &mut Context<Self>) {
        self.items.insert(0, item);
        cx.notify();
    }

    pub(crate) fn list_state(&self) -> &gpui::ListState {
        self.list.state()
    }
}

impl detail::InboxDetail {
    pub(crate) fn summary_state(&self) -> &gpui::ListState {
        self.summary.state()
    }
}
