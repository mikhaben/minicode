mod calls;
mod flow;
mod jobs;
mod requests;
mod store;
mod usage;

pub use calls::*;
pub use flow::*;
pub use jobs::*;
pub use requests::*;
pub use store::*;
pub use usage::*;

use minicode_protocol::accounts::AccountProvider;

use crate::rules::accounts::LoginProvider;

pub const POOL_PROVIDERS: [AccountProvider; 4] = [
    AccountProvider::Claude,
    AccountProvider::Codex,
    AccountProvider::Opencode,
    AccountProvider::Antigravity,
];

pub fn login_provider(provider: AccountProvider) -> Option<LoginProvider> {
    match provider {
        AccountProvider::Claude => Some(LoginProvider::Claude),
        AccountProvider::Codex => Some(LoginProvider::Codex),
        AccountProvider::Opencode => Some(LoginProvider::Opencode),
        AccountProvider::Antigravity => Some(LoginProvider::Antigravity),
        AccountProvider::Unknown => None,
    }
}
