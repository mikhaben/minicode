use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoginRepair {
    SignIn,
    ReplaceToken,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoginNotice {
    pub badge: &'static str,
    pub title: &'static str,
    pub message: &'static str,
    pub repair: LoginRepair,
}

pub const FAILURE_BADGE: &str = "Error";

pub fn login_notice(
    kind: LoginKind,
    status: AccountStatus,
    expires_at: Option<i64>,
    now: i64,
) -> Option<LoginNotice> {
    let problem = login_problem(status, expires_at, now)?;
    if status == AccountStatus::Uncertain {
        return Some(LoginNotice {
            badge: "Unconfirmed",
            title: problem,
            message: "This login could not be confirmed. Wait for a retry or sign in again.",
            repair: LoginRepair::SignIn,
        });
    }
    let signs_in = kind == LoginKind::Oauth;
    let repair = if signs_in {
        LoginRepair::SignIn
    } else {
        LoginRepair::ReplaceToken
    };
    let message = match (status == AccountStatus::Reconnect, signs_in) {
        (true, true) => {
            "The provider stopped accepting this login. Sign in again to keep using it."
        }
        (true, false) => {
            "The provider stopped accepting this token. Replace it with a new one to keep using it."
        }
        (false, true) => "This login’s token expired. Sign in again to renew it.",
        (false, false) => "This token expired. Replace it with a new one to keep using it.",
    };
    Some(LoginNotice {
        badge: "Expired",
        title: problem,
        message,
        repair,
    })
}

pub fn place_change_progress(action: PlaceAction, harness: &str) -> String {
    let title = harness_title_text(harness);
    match action {
        PlaceAction::Activate => format!("Activating {title}"),
        PlaceAction::Move => format!("Moving to {title}"),
        PlaceAction::Park => format!("Parking from {title}"),
    }
}

pub fn place_change_failure(action: PlaceAction) -> &'static str {
    match action {
        PlaceAction::Activate => "Activation failed",
        PlaceAction::Move => "Move failed",
        PlaceAction::Park => "Park failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_expired_or_refused_login_names_its_repair_by_kind() {
        let oauth = login_notice(LoginKind::Oauth, AccountStatus::Ok, Some(10), 10)
            .expect("an expired browser login");
        assert_eq!(
            (oauth.badge, oauth.title, oauth.repair),
            ("Expired", "Token expired", LoginRepair::SignIn)
        );
        let token = login_notice(LoginKind::Token, AccountStatus::Ok, Some(10), 10)
            .expect("an expired setup token");
        assert_eq!(token.repair, LoginRepair::ReplaceToken);
        let refused = login_notice(LoginKind::Oauth, AccountStatus::Reconnect, None, 10)
            .expect("a refused login");
        assert_eq!((refused.badge, refused.title), ("Expired", "Sign in again"));
        assert_eq!(
            login_notice(LoginKind::Oauth, AccountStatus::Ok, Some(11), 10),
            None
        );
    }

    #[test]
    fn a_lost_refresh_reply_does_not_claim_the_login_expired() {
        let notice = login_notice(LoginKind::Oauth, AccountStatus::Uncertain, Some(10), 10)
            .expect("an unconfirmed refresh");
        assert_eq!(notice.title, "Refresh unconfirmed");
        assert_ne!(notice.badge, "Expired");
        assert_eq!(notice.repair, LoginRepair::SignIn);
    }

    #[test]
    fn a_running_place_change_names_the_harness_it_changes() {
        assert_eq!(
            place_change_progress(PlaceAction::Activate, "claude"),
            "Activating Claude Code"
        );
        assert_eq!(
            place_change_progress(PlaceAction::Park, "pi"),
            format!("Parking from {}", harness_title_text("pi"))
        );
    }
}
