use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;

use minicode_app_client::rules::shell_history::ShellHistory;
use minicode_app_client::rules::turn_items::block_text;
use minicode_protocol::HarnessId;
use minicode_protocol::sessions::{Block, HostSession};
use serde_json::{Value, json};

fn session(blocks: Value) -> HostSession {
    serde_json::from_value(json!({
        "projectId": "project", "app": "minicode", "revision": 1,
        "status": "idle", "createdAt": 0, "updatedAt": 0,
        "session": {
            "id": "session", "harness": "claude", "providerSessionId": "provider",
            "model": "", "modelSettings": {}, "runtimeMode": "supervised",
            "title": "History", "cwd": "/work/project", "blocks": blocks
        }
    }))
    .expect("a historical Claude session")
}

fn shell(id: &str, call_id: &str) -> Value {
    json!({
        "role": "tool", "id": id, "callId": call_id, "kind": "execute", "title": "Shell",
        "status": "completed", "detail": "tests passed"
    })
}

fn commands(id: &str, command: &str) -> BTreeMap<String, String> {
    [(id.to_owned(), command.to_owned())].into()
}

#[test]
fn shell_history_only_reads_bound_idle_claude_sessions() {
    let host = session(json!([shell("shell", "call")]));
    let mut history = ShellHistory::default();
    for harness in ["pi", "codex", "opencode"] {
        let mut other = host.clone();
        other.session.harness = HarnessId::new(harness);
        assert!(history.request("atlas", &other).is_none());
    }
    for provider in [None, Some(String::new())] {
        let mut other = host.clone();
        other.session.provider_session_id = provider;
        assert!(history.request("atlas", &other).is_none());
    }
    let mut unbound = host.clone();
    unbound.session.id.clear();
    assert!(history.request("atlas", &unbound).is_none());
    let mut busy = host.clone();
    busy.session.busy = true;
    assert!(history.request("atlas", &busy).is_none());
    let request = history.request("atlas", &host).expect("idle history read");
    assert_eq!(request.params.provider_session_id, "provider");
    assert_eq!(request.params.tool_ids, ["call"]);
}

#[test]
fn shell_history_deduplicates_pending_ids_and_caches_even_missing_commands() {
    let host = session(json!([
        shell("first", "call"), shell("duplicate", "call"), shell("missing", "missing"),
        { "role": "tool", "id": "read", "kind": "read", "callId": "read", "title": "Shell" },
        { "role": "tool", "id": "named", "kind": "execute", "callId": "named", "title": "git diff" },
        { "role": "tool", "id": "no-call", "kind": "execute", "title": "Shell" },
        { "role": "tool", "id": "empty-call", "kind": "execute", "callId": "", "title": "Shell" },
        { "role": "assistant", "id": "prose", "text": "Shell" }
    ]));
    let mut history = ShellHistory::default();
    let request = history.request("atlas", &host).expect("history read");
    assert_eq!(request.params.tool_ids, ["call", "missing"]);
    assert!(history.request("atlas", &host).is_none());
    assert!(history.finish(&request, Ok(commands("call", "pnpm check"))));
    let enriched = history.apply("atlas", &host);
    assert_eq!(block_text(&enriched.session.blocks[0]), "pnpm check");
    assert_eq!(block_text(&enriched.session.blocks[1]), "pnpm check");
    assert_eq!(block_text(&enriched.session.blocks[2]), "Shell");
    for index in 2..host.session.blocks.len() {
        assert!(Arc::ptr_eq(
            &enriched.session.blocks[index],
            &host.session.blocks[index]
        ));
    }
    assert!(history.request("atlas", &host).is_none());
}

#[test]
fn shell_history_failure_releases_only_its_ids_for_the_next_publish() {
    let mut host = session(json!([shell("first", "first")]));
    let mut history = ShellHistory::default();
    let failed = history.request("atlas", &host).expect("first read");
    host.session.blocks.push(Arc::new(
        serde_json::from_value(shell("second", "second")).expect("second tool"),
    ));
    let pending = history.request("atlas", &host).expect("second read");
    assert_eq!(pending.params.tool_ids, ["second"]);
    assert!(!history.finish(&failed, Err(())));
    let retry = history.request("atlas", &host).expect("retry failed read");
    assert_eq!(retry.params.tool_ids, ["first"]);
    assert!(history.finish(&retry, Ok(commands("first", "git status"))));
    assert!(history.finish(&pending, Ok(commands("second", "pnpm check"))));
    assert!(history.request("atlas", &host).is_none());
    let enriched = history.apply("atlas", &host);
    assert_eq!(block_text(&enriched.session.blocks[0]), "git status");
    assert_eq!(block_text(&enriched.session.blocks[1]), "pnpm check");
}

#[test]
fn shell_history_keeps_repaired_identity_across_paints_and_applies_cached_titles_while_busy() {
    let mut host = session(json!([
        shell("shell", "call"), { "role": "assistant", "id": "text", "text": "Done" }
    ]));
    let mut history = ShellHistory::default();
    assert!(matches!(history.apply("atlas", &host), Cow::Borrowed(_)));
    let request = history.request("atlas", &host).expect("history read");
    assert!(history.finish(&request, Ok(commands("call", "git status"))));
    let enriched = history.apply("atlas", &host).into_owned();
    assert_eq!(block_text(&enriched.session.blocks[0]), "git status");
    assert_eq!(block_text(&host.session.blocks[0]), "Shell");
    let Block::Tool(tool) = enriched.session.blocks[0].as_ref() else {
        panic!("tool row")
    };
    assert_eq!(tool.id, "shell");
    assert_eq!(tool.detail.as_deref(), Some("tests passed"));
    assert_eq!(tool.status.as_deref(), Some("completed"));
    assert!(Arc::ptr_eq(
        &enriched.session.blocks[1],
        &host.session.blocks[1]
    ));
    host.revision += 1;
    host.session.title = "Renamed".into();
    host.session.busy = true;
    let repainted = history.apply("atlas", &host);
    assert_eq!(repainted.session.title, "Renamed");
    assert!(Arc::ptr_eq(
        &enriched.session.blocks[0],
        &repainted.session.blocks[0]
    ));
    assert!(history.request("atlas", &host).is_none());
    assert!(matches!(
        history.apply("atlas", &enriched),
        Cow::Borrowed(_)
    ));
}

#[test]
fn shell_history_rebuilds_a_changed_tool_without_restoring_stale_output() {
    let mut host = session(json!([shell("shell", "call")]));
    let mut history = ShellHistory::default();
    let request = history.request("atlas", &host).expect("history read");
    assert!(history.finish(&request, Ok(commands("call", "git status"))));
    let previous = history.apply("atlas", &host).into_owned();
    let Block::Tool(tool) = Arc::make_mut(&mut host.session.blocks[0]) else {
        panic!("tool row")
    };
    tool.detail = Some("new output".into());
    let enriched = history.apply("atlas", &host);
    assert!(!Arc::ptr_eq(
        &previous.session.blocks[0],
        &enriched.session.blocks[0]
    ));
    let Block::Tool(tool) = enriched.session.blocks[0].as_ref() else {
        panic!("tool row")
    };
    assert_eq!(tool.title, "git status");
    assert_eq!(tool.detail.as_deref(), Some("new output"));
}

#[test]
fn shell_history_drops_late_responses_after_machine_session_or_provider_switch_including_aba() {
    for switch in ["machine", "session", "provider", "harness"] {
        let host = session(json!([shell("shell", "call")]));
        let mut next = host.clone();
        let machine = match switch {
            "machine" => "boreal",
            "session" => {
                next.session.id = "other".into();
                "atlas"
            }
            "provider" => {
                next.session.provider_session_id = Some("other".into());
                "atlas"
            }
            "harness" => {
                next.session.harness = HarnessId::new("pi");
                "atlas"
            }
            _ => unreachable!(),
        };
        let mut history = ShellHistory::default();
        let stale = history.request("atlas", &host).expect("old read");
        assert!(!stale.matches(machine, &next));
        let _ = history.apply(machine, &next);
        let current = history
            .request("atlas", &host)
            .expect("fresh read after switching back");
        assert!(!history.finish(&stale, Ok(commands("call", "stale command"))));
        assert!(!history.finish(&stale, Err(())));
        assert!(history.request("atlas", &host).is_none());
        assert_eq!(
            block_text(&history.apply("atlas", &host).session.blocks[0]),
            "Shell"
        );
        assert!(history.finish(&current, Ok(commands("call", "git status"))));
        assert_eq!(
            block_text(&history.apply("atlas", &host).session.blocks[0]),
            "git status"
        );
    }
}

#[test]
fn shell_history_does_not_publish_an_old_snapshot_but_retains_its_commands_for_later_paints() {
    let mut host = session(json!([shell("shell", "call")]));
    let mut history = ShellHistory::default();
    let request = history.request("atlas", &host).expect("history read");
    assert!(request.matches("atlas", &host));
    host.revision += 1;
    host.session.title = "Newer".into();
    assert!(!request.matches("atlas", &host));
    assert!(history.finish(&request, Ok(commands("call", "git status"))));
    let enriched = history.apply("atlas", &host);
    assert_eq!(enriched.session.title, "Newer");
    assert_eq!(block_text(&enriched.session.blocks[0]), "git status");
}

#[test]
fn shell_history_uses_reacts_readable_titles_without_truncating_commands_or_replacing_named_rows() {
    for (command, expected) in [
        (" cat src/app.ts ", "Read src/app.ts"),
        ("rg -n needle src", "Find needle"),
        ("cat 'file:///work/my%20file.ts'", "Read /work/my file.ts"),
        ("cat 'file:///work/bad%zz.ts'", "Read /work/bad%zz.ts"),
        ("git status\ngit diff", "git status"),
    ] {
        let host = session(json!([shell("shell", "call")]));
        let mut history = ShellHistory::default();
        let request = history.request("atlas", &host).expect("history read");
        assert!(history.finish(&request, Ok(commands("call", command))));
        assert_eq!(
            block_text(&history.apply("atlas", &host).session.blocks[0]),
            expected,
            "{command}"
        );
    }
    for command in [
        "".to_owned(),
        " \u{feff} ".to_owned(),
        format!("npm run check:web {}", "--filter tests ".repeat(20))
            .trim()
            .to_owned(),
    ] {
        let host = session(json!([shell("shell", "call")]));
        let mut history = ShellHistory::default();
        let request = history.request("atlas", &host).expect("history read");
        assert!(history.finish(&request, Ok(commands("call", &command))));
        let enriched = history.apply("atlas", &host);
        assert_eq!(
            block_text(&enriched.session.blocks[0]),
            if command.trim_matches([' ', '\u{feff}']).is_empty() {
                "Shell"
            } else {
                &command
            }
        );
    }
}
