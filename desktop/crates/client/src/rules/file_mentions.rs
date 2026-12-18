use std::collections::{HashMap, HashSet};
use std::ops::Range;

use crate::rules::collation::locale_compare;
use crate::rules::file_ranking::{RankedFile, rank_project_files};
use minicode_display::mentions::{ProjectFile, is_mentionable_relative, with_mention_directories};

use crate::rules::skills::{
    Token, is_blockquote_at, replace_token, slash_token_at, starts_word, token_at, word_end,
};
use minicode_kernel::js_trim;

const MAX_MENTION_QUERY: usize = 120;
pub const MENTION_PICKER_LIMIT: usize = 30;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trigger {
    Mention(Token),
    Slash(Token),
    Automation(Token),
}

pub fn mention_token_at(text: &str, cursor: usize) -> Option<Token> {
    let units = text.encode_utf16().collect::<Vec<_>>();
    let (start, end, typed) = token_at(&units, cursor, b'@')?;
    if typed.contains(&u16::from(b'@')) || typed.len() > MAX_MENTION_QUERY {
        return None;
    }
    Some(Token {
        start,
        end,
        query: String::from_utf16_lossy(typed),
    })
}

pub fn trigger_at(text: &str, cursor: usize, native: bool) -> Option<Trigger> {
    mention_token_at(text, cursor)
        .map(Trigger::Mention)
        .or_else(|| slash_token_at(text, cursor, native).map(Trigger::Slash))
}

const MENTION_TRAILING_PUNCTUATION: &[char] =
    &[',', ';', ':', '!', '?', ')', ']', '}', '"', '\'', '/'];

fn line_location_len(rest: &str) -> usize {
    let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
    let Some(inner) = rest.strip_prefix(" (") else {
        return 0;
    };
    let after = if let Some(lines) = inner.strip_prefix("lines ") {
        let first = digits(lines);
        let Some(dash) = lines[first..]
            .strip_prefix('-')
            .or_else(|| lines[first..].strip_prefix('–'))
        else {
            return 0;
        };
        let second = digits(dash);
        if first == 0 || second == 0 {
            return 0;
        }
        &dash[second..]
    } else if let Some(line) = inner.strip_prefix("line ") {
        let count = digits(line);
        if count == 0 {
            return 0;
        }
        &line[count..]
    } else {
        return 0;
    };
    if after.starts_with(')') {
        rest[..rest.len() - after.len() + 1].encode_utf16().count()
    } else {
        0
    }
}

pub fn mention_spans(text: &str, labels: &HashSet<String>) -> Vec<Range<usize>> {
    if labels.is_empty() {
        return Vec::new();
    }
    let units = text.encode_utf16().collect::<Vec<_>>();
    let mut spans = Vec::new();
    let mut at = 0;
    while at < units.len() {
        if !starts_word(&units, at, b'@') {
            at += 1;
            continue;
        }
        let end = word_end(&units, at + 1);
        if end == at + 1 {
            at += 1;
            continue;
        }
        if !is_blockquote_at(&units, at) {
            let mut label = String::from_utf16_lossy(&units[at + 1..end]);
            while !label.is_empty() && !labels.contains(&label) {
                match label.strip_suffix(MENTION_TRAILING_PUNCTUATION) {
                    Some(peeled) => label.truncate(peeled.len()),
                    None => label.clear(),
                }
            }
            if !label.is_empty() {
                let mention_end = at + 1 + label.encode_utf16().count();
                let rest = String::from_utf16_lossy(&units[mention_end..]);
                spans.push(at..mention_end + line_location_len(&rest));
            }
        }
        at = end;
    }
    spans
}

pub fn replace_mention_token(text: &str, token: &Token, label: &str) -> String {
    replace_token(text, token, '@', label)
}

fn unranked(file: &ProjectFile) -> RankedFile {
    RankedFile {
        file: file.clone(),
        score: 0,
        positions: Vec::new(),
    }
}

pub fn rank_mention_files(
    files: &[ProjectFile],
    query: &str,
    recents: &[String],
    limit: usize,
) -> Vec<RankedFile> {
    let usable: Vec<ProjectFile> = with_mention_directories(files)
        .into_iter()
        .filter(|file| is_mentionable_relative(&file.relative))
        .collect();
    let needle = js_trim(query.trim_end_matches('/'));
    if !needle.is_empty() {
        return rank_project_files(&usable, needle, recents, limit);
    }
    let by_path: HashMap<&str, &ProjectFile> = usable
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let mut seen: HashSet<&str> = HashSet::new();
    let mut out = Vec::new();
    for path in recents {
        let Some(file) = by_path.get(path.as_str()) else {
            continue;
        };
        if !seen.insert(file.path.as_str()) {
            continue;
        }
        out.push(unranked(file));
        if out.len() >= limit {
            return out;
        }
    }
    let mut rest: Vec<&ProjectFile> = usable.iter().collect();
    let depth = |file: &ProjectFile| file.relative.matches('/').count();
    rest.sort_by(|a, b| {
        depth(a)
            .cmp(&depth(b))
            .then_with(|| b.is_dir.cmp(&a.is_dir))
            .then_with(|| locale_compare(&a.relative, &b.relative))
    });
    for file in rest {
        if !seen.insert(file.path.as_str()) {
            continue;
        }
        out.push(unranked(file));
        if out.len() >= limit {
            break;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    fn token(start: usize, end: usize, query: &str) -> Option<Token> {
        Some(Token {
            start,
            end,
            query: query.into(),
        })
    }

    fn pairs(spans: Vec<Range<usize>>) -> Vec<(usize, usize)> {
        spans
            .into_iter()
            .map(|span| (span.start, span.end))
            .collect()
    }

    fn labels() -> HashSet<String> {
        ["Composer.tsx", "apps/web/src/App.tsx", "src"]
            .into_iter()
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn mention_reads_the_at_token_the_cursor_is_in() {
        assert_eq!(mention_token_at("@Comp", 5), token(0, 5, "Comp"));
        assert_eq!(
            mention_token_at("look at @src/App", 16),
            token(8, 16, "src/App")
        );
    }

    #[test]
    fn mention_ignores_emails_mid_word_at_and_a_closed_token() {
        assert_eq!(mention_token_at("nick@example.com", 8), None);
        assert_eq!(mention_token_at("a@b", 3), None);
        assert_eq!(mention_token_at("@App.tsx now", 12), None);
    }

    #[test]
    fn mention_ignores_markdown_blockquotes() {
        let text = "@Composer.tsx\n> @apps/web/src/App.tsx";
        let at = text.find("@apps/web").expect("token") + 4;
        assert_eq!(mention_token_at(text, at), None);
        assert_eq!(mention_token_at(text, 5), token(0, 13, "Comp"));
    }

    #[test]
    fn offsets_are_utf16_so_they_match_the_field() {
        let text = "😀 @src";
        assert_eq!(mention_token_at(text, 7), token(3, 7, "src"));
    }

    #[test]
    fn the_trigger_names_which_picker_the_caret_opens() {
        assert_eq!(
            trigger_at("see @a", 6, false),
            Some(Trigger::Mention(Token {
                start: 4,
                end: 6,
                query: "a".into()
            }))
        );
        assert_eq!(
            trigger_at("/rev", 4, false),
            Some(Trigger::Slash(Token {
                start: 0,
                end: 4,
                query: "rev".into()
            }))
        );
        assert_eq!(trigger_at("plain", 5, false), None);
    }

    #[test]
    fn mention_spans_cover_known_labels_only() {
        assert_eq!(
            pairs(mention_spans("fix @Composer.tsx now", &labels())),
            [(4, 17)]
        );
        assert!(mention_spans("ping @nobody.tsx", &labels()).is_empty());
        assert!(mention_spans("nick@example.com", &labels()).is_empty());
        assert!(mention_spans("fix @Composer.tsx", &HashSet::new()).is_empty());
    }

    #[test]
    fn mention_spans_peel_trailing_punctuation_and_keep_line_locations() {
        assert_eq!(
            pairs(mention_spans("see @Composer.tsx, then", &labels())),
            [(4, 17)]
        );
        let text = "@apps/web/src/App.tsx (lines 115-123)\n\nwhat is this?";
        assert_eq!(pairs(mention_spans(text, &labels())), [(0, 37)]);
        assert_eq!(
            pairs(mention_spans("check @Composer.tsx (line 7)", &labels())),
            [(6, 28)]
        );
        assert_eq!(
            pairs(mention_spans("check @Composer.tsx (lines 7–9)", &labels())),
            [(6, 31)]
        );
        assert_eq!(
            pairs(mention_spans("check @Composer.tsx (line x)", &labels())),
            [(6, 19)]
        );
        assert_eq!(pairs(mention_spans("@src/ next", &labels())), [(0, 4)]);
    }

    #[test]
    fn mention_spans_skip_blockquotes_and_count_utf16() {
        let text = "@Composer.tsx\n> @apps/web/src/App.tsx";
        assert_eq!(pairs(mention_spans(text, &labels())), [(0, 13)]);
        assert_eq!(pairs(mention_spans("😀 @src", &labels())), [(3, 7)]);
    }

    fn fixture() -> Vec<ProjectFile> {
        [
            (
                "App.tsx",
                "/p/apps/desktop/src/App.tsx",
                "apps/desktop/src/App.tsx",
            ),
            ("App.tsx", "/p/apps/web/src/App.tsx", "apps/web/src/App.tsx"),
            (
                "Composer.tsx",
                "/p/src/chrome/Composer.tsx",
                "src/chrome/Composer.tsx",
            ),
            ("read me.md", "/p/docs/read me.md", "docs/read me.md"),
        ]
        .into_iter()
        .map(|(name, path, relative)| ProjectFile {
            name: name.into(),
            path: path.into(),
            relative: relative.into(),
            is_dir: false,
        })
        .collect()
    }

    #[test]
    fn a_picked_mention_replaces_the_typed_token_and_leaves_one_space() {
        assert_eq!(
            replace_mention_token(
                "@Comp",
                &Token {
                    start: 0,
                    end: 5,
                    query: "Comp".into()
                },
                "Composer.tsx"
            ),
            "@Composer.tsx "
        );
        assert_eq!(
            replace_mention_token(
                "x @a y",
                &Token {
                    start: 2,
                    end: 4,
                    query: "a".into()
                },
                "App.tsx"
            ),
            "x @App.tsx y"
        );
        assert_eq!(
            replace_mention_token(
                "é @a",
                &Token {
                    start: 2,
                    end: 4,
                    query: "a".into()
                },
                "App.tsx"
            ),
            "é @App.tsx ",
            "token offsets count UTF-16 units, not bytes"
        );
    }

    #[test]
    fn with_nothing_typed_recents_lead_then_shallow_folders_first() {
        let files = fixture();
        let ranked = rank_mention_files(&files, "", &[files[1].path.clone()], MENTION_PICKER_LIMIT);
        assert_eq!(ranked[0].file.path, files[1].path, "a recent file leads");
        let unrecent = rank_mention_files(&files, "", &[], MENTION_PICKER_LIMIT);
        assert!(
            unrecent[0].file.is_dir,
            "folders come before files at the same depth"
        );
        let dirs: Vec<&str> = unrecent
            .iter()
            .filter(|ranked| ranked.file.is_dir)
            .map(|ranked| ranked.file.relative.as_str())
            .collect();
        for folder in ["apps", "docs", "src", "src/chrome"] {
            assert!(dirs.contains(&folder), "{folder} is offered");
        }
    }

    #[test]
    fn a_query_fuzzy_matches_spaced_names_and_folders_and_ignores_a_trailing_slash() {
        let files = fixture();
        let first = |query: &str| {
            rank_mention_files(&files, query, &[], MENTION_PICKER_LIMIT)
                .first()
                .map(|ranked| (ranked.file.relative.clone(), ranked.file.is_dir))
        };
        assert_eq!(first("read"), Some(("docs/read me.md".into(), false)));
        assert_eq!(
            first("compo"),
            Some(("src/chrome/Composer.tsx".into(), false))
        );
        assert_eq!(first("chrome"), Some(("src/chrome".into(), true)));
        assert_eq!(first("src/"), Some(("src".into(), true)));
    }
}
