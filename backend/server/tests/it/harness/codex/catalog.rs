use super::*;

#[tokio::test]
async fn the_catalog_lists_every_page() {
    let lab = Lab::new();
    let ctx = CatalogContext {
        binary: fake_harness(),
        env: lab.env(&scenario_path("23-catalog"), &lab.path("catalog.log")),
        cwd: lab.cwd(),
        guard: guard(),
        state_dir: lab.path("state"),
    };
    let models = tokio::time::timeout(TIMEOUT, codex::harness().catalog(ctx))
        .await
        .expect("catalog in time")
        .expect("catalog");
    let named: Vec<(&str, &str)> = models
        .iter()
        .map(|m| (m.id.as_str(), m.name.as_str()))
        .collect();
    assert_eq!(
        named,
        [
            ("gpt-6-astra", "GPT-6-Astra"),
            ("gpt-5.6-terra", "GPT-5.6-Terra"),
            ("gpt-5.6-sol", "GPT-5.6-Sol"),
        ]
    );
    let settings: Vec<&str> = models[0].settings.iter().map(|s| s.id.as_str()).collect();
    assert_eq!(settings, ["reasoningEffort", "serviceTier"]);
    assert_eq!(models[0].settings[0].default, "medium");
    let log = scenario::read_log(&lab.path("catalog.log")).expect("log");
    let pids = scenario::logged_pids(&log);
    for pid in pids {
        assert!(
            !process_alive(pid).await.expect("ps"),
            "{pid} outlived the catalog"
        );
    }
}
