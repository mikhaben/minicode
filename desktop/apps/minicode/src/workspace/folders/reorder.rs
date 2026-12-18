use gpui::Context;
use minicode_connection::link::CommandError;
use minicode_connection::minicode_protocol::ErrorCode;
use minicode_connection::minicode_protocol::history::{FoldersReorder, FoldersReorderParams};

use super::super::machine_states::storage::SaveFailure;
use super::{Workspace, unscoped};

impl Workspace {
    pub(in crate::workspace) fn save_folder_order(
        &mut self,
        project: &str,
        folder: &str,
        members: Vec<String>,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        let (env, raw_project) = unscoped(project);
        let Some(machine) = self.machine_of(env.as_deref()) else {
            return;
        };
        let request = machine.request::<FoldersReorder>(
            FoldersReorderParams {
                project_id: raw_project,
                folder_id: folder.to_owned(),
                session_ids: members.iter().map(|id| unscoped(id).1).collect(),
                expected_revision: revision,
                app: None,
            },
            cx,
        );
        let project = project.to_owned();
        let environment = self.environment_id.clone();
        cx.spawn(async move |workspace, cx| {
            let result = request.await;
            let _ = workspace.update(cx, |workspace, cx| {
                if workspace.machine_of(env.as_deref()).as_ref() != Some(&machine)
                    || (env.is_none() && workspace.environment_id != environment)
                    || !workspace
                        .sessions
                        .projects()
                        .iter()
                        .any(|owner| owner.id == project)
                {
                    return;
                }
                match result {
                    Ok(_) => {
                        workspace.saved(&format!("save-folders-{project}"), cx);
                        workspace.saved(&format!("folder-order-changed-{project}"), cx);
                    }
                    Err(CommandError::Server(error))
                        if error.code == ErrorCode::Conflict
                            && error.reason.as_deref() == Some("stale_folder_revision") =>
                    {
                        workspace.sessions.invalidate_folder_revision(&project);
                        workspace.folder_order_changed(&project, cx);
                        workspace.follow_project(project, cx);
                    }
                    Err(error) => workspace.save_failed(
                        SaveFailure {
                            key: format!("save-folders-{project}"),
                            title: "Couldn’t save folder order".into(),
                            name: "Session folders".into(),
                            reason: error.to_string(),
                            path: None,
                            storage_full: false,
                        },
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    pub(in crate::workspace) fn folder_order_changed(
        &mut self,
        project: &str,
        cx: &mut Context<Self>,
    ) {
        self.save_failed(
            SaveFailure {
                key: format!("folder-order-changed-{project}"),
                title: "Folder list changed".into(),
                name: "Session folders".into(),
                reason: "Drag again using the updated folder list.".into(),
                path: None,
                storage_full: false,
            },
            cx,
        );
    }
}
