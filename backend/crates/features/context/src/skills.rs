use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::mentions::js_trim;
use super::paths;
use minicode_harness::api::{Harness, valid_skill_name};
use minicode_harness::data_folders::DataFolders;
use minicode_harness::shared::mcp::project_folders;
use minicode_kernel::EnvMap;
use minicode_kernel::error::BackendError;
use minicode_protocol::HarnessId;
use minicode_protocol::context::{Skill, SkillList, SkillScope};

pub(crate) const MAX_SKILLS: usize = 5_000;

pub(crate) const MAX_FRONTMATTER_BYTES: usize = 16 * 1024;

const MAX_NAME_UNITS: usize = 64;

#[derive(Clone)]
pub(crate) struct Places {
    pub home: Option<PathBuf>,
    pub env: EnvMap,
    pub harnesses: Arc<[Arc<dyn Harness>]>,
    pub folders: Option<DataFolders>,
}

pub(crate) fn list(cwd: &str, places: &Places) -> Result<SkillList, BackendError> {
    let home = places.home.as_deref();
    let project = paths::expand(cwd, home);
    let folders = folders_up(&project, home);
    let mut roots: Vec<Root> = Vec::new();
    for harness in places.harnesses.iter() {
        let id = harness.descriptor().id;
        let env = match &places.folders {
            Some(data) => data.env_for(id, &places.env),
            None => places.env.clone(),
        };
        for root in harness.skill_roots(&project, &folders, home, &env)? {
            if folders.is_empty() && root.scope == SkillScope::Project {
                continue;
            }
            paths::guard(&root.root, "skill discovery")?;
            let real = fs::canonicalize(&root.root).unwrap_or_else(|_| root.root.clone());
            match roots
                .iter_mut()
                .find(|known| known.real == real && known.namespace == root.namespace)
            {
                Some(known) => {
                    if !known.harnesses.contains(&id) {
                        known.harnesses.push(id);
                    }
                }
                None => roots.push(Root {
                    path: root.root,
                    real,
                    scope: root.scope,
                    namespace: root.namespace,
                    harnesses: vec![id],
                }),
            }
        }
    }
    roots.sort_by_key(|root| root.scope != SkillScope::Project);
    let mut scan = Scan::default();
    for root in &roots {
        scan.add(root)?;
    }
    if scan.truncated {
        tracing::warn!(
            event = "context.skills",
            subsystem = "context",
            outcome = "truncated",
            max_skills = MAX_SKILLS as u64,
            "skills max_skills={MAX_SKILLS} reached; later skills are not listed"
        );
    }
    let order: Vec<HarnessId> = places
        .harnesses
        .iter()
        .map(|harness| harness.descriptor().id)
        .collect();
    let mut skills = scan.skills;
    for skill in &mut skills {
        skill
            .harnesses
            .sort_by_key(|id| order.iter().position(|known| known == id));
    }
    skills.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(SkillList {
        skills,
        truncated: scan.truncated,
        max_skills: scan.truncated.then_some(MAX_SKILLS as u64),
    })
}

fn folders_up(project: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    let mut folders = project_folders(project, home);
    if folders.first().map(PathBuf::as_path) != Some(project) && home != Some(project) {
        folders.insert(0, project.to_owned());
    }
    folders
}

struct Root {
    path: PathBuf,
    real: PathBuf,
    scope: SkillScope,
    namespace: Option<String>,
    harnesses: Vec<HarnessId>,
}

#[derive(Default)]
struct Scan {
    skills: Vec<Skill>,
    listed: HashMap<(PathBuf, Option<String>), usize>,
    truncated: bool,
}

impl Scan {
    fn add(&mut self, root: &Root) -> Result<(), BackendError> {
        let Ok(entries) = fs::read_dir(&root.path) else {
            return Ok(());
        };
        let mut folders: Vec<String> = entries
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        folders.sort();
        for folder in folders {
            if folder.starts_with('.') || folder == "skills-cursor" {
                continue;
            }
            let dir = root.path.join(&folder);
            paths::guard(&dir, "skill discovery")?;
            if !dir.is_dir() {
                continue;
            }
            let upper = dir.join("SKILL.md");
            paths::guard(&upper, "skill discovery")?;
            let path = if upper.is_file() {
                upper
            } else {
                dir.join("skill.md")
            };
            paths::guard(&path, "skill discovery")?;
            let real = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            let key = (real, root.namespace.clone());
            if let Some(&index) = self.listed.get(&key) {
                let skill = &mut self.skills[index];
                for id in &root.harnesses {
                    if !skill.harnesses.contains(id) {
                        skill.harnesses.push(*id);
                    }
                }
                continue;
            }
            if self.truncated {
                continue;
            }
            let Some(text) = read_head(&path) else {
                continue;
            };
            let fallback = slug_name(&folder);
            if fallback.is_empty() {
                continue;
            }
            if self.skills.len() >= MAX_SKILLS {
                self.truncated = true;
                continue;
            }
            let (parsed, description) = parse_frontmatter(&text, &fallback);
            let name = match &root.namespace {
                Some(namespace) => format!("{namespace}:{parsed}"),
                None => parsed,
            };
            self.listed.insert(key, self.skills.len());
            self.skills.push(Skill {
                name,
                description,
                path: path.to_string_lossy().into_owned(),
                scope: root.scope,
                harnesses: root.harnesses.clone(),
            });
        }
        Ok(())
    }
}

fn read_head(path: &Path) -> Option<String> {
    let head = paths::read_regular(path, MAX_FRONTMATTER_BYTES).ok()?;
    let cut = head.size > MAX_FRONTMATTER_BYTES as u64;
    match String::from_utf8(head.bytes) {
        Ok(text) => Some(text),
        Err(error) if cut && error.utf8_error().error_len().is_none() => {
            let valid = error.utf8_error().valid_up_to();
            let mut bytes = error.into_bytes();
            bytes.truncate(valid);
            String::from_utf8(bytes).ok()
        }
        Err(_) => None,
    }
}

pub(crate) fn parse_frontmatter(text: &str, fallback: &str) -> (String, String) {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let Some(rest) = text.strip_prefix("---") else {
        return (fallback.to_owned(), String::new());
    };
    let rest = rest
        .strip_prefix("\r\n")
        .or_else(|| rest.strip_prefix('\n'))
        .unwrap_or(rest);
    let yaml = rest.find("\n---").map_or(rest, |end| &rest[..end]);
    let mut name = fallback.to_owned();
    let mut description = String::new();
    let (mut in_description, mut fold) = (false, false);
    for raw in yaml.split('\n') {
        let raw = raw.strip_suffix('\r').unwrap_or(raw);
        if in_description && raw.starts_with([' ', '\t']) {
            let piece = js_trim(raw);
            if !piece.is_empty() {
                if !description.is_empty() {
                    description.push(if fold { ' ' } else { '\n' });
                }
                description.push_str(piece);
            }
            continue;
        }
        in_description = false;
        let line = js_trim(raw);
        if let Some(value) = line.strip_prefix("name:") {
            let value = unquote(value);
            name = if valid_skill_name(value) {
                value.to_owned()
            } else {
                fallback.to_owned()
            };
        } else if let Some(value) = line.strip_prefix("description:") {
            let value = js_trim(value);
            in_description = value.starts_with(['>', '|']);
            fold = value.starts_with('>');
            description = if in_description {
                String::new()
            } else {
                unquote(value).to_owned()
            };
        }
    }
    (name, js_trim(&description).to_owned())
}

fn unquote(raw: &str) -> &str {
    let value = js_trim(raw);
    let quoted = value.len() >= 2
        && ((value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\'')));
    if quoted {
        &value[1..value.len() - 1]
    } else {
        value
    }
}

fn slug_name(raw: &str) -> String {
    let mut slug = String::with_capacity(raw.len());
    for c in raw.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let cut = &slug[..slug.len().min(MAX_NAME_UNITS)];
    cut.trim_end_matches('-').to_owned()
}
