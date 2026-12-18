use super::*;

#[test]
pub(super) fn a_command_starts_and_completes_with_its_output() {
    let started = first(
        "item/started",
        json!({"item": {"id": "cmd_1", "type": "commandExecution", "command": "ls -la", "status": "inProgress"}}),
    );
    assert!(
        matches!(&started, HarnessEvent::ToolStarted { call_id, title, kind, .. }
                if call_id == "cmd_1" && title == "ls -la" && kind.as_deref() == Some("execute")),
        "{started:?}"
    );
    let completed = first(
        "item/completed",
        json!({"item": {"id": "cmd_1", "type": "commandExecution", "command": "ls -la",
                "status": "completed", "aggregatedOutput": "ok"}}),
    );
    assert!(
        matches!(&completed, HarnessEvent::ToolUpdated { call_id, status, detail, .. }
                if call_id == "cmd_1" && status.as_deref() == Some("completed") && detail.as_deref() == Some("ok")),
        "{completed:?}"
    );
}

pub(super) fn started_title_and_preview(item: Value) -> (String, ToolPreview) {
    match first("item/started", json!({"item": item})) {
        HarnessEvent::ToolStarted {
            title,
            preview: Some(preview),
            ..
        } => (title, preview),
        other => panic!("{other:?}"),
    }
}

#[test]
pub(super) fn a_launchers_argv_shows_its_script() {
    let (title, preview) = started_title_and_preview(json!({"id": "cmd_arr",
            "type": "commandExecution", "command": ["/usr/bin/zsh", "-lc", "rg --files -g AGENTS.md"],
            "status": "inProgress"}));
    assert_ne!(title, "Shell");
    assert_eq!(preview.title.as_deref(), Some("rg --files -g AGENTS.md"));
    let (_, preview) = started_title_and_preview(json!({"id": "cmd_pwsh",
            "type": "commandExecution",
            "command": ["pwsh.exe", "-NoProfile", "-Command", "Get-Content package.json"],
            "status": "inProgress"}));
    assert_eq!(preview.title.as_deref(), Some("Get-Content package.json"));
}

#[test]
pub(super) fn the_command_text_comes_from_the_launcher_flags_or_the_parsed_actions() {
    let command = |value: Value| command_text(&json!({"command": value}));
    assert_eq!(
        command(json!([
            "pwsh.exe",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            "Get-Content package.json"
        ]))
        .as_deref(),
        Some("Get-Content package.json")
    );
    assert_eq!(
        command(json!([
            "pwsh.exe",
            "-File",
            "build.ps1",
            "-Command",
            "ignored"
        ]))
        .as_deref(),
        Some("pwsh.exe -File build.ps1 -Command ignored")
    );
    assert_eq!(
        command(json!(["git", "-c", "core.editor=vim", "status"])).as_deref(),
        Some("git -c core.editor=vim status")
    );
    assert_eq!(
        command(json!(["cmd.exe", "/c", "dir /b"])).as_deref(),
        Some("dir /b")
    );
    assert_eq!(
        command(json!(["bash", "-aEc", "echo x"])).as_deref(),
        Some("echo x")
    );
    assert_eq!(
        command(json!(["bash", "--command", "echo x"])).as_deref(),
        Some("echo x")
    );
    assert_eq!(
        command(json!(["bash", "-C", "script.sh"])).as_deref(),
        Some("bash -C script.sh")
    );
    assert_eq!(
        command(json!([
            "\"C:\\Program Files\\PowerShell\\7\\pwsh.exe\"",
            "-Command",
            "Get-Date"
        ]))
        .as_deref(),
        Some("Get-Date")
    );
    let (title, _) = started_title_and_preview(json!({"id": "cmd_actions",
            "type": "commandExecution", "status": "inProgress",
            "commandActions": [{"type": "unknown", "command": "gh auth status"}]}));
    assert_eq!(title, "gh auth status");
    assert_eq!(
        command_text(&json!({"parsed_cmd": [{"type": "unknown", "cmd": "gh auth status"}]}))
            .as_deref(),
        Some("gh auth status")
    );
}

#[test]
pub(super) fn a_pathless_listing_keeps_a_readable_row() {
    let (title, _) = started_title_and_preview(json!({"id": "cmd_rg",
            "type": "commandExecution", "command": "/usr/bin/zsh -lc \"rg --files -g AGENTS.md\"",
            "cwd": "/home/me/proj", "status": "inProgress",
            "commandActions": [{"type": "listFiles", "command": "rg --files -g AGENTS.md", "path": null}]}));
    assert_eq!(title, "Find files");
}

#[test]
pub(super) fn codex_command_actions_name_readable_rows() {
    let (title, preview) = started_title_and_preview(json!({"id": "cmd_read",
    "type": "commandExecution",
    "command": "/bin/zsh -lc \"nl -ba src/lib/orchestration.ts | sed -n '1,260p'\"",
    "cwd": "/Users/me/project", "status": "inProgress",
    "commandActions": [
        {"type": "read", "command": "nl -ba src/lib/orchestration.ts", "name": "orchestration.ts",
            "path": "/Users/me/project/src/lib/orchestration.ts"},
        {"type": "unknown", "command": "sed -n '1,260p'"},
    ]}));
    assert_eq!(title, "Read src/lib/orchestration.ts");
    assert_eq!(preview.kind, PreviewKind::Shell);
    assert_eq!(
        preview.path.as_deref(),
        Some("/Users/me/project/src/lib/orchestration.ts")
    );
    assert_eq!(preview.file_name.as_deref(), Some("orchestration.ts"));
}

#[test]
pub(super) fn a_wrapped_search_reads_as_find() {
    let (title, preview) = started_title_and_preview(json!({"id": "cmd_find",
            "type": "commandExecution",
            "command": "/bin/zsh -lc \"rg -n 'submissionError|hydrate' src/lib\"",
            "status": "inProgress"}));
    assert_eq!(title, "Find submissionError|hydrate");
    assert_eq!(preview.kind, PreviewKind::Shell);
    assert_eq!(preview.path.as_deref(), Some("src/lib"));
    assert_eq!(preview.query.as_deref(), Some("submissionError|hydrate"));
}

#[test]
pub(super) fn a_file_change_names_every_path() {
    let started = first(
        "item/started",
        json!({"item": {"id": "fc_1", "type": "fileChange", "status": "inProgress",
        "changes": [
            {"path": "src/App.tsx", "kind": "update", "diff": "@@ -1 +1 @@\n-old\n+new\n"},
            {"path": "src/lib/checkpoint.ts", "kind": "update", "diff": "@@ -1 +1 @@\n-old\n+new\n"},
        ]}}),
    );
    let HarnessEvent::ToolStarted {
        call_id,
        kind,
        paths,
        preview,
        ..
    } = started
    else {
        panic!("{started:?}");
    };
    assert_eq!(call_id, "fc_1");
    assert_eq!(kind.as_deref(), Some("edit"));
    assert_eq!(paths, ["src/App.tsx", "src/lib/checkpoint.ts"]);
    assert_eq!(preview.map(|p| p.kind), Some(PreviewKind::Write));
}
