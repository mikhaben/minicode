use std::path::PathBuf;
use std::sync::Arc;

use hyper::http::Method;
use serde_json::json;

use minicode_harness::api::Harness;
use minicode_kernel::Clock;
use minicode_kernel::error::ErrorCode;
use minicode_platform::http::{HttpOutcome, HttpRequest};
use minicode_protocol::accounts::{
    AccountProvider, ResetOutcome, UsageConsumeResetCreditParams, UsageResult, UsageSource,
};

use super::ResetCredits;
use super::claim_tests::{
    ClaimReply, ClaimServer, answered, authorized, claim_of, refusal, runtime, stop,
};
use crate::manager::CredentialManager;
use crate::usage::UsageService;

const ACCESS: &str = "claude-main-access";
const IDENTITY: &str = "acct-main/org-main";
const CLAIM_URL: &str = "https://api.anthropic.com/api/organizations/org-main/reset_rate_limits";
const USAGE_URL_START: &str = "https://api.anthropic.com/api/oauth/usage";

fn usage(server: &ClaimServer) -> String {
    let grant = |id: &str| {
        json!({"id": id, "label": "New model launch: one Fable reset", "resets_left": 1,
            "resets_total": 1, "paused": false, "usable_now": true,
            "starts_at": "2026-01-01T00:00:00+00:00", "ends_at": "2099-03-09T16:59:00+00:00"})
    };
    let grants = if server.redeemed() {
        vec![grant("grant-b")]
    } else {
        vec![grant("grant-a"), grant("grant-b")]
    };
    json!({
        "five_hour": {"utilization": 100.0, "resets_at": "2099-01-01T05:00:00+00:00"},
        "seven_day": {"utilization": 40.0, "resets_at": "2099-01-05T17:00:00+00:00"},
        "cedar_ember": {"eligible": true, "grants": grants},
    })
    .to_string()
}

fn anthropic_reads(server: &ClaimServer, request: &HttpRequest) -> Option<HttpOutcome> {
    if request.url == crate::http::CLAUDE_PROFILE_URL {
        return Some(HttpOutcome::Declined("no profile in this case".into()));
    }
    if request.method == Method::GET && request.url.starts_with(USAGE_URL_START) {
        assert!(
            authorized(request, ACCESS),
            "usage is read with the folder's own login"
        );
        return Some(answered(usage(server)));
    }
    None
}

fn anthropic(reply: ClaimReply) -> Arc<ClaimServer> {
    ClaimServer::answering(reply, r#""reset""#, anthropic_reads)
}

async fn claude_place(
    anthropic: Arc<ClaimServer>,
) -> (ResetCredits, UsageService, CredentialManager) {
    let harnesses: Vec<Arc<dyn Harness>> = vec![Arc::new(crate::tests::TwoStoreHarness {
        native: Arc::from(minicode_integrations::claude::harness()),
        writes: Arc::default(),
    })];
    let (usage, _, manager, _) = crate::tests::usage_fixture_on(crate::tests::fixture_on(
        harnesses,
        anthropic,
        None,
        Clock::system(),
    ))
    .await;
    let folder = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
        .join("home")
        .join(".claude");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("keychain.json"),
        json!({"claudeAiOauth": {"accessToken": ACCESS, "refreshToken": "claude-main-refresh",
            "expiresAt": 4_102_444_800_000_i64}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        folder.join(".claude.json"),
        json!({"accountUuid": "acct-main", "organizationUuid": "org-main"}).to_string(),
    )
    .unwrap();
    let (cli, fence, store) = usage.credit_parts();
    let credits = ResetCredits::new(cli, fence, store, usage.clone());
    (credits, usage, manager)
}

fn source() -> UsageSource {
    UsageSource::Place {
        provider: AccountProvider::Claude,
        place_id: "default".to_owned(),
    }
}

async fn offered(usage: &UsageService) -> Vec<String> {
    let Ok(UsageResult::Fetch(fetch)) = usage.get(source()).await else {
        panic!("the Claude folder's usage reads");
    };
    assert_eq!(fetch.usage.identity_key.as_deref(), Some(IDENTITY));
    fetch
        .usage
        .resets
        .into_iter()
        .map(|reset| reset.id)
        .collect()
}

fn claim(key: &str, grant: &str, identity: &str) -> UsageConsumeResetCreditParams {
    claim_of(AccountProvider::Claude, key, grant, identity)
}

#[test]
fn a_confirmed_claude_reset_sends_claude_code_2_1_329s_claim_once_with_the_folders_login_and_the_reset_count_drops()
 {
    if !crate::tests::rooted(
        "credits::claude_tests::a_confirmed_claude_reset_sends_claude_code_2_1_329s_claim_once_with_the_folders_login_and_the_reset_count_drops",
    ) {
        return;
    }
    runtime().block_on(async {
        let anthropic = anthropic(ClaimReply::Answer(
            200,
            r#"{"result":"reset","resets_left":0,"cleared":["seven_day_overage_included"]}"#,
        ));
        let (credits, usage, manager) = claude_place(anthropic.clone()).await;
        assert_eq!(offered(&usage).await, ["grant-a", "grant-b"]);
        let click = claim("first-click", "grant-a", IDENTITY);
        assert_eq!(
            credits.consume(click.clone()).await,
            Ok(ResetOutcome::Reset)
        );
        assert_eq!(credits.consume(click).await, Ok(ResetOutcome::Reset));
        let claims = anthropic.claims();
        assert_eq!(claims.len(), 1, "a retry with the same key sends nothing");
        let sent = &claims[0];
        assert_eq!(sent.method, Method::POST);
        assert_eq!(sent.url, CLAIM_URL);
        assert_eq!(
            sent.header("Authorization"),
            Some("Bearer claude-main-access")
        );
        assert_eq!(sent.header("anthropic-beta"), Some("oauth-2025-04-20"));
        assert_eq!(sent.header("Content-Type"), Some("application/json"));
        let body = sent.body.as_object().unwrap();
        assert_eq!(body.len(), 3);
        assert_eq!(body["program"], "cedar_ember");
        assert_eq!(body["grant_id"], "grant-a");
        let request_id = body["request_id"].as_str().unwrap();
        assert!((1..=64).contains(&request_id.len()));
        assert!(
            request_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        );
        assert!(!request_id.contains("first-click"));
        assert_eq!(offered(&usage).await, ["grant-b"]);
        stop(credits, usage, manager).await;
    });
}

#[test]
fn each_claude_claim_answer_maps_to_an_outcome_and_only_an_unconfirmed_one_blocks_its_key() {
    if !crate::tests::rooted(
        "credits::claude_tests::each_claude_claim_answer_maps_to_an_outcome_and_only_an_unconfirmed_one_blocks_its_key",
    ) {
        return;
    }
    runtime().block_on(async {
        let anthropic = anthropic(ClaimReply::Declined);
        let (credits, usage, manager) = claude_place(anthropic.clone()).await;
        assert_eq!(offered(&usage).await, ["grant-a", "grant-b"]);
        let answered = [
            (
                r#"{"result":"already_used","resets_left":0}"#,
                ResetOutcome::AlreadyRedeemed,
            ),
            (r#"{"result":"not_limited"}"#, ResetOutcome::NothingToReset),
            (
                r#"{"result":"cooldown","cooldown_until":null}"#,
                ResetOutcome::Cooldown,
            ),
            (
                r#"{"result":"ineligible","reason":"paused"}"#,
                ResetOutcome::Paused,
            ),
            (
                r#"{"result":"ineligible","reason":"expired"}"#,
                ResetOutcome::Expired,
            ),
            (
                r#"{"result":"ineligible","reason":"tier"}"#,
                ResetOutcome::Ineligible,
            ),
        ];
        for (index, (answer, outcome)) in answered.into_iter().enumerate() {
            anthropic.answer(ClaimReply::Answer(200, answer));
            let click = claim(&format!("answered-{index}"), "grant-a", IDENTITY);
            let sent = anthropic.claims().len();
            assert_eq!(
                credits.consume(click.clone()).await,
                Ok(outcome),
                "{answer}"
            );
            assert_eq!(credits.consume(click).await, Ok(outcome), "{answer}");
            let replayed = outcome == ResetOutcome::AlreadyRedeemed;
            assert_eq!(
                anthropic.claims().len(),
                sent + if replayed { 1 } else { 2 },
                "only an answer that settles the grant is replayed: {answer}"
            );
        }
        anthropic.answer(ClaimReply::Answer(400, r#"{"error":"bad"}"#));
        let message = credits
            .consume(claim("status-named", "grant-a", IDENTITY))
            .await
            .unwrap_err()
            .message;
        assert!(message.contains("(400)"), "{message}");
        let nothing_used = [
            (
                ClaimReply::Answer(401, "{}"),
                ErrorCode::Forbidden,
                "sign_in_rejected",
            ),
            (
                ClaimReply::Answer(403, "{}"),
                ErrorCode::Forbidden,
                "sign_in_rejected",
            ),
            (
                ClaimReply::Answer(429, "{}"),
                ErrorCode::Unavailable,
                "rate_limited",
            ),
            (ClaimReply::Declined, ErrorCode::Unavailable, "unreachable"),
            (
                ClaimReply::Answer(400, "{}"),
                ErrorCode::Unavailable,
                "claim_refused",
            ),
            (
                ClaimReply::Answer(404, "{}"),
                ErrorCode::Unavailable,
                "claim_refused",
            ),
        ];
        for (index, (reply, code, reason)) in nothing_used.into_iter().enumerate() {
            anthropic.answer(reply);
            let click = claim(&format!("refused-{index}"), "grant-a", IDENTITY);
            let sent = anthropic.claims().len();
            assert_eq!(
                refusal(credits.consume(click.clone()).await),
                (code, Some(reason.to_owned()), false)
            );
            assert_eq!(
                refusal(credits.consume(click).await),
                (code, Some(reason.to_owned()), false)
            );
            assert_eq!(
                anthropic.claims().len(),
                sent + 2,
                "nothing was used: {reason}"
            );
        }
        let unconfirmed = [
            ClaimReply::Ambiguous,
            ClaimReply::Answer(500, "{}"),
            ClaimReply::Answer(200, r#"{"result":"unavailable"}"#),
        ];
        for (index, reply) in unconfirmed.into_iter().enumerate() {
            anthropic.answer(reply);
            let click = claim(&format!("unconfirmed-{index}"), "grant-a", IDENTITY);
            let sent = anthropic.claims().len();
            let uncertain = (
                ErrorCode::Unavailable,
                Some("reset_credit_uncertain".to_owned()),
                true,
            );
            assert_eq!(refusal(credits.consume(click.clone()).await), uncertain);
            assert_eq!(refusal(credits.consume(click).await), uncertain);
            assert_eq!(
                anthropic.claims().len(),
                sent + 1,
                "an unconfirmed key isn't resent"
            );
        }
        anthropic.answer(ClaimReply::Answer(200, r#"{"result":"not_limited"}"#));
        let retried = claim("retried-after-not-limited", "grant-a", IDENTITY);
        assert_eq!(
            credits.consume(retried.clone()).await,
            Ok(ResetOutcome::NothingToReset)
        );
        anthropic.answer(ClaimReply::Answer(200, r#"{"result":"reset"}"#));
        assert_eq!(credits.consume(retried).await, Ok(ResetOutcome::Reset));
        stop(credits, usage, manager).await;
    });
}

#[test]
fn a_claude_reset_is_refused_unsent_when_the_folder_holds_another_login_or_the_grant_id_is_not_claude_codes()
 {
    if !crate::tests::rooted(
        "credits::claude_tests::a_claude_reset_is_refused_unsent_when_the_folder_holds_another_login_or_the_grant_id_is_not_claude_codes",
    ) {
        return;
    }
    runtime().block_on(async {
        let anthropic = anthropic(ClaimReply::Answer(200, r#"{"result":"reset"}"#));
        let (credits, usage, manager) = claude_place(anthropic.clone()).await;
        assert_eq!(
            refusal(
                credits
                    .consume(claim("other", "grant-a", "acct-b/org-b"))
                    .await
            ),
            (
                ErrorCode::Conflict,
                Some("claude_login_changed".to_owned()),
                false
            )
        );
        assert_eq!(
            refusal(credits.consume(claim("bad-id", "Grant/A", IDENTITY)).await).0,
            ErrorCode::BadRequest
        );
        assert!(anthropic.claims().is_empty());
        assert_eq!(
            credits.consume(claim("other", "grant-a", IDENTITY)).await,
            Ok(ResetOutcome::Reset),
            "a refused key wrote nothing and may be used again"
        );
        stop(credits, usage, manager).await;
    });
}
