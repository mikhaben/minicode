use std::collections::HashMap;

use gpui::{App, IntoElement, ParentElement, Styled, WeakEntity, div, prelude::*, px, relative};
use minicode_app_client::rules::agent_tree::AgentTreeRow;
use minicode_app_client::rules::labels::session_display_title;
use minicode_connection::minicode_protocol::sessions::{HostSession, SessionStatus};
use minicode_ui::glass_pill::{glass_pill, glass_pill_button};

use crate::scope::Scope;
use crate::session_view::{LiveFacts, SessionEvent, SessionView};
use crate::transcript::AgentSender;

const TOP: f32 = 8.;
const LEFT: f32 = 12.;
const MAX_WIDTH: f32 = 280.;
const MAX_SHARE: f32 = 0.4;
const UNKNOWN_PARENT: &str = "another session";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParentPill {
    pub title: String,
    pub running: bool,
    pub opens: Option<String>,
}

pub struct ParentSources<'a> {
    pub value: Option<&'a HostSession>,
    pub row: Option<&'a AgentTreeRow>,
    pub live: Option<&'a LiveFacts>,
    pub senders: &'a HashMap<String, AgentSender>,
    pub row_id: &'a str,
}

pub fn parent_of(sources: ParentSources) -> Option<ParentPill> {
    let ParentSources {
        value,
        row,
        live,
        senders,
        row_id,
    } = sources;
    let parent = value?.session.parent_session_id.clone()?;
    let sender = senders.get(&parent);
    let harness = row
        .and_then(|row| row.harness)
        .or_else(|| sender.map(|sender| sender.harness));
    let title = live
        .map(|live| live.title.clone())
        .or_else(|| row.map(|row| row.title.clone()))
        .or_else(|| sender.map(|sender| sender.title.clone()))
        .map(|title| match &harness {
            Some(harness) => session_display_title(&title, harness).to_owned(),
            None => title,
        })
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| UNKNOWN_PARENT.to_owned());
    let running = match (live, row) {
        (Some(live), _) => live.busy,
        (None, Some(row)) => row.fields.status == Some(SessionStatus::Running),
        (None, None) => sender.is_some_and(|sender| sender.running),
    };
    let opens = match row {
        Some(row) => Some(Scope::of(row_id).id(&row.id)),
        None => sender.map(|sender| sender.row_id.clone()),
    };
    Some(ParentPill {
        title,
        running,
        opens,
    })
}

pub fn parent_pill(
    sources: ParentSources,
    view: WeakEntity<SessionView>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let parent = parent_of(sources)?;
    let running = parent.running;
    let button = glass_pill_button("parent-pill", parent.opens.is_some(), cx)
        .debug_selector(|| "parent-pill".to_owned())
        .max_w(px(MAX_WIDTH))
        .px(px(8.))
        .child(div().min_w_0().truncate().child(parent.title))
        .when_some(parent.opens, |button, row_id| {
            button.on_click(move |_, _, cx| {
                let row_id = row_id.clone();
                let _gone = view.update(cx, |_, cx| cx.emit(SessionEvent::OpenSession(row_id)));
            })
        });
    Some(
        div()
            .absolute()
            .top(px(TOP))
            .left(px(LEFT))
            .max_w(relative(MAX_SHARE))
            .child(minicode_ui::orb::occluding(glass_pill(
                "parent-pill-frame",
                running,
                button,
                cx,
            ))),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn child(parent: Option<&str>) -> HostSession {
        serde_json::from_value(serde_json::json!({
            "projectId": "p1", "app": "minicode", "revision": 1, "status": "idle", "createdAt": 1, "updatedAt": 1,
            "session": {
                "id": "child-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Check", "cwd": "/p", "blocks": [],
                "parentSessionId": parent,
            },
        }))
        .expect("a child session")
    }

    fn senders() -> HashMap<String, AgentSender> {
        HashMap::from([(
            "parent-1".to_owned(),
            AgentSender {
                title: "claude \u{b7} Release prep".to_owned(),
                harness: "claude".parse().expect("a harness"),
                row_id: "atlas:parent-1".to_owned(),
                running: true,
            },
        )])
    }

    fn sources<'a>(
        value: &'a HostSession,
        row: Option<&'a AgentTreeRow>,
        live: Option<&'a LiveFacts>,
        senders: &'a HashMap<String, AgentSender>,
    ) -> ParentSources<'a> {
        ParentSources {
            value: Some(value),
            row,
            live,
            senders,
            row_id: "child-1",
        }
    }

    fn lineage_row(status: &str) -> AgentTreeRow {
        let summary = serde_json::from_value(serde_json::json!({
            "id": "parent-1", "projectId": "p2", "app": "minicode", "harness": "claude", "title": "Listed parent",
            "cwd": "/other", "status": status, "createdAt": 1, "updatedAt": 1, "revision": 1,
            "model": "claude:opus", "runtimeMode": "supervised",
        }))
        .expect("a parent summary");
        AgentTreeRow::of_summary("parent-1".to_owned(), &summary)
    }

    #[test]
    fn a_child_names_its_parent_and_a_top_level_session_has_no_pill() {
        let senders = senders();
        let child_session = child(Some("parent-1"));
        let pill = parent_of(sources(&child_session, None, None, &senders)).expect("a pill");
        assert_eq!(pill.title, "Release prep");
        assert_eq!(
            pill.opens.as_deref(),
            Some("atlas:parent-1"),
            "the pill opens the parent's own row"
        );
        let top = child(None);
        assert_eq!(parent_of(sources(&top, None, None, &senders)), None);
        let gone = child(Some("gone"));
        let unknown = parent_of(sources(&gone, None, None, &senders)).expect("a pill");
        assert_eq!(
            (unknown.title.as_str(), unknown.opens),
            ("another session", None),
            "an unlisted parent still shows the pill, disabled, as React's does"
        );
    }

    #[test]
    fn a_parent_in_another_folder_shows_its_live_title_and_busy_state() {
        let senders = HashMap::new();
        let child_session = child(Some("parent-1"));
        let row = lineage_row("idle");
        let listed =
            parent_of(sources(&child_session, Some(&row), None, &senders)).expect("a pill");
        assert_eq!(
            (
                listed.title.as_str(),
                listed.running,
                listed.opens.as_deref()
            ),
            ("Listed parent", false, Some("parent-1")),
            "the lineage row names and opens a parent no sender lists"
        );
        let running = lineage_row("running");
        assert!(
            parent_of(sources(&child_session, Some(&running), None, &senders))
                .expect("a pill")
                .running,
            "without a live follow the row's running status sets the pill busy"
        );
        let live = LiveFacts {
            title: "Renamed live".to_owned(),
            busy: true,
        };
        let followed =
            parent_of(sources(&child_session, Some(&row), Some(&live), &senders)).expect("a pill");
        assert_eq!(
            (followed.title.as_str(), followed.running),
            ("Renamed live", true),
            "the live session's title and busy state win over the listed row"
        );
    }
}
