use serde_json::{Map, Value};

pub(crate) use minicode_harness::api::accounts::{jwt_claims, object, text};
use minicode_protocol::accounts::AccountIdentity;

fn capitalize(value: &str) -> String {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

fn is_multiplier_tier(tier: &str) -> bool {
    tier.strip_suffix('x')
        .and_then(|stem| stem.rsplit_once('_'))
        .is_some_and(|(_, digits)| {
            !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
        })
}

pub(crate) fn claude_plan(tier: Option<String>, word: Option<String>) -> Option<String> {
    let word = word.map(|word| word.strip_prefix("claude_").unwrap_or(&word).to_owned());
    let tier = tier.filter(|tier| is_multiplier_tier(tier));
    let plan = match (word, tier) {
        (Some(word), Some(tier)) if word == "max" => tier,
        (None, Some(tier)) => tier,
        (Some(word), _) => word,
        (None, None) => return None,
    };
    Some(capitalize(plan.strip_prefix("claude_").unwrap_or(&plan)))
}

pub(crate) fn claude_organization(profile: &Map<String, Value>) -> Option<String> {
    text(object(profile.get("organization"))?.get("name"))
}

pub(crate) fn parse_claude_identity(config: &Value) -> Option<AccountIdentity> {
    let root = config.as_object()?;
    let account = root.get("oauthAccount")?;
    let empty = Map::new();
    let account = account.as_object().unwrap_or(&empty);
    let plan = claude_plan(
        text(account.get("organizationRateLimitTier")),
        text(account.get("organizationType")),
    );
    Some(AccountIdentity {
        email: text(account.get("emailAddress")),
        name: text(account.get("displayName")).or_else(|| text(account.get("fullName"))),
        plan,
        organization: text(account.get("organizationName")),
    })
}

pub(crate) fn parse_google_token_identity(auth: &Map<String, Value>) -> Option<AccountIdentity> {
    let claims = text(auth.get("id_token")).and_then(|token| jwt_claims(&token));
    let userinfo = object(auth.get("userinfo"));
    let email = userinfo
        .and_then(|info| text(info.get("email")))
        .or_else(|| claims.as_ref().and_then(|claims| text(claims.get("email"))))
        .or_else(|| text(auth.get("email")));
    let name = userinfo
        .and_then(|info| text(info.get("name")))
        .or_else(|| claims.as_ref().and_then(|claims| text(claims.get("name"))))
        .or_else(|| text(auth.get("name")));
    let organization = userinfo
        .and_then(|info| text(info.get("hd")))
        .or_else(|| claims.as_ref().and_then(|claims| text(claims.get("hd"))))
        .or_else(|| text(auth.get("hd")));
    let plan = text(auth.get("plan"));
    if email.is_none() && name.is_none() && plan.is_none() && organization.is_none() {
        return None;
    }
    Some(AccountIdentity {
        email,
        name,
        plan,
        organization,
    })
}

pub(crate) fn codex_plan_label(raw: &str) -> Option<String> {
    let value = raw.trim();
    if value.is_empty() {
        return None;
    }
    let known = match value.to_lowercase().as_str() {
        "free" => "Free",
        "go" => "Go",
        "plus" => "Plus",
        "pro" => "Pro 20x",
        "prolite" | "pro lite" => "Pro 5x",
        "team" => "Team",
        "self_serve_business_prolite" => "Business 5x",
        "self_serve_business_usage_based" => "Business Flex",
        "business" => "Business",
        "ent26" | "enterprise" | "hc" => "Enterprise",
        "enterprise_cbp_automation" => "Enterprise Auto",
        "enterprise_cbp_usage_based" => "Enterprise Flex",
        "education" | "edu" => "Edu",
        "edu_plus" => "Edu Plus",
        "edu_pro" => "Edu Pro",
        _ => return Some(capitalize(value)),
    };
    Some(known.to_owned())
}

pub(crate) fn parse_codex_identity(auth: &Value) -> Option<AccountIdentity> {
    let token = text(object(auth.get("tokens")).and_then(|tokens| tokens.get("id_token")))?;
    let claims = jwt_claims(&token)?;
    let openai = object(claims.get("https://api.openai.com/auth"));
    let organization = openai
        .and_then(|openai| openai.get("organizations"))
        .and_then(Value::as_array)
        .and_then(|orgs| {
            orgs.iter()
                .filter_map(Value::as_object)
                .find(|org| org.get("is_default") == Some(&Value::Bool(true)))
        });
    let plan = text(openai.and_then(|openai| openai.get("chatgpt_plan_type")));
    Some(AccountIdentity {
        email: text(claims.get("email")).or_else(|| {
            text(object(claims.get("https://api.openai.com/profile")).and_then(|p| p.get("email")))
        }),
        name: text(claims.get("name")),
        plan: plan.and_then(|plan| codex_plan_label(&plan)),
        organization: text(organization.and_then(|org| org.get("title"))),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::Provider;
    use super::super::oauth::{claude_oauth_account, parse_claude_profile};
    use super::super::places::PI;
    use super::super::records::{Credential, HarnessMark, new_record};
    use super::super::slots::known_logins;
    use super::*;

    fn config_plan(account: Value) -> Option<String> {
        parse_claude_identity(&json!({ "oauthAccount": account })).and_then(|i| i.plan)
    }

    #[test]
    fn config_tier_serves_the_sign_in_plan() {
        let tier = "default_claude_max_20x";
        let profile = json!({
            "account": { "uuid": "acc" },
            "organization": { "uuid": "org", "rateLimitTier": tier, "organizationType": "claude_max" },
        });
        let (_, signed_in) = parse_claude_profile(profile.to_string().as_bytes()).unwrap();
        let plan = config_plan(json!({
            "organizationType": "claude_max",
            "organizationRateLimitTier": tier,
        }));
        assert_eq!(plan.as_deref(), Some("Default_claude_max_20x"));
        assert_eq!(plan, signed_in.plan);
    }

    #[test]
    fn config_without_a_tier_serves_its_organization_type() {
        let plan = config_plan(json!({ "organizationType": "claude_max" }));
        assert_eq!(plan.as_deref(), Some("Max"));
    }

    #[test]
    fn a_team_seat_with_max_limits_serves_its_team_plan() {
        let profile = json!({
            "account": { "uuid": "acc" },
            "organization": {
                "uuid": "org",
                "organization_type": "claude_team",
                "rate_limit_tier": "default_claude_max_5x",
            },
        });
        let (_, signed_in) = parse_claude_profile(profile.to_string().as_bytes()).unwrap();
        assert_eq!(signed_in.plan.as_deref(), Some("Team"));
        let plan = config_plan(json!({
            "organizationType": "claude_team",
            "organizationRateLimitTier": "default_claude_max_5x",
        }));
        assert_eq!(plan.as_deref(), Some("Team"));
    }

    #[test]
    fn config_tier_without_a_multiplier_serves_the_plan_word() {
        for tier in ["default_claude_ai", "default_claude_max_x", "max20x"] {
            let plan = config_plan(json!({
                "organizationType": "claude_pro",
                "organizationRateLimitTier": tier,
            }));
            assert_eq!(plan.as_deref(), Some("Pro"), "{tier}");
        }
    }

    #[test]
    fn written_back_organization_type_serves_the_same_plan() {
        let credential = Credential::ClaudeOauth {
            blob: "{}".to_owned(),
            oauth_account: json!({
                "accountUuid": "acc",
                "organizationUuid": "org",
                "organizationType": "claude_max",
                "organizationRateLimitTier": "default_claude_max_20x",
            })
            .to_string(),
        };
        let mut record = new_record("id".to_owned(), Provider::Claude, &credential, 0).unwrap();
        record.harness_marks.push(HarnessMark {
            place_id: PI.to_owned(),
            access_sha: String::new(),
            refresh_sha: String::new(),
        });
        let identity = record.identity.clone().unwrap();
        let written = [
            claude_oauth_account(&record.identity_key, &identity),
            known_logins(&[record]).remove(0).oauth_account,
        ];
        for account in written {
            let account: Value = serde_json::from_str(&account).unwrap();
            assert_eq!(
                config_plan(account).as_deref(),
                Some("Default_claude_max_20x")
            );
        }
    }
}
