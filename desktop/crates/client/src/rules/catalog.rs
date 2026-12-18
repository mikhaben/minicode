use std::cmp::Ordering;
use std::collections::HashMap;

use minicode_protocol::HarnessId;
use minicode_protocol::context::{Command, CommandKind, Skill, SkillList, SkillScope};

use super::collation::locale_compare;
use super::file_ranking::fuzzy_match;
use super::skills::SlashKind;
use minicode_kernel::js_trim;

pub const SKILL_PICKER_LIMIT: usize = 50;
const NAME_HIT_BONUS: i64 = 400;

pub const HARNESSES: [HarnessId; 5] = [
    HarnessId::new("claude"),
    HarnessId::new("codex"),
    HarnessId::new("opencode"),
    HarnessId::new("pi"),
    HarnessId::new("antigravity"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Project,
    User,
}

impl Scope {
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Project => "project",
            Scope::User => "user",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickerKind {
    File {
        path: String,
        scope: Scope,
        harnesses: Vec<HarnessId>,
    },
    App,
    Native {
        source: HarnessId,
        input_hint: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickerSkill {
    pub name: String,
    pub description: String,
    pub invocation: String,
    pub kind: PickerKind,
}

impl PickerSkill {
    pub fn slash_kind(&self) -> SlashKind {
        match self.kind {
            PickerKind::App => SlashKind::Command,
            PickerKind::File { .. } | PickerKind::Native { .. } => SlashKind::Skill,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SkillCatalog {
    pub skills: Vec<PickerSkill>,
    pub truncated: bool,
    pub max_skills: Option<u64>,
}

fn known_harnesses(ids: &[HarnessId]) -> Vec<HarnessId> {
    HARNESSES
        .into_iter()
        .filter(|harness| ids.contains(harness))
        .collect()
}

pub fn commands_as_skills(commands: &[Command]) -> Vec<PickerSkill> {
    commands
        .iter()
        .filter_map(|command| {
            let kind = match (command.kind, &command.path, command.scope) {
                (
                    CommandKind::File,
                    Some(path),
                    Some(scope @ (SkillScope::User | SkillScope::Project)),
                ) if !path.is_empty() => {
                    let source = command.source.parse::<HarnessId>().ok();
                    PickerKind::File {
                        path: path.clone(),
                        scope: if scope == SkillScope::User {
                            Scope::User
                        } else {
                            Scope::Project
                        },
                        harnesses: known_harnesses(source.as_slice()),
                    }
                }
                (CommandKind::Native, ..) => {
                    let source = HARNESSES
                        .into_iter()
                        .find(|harness| harness.as_str() == command.source)?;
                    PickerKind::Native {
                        source,
                        input_hint: command.input_hint.clone().filter(|hint| !hint.is_empty()),
                    }
                }
                _ => return None,
            };
            Some(PickerSkill {
                name: command.name.clone(),
                description: command.description.clone(),
                invocation: command.invocation.clone(),
                kind,
            })
        })
        .collect()
}

pub fn merge_catalog(list: &SkillList) -> SkillCatalog {
    let mut skills: Vec<PickerSkill> = Vec::new();
    let mut positions: HashMap<&str, usize> = HashMap::new();
    for skill in list.skills.iter().filter(|skill| !skill.name.is_empty()) {
        match positions.get(skill.name.as_str()) {
            Some(&position) => {
                if let PickerKind::File { harnesses, .. } = &mut skills[position].kind {
                    let every: Vec<HarnessId> =
                        harnesses.iter().chain(&skill.harnesses).copied().collect();
                    *harnesses = known_harnesses(&every);
                }
            }
            None => {
                positions.insert(&skill.name, skills.len());
                skills.push(file_skill(skill));
            }
        }
    }
    SkillCatalog {
        skills,
        truncated: list.truncated,
        max_skills: list.max_skills.filter(|_| list.truncated),
    }
}

fn file_skill(skill: &Skill) -> PickerSkill {
    PickerSkill {
        name: skill.name.clone(),
        description: skill.description.clone(),
        invocation: skill.name.clone(),
        kind: PickerKind::File {
            path: skill.path.clone(),
            scope: if skill.scope == SkillScope::Project {
                Scope::Project
            } else {
                Scope::User
            },
            harnesses: known_harnesses(&skill.harnesses),
        },
    }
}

pub fn slash_kinds<'s>(
    skills: impl IntoIterator<Item = &'s PickerSkill>,
) -> HashMap<String, SlashKind> {
    let mut kinds = HashMap::new();
    for skill in skills {
        kinds
            .entry(skill.invocation.clone())
            .or_insert_with(|| skill.slash_kind());
    }
    kinds
}

fn scope_rank(skill: &PickerSkill) -> u8 {
    match &skill.kind {
        PickerKind::App => 0,
        PickerKind::Native { .. } => 1,
        PickerKind::File {
            scope: Scope::Project,
            ..
        } => 2,
        PickerKind::File { .. } => 3,
    }
}

pub fn rank_skills<'s>(
    skills: &'s [PickerSkill],
    query: &str,
    limit: usize,
) -> Vec<&'s PickerSkill> {
    let needle = js_trim(query).to_lowercase();
    if needle.is_empty() {
        let mut ordered: Vec<&PickerSkill> = skills.iter().collect();
        ordered.sort_by(|a, b| {
            scope_rank(a)
                .cmp(&scope_rank(b))
                .then_with(|| locale_compare(&a.name, &b.name))
        });
        ordered.truncate(limit);
        return ordered;
    }
    let mut scored: Vec<(&PickerSkill, i64)> = skills
        .iter()
        .filter_map(|skill| {
            let named = fuzzy_match(&needle, &skill.name)
                .or_else(|| fuzzy_match(&needle, &skill.invocation));
            let score = match named {
                Some(hit) => hit.score + NAME_HIT_BONUS,
                None => fuzzy_match(&needle, &skill.description)?.score,
            };
            Some((skill, score))
        })
        .collect();
    scored.sort_by(|(a, left), (b, right)| match right.cmp(left) {
        Ordering::Equal => locale_compare(&a.name, &b.name),
        unequal => unequal,
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(skill, _)| skill)
        .collect()
}
