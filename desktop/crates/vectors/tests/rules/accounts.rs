use std::collections::{BTreeMap, HashMap};

use minicode_app_client::accounts::meter_fill;
use minicode_app_client::rules::accounts::{
    LoginPlace, LoginProvider, LoginView, PlaceAction, UNMANAGED_ROTATION_NOTE, account_action,
    account_change_preview, account_park_text, account_picker_rows, account_place_action,
    can_use_reset, clamp_used_percent, cli_path_problem, compare_semver, credentials_state,
    folder_problem, format_reset_countdown, format_reset_duration, format_usage_percent,
    format_window_label, keeps_running, login_identity_line, login_problem, login_state_badges,
    login_subline, login_usage, next_reset, order_logins, parse_open_code_version, plan_label,
    provider_logins_view, rate_limit_window_tooltip, rotation_accounts, rotation_control_issue,
    rotation_row, rotation_status, rotation_swap, secret_problem, secret_ready, sessions_stopped,
    sign_in_flow, sign_in_not_activated, usage_limit_notice, usage_source_key, usage_tone,
    window_key,
};
use minicode_app_client::rules::harness_login::{
    is_harness_auth_error, latest_turn_needs_harness_login,
};
use minicode_app_client::rules::time::ClockFormat;
use minicode_protocol::accounts::{
    AccountRotationView, AccountsSnapshot, CredentialManagerView, LimitWindow, SignInProgress,
    UsageReport, UsageReset, UsageSource,
};
use minicode_protocol::providers::{FolderInspection, ProviderBinary};
use minicode_protocol::sessions::UsageLimit;
use serde_json::{Value, json};

use super::super::{text_field, typed};
use super::numeric_cases as pure_cases;

pub(super) fn to_json<T: serde::Serialize>(value: &T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|error| error.to_string())
}

const ACTIONS: [PlaceAction; 3] = [PlaceAction::Activate, PlaceAction::Move, PlaceAction::Park];

fn view_case(input: &Value) -> Result<Value, String> {
    let provider: LoginProvider = typed(&input["provider"], "login provider")?;
    let snapshot: Option<AccountsSnapshot> = typed(&input["snapshot"], "accounts snapshot")?;
    let usage: HashMap<String, UsageReport> = typed(&input["usage"], "usage map")?;
    let labels: BTreeMap<String, String> = typed(&input["labels"], "labels")?;
    let now = input["now"].as_i64().ok_or("input.now")?;
    let snapshot = snapshot.as_ref();
    let view = provider_logins_view(provider, snapshot, &usage, &labels);
    let name = provider.as_str();
    let logins = view
        .logins
        .iter()
        .map(|login| {
            let places = view
                .places
                .iter()
                .map(|target| {
                    let previews = ACTIONS
                        .iter()
                        .flat_map(|action| [false, true].map(|keep| account_change_preview(&view, login, &target.id, *action, keep)))
                        .collect::<Vec<_>>();
                    Ok(json!({
                        "park": account_park_text(&view, login, &target.id),
                        "previews": to_json(&previews)?,
                        "stopped": ACTIONS.map(|action| sessions_stopped(action, &login.place_ids, &target.id, &view.places)),
                        "keeps": ACTIONS.map(|action| keeps_running(provider, action, login, target)),
                    }))
                })
                .collect::<Result<Vec<_>, String>>()?;
            let pickers = ACTIONS
                .iter()
                .map(|action| to_json(&account_picker_rows(&view, login, *action, snapshot)))
                .collect::<Result<Vec<_>, String>>()?;
            Ok(json!({
                "id": login.id,
                "name": login.display_name(name),
                "subline": login_subline(login.label.as_deref(), login.identity.as_ref(), login.kind, name),
                "identityLine": login_identity_line(login, name),
                "plan": plan_label(login.identity.as_ref().and_then(|identity| identity.plan.as_deref())),
                "problem": login_problem(login.status, login.expires_at, now),
                "badges": to_json(&login_state_badges(&login.id, &login.place_ids, &view.places))?,
                "placeAction": to_json(&account_place_action(&view, login, snapshot))?,
                "pickers": pickers,
                "places": places,
            }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(json!({
        "view": to_json(&view)?,
        "order": order_logins(&view.logins).iter().map(|login| login.id.clone()).collect::<Vec<_>>(),
        "logins": logins,
        "credentials": snapshot.map(|snapshot| credentials_state(&snapshot.manager)).map(|state| to_json(&state)).transpose()?,
    }))
}

pub fn view(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if input.get("provider").is_some() {
            return view_case(input);
        }
        if let Some(plan) = input.get("plan") {
            return Ok(json!(plan_label(plan.as_str())));
        }
        if let Some(secret) = input.get("secret") {
            let provider: LoginProvider = typed(&secret["provider"], "login provider")?;
            let value = text_field(secret, "value")?;
            return Ok(
                json!({ "problem": secret_problem(provider, value), "ready": secret_ready(provider, value) }),
            );
        }
        if let Some(manager) = input.get("manager") {
            let manager: CredentialManagerView = typed(manager, "credential manager")?;
            return to_json(&credentials_state(&manager));
        }
        if let Some(progress) = input.get("signedIn") {
            let progress: SignInProgress = typed(progress, "sign-in progress")?;
            return Ok(json!(sign_in_not_activated(&progress)));
        }
        let sign_in = &input["signIn"];
        let provider: LoginProvider = typed(&sign_in["provider"], "login provider")?;
        to_json(&sign_in_flow(
            sign_in["local"].as_bool().unwrap_or(false),
            provider,
        ))
    })
}

pub fn login_usage_cases(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(report) = input.get("report") {
            let report: Option<UsageReport> = typed(report, "usage report")?;
            return to_json(&login_usage(report.as_ref()));
        }
        if let Some(resets) = input.get("resets") {
            let list: Vec<UsageReset> = typed(&resets["resets"], "resets")?;
            let place_ids: Vec<String> = typed(&resets["placeIds"], "place ids")?;
            let places: Vec<LoginPlace> = typed::<Vec<Value>>(&input["places"], "places")?
                .into_iter()
                .map(|place| login_place(&place))
                .collect::<Result<_, _>>()?;
            return Ok(json!({
                "next": next_reset(&list).map(|reset| reset.id.clone()),
                "canUse": can_use_reset(&place_ids, &list, &places),
            }));
        }
        if let Some(source) = input.get("source") {
            let source: UsageSource = typed(source, "usage source")?;
            return Ok(json!(usage_source_key(&source)));
        }
        if let Some(asked) = input.get("accountAction") {
            let provider = asked["provider"].as_str().ok_or("accountAction.provider")?;
            let reason = serde_json::from_value(asked["reason"].clone())
                .map_err(|error| format!("accountAction.reason: {error}"))?;
            return Ok(json!(account_action(provider, reason)));
        }
        if let Some(fill) = input.get("fill") {
            return Ok(json!(meter_fill(number(fill)?)));
        }
        let window: LimitWindow = typed(&input["window"], "limit window")?;
        Ok(json!(window_key(&window)))
    })
}

fn login_place(place: &Value) -> Result<LoginPlace, String> {
    Ok(LoginPlace {
        id: text_field(place, "id")?.to_owned(),
        path: text_field(place, "path")?.to_owned(),
        harness: typed(&place["harness"], "harness")?,
        spawnable: place["spawnable"].as_bool().unwrap_or(false),
        live_sessions: typed(&place["liveSessions"], "live sessions")?,
        unavailable: typed(&place["unavailable"], "unavailable")?,
        login: typed(&place["login"], "place login")?,
    })
}

fn number(value: &Value) -> Result<f64, String> {
    match value {
        Value::String(text) if text == "NaN" => Ok(f64::NAN),
        other => other
            .as_f64()
            .ok_or_else(|| format!("{other} is not a number")),
    }
}

pub fn rate_limits(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(percent) = input.get("percent") {
            let value = number(percent)?;
            return Ok(json!({
                "clamped": clamp_used_percent(value),
                "shown": format_usage_percent(value),
                "tone": to_json(&usage_tone(value))?,
            }));
        }
        if let Some(minutes) = input["windowMinutes"].as_u64() {
            return Ok(json!(format_window_label(minutes)));
        }
        if let Some(ms) = input["ms"].as_i64() {
            return Ok(
                json!({ "duration": format_reset_duration(ms), "countdown": format_reset_countdown(ms) }),
            );
        }
        if let Some(tooltip) = input.get("tooltip") {
            let window: LimitWindow = typed(&tooltip["window"], "limit window")?;
            return Ok(json!(rate_limit_window_tooltip(
                &window,
                tooltip["now"].as_i64().ok_or("tooltip.now")?,
                tooltip["showRemaining"].as_bool().unwrap_or(false)
            )));
        }
        let notice = &input["notice"];
        let now = notice["now"].as_i64().ok_or("notice.now")?;
        let utc = jiff::tz::TimeZone::UTC;
        let limit: UsageLimit = typed(notice, "usage limit")?;
        to_json(&usage_limit_notice(
            &limit,
            notice["provider"].as_str().unwrap_or_default(),
            now,
            ClockFormat::TwentyFourHour,
            &utc,
            &NoDates,
        ))
    })
}

struct NoDates;

impl minicode_app_client::rules::time::DateText for NoDates {
    fn date(&self, _: jiff::civil::Date, _: bool) -> String {
        String::new()
    }
    fn weekday(&self, _: jiff::civil::Date, _: bool) -> String {
        String::new()
    }
    fn clock(&self, _: jiff::civil::Time, _: ClockFormat) -> String {
        String::new()
    }
    fn date_time(&self, _: jiff::civil::DateTime) -> String {
        String::new()
    }
}

pub fn window(cases: &Value) -> Result<(), String> {
    use minicode_app_client::rules::accounts::{
        FailedRead, LoginKind, day_time_text, failed_read_text, format_usage_limit_reset,
        is_stale_read, login_details, meter_footer, meter_title, reset_time, rotation_line_text,
        stale_read_text, tightest_window,
    };
    use minicode_protocol::accounts::{AccountIdentity, AccountStatus};

    use super::super::{clock_format, zoned};

    pure_cases(cases, |input| {
        let (tz, text) = zoned(input)?;
        let now = input["now"].as_i64().ok_or("input.now")?;
        if let Some(day) = input.get("dayTime") {
            let at = day["at"].as_i64().ok_or("dayTime.at")?;
            return Ok(json!(day_time_text(
                at,
                now,
                clock_format(day)?,
                &tz,
                &text
            )));
        }
        if let Some(windows) = input.get("tightest") {
            let windows: Vec<LimitWindow> = typed(windows, "limit windows")?;
            return to_json(&tightest_window(&windows));
        }
        if let Some(meter) = input.get("meter") {
            let clock = clock_format(meter)?;
            let resets_at = meter["resetsAt"].as_i64();
            return Ok(json!({
                "footer": meter_footer(resets_at, now, clock, &tz, &text),
                "title": meter_title(resets_at, now, clock, &tz, &text),
                "reset": resets_at.map(|at| reset_time(at, now, clock, &tz, &text)),
            }));
        }
        if let Some(failed) = input.get("failed") {
            let read: FailedRead = typed(failed, "failed read")?;
            return Ok(json!(failed_read_text(&read, now, &tz, &text)));
        }
        if let Some(stale) = input.get("staleRead") {
            let read: FailedRead = typed(stale, "stale read")?;
            return Ok(json!({
                "stale": is_stale_read(&read, now),
                "text": stale_read_text(&read, now, clock_format(stale)?, &tz, &text),
            }));
        }
        if let Some(details) = input.get("details") {
            let login = LoginView {
                id: String::new(),
                place_ids: Vec::new(),
                status: AccountStatus::Ok,
                kind: typed::<LoginKind>(&details["kind"], "login kind")?,
                identity: typed::<Option<AccountIdentity>>(&details["identity"], "identity")?,
                label: None,
                expires_at: details["expiresAt"].as_i64(),
                key_hint: details["keyHint"].as_str().map(str::to_owned),
                usage: minicode_app_client::rules::accounts::LoginUsage::Reading,
                resets: Vec::new(),
            };
            return Ok(json!(login_details(&login, now, &tz, &text)));
        }
        if let Some(limit) = input.get("limitReset") {
            let at = limit["resetsAt"].as_i64().ok_or("limitReset.resetsAt")?;
            return Ok(json!(format_usage_limit_reset(
                at,
                now,
                clock_format(limit)?,
                &tz,
                &text
            )));
        }
        if let Some(notice) = input.get("notice") {
            let limit: UsageLimit = typed(notice, "usage limit")?;
            return to_json(&usage_limit_notice(
                &limit,
                notice["provider"].as_str().unwrap_or_default(),
                now,
                ClockFormat::TwentyFourHour,
                &tz,
                &text,
            ));
        }
        let line = &input["rotationLine"];
        let rotation: Option<AccountRotationView> = typed(&line["rotation"], "rotation")?;
        let snapshot = claude_snapshot(rotation);
        Ok(match rotation_row(Some(&snapshot)) {
            Some(row) => json!(rotation_line_text(
                &row.line,
                now,
                clock_format(line)?,
                &tz,
                &text
            )),
            None => Value::Null,
        })
    })
}

fn claude_snapshot(rotation: Option<AccountRotationView>) -> AccountsSnapshot {
    let account = |id: &str, places: &[&str]| {
        serde_json::from_value(json!({
            "id": id, "provider": "claude", "kind": "oauth", "identityKey": id,
            "placeIds": places, "createdAt": 1, "pooled": true, "status": "ok"
        }))
        .unwrap_or_else(|error| panic!("fixture account: {error}"))
    };
    AccountsSnapshot {
        places: Vec::new(),
        accounts: vec![account("own", &["default"]), account("work", &["work"])],
        manager: CredentialManagerView {
            status: minicode_protocol::accounts::ManagerState::Managing,
            namespace: None,
            pid: None,
        },
        rotation,
    }
}

pub fn rotation(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(accounts) = input.get("accounts") {
            let snapshot: AccountsSnapshot = typed(accounts, "accounts snapshot")?;
            return Ok(json!(
                rotation_accounts(Some(&snapshot))
                    .iter()
                    .map(|account| account.id.clone())
                    .collect::<Vec<_>>()
            ));
        }
        if let Some(issue) = input.get("issue") {
            let snapshot: Option<AccountsSnapshot> = typed(
                issue.get("snapshot").unwrap_or(&Value::Null),
                "accounts snapshot",
            )?;
            return Ok(json!(rotation_control_issue(
                issue["error"].as_str(),
                snapshot.as_ref(),
                UNMANAGED_ROTATION_NOTE
            )));
        }
        if let Some(row) = input.get("row") {
            let snapshot: AccountsSnapshot = typed(row, "accounts snapshot")?;
            return to_json(&rotation_row(Some(&snapshot)));
        }
        let rotation: Option<AccountRotationView> = typed(&input["rotation"], "rotation")?;
        let mut snapshot: AccountsSnapshot = typed(&full_claude(), "accounts snapshot")?;
        snapshot.rotation.clone_from(&rotation);
        let swaps = ["own", "work", "other"].map(|id| rotation_swap(rotation.as_ref(), id));
        Ok(json!({
            "status": rotation_status(rotation.as_ref()),
            "row": to_json(&rotation_row(Some(&snapshot)))?,
            "swaps": to_json(&swaps)?,
        }))
    })
}

fn full_claude() -> Value {
    let account = |id: &str, places: &[&str]| json!({ "id": id, "provider": "claude", "kind": "oauth", "identityKey": id, "placeIds": places, "createdAt": 1, "pooled": true, "status": "ok" });
    json!({
        "places": [],
        "accounts": [account("own", &["default", "@pi"]), account("tok", &["default"]), account("work", &["work"]), account("parked", &[]), account("bare", &[])],
        "manager": { "status": "managing" },
    })
}

pub fn cli_path(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(provider) = input["provider"].as_str() {
            let mut inspection: Value = input["inspection"].clone();
            inspection["path"] = Value::from("/bin/x");
            let binary: ProviderBinary = typed(&inspection, "provider binary")?;
            return Ok(json!(cli_path_problem(provider, &binary)));
        }
        if let Some(output) = input["parse"].as_str() {
            return Ok(json!(parse_open_code_version(output)));
        }
        let pair = &input["compare"];
        let order = compare_semver(
            pair[0].as_str().ok_or("compare[0]")?,
            pair[1].as_str().ok_or("compare[1]")?,
        );
        Ok(json!(order as i8))
    })
}

pub fn folder(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        let inspection: FolderInspection = typed(&input["inspection"], "folder inspection")?;
        Ok(json!(folder_problem(
            text_field(input, "harness")?,
            &inspection
        )))
    })
}

pub fn harness_login(cases: &Value) -> Result<(), String> {
    pure_cases(cases, |input| {
        if let Some(message) = input["message"].as_str() {
            return Ok(json!(is_harness_auth_error(message)));
        }
        let blocks: Vec<minicode_protocol::sessions::Block> =
            typed(&input["blocks"], "list of blocks")?;
        let blocks: Vec<std::sync::Arc<_>> = blocks.into_iter().map(std::sync::Arc::new).collect();
        Ok(json!(latest_turn_needs_harness_login(&blocks)))
    })
}
