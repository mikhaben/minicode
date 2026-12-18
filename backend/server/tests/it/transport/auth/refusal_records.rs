use super::*;

#[tokio::test]
async fn http_tickets_pairing_and_refusals_are_recorded() {
    use minicode_host::internals::logging::RECORD_BYTES;
    let captured = crate::support::logs::Captured::install();
    let host = AuthHost::start().await;
    let paired = host.pair().await;
    captured
        .wait_for("auth.pair.completed", |record| {
            record["outcome"] == "paired"
        })
        .await;
    let authorization = format!("Bearer {}", paired.device_token);
    let answer = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[("Authorization", &authorization)],
        "",
    )
    .await;
    assert_eq!(answer.status, StatusCode::OK, "{}", answer.body);
    let ticket: WebviewTicket = serde_json::from_value(answer.body).unwrap();
    let mut raw = device_raw(host.port, &ticket.ticket, None).await;
    let welcome = raw.hello("phone-client").await;
    let connection_id = welcome.connection_id.unwrap();
    let issued = captured
        .wait_for("auth.ticket.completed", |record| record["via"] == "http")
        .await;
    assert_eq!(
        (issued["device_id"].as_str(), issued["outcome"].as_str()),
        (Some(paired.device_id.as_str()), Some("issued"))
    );
    let opened = captured
        .wait_for("connection.opened", |record| {
            record["connection_id"] == connection_id.as_str()
        })
        .await;
    assert_eq!(opened["device_id"], paired.device_id.as_str());
    drop(raw);
    captured
        .wait_for("connection.ended", |record| {
            record["connection_id"] == connection_id.as_str()
        })
        .await;

    let refused = http(
        host.port,
        "POST",
        "/auth/ticket",
        &[("Authorization", "Bearer wrong-token")],
        "",
    )
    .await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    let record = captured
        .wait_for("auth.ticket.completed", |record| {
            record["outcome"] == "refused"
        })
        .await;
    assert_eq!(record["reason"], "invalid_device_token");
    assert_eq!(
        upgrade(host.port, "/ws", Some(ORIGIN), &offer("unknown-ticket")).await,
        StatusCode::UNAUTHORIZED
    );
    let record = captured
        .wait_for("connection.refused", |record| {
            record["reason"] == "ticket_invalid"
        })
        .await;
    assert_eq!(
        (record["status"].as_u64(), record["via"].as_str()),
        (Some(401), Some("webview"))
    );
    let reused = http(
        host.port,
        "POST",
        "/auth/pair",
        &[("Content-Type", "application/json")],
        &json!({"code": "no-such-code", "device": {"name": "phone", "kind": "mobile", "app": "minicode"}}).to_string(),
    )
    .await;
    assert_eq!(reused.status, StatusCode::UNAUTHORIZED);
    captured
        .wait_for("auth.pair.completed", |record| {
            record["reason"] == "invalid_pairing_code"
        })
        .await;

    for _ in 0..170 {
        upgrade(host.port, "/ws", Some(ORIGIN), &offer("unknown-ticket")).await;
    }
    let refusals = captured.of("connection.refused").len()
        + captured
            .of("auth.ticket.completed")
            .iter()
            .filter(|record| record["outcome"] == "refused")
            .count()
        + captured
            .of("auth.pair.completed")
            .iter()
            .filter(|record| record["outcome"] == "refused")
            .count();
    assert_eq!(refusals, 7 * 12 * 2, "{}", captured.text());

    let text = captured.text();
    for secret in [&paired.device_token, &ticket.ticket] {
        assert!(!text.contains(secret.as_str()), "a secret reached a record");
    }
    for line in text.lines() {
        assert!(line.len() < RECORD_BYTES);
    }
    host.finish().await;
}

#[test]
fn refused_pairings_past_the_budget_are_counted_in_the_summary() {
    use minicode_host::internals::auth::{Failures, REFUSALS_RECORDED};
    let captured = crate::support::logs::Captured::install();
    let failures = Failures::default();
    failures.flush();
    assert!(captured.of("auth.refused.summary").is_empty());
    let refusals = REFUSALS_RECORDED + 1;
    let recorded = (0..refusals).filter(|_| failures.pairing()).count() as u64;
    assert_eq!(recorded, REFUSALS_RECORDED);
    failures.flush();
    let summaries = captured.of("auth.refused.summary");
    assert_eq!(summaries.len(), 1, "{summaries:?}");
    assert_eq!(summaries[0]["pairings"], refusals);
    assert_eq!(summaries[0]["suppressed"], 1);
    assert_eq!(summaries[0]["tickets"], 0);
}
