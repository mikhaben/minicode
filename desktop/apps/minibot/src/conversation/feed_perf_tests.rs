use super::*;

#[path = "../../../../crates/ui/tests/support/feed_perf.rs"]
pub(super) mod stress;
use super::scroll_perf_tests::bench;
use stress::{Case, Facts, Mutation};

#[test]
#[ignore = "optimized off-screen streaming and giant-row measurements"]
fn stress_conversation_feed() {
    for case in Case::selected() {
        for count in bench::counts() {
            let mut capture = minicode_launch::headless::Capture::new(crate::mascot::MiniAssets);
            capture.app().update(|cx| {
                crate::app::register_fonts(cx).expect("bundled fonts");
                crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
            });
            let fixture = stress::fixture(count, "minibot", case);
            let live = capture.app().new(|cx| {
                let mut live = Live::with_sink(
                    Status::Open {
                        generation: 1,
                        environment: "synthetic".into(),
                    },
                    None,
                    cx,
                );
                live.seen_at = Some(i64::MAX);
                live.home = Some(fixture.host.clone());
                for id in &fixture.image_ids {
                    live.images.insert(id.clone(), ImageLoad::Loading);
                }
                live
            });
            gpui::frame_stats::enable();
            gpui::frame_stats::take();
            let shown = live.clone();
            let seed_started = std::time::Instant::now();
            let window = capture
                .app()
                .open_window(bench::VIEWPORT, |_, cx| {
                    cx.new(|cx| Conversation::new(shown, None, cx))
                })
                .expect("off-screen stress Conversation");
            let (list, row, image_rows) = window
                .update(capture.app(), |conversation, _, _| {
                    let row = conversation
                        .items
                        .iter()
                        .position(|item| matches!(item,Item::Reply {id,..} if id==&fixture.focus))
                        .expect("stress source row");
                    let image_rows = conversation
                        .items
                        .iter()
                        .enumerate()
                        .filter_map(|(row, item)| match item {
                            Item::Image { file, .. } => {
                                file.file.blob_id.clone().map(|id| (id, row))
                            }
                            _ => None,
                        })
                        .collect::<std::collections::BTreeMap<_, _>>();
                    assert_eq!(
                        image_rows.len(),
                        fixture.image_ids.len(),
                        "each synthetic image has one row owner"
                    );
                    (conversation.feed.state().clone(), row, image_rows)
                })
                .expect("stress feed state");
            let changed = live.clone();
            let seed_and_draw_ms = seed_started.elapsed().as_secs_f64() * 1000.;
            stress::measure(
                &mut capture,
                window.into(),
                &list,
                stress::Run {
                    surface: "minibot-feed",
                    case,
                    fixture,
                    focus_row: row,
                    image_rows,
                    seed_and_draw_ms,
                },
                |updates, capture| {
                    window
                        .update(capture.app(), |_, window, cx| {
                            changed.update(cx, |live, cx| {
                                for update in updates {
                                    match update {
                                        Mutation::Sync(sync) => live.simulate_session(*sync, cx),
                                        Mutation::Image(id, image) => {
                                            live.simulate_image(id, image, cx)
                                        }
                                        Mutation::Appearance { light, scale } => {
                                            crate::app::apply_theme(
                                                if light {
                                                    minicode_theme::MiniMode::Day
                                                } else {
                                                    minicode_theme::MiniMode::Night
                                                },
                                                cx,
                                            );
                                            window.set_content_zoom(scale, cx);
                                            cx.notify();
                                        }
                                    }
                                }
                            });
                        })
                        .expect("stress conversation update");
                },
                |capture| {
                    window
                        .update(capture.app(), |conversation, _, cx| {
                            let model = stress::model_texts(
                                live.read(cx).home.as_ref().expect("stress home"),
                            );
                            let prepared = model
                                .keys()
                                .filter_map(|id| {
                                    conversation
                                        .documents
                                        .get(id)
                                        .map(|document| (id.clone(), document.text().to_owned()))
                                })
                                .collect();
                            Facts {
                                model,
                                prepared,
                                pending_requests: conversation
                                    .items
                                    .iter()
                                    .filter(|item| matches!(item, Item::Request(_)))
                                    .count(),
                            }
                        })
                        .expect("stress source facts")
                },
            );
        }
    }
}
