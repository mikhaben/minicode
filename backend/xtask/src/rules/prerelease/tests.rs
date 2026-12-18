use std::fs;
use std::path::Path;

use super::violations;

fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = root.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    root
}

fn found(root: &Path) -> Vec<(String, usize)> {
    violations(root)
        .unwrap()
        .into_iter()
        .map(|(file, line, rule)| {
            assert!(rule.contains("before the first public release a schema changes in place and old databases refuse startup; an owner-requested data-preserving update uses the minicode-owner-db-migration skill; the change that declares the first public release deletes this check"), "{rule}");
            (file, line)
        })
        .collect()
}

const DEFAULT: &str = "pub trait Module {\n    const MIGRATIONS: &'static [Migration] = &[];\n}\n";
const LEDGER_HEADER: &str =
    "# module version name sha256. No steps until the first public release.\n";

#[test]
fn today_s_shape_passes_the_runner_its_tests_and_the_empty_default() {
    let root = tree(&[
        ("crates/core/runtime/src/lib.rs", DEFAULT),
        (
            "crates/core/platform/src/store/migrate/tests.rs",
            "const STEP: &str = \"ALTER TABLE items ADD COLUMN extra TEXT;\";\n",
        ),
        (
            "crates/features/git/src/lib.rs",
            "impl Module for Git {\n    const SCHEMA: &'static str = SCHEMA;\n}\n",
        ),
        (
            "server/tests/fixtures/storage/migrations.txt",
            LEDGER_HEADER,
        ),
    ]);
    assert_eq!(found(root.path()), []);
}

#[test]
fn a_module_that_declares_migration_steps_is_rejected() {
    let root = tree(&[
        ("crates/core/runtime/src/lib.rs", DEFAULT),
        (
            "crates/features/git/src/lib.rs",
            "impl Module for Git {\n    const ID: ModuleId = \"git\";\n    const MIGRATIONS: &'static [Migration] = &[STEP];\n}\n",
        ),
    ]);
    assert_eq!(
        found(root.path()),
        [("crates/features/git/src/lib.rs".to_owned(), 3)]
    );
}

#[test]
fn alter_table_outside_the_runner_is_rejected_in_any_case_or_spacing() {
    let root = tree(&[
        (
            "crates/core/sessions/src/schema.sql",
            "CREATE TABLE a(id INTEGER);\nalter\n  table a ADD COLUMN b TEXT;\n",
        ),
        (
            "server/src/daemon/upgrade.rs",
            "const FIX: &str = \"ALTER TABLE a RENAME TO b\";\n",
        ),
        (
            "crates/core/platform/src/store/migrate.rs",
            "const X: &str = \"ALTER TABLE x\";\n",
        ),
    ]);
    assert_eq!(
        found(root.path()),
        [
            ("crates/core/platform/src/store/migrate.rs".to_owned(), 1),
            ("crates/core/sessions/src/schema.sql".to_owned(), 2),
            ("server/src/daemon/upgrade.rs".to_owned(), 1),
        ]
    );
}

#[test]
fn a_recorded_migration_step_is_rejected() {
    let root = tree(&[(
        "server/tests/fixtures/storage/migrations.txt",
        &format!("{LEDGER_HEADER}\nsessions 1 add_extra 0123abcd\n"),
    )]);
    assert_eq!(
        found(root.path()),
        [("server/tests/fixtures/storage/migrations.txt".to_owned(), 3)]
    );
}
