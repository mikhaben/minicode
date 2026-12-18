use minicode_kernel::LogCause;
use std::collections::HashSet;
use std::path::PathBuf;

use async_trait::async_trait;

use super::ContextService;
use super::commands::{RESERVED_COMMANDS, skill_catalog};
use super::mentions::{expand_file_mentions, has_mention, js_space, listed_file, quoted};
use super::paths;
use minicode_display::mentions::ProjectFile;
use minicode_kernel::SessionId;
use minicode_kernel::error::BackendError;
use minicode_protocol::HarnessId;
use minicode_protocol::context::Note;
use minicode_sessions::ports::{PromptContext, PromptPreparer};

const SKILL_BODY_BYTES: usize = 256 * 1024;

const SKILL_LEAD: &str =
    "The user invoked skill(s) with /name. Follow every instruction in each skill body.";

impl ContextService {
    async fn warm_mcp(&self, ctx: &PromptContext) {
        self.mcp_watches.warm(&ctx.cwd).await;
        let Some(project) = &ctx.project_id else {
            return;
        };
        if let Ok(folder) = self.projects.project_cwd(project).await
            && folder != ctx.cwd
        {
            self.mcp_watches.warm(&folder).await;
        }
    }
}

#[async_trait]
impl PromptPreparer for ContextService {
    async fn prepare(
        &self,
        _session_id: &SessionId,
        text: &str,
        ctx: &PromptContext,
    ) -> Result<String, BackendError> {
        self.warm_mcp(ctx).await;
        let capabilities = self.harnesses.capabilities(ctx.harness);
        let raw_commands = capabilities
            .as_ref()
            .is_some_and(|capabilities| capabilities.raw_slash_commands);
        if raw_commands && is_slash_command(text) {
            return Ok(native_command_prompt(ctx.harness, text));
        }
        let cwd = ctx.cwd.to_string_lossy();
        let mut prepared = text.to_owned();
        if has_mention(text) {
            prepared = expand_file_mentions(text, &self.project_files(&cwd).await);
        }
        if has_note_mention(&prepared) {
            let notes = self.prompt_notes(&note_slugs(&prepared)).await;
            prepared = expand_notes(&prepared, &notes);
        }
        if capabilities.is_some_and(|capabilities| capabilities.native_commands) {
            return Ok(prepared);
        }
        let names = skill_invocations(&prepared);
        if names.is_empty() {
            return Ok(prepared);
        }
        let catalog = skill_catalog(&self.list_skills(&ctx.cwd).await?.skills, ctx.harness, true);
        let mut blocks = Vec::new();
        for name in names {
            let Some(skill) = catalog.iter().find(|command| command.name == name) else {
                continue;
            };
            let Some(path) = &skill.path else {
                continue;
            };
            let body = read_skill(name, path, ctx).await;
            let body = body.trim_matches(js_space);
            if !body.is_empty() {
                blocks.push(format!("## /{name}\n\n{body}"));
            }
        }
        if blocks.is_empty() {
            return Ok(prepared);
        }
        let blocks = blocks.join("\n\n");
        Ok([
            SKILL_LEAD,
            "",
            blocks.as_str(),
            "",
            "---",
            "",
            prepared.as_str(),
        ]
        .join("\n"))
    }
}

impl ContextService {
    async fn project_files(&self, cwd: &str) -> Vec<ProjectFile> {
        let Ok(files) = self.files.list(cwd).await else {
            return Vec::new();
        };
        let root = minicode_platform::fs::paths::expand_home(cwd, self.files.home());
        let root = root.to_string_lossy();
        files
            .iter()
            .map(|relative| listed_file(&root, relative))
            .collect()
    }

    async fn prompt_notes(&self, slugs: &[&str]) -> Vec<Note> {
        match self.notes.by_slugs(slugs).await {
            Ok(notes) => notes,
            Err(error) => {
                tracing::warn!(
                    error_kind = %error.cause(),
                    event = "context.prompt",
                    subsystem = "context",
                    outcome = "error",
                    "cannot read the notes a prompt names, so none expand: {error}"
                );
                Vec::new()
            }
        }
    }
}

async fn read_skill(name: &str, path: &str, ctx: &PromptContext) -> String {
    let file = PathBuf::from(path);
    let read = tokio::task::spawn_blocking(move || paths::read_regular(&file, SKILL_BODY_BYTES))
        .await
        .map_err(|error| error.to_string())
        .and_then(|read| read.map_err(|error| error.to_string()));
    let reason = match read {
        Ok(body) if body.size <= SKILL_BODY_BYTES as u64 => {
            return String::from_utf8_lossy(&body.bytes).into_owned();
        }
        Ok(body) => {
            let limit = format!(
                "skill_body_bytes={SKILL_BODY_BYTES}, asked for {}",
                body.size
            );
            tracing::warn!(
                event = "context.prompt",
                subsystem = "context",
                outcome = "limit_exceeded",
                error_kind = "limit.skill_body_bytes",
                max = SKILL_BODY_BYTES as u64,
                asked_for = body.size,
                session_id = ctx.session_id.as_ref().map(|id| id.0.as_str()),
                "cannot read skill {name} from {path}: {limit}"
            );
            return format!("Skill \"{name}\" could not be read from {path}: {limit}");
        }
        Err(error) => error,
    };
    tracing::warn!(
        event = "context.prompt",
        subsystem = "context",
        outcome = "error",
        error_kind = "skill.unreadable",
        session_id = ctx.session_id.as_ref().map(|id| id.0.as_str()),
        "cannot read skill {name} from {path}: {reason}"
    );
    format!("Skill \"{name}\" could not be read from {path}.")
}

fn has_note_mention(text: &str) -> bool {
    text.match_indices("@note/")
        .any(|(at, _)| starts_token(text, at))
}

pub(crate) fn expand_notes(text: &str, notes: &[Note]) -> String {
    let mut seen = HashSet::new();
    let picked: Vec<&Note> = note_slugs(text)
        .into_iter()
        .filter_map(|slug| notes.iter().find(|note| note.slug == slug))
        .filter(|note| seen.insert(note.id.as_str()))
        .collect();
    if picked.is_empty() {
        return text.to_owned();
    }
    let bodies: Vec<String> = picked
        .iter()
        .map(|note| {
            let title = match note.title.trim_matches(js_space) {
                "" => "Untitled",
                title => title,
            };
            format!(
                "Referenced note \"{title}\":\n\n{}",
                note.body.trim_matches(js_space)
            )
        })
        .collect();
    let mut parts = vec![text.trim_end_matches(js_space), "", "---"];
    parts.extend(bodies.iter().map(String::as_str));
    parts.join("\n")
}

fn note_slugs(text: &str) -> Vec<&str> {
    let mut slugs: Vec<&str> = Vec::new();
    for (at, _) in text.match_indices("@note/") {
        if !starts_token(text, at) || quoted(text, at) {
            continue;
        }
        let rest = &text[at + "@note/".len()..];
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        let slug = &rest[..end];
        if !slug.is_empty() && !slugs.contains(&slug) {
            slugs.push(slug);
        }
    }
    slugs
}

fn skill_invocations(text: &str) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for (at, _) in text.match_indices('/') {
        if !starts_token(text, at) || quoted(text, at) {
            continue;
        }
        let rest = &text[at + 1..];
        let token = &rest[..rest.find(js_space).unwrap_or(rest.len())];
        if skill_name(token) && !names.contains(&token) {
            names.push(token);
        }
    }
    names
}

fn skill_name(token: &str) -> bool {
    let simple = |part: &str| {
        !part.is_empty()
            && part.split('-').all(|piece| {
                !piece.is_empty()
                    && piece
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
            })
    };
    match token.split_once(':') {
        Some((namespace, name)) => simple(namespace) && simple(name),
        None => simple(token),
    }
}

fn starts_token(text: &str, at: usize) -> bool {
    text[..at].chars().next_back().is_none_or(js_space)
}

fn is_slash_command(text: &str) -> bool {
    let Some(rest) = text.trim_start_matches(js_space).strip_prefix('/') else {
        return false;
    };
    let token = &rest[..rest.find(js_space).unwrap_or(rest.len())];
    !token.is_empty() && !token.contains(['/', '\\'])
}

fn native_command_prompt(harness: HarnessId, text: &str) -> String {
    let body = text.trim_start_matches(js_space);
    let space = &text[..text.len() - body.len()];
    let Some(rest) = body.strip_prefix('/') else {
        return text.to_owned();
    };
    let end = rest.find(js_space).unwrap_or(rest.len());
    let (name, after) = rest.split_at(end);
    let unescaped = name
        .strip_prefix(harness.as_str())
        .and_then(|name| name.strip_prefix(':'))
        .filter(|name| RESERVED_COMMANDS.contains(name));
    match unescaped {
        Some(name) => format!("{space}/{name}{after}"),
        None => text.to_owned(),
    }
}
