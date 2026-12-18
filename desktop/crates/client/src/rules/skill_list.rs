use super::catalog::{HARNESSES, PickerKind, PickerSkill, Scope};
use super::collation::locale_compare;
use minicode_protocol::HarnessId;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillGroup<'s> {
    pub scope: Scope,
    pub title: &'static str,
    pub skills: Vec<&'s PickerSkill>,
}

pub fn skill_group_title(scope: Scope) -> &'static str {
    match scope {
        Scope::User => "Global skills",
        Scope::Project => "Project skills",
    }
}

fn file_scope(skill: &PickerSkill) -> Option<Scope> {
    match &skill.kind {
        PickerKind::File { scope, .. } => Some(*scope),
        _ => None,
    }
}

pub fn skill_groups(skills: &[PickerSkill]) -> Vec<SkillGroup<'_>> {
    let mut files: Vec<&PickerSkill> = skills
        .iter()
        .filter(|skill| file_scope(skill).is_some())
        .collect();
    files.sort_by(|a, b| locale_compare(&a.name, &b.name));
    [Scope::User, Scope::Project]
        .into_iter()
        .map(|scope| SkillGroup {
            scope,
            title: skill_group_title(scope),
            skills: files
                .iter()
                .copied()
                .filter(|skill| file_scope(skill) == Some(scope))
                .collect(),
        })
        .filter(|group| !group.skills.is_empty())
        .collect()
}

pub fn skill_harnesses(skill: &PickerSkill) -> Vec<HarnessId> {
    match &skill.kind {
        PickerKind::File { harnesses, .. } => HARNESSES
            .into_iter()
            .filter(|harness| harnesses.contains(harness))
            .collect(),
        _ => Vec::new(),
    }
}
