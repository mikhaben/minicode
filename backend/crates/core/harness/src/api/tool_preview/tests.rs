use super::*;

#[test]
fn approval_command_is_complete_and_survives_preview_merging() {
    let command = format!(
        "  find /work -name '*.md' -delete\n{}\n",
        "echo literal ".repeat(200)
    );
    let input = json!({"command":command});
    let row = preview_from_tool_input("Bash", "execute", &input, None);
    assert!(row.as_ref().is_none_or(|preview| preview.command.is_none()));
    let approval = approval_preview(row, Some(command.clone())).unwrap();
    assert_eq!(approval.kind, PreviewKind::Shell);
    let placeholder = ToolPreview::new(PreviewKind::Shell);
    for merged in [
        merge_tool_preview(Some(&approval), Some(&placeholder)),
        merge_tool_preview(Some(&placeholder), Some(&approval)),
    ] {
        assert_eq!(merged.unwrap().command.as_deref(), Some(command.as_str()));
    }
    assert_eq!(approval_preview(None, None), None);
    let benign = json!({"command":"find /work -name '*.md'"});
    assert_eq!(
        title_from_tool_input("Bash", "execute", &benign),
        "Find *.md"
    );
}

fn claude_preview(
    name: &str,
    kind: &str,
    input: Value,
    output: Option<&str>,
) -> Option<ToolPreview> {
    let mut update =
        json!({ "title": name, "name": name, "kind": kind, "input": input, "rawInput": input });
    if let Some(output) = output {
        update["content"] = json!(output);
    }
    let tool = json!({ "title": name, "name": name, "kind": kind, "rawInput": input });
    extract_tool_preview(&update, &tool)
}

fn line(kind: PreviewLineKind, text: &str) -> (PreviewLineKind, String) {
    (kind, text.to_owned())
}

fn kinds_and_texts(preview: &ToolPreview) -> Vec<(PreviewLineKind, String)> {
    preview
        .lines
        .iter()
        .flatten()
        .map(|line| (line.kind, line.text.clone()))
        .collect()
}

fn compose<'a>(kind: &'a str, title: &'a str) -> ToolTitle<'a> {
    ToolTitle {
        kind: Some(kind),
        title: Some(title),
        ..ToolTitle::default()
    }
}

#[test]
fn compares_edit_excerpts_without_inventing_line_numbers() {
    let preview = claude_preview(
            "Edit",
            "edit",
            json!({ "file_path": "/Users/me/Documents/notes.md", "old_string": "  before\nkeep\n", "new_string": "  after\nkeep\n" }),
            None,
        )
        .unwrap();
    assert_eq!(preview.kind, PreviewKind::Write);
    assert_eq!(
        preview.path.as_deref(),
        Some("/Users/me/Documents/notes.md")
    );
    assert_eq!((preview.additions, preview.deletions), (Some(1), Some(1)));
    assert_eq!(
        kinds_and_texts(&preview),
        vec![
            line(PreviewLineKind::Del, "  before"),
            line(PreviewLineKind::Add, "  after"),
            line(PreviewLineKind::Context, "keep"),
        ]
    );
    assert!(
        preview
            .lines
            .iter()
            .flatten()
            .all(|line| line.number.is_none())
    );
}

#[test]
fn preserves_whitespace_only_replacements_insertions_and_deletions() {
    for (before, after, additions, deletions) in [
        ("  ", "    ", 1, 1),
        ("", "new\n", 1, 0),
        ("old\n", "", 0, 1),
        ("same\n", "same\n", 0, 0),
    ] {
        let preview = claude_preview(
            "Edit",
            "edit",
            json!({ "file_path": "notes.md", "old_string": before, "new_string": after }),
            None,
        )
        .unwrap();
        assert_eq!(
            (preview.additions, preview.deletions),
            (Some(additions), Some(deletions)),
            "{before:?} -> {after:?}"
        );
    }
}

#[test]
fn reads_nested_replacement_inputs_but_waits_for_both_strings() {
    let preview = extract_tool_preview(
            &json!({ "kind": "edit", "args": { "input": { "path": "a.ts", "oldText": "old", "newText": "new" } } }),
            &json!({}),
        )
        .unwrap();
    assert_eq!((preview.additions, preview.deletions), (Some(1), Some(1)));
    let partial = claude_preview(
        "Edit",
        "edit",
        json!({ "file_path": "a.ts", "old_string": "old" }),
        None,
    )
    .unwrap();
    assert_eq!(partial.lines, None);
}

#[test]
fn finds_edits_after_long_unchanged_prefixes() {
    let prefix = (0..900)
        .map(|i| format!("line {i}"))
        .collect::<Vec<_>>()
        .join("\n");
    let added = vec!["added"; 20].join("\n");
    let preview = claude_preview(
            "Edit",
            "edit",
            json!({ "file_path": "long.md", "old_string": prefix, "new_string": format!("{prefix}\n{added}") }),
            None,
        )
        .unwrap();
    assert_eq!((preview.additions, preview.deletions), (Some(20), Some(0)));
    let lines = preview.lines.unwrap();
    assert_eq!(lines.len(), MAX_PREVIEW_LINES);
    assert!(lines.iter().any(|line| line.text == "added"));
}

#[test]
fn shows_write_contents_without_claiming_the_previous_file() {
    let preview = claude_preview(
        "Write",
        "edit",
        json!({ "file_path": "notes.md", "content": "  heading\n\nbody\n" }),
        Some("File successfully written"),
    )
    .unwrap();
    assert!(preview.content_only);
    assert_eq!(
        preview.lines,
        Some(vec![
            PreviewLine {
                number: Some(1),
                kind: PreviewLineKind::Context,
                text: "  heading".into()
            },
            PreviewLine {
                number: Some(2),
                kind: PreviewLineKind::Context,
                text: String::new()
            },
            PreviewLine {
                number: Some(3),
                kind: PreviewLineKind::Context,
                text: "body".into()
            },
        ])
    );
    assert_eq!((preview.additions, preview.deletions), (None, None));
    let empty = claude_preview(
        "Write",
        "edit",
        json!({ "file_path": "notes.md", "content": "" }),
        None,
    );
    assert_eq!(
        merge_tool_preview(empty.as_ref(), Some(&preview))
            .unwrap()
            .lines,
        Some(Vec::new())
    );
    let read = claude_preview(
        "Read",
        "read",
        json!({ "file_path": "notes.md" }),
        Some("contents"),
    );
    assert_eq!(read.unwrap().lines, None);
}

#[test]
fn prefers_provider_diffs_and_keeps_their_indentation() {
    let preview = extract_tool_preview(
            &json!({
                "kind": "edit",
                "input": { "old_string": "wrong", "new_string": "fallback" },
                "content": [{ "type": "diff", "path": "a.ts", "oldText": "  old\n", "newText": "  new\n" }],
            }),
            &json!({}),
        )
        .unwrap();
    let texts: Vec<&str> = preview
        .lines
        .iter()
        .flatten()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(texts, ["  old", "  new"]);
}

#[test]
fn reads_nested_args_bags() {
    let preview = extract_tool_preview(
            &json!({ "kind": "read", "title": "Read", "rawInput": { "args": { "path": "src/chrome/TitleBar.tsx" } } }),
            &json!({}),
        )
        .unwrap();
    assert_eq!(preview.kind, PreviewKind::Read);
    assert_eq!(preview.path.as_deref(), Some("src/chrome/TitleBar.tsx"));
    assert_eq!(preview.file_name.as_deref(), Some("TitleBar.tsx"));
    assert_eq!(
        compose_tool_title(ToolTitle {
            path: preview.path.as_deref(),
            preview_kind: Some(preview.kind),
            ..compose("read", "Read")
        }),
        "Read src/chrome/TitleBar.tsx"
    );
}

#[test]
fn accepts_relative_single_segment_paths() {
    let preview = extract_tool_preview(
        &json!({ "kind": "read", "title": "Read", "rawInput": { "path": "README.md" } }),
        &json!({}),
    );
    assert_eq!(preview.unwrap().path.as_deref(), Some("README.md"));
}

#[test]
fn does_not_treat_file_contents_as_a_path() {
    let preview = extract_tool_preview(
        &json!({ "kind": "read", "title": "Read", "rawInput": { "path": "/** Structured language…" } }),
        &json!({}),
    );
    assert_eq!(preview.unwrap().path, None);
}

#[test]
fn does_not_treat_code_as_a_path() {
    let cell = r#"const r = await tools.exec_command({cmd:"echo hi > hi1.txt",workdir:"/private/tmp/e2e/pi/project"}); text(r)"#;
    let input = json!({ "code": cell });
    assert_eq!(title_from_tool_input("exec", "exec", &input), "exec");
    let preview = preview_from_tool_input("exec", "exec", &input, None);
    assert_eq!(preview.and_then(|preview| preview.path), None);
    for code in [cell, "text(read(\"src/a.ts\"))", "x => x/2", "cd src; ls"] {
        let input = json!({ "expression": code });
        let preview = preview_from_tool_input("exec", "exec", &input, None);
        assert_eq!(preview.and_then(|preview| preview.path), None, "{code}");
    }
    for path in [
        "docs/Report (final).md",
        "/Users/me/My Files/image(1).png",
        "src/a_b-c.ts",
    ] {
        let preview = extract_tool_preview(
            &json!({ "kind": "read", "title": "Read", "rawInput": { "path": path } }),
            &json!({}),
        );
        assert_eq!(preview.unwrap().path.as_deref(), Some(path));
    }
}

#[test]
fn uses_locations_when_raw_input_is_empty() {
    let preview = extract_tool_preview(
        &json!({ "kind": "read", "title": "Read", "locations": [{ "path": "src/App.tsx" }] }),
        &json!({}),
    );
    assert_eq!(preview.unwrap().path.as_deref(), Some("src/App.tsx"));
}

#[test]
fn treats_glob_pattern_as_a_find_query() {
    let preview = extract_tool_preview(
            &json!({ "kind": "search", "title": "Find", "name": "Glob", "rawInput": { "glob_pattern": "**/*.{json,md}" } }),
            &json!({}),
        )
        .unwrap();
    assert_eq!(preview.kind, PreviewKind::Search);
    assert_eq!(preview.query.as_deref(), Some("**/*.{json,md}"));
    assert_eq!(
        compose_tool_title(ToolTitle {
            query: preview.query.as_deref(),
            preview_kind: Some(preview.kind),
            ..compose("search", "Find")
        }),
        "Find **/*.{json,md}"
    );
}

#[test]
fn pulls_the_command_out_of_nested_input_bags() {
    assert_eq!(
        extract_shell_command(&[&json!({ "args": { "command": "git status -s" } })]).as_deref(),
        Some("git status -s")
    );
    assert_eq!(
        extract_shell_command(&[&json!({ "cmd": "pwd" })]).as_deref(),
        Some("pwd")
    );
    assert_eq!(
        extract_shell_command(&[&json!({ "command": ["npm", "test"] })]).as_deref(),
        Some("npm test")
    );
    assert_eq!(
        extract_shell_command(&[
            &json!({}),
            &json!({ "rawInput": {} }),
            &json!({ "input": { "command": "git status" } }),
        ])
        .as_deref(),
        Some("git status")
    );
}

#[test]
fn labels_execute_tools_with_the_command() {
    assert_eq!(
        compose_tool_title(ToolTitle {
            command: Some("rm -rf /tmp/build"),
            ..compose("execute", "Bash")
        }),
        "rm -rf /tmp/build"
    );
    let title = |name: &str, input: Value| title_from_tool_input(name, "execute", &input);
    assert_eq!(title("bash", json!({ "command": "ls -la" })), "ls -la");
    assert_eq!(
        title(
            "Bash",
            json!({ "description": "List files", "command": "ls -la" })
        ),
        "ls -la"
    );
    assert_eq!(
        title(
            "bash",
            json!({ "command": "cat src/lib/harness/preview.ts" })
        ),
        "Read src/lib/harness/preview.ts"
    );
    assert_eq!(
        title(
            "Bash",
            json!({ "command": "sed -n '713,1200p' src/surfaces/AgentTranscript.tsx" })
        ),
        "Read src/surfaces/AgentTranscript.tsx"
    );
    assert_eq!(
        title(
            "bash",
            json!({ "command": "grep -n \"isReadTool\" src/lib/harness/preview.ts" })
        ),
        "Find isReadTool"
    );
    assert_eq!(
        title(
            "bash",
            json!({ "command": "git diff src/surfaces/AgentTranscript.tsx" })
        ),
        "git diff src/surfaces/AgentTranscript.tsx"
    );
    assert_eq!(
        title("bash", json!({ "command": "sed -i 's/a/b/' src/app.ts" })),
        "Edit src/app.ts"
    );
    assert_eq!(
        title("bash", json!({ "command": "cat package.json > out.json" })),
        "Write out.json"
    );
}

#[test]
fn does_not_substitute_the_description_for_the_command() {
    assert_eq!(
        title_from_tool_input("Bash", "execute", &json!({ "description": "List files" })),
        "Shell"
    );
    assert_eq!(
        title_from_tool_input("bash", "execute", &json!({})),
        "Shell"
    );
}

#[test]
fn treats_bash_as_a_weak_placeholder() {
    assert!(is_weak_tool_title("Bash"));
    assert!(is_weak_tool_title("bash"));
    assert!(!is_weak_tool_title("ls"));
}

#[test]
fn labels_a_skill_tool_with_its_name() {
    assert_eq!(
        extract_skill_name(&[&json!({ "skill": "code-review" })]).as_deref(),
        Some("code-review")
    );
    assert_eq!(
        extract_skill_name(&[&json!({ "args": { "skill_name": "commit" } })]).as_deref(),
        Some("commit")
    );
    assert_eq!(
        extract_skill_name(&[
            &json!({}),
            &json!({ "rawInput": {} }),
            &json!({ "skill": "code-review" })
        ])
        .as_deref(),
        Some("code-review")
    );
    assert_eq!(
        title_from_tool_input("Skill", "skill", &json!({ "skill": "code-review" })),
        "Skill /code-review"
    );
    assert_eq!(
        compose_tool_title(ToolTitle {
            skill: Some("code-review"),
            ..compose("skill", "Skill")
        }),
        "Skill /code-review"
    );
}

#[test]
fn does_not_treat_a_bare_skill_placeholder_as_the_name() {
    assert_eq!(title_from_tool_input("Skill", "skill", &json!({})), "Skill");
    assert!(is_weak_tool_title("Skill"));
    assert!(!is_weak_tool_title("Skill /code-review"));
}

#[test]
fn prefers_the_description_then_the_subagent_type() {
    assert_eq!(
        title_from_tool_input(
            "Agent",
            "agent",
            &json!({ "description": "Explore the auth module", "subagent_type": "explore" })
        ),
        "Explore the auth module"
    );
    assert_eq!(
        title_from_tool_input("Task", "agent", &json!({ "subagent_type": "explore" })),
        "Explore subagent"
    );
    assert_eq!(
        title_from_tool_input("Agent", "agent", &json!({})),
        "Subagent"
    );
}

#[test]
fn labels_a_placeholder_agent_title_as_subagent() {
    assert_eq!(compose_tool_title(compose("agent", "Task")), "Subagent");
    assert_eq!(
        compose_tool_title(compose("agent", "Explore the auth module")),
        "Explore the auth module"
    );
}

#[test]
fn edit_tools_by_preview_kind_or_title() {
    let write = ToolPreview::new(PreviewKind::Write);
    assert!(is_edit_tool(None, None, Some(write.kind)));
    assert!(is_edit_tool(Some("Delete"), None, None));
    assert!(is_edit_tool(Some("other"), Some("Update notes.md"), None));
    assert!(!is_edit_tool(Some("read"), Some("Edit notes.md"), None));
    assert!(!is_edit_tool(None, Some("Editorial"), None));
}

#[test]
fn file_tools_get_a_stub_preview() {
    assert!(is_file_tool(Some("read"), None, None));
    assert!(is_file_tool(None, Some("Write notes.md"), None));
    assert!(!is_file_tool(Some("execute"), Some("Read it"), None));
    assert_eq!(
        stub_file_preview(Some("edit"), Some("Edit")).kind,
        PreviewKind::Write
    );
    let read = stub_file_preview(Some("read"), Some("Read"));
    assert_eq!(
        (read.kind, read.title.as_deref()),
        (PreviewKind::Read, Some("Read"))
    );
}

#[test]
fn merging_keeps_the_strong_title_and_drops_lines_for_reads() {
    let earlier = ToolPreview {
        title: Some("Edit src/a.ts".into()),
        path: Some("src/a.ts".into()),
        lines: Some(vec![PreviewLine {
            number: None,
            kind: PreviewLineKind::Add,
            text: "x".into(),
        }]),
        ..ToolPreview::new(PreviewKind::Write)
    };
    let later = ToolPreview {
        title: Some("Edit".into()),
        ..ToolPreview::new(PreviewKind::Write)
    };
    let merged = merge_tool_preview(Some(&later), Some(&earlier)).unwrap();
    assert_eq!(merged.title.as_deref(), Some("Edit src/a.ts"));
    assert_eq!(merged.path.as_deref(), Some("src/a.ts"));
    assert_eq!(merged.lines, earlier.lines);
    let read = ToolPreview::new(PreviewKind::Read);
    assert_eq!(
        merge_tool_preview(Some(&read), Some(&earlier))
            .unwrap()
            .lines,
        None
    );
}

#[test]
fn a_unified_patch_numbers_lines_by_the_new_file() {
    let patch = "diff --git a/src/a.ts b/src/a.ts\nindex 1..2 100644\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -10,3 +10,3 @@\n one\n-two\n+TWO\n three\n";
    let preview = extract_tool_preview(
        &json!({ "kind": "edit", "content": { "type": "diff", "patch": { "text": patch } } }),
        &json!({}),
    )
    .unwrap();
    assert_eq!(preview.path.as_deref(), Some("src/a.ts"));
    assert_eq!((preview.additions, preview.deletions), (Some(1), Some(1)));
    let numbered: Vec<(Option<u32>, PreviewLineKind)> = preview
        .lines
        .iter()
        .flatten()
        .map(|line| (line.number, line.kind))
        .collect();
    assert_eq!(
        &numbered[..4],
        &[
            (Some(10), PreviewLineKind::Context),
            (Some(11), PreviewLineKind::Del),
            (Some(11), PreviewLineKind::Add),
            (Some(12), PreviewLineKind::Context),
        ]
    );
}

#[test]
fn a_text_diff_numbers_deletions_by_the_old_file() {
    let preview = extract_tool_preview(
            &json!({ "kind": "edit", "content": [{ "type": "diff", "path": "a.ts", "oldText": "a\nb\nc\nd\n", "newText": "a\nB\nc\nd\n" }] }),
            &json!({}),
        )
        .unwrap();
    let numbered: Vec<(Option<u32>, PreviewLineKind, &str)> = preview
        .lines
        .iter()
        .flatten()
        .map(|line| (line.number, line.kind, line.text.as_str()))
        .collect();
    assert_eq!(
        numbered,
        [
            (Some(1), PreviewLineKind::Context, "a"),
            (Some(2), PreviewLineKind::Del, "b"),
            (Some(2), PreviewLineKind::Add, "B"),
            (Some(3), PreviewLineKind::Context, "c"),
            (Some(4), PreviewLineKind::Context, "d"),
        ]
    );
}

#[test]
fn task_id_is_never_a_file_path_and_agy_capitalized_keys_produce_previews() {
    let manage_task = json!({
        "title": "Run manage_task",
        "kind": "other",
        "rawInput": {
            "Action": "status",
            "TaskId": "e638ea22-19c3-4ec8-952e-d18661afb0ff/task-264"
        }
    });
    assert_eq!(extract_tool_preview(&manage_task, &manage_task), None);

    let schedule = json!({
        "title": "Run schedule",
        "kind": "other",
        "rawInput": {
            "DurationSeconds": 15,
            "Prompt": "check build/output"
        }
    });
    assert_eq!(extract_tool_preview(&schedule, &schedule), None);

    let search_query = json!({
        "title": "Search",
        "kind": "search",
        "rawInput": { "Query": "needle", "SearchDirectory": "/work/src" }
    });
    let search = extract_tool_preview(&search_query, &search_query).unwrap();
    assert_eq!(search.kind, PreviewKind::Search);
    assert_eq!(search.query.as_deref(), Some("needle"));

    let glob_pattern = json!({
        "title": "Find",
        "kind": "search",
        "rawInput": { "Pattern": "*.rs" }
    });
    let glob = extract_tool_preview(&glob_pattern, &glob_pattern).unwrap();
    assert_eq!(glob.kind, PreviewKind::Search);
    assert_eq!(glob.query.as_deref(), Some("*.rs"));

    let read = json!({
        "title": "Read file",
        "kind": "read",
        "rawInput": { "AbsolutePath": "/work/src/main.rs", "StartLine": 12 }
    });
    let read_preview = extract_tool_preview(&read, &read).unwrap();
    assert_eq!(read_preview.kind, PreviewKind::Read);
    assert_eq!(read_preview.path.as_deref(), Some("/work/src/main.rs"));
    assert_eq!(read_preview.start_line, Some(12));

    let edits = json!({
        "title": "Edit file",
        "kind": "edit",
        "rawInput": {
            "Path": "/work/src/lib.rs",
            "Edits": [{ "Target": "old\n", "Replacement": "new\n" }]
        }
    });
    let edit_preview = extract_tool_preview(&edits, &edits).unwrap();
    assert_eq!(edit_preview.kind, PreviewKind::Write);
    assert_eq!(edit_preview.path.as_deref(), Some("/work/src/lib.rs"));
    assert_eq!(
        (edit_preview.additions, edit_preview.deletions),
        (Some(1), Some(1))
    );

    let multi = json!({
        "title": "Edit file",
        "kind": "edit",
        "rawInput": {
            "Path": "/work/src/lib.rs",
            "Edits": [
                { "Target": "alpha\n", "Replacement": "ALPHA\n" },
                { "Target": "beta\n", "Replacement": "BETA\n" }
            ]
        }
    });
    let multi_preview = extract_tool_preview(&multi, &multi).unwrap();
    assert_eq!(
        (multi_preview.additions, multi_preview.deletions),
        (Some(2), Some(2))
    );
    let multi_lines: Vec<&str> = multi_preview
        .lines
        .as_deref()
        .unwrap_or(&[])
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert!(
        multi_lines.contains(&"alpha")
            && multi_lines.contains(&"ALPHA")
            && multi_lines.contains(&"beta")
            && multi_lines.contains(&"BETA"),
        "expected both edits in preview lines: {multi_lines:?}"
    );
    assert!(
        multi_preview
            .lines
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .all(|line| line.number.is_none())
    );

    let many = json!({
        "title": "Edit file",
        "kind": "edit",
        "rawInput": {
            "Path": "/work/src/lib.rs",
            "Edits": [
                { "Target": "a1\n", "Replacement": "A1\n" },
                { "Target": "a2\n", "Replacement": "A2\n" },
                { "Target": "a3\n", "Replacement": "A3\n" },
                { "Target": "a4\n", "Replacement": "A4\n" },
                { "Target": "a5\n", "Replacement": "A5\n" }
            ]
        }
    });
    let many_preview = extract_tool_preview(&many, &many).unwrap();
    assert_eq!(
        (many_preview.additions, many_preview.deletions),
        (Some(5), Some(5))
    );
    assert!(
        many_preview.lines.as_deref().unwrap_or(&[]).len() <= 6,
        "{:?}",
        many_preview.lines
    );
}
