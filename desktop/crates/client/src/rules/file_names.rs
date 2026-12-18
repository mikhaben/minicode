use serde::{Deserialize, Serialize};

use super::paths::{
    has_url_scheme, home_dir_from_cwd, is_extensionless_file_name, join_path, looks_like_file_path,
    parent_path, percent_decoded, remote_root, trim_slash,
};
use minicode_kernel::{js_space, js_trim};

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum NameIssueKind {
    Empty,
    Slash,
    Exists,
    Invalid,
    Whitespace,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct NameIssue {
    pub kind: NameIssueKind,
    pub name: String,
    pub severity: Severity,
}

const MAX_NAME_UNITS: usize = 255;

pub fn well_formed_file_name(raw: &str) -> String {
    raw.trim_matches('\t')
        .trim_end_matches(['/', '\\'])
        .to_owned()
}

pub fn path_segments(name: &str) -> Vec<String> {
    well_formed_file_name(name)
        .split(['/', '\\'])
        .filter(|segment| !segment.is_empty())
        .map(str::to_owned)
        .collect()
}

fn blank(name: &str) -> bool {
    !name.is_empty() && name.chars().all(js_space)
}

fn is_valid_basename(name: &str) -> bool {
    !(name.is_empty()
        || blank(name)
        || name.contains(['/', '\\'])
        || name == "."
        || name == ".."
        || name.encode_utf16().count() > MAX_NAME_UNITS)
}

pub fn validate_file_name(raw: &str, siblings: &[String]) -> Option<NameIssue> {
    let name = well_formed_file_name(raw);
    let issue = |kind, severity| {
        Some(NameIssue {
            kind,
            name: name.clone(),
            severity,
        })
    };
    if name.is_empty() || blank(&name) {
        return issue(NameIssueKind::Empty, Severity::Error);
    }
    if name.starts_with(['/', '\\']) {
        return issue(NameIssueKind::Slash, Severity::Error);
    }
    let lower = name.to_lowercase();
    if siblings
        .iter()
        .any(|sibling| sibling.to_lowercase() == lower)
    {
        return issue(NameIssueKind::Exists, Severity::Error);
    }
    let segments = path_segments(&name);
    if segments.iter().any(|segment| !is_valid_basename(segment)) {
        return issue(NameIssueKind::Invalid, Severity::Error);
    }
    if segments
        .iter()
        .any(|segment| segment.starts_with(js_space) || segment.ends_with(js_space))
    {
        return issue(NameIssueKind::Whitespace, Severity::Warning);
    }
    None
}

pub fn leaf_name(raw: &str) -> String {
    path_segments(raw).pop().unwrap_or_default()
}

pub fn dirs_touched_by_create(parent: &str, name: &str) -> Vec<String> {
    let segments = path_segments(name);
    let mut out = vec![parent.to_owned()];
    let mut current = parent.to_owned();
    for segment in segments.iter().take(segments.len().saturating_sub(1)) {
        current = join_path(&current, segment);
        out.push(current.clone());
    }
    out
}

pub fn dirs_touched_by_move(from: &str, to: &str) -> Vec<String> {
    let from_parent = parent_path(from);
    let to_parent = parent_path(to);
    if from_parent == to_parent {
        vec![from_parent.to_owned()]
    } else {
        vec![from_parent.to_owned(), to_parent.to_owned()]
    }
}

const MAX_INLINE_UNITS: usize = 240;

fn strip_location(text: &str) -> &str {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    for (index, _) in text.match_indices([':', '#']) {
        let suffix = &text[index..];
        let matched = if let Some(rest) = suffix.strip_prefix(':') {
            match rest.split_once(':') {
                Some((line, column)) => digits(line) && digits(column),
                None => digits(rest),
            }
        } else if let Some(rest) = suffix.strip_prefix("#L") {
            match rest.split_once("-L") {
                Some((line, end)) => digits(line) && digits(end),
                None => digits(rest),
            }
        } else {
            false
        };
        if matched {
            return &text[..index];
        }
    }
    text
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '%' | '@' | '+' | '(' | ')' | '.' | '-')
}

pub fn inline_file_name(value: &str) -> Option<&str> {
    let text = js_trim(value);
    if text.is_empty()
        || text.encode_utf16().count() > MAX_INLINE_UNITS
        || text.chars().any(js_space)
    {
        return None;
    }
    let file_name = strip_location(text)
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())?;
    if !file_name.chars().all(is_name_char) {
        return None;
    }
    if is_extensionless_file_name(file_name) {
        return Some(file_name);
    }
    let (_, extension) = file_name.rsplit_once('.')?;
    let mut chars = extension.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && extension.len() <= 12
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-'));
    valid.then_some(file_name)
}

const MAX_MENTION_UNITS: usize = 120;

fn is_control(c: char) -> bool {
    matches!(u32::from(c), 0..=0x1f | 0x7f..=0x9f)
}

fn is_mentionable_path(path: &str) -> bool {
    if path.is_empty() || path.encode_utf16().count() > MAX_MENTION_UNITS || path.starts_with('/') {
        return false;
    }
    if path
        .chars()
        .any(|c| js_space(c) || c == '@' || is_control(c))
    {
        return false;
    }
    path.split('/')
        .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub fn format_editor_selection_reference(path: &str, start_line: u32, end_line: u32) -> String {
    let normalized = path.replace('\\', "/");
    let file = if is_mentionable_path(&normalized) {
        format!("@{normalized}")
    } else {
        format!("`{}`", normalized.replace(['`', '\r', '\n'], "'"))
    };
    let lines = if start_line == end_line {
        format!("line {start_line}")
    } else {
        format!("lines {start_line}-{end_line}")
    };
    format!("{file} ({lines})")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct FileNavigation {
    pub line: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FileReference {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub navigation: Option<FileNavigation>,
}

const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

fn safe_number(text: &str) -> Option<u64> {
    text.parse::<u64>()
        .ok()
        .filter(|value| *value <= MAX_SAFE_INTEGER)
}

fn is_line_anchor(anchor: &str) -> bool {
    anchor
        .strip_prefix('L')
        .is_some_and(|rest| match rest.split_once("-L") {
            Some((line, end)) => digits(line) && digits(end),
            None => digits(rest),
        })
}

fn split_location(value: &str) -> (&str, Option<(&str, Option<&str>)>) {
    for (index, _) in value.match_indices([':', '#']) {
        let suffix = &value[index..];
        if let Some(rest) = suffix.strip_prefix(':') {
            match rest.split_once(':') {
                Some((line, column)) if digits(line) && digits(column) => {
                    return (&value[..index], Some((line, Some(column))));
                }
                None if digits(rest) => return (&value[..index], Some((rest, None))),
                _ => {}
            }
        } else if let Some(rest) = suffix.strip_prefix('#')
            && is_line_anchor(rest)
        {
            let line = rest[1..]
                .split_once("-L")
                .map_or(&rest[1..], |(line, _)| line);
            return (&value[..index], Some((line, None)));
        }
    }
    (value, None)
}

pub fn resolve_workspace_file_reference(
    href: &str,
    cwd: Option<&str>,
    home: Option<&str>,
) -> Option<FileReference> {
    let mut value = js_trim(href);
    if value.is_empty() {
        return None;
    }
    if let Some(hash) = value.find('#').filter(|hash| *hash > 0)
        && !is_line_anchor(&value[hash + 1..])
    {
        value = &value[..hash];
    }
    let (rest, location) = split_location(value);
    let navigation = location.and_then(|(line, column)| {
        let line = safe_number(line).filter(|line| *line > 0)?;
        Some(FileNavigation {
            line,
            column: column.and_then(safe_number).filter(|column| *column > 0),
        })
    });
    let mut value = rest.to_owned();
    if let Some(after) = value.strip_prefix("file://") {
        value = after.to_owned();
        if value.starts_with("localhost/") {
            value = value["localhost".len()..].to_owned();
        }
    }
    if let Some(decoded) = percent_decoded(&value) {
        value = decoded;
    }
    let cwd = cwd.filter(|cwd| !cwd.is_empty());
    let remote = cwd.and_then(remote_root);
    let found = |path: String| Some(FileReference { path, navigation });
    if remote.is_some_and(|root| value.starts_with(root)) {
        return found(value);
    }
    if value.starts_with(['/', '\\']) && value[1..].starts_with(['/', '\\']) {
        return None;
    }
    if value == "~" || value.starts_with("~/") {
        let home = match remote {
            Some(_) => cwd.and_then(home_dir_from_cwd),
            None => home
                .map(|home| trim_slash(home).to_owned())
                .or_else(|| cwd.and_then(home_dir_from_cwd)),
        }?;
        value = if value == "~" {
            home
        } else {
            join_path(&home, &value[2..])
        };
    }
    if remote.is_some_and(|root| value.starts_with(root)) {
        return found(value);
    }
    if has_url_scheme(&value)
        || value.is_empty()
        || value == "."
        || value.starts_with(['#', '?'])
        || value.contains("://")
        || !looks_like_file_path(&value)
    {
        return None;
    }
    if let Some(absolute) = value.strip_prefix('/') {
        return found(match remote {
            Some(root) => format!("{root}{}", absolute.trim_start_matches('/')),
            None => value,
        });
    }
    match cwd {
        Some(cwd) if cwd != "~" => found(join_path(cwd, &value)),
        _ => None,
    }
}

fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

pub fn workspace_file_href(reference: &FileReference) -> String {
    let path = if reference.path.starts_with('/') {
        reference.path.clone()
    } else {
        format!("/{}", reference.path)
    };
    let mut href = path
        .split('/')
        .map(encode_uri_component)
        .collect::<Vec<_>>()
        .join("/");
    if let Some(rest) = href.strip_prefix("//") {
        href = format!("/%2F{rest}");
    }
    if let Some(navigation) = reference.navigation {
        href.push_str(&format!(":{}", navigation.line));
        if let Some(column) = navigation.column {
            href.push_str(&format!(":{column}"));
        }
    }
    href
}
