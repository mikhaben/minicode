use minicode_protocol::HarnessId;
use minicode_protocol::accounts::{AccountProvider, AccountsAddToken, AccountsAddTokenParams};
use minicode_protocol::sessions::{ModelsList, ModelsListParams};
use serde_json::json;

use super::signin::{FakeProvider, managing};
use crate::support::daemon::{Daemon, wait_for_file};
use crate::support::fake::Fake;

#[tokio::test(flavor = "multi_thread")]
async fn an_account_mutation_leaves_other_harness_catalogs_unchanged() {
    let provider = FakeProvider::start().await;
    let fake = Fake::new("codex", &[]).with_catalog("codex/23-catalog.jsonl");
    let mut options = fake.options();
    let point = "accounts.op.before_finish";
    options
        .env
        .push(("MINICODE_TEST_PAUSE".into(), point.into()));
    options
        .env
        .push(("MINICODE_TEST_PROVIDER_BASE".into(), provider.base()));
    let daemon = Daemon::start(options);
    let client = daemon.connect().await;
    managing(&client).await;
    let list = || ModelsListParams {
        project_id: None,
        harnesses: Some(vec![HarnessId::new("codex")]),
    };
    let first = client.call::<ModelsList>(list()).await.unwrap();
    assert!(first.errors.is_empty() && !first.models[&HarnessId::new("codex")].is_empty());
    assert_eq!(client.call::<ModelsList>(list()).await.unwrap(), first);
    let catalog = fake.catalog_path(1).parent().unwrap().join("catalog.jsonl");
    let scenario = std::fs::read_to_string(&catalog).unwrap();
    std::fs::write(
        &catalog,
        scenario.replace("GPT-5.6-Terra", "Catalog after account change"),
    )
    .unwrap();
    provider.script("/zen/go/v1/usage", 200, json!({}));
    let pause = daemon.sandbox().root().join("pause");
    let reached = pause.join(format!("{point}.reached"));
    let paused = async {
        tokio::task::spawn_blocking(move || wait_for_file(&reached))
            .await
            .unwrap();
        assert_eq!(client.call::<ModelsList>(list()).await.unwrap(), first);
        assert_eq!(fake.catalog_starts().len(), 1);
        std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
    };
    let (added, ()) = tokio::join!(
        client.call::<AccountsAddToken>(AccountsAddTokenParams {
            provider: AccountProvider::Opencode,
            token: "sk-go-catalog-invalidation".into(),
        }),
        paused
    );
    added.unwrap();
}
