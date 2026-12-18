use serde_json::Value;

use minicode_protocol::accounts::UsageFailureReason;

pub(crate) struct Standing {
    pub(crate) reason: UsageFailureReason,
    pub(crate) message: String,
}

const PLANS_WITHOUT_CODEX: [&str; 3] = ["free", "go", "guest"];

pub(crate) fn codex_standing(raw: &Value) -> Option<Standing> {
    let app = raw.get("rateLimits").filter(|limits| limits.is_object());
    let field = |wham: &str, app_server: &str| -> Option<&Value> {
        match app {
            Some(limits) => limits.pointer(app_server),
            None => raw.pointer(wham),
        }
        .filter(|value| !value.is_null())
    };
    let reached = field("/rate_limit_reached_type", "/rateLimitReachedType")
        .and_then(|kind| kind.get("type").unwrap_or(kind).as_str());
    let blocked = |message: &str| Standing {
        reason: UsageFailureReason::CreditsExhausted,
        message: message.to_owned(),
    };
    match reached {
        Some("workspace_owner_credits_depleted") => {
            return Some(blocked(
                "Your workspace is out of credits. Add credits to continue.",
            ));
        }
        Some("workspace_member_credits_depleted") => {
            return Some(blocked(
                "Your workspace is out of credits. Ask your workspace owner to refill it.",
            ));
        }
        Some("workspace_owner_usage_limit_reached") => {
            return Some(blocked(
                "You hit the spend cap set in your workspace. Increase it to continue.",
            ));
        }
        Some("workspace_member_usage_limit_reached") => {
            return Some(blocked(
                "You hit the spend cap your workspace owner set. Ask an owner to increase it.",
            ));
        }
        _ => {}
    }
    let spend_reached = field("/spend_control/reached", "/spendControlReached")
        .and_then(Value::as_bool)
        == Some(true);
    if spend_reached {
        return Some(blocked(
            "You hit your Codex spend cap. Increase it to continue.",
        ));
    }
    let plan = field("/plan_type", "/planType").and_then(Value::as_str);
    let windows = match app {
        Some(limits) => ["primary", "secondary"]
            .iter()
            .any(|key| limits.get(*key).is_some_and(|window| !window.is_null())),
        None => raw.get("rate_limit").is_some_and(|limit| !limit.is_null()),
    };
    if !windows && plan.is_some_and(|plan| PLANS_WITHOUT_CODEX.contains(&plan)) {
        return Some(Standing {
            reason: UsageFailureReason::NoSubscription,
            message: "Your ChatGPT plan doesn't include Codex. Upgrade to Plus to use it."
                .to_owned(),
        });
    }
    let allowed = match app {
        Some(_) => raw.get("ordinaryUsageAllowed").and_then(Value::as_bool),
        None => raw.pointer("/rate_limit/allowed").and_then(Value::as_bool),
    };
    let limit_reached = raw
        .pointer("/rate_limit/limit_reached")
        .and_then(Value::as_bool)
        == Some(true);
    let usable_credits = field("/credits", "/credits").is_some_and(|credits| {
        ["unlimited", "has_credits", "hasCredits"]
            .iter()
            .any(|key| credits.get(*key).and_then(Value::as_bool) == Some(true))
    });
    let window_spent = |window: Option<&Value>, key: &str| {
        window
            .and_then(|window| window.get(key))
            .and_then(Value::as_f64)
            .is_some_and(|used| used >= 100.0)
    };
    let spent = match app {
        Some(limits) => ["primary", "secondary"]
            .iter()
            .any(|key| window_spent(limits.get(*key), "usedPercent")),
        None => ["/rate_limit/primary_window", "/rate_limit/secondary_window"]
            .iter()
            .any(|pointer| window_spent(raw.pointer(pointer), "used_percent")),
    };
    ((allowed == Some(false) || limit_reached) && !usable_credits && !spent).then(|| Standing {
        reason: UsageFailureReason::UsageLimited,
        message: "Codex says this account's usage limit is reached".to_owned(),
    })
}
