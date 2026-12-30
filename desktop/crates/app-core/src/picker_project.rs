use minicode_app_client::rules::appearance::{
    ProjectFields, ProjectMark, resolve_project_appearance,
};
use minicode_connection::minicode_protocol::sessions::HostProject;

#[derive(Clone, Debug, PartialEq)]
pub struct PickerProject {
    pub path: String,
    pub label: String,
    pub mark: ProjectMark,
    pub listed: bool,
}

pub fn plain_mark(path: &str) -> ProjectMark {
    resolve_project_appearance(path, ProjectFields::default()).mark
}

impl PickerProject {
    pub fn of_host(project: &HostProject) -> PickerProject {
        let appearance = resolve_project_appearance(&project.cwd, ProjectFields::from(project));
        PickerProject {
            path: project.cwd.clone(),
            label: appearance.label,
            mark: appearance.mark,
            listed: !project.unlisted && !project.archived,
        }
    }
}
