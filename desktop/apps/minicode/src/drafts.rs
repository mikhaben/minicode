use std::collections::HashMap;

use minicode_app_client::rules::automation_mentions::AutomationMention;
use minicode_app_client::rules::mcp::McpTag;
use minicode_ui::draft_files::DraftFile;
use minicode_ui::field::Selection;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DraftKey {
    pub environment_id: String,
    pub session_id: String,
}

#[derive(Clone, Debug)]
pub struct Draft {
    pub text: String,
    pub selection: Selection,
    pub files: Vec<DraftFile>,
    pub mcp_tags: Vec<McpTag>,
    pub automations: Vec<AutomationMention>,
    pub editing: bool,
    pub folder_placed: bool,
    pub workspace_preparation: crate::quick_composer::workspace::WorkspacePreparation,
}

impl PartialEq for Draft {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text
            && self.selection == other.selection
            && self
                .files
                .iter()
                .map(|file| &file.id)
                .eq(other.files.iter().map(|file| &file.id))
            && self.mcp_tags == other.mcp_tags
            && self.automations == other.automations
            && self.editing == other.editing
            && self.folder_placed == other.folder_placed
            && self.workspace_preparation == other.workspace_preparation
    }
}

impl Draft {
    pub fn is_empty(&self) -> bool {
        self.text.is_empty() && self.files.is_empty() && !self.workspace_preparation.is_prepared()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DraftStart {
    pub objectives: Vec<String>,
    pub operator: bool,
}

#[derive(Debug, Default)]
pub struct DraftCache {
    drafts: HashMap<DraftKey, Draft>,
}

impl DraftCache {
    pub fn get(&self, key: &DraftKey) -> Option<&Draft> {
        self.drafts.get(key)
    }

    pub fn keep(&mut self, key: DraftKey, draft: Option<Draft>) -> Option<Draft> {
        match draft.filter(|draft| !draft.is_empty()) {
            Some(draft) => self.drafts.insert(key, draft),
            None => self.drafts.remove(&key),
        }
    }

    pub fn rekey_environment(&mut self, from: &str, to: &str) {
        if from == to {
            return;
        }
        let moved: Vec<_> = self
            .drafts
            .keys()
            .filter(|key| key.environment_id == from)
            .cloned()
            .collect();
        for key in moved {
            if let Some(draft) = self.drafts.remove(&key) {
                self.drafts
                    .entry(DraftKey {
                        environment_id: to.to_owned(),
                        session_id: key.session_id,
                    })
                    .or_insert(draft);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(environment_id: &str, session_id: &str) -> DraftKey {
        DraftKey {
            environment_id: environment_id.into(),
            session_id: session_id.into(),
        }
    }

    fn draft(text: &str) -> Draft {
        Draft {
            text: text.into(),
            selection: Selection::caret(text.encode_utf16().count()),
            files: Vec::new(),
            mcp_tags: Vec::new(),
            automations: Vec::new(),
            editing: false,
            folder_placed: false,
            workspace_preparation: Default::default(),
        }
    }

    #[test]
    fn each_session_keeps_its_own_draft_across_a_switch() {
        let mut cache = DraftCache::default();
        cache.keep(key("local", "a"), Some(draft("for a")));
        cache.keep(key("local", "b"), Some(draft("for b")));
        cache.keep(key("remote", "a"), Some(draft("remote a")));
        assert_eq!(cache.get(&key("local", "a")), Some(&draft("for a")));
        assert_eq!(cache.get(&key("local", "b")), Some(&draft("for b")));
        assert_eq!(cache.get(&key("remote", "a")), Some(&draft("remote a")));
    }

    #[test]
    fn clearing_the_text_or_closing_without_one_forgets_the_draft() {
        let mut cache = DraftCache::default();
        cache.keep(key("local", "a"), Some(draft("typed")));
        cache.keep(key("local", "a"), Some(draft("")));
        assert_eq!(cache.get(&key("local", "a")), None);
        cache.keep(key("local", "b"), Some(draft("typed")));
        cache.keep(key("local", "b"), None);
        assert_eq!(cache.get(&key("local", "b")), None);
    }

    #[test]
    fn a_draft_of_files_alone_is_kept() {
        let dir = tempfile::tempdir().expect("a temp dir");
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, b"notes").expect("a synthetic file");
        let file = DraftFile::from_path(&path).expect("a file");
        let mut cache = DraftCache::default();
        let files_only = Draft {
            files: vec![file],
            ..draft("")
        };
        cache.keep(key("local", "a"), Some(files_only.clone()));
        assert_eq!(cache.get(&key("local", "a")), Some(&files_only));
    }
}
