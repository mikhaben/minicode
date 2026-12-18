use super::*;

#[tokio::test]
async fn full_access_policy_preserves_tool_denies_with_both_subagent_settings() {
    for off in [false, true] {
        let direct = Direct::new();
        let source = direct.lab.scenario("11-full-access-denies");
        let source = std::fs::read_to_string(source).unwrap();
        let deny = json!({"action":"read","resource":"*","effect":"deny"});
        let mut expected = vec![
            json!({"action":"*","resource":"*","effect":"allow"}),
            deny.clone(),
        ];
        if off {
            expected.push(json!({"action":"subagent","resource":"*","effect":"deny"}));
        }
        let mut lines = Vec::new();
        let mut agents = false;
        for line in source.lines() {
            let mut step: Value = serde_json::from_str(line).unwrap();
            if step.pointer("/expect_http/path").and_then(Value::as_str) == Some("/api/agent") {
                agents = true;
            }
            if agents && step.get("http_respond").is_some() {
                step["http_respond"]["body"]["data"] = json!([{"id":"build","permissions":[deny]}]);
                agents = false;
            }
            if step.pointer("/expect_http/method").and_then(Value::as_str) == Some("PATCH") {
                step["expect_http"]["body"]["permissions"] = json!(expected);
            }
            lines.push(step.to_string());
        }
        let path = direct.lab.path("full-access-tool-denies.jsonl");
        std::fs::write(&path, lines.join("\n")).unwrap();
        let config = TurnConfig {
            runtime_mode: RuntimeMode::FullAccess,
            ..model()
        };
        let mut request = direct
            .lab
            .request("direct", &path, config.clone(), Start::Fresh);
        request.disable_builtin_subagents = off;
        let opened = open(request).await.unwrap();
        let mut seen = collect(opened.signals);
        assert_eq!(
            opened
                .session
                .submit(TurnInput {
                    config,
                    ..prompt("contract turn")
                })
                .await,
            Admission::Accepted
        );
        wait_for(&mut seen, is_settled).await;
        opened.session.close().await;
        let log = direct.log();
        assert_eq!(starts(&log).len(), 1);
        let policies: Vec<_> = requests(&log)
            .iter()
            .filter(|request| request.method == "PATCH")
            .map(|request| request.body.clone())
            .collect();
        assert_eq!(policies, vec![json!({"permissions":expected})]);
    }
}

#[tokio::test]
async fn the_subagent_setting_reaches_the_server() {
    let theirs = r#"{"mcp":{"servers":{}}}"#;
    for off in [true, false] {
        let direct = Direct::new();
        let mut req = direct.request("01-plain-turn", model(), Start::Fresh);
        req.disable_builtin_subagents = off;
        req.env
            .0
            .insert("OPENCODE_CONFIG_CONTENT".into(), theirs.into());
        req.env.0.insert(
            LOGGED_ENV_ENV.into(),
            format!("{},OPENCODE_CONFIG_CONTENT", PASSWORDS.join(",")).into(),
        );
        let opened = open(req).await.expect("open");
        opened.session.close().await;
        let log = direct.log();
        let [(_, env)] = starts(&log)
            .into_iter()
            .filter(|(args, _)| args.first().map(String::as_str) == Some("serve"))
            .collect::<Vec<_>>()[..]
        else {
            panic!("one server start in {log:?}");
        };
        let content: Value =
            serde_json::from_str(&env["OPENCODE_CONFIG_CONTENT"]).expect("JSON content");
        let expected = if off {
            json!({
                "mcp": {"servers": {}},
                "permissions": [{"action": "subagent", "resource": "*", "effect": "deny"}],
            })
        } else {
            json!({"mcp": {"servers": {}}})
        };
        assert_eq!(content, expected, "{off}");
    }
}
