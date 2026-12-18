use std::sync::Arc;

use minicode_harness::admission::NATIVE_PLACE;

use super::super::Provider;
use super::super::records::Credential;
use super::super::store::SecretSlot;
use super::{
    CLAUDE_ACCOUNT, Fixture, NoHttp, TwoStoreHarness, claude_login, claude_write_begun,
    fixture_with, restarted, rooted, runtime,
};

const PI_AUTH: &str = ".pi/agent/auth.json";

fn claude_and_pi_fixture() -> Fixture {
    let claude: Arc<dyn minicode_harness::api::Harness> = Arc::new(TwoStoreHarness {
        native: Arc::from(minicode_integrations::claude::harness()),
        writes: Arc::default(),
    });
    let pi: Arc<dyn minicode_harness::api::Harness> =
        Arc::from(minicode_integrations::pi::harness());
    let fixture = fixture_with(vec![claude, pi], Arc::new(NoHttp), None);
    fixture.folder(".claude");
    fixture.folder(".pi/agent");
    fixture
}

fn pi_holds_unnamed_claude_login(fixture: &Fixture, access: &str, refresh: &str) -> String {
    let auth = format!(
        r#"{{"anthropic":{{"type":"oauth","access":"{access}","refresh":"{refresh}","expires":4102444800000}}}}"#
    );
    std::fs::write(fixture.home.join(PI_AUTH), &auth).unwrap();
    auth
}

async fn activation_landed_then_target_emptied(fixture: &Fixture, login: &Credential) -> String {
    let id = claude_write_begun(fixture, login).await;
    let pool = &fixture.pool;
    let [row] = &pool.journal.pending().await.unwrap()[..] else {
        panic!("one interrupted activation");
    };
    let mut record = pool.record(Provider::Claude, &id).await.unwrap();
    record.op_id = Some(row.op_id.0.clone());
    record.parked_at = None;
    pool.store.save(&record).await.unwrap();
    pool.store
        .write_secret(Provider::Claude, &id, SecretSlot::Tracked, login)
        .await
        .unwrap();
    pool.store
        .clear_secret(Provider::Claude, &id, SecretSlot::Credential)
        .await
        .unwrap();
    assert!(
        pool.slot(Provider::Claude, NATIVE_PLACE)
            .await
            .unwrap()
            .read()
            .await
            .unwrap()
            .is_none(),
        "the target folder lost the written login"
    );
    id
}

#[test]
fn a_displaced_activation_settles_beside_pis_unnamed_login_of_another_chain() {
    if !rooted(
        "tests::reconcile::a_displaced_activation_settles_beside_pis_unnamed_login_of_another_chain",
    ) {
        return;
    }
    runtime().block_on(async {
        let fixture = claude_and_pi_fixture();
        let pi_auth = pi_holds_unnamed_claude_login(&fixture, "pi-access", "pi-refresh");
        let login = claude_login(CLAUDE_ACCOUNT);
        let id = activation_landed_then_target_emptied(&fixture, &login).await;

        let manager = restarted(&fixture).await;
        assert_eq!(
            fixture.pool.parked(Provider::Claude, &id).await.unwrap(),
            Some(login),
            "the displaced chain went back to the pool"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.home.join(PI_AUTH)).unwrap(),
            pi_auth,
            "pi's login stays untouched"
        );
        manager.stop().await;
    });
}

#[test]
fn a_displaced_activation_whose_chain_pi_holds_unnamed_is_not_restored() {
    if !rooted(
        "tests::reconcile::a_displaced_activation_whose_chain_pi_holds_unnamed_is_not_restored",
    ) {
        return;
    }
    runtime().block_on(async {
        let fixture = claude_and_pi_fixture();
        let pi_auth = pi_holds_unnamed_claude_login(&fixture, "access-b", "refresh-b");
        let login = claude_login(CLAUDE_ACCOUNT);
        let id = activation_landed_then_target_emptied(&fixture, &login).await;

        let manager = restarted(&fixture).await;
        assert_eq!(
            fixture.pool.parked(Provider::Claude, &id).await.unwrap(),
            None,
            "pi's chain was copied back into the pool"
        );
        assert_eq!(
            std::fs::read_to_string(fixture.home.join(PI_AUTH)).unwrap(),
            pi_auth
        );
        manager.stop().await;
    });
}
