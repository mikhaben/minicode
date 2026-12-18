use crate::rail::{Section, SectionKind};
use crate::sessions::SessionList;
use minicode_app_client::rules::project_grouping::{RepositoryProject, repository_project_groups};
use std::collections::HashMap;

pub fn projects(list: &SessionList) -> Vec<RepositoryProject> {
    list.projects()
        .iter()
        .map(|project| RepositoryProject {
            hidden: false,
            machine: project.env.clone().unwrap_or_default(),
            path: project.cwd.clone(),
            name: minicode_app_client::rules::paths::project_name(&project.cwd).to_owned(),
            repository_key: list.repository_keys.get(&project.cwd).cloned(),
            updated_at: project
                .rows
                .iter()
                .map(|row| row.updated_at)
                .max()
                .unwrap_or(0),
        })
        .collect()
}

pub const GROUP_ACROSS_MACHINES: &str = "minicode.groupAcrossMachines";

pub fn order_groups(sections: &mut Vec<Section>, saved: &[String]) {
    if !saved.iter().any(|key| key.starts_with("[\"repository\","))
        || !sections
            .iter()
            .any(|section| section.key.starts_with("project:[\"repository\","))
    {
        return;
    }
    let mut blocks: Vec<Vec<Section>> = Vec::new();
    for section in std::mem::take(sections) {
        if matches!(section.kind, SectionKind::Folder { .. }) && !blocks.is_empty() {
            blocks.last_mut().expect("project block").push(section);
        } else {
            blocks.push(vec![section]);
        }
    }
    let slots = blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| {
            (matches!(block[0].kind, SectionKind::Project { .. })
                && saved
                    .iter()
                    .any(|key| block[0].key.strip_prefix("project:") == Some(key.as_str())))
            .then_some(index)
        })
        .collect::<Vec<_>>();
    let mut projects = slots
        .iter()
        .map(|&index| std::mem::take(&mut blocks[index]))
        .collect::<Vec<_>>();
    projects.sort_by_key(|block| {
        saved
            .iter()
            .position(|key| block[0].key.strip_prefix("project:") == Some(key.as_str()))
            .unwrap_or(usize::MAX)
    });
    for (index, project) in slots.into_iter().zip(projects) {
        blocks[index] = project;
    }
    sections.extend(blocks.into_iter().flatten());
}

pub fn merge(
    sections: &mut Vec<Section>,
    list: &SessionList,
    order: &HashMap<String, usize>,
) -> HashMap<String, Vec<String>> {
    let visible = sections
        .iter()
        .filter_map(|section| match &section.kind {
            SectionKind::Project { project, .. } => Some(project.as_str()),
            _ => None,
        })
        .collect::<std::collections::HashSet<_>>();
    let projects = projects(list)
        .into_iter()
        .filter(|project| {
            list.projects()
                .iter()
                .any(|owner| owner.cwd == project.path && owner.listed)
        })
        .map(|mut project| {
            project.hidden = !visible.contains(project.path.as_str());
            project
        })
        .collect::<Vec<_>>();
    let groups = repository_project_groups(&projects, true, Some(""));
    let groups = groups
        .into_iter()
        .filter(|group| group.key.starts_with("[\"repository\","))
        .collect::<Vec<_>>();
    if groups.is_empty() {
        return HashMap::new();
    }
    let mut membership = HashMap::new();
    let mut owners = HashMap::new();
    let mut keys = HashMap::new();
    for group in groups {
        let key = format!("project:{}", group.key);
        owners.insert(key.clone(), projects[group.representative].path.clone());
        membership.insert(
            key.clone(),
            group
                .members
                .iter()
                .filter_map(|&index| {
                    let machine = &projects[index].machine;
                    (!machine.is_empty()).then(|| machine.clone())
                })
                .collect(),
        );
        for member in group.members {
            keys.insert(projects[member].path.clone(), key.clone());
        }
    }
    let mut buckets: HashMap<String, Vec<Section>> = HashMap::new();
    let mut slots = Vec::new();
    for section in std::mem::take(sections) {
        let key = match &section.kind {
            SectionKind::Project { project, .. } | SectionKind::Folder { project, .. } => {
                keys.get(project)
            }
            _ => None,
        };
        if let Some(key) = key {
            if !buckets.contains_key(key) {
                slots.push((Some(key.clone()), None));
            }
            buckets.entry(key.clone()).or_default().push(section);
        } else {
            slots.push((None, Some(section)));
        }
    }
    for (key, section) in slots {
        let Some(key) = key else {
            sections.extend(section);
            continue;
        };
        let mut members = buckets.remove(&key).expect("members");
        let owner = &owners[&key];
        let header = members.iter().position(|section| matches!(&section.kind, SectionKind::Project { project, .. } if project == owner)).expect("visible representative");
        let mut header = members.remove(header);
        header.key.clone_from(&key);
        let mut folders = Vec::new();
        for member in members {
            if matches!(member.kind, SectionKind::Project { .. }) {
                header.cards.extend(member.cards);
            } else {
                folders.push(member);
            }
        }
        header
            .cards
            .sort_by_key(|card| order.get(&card.id).copied().unwrap_or(usize::MAX));
        sections.push(header);
        sections.extend(folders);
    }
    membership
}
