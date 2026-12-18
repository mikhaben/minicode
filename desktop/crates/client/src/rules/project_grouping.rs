use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryProject {
    pub machine: String,
    pub path: String,
    pub name: String,
    pub repository_key: Option<String>,
    pub updated_at: i64,
    #[serde(default)]
    pub hidden: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryProjectGroup {
    pub key: String,
    pub members: Vec<usize>,
    pub representative: usize,
}

pub fn repository_project_groups(
    projects: &[RepositoryProject],
    merge: bool,
    primary: Option<&str>,
) -> Vec<RepositoryProjectGroup> {
    let mut members: std::collections::HashMap<&str, Vec<&str>> = std::collections::HashMap::new();
    for project in projects {
        if let Some(key) = project.repository_key.as_deref() {
            members.entry(key).or_default().push(&project.machine);
        }
    }
    let eligible = members
        .into_iter()
        .filter(|(_, machines)| {
            machines.len() > 1
                && machines
                    .iter()
                    .collect::<std::collections::HashSet<_>>()
                    .len()
                    == machines.len()
        })
        .map(|(key, _)| key)
        .collect::<std::collections::HashSet<_>>();
    let mut groups: Vec<RepositoryProjectGroup> = Vec::new();
    let mut indexes = std::collections::HashMap::new();
    for (index, project) in projects.iter().enumerate() {
        if project.hidden {
            continue;
        }
        let key = match project
            .repository_key
            .as_deref()
            .filter(|key| merge && !key.is_empty() && eligible.contains(key))
        {
            Some(key) => serde_json::to_string(&["repository", key]),
            None => serde_json::to_string(&["project", &project.machine, &project.path]),
        }
        .expect("string tuple");
        if let Some(&group_index) = indexes.get(&key) {
            let group: &mut RepositoryProjectGroup = &mut groups[group_index];
            group.members.push(index);
            let current = &projects[group.representative];
            let preferred = Some(project.machine.as_str()) == primary;
            let current_preferred = Some(current.machine.as_str()) == primary;
            if (preferred && !current_preferred)
                || (preferred == current_preferred && project.updated_at > current.updated_at)
            {
                group.representative = index;
            }
        } else {
            indexes.insert(key.clone(), groups.len());
            groups.push(RepositoryProjectGroup {
                key,
                members: vec![index],
                representative: index,
            });
        }
    }
    groups
}

pub fn project_on_machine(
    projects: &[RepositoryProject],
    current: Option<&RepositoryProject>,
    machine: &str,
) -> Option<usize> {
    let candidates: Vec<_> = projects
        .iter()
        .enumerate()
        .filter(|(_, project)| project.machine == machine)
        .collect();
    candidates
        .iter()
        .find(|(_, project)| {
            current.is_some_and(|current| {
                current.repository_key.as_ref().is_some_and(|key| {
                    !key.is_empty() && project.repository_key.as_ref() == Some(key)
                })
            })
        })
        .or_else(|| {
            candidates
                .iter()
                .find(|(_, project)| current.is_some_and(|current| project.name == current.name))
        })
        .or_else(|| candidates.first())
        .map(|(index, _)| *index)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize)]
    struct Case {
        name: String,
        projects: Vec<RepositoryProject>,
        merge: bool,
        primary: Option<String>,
        groups: Vec<RepositoryProjectGroup>,
    }

    #[test]
    fn machine_project_grouping_matches_the_shared_vectors() {
        let cases: Vec<Case> = serde_json::from_str(include_str!(
            "../../../../../packages/core/vectors/project-grouping/cases.json"
        ))
        .expect("vectors");
        for case in cases {
            assert_eq!(
                repository_project_groups(&case.projects, case.merge, case.primary.as_deref()),
                case.groups,
                "{}",
                case.name
            );
        }
    }

    #[derive(Deserialize)]
    struct Switching {
        projects: Vec<RepositoryProject>,
        cases: Vec<SwitchCase>,
    }

    #[derive(Deserialize)]
    struct SwitchCase {
        name: String,
        current: Option<usize>,
        machine: String,
        selected: Option<usize>,
    }

    #[test]
    fn machine_switching_matches_the_shared_vectors() {
        let vectors: Switching = serde_json::from_str(include_str!(
            "../../../../../packages/core/vectors/project-grouping/switching.json"
        ))
        .expect("switch vectors");
        for case in vectors.cases {
            assert_eq!(
                project_on_machine(
                    &vectors.projects,
                    case.current.map(|index| &vectors.projects[index]),
                    &case.machine
                ),
                case.selected,
                "{}",
                case.name
            );
        }
    }
}
