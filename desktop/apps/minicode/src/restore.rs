use serde_json::Value;

pub const WORKSPACE_DOCUMENT_KEY: &str = "workspace.snapshot.v1";

fn text<'a>(value: &'a Value, field: &str) -> Option<&'a str> {
    value.get(field).and_then(Value::as_str)
}

pub fn restored_session(document: &Value) -> Option<String> {
    let tabs = document.get("tabs")?.as_array()?;
    let active = text(document, "activeTabId")?;
    let tab = tabs.iter().find(|tab| text(tab, "id") == Some(active))?;
    let focused = text(tab, "focusedId")?;
    let stub = document
        .get("sessions")?
        .as_array()?
        .iter()
        .find(|stub| text(stub, "id") == Some(focused))?;
    let backend = stub.pointer("/backend/sessionId").and_then(Value::as_str);
    Some(backend.unwrap_or(focused).to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn deck(focused: &str, stubs: Value) -> Value {
        json!({
            "tabs": [
                { "kind": "session", "id": "deck-other", "layout": { "type": "leaf", "id": "session-2" }, "focusedId": "session-2", "editorPanes": [] },
                { "kind": "session", "id": "deck-session", "layout": { "type": "leaf", "id": focused }, "focusedId": focused, "editorPanes": [] }
            ],
            "activeTabId": "deck-session",
            "projectCwd": "/tmp/minicode",
            "projectTerminals": [],
            "sessions": stubs
        })
    }

    #[test]
    fn the_active_tabs_focused_session_opens_through_its_backend_binding() {
        let document = deck(
            "tab-session",
            json!([{ "id": "tab-session", "title": "Polish", "backend": { "sessionId": "session-rich", "projectId": "project-1" } }]),
        );
        assert_eq!(restored_session(&document), Some("session-rich".into()));
    }

    #[test]
    fn a_stub_without_a_backend_binding_opens_by_its_own_id() {
        let document = deck(
            "session-rich",
            json!([{ "id": "session-rich", "title": "Polish" }]),
        );
        assert_eq!(restored_session(&document), Some("session-rich".into()));
    }

    #[test]
    fn a_focused_editor_pane_or_an_unknown_tab_opens_nothing() {
        let editor = deck("editor-main", json!([{ "id": "session-rich" }]));
        assert_eq!(restored_session(&editor), None);
        let mut unknown = deck("session-rich", json!([{ "id": "session-rich" }]));
        unknown["activeTabId"] = json!("deck-gone");
        assert_eq!(restored_session(&unknown), None);
    }

    #[test]
    fn a_document_the_desktop_would_not_parse_opens_nothing() {
        assert_eq!(restored_session(&Value::Null), None);
        assert_eq!(
            restored_session(&json!({ "tabs": [], "activeTabId": 3 })),
            None
        );
        assert_eq!(
            restored_session(&json!({ "tabs": {}, "activeTabId": "deck" })),
            None
        );
    }
}
