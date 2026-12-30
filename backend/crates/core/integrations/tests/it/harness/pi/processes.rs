use super::*;

#[tokio::test]
async fn only_a_launch_pi_cannot_change_in_place_replaces_its_process() {
    let lab = Lab::new();
    let mut first = vec![expect_args(&["--mode", "rpc"])];
    first.extend(state_lines("pi-s1", MODEL, "medium"));
    let dir = lab.scenarios("launch", &[first]);
    let run = open(&lab, "turn", &dir, config()).await;
    let replaces =
        |config: &TurnConfig, instructions| run.session.replaces_process(config, instructions);
    let other_model = TurnConfig {
        model: Some("anthropic/claude-opus-5".into()),
        model_settings: BTreeMap::from([("thinking".to_owned(), "high".to_owned())]),
        ..config()
    };
    assert!(!replaces(&config(), None));
    assert!(!replaces(&other_model, None));
    assert!(replaces(&full_access(), None));
    assert!(replaces(&config(), Some("Plan before you edit")));
    run.close().await;
}
