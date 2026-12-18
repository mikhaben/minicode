use super::*;

const BETWEEN_STORES: &str = "accounts.test.between_stores";

pub(crate) struct TwoStoreHarness {
    pub(crate) native: Arc<dyn minicode_harness::api::Harness>,
    pub(crate) writes: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl minicode_harness::api::Harness for TwoStoreHarness {
    fn descriptor(&self) -> &minicode_harness::api::HarnessDescriptor {
        self.native.descriptor()
    }
    fn login_slot(
        &self,
        context: minicode_harness::api::accounts::SlotContext,
    ) -> Option<Box<dyn minicode_harness::api::accounts::LoginSlot>> {
        Some(Box::new(TwoStoreSlot {
            tokens: context.dir.join("keychain.json"),
            state: context.dir.join(".claude.json"),
            writes: Arc::clone(&self.writes),
        }))
    }
    async fn open(
        &self,
        _: minicode_harness::api::OpenRequest,
    ) -> Result<minicode_harness::api::OpenedSession, minicode_harness::api::HarnessError> {
        Err(minicode_harness::api::HarnessError::Unsupported {
            operation: "a login slot's test harness",
        })
    }
}

struct TwoStoreSlot {
    tokens: PathBuf,
    state: PathBuf,
    writes: Arc<std::sync::atomic::AtomicUsize>,
}

#[async_trait::async_trait]
impl minicode_harness::api::accounts::LoginSlot for TwoStoreSlot {
    async fn read(
        &self,
    ) -> Result<Option<crate::records::Credential>, minicode_harness::api::accounts::SlotError>
    {
        let Ok(blob) = std::fs::read_to_string(&self.tokens) else {
            return Ok(None);
        };
        let oauth_account =
            std::fs::read_to_string(&self.state).unwrap_or_else(|_| "null".to_owned());
        Ok(Some(crate::records::Credential::ClaudeOauth {
            blob,
            oauth_account,
        }))
    }
    async fn write(
        &self,
        credential: &crate::records::Credential,
        _: Option<Option<&crate::records::Credential>>,
    ) -> Result<(), minicode_harness::api::accounts::SlotError> {
        let crate::records::Credential::ClaudeOauth {
            blob,
            oauth_account,
        } = credential
        else {
            panic!("a Claude slot's test writes Claude logins");
        };
        self.writes
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        std::fs::write(&self.tokens, blob).unwrap();
        if minicode_kernel::testing::pause_armed(BETWEEN_STORES) {
            let _ = tokio::task::spawn_blocking(|| minicode_kernel::testing::pause(BETWEEN_STORES))
                .await;
        }
        if oauth_account != "null" {
            std::fs::write(&self.state, oauth_account).unwrap();
        }
        Ok(())
    }
    async fn clear(
        &self,
        _: Option<&crate::records::Credential>,
    ) -> Result<(), minicode_harness::api::accounts::SlotError> {
        panic!("reconciling a written login clears nothing");
    }
    async fn snapshot(
        &self,
    ) -> Result<
        Vec<(String, minicode_harness::api::accounts::BackupFile)>,
        minicode_harness::api::accounts::SlotError,
    > {
        Ok(Vec::new())
    }
    fn accepts(&self, credential: &crate::records::Credential) -> bool {
        matches!(credential, crate::records::Credential::ClaudeOauth { .. })
    }
    async fn held_secrets(
        &self,
    ) -> Result<Option<[Option<String>; 2]>, minicode_harness::api::accounts::SlotError> {
        Ok(None)
    }
}

fn claude_fixture() -> (Fixture, Arc<std::sync::atomic::AtomicUsize>) {
    let writes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let harness: Arc<dyn minicode_harness::api::Harness> = Arc::new(TwoStoreHarness {
        native: Arc::from(minicode_integrations::claude::harness()),
        writes: Arc::clone(&writes),
    });
    let fixture = fixture_with(vec![harness], Arc::new(NoHttp), None);
    fixture.folder(".claude");
    (fixture, writes)
}

pub(super) const CLAUDE_ACCOUNT: &str =
    r#"{"accountUuid":"acct-b","organizationUuid":"org-b","emailAddress":"b@example.com"}"#;

pub(super) fn claude_login(oauth_account: &str) -> crate::records::Credential {
    crate::records::Credential::ClaudeOauth {
        blob: r#"{"claudeAiOauth":{"accessToken":"access-b","refreshToken":"refresh-b","expiresAt":4102444800000}}"#.to_owned(),
        oauth_account: oauth_account.to_owned(),
    }
}

pub(super) async fn claude_write_begun(
    fixture: &Fixture,
    parked: &crate::records::Credential,
) -> String {
    use crate::journal::JournalEntry;
    use crate::records::{CredentialExt, new_record};

    let pool = &fixture.pool;
    let record = new_record(
        uuid::Uuid::new_v4().to_string(),
        Provider::Claude,
        &claude_login(CLAUDE_ACCOUNT),
        0,
    )
    .unwrap();
    pool.save_parked(&record, Some(parked)).await.unwrap();
    let place = JournalPlace {
        place_id: NATIVE_PLACE.to_owned(),
        path: fixture.folder(".claude").to_string_lossy().into_owned(),
    };
    let op = pool
        .journal
        .begin(OperationKind::Activate, Provider::Claude, &[place])
        .await
        .unwrap();
    pool.journal
        .note(
            &op,
            JournalEntry::Written {
                place_id: NATIVE_PLACE.to_owned(),
                account_id: record.id.clone(),
                fingerprint: parked.fingerprint().unwrap(),
                replaces: None,
            },
        )
        .await
        .unwrap();
    record.id
}

pub(super) async fn restarted(fixture: &Fixture) -> CredentialManager {
    let reconciler = Reconciler::new(fixture.pool.clone());
    let (manager, _lock, allowed) = fixture.manager(&reconciler).await;
    retried_until(&manager, &allowed, ManagerStatus::Managing).await;
    assert_eq!(fixture.journal_rows().await, 0);
    manager
}

#[test]
fn reconcile_completes_a_claude_identity_a_crash_left_behind() {
    if !rooted_paused(
        "tests::claude_reconcile::reconcile_completes_a_claude_identity_a_crash_left_behind",
        BETWEEN_STORES,
    ) {
        return;
    }
    runtime().block_on(async {
        let (fixture, _) = claude_fixture();
        let parked = claude_login(CLAUDE_ACCOUNT);
        let id = claude_write_begun(&fixture, &parked).await;
        let pool = fixture.pool.clone();
        let written = parked.clone();
        let crashed = tokio::spawn(async move {
            let slot = pool.slot(Provider::Claude, NATIVE_PLACE).await.unwrap();
            slot.write(&written, None).await
        });
        let pauses = PathBuf::from(std::env::var_os("MINICODE_TEST_ROOT").unwrap()).join("pause");
        let reached = pauses.join(format!("{BETWEEN_STORES}.reached"));
        tokio::time::timeout(WAIT, async {
            while !reached.exists() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        crashed.abort();
        let _ = crashed.await;
        std::fs::write(pauses.join(format!("{BETWEEN_STORES}.release")), "").unwrap();
        let slot = fixture
            .pool
            .slot(Provider::Claude, NATIVE_PLACE)
            .await
            .unwrap();
        let before = slot.read().await.unwrap().unwrap();
        let record = fixture.pool.record(Provider::Claude, &id).await.unwrap();
        assert!(
            !crate::records::matches(&record, &before).unwrap(),
            "the crash left the place nameless"
        );

        let manager = restarted(&fixture).await;
        let held = slot.read().await.unwrap().unwrap();
        let record = fixture.pool.record(Provider::Claude, &id).await.unwrap();
        assert!(
            crate::records::matches(&record, &held).unwrap(),
            "the place names its login again"
        );
        assert_eq!(
            held.secrets().unwrap(),
            parked.secrets().unwrap(),
            "the tokens stayed"
        );
        assert!(record.parked_at.is_none(), "the account is in its place");
        assert!(
            fixture
                .pool
                .parked(Provider::Claude, &id)
                .await
                .unwrap()
                .is_none(),
            "one place holds a chain"
        );
        manager.stop().await;
    });
}

#[test]
fn reconcile_writes_nothing_for_a_claude_login_that_landed() {
    if !rooted("tests::claude_reconcile::reconcile_writes_nothing_for_a_claude_login_that_landed") {
        return;
    }
    runtime().block_on(async {
        let (fixture, writes) = claude_fixture();
        let parked = claude_login(CLAUDE_ACCOUNT);
        let id = claude_write_begun(&fixture, &parked).await;
        let slot = fixture
            .pool
            .slot(Provider::Claude, NATIVE_PLACE)
            .await
            .unwrap();
        slot.write(&parked, None).await.unwrap();
        writes.store(0, std::sync::atomic::Ordering::SeqCst);

        let manager = restarted(&fixture).await;
        assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(
            fixture
                .pool
                .parked(Provider::Claude, &id)
                .await
                .unwrap()
                .is_none()
        );
        manager.stop().await;
    });
}

#[test]
fn reconcile_keeps_a_parked_claude_login_with_no_identity() {
    if !rooted("tests::claude_reconcile::reconcile_keeps_a_parked_claude_login_with_no_identity") {
        return;
    }
    runtime().block_on(async {
        let (fixture, writes) = claude_fixture();
        let parked = claude_login("null");
        let id = claude_write_begun(&fixture, &parked).await;
        let slot = fixture
            .pool
            .slot(Provider::Claude, NATIVE_PLACE)
            .await
            .unwrap();
        slot.write(&parked, None).await.unwrap();
        writes.store(0, std::sync::atomic::Ordering::SeqCst);

        let manager = restarted(&fixture).await;
        assert_eq!(writes.load(std::sync::atomic::Ordering::SeqCst), 0);
        assert!(
            fixture
                .pool
                .parked(Provider::Claude, &id)
                .await
                .unwrap()
                .is_some(),
            "the pool's copy stays"
        );
        manager.stop().await;
    });
}
