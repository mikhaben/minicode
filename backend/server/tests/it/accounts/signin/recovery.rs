use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn bad_pastes_leave_the_same_loopback_attempt_available_for_a_valid_https_callback() {
    let provider = FakeProvider::start().await;
    script_claude(&provider);
    let mut daemon = daemon(&provider, &[]);
    daemon.launch();
    let client = daemon.connect().await;
    managing(&client).await;
    let started = start(&client, AccountProvider::Claude, SignInFlow::Loopback)
        .await
        .unwrap();
    let authorize = started.url.as_deref().unwrap();
    let redirect = query(authorize, "redirect_uri");
    let state = query(authorize, "state");
    let pasted = redirect.replacen("http://", "https://", 1);
    for (code, reason) in [
        (format!("{pasted}?code=%00&state={state}"), "code_malformed"),
        (
            format!("{pasted}?code=bad%&state={state}"),
            "code_malformed",
        ),
        (format!("{pasted}?code=bad&state=stale"), "state_mismatch"),
        (
            format!("{pasted}?code=bad&state={state}&state={state}"),
            "code_malformed",
        ),
    ] {
        let Err(CallError::Server(error)) = client
            .call::<AccountsSignInCode>(AccountsSignInCodeParams {
                signin_id: started.signin_id.clone(),
                code,
            })
            .await
        else {
            panic!("invalid callback was accepted")
        };
        assert_eq!(error.reason.as_deref(), Some(reason));
        assert!(provider.bodies("/v1/oauth/token").is_empty());
    }
    client
        .call::<AccountsSignInCode>(AccountsSignInCodeParams {
            signin_id: started.signin_id.clone(),
            code: format!("{pasted}?code=recovered&state={state}"),
        })
        .await
        .unwrap();
    let done = settled(&client, AccountProvider::Claude).await;
    assert_eq!(done.state, SignInState::Succeeded, "{done:?}");
    assert_eq!(done.signin_id, started.signin_id);
    let bodies = provider.bodies("/v1/oauth/token");
    assert_eq!(bodies.len(), 1);
    let exchange: Value = serde_json::from_str(&bodies[0]).unwrap();
    assert_eq!(exchange["redirect_uri"], redirect);
    assert_eq!(exchange["state"], state);
    assert_eq!(exchange["code"], "recovered");
    assert_eq!(claude_records(&daemon).len(), 1);
}
