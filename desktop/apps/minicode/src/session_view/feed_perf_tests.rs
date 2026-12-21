use super::*;

#[path = "../../../../crates/ui/tests/support/feed_perf.rs"]
pub(crate) mod stress;

use super::scroll_perf_tests::bench;
use stress::{Case, Facts, Mutation};

#[test]
#[ignore = "optimized off-screen streaming and giant-row measurements"]
fn stress_session_feed() {
    measure(TranscriptLayout::Chat, "minicode-feed");
}

#[test]
#[ignore = "optimized off-screen streaming and giant-row measurements"]
fn stress_full_transcript() {
    measure(TranscriptLayout::Full, "minicode-transcript");
}

fn measure(layout: TranscriptLayout, surface: &str) {
    for case in Case::selected() {
        for count in bench::counts() {
            let runtime = minicode_connection::runtime().expect("synthetic feed runtime");
            let data = tempfile::tempdir().expect("synthetic feed preferences");
            let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
            capture
                .app()
                .update(|cx| crate::settings::runtime::init(data.path(), cx));
            let machines = capture.app().new(|_| {
                minicode_connection::machines::Machines::new(
                    runtime.handle().clone(),
                    crate::app::client_options(),
                )
            });
            let window = capture
                .app()
                .open_window(bench::VIEWPORT, |_, cx| {
                    let machine = Machine {
                        machines,
                        id: minicode_connection::machines::MachineId("synthetic".into()),
                    };
                    let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
                    cx.new(|cx| {
                        SessionView::new(
                            DraftKey {
                                environment_id: "synthetic".into(),
                                session_id: "stress".into(),
                            },
                            "stress".into(),
                            composer,
                            machine,
                            Rc::new(Clock::system()),
                            cx,
                        )
                    })
                })
                .expect("off-screen stress SessionView");
            bench::settle(&mut capture, window.into());
            let fixture = stress::fixture(count, "minicode", case);
            gpui::frame_stats::enable();
            gpui::frame_stats::take();
            let seed_started = std::time::Instant::now();
            let (list, row, image_rows) = window
                .update(capture.app(), |view, _, cx| {
                    view.chat.layout = layout;
                    for id in &fixture.image_ids {
                        view.transcript.set_image(id.clone(), ImageLoad::Loading);
                    }
                    seed(view, fixture.host.clone(), cx);
                    let row = view
                        .transcript
                        .row_of_block(&fixture.focus)
                        .expect("stress source row");
                    let image_rows = fixture
                        .image_ids
                        .iter()
                        .enumerate()
                        .map(|(index, id)| {
                            let row = view
                                .transcript
                                .row_of_block(&format!("image-{index}"))
                                .expect("image owner row");
                            (id.clone(), row)
                        })
                        .collect();
                    cx.notify();
                    (view.transcript.feed().state().clone(), row, image_rows)
                })
                .expect("seed stress feed");
            let seed_and_draw_ms = seed_started.elapsed().as_secs_f64() * 1000.;
            stress::measure(
                &mut capture,
                window.into(),
                &list,
                stress::Run {
                    surface,
                    case,
                    fixture,
                    focus_row: row,
                    image_rows,
                    seed_and_draw_ms,
                },
                |updates, capture| {
                    window
                        .update(capture.app(), |view, _, cx| apply(view, updates, cx))
                        .expect("stress session update");
                },
                |capture| {
                    window
                        .update(capture.app(), |view, _, _| facts(view))
                        .expect("stress source facts")
                },
            );
        }
    }
}

pub(crate) fn seed(
    view: &mut SessionView,
    host: minicode_connection::minicode_protocol::sessions::HostSession,
    cx: &mut Context<SessionView>,
) {
    view.seed(host, cx);
    view.error = None;
}

pub(crate) fn set_image(view: &mut SessionView, key: String, image: ImageLoad) {
    view.transcript.set_image(key, image);
}

pub(crate) fn load_requested_images(
    view: &mut SessionView,
    blob: impl Fn(&str) -> minicode_app_client::rules::blobs::Blob,
    svg: gpui::SvgRenderer,
) {
    drop(view.transcript.take_media_for_release());
    for (id, _, request) in view.transcript.unloaded_image_requests() {
        let load = match super::media::decoded_request(blob(&id), request, svg.clone()) {
            Ok(image) => ImageLoad::Ready(image),
            Err(error) => ImageLoad::Failed(error),
        };
        view.transcript.set_image(id, load);
    }
}

pub(crate) fn image_bytes(view: &SessionView) -> usize {
    view.transcript.image_bytes()
}

pub(crate) fn name_limit_account(view: &mut SessionView, id: &str, name: &str) {
    view.transcript
        .set_limit_accounts(crate::transcript::LimitAccounts {
            names: [(id.to_owned(), name.to_owned())].into(),
            signed_in: Default::default(),
        });
}

pub(crate) fn apply(view: &mut SessionView, updates: Vec<Mutation>, cx: &mut Context<SessionView>) {
    for update in updates {
        match update {
            Mutation::Sync(data) => {
                view.step(
                    Ok(Step::<SessionTopic>::Event {
                        data: *data,
                        cursor: "stress-cursor".into(),
                    }),
                    cx,
                );
            }
            Mutation::Image(id, image) => {
                view.transcript.set_image(id, ImageLoad::Ready(image));
                cx.notify();
            }
            Mutation::Appearance { light, scale } => {
                let mut prefs = cx.global::<Preferences>().clone();
                prefs.ui_scale = scale;
                prefs.hue = if light {
                    (minicode_theme::DEFAULT_APPEARANCE.hue + 180) % 360
                } else {
                    minicode_theme::DEFAULT_APPEARANCE.hue
                };
                prefs.apply(cx);
            }
        }
    }
}

pub(crate) fn facts(view: &SessionView) -> Facts {
    assert!(
        view.error.is_none(),
        "synthetic feed has an error panel: {:?}",
        view.error
    );
    let model = stress::model_texts(view.live.value().expect("stress session remains present"));
    let prepared = model
        .keys()
        .filter_map(|id| {
            view.transcript
                .prepared_text(id)
                .map(|text| (id.clone(), text.to_owned()))
        })
        .collect();
    Facts {
        model,
        prepared,
        pending_requests: view.requests.len(),
    }
}
