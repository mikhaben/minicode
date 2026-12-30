use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use futures::FutureExt;
use futures::future::{BoxFuture, Shared};

use super::HarnessCommands;
use minicode_harness::api::NativeCommand;
use minicode_kernel::error::BackendError;
use minicode_protocol::HarnessId;
use minicode_protocol::context::{Command, CommandKind, Skill};

const APP_COMMANDS: [(&str, &str); 4] = [
    (
        "add-to-folder",
        "Place this session in an existing or new sidebar folder.",
    ),
    ("mcp", "Find an MCP server for this message."),
    ("draft", "Save this message without starting the agent."),
    (
        "compact",
        "Summarize older conversation context to free space.",
    ),
];

type Probe = Shared<BoxFuture<'static, Result<Vec<NativeCommand>, BackendError>>>;

#[derive(Clone, Default)]
pub(crate) struct CommandProbes {
    running: Arc<Mutex<HashMap<(HarnessId, PathBuf), Probe>>>,
}

impl CommandProbes {
    pub(crate) async fn discover(
        &self,
        harnesses: &Arc<dyn HarnessCommands>,
        id: HarnessId,
        cwd: &Path,
    ) -> Result<Vec<NativeCommand>, BackendError> {
        let probe = {
            let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
            let key = (id, cwd.to_owned());
            running
                .entry(key.clone())
                .or_insert_with(|| {
                    let harnesses = Arc::clone(harnesses);
                    let running = Arc::clone(&self.running);
                    async move {
                        let found = harnesses.discover(key.0, &key.1).await;
                        running
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .remove(&key);
                        found
                    }
                    .boxed()
                    .shared()
                })
                .clone()
        };
        probe.await
    }
}

const MINICODE: &str = "minicode";

pub(crate) const RESERVED_COMMANDS: [&str; 2] = ["compact", "add-to-folder"];

pub(crate) fn skill_catalog(skills: &[Skill], harness: HarnessId, others: bool) -> Vec<Command> {
    let mut names = HashSet::new();
    let own = skills
        .iter()
        .filter(|skill| skill.harnesses.contains(&harness));
    let rest = skills
        .iter()
        .filter(|skill| others && !skill.harnesses.contains(&harness));
    own.chain(rest)
        .map(|skill| file_command(skill, harness))
        .filter(|command| !command.name.is_empty() && names.insert(command.name.clone()))
        .collect()
}

pub(crate) fn list_commands(
    harness: HarnessId,
    native: Option<Vec<NativeCommand>>,
    catalog: Vec<Command>,
) -> Vec<Command> {
    let mut commands: Vec<Command> = APP_COMMANDS
        .iter()
        .map(|(name, description)| app(name, description))
        .collect();
    let files: Vec<Command> = catalog
        .into_iter()
        .filter(|command| !APP_COMMANDS.iter().any(|(name, _)| *name == command.name))
        .collect();
    let file_names: HashSet<&str> = files.iter().map(|command| command.name.as_str()).collect();
    if let Some(native) = native {
        let mut seen = HashSet::new();
        commands.extend(
            native
                .into_iter()
                .filter(|command| {
                    !command.name.is_empty()
                        && !file_names.contains(command.name.as_str())
                        && seen.insert(command.name.clone())
                })
                .map(|command| native_command(harness, command)),
        );
    }
    commands.extend(files);
    commands
}

fn native_invocation(harness: HarnessId, name: &str) -> String {
    if RESERVED_COMMANDS.contains(&name) {
        format!("{}:{name}", harness.as_str())
    } else {
        name.to_owned()
    }
}

fn native_command(harness: HarnessId, command: NativeCommand) -> Command {
    Command {
        invocation: native_invocation(harness, &command.name),
        name: command.name,
        description: command.description.unwrap_or_default(),
        source: harness.as_str().to_owned(),
        kind: CommandKind::Native,
        path: None,
        scope: None,
        input_hint: command.hint,
    }
}

fn file_command(skill: &Skill, harness: HarnessId) -> Command {
    Command {
        name: skill.name.clone(),
        description: skill.description.clone(),
        invocation: skill.name.clone(),
        source: harness.as_str().to_owned(),
        kind: CommandKind::File,
        path: Some(skill.path.clone()),
        scope: Some(skill.scope),
        input_hint: None,
    }
}

fn app(name: &str, description: &str) -> Command {
    Command {
        name: name.to_owned(),
        description: description.to_owned(),
        invocation: name.to_owned(),
        source: MINICODE.to_owned(),
        kind: CommandKind::App,
        path: None,
        scope: None,
        input_hint: None,
    }
}

#[cfg(test)]
mod tests {
    use minicode_protocol::context::SkillScope;

    use super::*;

    fn file_skill(name: &str) -> Command {
        Command {
            name: name.to_owned(),
            description: format!("{name} skill"),
            invocation: name.to_owned(),
            source: "antigravity".to_owned(),
            kind: CommandKind::File,
            path: Some(format!("/skills/{name}/SKILL.md")),
            scope: Some(SkillScope::User),
            input_hint: None,
        }
    }

    fn native(name: &str) -> NativeCommand {
        NativeCommand {
            name: name.to_owned(),
            description: Some(format!("{name} command")),
            hint: None,
        }
    }

    #[test]
    fn merged_native_commands_omit_duplicates_of_file_skills() {
        let listed = list_commands(
            HarnessId::new("antigravity"),
            Some(vec![
                native("goal"),
                native("usage"),
                native("commit"),
                native("goal"),
            ]),
            vec![file_skill("commit"), file_skill("compact")],
        );
        let summary: Vec<(&str, CommandKind)> = listed
            .iter()
            .map(|command| (command.name.as_str(), command.kind))
            .collect();
        assert_eq!(
            summary,
            [
                ("add-to-folder", CommandKind::App),
                ("mcp", CommandKind::App),
                ("draft", CommandKind::App),
                ("compact", CommandKind::App),
                ("goal", CommandKind::Native),
                ("usage", CommandKind::Native),
                ("commit", CommandKind::File),
            ]
        );
    }
}
