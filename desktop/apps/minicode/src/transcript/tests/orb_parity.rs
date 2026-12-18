use super::*;
use crate::rail::{Card, indicator};
use crate::transcript::hand_off::{HeadFlight, OrbPlace};
use crate::transcript::simple::{FEED_ORB, FeedOrb};
use gpui::{IntoElement, ParentElement, Pixels, Styled, Window, div, px};
use image::{GenericImageView, RgbaImage};
use minicode_app_client::rules::session_list::{
    RowLabel, SessionRowStatus, session_row_indicator, session_row_label,
};
use minicode_ui::orb::{OrbFamily, OrbState, OrbStyle, OrbTrack};

const ROW: f32 = 48.;
const RAIL_WIDTH: f32 = 120.;
const FEED_LEFT: f32 = 136.;
const SHEET: gpui::Size<Pixels> = gpui::Size {
    width: px(200.),
    height: px(ROW * SITUATIONS.len() as f32),
};
const SAMPLES: usize = 6;
const SAMPLE_STEP: Duration = Duration::from_millis(350);
const SCALE: u32 = 2;

struct Situation {
    name: &'static str,
    row: SessionRowStatus,
    agents: u32,
    question: bool,
    feed: OrbState,
}

const SITUATIONS: [Situation; 9] = [
    Situation {
        name: "working",
        row: SessionRowStatus::Working,
        agents: 0,
        question: false,
        feed: OrbState::Thinking,
    },
    Situation {
        name: "working-with-agents",
        row: SessionRowStatus::Working,
        agents: 2,
        question: false,
        feed: OrbState::Agents,
    },
    Situation {
        name: "sending",
        row: SessionRowStatus::Sending,
        agents: 0,
        question: false,
        feed: OrbState::Sending,
    },
    Situation {
        name: "background",
        row: SessionRowStatus::Background,
        agents: 0,
        question: false,
        feed: OrbState::BackgroundCommand,
    },
    Situation {
        name: "needs-approval",
        row: SessionRowStatus::Needs,
        agents: 0,
        question: false,
        feed: OrbState::Attention,
    },
    Situation {
        name: "needs-question",
        row: SessionRowStatus::Needs,
        agents: 0,
        question: true,
        feed: OrbState::Question,
    },
    Situation {
        name: "failed",
        row: SessionRowStatus::Failed,
        agents: 0,
        question: false,
        feed: OrbState::Error,
    },
    Situation {
        name: "unseen-done",
        row: SessionRowStatus::Unseen,
        agents: 0,
        question: false,
        feed: OrbState::Done,
    },
    Situation {
        name: "scheduled-resume",
        row: SessionRowStatus::Failed,
        agents: 0,
        question: false,
        feed: OrbState::Limit,
    },
];

fn session_key(family: OrbFamily, situation: &Situation) -> String {
    format!("{}-{}", family.name(), situation.name)
}

fn card(id: String, situation: &Situation) -> Card {
    let scheduled_resume = (situation.feed == OrbState::Limit).then_some("2:20 PM");
    Card {
        label: session_row_label(RowLabel {
            title: "Row",
            status: situation.row,
            scheduled_resume,
            question: situation.question,
            agents: situation.agents,
            pinned: false,
            draft: false,
        }),
        id,
        title: "Row".into(),
        time: "2h".into(),
        scheduled_resume: scheduled_resume.map(str::to_owned),
        usage_limited: false,
        works_on: None,
        updated_at: 0,
        activity_at: 0,
        order_at: 0,
        pinned: false,
        archived: false,
        indicator: session_row_indicator(situation.row, situation.agents, false),
        agents: situation.agents,
        needs_approval: situation.row == SessionRowStatus::Needs && !situation.question,
        done: situation.row == SessionRowStatus::Unseen,
        linked: None,
        branch: None,
        automation: false,
        draft: false,
        cwd: "/synthetic".into(),
        unread_at: None,
    }
}

struct Sheet {
    family: OrbFamily,
    tracks: Vec<OrbTrack>,
    flight: HeadFlight,
}

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = *minicode_ui::theme(cx);
        let family = self.family;
        div().size_full().relative().bg(theme.bg).children(
            SITUATIONS
                .iter()
                .zip(&self.tracks)
                .enumerate()
                .map(|(row, (situation, track))| {
                    let key = session_key(family, situation);
                    let top = px(row as f32 * ROW);
                    div()
                        .absolute()
                        .left_0()
                        .top(top)
                        .w(SHEET.width)
                        .h(px(ROW))
                        .child(
                            div()
                                .absolute()
                                .left(px(8.))
                                .w(px(RAIL_WIDTH))
                                .h_full()
                                .flex()
                                .items_center()
                                .child(indicator(
                                    key.clone(),
                                    &card(key.clone(), situation),
                                    false,
                                    family,
                                    &theme,
                                )),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(px(FEED_LEFT))
                                .top(px((ROW - FEED_ORB) / 2.))
                                .child(FeedOrb {
                                    id: key.clone(),
                                    state: situation.feed,
                                    then_idle: situation.feed == OrbState::Done,
                                    place: OrbPlace::Footer,
                                    flight: self.flight.clone(),
                                    track: track.clone(),
                                    session: key,
                                }),
                        )
                })
                .collect::<Vec<_>>(),
        )
    }
}

fn frame(capture: &mut minicode_launch::headless::Capture, window: gpui::AnyWindowHandle) {
    capture
        .app()
        .update_window(window, |_, window, _| window.refresh())
        .expect("the parity window is open");
    capture.app().run_until_parked();
    capture
        .app()
        .update_window(window, |_, window, cx| window.simulate_next_frame(cx))
        .expect("the parity window is open");
    capture.app().run_until_parked();
}

fn crop(image: &RgbaImage, left: f32, width: f32, row: usize) -> RgbaImage {
    image
        .view(
            left as u32 * SCALE,
            (row as f32 * ROW) as u32 * SCALE,
            width as u32 * SCALE,
            ROW as u32 * SCALE,
        )
        .to_image()
}

fn strip(frames: &[RgbaImage], row: usize) -> RgbaImage {
    let cell = crop(&frames[0], 0., SHEET.width.as_f32(), row);
    let gap = 2 * SCALE;
    let mut out = RgbaImage::from_pixel(
        cell.width() * frames.len() as u32 + gap * (frames.len() as u32 - 1),
        cell.height(),
        image::Rgba([90, 90, 90, 255]),
    );
    for (at, frame) in frames.iter().enumerate() {
        let cell = crop(frame, 0., SHEET.width.as_f32(), row);
        image::imageops::replace(
            &mut out,
            &cell,
            i64::from(at as u32 * (cell.width() + gap)),
            0,
        );
    }
    out
}

fn painted(cell: &RgbaImage, ground: image::Rgba<u8>) -> usize {
    cell.pixels().filter(|pixel| **pixel != ground).count()
}

#[test]
#[ignore = "off-screen capture of rail rows beside the feed orb; ORB_PARITY_CAPTURE_OUT saves the frames"]
fn capture_rail_rows_beside_the_feed_orb_in_every_style() {
    let data = tempfile::tempdir().expect("isolated preferences");
    let out = std::env::var_os("ORB_PARITY_CAPTURE_OUT").map(std::path::PathBuf::from);
    let mut capture = minicode_launch::headless::Capture::new(minicode_ui::IconAssets);
    capture
        .app()
        .update(|cx| crate::settings::runtime::init(data.path(), cx));
    let mut still = Vec::new();
    for family in OrbFamily::ALL {
        capture.app().update(|cx| cx.set_global(OrbStyle(family)));
        let window: gpui::AnyWindowHandle = capture
            .app()
            .open_window(SHEET, move |_, cx| {
                cx.new(|_| Sheet {
                    family,
                    tracks: SITUATIONS.iter().map(|_| OrbTrack::default()).collect(),
                    flight: HeadFlight::default(),
                })
            })
            .expect("off-screen parity sheet")
            .into();
        capture
            .app()
            .simulate_appearance_change(window, gpui::WindowAppearance::Dark)
            .expect("dark parity sheet");
        frame(&mut capture, window);
        capture.app().advance_clock(SAMPLE_STEP / 2);
        let mut frames = Vec::new();
        for _ in 0..SAMPLES {
            frame(&mut capture, window);
            frames.push(
                capture
                    .app()
                    .capture_screenshot(window)
                    .expect("parity frame"),
            );
            capture.app().advance_clock(SAMPLE_STEP);
        }
        let ground = *frames[0].get_pixel(1, 1);
        for (row, situation) in SITUATIONS.iter().enumerate() {
            if let Some(dir) = &out {
                std::fs::create_dir_all(dir).expect("capture folder");
                strip(&frames, row)
                    .save(dir.join(format!("{}-{}.png", family.name(), situation.name)))
                    .expect("save parity strip");
            }
            for (side, left, width) in [
                ("rail row", 0., FEED_LEFT),
                ("feed", FEED_LEFT, SHEET.width.as_f32() - FEED_LEFT),
            ] {
                let cells: Vec<RgbaImage> = frames
                    .iter()
                    .map(|frame| crop(frame, left, width, row))
                    .collect();
                if cells.iter().any(|cell| painted(cell, ground) == 0) {
                    still.push(format!(
                        "{family:?} {} {side} draws nothing",
                        situation.name
                    ));
                }
                if cells.windows(2).all(|pair| pair[0] == pair[1]) {
                    still.push(format!("{family:?} {} {side} never moves", situation.name));
                }
            }
        }
    }
    assert!(still.is_empty(), "{}", still.join("\n"));
}
