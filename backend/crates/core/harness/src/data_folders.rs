use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use serde_json::Value;
use tokio::sync::watch;

use minicode_kernel::EnvMap;
use minicode_protocol::HarnessId;
use minicode_runtime::TopicItem;

use super::api::{AccountFolder, HarnessDescriptor};

pub const DATA_FOLDERS_KEY: &str = "providers.dataFolders";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveFolder {
    pub path: PathBuf,
    pub native: bool,
    pub set_env: Option<(&'static str, PathBuf)>,
}

pub type FixedRule = fn(&EnvMap, &Path) -> PathBuf;

#[derive(Clone, Copy)]
enum Rule {
    Account(AccountFolder),
    Fixed(FixedRule),
}

#[derive(Clone)]
pub struct DataFolders {
    rules: Arc<BTreeMap<HarnessId, Rule>>,
    home: PathBuf,
    inherited: EnvMap,
    settings: Option<watch::Receiver<TopicItem>>,
}

impl DataFolders {
    pub fn new<'a>(
        descriptors: impl IntoIterator<Item = &'a HarnessDescriptor>,
        home: PathBuf,
        inherited: EnvMap,
        settings: Option<watch::Receiver<TopicItem>>,
    ) -> DataFolders {
        let rules = descriptors
            .into_iter()
            .filter_map(|descriptor| {
                descriptor
                    .account_folder
                    .map(|folder| (descriptor.id, Rule::Account(folder)))
            })
            .collect();
        DataFolders {
            rules: Arc::new(rules),
            home,
            inherited,
            settings,
        }
    }

    pub fn with_fixed(mut self, harness: HarnessId, rule: FixedRule) -> DataFolders {
        Arc::make_mut(&mut self.rules).insert(harness, Rule::Fixed(rule));
        self
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    pub fn account_folder(&self, harness: HarnessId) -> Option<AccountFolder> {
        match self.rules.get(&harness)? {
            Rule::Account(folder) => Some(*folder),
            Rule::Fixed(_) => None,
        }
    }

    pub fn knows(&self, harness: HarnessId) -> bool {
        self.rules.contains_key(&harness)
    }

    pub fn configured_all(&self) -> BTreeMap<HarnessId, String> {
        let Some(settings) = &self.settings else {
            return BTreeMap::new();
        };
        let item = settings.borrow();
        item.data
            .to_value()
            .get("settings")
            .and_then(|settings| settings.get(DATA_FOLDERS_KEY))
            .cloned()
            .and_then(|value| serde_json::from_value::<BTreeMap<HarnessId, Value>>(value).ok())
            .map(|folders| {
                folders
                    .into_iter()
                    .filter_map(|(id, path)| Some((id, path.as_str()?.to_owned())))
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn effective(&self, harness: HarnessId) -> Option<EffectiveFolder> {
        let configured = self.configured_all().remove(&harness);
        self.effective_with(harness, configured.as_deref())
    }

    pub fn effective_with(
        &self,
        harness: HarnessId,
        configured: Option<&str>,
    ) -> Option<EffectiveFolder> {
        let folder = match self.rules.get(&harness)? {
            Rule::Account(folder) => *folder,
            Rule::Fixed(rule) => {
                return Some(EffectiveFolder {
                    path: rule(&self.inherited, &self.home),
                    native: true,
                    set_env: None,
                });
            }
        };
        let home = normalize("~", &self.home)?;
        let default = home.join(folder.default_rel);
        let inherited = if folder.place_env.contains(&folder.env) {
            None
        } else {
            folder
                .named(&self.inherited, &self.home)
                .and_then(|path| normalize(&path.to_string_lossy(), &home))
        };
        let configured = configured.and_then(|raw| normalize(raw, &home));
        Some(match configured {
            Some(path) => {
                let native = path == default && inherited.is_none();
                EffectiveFolder {
                    set_env: (!native).then(|| (folder.env, path.clone())),
                    path,
                    native,
                }
            }
            None => EffectiveFolder {
                native: inherited.is_none(),
                path: inherited.unwrap_or(default),
                set_env: None,
            },
        })
    }

    pub fn apply(&self, harness: HarnessId, env: &mut EnvMap) {
        let Some(folder) = self.account_folder(harness) else {
            return;
        };
        if folder.place_env.contains(&folder.env) {
            for name in folder.place_env {
                env.0.remove(std::ffi::OsStr::new(name));
            }
        }
        if let Some(EffectiveFolder {
            set_env: Some((name, path)),
            ..
        }) = self.effective(harness)
        {
            env.0.insert(name.into(), path.clone().into());
            for other in folder.place_env {
                env.0.insert((*other).into(), path.clone().into());
            }
        }
    }

    pub fn env_for(&self, harness: HarnessId, base: &EnvMap) -> EnvMap {
        let mut env = base.clone();
        self.apply(harness, &mut env);
        env
    }

    pub fn fixed_folder_in(&self, harness: HarnessId, env: &EnvMap) -> Option<PathBuf> {
        match self.rules.get(&harness)? {
            Rule::Fixed(rule) => Some(rule(env, &self.home)),
            Rule::Account(_) => None,
        }
    }
}

pub fn normalize(raw: &str, home: &Path) -> Option<PathBuf> {
    let raw = raw.trim();
    let path = if raw == "~" {
        home.to_owned()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    };
    if !path.is_absolute() {
        return None;
    }
    let mut plain = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Normal(_) => plain.push(component),
            Component::CurDir => {}
            Component::ParentDir | Component::Prefix(_) => return None,
        }
    }
    Some(plain)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE: AccountFolder = AccountFolder {
        env: "CLAUDE_CONFIG_DIR",
        default_rel: ".claude",
        first_of_list: false,
        place_env: &["CLAUDE_CONFIG_DIR", "CLAUDE_SECURESTORAGE_CONFIG_DIR"],
        markers: &[],
    };
    const CODEX: AccountFolder = AccountFolder {
        env: "CODEX_HOME",
        default_rel: ".codex",
        first_of_list: true,
        place_env: &[],
        markers: &[],
    };

    fn folders(inherited: &[(&str, &str)]) -> DataFolders {
        let rules = [
            (HarnessId::new("claude"), Rule::Account(CLAUDE)),
            (HarnessId::new("codex"), Rule::Account(CODEX)),
        ]
        .into_iter()
        .collect();
        DataFolders {
            rules: Arc::new(rules),
            home: PathBuf::from("/Users/x/"),
            inherited: EnvMap(
                inherited
                    .iter()
                    .map(|(key, value)| ((*key).into(), (*value).into()))
                    .collect(),
            ),
            settings: None,
        }
    }

    #[test]
    fn data_folders_a_configured_default_stays_native() {
        let folders = folders(&[]);
        let claude = HarnessId::new("claude");
        for configured in ["~/.claude/", "/Users/x/.claude", "/Users/x/./.claude/"] {
            let effective = folders.effective_with(claude, Some(configured)).unwrap();
            assert_eq!(
                effective,
                EffectiveFolder {
                    path: PathBuf::from("/Users/x/.claude"),
                    native: true,
                    set_env: None,
                },
                "{configured}"
            );
        }
        let moved = folders
            .effective_with(claude, Some("~/work/claude"))
            .unwrap();
        assert_eq!(
            (moved.native, moved.set_env),
            (
                false,
                Some(("CLAUDE_CONFIG_DIR", PathBuf::from("/Users/x/work/claude")))
            )
        );
    }

    #[test]
    fn data_folders_an_explicit_default_overrides_the_inherited_folder() {
        let folders = folders(&[("CODEX_HOME", "/old"), ("CLAUDE_CONFIG_DIR", "/elsewhere")]);
        let codex = HarnessId::new("codex");
        assert_eq!(
            folders.effective_with(codex, None).unwrap(),
            EffectiveFolder {
                path: PathBuf::from("/old"),
                native: false,
                set_env: None,
            }
        );
        assert_eq!(
            folders.effective_with(codex, Some("~/.codex")).unwrap(),
            EffectiveFolder {
                path: PathBuf::from("/Users/x/.codex"),
                native: false,
                set_env: Some(("CODEX_HOME", PathBuf::from("/Users/x/.codex"))),
            }
        );
        let claude = folders
            .effective_with(HarnessId::new("claude"), None)
            .unwrap();
        assert_eq!(
            (claude.path, claude.native),
            (PathBuf::from("/Users/x/.claude"), true)
        );
        let mut env = folders.inherited.clone();
        folders.apply(HarnessId::new("claude"), &mut env);
        assert!(
            !env.0
                .contains_key(std::ffi::OsStr::new("CLAUDE_CONFIG_DIR"))
        );
    }

    #[test]
    fn data_folders_normalize_refuses_relative_and_parent_paths() {
        let home = Path::new("/Users/x");
        assert_eq!(normalize("work", home), None);
        assert_eq!(normalize("/a/../b", home), None);
        assert_eq!(normalize("  ", home), None);
        assert_eq!(normalize(" ~ ", home), Some(PathBuf::from("/Users/x")));
    }
}
