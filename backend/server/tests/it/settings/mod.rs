mod service;
mod topic;
mod worktrees;

use std::path::Path;

use minicode_platform::store::Store;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::settings::SCHEMA as SETTINGS_SCHEMA;

pub fn open_store(dir: &Path) -> Store {
    Store::open(
        &dir.join("host.db"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: SETTINGS_SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap()
}
