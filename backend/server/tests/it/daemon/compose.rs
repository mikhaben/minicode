use std::path::PathBuf;

use minicode_host::internals::compose::{composed_module_ids, module_ids};

use crate::support::pause;

const PROBE: &str = "MINICODE_COMPOSE_PROBE";

const ORDER: [&str; 27] = [
    "backend",
    "settings",
    "organization",
    "sessions",
    "remote",
    "workspace",
    "git",
    "forges",
    "naming",
    "terminals",
    "monitor",
    "inbox",
    "accounts",
    "context",
    "harness_updates",
    "checkpoints",
    "automations",
    "artifacts",
    "jobs",
    "remote-agents",
    "agents",
    "notifications",
    "push",
    "plugins",
    "minibot",
    "lifecycle",
    "auth",
];

#[test]
fn the_modules_are_built_in_module_order() {
    if std::env::var_os(PROBE).is_none() {
        return pause::run_alone_with(
            module_path!(),
            PROBE,
            "the_modules_are_built_in_module_order",
            &[],
        );
    }
    let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
    let data = root.join("data");
    std::fs::create_dir(&data).unwrap();
    let built = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(composed_module_ids(&data))
        .unwrap();
    assert_eq!(module_ids(), ORDER);
    assert_eq!(built, ORDER);
}
