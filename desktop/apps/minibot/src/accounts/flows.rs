use super::*;

impl Accounts {
    pub fn open_add(
        &mut self,
        provider: AccountProvider,
        account: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.add_account = account;
        self.open(Dialog::Add(provider), cx);
    }
}

pub(super) fn sign_in_words(progress: &SignInProgress) -> &'static str {
    use minicode_connection::minicode_protocol::accounts::SignInState;
    match progress.state {
        SignInState::Expired if progress.flow == SignInFlow::Loopback => "Browser sign-in expired.",
        SignInState::Expired => "The code expired.",
        SignInState::Failed | SignInState::Cancelled => {
            if progress.reason.as_deref() == Some("code_rejected") {
                "That code didn’t work. Open the page for a new one."
            } else {
                "Sign-in stopped."
            }
        }
        SignInState::Exchanging | SignInState::Adopting => "Finishing sign-in",
        _ => match progress.flow {
            SignInFlow::Loopback => "Waiting for browser login",
            SignInFlow::Device => "Waiting for approval",
            _ => "Sign in on this machine’s behalf, then copy the code it shows",
        },
    }
}
