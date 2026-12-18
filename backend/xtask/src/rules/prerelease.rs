use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use anyhow::{Context, Result};

use super::{files, relative};

const RUNNER: &str = "crates/core/platform/src/store/migrate/";
const DEFAULT_MIGRATIONS: &str = "crates/core/runtime/src/lib.rs";
const LEDGER: &str = "server/tests/fixtures/storage/migrations.txt";
const SCANNED: &[&str] = &["crates", "server/src"];
const BEFORE_RELEASE: &str = "before the first public release a schema changes in place and old databases refuse startup; an owner-requested data-preserving update uses the minicode-owner-db-migration skill; the change that declares the first public release deletes this check (xtask/src/rules/prerelease.rs)";

pub(super) fn violations(root: &Path) -> Result<Vec<(String, usize, String)>> {
    let mut found = Vec::new();
    for scanned in SCANNED {
        let dir = root.join(scanned);
        if !dir.is_dir() {
            continue;
        }
        for extension in ["rs", "sql"] {
            for path in files(root, &dir, extension)? {
                let rel = relative(root, &path);
                let text = fs::read_to_string(&path)
                    .with_context(|| format!("reading {}", path.display()))?;
                found.extend(file_violations(&rel, &text));
            }
        }
    }
    found.extend(ledger_violations(root)?);
    Ok(found)
}

fn file_violations(rel: &str, text: &str) -> Vec<(String, usize, String)> {
    let words = words(text);
    let mut found = Vec::new();
    for pair in words.windows(2) {
        let [(at, first), (_, second)] = pair else {
            continue;
        };
        let line = text[..*at].matches('\n').count() + 1;
        if !rel.starts_with(RUNNER)
            && first.eq_ignore_ascii_case("alter")
            && second.eq_ignore_ascii_case("table")
        {
            found.push((
                rel.to_owned(),
                line,
                format!("ALTER TABLE outside {RUNNER}; {BEFORE_RELEASE}"),
            ));
        }
        if rel != DEFAULT_MIGRATIONS && *first == "const" && *second == "MIGRATIONS" {
            found.push((
                rel.to_owned(),
                line,
                format!("const MIGRATIONS declares migration steps; only the empty default in {DEFAULT_MIGRATIONS} may exist; {BEFORE_RELEASE}"),
            ));
        }
    }
    found
}

fn ledger_violations(root: &Path) -> Result<Vec<(String, usize, String)>> {
    let text = match fs::read_to_string(root.join(LEDGER)) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => return Err(err).with_context(|| format!("reading {LEDGER}")),
    };
    Ok(text
        .lines()
        .enumerate()
        .filter(|(_, entry)| !entry.trim().is_empty() && !entry.starts_with('#'))
        .map(|(index, _)| {
            (
                LEDGER.to_owned(),
                index + 1,
                format!("{LEDGER} records a migration step; {BEFORE_RELEASE}"),
            )
        })
        .collect())
}

fn words(text: &str) -> Vec<(usize, &str)> {
    let mut words = Vec::new();
    let mut start = None;
    for (at, character) in text.char_indices() {
        let in_word = character.is_alphanumeric() || character == '_';
        match (in_word, start) {
            (true, None) => start = Some(at),
            (false, Some(from)) => {
                words.push((from, &text[from..at]));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(from) = start {
        words.push((from, &text[from..]));
    }
    words
}

#[cfg(test)]
mod tests;
