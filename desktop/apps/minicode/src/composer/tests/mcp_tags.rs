use super::*;
use minicode_app_client::rules::mcp::McpTag;
use minicode_connection::minicode_protocol::context::McpConnection;

fn github() -> McpTag {
    McpTag {
        server: serde_json::from_value(serde_json::json!({
            "provider": "claude", "name": "github", "scope": "user",
            "configPath": "/synthetic/.mcp.json", "transport": "stdio", "enabled": true
        }))
        .expect("a synthetic server"),
        token: "@github".into(),
    }
}

fn kept() -> Draft {
    Draft {
        text: "Ask @github about it".into(),
        selection: Selection::caret(0),
        files: Vec::new(),
        mcp_tags: vec![github()],
        automations: Vec::new(),
        editing: false,
        folder_placed: false,
        workspace_preparation: Default::default(),
    }
}

fn tags(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<McpConnection> {
    composer(host, cx).read_with(cx, |composer, cx| {
        composer
            .menus
            .read(cx)
            .mcp_tags()
            .iter()
            .map(|tag| tag.server.clone())
            .collect()
    })
}

#[gpui::test]
fn deleting_an_mcp_token_forgets_its_server_so_retyping_it_binds_nothing(cx: &mut TestAppContext) {
    let (host, cx) = open(Some(kept()), cx);
    let composer = composer(&host, cx);
    composer.update(cx, |composer, cx| composer.set_text("Ask about it", cx));
    cx.run_until_parked();
    assert!(
        tags(&host, cx).is_empty(),
        "the deleted token's server is gone"
    );
    composer.update(cx, |composer, cx| {
        composer.set_text("Ask @github about it", cx)
    });
    cx.run_until_parked();
    assert!(
        tags(&host, cx).is_empty(),
        "typing the token again is plain text"
    );
    assert!(composer.read_with(cx, |composer, cx| {
        composer
            .mcp_highlights("Ask @github about it", cx)
            .is_empty()
    }));
}

#[gpui::test]
fn an_mcp_token_still_in_the_text_keeps_its_server(cx: &mut TestAppContext) {
    let (host, cx) = open(Some(kept()), cx);
    composer(&host, cx).update(cx, |composer, cx| {
        composer.set_text("Ask @github about it now", cx)
    });
    cx.run_until_parked();
    assert_eq!(tags(&host, cx), [github().server]);
}
