use super::*;

#[tokio::test]
async fn the_subagent_setting_reaches_the_cli() {
    let lab = Lab::new();
    for (name, off, args) in [
        (
            "off",
            true,
            &["-c", "features.multi_agent=false", "app-server"][..],
        ),
        ("on", false, &["app-server"][..]),
    ] {
        let mut fixture = lab.fixture(name, &scenario_path("05-resume"), Start::Resume);
        fixture.request.disable_builtin_subagents = off;
        let mut direct = Direct::open(fixture.request).await;
        direct.turn(prompt("go on")).await;
        direct.close().await;
        let log = scenario::read_log(&lab.path(&format!("{name}.log"))).expect("log");
        let [(_, started)] = started(&log)[..] else {
            panic!("{name}: {log:?}");
        };
        assert_eq!(started, args, "{name}");
    }
}

#[tokio::test]
async fn the_grant_decides_the_network_of_the_thread_and_its_turns() {
    let lab = Lab::new();
    for (name, granted) in [("lead", true), ("plain", false)] {
        let mut fixture = lab.fixture(name, &scenario_path("05-resume"), Start::Resume);
        if granted {
            fixture.request.grant = Some(agent_grant(|name| lab.path(name)));
        }
        let mut direct = Direct::open(fixture.request).await;
        direct.turn(prompt("go on")).await;
        direct.close().await;
        let log = scenario::read_log(&lab.path(&format!("{name}.log"))).expect("log");
        let policy = if granted {
            json!({"type": "readOnly", "networkAccess": true})
        } else {
            json!({"type": "readOnly"})
        };
        assert_eq!(
            sent(&log, "thread/resume")[0]["sandboxPolicy"],
            policy,
            "{name}"
        );
        assert_eq!(
            sent(&log, "turn/start")[0]["sandboxPolicy"],
            policy,
            "{name}"
        );
    }
}
