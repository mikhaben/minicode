#[path = "../src/scan.rs"]
mod scan;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

static NEXT: AtomicU64 = AtomicU64::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new(declarations: &str) -> Self {
        let path = std::env::temp_dir().join(format!(
            "capabilities-rust-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let fixture = Self(path);
        fixture.write(
            "backend/server/schema/protocol.schema.json",
            &json!({
                "methods": {"fixture.called": {"attrs": {"webview": true, "remote": true, "command": false}}},
                "topics": {"fixture.topic": {"attrs": {"webview": true, "remote": true, "command": false}}},
                "clientRequests": {"fixture.request": {}}
            })
            .to_string(),
        );
        fixture.write(
            "backend/crates/core/protocol/src/lib.rs",
            &format!("pub mod fixture; pub use fixture::*; {declarations}"),
        );
        fixture.write("backend/crates/core/protocol/src/fixture.rs", r#"
            pub struct FixtureTopic;
            impl Topic for FixtureTopic { const NAME: &'static str = "fixture.topic"; const ATTRS: Attrs = Attrs::SHARED; }
            pub struct FixtureRequest;
            impl ClientRequestKind for FixtureRequest { const NAME: &'static str = "fixture.request"; }
        "#);
        for app in ["minicode", "minibot"] {
            fixture.write(&format!("desktop/apps/{app}/src/main.rs"), "fn main() {}");
        }
        std::fs::create_dir_all(fixture.0.join("desktop/crates")).expect("fixture crates");
        fixture
    }

    fn write(&self, path: &str, code: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().expect("fixture parent")).expect("fixture directory");
        std::fs::write(path, code).expect("fixture write");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).expect("fixture cleanup");
    }
}

fn account_macro(invocation: &str) -> String {
    format!(
        r#"
        macro_rules! account_method {{
            ($marker:ident, $name:literal, $params:ty, $result:ty) => {{
                pub struct $marker;
                impl Method for $marker {{
                    const NAME: &'static str = $name;
                    const ATTRS: Attrs = Attrs::SHARED;
                    type Params = $params;
                    type Result = $result;
                }}
            }};
        }}
        {invocation}
    "#
    )
}

#[test]
fn macro_markers_keep_nested_types_without_counting_the_declaration() {
    let fixture = Fixture::new(&account_macro(
        r#"
        account_method!(
            FixtureCalled,
            "fixture.called",
            Option<(String, Vec<u8>)>,
            Result<Vec<String>, Error>
        );
    "#,
    ));
    let project = scan::Project::read(&fixture.0).expect("supported macro");
    assert_eq!(
        project.markers["minicode_protocol::FixtureCalled"].name,
        "fixture.called"
    );
    let callers = serde_json::to_value(
        project
            .callers()
            .expect("a marker declaration is not a caller"),
    )
    .expect("witnesses");
    assert_eq!(callers["methods"], json!([]));
}

#[test]
fn changed_macro_shape_and_unknown_declarations_fail_at_their_locator() {
    for invocation in [
        "account_method!(FixtureCalled, NAME, NoParams, NoResult);",
        r#"account_method!(FixtureCalled, "fixture.called", NoParams);"#,
        r#"account_method!(FixtureCalled(NoParams), "fixture.called", NoParams, NoResult);"#,
        r#"unknown_method!(FixtureCalled, "fixture.called", NoParams, NoResult);"#,
    ] {
        let fixture = Fixture::new(&account_macro(invocation));
        let error = scan::Project::read(&fixture.0)
            .err()
            .expect("unsupported metadata must fail");
        assert!(
            error.contains("backend/crates/core/protocol/src/lib.rs:"),
            "{error}"
        );
        assert!(
            error.contains("account_method") || error.contains("unknown_method"),
            "{error}"
        );
    }
    let changed_definition =
        account_macro(r#"account_method!(FixtureCalled, "fixture.called", NoParams, NoResult);"#)
            .replace("Attrs::SHARED", "Attrs::LOCAL");
    let fixture = Fixture::new(&changed_definition);
    let error = scan::Project::read(&fixture.0)
        .err()
        .expect("changed declaration definitions must fail");
    assert!(
        error.contains("unsupported protocol macro definition account_method"),
        "{error}"
    );
}

#[test]
fn macro_attributes_cannot_disagree_with_the_authoritative_schema() {
    let fixture = Fixture::new(&account_macro(
        r#"account_method!(FixtureCalled, "fixture.called", NoParams, NoResult);"#,
    ));
    let path = fixture.0.join("backend/server/schema/protocol.schema.json");
    let mut schema: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("fixture schema"))
            .expect("schema json");
    schema["methods"]["fixture.called"]["attrs"]["webview"] = false.into();
    std::fs::write(path, schema.to_string()).expect("fixture schema update");
    let error = scan::Project::read(&fixture.0)
        .err()
        .expect("attributes must agree");
    assert!(
        error.contains("fixture.called attributes disagree with schema"),
        "{error}"
    );
}

#[test]
fn the_real_accounts_activate_producer_and_concrete_native_caller_are_mapped() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    let project = scan::Project::read(&root).expect("real protocol metadata");
    let marker = &project.markers["minicode_protocol::accounts::AccountsActivate"];
    assert_eq!(marker.name, "accounts.activate");
    assert_eq!(marker.kind, "methods");
    assert!(
        marker
            .source
            .starts_with("backend/crates/core/protocol/src/accounts.rs:")
    );
    let callers = project.callers().expect("native typed call sites");
    assert!(callers["methods"].iter().any(|w| {
        w.name == "accounts.activate"
            && w.source
                .starts_with("desktop/crates/connection/src/accounts/jobs.rs:")
    }));
}
