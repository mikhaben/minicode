use gpui::{App, Global, Task};
use minicode_app_client::rules::editor_preflight::{BlockerKind, collect_editor_blockers};
use minicode_app_client::rules::workspace_tabs::FilePaneTab;
use minicode_connection::minicode_protocol::worktrees::{
    EditorBlocker, EditorBlockerKind, EditorPreflight, EditorPreflightParams, EditorPreflightResult,
};

use crate::machine::Machine;
use crate::scope::host_path;
use minicode_connection::machines::MachineId;

type OpenFiles = Box<dyn Fn(&App) -> Option<Vec<FilePaneTab>>>;

#[derive(Default)]
struct WindowTabs(Vec<OpenFiles>);

impl Global for WindowTabs {}

pub fn add_window(open_files: impl Fn(&App) -> Option<Vec<FilePaneTab>> + 'static, cx: &mut App) {
    cx.default_global::<WindowTabs>()
        .0
        .push(Box::new(open_files));
}

fn open_files(cx: &mut App) -> Vec<FilePaneTab> {
    let Some(windows) = cx.try_global::<WindowTabs>() else {
        return Vec::new();
    };
    let shown = windows
        .0
        .iter()
        .map(|window| window(cx))
        .collect::<Vec<_>>();
    let mut closed = shown.iter().map(Option::is_none);
    cx.global_mut::<WindowTabs>()
        .0
        .retain(|_| !closed.next().unwrap_or(false));
    shown.into_iter().flatten().flatten().collect()
}

fn on_machine(files: Vec<FilePaneTab>, env: Option<&str>) -> Vec<FilePaneTab> {
    files
        .into_iter()
        .filter_map(|file| {
            let (owner, cwd) = host_path(&file.cwd);
            (owner.as_deref() == env).then(|| FilePaneTab {
                path: host_path(&file.path).1,
                cwd,
                ..file
            })
        })
        .collect()
}

pub fn answer(
    params: &EditorPreflightParams,
    env: Option<&str>,
    cx: &mut App,
) -> EditorPreflightResult {
    let files = on_machine(open_files(cx), env);
    let blockers = collect_editor_blockers(&params.paths, &files)
        .into_iter()
        .map(|blocker| EditorBlocker {
            kind: match blocker.kind {
                BlockerKind::Editor => EditorBlockerKind::Editor,
                BlockerKind::Terminal => EditorBlockerKind::Terminal,
            },
            path: blocker.path,
            detail: None,
        })
        .collect();
    EditorPreflightResult { blockers }
}

pub fn answer_for_every_window(machine: &Machine, cx: &mut App) {
    let id = machine.id.clone();
    machine.machines.update(cx, |machines, cx| {
        machines
            .on_client_request::<EditorPreflight>(
                id,
                |params, context, cx| {
                    let env = (context.origin != MachineId::local()).then_some(context.origin.0);
                    Task::ready(Ok(answer(&params, env.as_deref(), cx)))
                },
                cx,
            )
            .detach();
    });
}
