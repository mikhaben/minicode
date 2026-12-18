use super::*;

async fn append_subscription(host: &Host, features: &[&str], cursor: Option<&str>) -> Raw {
    let socket = tokio::net::UnixStream::connect(&host.socket).await.unwrap();
    let mut raw = Raw::over(Box::new(socket)).await;
    let minicode_protocol::ClientFrame::Hello(mut hello) = hello("append") else {
        unreachable!()
    };
    hello.features = features
        .iter()
        .map(|feature| (*feature).to_owned())
        .collect();
    raw.send(&minicode_protocol::ClientFrame::Hello(hello))
        .await;
    assert!(matches!(
        raw.frame().await,
        minicode_protocol::ServerFrame::Welcome(_)
    ));
    raw.send(&sub(1, "session", json!({"sessionId": "s1"}), cursor))
        .await;
    raw
}

#[tokio::test]
async fn append_delta_for_growing_text() {
    let host = Host::start().await;
    let mut value = host
        .fixture
        .session("s1", vec![streaming("a", &"x".repeat(1024))]);
    host.publish(&value, None, fields()).await;
    let mut raw = append_subscription(&host, &["session-append-v1"], None).await;
    let (first, first_cursor) = append_item(&mut raw).await;
    assert_eq!(
        first["value"]["session"]["blocks"][0]["text"]
            .as_str()
            .unwrap()
            .len(),
        1024
    );
    let mut appended = 0;
    for length in (2..=40).map(|n| n * 1024) {
        let later = next(&value, |value| {
            value.session.blocks = vec![Arc::new(streaming("a", &"x".repeat(length)))]
        });
        host.publish(&later, Some(&value), changed(&["a"])).await;
        let (delta, _) = append_item(&mut raw).await;
        assert_eq!(delta["blocks"], json!([]));
        assert_eq!(
            delta["appends"],
            json!([{"blockId":"a", "from":length - 1024, "append":"x".repeat(1024)}])
        );
        appended += delta["appends"][0]["append"].as_str().unwrap().len();
        value = later;
    }
    assert_eq!(1024 + appended, 40 * 1024);
    drop(raw);
    let mut resumed = append_subscription(&host, &["session-append-v1"], Some(&first_cursor)).await;
    let (delta, _) = append_item(&mut resumed).await;
    assert_eq!(
        delta["blocks"][0]["text"].as_str().unwrap().len(),
        40 * 1024
    );
    assert!(delta.get("appends").is_none());
}

#[tokio::test]
async fn append_from_counts_utf16_units() {
    let host = Host::start().await;
    let reasoning = |text: &str| {
        Block::Reasoning(minicode_protocol::sessions::ReasoningBlock {
            id: "r".to_owned(),
            text: text.to_owned(),
            streaming: true,
        })
    };
    let first = host
        .fixture
        .session("s1", vec![streaming("a", "é🙂"), reasoning("🙂é")]);
    host.publish(&first, None, fields()).await;
    let mut raw = append_subscription(&host, &["session-append-v1"], None).await;
    append_item(&mut raw).await;
    let later = next(&first, |value| {
        value.session.blocks = vec![
            Arc::new(streaming("a", "é🙂!")),
            Arc::new(reasoning("🙂é?")),
        ]
    });
    host.publish(&later, Some(&first), changed(&["a", "r"]))
        .await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(delta["blocks"], json!([]));
    assert_eq!(
        delta["appends"],
        json!([
            {"blockId":"a", "from":3, "append":"!"},
            {"blockId":"r", "from":3, "append":"?"}
        ])
    );
}

#[tokio::test]
async fn repeated_non_bmp_appends_keep_utf16_offsets_after_a_replacement() {
    let host = Host::start().await;
    let reasoning = |text: &str| {
        Block::Reasoning(minicode_protocol::sessions::ReasoningBlock {
            id: "r".to_owned(),
            text: text.to_owned(),
            streaming: true,
        })
    };
    let mut value = host
        .fixture
        .session("s1", vec![streaming("a", "é🙂"), reasoning("é🙂")]);
    host.publish(&value, None, fields()).await;
    let mut raw = append_subscription(&host, &["session-append-v1"], None).await;
    append_item(&mut raw).await;
    for (text, from, suffix) in [("é🙂🚀", 3, "🚀"), ("é🙂🚀!", 5, "!"), ("é🙂🚀!𝄞", 6, "𝄞")]
    {
        let later = next(&value, |value| {
            value.session.blocks = vec![Arc::new(streaming("a", text)), Arc::new(reasoning(text))];
        });
        host.publish(&later, Some(&value), changed(&["a", "r"]))
            .await;
        let (delta, _) = append_item(&mut raw).await;
        assert_eq!(delta["blocks"], json!([]));
        assert_eq!(
            delta["appends"],
            json!([
                {"blockId":"a", "from":from, "append":suffix},
                {"blockId":"r", "from":from, "append":suffix}
            ])
        );
        value = later;
    }
    let replaced = next(&value, |value| {
        value.session.blocks = vec![Arc::new(streaming("a", "😎")), Arc::new(reasoning("😎"))];
    });
    host.publish(&replaced, Some(&value), changed(&["a", "r"]))
        .await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(delta["blocks"].as_array().unwrap().len(), 2);
    assert!(delta.get("appends").is_none());
    let later = next(&replaced, |value| {
        value.session.blocks = vec![
            Arc::new(streaming("a", "😎🙂")),
            Arc::new(reasoning("😎🙂")),
        ];
    });
    host.publish(&later, Some(&replaced), changed(&["a", "r"]))
        .await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(delta["blocks"], json!([]));
    assert_eq!(
        delta["appends"],
        json!([
            {"blockId":"a", "from":2, "append":"🙂"},
            {"blockId":"r", "from":2, "append":"🙂"}
        ])
    );
}

#[tokio::test]
async fn metadata_change_sends_whole_block() {
    let host = Host::start().await;
    let first = host.fixture.session("s1", vec![streaming("a", "hello")]);
    host.publish(&first, None, fields()).await;
    let mut raw = append_subscription(&host, &["session-append-v1"], None).await;
    append_item(&mut raw).await;
    let later = next(&first, |value| {
        value.session.blocks = vec![Arc::new(assistant("a", "hello world"))]
    });
    host.publish(&later, Some(&first), changed(&["a"])).await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(
        delta["blocks"],
        json!([{"role":"assistant", "id":"a", "text":"hello world"}])
    );
    assert!(delta.get("appends").is_none());
}

#[tokio::test]
async fn rewritten_block_sent_whole() {
    let host = Host::start().await;
    let mut value = host.fixture.session("s1", vec![streaming("a", "abc")]);
    host.publish(&value, None, fields()).await;
    let mut raw = append_subscription(&host, &["session-append-v1"], None).await;
    append_item(&mut raw).await;
    for text in ["abé!", "a", "b"] {
        let later = next(&value, |value| {
            value.session.blocks = vec![Arc::new(streaming("a", text))]
        });
        host.publish(&later, Some(&value), changed(&["a"])).await;
        let (delta, _) = append_item(&mut raw).await;
        assert_eq!(delta["blocks"][0]["text"], text);
        assert!(delta.get("appends").is_none());
        value = later;
    }
    let reasoning = next(&value, |value| {
        value.session.blocks = vec![Arc::new(Block::Reasoning(
            minicode_protocol::sessions::ReasoningBlock {
                id: "a".to_owned(),
                text: "bb".to_owned(),
                streaming: true,
            },
        ))]
    });
    host.publish(&reasoning, Some(&value), changed(&["a"]))
        .await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(delta["blocks"][0]["role"], "reasoning");
    assert!(delta.get("appends").is_none());
}

#[tokio::test]
async fn removed_block_loses_its_append_base() {
    let host = Host::start().await;
    let first = host.fixture.session("s1", vec![streaming("a", "hello")]);
    host.publish(&first, None, fields()).await;
    let mut raw = append_subscription(&host, &["session-append-v1"], None).await;
    append_item(&mut raw).await;
    let removed = next(&first, |value| value.session.blocks.clear());
    host.publish(&removed, Some(&first), fields()).await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(delta["blockIds"], json!([]));
    let reused = next(&removed, |value| {
        value.session.blocks = vec![Arc::new(streaming("a", "hello world"))]
    });
    host.publish(&reused, Some(&removed), changed(&["a"])).await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(delta["blocks"][0]["text"], "hello world");
    assert!(delta.get("appends").is_none());
}

#[tokio::test]
async fn append_requires_opt_in() {
    let host = Host::start().await;
    let first = host.fixture.session("s1", vec![streaming("a", "hello")]);
    host.publish(&first, None, fields()).await;
    let mut raw = append_subscription(&host, &[], None).await;
    append_item(&mut raw).await;
    let later = next(&first, |value| {
        value.session.blocks = vec![Arc::new(streaming("a", "hello world"))]
    });
    host.publish(&later, Some(&first), changed(&["a"])).await;
    let (delta, _) = append_item(&mut raw).await;
    assert_eq!(delta["blocks"][0]["text"], "hello world");
    assert!(delta.get("appends").is_none());
}
