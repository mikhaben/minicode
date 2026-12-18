use super::*;

#[gpui::test]
fn every_user_url_gets_metadata_once_including_repeated_and_later_line_links(
    cx: &mut TestAppContext,
) {
    cx.update(|_| {});
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([{"role":"user","id":"u1","text":
        "See https://x.com/first, https://x.com/second\nhttps://docs.anthropic.com/start https://x.com/first"}])));
    assert_eq!(
        transcript.unloaded_links(),
        [
            "https://x.com/first",
            "https://x.com/second",
            "https://docs.anthropic.com/start"
        ]
    );
    assert!(transcript.unloaded_links().is_empty());
}

#[gpui::test]
fn streaming_prepares_only_changed_documents_and_keeps_history_and_requests(
    cx: &mut TestAppContext,
) {
    cx.update(|_| {});
    let blocks: Vec<_> = (0..40)
        .flat_map(|i| {
            [
                json!({"role":"user","id":format!("u{i}"),"text":"Ask",
                "turn":{"runId":format!("r{i}"),"state":"settled"}}),
                json!({"role":"assistant","id":format!("a{i}"),"text":"Before"}),
            ]
        })
        .collect();
    let mut host = session(json!(blocks));
    let mut transcript = Transcript::default();
    transcript.sync(&host);
    let before = transcript.feed.rows().to_vec();
    let settled = transcript.documents["a0"].blocks()[0].clone();
    host.session.blocks[79] = Arc::new(serde_json::from_value(json!({
        "role":"assistant","id":"a39","text":"Before café 🦀 [late][ref].\n\n[ref]: https://example.invalid/"
    })).expect("synthetic appended reply"));
    host.session.blocks.push(Arc::new(
        serde_json::from_value(json!({
            "role":"approval","id":"approval","requestId":"approve","text":"Allow?"
        }))
        .expect("synthetic pending approval"),
    ));
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    transcript.sync(&host);
    let measured = gpui::frame_stats::take();
    assert_eq!(&transcript.feed.rows()[..118], &before[..118]);
    assert!(Arc::ptr_eq(
        &settled,
        &transcript.documents["a0"].blocks()[0]
    ));
    assert_eq!(
        transcript.prepared_text("a39"),
        Some("Before café 🦀 [late][ref].\n\n[ref]: https://example.invalid/")
    );
    assert_eq!(transcript.row_of_block("approval"), Some(119));
    assert!(
        matches!(transcript.turns().last(), Some(Turn::Agent(agent)) if matches!(&agent.request, Some(TurnRequest::Approval(request)) if request.request_id.0 == "approve"))
    );
    let visited = measured
        .counters
        .iter()
        .find(|(name, _)| *name == "document turns visited")
        .map_or(0, |(_, count)| *count);
    assert_eq!(
        visited, 1,
        "streaming must not rediscover settled documents"
    );
    gpui::frame_stats::take();
    assert!(transcript.unloaded_images().is_empty());
    assert!(transcript.unloaded_note_images().is_empty());
    assert!(transcript.unloaded_links().is_empty());
    let discovery = gpui::frame_stats::take();
    assert_eq!(
        discovery
            .counters
            .iter()
            .find(|(name, _)| *name == "image turns visited")
            .map_or(0, |(_, count)| *count),
        0,
        "resource discovery must not walk resource-free history"
    );
}

#[gpui::test]
fn media_sources_follow_source_edits_and_removal_without_duplicate_loads(cx: &mut TestAppContext) {
    cx.update(|_| {});
    let blob = "8d4c2bc9-2d79-40d8-87f8-9e5e9319cdea";
    let second = "d6eca909-2eb0-46fc-9415-8c156aa48fa0";
    let mut host = session(json!([
        {"role":"user","id":"u1","text":"See https://example.com/one",
            "attachments":[{"blobId":"sent","name":"shot.png","mimeType":"image/png","kind":"image","size":10}],
            "turn":{"runId":"r1","state":"settled"}},
        {"role":"assistant","id":"a1","text":format!("![one](blob:{blob})\n\n> ![again](blob:{blob})")},
        {"role":"image","id":"image","image":{"blobId":"generated","name":"chart.png","mimeType":"image/png","size":20}}
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&host);
    let photos: HashSet<_> = transcript.unloaded_images().into_iter().collect();
    assert_eq!(
        photos,
        HashSet::from([("sent".to_owned(), 10), ("generated".to_owned(), 20)])
    );
    assert_eq!(transcript.unloaded_note_images(), [blob]);
    assert_eq!(transcript.unloaded_links(), ["https://example.com/one"]);
    assert!(transcript.unloaded_links().is_empty());
    transcript.set_image("sent".into(), ImageLoad::Loading);
    transcript.set_image("generated".into(), ImageLoad::Loading);
    transcript.set_image(blob.into(), ImageLoad::Loading);
    assert!(transcript.unloaded_images().is_empty());
    assert!(transcript.unloaded_note_images().is_empty());
    host.session.blocks[1] = Arc::new(
        serde_json::from_value(
            json!({"role":"assistant","id":"a1","text":format!("- ![new](blob:{second})")}),
        )
        .expect("synthetic image source edit"),
    );
    transcript.sync(&host);
    assert_eq!(transcript.unloaded_note_images(), [second]);
    host.session.blocks.clear();
    transcript.sync(&host);
    assert!(transcript.unloaded_images().is_empty());
    assert!(transcript.unloaded_note_images().is_empty());
    assert!(transcript.unloaded_links().is_empty());
}

#[gpui::test]
fn incremental_resources_match_fresh_resources_after_edits_reorders_removal_and_folds(
    cx: &mut TestAppContext,
) {
    cx.update(|_| {});
    let mut host = session(json!([
        {"role":"user","id":"u1","text":"https://example.com/first",
            "attachments":[{"blobId":"sent-first","name":"first.png","mimeType":"image/png","kind":"image","size":10}],
            "turn":{"runId":"r1","state":"settled"}},
        {"role":"reasoning","id":"thinking","text":"![thought](blob:8d4c2bc9-2d79-40d8-87f8-9e5e9319cdea)"},
        {"role":"assistant","id":"a1","text":"First **answer**"},
        {"role":"user","id":"u2","text":"Second","turn":{"runId":"r2","state":"settled"}},
        {"role":"assistant","id":"a2","text":"Second answer"},
        {"role":"user","id":"u3","text":"Third","turn":{"runId":"r3","state":"running"}},
        {"role":"assistant","id":"a3","text":"![third](blob:d6eca909-2eb0-46fc-9415-8c156aa48fa0)"}
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&host);
    transcript.toggle_row("thinking", true);
    for step in 0..6 {
        match step {
            0 => host.session.blocks[4] = Arc::new(serde_json::from_value(json!({"role":"assistant","id":"a2","text":"Edited [late][x]\n\n[x]: https://example.invalid/"})).expect("synthetic reply edit")),
            1 => host.session.blocks.rotate_left(3),
            2 => { host.session.blocks.drain(2..4); },
            3 => host.session.blocks.push(Arc::new(serde_json::from_value(json!({"role":"assistant","id":"new","text":"New answer"})).expect("synthetic inserted reply"))),
            4 => host.session.blocks.clear(),
            _ => host = asked_and_answered("Final answer"),
        }
        transcript.sync(&host);
        let mut fresh = Transcript::default();
        fresh.sync(&host);
        fresh.toggle_row("thinking", true);
        assert_eq!(transcript.turns(), fresh.turns(), "step {step}");
        assert_eq!(transcript.block_rows, fresh.block_rows, "step {step}");
        assert_eq!(transcript.running_turns, fresh.running_turns, "step {step}");
        let texts = |transcript: &Transcript| {
            transcript
                .documents
                .iter()
                .map(|(id, doc)| (id.clone(), doc.text().to_owned()))
                .collect::<HashMap<_, _>>()
        };
        assert_eq!(texts(&transcript), texts(&fresh), "step {step}");
        let keys = |transcript: &Transcript| {
            transcript
                .feed
                .rows()
                .iter()
                .map(|row| row.key.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(keys(&transcript), keys(&fresh), "step {step}");
        assert_eq!(transcript.drawn.len(), fresh.drawn.len(), "step {step}");
        fresh.images = transcript.images.clone();
        fresh.links = transcript.links.clone();
        assert_eq!(
            transcript.unloaded_images(),
            fresh.unloaded_images(),
            "step {step}"
        );
        let notes = |transcript: &Transcript| {
            transcript
                .unloaded_note_images()
                .into_iter()
                .collect::<HashSet<_>>()
        };
        assert_eq!(notes(&transcript), notes(&fresh), "step {step}");
        assert_eq!(
            transcript.unloaded_links(),
            fresh.unloaded_links(),
            "step {step}"
        );
    }
}

#[gpui::test]
fn large_restored_session_parses_tail_synchronously_and_defers_older_history_to_background(
    cx: &mut TestAppContext,
) {
    cx.update(|_| {});
    let blob = "8d4c2bc9-2d79-40d8-87f8-9e5e9319cdea";
    let total = preparation::EAGER_TAIL_DOCUMENTS + 72;
    let blocks: Vec<_> = (0..total)
        .flat_map(|i| {
            let reply = if i == 1 {
                format!("Older turn with ![note](blob:{blob})")
            } else {
                format!("Reply {i} with **markdown** and `code`")
            };
            [
                json!({"role":"user","id":format!("u{i}"),"text":"Ask",
                    "turn":{"runId":format!("r{i}"),"state":"settled"}}),
                json!({"role":"assistant","id":format!("a{i}"),"text":reply}),
            ]
        })
        .collect();
    let mut host = session(json!(blocks));
    let mut transcript = Transcript::default();
    gpui::frame_stats::enable();
    gpui::frame_stats::take();
    transcript.sync(&host);
    let measured = gpui::frame_stats::take();
    let parsed = measured
        .counters
        .iter()
        .find(|(name, _)| *name == "documents parsed")
        .map_or(0, |(_, count)| *count);
    assert_eq!(parsed as usize, preparation::EAGER_TAIL_DOCUMENTS);
    assert_eq!(transcript.pending_document_count(), 72);
    let tail_id = format!("a{}", total - 1);
    assert!(transcript.documents.contains_key(&tail_id));
    assert!(!transcript.documents.contains_key("a0"));
    assert_eq!(
        transcript.prepared_text("a1"),
        Some(format!("Older turn with ![note](blob:{blob})").as_str())
    );
    let stale_batch = transcript.next_pending_document_batch();
    let stale_prepared = preparation::prepare_document_batch(stale_batch);
    host.session.blocks[1] = Arc::new(
        serde_json::from_value(json!({"role":"assistant","id":"a0","text":"Edited older reply"}))
            .expect("edited older reply"),
    );
    transcript.sync(&host);
    let discovered = transcript.install_prepared_documents(stale_prepared);
    assert!(
        discovered,
        "historical inline image discovered from background batch"
    );
    assert_eq!(transcript.unloaded_note_images(), [blob]);
    assert_eq!(transcript.pending_document_count(), 0);
    assert_eq!(transcript.documents.len(), total);
    assert_eq!(transcript.documents["a0"].text(), "Edited older reply");
}
