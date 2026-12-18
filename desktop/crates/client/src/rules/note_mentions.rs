use minicode_protocol::context::Note;

use crate::rules::file_ranking::{RankedFile, fuzzy_match};
use minicode_display::mentions::ProjectFile;
use minicode_kernel::js_trim;

pub const NOTE_MENTION_PREFIX: &str = "note/";
pub const NOTE_PATH_PREFIX: &str = "note:";
pub const NOTE_PICKER_LIMIT: usize = 8;
const TITLE_HIT_BONUS: i64 = 400;

pub fn is_note_mention_path(path: &str) -> bool {
    path.starts_with(NOTE_PATH_PREFIX)
}

pub fn note_as_project_file(note: &Note) -> ProjectFile {
    ProjectFile {
        name: note.title.clone(),
        path: format!("{NOTE_PATH_PREFIX}{}", note.id),
        relative: format!("{NOTE_MENTION_PREFIX}{}", note.slug),
        is_dir: false,
    }
}

pub fn rank_note_files(notes: &[Note], query: &str, limit: usize) -> Vec<RankedFile> {
    let needle = js_trim(query.trim_end_matches('/')).to_lowercase();
    let mut scored: Vec<(&Note, i64, Vec<usize>)> = if needle.is_empty() {
        notes.iter().map(|note| (note, 0, Vec::new())).collect()
    } else {
        notes
            .iter()
            .filter_map(|note| match fuzzy_match(&needle, &note.title) {
                Some(hit) => Some((note, hit.score + TITLE_HIT_BONUS, hit.positions)),
                None => fuzzy_match(&needle, &note.slug).map(|hit| (note, hit.score, Vec::new())),
            })
            .collect()
    };
    scored.sort_by(|(a, left, _), (b, right, _)| {
        right
            .cmp(left)
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    scored
        .into_iter()
        .take(limit)
        .map(|(note, score, positions)| RankedFile {
            file: note_as_project_file(note),
            score,
            positions,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(id: &str, slug: &str, title: &str, updated_at: i64) -> Note {
        serde_json::from_value(serde_json::json!({
            "id": id, "slug": slug, "title": title, "body": "",
            "createdAt": 1, "updatedAt": updated_at
        }))
        .expect("a note")
    }

    #[test]
    fn notes_keep_recency_order_without_a_query_and_match_titles_or_slugs_with_one() {
        let notes = [
            note("a", "alpha", "Alpha", 2),
            note("b", "beta", "Beta plan", 3),
        ];
        let paths = |query: &str| -> Vec<String> {
            rank_note_files(&notes, query, NOTE_PICKER_LIMIT)
                .into_iter()
                .map(|ranked| ranked.file.path)
                .collect()
        };
        assert_eq!(paths(""), ["note:b", "note:a"]);
        assert_eq!(paths("plan"), ["note:b"]);
        assert_eq!(paths("alph"), ["note:a"]);
    }

    #[test]
    fn a_note_mentions_by_its_slug_and_is_told_apart_from_a_file_by_its_path() {
        let file = note_as_project_file(&note("n1", "ship-list", "Ship list", 1));
        assert_eq!(file.relative, "note/ship-list");
        assert!(is_note_mention_path(&file.path));
        assert!(!is_note_mention_path("/p/notes.md"));
    }
}
