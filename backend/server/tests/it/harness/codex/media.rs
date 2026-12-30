use super::*;

#[tokio::test]
async fn attachments_become_input_items() {
    let lab = Lab::new();
    let image = lab.path("shot.png");
    let bytes = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n', 1, 2, 3];
    std::fs::write(&image, bytes).expect("write png");
    let report = lab.path("report.pdf");
    std::fs::write(&report, "%PDF").expect("write pdf");
    let folder = lab.path("src");
    std::fs::create_dir(&folder).expect("folder");
    let fixture = lab.fixture("turn", &scenario_path("21-attachments"), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    let attach = |name: &str, mime: &str, kind, path: &Path| TurnAttachment {
        name: name.into(),
        mime_type: mime.into(),
        kind,
        path: path.to_owned(),
    };
    let unreadable = TurnInput {
        attachments: vec![attach(
            "gone.png",
            "image/png",
            AttachmentKind::Image,
            &lab.path("gone.png"),
        )],
        ..prompt("Review both")
    };
    let refused = direct.session.submit(unreadable).await;
    assert!(
        matches!(&refused, Admission::Rejected { reason, .. } if reason.starts_with("attachment gone.png is unreadable: ")),
        "{refused:?}"
    );
    let input = TurnInput {
        attachments: vec![
            attach("shot.png", "image/png", AttachmentKind::Image, &image),
            attach(
                "report.pdf",
                "application/pdf",
                AttachmentKind::File,
                &report,
            ),
            attach("src", "inode/directory", AttachmentKind::Folder, &folder),
        ],
        ..prompt("  Review both  ")
    };
    direct.turn(input).await;
    direct.close().await;
    let log = scenario::read_log(&lab.path("turn.log")).expect("log");
    use base64::Engine;
    let quoted = |path: &Path| Value::String(path.display().to_string()).to_string();
    let [start] = &sent(&log, "turn/start")[..] else {
        panic!("{log:?}");
    };
    assert_eq!(
        start["input"],
        json!([
            {"type": "text", "text": "Review both"},
            {"type": "image", "url": format!("data:image/png;base64,{}",
                base64::engine::general_purpose::STANDARD.encode(bytes))},
            {"type": "text", "text": format!("Attached file (read from disk): {}", quoted(&report))},
            {"type": "text", "text": format!("Attached folder (list or read the files inside from this path): {}", quoted(&folder))},
        ])
    );
}

#[tokio::test]
async fn a_generated_image_is_saved_and_reported_once() {
    let run = run_turn("25-image-generation", Action::Watch).await;
    let signals = &run.recorded.signals;
    let images: Vec<&HarnessSignal> = signals
        .iter()
        .filter(|s| matches!(s, HarnessSignal::Event(HarnessEvent::ImageGenerated { .. })))
        .collect();
    let data = "iVBORw0KGgppbWFnZS1ieXRlcw==";
    let [
        HarnessSignal::Event(HarnessEvent::ImageGenerated {
            item_id,
            name,
            alt,
            image:
                GeneratedImage::Saved {
                    blob_id,
                    mime_type,
                    size,
                },
        }),
    ] = &images[..]
    else {
        panic!("one saved image in {signals:#?}");
    };
    assert_eq!(
        (item_id.as_str(), name.as_str(), alt.as_deref()),
        ("img_1", "generated-image", Some("A clean product photo"))
    );
    assert_eq!(mime_type, "image/png");
    assert_eq!(*size, data.len() as u64);
    let saved: Vec<&(String, String, String)> = run
        .saved
        .iter()
        .filter(|(_, saved_data, _)| saved_data == data)
        .collect();
    assert_eq!(
        saved,
        [&(
            "session-turn".to_owned(),
            data.to_owned(),
            "generated-image".to_owned()
        )]
    );
    assert!(blob_id.starts_with("blob-"), "{blob_id}");
    let image = position_of(signals, |s| {
        matches!(s, HarnessSignal::Event(HarnessEvent::ImageGenerated { .. }))
    });
    assert!(image < position(signals, &completed_turn()));
}

async fn logged(log: &Path, method: &str) {
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while sent(&scenario::read_log(log).unwrap_or_default(), method).is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the fake never read {method}"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[derive(Debug)]
struct HeldMedia {
    media: Media,
    started: tokio::sync::watch::Sender<usize>,
    release: tokio::sync::watch::Sender<bool>,
    fail: Option<String>,
}

impl HeldMedia {
    fn new(held: bool, fail: Option<&str>) -> Arc<HeldMedia> {
        Arc::new(HeldMedia {
            media: Media::default(),
            started: tokio::sync::watch::channel(0).0,
            release: tokio::sync::watch::channel(!held).0,
            fail: fail.map(str::to_owned),
        })
    }

    async fn started(&self) {
        let mut started = self.started.subscribe();
        tokio::time::timeout(TIMEOUT, started.wait_for(|count| *count > 0))
            .await
            .expect("a save in time")
            .expect("the sink");
    }

    fn release(&self) {
        self.release.send_replace(true);
    }
}

#[async_trait]
impl GeneratedMediaSink for HeldMedia {
    async fn save_image(
        &self,
        session_id: &SessionId,
        data: &str,
        name: &str,
    ) -> Result<SavedImage, String> {
        self.started.send_modify(|count| *count += 1);
        let mut release = self.release.subscribe();
        let _ = release.wait_for(|go| *go).await;
        if let Some(reason) = &self.fail {
            return Err(reason.clone());
        }
        self.media.save_image(session_id, data, name).await
    }

    async fn discard(&self, session_id: &SessionId, blob_ids: &[String]) {
        self.media.discard(session_id, blob_ids).await;
    }
}

fn is_image(signal: &HarnessSignal) -> bool {
    matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ImageGenerated { .. })
    )
}

#[tokio::test]
async fn what_follows_an_image_waits_for_its_save() {
    let lab = Lab::new();
    let point = "codex.image_held";
    let media = HeldMedia::new(true, None);
    let mut fixture = lab.fixture("turn", &scenario_path("38-image-then-text"), Start::Fresh);
    fixture.request.env.0.insert(PAUSE_ENV.into(), point.into());
    fixture.request.media = Some(media.clone());
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("draw")).await,
        Admission::Accepted
    );
    media.started().await;
    appears(&lab.pause_file(point, "reached")).await;
    media.release();
    std::fs::write(lab.pause_file(point, "release"), b"").expect("release the fake");
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert!(
        position_of(&signals, is_image) < position(&signals, &delta("after image")),
        "{signals:#?}"
    );
    direct.close().await;
}

#[tokio::test]
async fn an_image_saved_after_stop_is_discarded() {
    let lab = Lab::new();
    let media = HeldMedia::new(true, None);
    let mut fixture = lab.fixture("turn", &scenario_path("39-image-then-stop"), Start::Fresh);
    fixture.request.media = Some(media.clone());
    let mut direct = Direct::open(fixture.request).await;
    assert_eq!(
        direct.session.submit(prompt("draw")).await,
        Admission::Accepted
    );
    media.started().await;
    let session = direct.session.clone();
    let stopping = tokio::spawn(async move { session.interrupt().await });
    logged(&lab.path("turn.log"), "turn/interrupt").await;
    media.release();
    assert_eq!(stopping.await.expect("the stop"), Ok(()));
    let signals = direct.until(|signals| !settled(signals).is_empty()).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    assert!(!signals.iter().any(is_image), "{signals:#?}");
    assert!(!signals.contains(&delta("after image")), "{signals:#?}");
    assert_eq!(
        *media.media.discarded.lock().expect("discarded"),
        ["blob-1"]
    );
    direct.close().await;
}

#[tokio::test]
async fn a_subagents_image_is_saved_as_the_turns() {
    let lab = Lab::new();
    let fixture = lab.fixture("turn", &scenario_path("40-child-image"), Start::Fresh);
    let mut direct = Direct::open(fixture.request).await;
    let signals = direct.turn(prompt("draw the logo")).await;
    let images: Vec<&HarnessSignal> = signals.iter().filter(|s| is_image(s)).collect();
    assert!(
        matches!(images[..], [HarnessSignal::Event(HarnessEvent::ImageGenerated {
            item_id,
            image: GeneratedImage::Saved { blob_id, .. },
            ..
        })] if item_id == "child_image" && blob_id == "blob-1"),
        "{signals:#?}"
    );
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    direct.close().await;
    assert_eq!(lab.media.saved.lock().expect("saved").len(), 1);
}

#[tokio::test]
async fn an_image_that_cannot_be_saved_says_so_and_the_turn_goes_on() {
    let lab = Lab::new();
    let media = HeldMedia::new(false, Some("the disk is full"));
    let mut fixture = lab.fixture("turn", &scenario_path("25-image-generation"), Start::Fresh);
    fixture.request.media = Some(media);
    let mut direct = Direct::open(fixture.request).await;
    let signals = direct.turn(prompt("draw")).await;
    let failed = event(HarnessEvent::Error {
        message: "Could not save generated image: the disk is full".into(),
        continues: true,
        auth_required: false,
        unavailable: None,
    });
    assert_eq!(count(&signals, |s| *s == failed), 1, "{signals:#?}");
    assert!(!signals.iter().any(is_image), "{signals:#?}");
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    direct.close().await;
}

fn image_of(value: &HostSession) -> Option<&ImageRef> {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::Image(image) => Some(&image.image),
            _ => None,
        })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_image_is_a_blob_of_its_session_until_the_session_goes() {
    let flow = Flow::with_fake(
        Fake::new("codex", &["codex/25-image-generation.jsonl"]),
        &[],
    );
    let client = flow.daemon.connect().await;
    let project = flow.open_project(&client).await;
    let params = json!({ "projectId": project.id, "harness": "codex",
        "model": "codex:gpt-5.6", "runtimeMode": "supervised" });
    let session = command::<SessionsCreate>(&client, "create", params)
        .await
        .unwrap()
        .session_id;
    let mut follower = Follower::new(&client, &session).await;
    let send = json!({ "sessionId": session, "text": "Draw" });
    command::<SessionsSend>(&client, "send", send)
        .await
        .unwrap();
    let value = follower
        .until("the turn to settle with its image", |value| {
            idle(value) && image_of(value).is_some()
        })
        .await;
    let image = image_of(value).expect("an image").clone();
    let read = |id: String| BlobReadParams {
        app: None,
        id,
        offset: 0,
        length: None,
    };
    let blob = client
        .call::<BlobsRead>(read(image.blob_id.clone()))
        .await
        .unwrap();
    assert_eq!(blob.data, "iVBORw0KGgppbWFnZS1ieXRlcw==");
    assert_eq!(
        (blob.mime_type.as_str(), image.alt.as_deref()),
        ("image/png", Some("A clean product photo"))
    );
    let delete = json!({ "projectId": project.id, "sessionId": session });
    command::<SessionsDelete>(&client, "delete", delete)
        .await
        .unwrap();
    match client.call::<BlobsRead>(read(image.blob_id)).await {
        Err(CallError::Server(error)) => assert_eq!(error.code, ErrorCode::NotFound),
        other => panic!("the deleted session's image is still readable: {other:?}"),
    }
}
