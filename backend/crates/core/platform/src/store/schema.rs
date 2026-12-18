use super::{APPLICATION_ID, ModuleSchema, StoreError};
use rusqlite::Connection;
use std::path::Path;

pub(crate) fn check_application_id(conn: &Connection, path: &Path) -> Result<bool, StoreError> {
    let application_id: i32 = conn.query_row("PRAGMA application_id", [], |row| row.get(0))?;
    if application_id == APPLICATION_ID {
        return Ok(false);
    }
    let objects: i64 =
        conn.query_row("SELECT count(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if application_id == 0 && objects == 0 {
        return Ok(true);
    }
    Err(StoreError::ForeignDatabase {
        path: path.to_owned(),
        application_id,
    })
}

type Object = (String, String, String, Option<String>);

fn objects(conn: &Connection) -> Result<Vec<Object>, rusqlite::Error> {
    let mut stmt = conn.prepare(
        "SELECT type, name, tbl_name, sql FROM sqlite_schema
        WHERE name != '_migrations' AND tbl_name != '_migrations'
        AND name != 'sqlite_sequence' AND name NOT GLOB 'sqlite_stat*'
        ORDER BY type, name, tbl_name",
    )?;
    stmt.query_map([], |row| {
        Ok((
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get::<_, Option<String>>(3)?.map(|sql| normalize(&sql)),
        ))
    })?
    .collect()
}

pub(crate) fn compare(
    conn: &Connection,
    path: &Path,
    modules: &[ModuleSchema],
) -> Result<(), StoreError> {
    let started = std::time::Instant::now();
    let fresh = Connection::open_in_memory()?;
    for module in modules {
        fresh
            .execute_batch(module.schema)
            .map_err(|source| StoreError::Schema {
                path: path.to_owned(),
                source,
            })?;
    }
    let actual = objects(conn)?;
    let expected = objects(&fresh)?;
    let matches = actual == expected;
    tracing::debug!(
        event = "store.schema_compare",
        elapsed_ns = started.elapsed().as_nanos() as u64,
        "compared the database with the current module schemas"
    );
    if matches {
        return Ok(());
    }
    let first = actual
        .iter()
        .zip(&expected)
        .position(|(a, b)| a != b)
        .unwrap_or(actual.len().min(expected.len()));
    Err(StoreError::SchemaDrift {
        path: path.to_owned(),
        diff: format!(
            "stored {:?}; expected {:?}",
            actual.get(first),
            expected.get(first)
        ),
    })
}

pub(crate) fn normalize(sql: &str) -> String {
    let chars: Vec<char> = sql.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut space = false;
    let mut tokens = Vec::new();
    while i < chars.len() {
        let c = chars[i];
        if c.is_whitespace() {
            space = true;
            i += 1;
            continue;
        }
        if c == '-' && chars.get(i + 1) == Some(&'-') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            space = true;
            continue;
        }
        if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            i = (i + 2).min(chars.len());
            space = true;
            continue;
        }
        let punctuation = matches!(c, '(' | ')' | ',');
        if space && !out.is_empty() && !punctuation && !out.ends_with(['(', ')', ',']) {
            out.push(' ');
        }
        space = false;
        if matches!(c, '\'' | '"' | '`' | '[') {
            let start = i;
            let end = if c == '[' { ']' } else { c };
            i += 1;
            while i < chars.len() {
                if chars[i] == end {
                    i += 1;
                    if c != '[' && chars.get(i) == Some(&end) {
                        i += 1;
                        continue;
                    }
                    break;
                }
                i += 1;
            }
            let inner = &chars[start + 1..i.saturating_sub(1)];
            if c == '"'
                && identifier_position(&tokens)
                && !inner.is_empty()
                && (inner[0].is_ascii_alphabetic() || inner[0] == '_')
                && inner.iter().all(|c| c.is_ascii_alphanumeric() || *c == '_')
            {
                out.extend(inner);
            } else {
                out.extend(&chars[start..i]);
            }
            tokens.push(
                chars[start..i]
                    .iter()
                    .collect::<String>()
                    .to_ascii_uppercase(),
            );
        } else {
            let start = i;
            i += 1;
            if c.is_alphanumeric() || matches!(c, '_' | '$') {
                while i < chars.len()
                    && (chars[i].is_alphanumeric() || matches!(chars[i], '_' | '$'))
                {
                    i += 1;
                }
            }
            out.extend(&chars[start..i]);
            tokens.push(
                chars[start..i]
                    .iter()
                    .collect::<String>()
                    .to_ascii_uppercase(),
            );
        }
    }
    out
}

fn identifier_position(tokens: &[String]) -> bool {
    if tokens.last().is_some_and(|token| token == "REFERENCES") {
        return true;
    }
    let mut header = tokens.iter().map(String::as_str);
    if header.next() != Some("CREATE") {
        return false;
    }
    let mut kind = header.next();
    if kind == Some("UNIQUE") {
        kind = header.next();
        if kind != Some("INDEX") {
            return false;
        }
    }
    if !matches!(kind, Some("TABLE" | "INDEX" | "VIEW" | "TRIGGER")) {
        return false;
    }
    let mut remaining: Vec<_> = header.collect();
    if remaining.starts_with(&["IF", "NOT", "EXISTS"]) {
        remaining.drain(..3);
    }
    if remaining.is_empty() {
        return true;
    }
    matches!(kind, Some("INDEX" | "TRIGGER"))
        && remaining.last() == Some(&"ON")
        && remaining.iter().filter(|token| **token == "ON").count() == 1
}
