use std::ffi::OsStr;
use std::path::Path;

use sha2::{Digest, Sha256};
use unicode_normalization::UnicodeNormalization;

use minicode_kernel::EnvMap;

const SERVICE: &str = "Claude Code-credentials";

const FALLBACK_ACCOUNT: &str = "claude-code-user";

pub(crate) fn claude_keychain_services(folder: Option<&Path>) -> Vec<String> {
    let Some(folder) = folder else {
        return vec![SERVICE.to_owned()];
    };
    let path = folder.to_string_lossy();
    [path.to_string(), format!("{path}/")]
        .iter()
        .map(|path| {
            let normalized: String = path.nfc().collect();
            let digest = hex::encode(Sha256::digest(normalized.as_bytes()));
            format!("{SERVICE}-{}", &digest[..8])
        })
        .collect()
}

pub(crate) fn claude_keychain_account(
    vars: &EnvMap,
    passwd: &dyn Fn() -> Option<String>,
) -> String {
    let name = match vars.0.get(OsStr::new("USER")) {
        Some(user) if !user.is_empty() => user.to_str().map(str::to_owned),
        _ => passwd(),
    };
    match name {
        Some(name) if valid_account(&name) => name,
        _ => FALLBACK_ACCOUNT.to_owned(),
    }
}

pub(crate) fn claude_keychain_other_accounts(
    vars: &EnvMap,
    passwd: &dyn Fn() -> Option<String>,
) -> Vec<String> {
    let own = claude_keychain_account(vars, passwd);
    let user = vars
        .0
        .get(OsStr::new("USER"))
        .and_then(|user| user.to_str())
        .map(str::to_owned);
    let mut others: Vec<String> = Vec::new();
    for name in [user, passwd(), Some(FALLBACK_ACCOUNT.to_owned())]
        .into_iter()
        .flatten()
    {
        if !name.is_empty() && name != own && !others.contains(&name) {
            others.push(name);
        }
    }
    others
}

fn valid_account(name: &str) -> bool {
    !name.is_empty()
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}
