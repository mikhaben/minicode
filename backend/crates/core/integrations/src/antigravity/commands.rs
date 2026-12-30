use std::collections::{HashMap, HashSet};
use std::pin::pin;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::watch;

use super::acp::{self, str_field};
use super::catalog::{REQUEST_TIMEOUT, failure, request, sent};
use super::managed::{self, Login};
use minicode_harness::api::{CatalogContext, HarnessError, NativeCommand, NativeCommands};
use minicode_harness::shared::envelope::TAG;
use minicode_harness::shared::jsonrpc::{Incoming, RpcClient, RpcError, RpcOptions};
use minicode_harness::shared::output_tail::with_stderr;
use minicode_harness::shared::rpc_child::{RpcPipes, copy_out, spawn_rpc};
use minicode_platform::process::CommandSpec;

const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(90);
const COMMANDS_SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
const CLOSE_TIMEOUT: Duration = Duration::from_millis(500);
const WORD_JOINER: char = '\u{2060}';
const REFERENCED_NOTE_PREFIX: &str = "\n\n---\nReferenced note \"";
const APP_COMMANDS: [&str; 4] = ["add-to-folder", "mcp", "draft", "compact"];
const TOP_LEVEL_DIRS: [&str; 15] = [
    "bin", "dev", "etc", "home", "lib", "mnt", "opt", "proc", "root", "sbin", "sys", "tmp", "usr",
    "var", "Users",
];

pub(super) struct AntigravityCommands;

#[async_trait]
impl NativeCommands for AntigravityCommands {
    async fn discover(&self, ctx: CatalogContext) -> Result<Vec<NativeCommand>, HarnessError> {
        discover(ctx).await
    }

    fn replaces_file_skills(&self) -> bool {
        false
    }
}

#[derive(Default)]
struct CommandFeed {
    by_session: HashMap<String, Vec<NativeCommand>>,
    closed: bool,
}

async fn discover(ctx: CatalogContext) -> Result<Vec<NativeCommand>, HarnessError> {
    let launch = managed::launch(&ctx.env).await?;
    let login = launch.login;
    let spec = CommandSpec {
        program: ctx.binary.clone(),
        args: launch.args,
        cwd: ctx.cwd.clone(),
        env: launch.env,
    };
    let options = RpcOptions {
        header: true,
        label: "antigravity-commands",
        incoming_capacity: 64,
    };
    let (mut child, pipes) = spawn_rpc(spec, &ctx.guard, options)?;
    let Some(RpcPipes {
        rpc,
        incoming,
        stdout,
    }) = pipes
    else {
        child.terminate().await;
        return Err(HarnessError::Spawn {
            message: "agy started without a stdin pipe".into(),
        });
    };
    let (feed_tx, feed_rx) = watch::channel(CommandFeed::default());
    let copy = copy_out(&mut child.stdout, stdout);
    let work = collect(&rpc, &ctx, login, feed_rx);
    let run = serve_with_commands(&rpc, incoming, copy, work, feed_tx);
    let (result, tail) = with_stderr(
        &mut child.stderr,
        tokio::time::timeout(DISCOVERY_TIMEOUT, run),
    )
    .await;
    child.terminate().await;
    match result {
        Ok(result) => result,
        Err(_) => Err(HarnessError::StartTimedOut {
            message: format!(
                "agy didn't list its commands within {} s (antigravity_commands_timeout={} s){}",
                DISCOVERY_TIMEOUT.as_secs(),
                DISCOVERY_TIMEOUT.as_secs(),
                tail.text()
                    .map(|text| format!(": {text}"))
                    .unwrap_or_default()
            ),
        }),
    }
}

async fn collect(
    rpc: &RpcClient,
    ctx: &CatalogContext,
    login: Login,
    mut feed: watch::Receiver<CommandFeed>,
) -> Result<Vec<NativeCommand>, HarnessError> {
    let initialized = request(rpc, "initialize", acp::initialize_params(), REQUEST_TIMEOUT).await?;
    let caps = acp::capabilities(&initialized);
    if login == Login::ApiKey {
        let key = json!({"methodId": managed::KEY_METHOD});
        sent(rpc, "authenticate", key, REQUEST_TIMEOUT)
            .await?
            .map_err(|error| match error {
                RpcError::Remote { .. } => managed::key_refused(),
                other => failure("authenticate", other),
            })?;
    }
    let opened = request(
        rpc,
        "session/new",
        acp::session_params(&ctx.cwd, None),
        REQUEST_TIMEOUT,
    )
    .await?;
    let session_id = str_field(&opened, "sessionId")
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| HarnessError::Protocol {
            message: "agy did not return a session id".into(),
        })?
        .to_owned();
    let _ = tokio::time::timeout(
        COMMANDS_SETTLE_TIMEOUT,
        feed.wait_for(|state| state.by_session.contains_key(&session_id) || state.closed),
    )
    .await;
    let commands = feed
        .borrow()
        .by_session
        .get(&session_id)
        .cloned()
        .unwrap_or_default();
    if caps.close {
        let _ = request(
            rpc,
            "session/close",
            json!({"sessionId": session_id}),
            CLOSE_TIMEOUT,
        )
        .await;
    }
    Ok(commands)
}

async fn serve_with_commands<T>(
    rpc: &RpcClient,
    mut incoming: tokio::sync::mpsc::Receiver<Incoming>,
    copy: impl Future<Output = ()>,
    work: impl Future<Output = T>,
    commands: watch::Sender<CommandFeed>,
) -> T {
    let mut copy = pin!(copy);
    let mut work = pin!(work);
    let (mut copying, mut open) = (true, true);
    loop {
        tokio::select! {
            result = &mut work => return result,
            () = &mut copy, if copying => copying = false,
            message = incoming.recv(), if open => match message {
                Some(Incoming::Request { id, .. }) => {
                    let _ = rpc.respond(&id, acp::cancelled_outcome());
                }
                Some(Incoming::Notification { method, params }) => {
                    if method == "session/update"
                        && let Some(session_id) = str_field(&params, "sessionId")
                        && let Some(update) = params.get("update")
                        && str_field(update, "sessionUpdate") == Some("available_commands_update")
                    {
                        let parsed = parse_available_commands(update);
                        let id = session_id.to_owned();
                        commands.send_modify(|feed| {
                            feed.by_session.insert(id, parsed);
                        });
                    }
                }
                Some(Incoming::Response { .. }) => {}
                Some(Incoming::Closed { .. } | Incoming::Failed { .. }) | None => {
                    open = false;
                    commands.send_modify(|feed| feed.closed = true);
                }
            },
        }
    }
}

pub(super) fn parse_available_commands(update: &Value) -> Vec<NativeCommand> {
    let Some(items) = update.get("availableCommands").and_then(Value::as_array) else {
        return Vec::new();
    };
    let mut seen = HashSet::new();
    items
        .iter()
        .filter_map(|item| {
            let name = str_field(item, "name")?.trim();
            if name.is_empty() || APP_COMMANDS.contains(&name) || !seen.insert(name.to_owned()) {
                return None;
            }
            let description = str_field(item, "description")
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            let hint = item
                .pointer("/input/hint")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned);
            Some(NativeCommand {
                name: name.to_owned(),
                description,
                hint,
            })
        })
        .collect()
}

pub(super) fn parse_raw_command_names(update: &Value) -> HashSet<String> {
    let Some(items) = update.get("availableCommands").and_then(Value::as_array) else {
        return HashSet::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let name = str_field(item, "name")?.trim();
            (!name.is_empty()).then(|| name.to_owned())
        })
        .collect()
}

pub(super) fn is_bare_slash_command(text: &str) -> bool {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix('/') else {
        return false;
    };
    !rest.is_empty()
        && !rest.chars().any(char::is_whitespace)
        && !rest.contains(['/', '\\'])
        && rest
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn command_candidate(token: &str) -> Option<&str> {
    if token.is_empty() || token.contains(['/', '\\']) {
        return None;
    }
    let end = token
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | ':')))
        .unwrap_or(token.len());
    let name = token[..end].trim_end_matches(':');
    let first = name.chars().next()?;
    if first.is_ascii_alphanumeric() || first == '_' {
        Some(name)
    } else {
        None
    }
}

fn should_neutralize(token: &str, known: Option<&HashSet<String>>) -> bool {
    let Some(name) = command_candidate(token) else {
        return false;
    };
    match known {
        Some(names) => names.contains(name),
        None => !TOP_LEVEL_DIRS.contains(&name),
    }
}

pub(super) fn neutralize_text(text: &str, known: Option<&HashSet<String>>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut prev: Option<char> = None;
    for (at, c) in text.char_indices() {
        if c == '/' && prev.is_none_or(char::is_whitespace) {
            let rest = &text[at + 1..];
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            if should_neutralize(&rest[..end], known) {
                out.push(WORD_JOINER);
            }
        }
        out.push(c);
        prev = Some(c);
    }
    out
}

pub(super) fn neutralize_attachment_text(text: &str, known: Option<&HashSet<String>>) -> String {
    let Some((prefix, quoted)) = text.split_once(": \"") else {
        return neutralize_text(text, known);
    };
    let mut out = String::with_capacity(text.len());
    out.push_str(prefix);
    out.push_str(": \"");
    let mut prev = '"';
    for (at, c) in quoted.char_indices() {
        if c == '/' && prev.is_whitespace() {
            let rest = &quoted[at + 1..];
            let end = rest
                .find(|ch: char| ch.is_whitespace() || ch == '"')
                .unwrap_or(rest.len());
            if should_neutralize(&rest[..end], known) {
                out.push('\\');
            }
        }
        out.push(c);
        prev = c;
    }
    out
}

pub(super) fn neutralize_prompt_text(text: &str, known: Option<&HashSet<String>>) -> String {
    let (envelopes, rest) = split_leading_envelopes(text);
    let (user_words, notes) = split_trailing_notes(rest);
    if envelopes.is_empty() && notes.is_empty() {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    if !envelopes.is_empty() {
        out.push_str(&neutralize_text(envelopes, known));
    }
    out.push_str(user_words);
    if !notes.is_empty() {
        out.push_str(&neutralize_text(notes, known));
    }
    out
}

fn split_trailing_notes(text: &str) -> (&str, &str) {
    match text.find(REFERENCED_NOTE_PREFIX) {
        Some(at) => text.split_at(at),
        None => (text, ""),
    }
}

fn split_leading_envelopes(text: &str) -> (&str, &str) {
    let open_prefix = format!("<{TAG}");
    let close_tag = format!("</{TAG}>");
    let mut pos = 0;
    let mut last_end = 0;
    loop {
        let rest = &text[pos..];
        let trimmed = rest.trim_start();
        let ws = rest.len() - trimmed.len();
        let start = pos + ws;
        if !starts_open_tag(trimmed, &open_prefix) {
            break;
        }
        let Some(end) = envelope_end(text, start, &open_prefix, &close_tag) else {
            break;
        };
        last_end = end;
        pos = end;
    }
    if last_end == 0 {
        ("", text)
    } else {
        let after = &text[last_end..];
        let ws = after.len() - after.trim_start().len();
        text.split_at(last_end + ws)
    }
}

fn starts_open_tag(text: &str, open_prefix: &str) -> bool {
    text.strip_prefix(open_prefix)
        .is_some_and(|after| after.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/'))
}

fn envelope_end(text: &str, start: usize, open_prefix: &str, close_tag: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut i = start;
    while i < text.len() {
        let rel = text[i..].find('<')?;
        i += rel;
        let slice = &text[i..];
        if starts_open_tag(slice, open_prefix) {
            let gt = slice.find('>')?;
            let tag_end = i + gt + 1;
            let self_closing = text[i..tag_end].ends_with("/>");
            if self_closing {
                if depth == 0 {
                    return Some(tag_end);
                }
            } else {
                depth += 1;
            }
            i = tag_end;
        } else if slice.starts_with(close_tag) {
            if depth == 0 {
                return None;
            }
            depth -= 1;
            i += close_tag.len();
            if depth == 0 {
                return Some(i);
            }
        } else {
            i += 1;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn available_commands_drop_compact_and_duplicates_and_keep_hints() {
        let parsed = parse_available_commands(&json!({
            "sessionUpdate": "available_commands_update",
            "availableCommands": [
                {"name": "goal", "description": "Run until done."},
                {"name": "compact", "description": "Compact now."},
                {"name": "add-to-folder", "description": "Move."},
                {"name": "usage", "description": "Show usage", "input": {"hint": "[scope]"}},
                {"name": "goal", "description": "Duplicate"},
                {"name": "  ", "description": "Blank"}
            ]
        }));
        assert_eq!(
            parsed,
            [
                NativeCommand {
                    name: "goal".into(),
                    description: Some("Run until done.".into()),
                    hint: None,
                },
                NativeCommand {
                    name: "usage".into(),
                    description: Some("Show usage".into()),
                    hint: Some("[scope]".into()),
                },
            ]
        );
    }

    #[test]
    fn neutralize_text_uses_known_commands_and_preserves_paths_and_top_level_dirs() {
        let known = parse_raw_command_names(&json!({
            "availableCommands": [
                {"name": "compact"},
                {"name": "plan"},
                {"name": "mcp"},
                {"name": "3d"},
                {"name": "swarm_monitor"}
            ]
        }));
        assert_eq!(
            neutralize_text(
                "Write to /tmp or /etc or /custom, not /compact, /plan. /mcp: /3d and /swarm_monitor",
                Some(&known),
            ),
            format!(
                "Write to /tmp or /etc or /custom, not {WORD_JOINER}/compact, {WORD_JOINER}/plan. {WORD_JOINER}/mcp: {WORD_JOINER}/3d and {WORD_JOINER}/swarm_monitor"
            )
        );
        let fallback = "Write to /tmp, /etc, /usr, /var, /home, /opt, /bin, /dev or /plan.";
        assert_eq!(
            neutralize_text(fallback, None),
            format!(
                "Write to /tmp, /etc, /usr, /var, /home, /opt, /bin, /dev or {WORD_JOINER}/plan."
            )
        );
        let paths = "Read /Users/me/project/src/main.rs, /plan/notes.md and https://example.com/plan or a/b and 1 / 2";
        assert_eq!(neutralize_text(paths, Some(&known)), paths);
        assert_eq!(neutralize_text(paths, None), paths);
    }

    #[test]
    fn neutralize_attachment_escapes_matching_command_tokens_inside_json_path_only() {
        let known: HashSet<String> = ["plan".into()].into_iter().collect();
        let normal = "Attached file (read from disk): \"/tmp/report.pdf\"";
        assert_eq!(neutralize_attachment_text(normal, Some(&known)), normal);
        let spaced = "Attached file (read from disk): \"/tmp/my /plan.pdf\"";
        let escaped = neutralize_attachment_text(spaced, Some(&known));
        assert_eq!(
            escaped,
            "Attached file (read from disk): \"/tmp/my \\/plan.pdf\""
        );
        let parsed: String =
            serde_json::from_str(escaped.split_once(": ").unwrap().1).expect("valid JSON string");
        assert_eq!(parsed, "/tmp/my /plan.pdf");

        let unknown_cmd = "Attached file (read from disk): \"/tmp/my /other.pdf\"";
        assert_eq!(
            neutralize_attachment_text(unknown_cmd, Some(&known)),
            unknown_cmd
        );
        let top_dir = "Attached file (read from disk): \"/tmp/my /tmp.pdf\"";
        assert_eq!(neutralize_attachment_text(top_dir, None), top_dir);
    }

    #[test]
    fn neutralize_prompt_protects_envelopes_and_notes_while_leaving_user_words_alone() {
        let known: HashSet<String> = ["plan", "test", "compact"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let prompt = concat!(
            "<minicode kind=\"handoff\" from=\"claude\">\n[user]\nWrite to /tmp and /plan old\n</minicode>\n\n",
            "<minicode kind=\"batch\" updates=\"1\">\n",
            "<minicode kind=\"outcome\" from=\"w1\">\nRan /test\n</minicode>\n",
            "<minicode kind=\"outcome\" from=\"w2\"/>\n",
            "</minicode>\n\n",
            "/plan ship it\n\n---\nReferenced note \"Arch\":\n\nKeep /tmp and never run /compact here"
        );
        let out = neutralize_prompt_text(prompt, Some(&known));
        assert!(
            out.contains(&format!("Write to /tmp and {WORD_JOINER}/plan old")),
            "{out}"
        );
        assert!(out.contains(&format!("Ran {WORD_JOINER}/test")), "{out}");
        assert!(
            out.contains(&format!(
                "Keep /tmp and never run {WORD_JOINER}/compact here"
            )),
            "{out}"
        );
        assert!(out.contains("\n\n/plan ship it\n\n---"), "{out}");
    }

    #[test]
    fn bare_slash_command_matches_only_single_command_tokens() {
        assert!(is_bare_slash_command("/usage"));
        assert!(is_bare_slash_command("  /usage\n"));
        assert!(!is_bare_slash_command("/goal finish this"));
        assert!(!is_bare_slash_command("/Users/me/file"));
        assert!(!is_bare_slash_command("plain text"));
    }
}
