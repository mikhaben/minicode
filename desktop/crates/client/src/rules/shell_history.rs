use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Weak};

use minicode_display::shell_intent::infer_shell_intent;
use minicode_display::tool_title::{ToolTitle, compose_tool_title};
use minicode_kernel::js_trim;
use minicode_protocol::context::HistoryClaudeShellCommandsParams;
use minicode_protocol::sessions::{Block, HostSession, ToolBlock};

use super::paths::percent_decoded;

#[derive(Clone, Debug, PartialEq, Eq)]
struct Scope {
    machine: String,
    session: String,
    provider_session: String,
}

impl Scope {
    fn of(machine: &str, host: &HostSession) -> Option<Self> {
        let provider = host.session.provider_session_id.as_deref()?;
        (host.session.harness.as_str() == "claude"
            && !host.session.id.is_empty()
            && !provider.is_empty())
        .then(|| Self {
            machine: machine.to_owned(),
            session: host.session.id.clone(),
            provider_session: provider.to_owned(),
        })
    }
}

pub struct ShellHistoryRequest {
    scope: Scope,
    generation: u64,
    revision: u64,
    pub params: HistoryClaudeShellCommandsParams,
}

impl ShellHistoryRequest {
    pub fn matches(&self, machine: &str, host: &HostSession) -> bool {
        self.revision == host.revision && Scope::of(machine, host).as_ref() == Some(&self.scope)
    }
}

struct Repaired {
    source: Weak<Block>,
    block: Arc<Block>,
}

#[derive(Default)]
pub struct ShellHistory {
    scope: Option<Scope>,
    generation: u64,
    commands: BTreeMap<String, String>,
    requested: HashSet<String>,
    repaired: HashMap<usize, Repaired>,
    unapplied: bool,
}

impl ShellHistory {
    fn synchronize(&mut self, machine: &str, host: &HostSession) {
        let scope = Scope::of(machine, host);
        if self.scope != scope {
            self.scope = scope;
            self.generation += 1;
            self.commands.clear();
            self.requested.clear();
            self.repaired.clear();
        }
    }

    pub fn request(&mut self, machine: &str, host: &HostSession) -> Option<ShellHistoryRequest> {
        self.synchronize(machine, host);
        let scope = self.scope.as_ref()?;
        if host.session.busy {
            return None;
        }
        let tool_ids: Vec<_> = host
            .session
            .blocks
            .iter()
            .filter_map(|block| placeholder(block))
            .filter_map(|tool| tool.call_id.as_ref().filter(|id| !id.is_empty()))
            .filter(|id| self.requested.insert((*id).clone()))
            .cloned()
            .collect();
        (!tool_ids.is_empty()).then(|| ShellHistoryRequest {
            scope: scope.clone(),
            generation: self.generation,
            revision: host.revision,
            params: HistoryClaudeShellCommandsParams {
                provider_session_id: scope.provider_session.clone(),
                tool_ids,
            },
        })
    }

    pub fn finish(
        &mut self,
        request: &ShellHistoryRequest,
        result: Result<BTreeMap<String, String>, ()>,
    ) -> bool {
        if self.generation != request.generation || self.scope.as_ref() != Some(&request.scope) {
            return false;
        }
        match result {
            Ok(commands) => {
                self.commands.extend(commands);
                self.unapplied = true;
                true
            }
            Err(()) => {
                for id in &request.params.tool_ids {
                    self.requested.remove(id);
                }
                false
            }
        }
    }

    pub fn is_applied(&self) -> bool {
        !self.unapplied
    }

    pub fn apply<'a>(&mut self, machine: &str, host: &'a HostSession) -> Cow<'a, HostSession> {
        self.synchronize(machine, host);
        self.unapplied = false;
        if self.scope.is_none() || self.commands.is_empty() {
            return Cow::Borrowed(host);
        }
        self.repaired
            .retain(|_, cached| cached.source.strong_count() > 0);
        let mut changed = false;
        let blocks = host
            .session
            .blocks
            .iter()
            .map(|block| {
                let key = Arc::as_ptr(block) as usize;
                if let Some(cached) = self.repaired.get(&key) {
                    changed = true;
                    return cached.block.clone();
                }
                let command = placeholder(block)
                    .and_then(|tool| tool.call_id.as_ref())
                    .and_then(|id| self.commands.get(id))
                    .map(|command| js_trim(command))
                    .filter(|command| !command.is_empty());
                let Some(command) = command else {
                    return block.clone();
                };
                let Block::Tool(mut tool) = (**block).clone() else {
                    unreachable!()
                };
                tool.title = shell_title(command);
                let repaired = Arc::new(Block::Tool(tool));
                self.repaired.insert(
                    key,
                    Repaired {
                        source: Arc::downgrade(block),
                        block: repaired.clone(),
                    },
                );
                changed = true;
                repaired
            })
            .collect();
        if changed {
            let mut enriched = host.clone();
            enriched.session.blocks = blocks;
            Cow::Owned(enriched)
        } else {
            Cow::Borrowed(host)
        }
    }
}

fn placeholder(block: &Block) -> Option<&ToolBlock> {
    match block {
        Block::Tool(tool)
            if tool.kind.as_deref() == Some("execute") && js_trim(&tool.title) == "Shell" =>
        {
            Some(tool)
        }
        _ => None,
    }
}

fn shell_title(command: &str) -> String {
    let inferred = infer_shell_intent(command);
    let path = inferred
        .as_ref()
        .and_then(|intent| intent.path.as_ref())
        .map(|path| match path.strip_prefix("file://") {
            Some(raw) => percent_decoded(raw).unwrap_or_else(|| raw.to_owned()),
            None => path.clone(),
        });
    compose_tool_title(ToolTitle {
        kind: Some("execute"),
        title: Some("Bash"),
        command: Some(command),
        path: path.as_deref(),
        query: inferred.as_ref().and_then(|intent| intent.query.as_deref()),
        ..ToolTitle::default()
    })
}
