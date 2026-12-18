use super::*;

async fn browse(client: &Client, path: &str) -> Result<HostDirectory, CallError> {
    client
        .call::<ProjectsBrowse>(ProjectsBrowseParams {
            path: Some(path.to_owned()),
        })
        .await
}

fn names(directory: &HostDirectory) -> Vec<&str> {
    directory
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect()
}

#[tokio::test]
async fn browse_lists_child_folders_only() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let root = host.fixture.sandbox.root().join("browse");
    for name in ["repo", "beta", "Alpha", "Zulu", "_x", "1"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    std::fs::write(root.join("secret.txt"), "private data").unwrap();
    std::os::unix::fs::symlink(root.join("repo"), root.join("link")).unwrap();
    let shown = root.to_str().unwrap();

    let listed = browse(&client, shown).await.unwrap();
    assert_eq!(listed.path, shown);
    assert_eq!(names(&listed), ["1", "_x", "Alpha", "beta", "repo", "Zulu"]);
    assert_eq!(listed.entries[4].path, root.join("repo").to_str().unwrap());
    assert_eq!(listed.parent.as_deref(), root.parent().unwrap().to_str());
    assert!(!listed.truncated);
    let dotted = browse(&client, &format!("{shown}/repo/../")).await.unwrap();
    assert_eq!(dotted.path, shown);
    assert_eq!(browse(&client, "/").await.unwrap().parent, None);

    let file = root.join("secret.txt");
    for (path, refused) in [
        (
            "relative/path".to_owned(),
            (ErrorCode::BadRequest, Some("path_not_absolute")),
        ),
        (
            "/bad\u{0}path".to_owned(),
            (ErrorCode::BadRequest, Some("path_invalid")),
        ),
        (
            format!("{shown}/missing"),
            (ErrorCode::NotFound, Some("path_not_found")),
        ),
        (
            file.display().to_string(),
            (ErrorCode::BadRequest, Some("not_a_directory")),
        ),
    ] {
        let error = server_error(browse(&client, &path).await);
        assert_eq!(
            (error.code, error.reason.as_deref()),
            refused,
            "{path:?}: {}",
            error.message
        );
    }
    let long = format!("/{}", "a".repeat(4096));
    let error = server_error(browse(&client, &long).await);
    let limit = error.limit.unwrap();
    assert_eq!(
        (error.code, limit.name.as_str(), limit.max, limit.actual),
        (ErrorCode::LimitExceeded, "browse_path_chars", 4096, 4097)
    );
    check.assert_clean();
}

#[tokio::test]
async fn browse_lists_the_first_500_folders() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let root = host.fixture.sandbox.root().join("many");
    for n in (0..501).rev() {
        std::fs::create_dir_all(root.join(format!("d{n:03}"))).unwrap();
    }
    let listed = browse(&client, root.to_str().unwrap()).await.unwrap();
    assert_eq!(listed.entries.len(), 500);
    assert_eq!((names(&listed)[0], names(&listed)[499]), ("d000", "d499"));
    assert!(listed.truncated);
    std::fs::remove_dir(root.join("d500")).unwrap();
    let all = browse(&client, root.to_str().unwrap()).await.unwrap();
    assert_eq!((all.entries.len(), all.truncated), (500, false));
    check.assert_clean();
}

#[tokio::test]
async fn a_changed_block_is_searched_as_it_now_reads() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("a", &check).await;
    let fixture = &host.fixture;
    let first = fixture.session("s", vec![user("u", "hay"), assistant("a", "needle")]);
    save(fixture, &first).await;
    assert_eq!(
        hits(&search(&client, query("needle")).await),
        [message("s", "a", "assistant")]
    );
    let next = super::super::next(&first, |value| {
        value.session.blocks[1] = Arc::new(assistant("a", "straw"));
    });
    fixture
        .save(
            &next,
            Some(&first),
            super::super::changed(&["a"]),
            SaveEvent::Changed,
        )
        .await;
    assert!(search(&client, query("needle")).await.hits.is_empty());
    let text = fixture
        .rows("SELECT search_text FROM session_blocks WHERE block_id = 'a'")
        .await;
    assert_eq!(text, [[Some("straw".to_owned())]]);
    check.assert_clean();
}
