use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use bytes::Bytes;
use serde_json::json;

use minicode_harness::api::Harness;
use minicode_kernel::Clock;
use minicode_platform::http::{HttpClient, HttpOutcome, HttpReadLimit, HttpRequest};
use minicode_protocol::accounts::{
    AccountProvider, UsageFailureReason, UsageReport, UsageResult, UsageSource,
};

use super::UsageService;
use crate::Provider;
use crate::records::Credential;

const LOAD_CODE_ASSIST_SUFFIX: &str = "/v1internal:loadCodeAssist";
const QUOTA_SUMMARY_SUFFIX: &str = "/v1internal:retrieveUserQuotaSummary";
const FIRST_ID_TOKEN: &str = "h.eyJzdWIiOiJnLTEiLCJlbWFpbCI6ImFAZXhhbXBsZS5jb20iLCJuYW1lIjoiQSJ9.s";
const SECOND_ID_TOKEN: &str = "h.eyJzdWIiOiJnLTIiLCJlbWFpbCI6ImJAZXhhbXBsZS5jb20ifQ.s";
const THIRD_ID_TOKEN: &str = "h.eyJzdWIiOiJnLTMiLCJlbWFpbCI6ImNAZXhhbXBsZS5jb20ifQ.s";

struct Google {
    bearers: Mutex<Vec<String>>,
    failing: bool,
    delay_a: Option<(tokio::sync::Notify, tokio::sync::Notify)>,
}

impl Google {
    fn answering(failing: bool) -> Arc<Google> {
        Arc::new(Google {
            bearers: Mutex::default(),
            failing,
            delay_a: None,
        })
    }

    fn bearers(&self) -> Vec<String> {
        self.bearers.lock().unwrap().clone()
    }
}

#[async_trait]
impl HttpClient for Google {
    async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        let is_code_assist = request.url.ends_with(LOAD_CODE_ASSIST_SUFFIX);
        let is_quota = request.url.ends_with(QUOTA_SUMMARY_SUFFIX);
        assert!(
            is_code_assist || is_quota,
            "only Google Cloud Code endpoints are read: {}",
            request.url
        );
        let bearer = request
            .headers
            .iter()
            .find(|(name, _)| name == "Authorization")
            .map(|(_, value)| value.clone())
            .unwrap_or_default();
        if is_code_assist {
            if self.failing {
                return Ok(HttpOutcome::Response {
                    status: 500,
                    body: Bytes::from_static(b"{}"),
                    headers: Vec::new(),
                });
            }
            return Ok(HttpOutcome::Response {
                status: 200,
                body: Bytes::from(
                    json!({"cloudaicompanionProject": "proj-1", "paidTier": {"id": "g1-pro-tier"}})
                        .to_string(),
                ),
                headers: Vec::new(),
            });
        }
        if request
            .url
            .starts_with("https://daily-cloudcode-pa.googleapis.com")
        {
            self.bearers.lock().unwrap().push(bearer.clone());
        }
        if bearer == "Bearer access-a"
            && request
                .url
                .starts_with("https://daily-cloudcode-pa.googleapis.com")
            && let Some((started, release)) = &self.delay_a
        {
            started.notify_one();
            release.notified().await;
        }
        if self.failing {
            return Ok(HttpOutcome::Response {
                status: 500,
                body: Bytes::from_static(b"{}"),
                headers: Vec::new(),
            });
        }
        let used = match bearer.as_str() {
            "Bearer access-a" => 0.1,
            "Bearer access-b" => 0.6,
            other => panic!("a quota read sent another login's token: {other}"),
        };
        Ok(HttpOutcome::Response {
            status: 200,
            body: Bytes::from(
                json!({"groups": [
                    {"displayName": "Gemini", "buckets": [
                        {"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 1.0 - used,
                         "resetTime": "2099-01-05T12:00:00Z"},
                        {"bucketId": "gemini-weekly", "window": "weekly", "remainingFraction": 1.0 - used,
                         "resetTime": "2099-01-05T17:00:00Z"}
                    ]},
                    {"displayName": "Claude and GPT models", "buckets": [
                        {"bucketId": "3p-5h", "window": "5h", "remainingFraction": 0.5}
                    ]}
                ]})
                .to_string(),
            ),
            headers: Vec::new(),
        })
    }
}

fn google_login(access: &str, id_token: &str) -> Credential {
    Credential::AntigravityOauth {
        token_json: json!({"token": {"access_token": access, "token_type": "Bearer",
            "refresh_token": format!("refresh-{access}"), "expiry": "2099-01-01T00:00:00Z"},
            "auth_method": "consumer", "id_token": id_token})
        .to_string(),
    }
}

async fn antigravity_usage(google: Arc<Google>, binary: Option<&Path>) -> UsageService {
    let harnesses: Vec<Arc<dyn Harness>> =
        vec![Arc::from(minicode_integrations::antigravity::harness())];
    let mut fixture = crate::tests::fixture_on(harnesses, google, None, Clock::system());
    if let Some(binary) = binary {
        let mut env = fixture.login.inherited().clone();
        env.0.insert(
            "MINICODE_HARNESS_BINARIES".into(),
            format!("agy={}", binary.display()).into(),
        );
        fixture.login = fixture.login.with_inherited(env);
    }
    let (usage, _, _, _) = crate::tests::usage_fixture_on(fixture).await;
    usage
}

async fn google_place(google: Arc<Google>, binary: Option<&Path>) -> UsageService {
    let usage = antigravity_usage(google, binary).await;
    let folder = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
        .join("home/.gemini/antigravity-cli");
    std::fs::create_dir_all(&folder).unwrap();
    let Credential::AntigravityOauth { token_json } = google_login("access-a", FIRST_ID_TOKEN)
    else {
        unreachable!("a Google login");
    };
    std::fs::write(folder.join("antigravity-oauth-token"), token_json).unwrap();
    usage
}

async fn read(usage: &UsageService, source: UsageSource) -> UsageReport {
    let Ok(UsageResult::Fetch(fetch)) = usage.get(source).await else {
        panic!("the usage source answers");
    };
    fetch.usage
}

fn shown_identity(
    topic: &tokio::sync::watch::Receiver<minicode_runtime::TopicItem>,
) -> Option<String> {
    match serde_json::from_value::<Option<UsageResult>>(topic.borrow().data.to_value()) {
        Ok(Some(UsageResult::Fetch(fetch))) => fetch.usage.identity_key,
        _ => None,
    }
}

fn place() -> UsageSource {
    UsageSource::Place {
        provider: AccountProvider::Antigravity,
        place_id: "default".to_owned(),
    }
}

#[test]
fn google_footer_discards_delayed_and_cached_quota_when_login_changes() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::google_footer_discards_delayed_and_cached_quota_when_login_changes",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let google = Arc::new(Google {
            bearers: Mutex::default(),
            failing: false,
            delay_a: Some((Default::default(), Default::default())),
        });
        let usage = google_place(google.clone(), None).await;
        let (started, release) = google.delay_a.as_ref().unwrap();
        let source = place();
        let first = tokio::spawn({
            let usage = usage.clone();
            async move { usage.get(place()).await }
        });
        started.notified().await;
        let slot = usage
            .inner
            .cli
            .pool()
            .slot(Provider::Antigravity, "default")
            .await
            .unwrap();
        let a = google_login("access-a", FIRST_ID_TOKEN);
        let b = google_login("access-b", SECOND_ID_TOKEN);
        slot.write(&b, Some(Some(&a))).await.unwrap();
        release.notify_one();
        let error = first
            .await
            .unwrap()
            .expect_err("A's late quota must never be shown as B's");
        assert_eq!(error.reason.as_deref(), Some("usage_login_changed"));

        let b_report = read(&usage, source.clone()).await;
        assert_eq!(b_report.identity_key.as_deref(), Some("google:g-2"));
        let live = usage.subscribe(&source).await.unwrap();
        assert_eq!(shown_identity(&live).as_deref(), Some("google:g-2"));
        slot.clear(Some(&b)).await.unwrap();
        usage
            .invalidate_place(Provider::Antigravity, "default", false)
            .await;
        assert_eq!(
            shown_identity(&live),
            None,
            "clearing the login clears live alias subscribers"
        );
        let reopened = usage.subscribe(&source).await.unwrap();
        assert_eq!(
            shown_identity(&reopened),
            None,
            "signed-out slot must not inherit B's cache"
        );
        drop((live, reopened));
        assert_eq!(google.bearers(), ["Bearer access-a", "Bearer access-b"]);
        usage.stop().await;
    });
}

#[test]
fn the_active_and_a_parked_google_account_are_each_read_with_their_own_login() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::the_active_and_a_parked_google_account_are_each_read_with_their_own_login",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let google = Google::answering(false);
        let usage = google_place(google.clone(), None).await;
        let active = read(&usage, place()).await;
        assert_eq!(active.identity_key.as_deref(), Some("google:g-1"));
        assert_eq!(active.windows.len(), 2);
        assert_eq!(active.windows[0].model, None);
        assert_eq!(active.windows[0].label, "5-hour");
        assert_eq!(active.windows[1].model, None);
        assert_eq!(active.windows[1].label, "Weekly");
        assert!((active.windows[0].used_percent - 10.0).abs() < 1e-9);
        let parked = google_login("access-b", SECOND_ID_TOKEN);
        let record = crate::records::new_record(
            uuid::Uuid::new_v4().to_string(),
            Provider::Antigravity,
            &parked,
            0,
        )
        .unwrap();
        usage
            .inner
            .cli
            .pool()
            .save_parked(&record, Some(&parked))
            .await
            .unwrap();
        let other = read(
            &usage,
            UsageSource::Pool {
                provider: AccountProvider::Antigravity,
                account_id: record.id.clone(),
            },
        )
        .await;
        assert_eq!(other.identity_key.as_deref(), Some("google:g-2"));
        assert!((other.windows[0].used_percent - 60.0).abs() < 1e-9);
        assert_eq!(google.bearers(), ["Bearer access-a", "Bearer access-b"]);
        usage.stop().await;
    });
}

#[test]
fn a_failed_google_api_read_uses_agy_with_only_the_requested_login() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::a_failed_google_api_read_uses_agy_with_only_the_requested_login",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
        let binary = root.join("agy");
        std::fs::write(
            &binary,
            r#"#!/bin/sh
if [ "$1" = "--version" ]; then
    printf '%s\n' 'agy 1.5.23'
    exit 0
fi
[ "$1" = "usage" ] && [ "$2" = "--json" ] || exit 41
[ "$HOME" -ef . ] || exit 42
[ "$AGY_CLI_FORCE_FILE_TOKEN_STORAGE" = true ] || exit 44
/usr/bin/grep -q '"access_token":"access-a"' "$HOME/.gemini/antigravity-cli/antigravity-oauth-token" || exit 43
printf '%s\n' '{"status":"SUCCESS","num_turns":0,"command":{"name":"usage","data":{"groups":[{"name":"Gemini","buckets":[{"window":"5h","remaining_fraction":0.4}]}]}}}'
"#,
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
        let guard = root.join("no-guard");
        std::fs::write(
            &guard,
            "#!/bin/sh\nshift 2\n\"$@\"\nresult=$?\nprintf MCD1 > \"/dev/fd/$MINICODE_GUARD_DONE_FD\"\nexit \"$result\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&guard, std::fs::Permissions::from_mode(0o700)).unwrap();
        let google = Google::answering(true);
        let usage = google_place(google.clone(), Some(&binary)).await;
        let report = read(&usage, place()).await;
        assert!(report.failure.is_none(), "{report:?}");
        assert_eq!(report.identity_key.as_deref(), Some("google:g-1"));
        assert_eq!(report.windows.len(), 1);
        assert!((report.windows[0].used_percent - 60.0).abs() < 1e-9);
        assert_eq!(google.bearers(), ["Bearer access-a"]);
        assert!(root.join("home/.gemini/antigravity-cli/antigravity-oauth-token").exists());
        usage.stop().await;
    });
}

#[test]
fn a_refused_quota_read_keeps_googles_failure_when_agy_cannot_read_either() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::a_refused_quota_read_keeps_googles_failure_when_agy_cannot_read_either",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let google = Google::answering(true);
        let usage = google_place(google.clone(), None).await;
        let failed = read(&usage, place()).await;
        let failure = failed.failure.expect("a failed read");
        assert!(failed.windows.is_empty());
        assert_ne!(failure.reason, UsageFailureReason::NotSignedIn);
        assert!(
            failure.message.contains("agy's own usage read also failed"),
            "{}",
            failure.message
        );
        assert_eq!(google.bearers(), ["Bearer access-a"]);
        usage.stop().await;
    });
}

#[test]
fn a_gemini_key_reports_no_quota_and_is_never_sent_as_a_google_login() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::a_gemini_key_reports_no_quota_and_is_never_sent_as_a_google_login",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let google = Google::answering(false);
        let usage = google_place(google.clone(), None).await;
        let folder = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap())
            .join("home/.gemini/antigravity-cli");
        std::fs::write(folder.join("minicode-gemini-api-key"), "AIza-synthetic\n").unwrap();
        let key = read(&usage, place()).await;
        assert_eq!(
            key.failure.map(|failure| failure.reason),
            Some(UsageFailureReason::NotReported)
        );
        assert!(google.bearers().is_empty());
        usage.stop().await;
    });
}

fn fallback_agy(root: &Path) -> PathBuf {
    let binary = root.join("agy");
    let runs = root.join("agy-runs");
    let signed_out = root.join("agy-signed-out");
    std::fs::write(
        &binary,
        format!(
            r#"#!/bin/sh
printf '%s\n' "$*" >> '{runs}'
if [ "$1" = "--version" ]; then
    printf '%s\n' 'agy 1.5.23'
    exit 0
fi
if [ "$1" = "acp" ]; then
    while IFS= read -r line; do
        id=$(printf '%s' "$line" | /usr/bin/sed -n 's/.*"id":\([0-9]*\).*/\1/p')
        case "$line" in
            *'"initialize"'*) printf '{{"jsonrpc":"2.0","id":%s,"result":{{"protocolVersion":1,"agentCapabilities":{{"auth":{{"logout":{{}}}}}}}}}}\n' "$id" ;;
            *'"logout"'*) : > '{signed_out}'; printf '{{"jsonrpc":"2.0","id":%s,"result":{{}}}}\n' "$id"; exit 0 ;;
        esac
    done
    exit 0
fi
[ "$1" = "usage" ] && [ "$2" = "--json" ] || exit 41
login="$HOME/.gemini/antigravity-cli/antigravity-oauth-token"
if /usr/bin/grep -q access-probe "$login"; then
    : > '{runs}.access'
    /usr/bin/grep -q refresh_token "$login" && : > '{runs}.refresh'
fi
if [ -e '{signed_out}' ]; then
    printf '%s\n' 'Error: Please sign in to view account usage. Launch the CLI without arguments to sign in.' >&2
    exit 1
fi
printf '%s\n' '{{"groups":[{{"name":"Gemini","buckets":[{{"window":"5h","remaining_fraction":0.4}}]}}]}}'
"#,
            runs = runs.display(),
            signed_out = signed_out.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o700)).unwrap();
    let guard = root.join("no-guard");
    std::fs::write(
        &guard,
        "#!/bin/sh\nshift 2\n\"$@\"\nresult=$?\nprintf MCD1 > \"/dev/fd/$MINICODE_GUARD_DONE_FD\"\nexit \"$result\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&guard, std::fs::Permissions::from_mode(0o700)).unwrap();
    binary
}

fn usage_reads(root: &Path) -> usize {
    std::fs::read_to_string(root.join("agy-runs"))
        .unwrap_or_default()
        .lines()
        .filter(|line| *line == "usage --json")
        .count()
}

async fn next_machine_read(
    topic: &mut tokio::sync::watch::Receiver<minicode_runtime::TopicItem>,
) -> UsageReport {
    loop {
        let item = super::watch_tests::next_item(topic).await;
        if let Ok(Some(UsageResult::Fetch(fetch))) =
            serde_json::from_value::<Option<UsageResult>>(item.data.to_value())
        {
            return fetch.usage;
        }
    }
}

#[test]
fn a_parked_usage_probe_cannot_spend_the_refresh_token() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::a_parked_usage_probe_cannot_spend_the_refresh_token",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
        let binary = fallback_agy(&root);
        let usage = antigravity_usage(Google::answering(true), Some(&binary)).await;
        let login = google_login("access-probe", FIRST_ID_TOKEN);
        let pool = usage.inner.cli.pool();
        let record = crate::records::new_record(
            uuid::Uuid::new_v4().to_string(),
            Provider::Antigravity,
            &login,
            0,
        )
        .unwrap();
        pool.save_parked(&record, Some(&login)).await.unwrap();
        let report = read(
            &usage,
            UsageSource::Pool {
                provider: AccountProvider::Antigravity,
                account_id: record.id.clone(),
            },
        )
        .await;
        assert!(report.failure.is_none(), "{report:?}");
        assert_eq!(usage_reads(&root), 1);
        assert!(
            root.join("agy-runs.access").exists(),
            "probe needs the access token"
        );
        assert!(
            !root.join("agy-runs.refresh").exists(),
            "probe received a refresh token"
        );
        assert_eq!(
            pool.parked(Provider::Antigravity, &record.id)
                .await
                .unwrap(),
            Some(login)
        );
        usage.stop().await;
    });
}

#[test]
fn a_subscriber_gets_the_native_agy_read_without_asking() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::a_subscriber_gets_the_native_agy_read_without_asking",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
        let binary = fallback_agy(&root);
        let google = Google::answering(true);
        let usage = google_place(google.clone(), Some(&binary)).await;
        let mut topic = usage.subscribe(&place()).await.unwrap();
        let report = next_machine_read(&mut topic).await;
        assert!(report.failure.is_none(), "{report:?}");
        assert_eq!(report.identity_key.as_deref(), Some("google:g-1"));
        assert_eq!(report.windows.len(), 1);
        assert_eq!(usage_reads(&root), 1);
        usage.stop().await;
    });
}

#[test]
fn a_dropped_native_agy_read_is_read_again_for_its_subscriber() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::a_dropped_native_agy_read_is_read_again_for_its_subscriber",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
        let binary = fallback_agy(&root);
        let usage = google_place(Google::answering(true), Some(&binary)).await;
        let mut topic = usage.subscribe(&place()).await.unwrap();
        assert!(next_machine_read(&mut topic).await.failure.is_none());

        usage
            .invalidate_place(Provider::Antigravity, "default", false)
            .await;
        next_machine_read(&mut topic).await;
        assert_eq!(usage_reads(&root), 2);
        usage.stop().await;
    });
}

struct RenewingGoogle {
    urls: Mutex<Vec<String>>,
}

#[async_trait]
impl HttpClient for RenewingGoogle {
    async fn send(&self, request: HttpRequest) -> Result<HttpOutcome, HttpReadLimit> {
        self.urls.lock().unwrap().push(request.url.clone());
        let stale = request
            .headers
            .iter()
            .any(|(name, value)| name == "Authorization" && value == "Bearer access-stale");
        let body = if request.url == crate::oauth::GOOGLE_TOKEN_URL {
            json!({"access_token": "access-renewed", "expires_in": 3600}).to_string()
        } else if request
            .headers
            .iter()
            .any(|(name, value)| name == "Authorization" && value == "Bearer access-revoked")
        {
            return Ok(HttpOutcome::Response {
                status: 401,
                body: Bytes::from_static(b"{}"),
                headers: Vec::new(),
            });
        } else if stale {
            return Ok(HttpOutcome::Response {
                status: 500,
                body: Bytes::from_static(b"{}"),
                headers: Vec::new(),
            });
        } else if request.url.ends_with(LOAD_CODE_ASSIST_SUFFIX) {
            json!({"cloudaicompanionProject": "proj-1"}).to_string()
        } else {
            json!({"groups": [{"displayName": "Gemini", "buckets": [
                {"bucketId": "gemini-5h", "window": "5h", "remainingFraction": 0.5}
            ]}]})
            .to_string()
        };
        Ok(HttpOutcome::Response {
            status: 200,
            body: Bytes::from(body),
            headers: Vec::new(),
        })
    }
}

#[test]
fn a_parked_google_login_is_renewed_only_through_the_refresher_and_never_while_uncertain() {
    if !crate::tests::rooted(
        "usage::antigravity_tests::a_parked_google_login_is_renewed_only_through_the_refresher_and_never_while_uncertain",
    ) {
        return;
    }
    crate::tests::runtime().block_on(async {
        let root = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap());
        let binary = fallback_agy(&root);
        let google = Arc::new(RenewingGoogle {
            urls: Mutex::default(),
        });
        let harnesses: Vec<Arc<dyn Harness>> =
            vec![Arc::from(minicode_integrations::antigravity::harness())];
        let mut fixture =
            crate::tests::fixture_on(harnesses, google.clone(), None, Clock::system());
        let mut env = fixture.login.inherited().clone();
        env.0.insert(
            "MINICODE_HARNESS_BINARIES".into(),
            format!("agy={}", binary.display()).into(),
        );
        fixture.login = fixture.login.with_inherited(env);
        let (usage, _, manager, _) = crate::tests::usage_fixture_on(fixture).await;
        let mut status = manager.subscribe();
        tokio::time::timeout(
            crate::tests::WAIT,
            status.wait_for(|status| *status == crate::manager::ManagerStatus::Managing),
        )
        .await
        .unwrap()
        .unwrap();
        let pool = usage.inner.cli.pool().clone();
        let login = |access: &str, expiry: &str, id_token: &str| Credential::AntigravityOauth {
            token_json: json!({"token": {"access_token": access,
                "token_type": "Bearer", "refresh_token": format!("refresh-{access}"),
                "expiry": expiry},
                "auth_method": "consumer", "id_token": id_token})
            .to_string(),
        };
        let mut reads = Vec::new();
        let changes = usage.inner.renewal.deps().events.subscribe();
        for (name, parked, uncertain) in [
            (
                "uncertain and expired",
                login("access-held", "2000-01-01T00:00:00Z", FIRST_ID_TOKEN),
                true,
            ),
            (
                "uncertain and failing",
                login("access-stale", "2099-01-01T00:00:00Z", THIRD_ID_TOKEN),
                true,
            ),
            (
                "clean and expired",
                login("access-clean", "2000-01-01T00:00:00Z", SECOND_ID_TOKEN),
                false,
            ),
            (
                "missing access",
                Credential::AntigravityOauth {
                    token_json: json!({
                        "token": {"refresh_token": "refresh-only"},
                        "auth_method": "consumer",
                        "id_token": "h.eyJzdWIiOiJnLTQiLCJlbWFpbCI6ImctNEBleGFtcGxlLmNvbSJ9.s"
                    })
                    .to_string(),
                },
                false,
            ),
            (
                "unauthorized",
                login(
                    "access-revoked",
                    "2099-01-01T00:00:00Z",
                    "h.eyJzdWIiOiJnLTUiLCJlbWFpbCI6ImctNUBleGFtcGxlLmNvbSJ9.s",
                ),
                false,
            ),
        ] {
            let mut record = crate::records::new_record(
                uuid::Uuid::new_v4().to_string(),
                Provider::Antigravity,
                &parked,
                0,
            )
            .unwrap();
            record.refresh_uncertain = uncertain;
            let park = pool
                .journal
                .begin(
                    crate::journal::OperationKind::Park,
                    Provider::Antigravity,
                    &[],
                )
                .await
                .unwrap();
            record.op_id = Some(park.0.clone());
            record.parked_at = Some(pool.now());
            pool.save_parked(&record, Some(&parked)).await.unwrap();
            let before = google.urls.lock().unwrap().len();
            let pending = usage
                .inner
                .renewal
                .renew_parked_google(&record.id, &parked)
                .await
                .unwrap();
            assert!(pending.is_none(), "{name}: renewal during Park");
            assert_eq!(google.urls.lock().unwrap().len(), before);
            pool.journal.finish(&park).await.unwrap();
            let report = read(
                &usage,
                UsageSource::Pool {
                    provider: AccountProvider::Antigravity,
                    account_id: record.id.clone(),
                },
            )
            .await;
            let renewals = google.urls.lock().unwrap()[before..]
                .iter()
                .filter(|url| *url == crate::oauth::GOOGLE_TOKEN_URL)
                .count();
            if !uncertain {
                assert_eq!(renewals, 1, "{name}: {:?}", report.failure);
                let requests = google.urls.lock().unwrap().len();
                let stale = usage
                    .inner
                    .renewal
                    .renew_parked_google(&record.id, &parked)
                    .await
                    .unwrap();
                assert!(
                    stale.is_none(),
                    "{name}: late refusal for the previous token"
                );
                assert_eq!(google.urls.lock().unwrap().len(), requests);
            }
            let kept = pool
                .parked(Provider::Antigravity, &record.id)
                .await
                .unwrap()
                .and_then(|login| login.secrets().unwrap().access);
            reads.push((
                name,
                renewals,
                kept,
                report.failure.map(|failure| failure.reason),
            ));
            pool.store
                .remove(Provider::Antigravity, &record.id)
                .await
                .unwrap();
        }
        assert_eq!(
            reads,
            [
                (
                    "uncertain and expired",
                    0,
                    Some("access-held".to_owned()),
                    Some(UsageFailureReason::SignInExpired)
                ),
                (
                    "uncertain and failing",
                    0,
                    Some("access-stale".to_owned()),
                    Some(UsageFailureReason::ProviderError)
                ),
                (
                    "clean and expired",
                    1,
                    Some("access-renewed".to_owned()),
                    None
                ),
                ("missing access", 1, Some("access-renewed".to_owned()), None),
                ("unauthorized", 1, Some("access-renewed".to_owned()), None),
            ]
        );
        assert_eq!(changes.len(), 3, "one notification per renewed login");
        assert_eq!(
            usage_reads(&root),
            0,
            "agy never ran with an uncertain chain"
        );
        assert!(pool.journal.pending().await.unwrap().is_empty());
        usage.stop().await;
    });
}
