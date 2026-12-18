use std::path::PathBuf;
use std::sync::Arc;

use hyper::http::Method;
use serde_json::{Value, json};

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

const ACCESS: &str = "google-main-access";
const ID_TOKEN: &str = "h.eyJzdWIiOiJnLTEiLCJlbWFpbCI6ImFAZXhhbXBsZS5jb20iLCJuYW1lIjoiQSJ9.s";
const IDENTITY: &str = "google:g-1";
const QUOTA_URL: &str = "https://aicode.googleapis.com/v1alpha:fetchQuotaStatus";
const CLAIM_URL: &str = "https://aicode.googleapis.com/v1alpha:claimBankedQuotaReset";
const CLAIMED: &str = r#"{"quotaSummary":{"groups":[]}}"#;

fn quota(server: &ClaimServer) -> String {
    let reset = |id: &str, claimable: bool| {
        json!({"resetId": id, "displayLabel": "Weekly reset", "claimable": claimable,
            "remainingCount": 1, "expireTime": "2099-03-09T16:59:00Z",
            "ineligibleReason": if claimable { Value::Null } else { json!("USAGE_BELOW_THRESHOLD") }})
    };
    let mut resets = vec![reset("reset-b", true), reset("reset-c", false)];
    if !server.redeemed() {
        resets.insert(0, reset("reset-a", true));
    }
    json!({"quotaSummary": {
        "groups": [{"displayName": "Gemini", "buckets": [{"bucketId": "gemini-weekly",
            "window": "weekly", "remainingFraction": 0.0, "resetTime": "2099-01-05T17:00:00Z"}]}],
        "bankedResets": resets,
    }})
    .to_string()
}

fn google_reads(server: &ClaimServer, request: &HttpRequest) -> Option<HttpOutcome> {
    if request.method == Method::GET && request.url == QUOTA_URL {
        assert!(
            authorized(request, ACCESS),
            "quota is read with the place's own login"
        );
        return Some(answered(quota(server)));
    }
    if request.method == Method::POST && request.url.ends_with("/v1internal:loadCodeAssist") {
        assert!(
            authorized(request, ACCESS),
            "code assist is read with the place's own login"
        );
        return Some(answered(r#"{"paidTier":{"id":"g1-pro-tier"}}"#.to_owned()));
    }
    if request.method == Method::POST
        && request
            .url
            .ends_with("/v1internal:retrieveUserQuotaSummary")
    {
        assert!(
            authorized(request, ACCESS),
            "quota summary is read with the place's own login"
        );
        return Some(answered(quota(server)));
    }
    assert_eq!(request.method, Method::POST, "{}", request.url);
    None
}

fn google(reply: ClaimReply) -> Arc<ClaimServer> {
    ClaimServer::answering(reply, "quotaSummary", google_reads)
}

async fn google_place(google: Arc<ClaimServer>) -> (ResetCredits, UsageService, CredentialManager) {
    let harnesses: Vec<Arc<dyn Harness>> =
        vec![Arc::from(minicode_integrations::antigravity::harness())];
    let (usage, _, manager, _) = crate::tests::usage_fixture_on(crate::tests::fixture_on(
        harnesses,
        google,
        None,
        Clock::system(),
    ))
    .await;
    let folder = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
        .join("home")
        .join(".gemini")
        .join("antigravity-cli");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("antigravity-oauth-token"),
        json!({"token": {"access_token": ACCESS, "token_type": "Bearer",
            "refresh_token": "google-main-refresh", "expiry": "2099-01-01T00:00:00Z"},
            "auth_method": "consumer", "id_token": ID_TOKEN})
        .to_string(),
    )
    .unwrap();
    let (cli, fence, store) = usage.credit_parts();
    let credits = ResetCredits::new(cli, fence, store, usage.clone());
    (credits, usage, manager)
}

fn source() -> UsageSource {
    UsageSource::Place {
        provider: AccountProvider::Antigravity,
        place_id: "default".to_owned(),
    }
}

async fn offered(usage: &UsageService) -> Vec<(String, bool)> {
    let Ok(UsageResult::Fetch(fetch)) = usage.get(source()).await else {
        panic!("the Google place's usage reads");
    };
    assert_eq!(fetch.usage.identity_key.as_deref(), Some(IDENTITY));
    fetch
        .usage
        .resets
        .into_iter()
        .map(|reset| (reset.id, reset.unavailable.is_none()))
        .collect()
}

fn usable(ids: &[&str]) -> Vec<(String, bool)> {
    ids.iter()
        .map(|id| ((*id).to_owned(), *id != "reset-c"))
        .collect()
}

fn claim(key: &str, reset: &str, identity: &str) -> UsageConsumeResetCreditParams {
    claim_of(AccountProvider::Antigravity, key, reset, identity)
}

#[test]
fn a_confirmed_google_reset_claims_the_offered_reset_once_with_the_places_login() {
    if !crate::tests::rooted(
        "credits::antigravity_tests::a_confirmed_google_reset_claims_the_offered_reset_once_with_the_places_login",
    ) {
        return;
    }
    runtime().block_on(async {
        let google = google(ClaimReply::Answer(200, CLAIMED));
        let (credits, usage, manager) = google_place(google.clone()).await;
        assert_eq!(
            offered(&usage).await,
            usable(&["reset-a", "reset-b", "reset-c"])
        );
        let click = claim("first-click", "reset-a", IDENTITY);
        assert_eq!(
            credits.consume(click.clone()).await,
            Ok(ResetOutcome::Reset)
        );
        assert_eq!(credits.consume(click).await, Ok(ResetOutcome::Reset));
        let claims = google.claims();
        assert_eq!(claims.len(), 1, "a retry with the same key sends nothing");
        let sent = &claims[0];
        assert_eq!(sent.url, CLAIM_URL);
        assert_eq!(
            sent.header("Authorization"),
            Some("Bearer google-main-access")
        );
        assert_eq!(sent.header("User-Agent"), Some("minicode"));
        let body = sent.body.as_object().unwrap();
        assert_eq!(body.len(), 2);
        assert_eq!(body["resetId"], "reset-a");
        let request_id = body["requestId"].as_str().unwrap();
        assert!(!request_id.is_empty() && !request_id.contains("first-click"));
        assert_eq!(offered(&usage).await, usable(&["reset-b", "reset-c"]));
        stop(credits, usage, manager).await;
    });
}

#[test]
fn each_google_claim_answer_frees_or_blocks_its_key_by_whether_the_reset_may_be_spent() {
    if !crate::tests::rooted(
        "credits::antigravity_tests::each_google_claim_answer_frees_or_blocks_its_key_by_whether_the_reset_may_be_spent",
    ) {
        return;
    }
    runtime().block_on(async {
        let google = google(ClaimReply::Declined);
        let (credits, usage, manager) = google_place(google.clone()).await;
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
            google.answer(reply);
            let click = claim(&format!("refused-{index}"), "reset-a", IDENTITY);
            let sent = google.claims().len();
            let refused = (code, Some(reason.to_owned()), false);
            assert_eq!(refusal(credits.consume(click.clone()).await), refused);
            assert_eq!(refusal(credits.consume(click).await), refused);
            assert_eq!(
                google.claims().len(),
                sent + 2,
                "nothing was used: {reason}"
            );
        }
        let unconfirmed = [
            ClaimReply::Ambiguous,
            ClaimReply::Answer(500, "{}"),
            ClaimReply::Answer(409, "{}"),
            ClaimReply::Answer(200, "{}"),
        ];
        for (index, reply) in unconfirmed.into_iter().enumerate() {
            google.answer(reply);
            let click = claim(&format!("unconfirmed-{index}"), "reset-a", IDENTITY);
            let sent = google.claims().len();
            let uncertain = (
                ErrorCode::Unavailable,
                Some("reset_credit_uncertain".to_owned()),
                true,
            );
            assert_eq!(refusal(credits.consume(click.clone()).await), uncertain);
            assert_eq!(refusal(credits.consume(click).await), uncertain);
            assert_eq!(
                google.claims().len(),
                sent + 1,
                "an unconfirmed key isn't resent"
            );
        }
        stop(credits, usage, manager).await;
    });
}

#[test]
fn a_google_reset_is_refused_unsent_for_another_login_a_held_back_reset_or_an_odd_id() {
    if !crate::tests::rooted(
        "credits::antigravity_tests::a_google_reset_is_refused_unsent_for_another_login_a_held_back_reset_or_an_odd_id",
    ) {
        return;
    }
    runtime().block_on(async {
        let google = google(ClaimReply::Answer(200, CLAIMED));
        let (credits, usage, manager) = google_place(google.clone()).await;
        assert_eq!(
            refusal(
                credits
                    .consume(claim("other", "reset-a", "google:g-2"))
                    .await
            ),
            (
                ErrorCode::Conflict,
                Some("google_login_changed".to_owned()),
                false
            )
        );
        assert_eq!(
            refusal(
                credits
                    .consume(claim("held-back", "reset-c", IDENTITY))
                    .await
            ),
            (
                ErrorCode::Conflict,
                Some("reset_unavailable".to_owned()),
                false
            )
        );
        assert_eq!(
            refusal(credits.consume(claim("gone", "reset-z", IDENTITY)).await).1,
            Some("reset_unavailable".to_owned())
        );
        assert_eq!(
            refusal(credits.consume(claim("bad-id", "reset a", IDENTITY)).await).0,
            ErrorCode::BadRequest
        );
        assert!(google.claims().is_empty());
        assert_eq!(
            credits.consume(claim("other", "reset-a", IDENTITY)).await,
            Ok(ResetOutcome::Reset),
            "a refused key wrote nothing and may be used again"
        );
        stop(credits, usage, manager).await;
    });
}
