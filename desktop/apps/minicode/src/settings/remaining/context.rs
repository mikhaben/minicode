use gpui::{App, Window};
use minicode_connection::machines::MachineId;
use std::rc::Rc;

#[derive(Clone)]
pub struct Project {
    pub machine: MachineId,
    pub id: String,
    pub cwd: String,
}

pub type Open = Rc<dyn Fn(&str, &mut Window, &mut App)>;
pub type ShowArchived = Rc<dyn Fn(bool, &mut App) -> Result<(), String>>;

#[derive(Clone, Default)]
pub struct PageContext {
    pub project: Option<Project>,
    pub notification_paths: Vec<String>,
    pub notification_names: std::collections::HashMap<String, String>,
    pub notification_looks: std::collections::HashMap<String, crate::sessions::ProjectLook>,
    pub open: Option<Open>,
    pub delete: Option<Open>,
    pub unarchive: Option<Open>,
    pub show_archived: Rc<std::cell::Cell<bool>>,
    pub toggle_archived: Option<ShowArchived>,
}

impl PageContext {
    pub fn project_for(&self, machine: &MachineId) -> Option<&Project> {
        self.project
            .as_ref()
            .filter(|project| project.machine == *machine)
    }
}
