use super::*;

fn read(path: &str, start_line: Option<u32>) -> Option<ShellIntent> {
    Some(ShellIntent {
        verb: ShellVerb::Read,
        path: Some(path.to_owned()),
        query: None,
        start_line,
    })
}

fn find(query: &str, path: Option<&str>) -> Option<ShellIntent> {
    Some(ShellIntent {
        verb: ShellVerb::Find,
        path: path.map(str::to_owned),
        query: Some(query.to_owned()),
        start_line: None,
    })
}

fn named(verb: ShellVerb, path: &str) -> Option<ShellIntent> {
    Some(ShellIntent {
        verb,
        path: Some(path.to_owned()),
        query: None,
        start_line: None,
    })
}

#[test]
fn reads_a_file_from_cat_head_and_sed() {
    assert_eq!(
        infer_shell_intent("cat package.json"),
        read("package.json", None)
    );
    assert_eq!(
        infer_shell_intent(
            r#"cd /Users/nikolaypetkov/code/agent-terminal && ls && echo "---" && cat package.json | head -60"#
        ),
        read("package.json", None)
    );
    assert_eq!(
        infer_shell_intent(
            r#"ls src/lib/harness/ && echo "=== preview ===" && sed -n '1,140p' src/lib/harness/preview.ts"#
        ),
        read("src/lib/harness/preview.ts", Some(1))
    );
    assert_eq!(
        infer_shell_intent("sed -n '713,1200p' src/surfaces/AgentTranscript.tsx"),
        read("src/surfaces/AgentTranscript.tsx", Some(713))
    );
    assert_eq!(
        infer_shell_intent(r#"/bin/zsh -lc "nl -ba src/lib/orchestration.ts | sed -n '1,260p'""#),
        read("src/lib/orchestration.ts", None)
    );
    assert_eq!(
        infer_shell_intent(
            "/bin/zsh -lc \"sed -n '1,260p' src/surfaces/transcriptActivity.ts\n\
                 sed -n '880,980p' src/surfaces/transcriptActivity.test.ts\n\
                 sed -n '960,1060p' src/index.css\""
        ),
        read("src/index.css", Some(960))
    );
}

#[test]
fn treats_grep_and_rg_as_find() {
    assert_eq!(
        infer_shell_intent(
            r#"grep -n "^function \|^const .* = memo" src/surfaces/AgentTranscript.tsx"#
        ),
        find(
            "^function |^const .* = memo",
            Some("src/surfaces/AgentTranscript.tsx")
        )
    );
    assert_eq!(
        infer_shell_intent("rg -n isReadTool src/lib/harness"),
        find("isReadTool", Some("src/lib/harness"))
    );
    assert_eq!(
        infer_shell_intent(r#"/bin/bash -lc "rg -n 'submissionError|hydrate' src/lib""#),
        find("submissionError|hydrate", Some("src/lib"))
    );
    assert_eq!(
        infer_shell_intent(
            "/bin/zsh -lc \"rg -n \\\"function upsertTool\\\" src/lib/harness/apply.ts && sed -n '520,620p' src/lib/harness/apply.ts\n\
                 rg -n \\\"mapApprovalRequest\\\" src/lib/harness/codexProtocol.test.ts | head -n 60\n\
                 sed -n '560,640p' src/lib/harness/codexProtocol.test.ts\""
        ),
        read("src/lib/harness/codexProtocol.test.ts", Some(560))
    );
    assert_eq!(
        infer_shell_intent("find src -name '*.ts'"),
        find("*.ts", Some("src"))
    );
}

#[test]
fn lists_a_directory_when_that_is_all_the_command_does() {
    assert_eq!(
        infer_shell_intent("ls src/lib/harness/"),
        named(ShellVerb::List, "src/lib/harness")
    );
    assert_eq!(infer_shell_intent("ls -la"), None);
    assert_eq!(
        infer_shell_intent("rg --files | sed -n '1,240p'"),
        find("files", None)
    );
}

#[test]
fn leaves_real_shell_as_the_command() {
    for command in [
        "git status -s",
        "/bin/zsh -lc 'git status -s'",
        "git diff src/surfaces/AgentTranscript.tsx",
        "npm test",
        "cat file && python script.py",
        "cat $(echo foo)",
        "python3 - <<'PY'",
        "rm src/hooks/useActivityTicker.ts && python3 - <<'PY'",
    ] {
        assert_eq!(infer_shell_intent(command), None, "{command}");
    }
}

#[test]
fn treats_file_mutating_commands_as_edit_or_write() {
    assert_eq!(
        infer_shell_intent("sed -i 's/a/b/' src/app.ts"),
        named(ShellVerb::Edit, "src/app.ts")
    );
    assert_eq!(
        infer_shell_intent(
            "sed -i '' 's/zen-ticker-live/zen-tool-spin/' src/surfaces/AgentTranscript.tsx"
        ),
        named(ShellVerb::Edit, "src/surfaces/AgentTranscript.tsx")
    );
    assert_eq!(
        infer_shell_intent("cat >> src/surfaces/transcriptActivity.ts <<'TS'"),
        named(ShellVerb::Edit, "src/surfaces/transcriptActivity.ts")
    );
    assert_eq!(
        infer_shell_intent("cat package.json > out.json"),
        named(ShellVerb::Write, "out.json")
    );
    assert_eq!(
        infer_shell_intent("tee src/index.css"),
        named(ShellVerb::Write, "src/index.css")
    );
}

#[test]
fn reads_past_fd_redirects() {
    assert_eq!(
        infer_shell_intent("grep foo src/app.ts 2>&1"),
        find("foo", Some("src/app.ts"))
    );
    assert_eq!(
        infer_shell_intent("cat package.json 2>&1"),
        read("package.json", None)
    );
    assert_eq!(infer_shell_intent("git status 2>&1"), None);
    assert_eq!(
        infer_shell_intent("grep foo src/app.ts 2>/dev/null"),
        find("foo", Some("src/app.ts"))
    );
}

#[test]
fn skips_labelled_rows_and_huge_scripts() {
    assert_eq!(infer_shell_intent("Read src/lib/appearance.ts"), None);
    assert_eq!(
        infer_shell_intent(&format!("cat {}.ts", "a".repeat(3000))),
        None
    );
}

#[test]
fn format_prefers_the_display_path() {
    let intent = named(ShellVerb::Read, "/Users/me/proj/src/app.ts").unwrap();
    assert_eq!(
        format_shell_intent(&intent, Some("src/app.ts"), None),
        Some("Read src/app.ts".to_owned())
    );
}

#[test]
fn unwraps_posix_shells_without_trailing_arguments() {
    assert_eq!(
        unwrap_shell_command(r#"/bin/zsh -lc "npm test -- --run app.test.ts""#),
        "npm test -- --run app.test.ts"
    );
    assert_eq!(
        unwrap_shell_command(r#"/bin/zsh -lc "rg -n \"foo\" src" ignored"#),
        r#"rg -n "foo" src"#
    );
}

#[test]
fn unwraps_powershell_command_remainders() {
    assert_eq!(
        unwrap_shell_command(
            r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo -NoProfile -Command 'rg -n foo src'"#
        ),
        "rg -n foo src"
    );
    assert_eq!(
        unwrap_shell_command(
            "powershell.exe -ExecutionPolicy Bypass -Command Get-Content package.json"
        ),
        "Get-Content package.json"
    );
    assert_eq!(
        unwrap_shell_command("pwsh -c Get-Content package.json"),
        "Get-Content package.json"
    );
    assert_eq!(
        unwrap_shell_command(r#"pwsh "-Command" "Get-Content package.json""#),
        "Get-Content package.json"
    );
    assert_eq!(
        unwrap_shell_command(r#"pwsh -Command "Get-Content".ps1"#),
        r#""Get-Content".ps1"#
    );
    assert_eq!(
        unwrap_shell_command("pwsh -Command 'Get-Date' '-Format' 'yyyy-MM-dd'"),
        "'Get-Date' '-Format' 'yyyy-MM-dd'"
    );
}

#[test]
fn unwraps_cmd_command_remainders() {
    assert_eq!(
        unwrap_shell_command(r#"cmd.exe /d /s /c "npm test""#),
        "npm test"
    );
}

#[test]
fn stops_scanning_powershell_options_at_file() {
    for command in [
        "pwsh -File script.ps1 -Mode -Command build",
        "pwsh -f script.ps1 -Mode -c build",
        r#"pwsh "-File" script.ps1 "-Command" build"#,
    ] {
        assert_eq!(unwrap_shell_command(command), command);
    }
}

#[test]
fn leaves_ordinary_and_incomplete_commands_unchanged() {
    assert_eq!(
        unwrap_shell_command("git status --short"),
        "git status --short"
    );
    assert_eq!(
        unwrap_shell_command("pwsh -Command 'npm test"),
        "pwsh -Command 'npm test"
    );
}

#[test]
fn rewrites_a_stored_readable_title() {
    assert_eq!(
        rewrite_readable_title("read /Users/me/app/src/a.ts", Some("src/a.ts"), None),
        Some("Read src/a.ts".to_owned())
    );
    assert_eq!(
        rewrite_readable_title("FIND old", None, Some("new")),
        Some("Find new".to_owned())
    );
    assert_eq!(
        rewrite_readable_title("List src", None, None),
        Some("List src".to_owned())
    );
    assert_eq!(rewrite_readable_title("Reading src", None, None), None);
    assert_eq!(rewrite_readable_title("Read a\nb", None, None), None);
    assert_eq!(rewrite_readable_title("git status", None, None), None);
}
