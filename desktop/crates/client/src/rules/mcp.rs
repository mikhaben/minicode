use std::collections::{HashMap, HashSet};
use std::ops::Range;

use minicode_protocol::context::{McpConnection, McpHealthState, McpServer, McpServers};

use super::accounts::harness_title_text;
use super::collation::locale_compare;
use minicode_kernel::js_trim;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum McpStatusTone {
    Ok,
    Attention,
    Failed,
    Neutral,
}

impl McpStatusTone {
    pub fn as_str(self) -> &'static str {
        match self {
            McpStatusTone::Ok => "ok",
            McpStatusTone::Attention => "attention",
            McpStatusTone::Failed => "failed",
            McpStatusTone::Neutral => "neutral",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerStatus {
    pub label: &'static str,
    pub tone: McpStatusTone,
    pub detail: Option<String>,
}

pub fn mcp_health_label(state: McpHealthState) -> &'static str {
    match state {
        McpHealthState::Connected => "Connected",
        McpHealthState::NeedsAuth => "Needs sign-in",
        McpHealthState::Failed => "Failed",
        McpHealthState::Pending => "Needs approval",
        McpHealthState::Disabled => "Disabled",
        McpHealthState::NotConfigured => "Not configured",
        McpHealthState::Unknown => "Unknown",
    }
}

fn health_tone(state: McpHealthState) -> McpStatusTone {
    match state {
        McpHealthState::Connected => McpStatusTone::Ok,
        McpHealthState::NeedsAuth | McpHealthState::Pending | McpHealthState::NotConfigured => {
            McpStatusTone::Attention
        }
        McpHealthState::Failed => McpStatusTone::Failed,
        McpHealthState::Disabled | McpHealthState::Unknown => McpStatusTone::Neutral,
    }
}

pub fn mcp_health_reason(status: &str) -> Option<&str> {
    status.split_once(" — ").map(|(_, reason)| reason)
}

fn js_line_break(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn tail_after<'s>(status: &'s str, lead: &str, closing: Option<char>) -> Option<&'s str> {
    let lower = status.to_ascii_lowercase();
    lower.match_indices(lead).find_map(|(at, _)| {
        let rest = &status[at + lead.len()..];
        let inner = match closing {
            Some(close) => rest.strip_suffix(close)?,
            None => rest,
        };
        (!inner.is_empty() && !inner.contains(js_line_break)).then_some(inner)
    })
}

pub fn mcp_health_detail(status: &str) -> Option<&str> {
    if let Some(reason) = mcp_health_reason(status) {
        return Some(reason);
    }
    if let Some((_, words)) = status.split_once(" · ") {
        return Some(words);
    }
    tail_after(status, "pending approval (", Some(')'))
        .or_else(|| tail_after(status, "disabled ", None))
}

pub fn mcp_server_status(server: &McpServer, listing: &McpServers) -> McpServerStatus {
    if !server.connection.enabled {
        return McpServerStatus {
            label: "Disabled",
            tone: McpStatusTone::Neutral,
            detail: None,
        };
    }
    if let Some(health) = &server.health {
        let detail = if health.state == McpHealthState::Unknown {
            Some(health.status.as_str())
        } else {
            mcp_health_detail(&health.status)
        };
        return McpServerStatus {
            label: mcp_health_label(health.state),
            tone: health_tone(health.state),
            detail: detail
                .filter(|detail| !detail.is_empty())
                .map(str::to_owned),
        };
    }
    let label = if server.connection.provider.as_str() != "claude" {
        "Enabled"
    } else if listing.checked_at.is_none() && listing.health_error.is_none() {
        "Checking"
    } else {
        mcp_health_label(McpHealthState::Unknown)
    };
    McpServerStatus {
        label,
        tone: McpStatusTone::Neutral,
        detail: None,
    }
}

pub fn is_project_mcp(server: &McpConnection) -> bool {
    server.scope == "project" || server.scope == "local"
}

pub fn mcp_server_key(server: &McpConnection) -> String {
    format!(
        "{}\n{}\n{}\n{}",
        server.provider, server.scope, server.config_path, server.name
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpTag {
    pub server: McpConnection,
    pub token: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpTagPart {
    pub range: Range<usize>,
    pub tag: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum McpAvailability {
    Available,
    Authentication,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpPickerRow {
    pub server: McpConnection,
    pub availability: McpAvailability,
    pub detail: &'static str,
}

pub fn same_mcp_server(a: &McpConnection, b: &McpConnection) -> bool {
    a.provider == b.provider
        && a.name == b.name
        && a.scope == b.scope
        && a.config_path == b.config_path
}

pub fn new_mcp_tag(server: &McpConnection, existing: &[McpTag]) -> McpTag {
    let used: HashSet<&str> = existing.iter().map(|tag| tag.token.as_str()).collect();
    let candidates = [
        format!("@mcp/{}", server.name),
        format!("@mcp/{}/{}", server.provider, server.name),
        format!("@mcp/{}/{}/{}", server.provider, server.scope, server.name),
    ];
    let token = candidates
        .iter()
        .find(|candidate| !used.contains(candidate.as_str()))
        .cloned()
        .unwrap_or_else(|| {
            let mut suffix = 2;
            while used.contains(format!("{}-{suffix}", candidates[2]).as_str()) {
                suffix += 1;
            }
            format!("{}-{suffix}", candidates[2])
        });
    McpTag {
        server: server.clone(),
        token,
    }
}

fn opens_tag(before: Option<char>) -> bool {
    before.is_none_or(|c| c.is_whitespace() || matches!(c, '(' | '[' | '{'))
}

fn closes_tag(after: Option<char>) -> bool {
    after.is_none_or(|c| {
        c.is_whitespace() || matches!(c, ')' | ']' | '}' | '.' | '!' | '?' | ';' | ',')
    })
}

fn whole_word_at(text: &str, token: &str, from: usize) -> Option<usize> {
    let mut search = from;
    while let Some(offset) = text.get(search..)?.find(token) {
        let start = search + offset;
        let end = start + token.len();
        if opens_tag(text[..start].chars().next_back()) && closes_tag(text[end..].chars().next()) {
            return Some(start);
        }
        search = start + text[start..].chars().next().map_or(1, char::len_utf8);
    }
    None
}

pub fn mcp_tag_parts(text: &str, tags: &[McpTag]) -> Vec<McpTagPart> {
    if text.is_empty() {
        return Vec::new();
    }
    let mut parts = Vec::new();
    let mut cursor = 0;
    while cursor < text.len() {
        let mut hit: Option<(usize, usize)> = None;
        for (index, tag) in tags.iter().enumerate() {
            let Some(start) = whole_word_at(text, &tag.token, cursor) else {
                continue;
            };
            let better = hit.is_none_or(|(best, best_index)| {
                start < best || (start == best && tag.token.len() > tags[best_index].token.len())
            });
            if better {
                hit = Some((start, index));
            }
        }
        let Some((start, index)) = hit else {
            break;
        };
        if start > cursor {
            parts.push(McpTagPart {
                range: cursor..start,
                tag: None,
            });
        }
        let end = start + tags[index].token.len();
        parts.push(McpTagPart {
            range: start..end,
            tag: Some(index),
        });
        cursor = end;
    }
    if cursor < text.len() {
        parts.push(McpTagPart {
            range: cursor..text.len(),
            tag: None,
        });
    }
    parts
}

pub fn tagged_mcp_servers(text: &str, tags: &[McpTag]) -> Vec<McpConnection> {
    let present: HashSet<&str> = mcp_tag_parts(text, tags)
        .into_iter()
        .filter_map(|part| part.tag.map(|index| tags[index].token.as_str()))
        .collect();
    tags.iter()
        .filter(|tag| present.contains(tag.token.as_str()))
        .map(|tag| tag.server.clone())
        .collect()
}

pub fn mcp_context_text(servers: &[McpConnection], text: &str) -> String {
    if servers.is_empty() {
        return text.to_owned();
    }
    let names = servers
        .iter()
        .map(|server| {
            let name = serde_json::to_string(&server.name).unwrap_or_else(|_| server.name.clone());
            format!("{name} ({})", server.provider)
        })
        .collect::<Vec<_>>()
        .join(", ");
    let plural = if servers.len() == 1 { "" } else { "s" };
    format!(
        "MCP context: Use the configured server{plural} {names} when relevant to this request.\n\n{text}"
    )
}

fn unusable(state: McpHealthState) -> bool {
    matches!(
        state,
        McpHealthState::Failed
            | McpHealthState::Pending
            | McpHealthState::Disabled
            | McpHealthState::NotConfigured
    )
}

pub fn claude_mcp_health(servers: &[McpServer]) -> HashMap<String, McpHealthState> {
    servers
        .iter()
        .filter(|server| server.connection.provider.as_str() == "claude")
        .filter_map(|server| {
            server
                .health
                .as_ref()
                .map(|health| (server.connection.name.clone(), health.state))
        })
        .collect()
}

pub fn mcp_picker_servers(
    connections: &[McpConnection],
    harness: &str,
    claude_health: &HashMap<String, McpHealthState>,
    query: &str,
) -> Vec<McpPickerRow> {
    let search = js_trim(query).to_lowercase();
    let mut rows: Vec<McpPickerRow> = connections
        .iter()
        .filter(|server| {
            format!(
                "{} {} {}",
                server.name,
                harness_title_text(server.provider.as_str()),
                server.scope
            )
            .to_lowercase()
            .contains(&search)
        })
        .map(|server| {
            let health = (server.provider.as_str() == "claude")
                .then(|| claude_health.get(&server.name).copied())
                .flatten();
            let matches = server.provider.as_str() == harness;
            let disabled = !server.enabled;
            let authentication = matches && health == Some(McpHealthState::NeedsAuth);
            let blocked = matches && health.is_some_and(unusable);
            let availability = if !matches || disabled || blocked {
                McpAvailability::Unavailable
            } else if authentication {
                McpAvailability::Authentication
            } else {
                McpAvailability::Available
            };
            let detail = match health {
                _ if !matches => "Different provider",
                _ if disabled => "Disabled in provider configuration",
                Some(state) if blocked || authentication => mcp_health_label(state),
                _ => "Configured for this provider",
            };
            McpPickerRow {
                server: server.clone(),
                availability,
                detail,
            }
        })
        .collect();
    rows.sort_by(|a, b| {
        a.availability
            .cmp(&b.availability)
            .then_with(|| locale_compare(&a.server.name, &b.server.name))
            .then_with(|| locale_compare(a.server.provider.as_str(), b.server.provider.as_str()))
    });
    rows
}
