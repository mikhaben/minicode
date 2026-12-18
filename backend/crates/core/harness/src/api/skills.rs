use std::path::{Path, PathBuf};

use minicode_protocol::context::SkillScope;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkillRoot {
    pub root: PathBuf,
    pub scope: SkillScope,
    pub namespace: Option<String>,
}

impl SkillRoot {
    pub fn new(root: PathBuf, scope: SkillScope) -> SkillRoot {
        SkillRoot {
            root,
            scope,
            namespace: None,
        }
    }
}

pub fn project_skill_roots(folders: &[PathBuf], relative: &str) -> Vec<SkillRoot> {
    folders
        .iter()
        .map(|folder| SkillRoot::new(folder.join(relative), SkillScope::Project))
        .collect()
}

pub fn user_agents_skill_root(home: &Path) -> SkillRoot {
    SkillRoot::new(home.join(".agents/skills"), SkillScope::User)
}

const MAX_NAME_UNITS: usize = 64;

pub fn valid_skill_name(value: &str) -> bool {
    value.len() <= MAX_NAME_UNITS
        && !value.is_empty()
        && value.split('-').all(|part| {
            !part.is_empty()
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}
