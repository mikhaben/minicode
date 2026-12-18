use serde_json::Value;

use minicode_protocol::accounts::UsageFailureReason;

pub(crate) fn blocks_account(reason: UsageFailureReason) -> bool {
    matches!(
        reason,
        UsageFailureReason::SubscriptionPaused
            | UsageFailureReason::CreditsExhausted
            | UsageFailureReason::NoSubscription
            | UsageFailureReason::AccountRestricted
    )
}

const OAUTH_ORG_NOT_ALLOWED: &str =
    "OAuth authentication is currently not allowed for this organization";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Restriction {
    Billing,
    OnHold,
    Verification,
    Organization,
}

impl Restriction {
    pub(crate) fn from_code(code: &str) -> Option<Self> {
        match code {
            "billing_error" => Some(Self::Billing),
            "account_on_hold" => Some(Self::OnHold),
            "verification_required" => Some(Self::Verification),
            "oauth_org_not_allowed" => Some(Self::Organization),
            _ => None,
        }
    }

    pub(crate) fn parse(body: &[u8]) -> Option<Self> {
        let value: Value = serde_json::from_slice(body).ok()?;
        if [value.pointer("/error/message"), value.get("message")]
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .any(|message| message.contains(OAUTH_ORG_NOT_ALLOWED))
        {
            return Some(Self::Organization);
        }
        [
            value.pointer("/error/code"),
            value.pointer("/error/type"),
            value.get("error"),
            value.get("code"),
            value.get("error_description"),
        ]
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .find_map(Self::from_code)
    }

    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::Billing => "billing_error",
            Self::OnHold => "account_on_hold",
            Self::Verification => "verification_required",
            Self::Organization => "oauth_org_not_allowed",
        }
    }

    pub(crate) fn message(self) -> &'static str {
        match self {
            Self::Billing => {
                "Claude reported a billing problem. Check the subscription and invoices in Claude."
            }
            Self::OnHold => {
                "This Claude account is on hold. Resolve the restriction with Claude before signing in again."
            }
            Self::Verification => {
                "Claude requires account verification. Complete it in Claude before signing in again."
            }
            Self::Organization => {
                "Claude refused this login's subscription access: a payment may be past due, or the organization disabled Claude Code access. Check billing in Claude."
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_explicit_codes_identify_the_provider_restriction() {
        for (body, expected) in [
            (r#"{"error":"account_on_hold"}"#, Restriction::OnHold),
            (
                r#"{"error":{"code":"billing_error"}}"#,
                Restriction::Billing,
            ),
            (
                r#"{"error":{"type":"verification_required"}}"#,
                Restriction::Verification,
            ),
            (
                r#"{"code":"oauth_org_not_allowed"}"#,
                Restriction::Organization,
            ),
            (
                r#"{"error":"access_denied","error_description":"billing_error"}"#,
                Restriction::Billing,
            ),
            (
                r#"{"type":"error","error":{"type":"permission_error","message":"OAuth authentication is currently not allowed for this organization."}}"#,
                Restriction::Organization,
            ),
        ] {
            assert_eq!(Restriction::parse(body.as_bytes()), Some(expected));
        }
        for body in [
            r#"{"error":{"type":"permission_error","message":"subscription paused"}}"#,
            r#"{"message":"account_on_hold"}"#,
            "unreadable",
        ] {
            assert_eq!(Restriction::parse(body.as_bytes()), None);
        }
    }
}
