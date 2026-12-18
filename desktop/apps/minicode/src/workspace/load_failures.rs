use minicode_app_client::rules::paths::project_name;

use crate::sessions::Project;

#[derive(Default)]
pub struct LoadFailures {
    projects: Vec<(Option<String>, String)>,
    sessions: Vec<(String, String)>,
}

impl LoadFailures {
    pub fn projects_failed(&mut self, env: Option<&str>, message: String) {
        self.projects_loaded(env);
        self.projects.push((env.map(str::to_owned), message));
    }

    pub fn projects_loaded(&mut self, env: Option<&str>) {
        self.projects.retain(|(failed, _)| failed.as_deref() != env);
    }

    pub fn sessions_failed(&mut self, project_id: &str, message: String) {
        self.sessions_loaded(project_id);
        self.sessions.push((project_id.to_owned(), message));
    }

    pub fn sessions_loaded(&mut self, project_id: &str) {
        self.sessions.retain(|(failed, _)| failed != project_id);
    }

    pub fn is_empty(&self) -> bool {
        self.projects.is_empty() && self.sessions.is_empty()
    }

    pub fn sessions_failed_for(&self, project_id: &str) -> bool {
        self.sessions.iter().any(|(failed, _)| failed == project_id)
    }

    pub fn lines(&self, projects: &[Project]) -> Vec<String> {
        let mut lines: Vec<String> = Vec::new();
        for (_, message) in &self.projects {
            let line = format!("Couldn\u{2019}t load projects: {message}");
            if !lines.contains(&line) {
                lines.push(line);
            }
        }
        for (project_id, message) in &self.sessions {
            let name = projects
                .iter()
                .find(|project| &project.id == project_id)
                .map_or(project_id.as_str(), |project| project_name(&project.cwd));
            lines.push(format!(
                "Couldn\u{2019}t load sessions for {name}: {message}"
            ));
        }
        lines
    }
}
