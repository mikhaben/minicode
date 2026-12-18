use std::sync::Arc;

use minicode_harness::api::Harness;
use minicode_integrations::{claude, codex, opencode, pi};

use minicode_platform::process::LoginEnvironment;
use minicode_protocol::HarnessId;
use minicode_protocol::settings::SettingChange;
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::launcher::ProcessLauncher;

use super::Fixture;

#[tokio::test]
async fn only_claude_follows_the_hooks_setting() {
    let fixture = Fixture::new().await;
    let settings = fixture.settings();
    let harnesses: Vec<Arc<dyn Harness>> = vec![
        Arc::from(claude::harness()),
        Arc::from(codex::harness()),
        Arc::from(opencode::harness()),
        Arc::from(pi::harness()),
    ];
    let launcher = ProcessLauncher::new(
        harnesses,
        settings.clone(),
        Arc::new(LoginEnvironment::new(None, true)),
        crate::support::guard(),
        fixture.sandbox.root().join("data"),
        None,
    );
    let hooks = |harness: HarnessId| {
        let mut value = fixture.session("s1", Vec::new());
        value.session.harness = harness;
        let launcher = &launcher;
        async move {
            launcher
                .applied_config(&value.session)
                .await
                .unwrap()
                .user_hooks
        }
    };
    let others = [
        HarnessId::new("codex"),
        HarnessId::new("opencode"),
        HarnessId::new("pi"),
    ];
    for on in [true, false] {
        settings
            .set(SettingChange::ProvidersClaudeHooks(on))
            .await
            .unwrap();
        assert_eq!(hooks(HarnessId::new("claude")).await, on);
        for harness in others {
            assert!(!hooks(harness).await, "{harness:?} with the setting {on}");
        }
    }
}

#[tokio::test]
async fn every_harness_but_pi_follows_the_subagent_setting() {
    let fixture = Fixture::new().await;
    let settings = fixture.settings();
    let harnesses: Vec<Arc<dyn Harness>> = vec![
        Arc::from(claude::harness()),
        Arc::from(codex::harness()),
        Arc::from(opencode::harness()),
        Arc::from(pi::harness()),
    ];
    let launcher = ProcessLauncher::new(
        harnesses,
        settings.clone(),
        Arc::new(LoginEnvironment::new(None, true)),
        crate::support::guard(),
        fixture.sandbox.root().join("data"),
        None,
    );
    let off = |harness: HarnessId| {
        let mut value = fixture.session("s1", Vec::new());
        value.session.harness = harness;
        let launcher = &launcher;
        async move {
            launcher
                .applied_config(&value.session)
                .await
                .unwrap()
                .disable_builtin_subagents
        }
    };
    let governed = [
        HarnessId::new("claude"),
        HarnessId::new("codex"),
        HarnessId::new("opencode"),
    ];
    for on in [true, false] {
        settings
            .set(SettingChange::AgentsDisableBuiltinSubagents(on))
            .await
            .unwrap();
        for harness in governed {
            assert_eq!(off(harness).await, on, "{harness:?} with the setting {on}");
        }
        assert!(!off(HarnessId::new("pi")).await, "pi with the setting {on}");
    }
}
