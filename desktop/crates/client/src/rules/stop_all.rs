use std::collections::HashSet;

use minicode_protocol::agent::WatchedRow;
use minicode_protocol::sessions::SessionStatus;

pub const MAX_AGENT_DEPTH: usize = 3;

const OPENCODE: &str = "opencode";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StopRow<'a> {
    pub id: &'a str,
    pub row: &'a WatchedRow,
}

impl StopRow<'_> {
    fn opencode(&self) -> bool {
        self.row
            .harness
            .as_ref()
            .is_some_and(|harness| harness.as_str() == OPENCODE)
    }

    fn background_tasks(&self) -> u32 {
        self.row.background_tasks.unwrap_or(0)
    }
}

pub fn descendants_of<'a>(rows: &[StopRow<'a>], root_id: &str) -> Vec<StopRow<'a>> {
    let mut seen: HashSet<&str> = HashSet::from([root_id]);
    let mut found = Vec::new();
    let mut level = vec![root_id.to_owned()];
    for _ in 0..MAX_AGENT_DEPTH {
        if level.is_empty() {
            break;
        }
        let mut next = Vec::new();
        for parent in &level {
            let mut children: Vec<StopRow<'a>> = rows
                .iter()
                .copied()
                .filter(|row| row.row.parent_session_id.as_deref() == Some(parent.as_str()))
                .collect();
            children.sort_by(|a, b| {
                a.row
                    .created_at
                    .cmp(&b.row.created_at)
                    .then_with(|| a.id.cmp(b.id))
            });
            for child in children {
                if seen.insert(child.id) {
                    next.push(child);
                }
            }
        }
        level = next.iter().map(|row| row.id.to_owned()).collect();
        found.extend(next);
    }
    found
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StopAllWork {
    pub agents: Vec<String>,
    pub commands: Vec<String>,
    pub kept: Vec<String>,
}

#[derive(Clone, Copy, Debug)]
pub struct StopSession<'a> {
    pub harness: &'a str,
    pub background_tasks: &'a [String],
    pub background_agents: u32,
    pub busy: bool,
}

pub fn stop_all_work(session: StopSession, below: &[StopRow]) -> StopAllWork {
    let tasks = session.background_tasks;
    let kept_here: &[String] = if session.harness == OPENCODE {
        tasks
    } else {
        &[]
    };
    let stopped: &[String] = if kept_here.is_empty() { tasks } else { &[] };
    let own = (session.background_agents as usize).min(stopped.len());
    let running = below.iter().filter(|row| {
        row.row.status == SessionStatus::Running || (row.background_tasks() > 0 && !row.opencode())
    });
    let kept_below = below
        .iter()
        .filter(|row| row.background_tasks() > 0 && row.opencode());
    StopAllWork {
        agents: running
            .map(|row| row.row.title.clone())
            .chain(stopped[..own].iter().cloned())
            .collect(),
        commands: stopped[own..].to_vec(),
        kept: kept_here
            .iter()
            .cloned()
            .chain(kept_below.map(|row| format!("{}'s background work", row.row.title)))
            .collect(),
    }
}

fn names(list: &[String]) -> String {
    let mut shown: Vec<String> = list.iter().take(3).cloned().collect();
    if list.len() > 3 {
        shown.push(format!("{} more", list.len() - 3));
    }
    match shown.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => shown.concat(),
    }
}

pub fn stop_all_message(work: &StopAllWork) -> String {
    let counted = |list: &[String], noun: &str| {
        let plural = if list.len() == 1 { "" } else { "s" };
        format!("{} {noun}{plural} ({})", list.len(), names(list))
    };
    let mut stops = Vec::new();
    if !work.agents.is_empty() {
        stops.push(counted(&work.agents, "agent"));
    }
    if !work.commands.is_empty() {
        stops.push(counted(&work.commands, "background command"));
    }
    let mut lines = Vec::new();
    if !stops.is_empty() {
        lines.push(format!("This stops {}.", stops.join(" and ")));
    }
    if !work.kept.is_empty() {
        let verb = if work.kept.len() == 1 {
            "keeps"
        } else {
            "keep"
        };
        lines.push(format!(
            "OpenCode can't stop its background work, so {} {verb} running.",
            names(&work.kept)
        ));
    }
    lines.join(" ")
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposerStopScope {
    Foreground,
    IdleAll(StopAllWork),
    None,
}

impl ComposerStopScope {
    pub fn kind(&self) -> &'static str {
        match self {
            ComposerStopScope::Foreground => "foreground",
            ComposerStopScope::IdleAll(_) => "idle-all",
            ComposerStopScope::None => "none",
        }
    }
}

pub fn composer_stop_scope(session: StopSession, below: &[StopRow]) -> ComposerStopScope {
    if session.busy {
        return ComposerStopScope::Foreground;
    }
    let work = stop_all_work(session, below);
    if work.agents.len() + work.commands.len() + work.kept.len() > 0 {
        ComposerStopScope::IdleAll(work)
    } else {
        ComposerStopScope::None
    }
}
