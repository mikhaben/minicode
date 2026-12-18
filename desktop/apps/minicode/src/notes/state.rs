use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Deletion {
    Pending,
    Uncertain(String),
}

pub(super) struct Draft {
    pub note: Note,
    pub saved: Note,
    pub title_focused: bool,
    pub revision: u64,
    pub dirty: bool,
    pub deletion: Option<Deletion>,
    pub error: Option<String>,
}

impl Draft {
    pub fn new(note: Note) -> Self {
        Self {
            saved: note.clone(),
            note,
            title_focused: false,
            revision: 0,
            dirty: false,
            deletion: None,
            error: None,
        }
    }

    pub fn accept(&mut self, saved: Note, revision: u64) {
        self.saved = saved.clone();
        if revision == self.revision {
            let title = self.note.title.clone();
            self.note = saved;
            if self.title_focused {
                self.note.title = title;
            }
            self.dirty = self.note.title != self.saved.title;
        } else {
            self.note.slug = saved.slug;
            self.note.updated_at = saved.updated_at;
        }
        self.error = None;
    }

    pub fn upsert(&self, finalize_slug: bool) -> NoteUpsert {
        NoteUpsert {
            id: self.note.id.clone(),
            title: if self.title_focused && self.note.title.trim().is_empty() {
                self.saved.title.clone()
            } else {
                title(&self.note)
            },
            body: self.note.body.clone(),
            source_session_id: None,
            source_block_id: None,
            source_cwd: (self.note.source_cwd != self.saved.source_cwd)
                .then(|| self.note.source_cwd.clone())
                .flatten(),
            scope: None,
            finalize_slug,
        }
    }
}

pub(super) enum Operation {
    Save { id: String, finalize: bool },
    Create(NoteUpsert),
    Delete { id: String, check_only: bool },
}

pub(super) fn title(note: &Note) -> String {
    if note.title.trim().is_empty() {
        minicode_app_client::rules::notes::note_title(&note.body)
    } else {
        note.title.trim().into()
    }
}

pub(super) fn matches(note: &Note, query: &str) -> bool {
    let query = query.trim().to_lowercase();
    let project = note
        .source_cwd
        .as_deref()
        .filter(|cwd| minicode_display::paths::looks_like_project(cwd))
        .map(minicode_app_client::rules::paths::project_name)
        .unwrap_or_default();
    [&note.title, &note.body, &note.slug, project]
        .iter()
        .any(|value| value.to_lowercase().contains(&query))
}

pub(super) fn preview(note: &Note) -> String {
    let mut fenced = false;
    let mut parts = Vec::new();
    for line in note.body.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
            continue;
        }
        let indent = line.chars().take_while(|c| c.is_whitespace()).count();
        let raw = line.trim();
        let hashes = raw.bytes().take_while(|byte| *byte == b'#').count();
        if fenced
            || indent <= 3
                && (1..=6).contains(&hashes)
                && raw[hashes..].starts_with(char::is_whitespace)
            || raw == "---"
        {
            continue;
        }
        let raw = raw
            .strip_prefix(['-', '*', '+'])
            .filter(|rest| rest.starts_with(char::is_whitespace))
            .unwrap_or(raw);
        let text = minicode_app_client::rules::notes::unwrap_markdown(raw);
        if text.is_empty() || text == note.title {
            continue;
        }
        parts.push(text);
        if parts.join(" ").encode_utf16().count() >= 120 {
            break;
        }
    }
    let text = parts.join(" ");
    if text.encode_utf16().count() > 120 {
        let mut units = 0;
        let prefix: String = text
            .chars()
            .take_while(|ch| {
                units += ch.len_utf16();
                units <= 119
            })
            .collect();
        format!("{prefix}…")
    } else {
        text
    }
}
