use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use toml::{Table, Value};

const NODE_ROWS: [(&str, usize); 3] = [("method", 254), ("topic", 23), ("client_method", 7)];

const NEW_KINDS: [&str; 3] = ["method", "topic", "client_request"];

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .to_path_buf()
}

fn active_decisions() -> BTreeSet<u32> {
    include_str!("../fixtures/inventory/active-decisions.txt")
        .split_whitespace()
        .map(|id| id.parse().expect("active decision IDs are integers"))
        .collect()
}

fn string<'a>(row: &'a Table, key: &str) -> Option<&'a str> {
    row.get(key).and_then(Value::as_str)
}

fn violations(inventory: &Table, active: &BTreeSet<u32>) -> Vec<String> {
    let mut found = Vec::new();
    for key in inventory.keys() {
        if !matches!(key.as_str(), "method" | "topic" | "client_method" | "new") {
            found.push(format!("unknown table [[{key}]]"));
        }
    }
    for (kind, _) in NODE_ROWS {
        let mut seen = BTreeSet::new();
        for (index, row) in rows(inventory, kind).iter().enumerate() {
            let at = format!("[[{kind}]] #{}", index + 1);
            let Some(node) = string(row, "node") else {
                found.push(format!("{at} has no node name"));
                continue;
            };
            let at = format!("[[{kind}]] {node}");
            if !seen.insert(node.to_owned()) {
                found.push(format!("{at} appears twice"));
            }
            for key in row.keys() {
                if !matches!(
                    key.as_str(),
                    "node" | "rust" | "merged" | "dropped" | "task"
                ) {
                    found.push(format!("{at} has an unknown key {key}"));
                }
            }
            let mappings: Vec<&str> = ["rust", "merged", "dropped"]
                .into_iter()
                .filter(|key| row.contains_key(*key))
                .collect();
            if mappings.len() > 1 {
                found.push(format!("{at} maps through {}", mappings.join(" and ")));
            }
            if !mappings.is_empty() && string(row, "task").is_none() {
                found.push(format!("{at} is mapped without a task"));
            }
            for key in &mappings {
                if string(row, key).is_none_or(str::is_empty) {
                    found.push(format!("{at} has an empty or non-string {key}"));
                }
            }
            if let Some(dropped) = string(row, "dropped")
                && let Some(problem) = drop_problem(dropped, active)
            {
                found.push(format!("{at} {problem}"));
            }
        }
    }
    for (index, row) in rows(inventory, "new").iter().enumerate() {
        let at = format!(
            "[[new]] {}",
            string(row, "rust").map_or_else(|| format!("#{}", index + 1), str::to_owned)
        );
        for key in ["rust", "kind", "task"] {
            if string(row, key).is_none() {
                found.push(format!("{at} has no {key}"));
            }
        }
        if let Some(kind) = string(row, "kind")
            && !NEW_KINDS.contains(&kind)
        {
            found.push(format!("{at} has kind {kind}, not one of {NEW_KINDS:?}"));
        }
    }
    found
}

fn drop_problem(dropped: &str, active: &BTreeSet<u32>) -> Option<String> {
    let Some((id, reason)) = dropped.split_once(':') else {
        return Some(format!("drop {dropped:?} doesn't start with D<n>:"));
    };
    let Some(number) = id
        .strip_prefix('D')
        .and_then(|digits| digits.parse::<u32>().ok())
    else {
        return Some(format!("drop {dropped:?} doesn't start with D<n>:"));
    };
    if !active.contains(&number) {
        return Some(format!(
            "drop cites D{number}, which isn't an active decision in tests/fixtures/inventory/active-decisions.txt"
        ));
    }
    if reason.trim().is_empty() {
        return Some(format!("drop {dropped:?} gives no reason"));
    }
    None
}

fn rows<'a>(inventory: &'a Table, kind: &str) -> Vec<&'a Table> {
    match inventory.get(kind) {
        None => Vec::new(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_table().expect("each row is a table"))
            .collect(),
        Some(_) => panic!("{kind} is not an array of tables"),
    }
}

#[test]
fn shape() {
    let text = std::fs::read_to_string(repo().join("docs/capabilities.toml")).unwrap();
    let inventory: Table = toml::from_str(&text).unwrap();
    let active = active_decisions();

    let counts: BTreeMap<&str, usize> = NODE_ROWS
        .iter()
        .map(|(kind, _)| (*kind, rows(&inventory, kind).len()))
        .collect();
    assert_eq!(counts, BTreeMap::from(NODE_ROWS));
    let found = violations(&inventory, &active);
    assert!(
        found.is_empty(),
        "docs/capabilities.toml:\n{}",
        found.join("\n")
    );
}

#[test]
fn drop_citations_require_an_active_decision() {
    let active = active_decisions();
    for id in [5, 65, 68, 80, 104] {
        assert_eq!(drop_problem(&format!("D{id}: replaced"), &active), None);
    }
    for id in [1, 19, 30, 9999] {
        assert_eq!(
            drop_problem(&format!("D{id}: replaced"), &active),
            Some(format!(
                "drop cites D{id}, which isn't an active decision in tests/fixtures/inventory/active-decisions.txt"
            ))
        );
    }
    assert_eq!(
        drop_problem("D65: ", &active).as_deref(),
        Some("drop \"D65: \" gives no reason")
    );
}

#[test]
fn bad_rows_are_named() {
    let active = BTreeSet::from([65, 80]);
    let inventory: Table = toml::from_str(
        r#"
        [[method]]
        node = "a.one"
        rust = "a.one"
        merged = "a.all"
        task = "2.1"

        [[method]]
        node = "a.one"

        [[method]]
        node = "a.two"
        dropped = "D19: superseded"
        task = "2.1"

        [[method]]
        node = "a.three"
        dropped = "no decision"
        task = "2.1"

        [[topic]]
        node = "t.one"
        rust = "t.one"

        [[client_method]]
        node = "ui.revealPath"
        droped = "D80: no caller"

        [[new]]
        rust = "auth.ticket"
        kind = "endpoint"
        "#,
    )
    .unwrap();
    assert_eq!(
        violations(&inventory, &active),
        [
            "[[method]] a.one maps through rust and merged",
            "[[method]] a.one appears twice",
            "[[method]] a.two drop cites D19, which isn't an active decision in tests/fixtures/inventory/active-decisions.txt",
            "[[method]] a.three drop \"no decision\" doesn't start with D<n>:",
            "[[topic]] t.one is mapped without a task",
            "[[client_method]] ui.revealPath has an unknown key droped",
            "[[new]] auth.ticket has no task",
            "[[new]] auth.ticket has kind endpoint, not one of [\"method\", \"topic\", \"client_request\"]",
        ]
    );
}

struct Registered {
    methods: BTreeSet<String>,
    topics: BTreeSet<String>,
    requests: BTreeSet<String>,
}

impl Registered {
    fn from_document(document: &serde_json::Value) -> Registered {
        let names = |table: &str| -> BTreeSet<String> {
            document[table]
                .as_object()
                .unwrap_or_else(|| panic!("the API document has no {table} table"))
                .keys()
                .cloned()
                .collect()
        };
        Registered {
            methods: names("methods"),
            topics: names("topics"),
            requests: names("clientRequests"),
        }
    }
}

fn unregistered(inventory: &Table, registered: &Registered) -> Vec<String> {
    let mut found = Vec::new();
    let check =
        |found: &mut Vec<String>, at: String, name: &str, table: &BTreeSet<String>, what: &str| {
            if !table.contains(name) {
                found.push(format!(
                    "{at} maps to {name}, which is no registered {what}"
                ));
            }
        };
    for (kind, table, what) in [
        ("method", &registered.methods, "method"),
        ("topic", &registered.topics, "topic"),
    ] {
        for row in rows(inventory, kind) {
            let node = string(row, "node").unwrap_or("?");
            if let Some(name) = string(row, "rust") {
                check(&mut found, format!("[[{kind}]] {node}"), name, table, what);
            }
        }
    }
    for row in rows(inventory, "client_method") {
        let node = string(row, "node").unwrap_or("?");
        if let Some(name) = string(row, "rust") {
            match name.strip_prefix("client.requests:") {
                Some(request) => check(
                    &mut found,
                    format!("[[client_method]] {node}"),
                    request,
                    &registered.requests,
                    "client request",
                ),
                None => found.push(format!(
                    "[[client_method]] {node} maps to {name}, not client.requests:<kind>"
                )),
            }
        }
    }
    for row in rows(inventory, "new") {
        let (Some(name), Some(kind)) = (string(row, "rust"), string(row, "kind")) else {
            continue;
        };
        let (table, what) = match kind {
            "method" => (&registered.methods, "method"),
            "topic" => (&registered.topics, "topic"),
            "client_request" => (&registered.requests, "client request"),
            _ => continue,
        };
        check(&mut found, format!("[[new]] {name}"), name, table, what);
    }
    found
}

#[test]
fn every_mapped_name_is_registered() {
    let text = std::fs::read_to_string(repo().join("docs/capabilities.toml")).unwrap();
    let inventory: Table = toml::from_str(&text).unwrap();
    let registered = Registered::from_document(&minicode_host::api_document());
    let found = unregistered(&inventory, &registered);
    assert!(
        found.is_empty(),
        "docs/capabilities.toml:\n{}",
        found.join("\n")
    );
}

#[test]
fn unregistered_names_are_named() {
    let names = |list: &[&str]| list.iter().map(|name| (*name).to_owned()).collect();
    let registered = Registered {
        methods: names(&["a.one"]),
        topics: names(&["t.one"]),
        requests: names(&["ask"]),
    };
    let inventory: Table = toml::from_str(
        r#"
        [[method]]
        node = "a.one"
        rust = "a.one"
        task = "2.1"

        [[method]]
        node = "a.two"
        rust = "a.gone"
        task = "2.1"

        [[topic]]
        node = "t.one"
        rust = "a.one"
        task = "2.1"

        [[client_method]]
        node = "ui.ask"
        rust = "client.requests:tell"
        task = "2.1"

        [[client_method]]
        node = "ui.other"
        rust = "ask"
        task = "2.1"

        [[new]]
        rust = "t.one"
        kind = "topic"
        task = "2.1"

        [[new]]
        rust = "ask"
        kind = "method"
        task = "2.1"
        "#,
    )
    .unwrap();
    assert_eq!(
        unregistered(&inventory, &registered),
        [
            "[[method]] a.two maps to a.gone, which is no registered method",
            "[[topic]] t.one maps to a.one, which is no registered topic",
            "[[client_method]] ui.ask maps to tell, which is no registered client request",
            "[[client_method]] ui.other maps to ask, not client.requests:<kind>",
            "[[new]] ask maps to ask, which is no registered method",
        ]
    );
}
