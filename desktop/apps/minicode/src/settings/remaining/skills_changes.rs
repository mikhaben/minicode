use gpui::{App, Context, Entity, EventEmitter};
use minicode_connection::machines::MachineId;

pub struct SkillsChanges;

#[derive(Clone)]
pub struct SkillsChanged {
    pub machine: MachineId,
    pub project_id: Option<String>,
}

impl EventEmitter<SkillsChanged> for SkillsChanges {}

pub fn source(cx: &App) -> Option<Entity<SkillsChanges>> {
    cx.try_global::<crate::settings::runtime::SettingsRuntime>()
        .map(|runtime| runtime.skills_changes.clone())
}

pub fn publish<T>(machine: MachineId, project_id: Option<String>, cx: &mut Context<T>) {
    if let Some(source) = source(cx) {
        source.update(cx, |_, cx| {
            cx.emit(SkillsChanged {
                machine,
                project_id,
            })
        });
    }
}
