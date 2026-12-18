use std::collections::VecDeque;

use gpui::{App, AppContext, Context, Entity, EventEmitter, Global, Task};
use minicode_app_client::rules::appearance::{Mascot, ProjectIcon};
use minicode_connection::minicode_protocol::sessions::{
    ProjectIdentity, ProjectUpdateParams, ProjectsUpdate,
};

use crate::machine::Machine;

struct Pending {
    machine: Machine,
    params: ProjectUpdateParams,
}

#[derive(Default)]
pub struct ProjectWrites {
    queue: VecDeque<Pending>,
    work: Option<Task<()>>,
}

pub struct WriteResult {
    pub machine: minicode_connection::machines::MachineId,
    pub project_id: String,
    pub result: Result<crate::sessions::ProjectLook, String>,
}

impl EventEmitter<WriteResult> for ProjectWrites {}

#[derive(Clone)]
struct Writes(Entity<ProjectWrites>);

impl Global for Writes {}

pub fn writes(cx: &mut App) -> Entity<ProjectWrites> {
    if !cx.has_global::<Writes>() {
        let writes = cx.new(|_| ProjectWrites::default());
        cx.set_global(Writes(writes));
    }
    cx.global::<Writes>().0.clone()
}

impl ProjectWrites {
    pub fn save(&mut self, machine: Machine, params: ProjectUpdateParams, cx: &mut Context<Self>) {
        self.queue.push_back(Pending { machine, params });
        if self.work.is_none() {
            self.next(cx);
        }
    }

    fn next(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.queue.pop_front() else {
            self.work = None;
            return;
        };
        let project_id = pending.params.project_id.clone();
        let machine = pending.machine.id.clone();
        let request = pending
            .machine
            .request::<ProjectsUpdate>(pending.params, cx);
        self.work = Some(cx.spawn(async move |writes, cx| {
            let result = request.await;
            let _ = writes.update(cx, |writes, cx| {
                let result = result
                    .map(|project| crate::sessions::ProjectLook::of(&project))
                    .map_err(|error| format!("Saving project appearance failed: {error}"));
                cx.emit(WriteResult {
                    machine,
                    project_id,
                    result,
                });
                writes.next(cx);
                cx.refresh_windows();
                cx.notify();
            });
        }));
    }
}

pub fn rename(project_id: String, label: &str) -> ProjectUpdateParams {
    let label = label.trim();
    ProjectUpdateParams {
        project_id,
        label: (!label.is_empty()).then(|| label.to_owned()),
        clear_label: label.is_empty(),
        ..Default::default()
    }
}

pub fn color(project_id: String, index: usize) -> ProjectUpdateParams {
    ProjectUpdateParams {
        project_id,
        color_index: (index != 0).then_some(index as u32),
        clear_color: index == 0,
        ..Default::default()
    }
}

pub fn identity(project_id: String, identity: ProjectIdentity) -> ProjectUpdateParams {
    ProjectUpdateParams {
        project_id,
        identity: Some(identity),
        ..Default::default()
    }
}

pub fn icon(project_id: String, icon: ProjectIcon) -> ProjectUpdateParams {
    ProjectUpdateParams {
        icon: Some(icon.id().to_owned()),
        ..identity(project_id, ProjectIdentity::Icon)
    }
}

pub fn mascot(project_id: String, mascot: &Mascot) -> ProjectUpdateParams {
    ProjectUpdateParams {
        mascot: Some(mascot.name.to_owned()),
        ..identity(project_id, ProjectIdentity::Mascot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_one_appearance_field_does_not_overwrite_the_other_fields() {
        let rename = rename("p".into(), "  ");
        assert!(rename.clear_label && rename.label.is_none());
        assert!(!rename.clear_color && !rename.clear_mascot);
        let color = color("p".into(), 0);
        assert!(color.clear_color && color.color_index.is_none());
        assert!(!color.clear_label && !color.clear_mascot);
        assert_eq!(
            self::rename("p".into(), "  Name  ").label.as_deref(),
            Some("Name")
        );
    }

    #[test]
    fn picking_an_icon_or_mascot_also_picks_its_identity_and_keeps_the_other_fields() {
        let icon = icon("p".into(), ProjectIcon::Rocket);
        assert_eq!(icon.identity, Some(ProjectIdentity::Icon));
        assert_eq!(icon.icon.as_deref(), Some("rocket"));
        assert!(icon.mascot.is_none() && !icon.clear_mascot && !icon.clear_icon);
        let cat = minicode_app_client::rules::appearance::project_mascot("p", Some("cat"));
        let mascot = mascot("p".into(), cat);
        assert_eq!(mascot.identity, Some(ProjectIdentity::Mascot));
        assert_eq!(mascot.mascot.as_deref(), Some("cat"));
        assert!(mascot.icon.is_none() && !mascot.clear_icon && !mascot.clear_mascot);
        let none = identity("p".into(), ProjectIdentity::None);
        assert_eq!(none.identity, Some(ProjectIdentity::None));
        assert!(none.icon.is_none() && none.mascot.is_none() && none.label.is_none());
        assert!(!none.clear_icon && !none.clear_mascot && !none.clear_color);
    }
}
