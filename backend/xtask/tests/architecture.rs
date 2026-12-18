use std::path::Path;
use std::process::Command;

fn check_fixture(name: &str) -> (Option<i32>, Vec<String>) {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name);
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("check-architecture")
        .arg("--root")
        .arg(&root)
        .output()
        .expect("running xtask");
    assert!(
        output.stderr.is_empty(),
        "unexpected stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).expect("utf-8 output");
    (
        output.status.code(),
        stdout.lines().map(str::to_owned).collect(),
    )
}

fn assert_rejects(name: &str, expected: &[&str]) {
    let (code, lines) = check_fixture(name);
    assert_eq!(lines, expected, "fixture {name}");
    assert_eq!(code, Some(1), "fixture {name} must exit 1");
}

#[test]
fn rejects_an_upward_layer_edge() {
    assert_rejects(
        "rejects_an_upward_layer_edge",
        &["architecture: fx-kernel (base) -> fx-host (app) goes up a layer"],
    );
}

#[test]
fn rejects_an_unlisted_edge_inside_a_layer() {
    assert_rejects(
        "rejects_an_unlisted_edge_inside_a_layer",
        &["architecture: fx-git -> fx-files not allowed inside features"],
    );
}

#[test]
fn rejects_a_domain_crate_depending_on_a_product() {
    assert_rejects(
        "rejects_a_domain_crate_depending_on_a_product",
        &["architecture: fx-files (features) -> fx-bot (products) goes up a layer"],
    );
}

#[test]
fn rejects_a_product_depending_on_another_product() {
    assert_rejects(
        "rejects_a_product_depending_on_another_product",
        &["architecture: fx-bot -> fx-coder not allowed inside products"],
    );
}

#[test]
fn rejects_test_support_as_a_normal_dependency() {
    assert_rejects(
        "rejects_test_support_as_a_normal_dependency",
        &["architecture: fx-files -> fx-testkit must be a dev-dependency"],
    );
}

#[test]
fn rejects_members_outside_the_layers() {
    assert_rejects(
        "rejects_members_outside_the_layers",
        &[
            "architecture: [layers] base lists fx-gone, not a workspace member",
            "architecture: fx-stray is in no layer and not listed in [layer-rules.outside]",
            "architecture: fx-tool -> fx-stray not allowed",
        ],
    );
}

#[test]
fn rejects_a_test_in_a_test_free_crate() {
    assert_rejects(
        "rejects_a_test_in_a_test_free_crate",
        &[
            "architecture: crates/base/kernel/src/lib.rs:8 #[test] in fx-kernel, whose [lib] has test = false",
            "architecture: crates/base/kernel/src/lib.rs:13 #[test] in fx-kernel, whose [lib] has test = false",
        ],
    );
}

#[test]
fn rejects_target_os_cfg_outside_its_files() {
    assert_rejects(
        "rejects_target_os_cfg_outside_its_files",
        &[
            "architecture: crates/features/terminal/src/lib.rs:2 cfg(target_os) outside crates/base/platform/**",
            "architecture: crates/features/terminal/src/lib.rs:8 cfg(target_os) outside crates/base/platform/**",
        ],
    );
}

#[test]
fn rejects_unsafe_allow_outside_its_files() {
    assert_rejects(
        "rejects_unsafe_allow_outside_its_files",
        &[
            "architecture: crates/app/host/src/lib.rs:4 allow(unsafe_code) outside crates/base/platform/**",
            "architecture: crates/app/host/src/lib.rs:9 allow(unsafe_code) outside crates/base/platform/**",
        ],
    );
}

#[test]
fn rejects_integration_to_integration() {
    assert_rejects(
        "rejects_integration_to_integration",
        &[
            "architecture: crates/engines/integrations/src/claude/mod.rs:2 fx_integrations::claude -> fx_integrations::codex not allowed",
            "architecture: crates/engines/integrations/src/claude/mod.rs:5 fx_integrations::claude -> fx_integrations::codex not allowed",
        ],
    );
}

#[test]
fn rejects_cross_crate_schema() {
    assert_rejects(
        "rejects_cross_crate_schema",
        &[
            "architecture: crates/core/sessions/src/lib.rs:3 SQL include crates/features/accounts/src/schema.sql, outside its crate's schema files ([schema-files])",
        ],
    );
}

#[test]
fn rejects_sql_outside_schema() {
    assert_rejects(
        "rejects_sql_outside_schema",
        &[
            "architecture: crates/core/sessions/src/extra.sql:1 .sql outside its crate's schema files ([schema-files])",
            "architecture: scripts/seed.sql:1 .sql outside its crate's schema files ([schema-files])",
        ],
    );
}

#[test]
fn rejects_provider_ids_outside_their_provider() {
    assert_rejects(
        "rejects_provider_ids_outside_their_provider",
        &[
            "architecture: crates/core/sessions/src/lib.rs:6 names provider id fx_integrations::claude::ID outside its provider",
            "architecture: crates/core/sessions/src/lib.rs:10 names provider id fx_integrations::claude::ID outside its provider",
            "architecture: crates/core/sessions/src/lib.rs:14 builds a HarnessId from a string literal outside a provider",
            "architecture: crates/features/accounts/src/usage.rs:5 builds a HarnessId from a string literal outside a provider",
        ],
    );
}

#[test]
fn allows_forbidden_reference_in_test_module() {
    let (code, lines) = check_fixture("allows_forbidden_reference_in_test_module");
    assert_eq!(lines, ["architecture: ok (3 files, 0 edges)"]);
    assert_eq!(code, Some(0));
}

#[test]
fn real_workspace_passes() {
    let output = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .arg("check-architecture")
        .output()
        .expect("running xtask");
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success(),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(stdout.starts_with("architecture: ok ("), "{stdout}");
}
