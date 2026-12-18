use super::*;

pub(super) fn pi_source(provider: Provider) -> Option<UsageSource> {
    let provider = match provider {
        Provider::Claude => PiUsageProvider::Anthropic,
        Provider::Codex => PiUsageProvider::OpenaiCodex,
        _ => return None,
    };
    Some(UsageSource::Pi { provider })
}

pub(super) const PI_AFTER_REQUEST: &str = "accounts.pi_usage.after_request";

pub(super) const WEEK_SECONDS: i64 = 604_800;

pub(super) fn pi_unavailable(reason: UsageFailureReason, message: &str) -> Read {
    missed(Miss::NoUsage, reason, message)
}

pub(super) fn pi_error(reason: UsageFailureReason, message: impl Into<String>) -> Read {
    missed(Miss::Failed, reason, &message.into())
}

pub(super) fn pi_window(
    kind: LimitWindowKind,
    used_percent: f64,
    minutes: u64,
    resets_at: Option<i64>,
) -> LimitWindow {
    let label = if kind == LimitWindowKind::Session {
        "5-hour"
    } else {
        "Weekly"
    };
    LimitWindow {
        observed_at: None,
        kind,
        model: None,
        label: label.to_owned(),
        used_percent,
        window_minutes: minutes,
        resets_at,
    }
}

pub(super) fn integer(value: &Value) -> Option<i64> {
    if let Some(n) = value.as_i64() {
        return Some(n);
    }
    if value.as_u64().is_some() {
        return Some(i64::MAX);
    }
    let n = value.as_f64()?;
    (n.is_finite() && n.fract() == 0.0).then(|| n.clamp(i64::MIN as f64, i64::MAX as f64) as i64)
}

pub(super) fn parse_pi_usage(provider: &str, raw: &[u8]) -> Read {
    let bad = || {
        pi_error(
            UsageFailureReason::UnexpectedResponse,
            "Pi usage response was unexpected. Try refreshing.",
        )
    };
    let Ok(parsed) = serde_json::from_slice::<Value>(raw) else {
        return bad();
    };
    let value = object(Some(&parsed));
    let percent = |value: Option<&Value>| {
        value
            .and_then(Value::as_f64)
            .filter(|n| n.is_finite() && (0.0..=100.0).contains(n))
    };
    let (mut session, mut weekly): (Option<LimitWindow>, Option<LimitWindow>) = (None, None);
    if provider == "anthropic" {
        for (key, minutes) in [("five_hour", 300), ("seven_day", 10_080)] {
            let Some(row) = value
                .and_then(|value| value.get(key))
                .filter(|row| !row.is_null())
            else {
                continue;
            };
            let Some(row) = row.as_object() else {
                return bad();
            };
            let Some(used) = percent(row.get("utilization")) else {
                return bad();
            };
            let resets_at = match row.get("resets_at").filter(|reset| !reset.is_null()) {
                None => None,
                Some(Value::String(reset)) => match parse_time(reset).filter(|ms| *ms >= 0) {
                    Some(ms) => Some(ms),
                    None => return bad(),
                },
                Some(_) => return bad(),
            };
            if minutes == 300 {
                session = Some(pi_window(
                    LimitWindowKind::Session,
                    used,
                    minutes,
                    resets_at,
                ));
            } else {
                weekly = Some(pi_window(LimitWindowKind::Weekly, used, minutes, resets_at));
            }
        }
    } else {
        let Some(limits) = value.and_then(|value| object(value.get("rate_limit"))) else {
            return bad();
        };
        for key in ["primary_window", "secondary_window"] {
            let Some(row) = limits.get(key).filter(|row| !row.is_null()) else {
                continue;
            };
            let Some(row) = row.as_object() else {
                return bad();
            };
            let used = percent(row.get("used_percent"));
            let seconds = row
                .get("limit_window_seconds")
                .and_then(integer)
                .filter(|seconds| *seconds > 0 && seconds % 60 == 0);
            let reset = match row.get("reset_at").filter(|reset| !reset.is_null()) {
                None => Ok(None),
                Some(reset) => match integer(reset).filter(|reset| *reset >= 0) {
                    Some(reset) => Ok(Some(reset)),
                    None => Err(()),
                },
            };
            let (Some(used), Some(seconds), Ok(reset)) = (used, seconds, reset) else {
                return bad();
            };
            let (slot, kind) = if seconds >= WEEK_SECONDS {
                (&mut weekly, LimitWindowKind::Weekly)
            } else {
                (&mut session, LimitWindowKind::Session)
            };
            if slot.is_some() {
                return bad();
            }
            *slot = Some(pi_window(
                kind,
                used,
                (seconds / 60).unsigned_abs(),
                reset.map(|reset| reset.saturating_mul(1000)),
            ));
        }
    }
    if session.is_none() && weekly.is_none() {
        return bad();
    }
    let meters = Meters {
        windows: session.into_iter().chain(weekly).collect(),
        resets: Vec::new(),
    };
    Read {
        usage: report(meters, None),
        failed: false,
        restriction: None,
        resets_read: ResetsRead::NotAsked,
    }
}

pub(super) async fn pi_usage(
    env: &AccountsEnv,
    provider: PiUsageProvider,
) -> Result<Read, BackendError> {
    let wire = pi_provider(provider)?;
    let owner = pi_owner(provider)?;
    let held = match slot(env, owner, PI, &[]) {
        Ok(held) => held,
        Err(AccountsError::UnknownPlace { .. }) => {
            let variable = env
                .harnesses
                .for_login_place(PI)
                .and_then(|harness| harness.descriptor().account_folder)
                .map_or("its folder variable", |folder| folder.env);
            return Ok(pi_unavailable(
                UsageFailureReason::CredentialUnreadable,
                &format!("Pi usage needs an absolute configuration directory. Check {variable}."),
            ));
        }
        Err(refused) => {
            return Ok(pi_error(
                UsageFailureReason::CredentialUnreadable,
                format!("Could not read Pi configuration: {refused}"),
            ));
        }
    };
    let credential = match held.held_login(env.clock.now_ms()).await {
        Ok(credential) => credential,
        Err(reason) => return Ok(no_held_login(reason)),
    };
    let mut headers = vec![
        bearer(&credential.access),
        header("User-Agent", APP_USER_AGENT),
    ];
    let url = if owner == Provider::Claude {
        headers.push(header("anthropic-beta", OAUTH_BETA));
        OAUTH_USAGE_WITHOUT_RESETS_URL
    } else {
        if let Some(account) = &credential.account_id {
            headers.push(header("ChatGPT-Account-Id", account.clone()));
        }
        CODEX_USAGE_URL
    };
    let request = get(url, headers, USAGE_TIMEOUT);
    let mut result = match env.http.send(request).await {
        Err(limit) => {
            return Ok(pi_error(
                UsageFailureReason::TooLarge,
                format!(
                    "Pi usage response was too large or unreadable: {}",
                    response_limit(limit)
                ),
            ));
        }
        Ok(HttpOutcome::Response {
            status,
            body,
            headers,
        }) => {
            let restriction = (owner == Provider::Claude)
                .then(|| super::super::provider_error::Restriction::parse(&body))
                .flatten();
            let read = if let Some(restriction) = restriction {
                restricted(restriction)
            } else {
                match status {
                    200 => parse_pi_usage(wire, &body),
                    401 => pi_error(
                        UsageFailureReason::NotReported,
                        "Pi usage was refused. Resume through Pi to renew its access token, then refresh usage.",
                    ),
                    403 => pi_error(
                        UsageFailureReason::Forbidden,
                        "Usage is unavailable for this Pi account.",
                    ),
                    _ => pi_error(
                        UsageFailureReason::ProviderError,
                        "Could not fetch Pi usage. Try refreshing.",
                    ),
                }
            };
            retry_from(read, env, &headers)
        }
        Ok(HttpOutcome::Declined(_) | HttpOutcome::Ambiguous(_)) => pi_error(
            UsageFailureReason::Unreachable,
            "Could not fetch Pi usage. Try refreshing.",
        ),
    };
    if owner == Provider::Claude
        && super::claude::may_be_paused(&result)
        && super::claude::subscription_paused(env, &credential.access).await
    {
        result = super::claude::paused_subscription(super::claude::SUBSCRIPTION_PAUSED, &result);
    }
    let _ = tokio::task::spawn_blocking(|| testing::pause(PI_AFTER_REQUEST)).await;
    Ok(match held.held_login(env.clock.now_ms()).await {
        Ok(after) if after == credential => result,
        _ => pi_error(
            UsageFailureReason::LoginChanged,
            "Pi credentials changed. Refresh usage to read the current account.",
        ),
    })
}

pub(super) fn no_held_login(reason: NoHeldLogin) -> Read {
    match reason {
        NoHeldLogin::Unavailable(message) => {
            pi_unavailable(UsageFailureReason::NotSignedIn, &message)
        }
        NoHeldLogin::Error(message) => pi_error(UsageFailureReason::CredentialUnreadable, message),
        NoHeldLogin::AccessExpired(message) => pi_error(UsageFailureReason::NotReported, message),
    }
}

pub(crate) fn pi_provider(provider: PiUsageProvider) -> Result<&'static str, BackendError> {
    match provider {
        PiUsageProvider::Anthropic => Ok("anthropic"),
        PiUsageProvider::OpenaiCodex => Ok("openai-codex"),
        PiUsageProvider::Unknown => Err(bad_source("an unknown pi provider")),
    }
}

pub(super) fn pi_owner(provider: PiUsageProvider) -> Result<Provider, BackendError> {
    match provider {
        PiUsageProvider::Anthropic => Ok(Provider::Claude),
        PiUsageProvider::OpenaiCodex => Ok(Provider::Codex),
        PiUsageProvider::Unknown => Err(bad_source("an unknown pi provider")),
    }
}

pub(super) fn bad_source(what: &str) -> BackendError {
    BackendError::new(ErrorCode::BadRequest, format!("usage.get names {what}"))
}
