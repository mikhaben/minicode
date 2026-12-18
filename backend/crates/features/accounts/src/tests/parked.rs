use super::*;

#[test]
fn parked_files_without_records_get_them_back_once() {
    if !rooted("tests::parked::parked_files_without_records_get_them_back_once") {
        return;
    }
    runtime().block_on(async {
        use crate::records::{Credential, RecordKind, token_digest};
        use crate::store::SecretSlot;
        use std::collections::HashSet;

        let fixture = fixture();
        let pool = &fixture.pool;
        let active = fixture.native().join("auth.json");
        std::fs::write(
            &active,
            r#"{"tokens":{"access_token":"live","refresh_token":"live-r","account_id":"acct-live"}}"#,
        )
        .unwrap();
        let live = std::fs::read(&active).unwrap();
        let first = uuid::Uuid::new_v4().to_string();
        let second = uuid::Uuid::new_v4().to_string();
        let key = uuid::Uuid::new_v4().to_string();
        let shell_only = uuid::Uuid::new_v4().to_string();
        park_file(pool, Provider::Codex, &first, &codex_login("acct-1")).await;
        park_file(pool, Provider::Codex, &second, &codex_login("acct-2")).await;
        let go_key = Credential::Token {
            token: "go-key".to_owned(),
            identity: None,
            expires_at: None,
        };
        park_file(pool, Provider::Opencode, &key, &go_key).await;
        pool.store
            .write_secret(
                Provider::Codex,
                &shell_only,
                SecretSlot::Shell,
                &codex_login("acct-3"),
            )
            .await
            .unwrap();
        let expected: HashSet<(Provider, String)> = [
            (Provider::Codex, first.clone()),
            (Provider::Codex, second.clone()),
            (Provider::Opencode, key.clone()),
        ]
        .into();

        for _reset in 0..2 {
            let done = restore(pool).await;
            assert_eq!(done.refused, []);
            assert_eq!(
                done.restored.into_iter().collect::<HashSet<_>>(),
                expected
            );
            let codex = pool.records(Provider::Codex).await.unwrap();
            let mut found: Vec<(String, RecordKind, String)> = codex
                .iter()
                .map(|record| (record.id.clone(), record.kind, record.identity_key.clone()))
                .collect();
            found.sort_by(|a, b| a.0.cmp(&b.0));
            let mut want = vec![
                (
                    first.clone(),
                    RecordKind::Oauth,
                    codex_login("acct-1").identity_key().unwrap().unwrap(),
                ),
                (
                    second.clone(),
                    RecordKind::Oauth,
                    codex_login("acct-2").identity_key().unwrap().unwrap(),
                ),
            ];
            want.sort_by(|a, b| a.0.cmp(&b.0));
            assert_eq!(found, want);
            assert!(codex.iter().all(|record| record.parked_at.is_some()));
            let [go] = &pool.records(Provider::Opencode).await.unwrap()[..] else {
                panic!("one OpenCode key");
            };
            assert_eq!(
                (go.id.as_str(), go.kind, go.token_fingerprint.clone()),
                (key.as_str(), RecordKind::Key, Some(token_digest("go-key")))
            );
            for (provider, id) in &expected {
                assert!(pool.parked(*provider, id).await.unwrap().is_some());
            }

            assert_eq!(restore(pool).await, crate::restore::Restored::default());
            assert_eq!(pool.records(Provider::Codex).await.unwrap().len(), 2);
            fixture.sql("DELETE FROM account_records").await;
        }
        assert_eq!(std::fs::read(&active).unwrap(), live);
    });
}

#[test]
fn a_parked_file_an_unfinished_operation_names_is_left_to_it() {
    if !rooted("tests::parked::a_parked_file_an_unfinished_operation_names_is_left_to_it") {
        return;
    }
    runtime().block_on(async {
        use crate::journal::JournalEntry;
        use crate::restore::Refused;

        let fixture = fixture();
        let pool = &fixture.pool;
        let id = uuid::Uuid::new_v4().to_string();
        park_file(pool, Provider::Codex, &id, &codex_login("acct-1")).await;
        let op = pool
            .journal
            .begin(OperationKind::SignIn, Provider::Codex, &[])
            .await
            .unwrap();
        pool.journal
            .note(
                &op,
                JournalEntry::Parked {
                    account_id: id.clone(),
                },
            )
            .await
            .unwrap();

        let done = restore(pool).await;
        assert_eq!(done.restored, []);
        assert_eq!(
            done.refused,
            [(Provider::Codex, Some(id.clone()), Refused::PendingOperation)]
        );
        assert_eq!(pool.records(Provider::Codex).await.unwrap(), []);

        pool.journal.finish(&op).await.unwrap();
        assert_eq!(restore(pool).await.restored, [(Provider::Codex, id)]);
    });
}

#[test]
fn unsafe_malformed_and_duplicate_parked_files_are_refused() {
    if !rooted("tests::parked::unsafe_malformed_and_duplicate_parked_files_are_refused") {
        return;
    }
    runtime().block_on(async {
        use crate::records::Credential;
        use crate::restore::Refused;
        use std::collections::HashSet;

        let fixture = fixture();
        let pool = &fixture.pool;
        let codex = fixture.data.join("accounts").join("codex");
        let id = |n: u8| format!("00000000-0000-4000-8000-0000000000{n:02}");
        let mode = |path: PathBuf, mode: u32| {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        };
        park_file(pool, Provider::Codex, &id(1), &codex_login("acct-1")).await;
        park_file(pool, Provider::Codex, &id(2), &codex_login("acct-1")).await;
        park_file(pool, Provider::Codex, &id(3), &codex_login("acct-3")).await;
        mode(codex.join(id(3)), 0o755);
        park_file(pool, Provider::Codex, &id(4), &codex_login("acct-4")).await;
        mode(codex.join(id(4)).join("credential.json"), 0o644);
        park_file(pool, Provider::Codex, &id(5), &codex_login("acct-5")).await;
        let moved = fixture.data.join("moved");
        std::fs::rename(codex.join(id(5)), &moved).unwrap();
        std::os::unix::fs::symlink(&moved, codex.join(id(5))).unwrap();
        park_file(pool, Provider::Codex, &id(6), &codex_login("acct-6")).await;
        std::fs::write(codex.join(id(6)).join("credential.json"), "not json").unwrap();
        let claude_login = Credential::ClaudeOauth {
            blob: "{}".to_owned(),
            oauth_account: "null".to_owned(),
        };
        park_file(pool, Provider::Codex, &id(7), &claude_login).await;
        ensure_private_dir(&codex.join("notes")).unwrap();

        let done = restore(pool).await;
        assert_eq!(done.restored, [(Provider::Codex, id(1))]);
        let refused: HashSet<_> = done.refused.into_iter().collect();
        let want: HashSet<_> = [
            (2, Refused::Duplicate),
            (3, Refused::NotPrivate),
            (4, Refused::NotPrivate),
            (5, Refused::NotPrivate),
            (6, Refused::Malformed),
            (7, Refused::Malformed),
        ]
        .into_iter()
        .map(|(n, reason)| (Provider::Codex, Some(id(n)), reason))
        .collect();
        assert_eq!(refused, want);
        let [only] = &pool.records(Provider::Codex).await.unwrap()[..] else {
            panic!("one record");
        };
        assert_eq!(only.id, id(1));
        assert!(codex.join(id(6)).join("credential.json").exists());
    });
}
