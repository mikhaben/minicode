use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock, RwLockWriteGuard};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use minicode_protocol::AppId;
use subtle::ConstantTimeEq;

use super::AgentMode;

#[derive(Clone)]
pub struct GrantToken(String);

impl GrantToken {
    fn generate() -> GrantToken {
        GrantToken(URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>()))
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    fn matches(&self, presented: &str) -> bool {
        bool::from(self.0.as_bytes().ct_eq(presented.as_bytes()))
    }
}

impl PartialEq for GrantToken {
    fn eq(&self, other: &GrantToken) -> bool {
        self.matches(&other.0)
    }
}

impl Eq for GrantToken {}

impl fmt::Debug for GrantToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("GrantToken(<redacted>)")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnGrant {
    pub token: GrantToken,
    pub session_id: String,
    pub run_id: String,
    pub mode: AgentMode,
    pub app: AppId,
}

#[derive(Debug, Default)]
pub struct AgentGrants {
    grants: HashMap<String, TurnGrant>,
    secrets: HashMap<String, GrantToken>,
}

impl AgentGrants {
    pub fn token(&mut self, session_id: &str) -> GrantToken {
        self.secrets
            .entry(session_id.to_owned())
            .or_insert_with(GrantToken::generate)
            .clone()
    }

    pub fn activate(
        &mut self,
        session_id: &str,
        run_id: &str,
        mode: AgentMode,
        app: AppId,
    ) -> TurnGrant {
        let grant = TurnGrant {
            token: self.token(session_id),
            session_id: session_id.to_owned(),
            run_id: run_id.to_owned(),
            mode,
            app,
        };
        self.grants.insert(session_id.to_owned(), grant.clone());
        grant
    }

    pub fn revoke(&mut self, session_id: &str, run_id: &str) {
        if self
            .grants
            .get(session_id)
            .is_some_and(|grant| grant.run_id == run_id)
        {
            self.grants.remove(session_id);
        }
    }

    pub fn forget(&mut self, session_id: &str) {
        self.grants.remove(session_id);
        self.secrets.remove(session_id);
    }

    pub fn clear(&mut self) {
        self.grants.clear();
        self.secrets.clear();
    }

    pub fn resolve(&self, token: &str) -> Option<TurnGrant> {
        self.grants
            .values()
            .find(|grant| grant.token.matches(token))
            .cloned()
    }

    pub fn of_session(&self, session_id: &str) -> Option<&TurnGrant> {
        self.grants.get(session_id)
    }
}

#[derive(Debug, Default)]
pub(crate) struct GrantLedger(Arc<RwLock<AgentGrants>>);

impl GrantLedger {
    pub(crate) fn resolver(&self) -> GrantResolver {
        GrantResolver(Arc::clone(&self.0))
    }

    pub(crate) fn token(&self, session_id: &str) -> GrantToken {
        self.write().token(session_id)
    }

    pub(crate) fn resolve(&self, token: &str) -> Option<TurnGrant> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .resolve(token)
    }

    pub(crate) fn activate(&self, session_id: &str, run_id: &str, mode: AgentMode, app: AppId) {
        self.write().activate(session_id, run_id, mode, app);
    }

    pub(crate) fn keep_only(&self, session_id: &str, run_id: Option<&str>) {
        let mut grants = self.write();
        let stale = grants
            .of_session(session_id)
            .filter(|grant| Some(grant.run_id.as_str()) != run_id)
            .map(|grant| grant.run_id.clone());
        if let Some(stale) = stale {
            grants.revoke(session_id, &stale);
        }
    }

    pub(crate) fn forget(&self, session_id: &str) {
        self.write().forget(session_id);
    }

    pub(crate) fn clear(&self) {
        self.write().clear();
    }

    fn write(&self) -> RwLockWriteGuard<'_, AgentGrants> {
        self.0.write().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone)]
pub struct GrantResolver(Arc<RwLock<AgentGrants>>);

impl GrantResolver {
    pub fn resolve(&self, token: &str) -> Option<TurnGrant> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .resolve(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_resolves_only_while_its_turn_is_active() {
        let mut grants = AgentGrants::default();
        let token = grants.token("s1");
        assert_eq!(grants.resolve(token.expose()), None);
        let first = grants.activate("s1", "run-1", AgentMode::Orchestrate, AppId::MINICODE);
        assert_eq!(grants.resolve(token.expose()), Some(first));
        let second = grants.activate("s1", "run-2", AgentMode::Orchestrate, AppId::MINICODE);
        assert_eq!(second.token, token, "the token stays across turns");
        grants.revoke("s1", "run-1");
        assert_eq!(grants.resolve(token.expose()), Some(second));
        grants.revoke("s1", "run-2");
        assert_eq!(grants.resolve(token.expose()), None);
        grants.activate("s1", "run-3", AgentMode::Operator, AppId::MINICODE);
        grants.forget("s1");
        assert_eq!(grants.resolve(token.expose()), None);
        assert_ne!(
            grants.token("s1"),
            token,
            "a forgotten session gets a new secret"
        );
    }

    #[test]
    fn a_token_prints_no_part_of_its_secret() {
        let token = GrantToken::generate();
        let printed = format!(
            "{token:?} {:?}",
            TurnGrant {
                token: token.clone(),
                session_id: "s1".into(),
                run_id: "r1".into(),
                mode: AgentMode::Operator,
                app: AppId::MINICODE,
            }
        );
        assert!(!printed.contains(token.expose()), "{printed}");
        assert_eq!(token.expose().len(), 43, "32 bytes in unpadded base64url");
    }
}
