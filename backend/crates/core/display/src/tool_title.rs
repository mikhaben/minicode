use minicode_kernel::js_trim;
use minicode_protocol::sessions::PreviewKind;

use crate::paths::display_path;
use crate::shell_intent::{
    at_word_boundary, format_shell_intent, infer_shell_intent, rewrite_readable_title,
    skip_js_space, strip_prefix_ascii_ci, strip_word_ci, unwrap_shell_command,
};

fn kind_key(kind: Option<&str>) -> String {
    js_trim(kind.unwrap_or("")).to_lowercase()
}

fn starts_with_any_word(title: Option<&str>, words: &[&str]) -> bool {
    let title = js_trim(title.unwrap_or(""));
    words
        .iter()
        .any(|word| strip_word_ci(title, word).is_some())
}

fn classify(kind: Option<&str>, title: Option<&str>, keys: &[&str], title_words: &[&str]) -> bool {
    let key = kind_key(kind);
    if keys.contains(&key.as_str()) {
        return true;
    }
    if !key.is_empty() && key != "other" {
        return false;
    }
    starts_with_any_word(title, title_words)
}

pub fn is_edit_tool(kind: Option<&str>, title: Option<&str>, preview: Option<PreviewKind>) -> bool {
    preview == Some(PreviewKind::Write)
        || classify(
            kind,
            title,
            &["edit", "write", "delete", "move"],
            &["edit", "write", "delete", "update"],
        )
}

pub fn is_read_tool(kind: Option<&str>, title: Option<&str>, preview: Option<PreviewKind>) -> bool {
    preview == Some(PreviewKind::Read) || classify(kind, title, &["read"], &["read"])
}

pub fn is_search_tool(
    kind: Option<&str>,
    title: Option<&str>,
    preview: Option<PreviewKind>,
) -> bool {
    preview == Some(PreviewKind::Search)
        || classify(
            kind,
            title,
            &["search"],
            &["find", "search", "grep", "glob"],
        )
}

pub fn is_execute_tool(kind: Option<&str>, title: Option<&str>) -> bool {
    classify(
        kind,
        title,
        &["execute", "shell", "bash"],
        &["bash", "shell", "run", "running"],
    )
}

pub fn is_skill_tool(kind: Option<&str>, title: Option<&str>) -> bool {
    classify(kind, title, &["skill", "skills"], &["skill"])
}

pub fn is_agent_tool(kind: Option<&str>, title: Option<&str>) -> bool {
    classify(
        kind,
        title,
        &["agent", "task", "subagent"],
        &["agent", "task", "subagent"],
    )
}

const WEAK_TOOL_TITLES: [&str; 37] = [
    "tool",
    "shell",
    "bash",
    "execute",
    "command",
    "skill",
    "read",
    "edit",
    "search",
    "find",
    "grep",
    "glob",
    "fetch",
    "other",
    "write",
    "delete",
    "move",
    "think",
    "run",
    "list",
    "working",
    "reading",
    "editing",
    "searching",
    "writing",
    "running",
    "listing",
    "fetching",
    "thinking",
    "deleting",
    "moving",
    "read file",
    "edit file",
    "write file",
    "run command",
    "ran command",
    "unnamed",
];

pub fn is_weak_tool_title(value: &str) -> bool {
    let value = js_trim(value);
    if let Some(rest) = strip_prefix_ascii_ci(value, "mcp:") {
        return skip_js_space(rest).eq_ignore_ascii_case("tool");
    }
    WEAK_TOOL_TITLES
        .iter()
        .any(|weak| value.eq_ignore_ascii_case(weak))
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ToolTitle<'a> {
    pub kind: Option<&'a str>,
    pub title: Option<&'a str>,
    pub path: Option<&'a str>,
    pub query: Option<&'a str>,
    pub command: Option<&'a str>,
    pub skill: Option<&'a str>,
    pub preview_kind: Option<PreviewKind>,
    pub cwd: Option<&'a str>,
}

fn given(value: Option<&str>) -> Option<&str> {
    value.map(js_trim).filter(|value| !value.is_empty())
}

fn strip_leading_words<'a>(title: &'a str, words: &[&str]) -> Option<&'a str> {
    words
        .iter()
        .find_map(|word| strip_word_ci(title, word))
        .map(skip_js_space)
}

fn first_line(value: &str) -> &str {
    js_trim(value.split('\n').next().unwrap_or(""))
}

fn strip_execute_prefix(title: &str) -> &str {
    let stripped = ["bash", "shell", "execute"].iter().find_map(|word| {
        let rest = skip_js_space(strip_prefix_ascii_ci(title, word)?);
        let rest = rest.strip_prefix([':', '-'])?;
        let after = skip_js_space(rest);
        (after.len() < rest.len()).then_some(after)
    });
    js_trim(stripped.unwrap_or(title))
}

fn format_skill_name(value: Option<&str>) -> Option<String> {
    let text = js_trim(value.unwrap_or("")).trim_start_matches('/');
    (!text.is_empty()).then(|| format!("/{text}"))
}

fn names_another_action(title: &str) -> bool {
    ["list", "write", "edit", "run", "delete", "move", "fetch"]
        .iter()
        .any(|word| {
            strip_prefix_ascii_ci(title, word).is_some_and(|rest| {
                let after = skip_js_space(rest);
                after.len() < rest.len() && !after.is_empty()
            })
        })
}

fn read_rest(title: &str) -> &str {
    let forms = ["reading file", "reading", "read file", "read"];
    forms
        .iter()
        .find_map(|form| {
            let (verb, file) = form.split_once(' ').unwrap_or((form, ""));
            let rest = strip_prefix_ascii_ci(title, verb)?;
            let rest = if file.is_empty() {
                rest
            } else {
                let spaced = skip_js_space(rest);
                if spaced.len() == rest.len() {
                    return None;
                }
                strip_prefix_ascii_ci(spaced, file)?
            };
            at_word_boundary(rest).then(|| skip_js_space(rest))
        })
        .unwrap_or(title)
}

fn search_rest(title: &str) -> &str {
    ["find", "search", "grep", "glob"]
        .iter()
        .find_map(|verb| {
            let rest = strip_prefix_ascii_ci(title, verb)?;
            [strip_prefix_ascii_ci(rest, "ing"), Some(rest)]
                .into_iter()
                .flatten()
                .find(|rest| at_word_boundary(rest))
                .map(skip_js_space)
        })
        .unwrap_or(title)
}

pub fn compose_tool_title(opts: ToolTitle) -> String {
    let kind = kind_key(opts.kind);
    let kind = Some(kind.as_str());
    let title = js_trim(opts.title.unwrap_or(""));
    let path = given(opts.path);
    let query = given(opts.query);
    let preview_kind = opts.preview_kind;
    let command = given(opts.command);
    let skill = format_skill_name(opts.skill);

    if is_agent_tool(kind, Some(title)) {
        let rest =
            js_trim(strip_leading_words(title, &["agent", "task", "subagent"]).unwrap_or(title));
        if !rest.is_empty() && !is_weak_tool_title(rest) {
            return rest.to_owned();
        }
        return "Subagent".into();
    }

    if is_skill_tool(kind, Some(title))
        || (skill.is_some()
            && !is_execute_tool(kind, Some(title))
            && !is_read_tool(kind, Some(title), None)
            && !is_search_tool(kind, Some(title), None)
            && !is_edit_tool(kind, Some(title), None))
    {
        if let Some(skill) = skill {
            return format!("Skill {skill}");
        }
        let rest = js_trim(strip_leading_words(title, &["skill"]).unwrap_or(title));
        if !rest.is_empty() && !is_weak_tool_title(rest) {
            let name = format_skill_name(Some(rest)).unwrap_or_else(|| rest.to_owned());
            return format!("Skill {name}");
        }
        return "Skill".into();
    }

    if preview_kind == Some(PreviewKind::Shell) || is_execute_tool(kind, Some(title)) {
        if let Some(rewritten) = rewrite_readable_title(title, path, query) {
            return rewritten;
        }
        let script = unwrap_shell_command(command.unwrap_or_else(|| strip_execute_prefix(title)));
        if let Some(inferred) = infer_shell_intent(&script) {
            let inferred_path = path.map(str::to_owned).or_else(|| {
                inferred
                    .path
                    .as_deref()
                    .map(|found| display_path(found, opts.cwd).to_owned())
            });
            if let Some(readable) = format_shell_intent(&inferred, inferred_path.as_deref(), query)
            {
                return readable;
            }
        }
        let rest = first_line(&script);
        if command.is_some() {
            return rest.to_owned();
        }
        if !rest.is_empty() && !is_weak_tool_title(rest) {
            return rest.to_owned();
        }
        if !title.is_empty() && !is_weak_tool_title(title) {
            return title.to_owned();
        }
        return "Shell".into();
    }

    if path.is_none() && names_another_action(title) {
        return title.to_owned();
    }

    if preview_kind == Some(PreviewKind::Read) || is_read_tool(kind, Some(title), None) {
        if let Some(path) = path {
            return format!("Read {path}");
        }
        let rest = js_trim(read_rest(title));
        if !rest.is_empty() && !is_weak_tool_title(rest) {
            return format!("Read {rest}");
        }
        return "Read".into();
    }

    if preview_kind == Some(PreviewKind::Search) || is_search_tool(kind, Some(title), None) {
        let query = query.unwrap_or_else(|| js_trim(search_rest(title)));
        if !query.is_empty() && !is_weak_tool_title(query) {
            return format!("Find {query}");
        }
        return "Find".into();
    }

    title.to_owned()
}
