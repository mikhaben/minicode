#![cfg(target_os = "macos")]

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyWindowHandle, AppContext, Context, HeadlessAppContext, IntoElement, ParentElement, Render,
    Rgba, Styled, Window, div, px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use image::RgbaImage;
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::icon::IconAssets;
use minicode_ui::orb::{
    DONE_LOOP, IDLE_CYCLE, Inks, OrbColors, OrbFamily, OrbMotion, OrbPalette, OrbPaletteMode,
    OrbState, OrbStatusColors, OrbTier, SETTLED_AGE, orb_at, orb_motion_at,
};

const ROW: f32 = 14.;
const CELL: f32 = 24.;
const SCALE: f32 = 2.;
const MOMENTS: usize = 20;
const ROW_STATES: [OrbState; 10] = [
    OrbState::Working,
    OrbState::Sending,
    OrbState::Background,
    OrbState::Attention,
    OrbState::Question,
    OrbState::Error,
    OrbState::Done,
    OrbState::Updating,
    OrbState::Updated,
    OrbState::UpdateFailed,
];
const SHARE_OF_WORKING_INK_BY_OWNER_RULING: f64 = 0.7;
const MATRIX_SPARSE_MIN_INK_PX: f64 = 65.;
const MATRIX_SPARSE_ROW_STATES: [OrbState; 5] = [
    OrbState::Sending,
    OrbState::Background,
    OrbState::Attention,
    OrbState::Done,
    OrbState::Updated,
];
const BACKGROUND_POSE_AWAITS_OWNER_DECISION: [(OrbFamily, OrbState); 0] = [];

fn flat_legibility_bar(family: OrbFamily, pending: bool) -> (f64, f64) {
    match (family, pending) {
        (OrbFamily::Dots, false) => (38., 0.75),
        (OrbFamily::Dots, true) => (16., 0.25),
        (OrbFamily::Lattice, false) => (56., 0.8),
        (OrbFamily::Lattice, true) => (32., 0.45),
        (OrbFamily::Rings, false) => (64., 0.85),
        (OrbFamily::Rings, true) => (50., 0.35),
        (OrbFamily::Matrix, false) => (MATRIX_SPARSE_MIN_INK_PX, 0.9),
        (OrbFamily::Matrix, true) => (MATRIX_SPARSE_MIN_INK_PX, 0.45),
    }
}

const FLAT_ROW_MOTIONS: [OrbMotion; 12] = [
    OrbMotion::State(OrbState::Working),
    OrbMotion::State(OrbState::Sending),
    OrbMotion::State(OrbState::Background),
    OrbMotion::State(OrbState::Attention),
    OrbMotion::State(OrbState::Question),
    OrbMotion::State(OrbState::Error),
    OrbMotion::State(OrbState::Done),
    OrbMotion::State(OrbState::Updating),
    OrbMotion::State(OrbState::Updated),
    OrbMotion::State(OrbState::UpdateFailed),
    OrbMotion::TodoPending,
    OrbMotion::TodoWorking,
];

fn light_theme() -> Theme {
    let mut theme = derive_theme(&DEFAULT_APPEARANCE);
    theme.bg = Rgba {
        r: 0.96,
        g: 0.96,
        b: 0.97,
        a: 1.,
    }
    .into();
    theme.text = Rgba {
        r: 0.1,
        g: 0.1,
        b: 0.12,
        a: 1.,
    }
    .into();
    theme
}

fn inks() -> Inks {
    Inks::from_theme(&derive_theme(&DEFAULT_APPEARANCE))
}

fn moment(state: OrbState, at: usize) -> (f64, f64) {
    if state == OrbState::Done {
        let age = DONE_LOOP * at as f64 / MOMENTS as f64;
        return (age, age);
    }
    let t = IDLE_CYCLE * (at as f64 + 0.5) / MOMENTS as f64;
    (t, t + SETTLED_AGE)
}

struct Sheet(Rc<Cell<usize>>);

impl Render for Sheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let at = self.0.get();
        let ground = inks().ground;
        let cells = OrbFamily::ALL
            .into_iter()
            .enumerate()
            .flat_map(|(row, family)| {
                ROW_STATES
                    .into_iter()
                    .enumerate()
                    .map(move |(column, state)| (row, column, family, state))
            })
            .map(|(row, column, family, state)| {
                let (t, age) = moment(state, at);
                let inset = (CELL - ROW) / 2.;
                div()
                    .absolute()
                    .left(px(column as f32 * CELL + inset))
                    .top(px(row as f32 * CELL + inset))
                    .child(orb_at(family, state, px(ROW), t, age, inks()))
            })
            .collect::<Vec<_>>();
        div().size_full().relative().bg(ground).children(cells)
    }
}

fn coverage(pixel: [u8; 4], ground: Rgba, ink: Rgba) -> f64 {
    let ink = [
        ground.r + (ink.r - ground.r) * ink.a,
        ground.g + (ink.g - ground.g) * ink.a,
        ground.b + (ink.b - ground.b) * ink.a,
    ];
    let ground = [ground.r, ground.g, ground.b];
    let widest = (0..3)
        .max_by(|&a, &b| {
            (ink[a] - ground[a])
                .abs()
                .total_cmp(&(ink[b] - ground[b]).abs())
        })
        .unwrap_or(0);
    let drawn = f32::from(pixel[widest]) / 255.;
    f64::from(((drawn - ground[widest]) / (ink[widest] - ground[widest])).clamp(0., 1.))
}

fn mean_ink() -> Vec<(OrbFamily, OrbState, f64)> {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(derive_theme(&DEFAULT_APPEARANCE)));
    let at = Rc::new(Cell::new(0));
    let window: AnyWindowHandle = cx
        .open_window(
            size(
                px(CELL * ROW_STATES.len() as f32),
                px(CELL * OrbFamily::ALL.len() as f32),
            ),
            {
                let at = at.clone();
                move |_, cx| cx.new(|_| Sheet(at))
            },
        )
        .expect("headless legibility sheet")
        .into();
    let inks = inks();
    let mut totals = vec![0.; OrbFamily::ALL.len() * ROW_STATES.len()];
    for moment in 0..MOMENTS {
        at.set(moment);
        cx.run_until_parked();
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
            window.simulate_next_frame(cx);
        })
        .expect("the legibility window is open");
        cx.run_until_parked();
        let image: RgbaImage = cx.capture_screenshot(window).expect("legibility frame");
        let side = (CELL * SCALE) as u32;
        for (row, _) in OrbFamily::ALL.iter().enumerate() {
            for (column, state) in ROW_STATES.iter().enumerate() {
                let (x0, y0) = (column as u32 * side, row as u32 * side);
                let ink = inks.of(*state);
                totals[row * ROW_STATES.len() + column] += (y0..y0 + side)
                    .flat_map(|y| (x0..x0 + side).map(move |x| (x, y)))
                    .map(|(x, y)| coverage(image.get_pixel(x, y).0, inks.ground, ink))
                    .sum::<f64>();
            }
        }
    }
    OrbFamily::ALL
        .into_iter()
        .enumerate()
        .flat_map(|(row, family)| {
            let totals = &totals;
            ROW_STATES
                .into_iter()
                .enumerate()
                .map(move |(column, state)| {
                    (
                        family,
                        state,
                        totals[row * ROW_STATES.len() + column] / MOMENTS as f64,
                    )
                })
        })
        .collect()
}

#[test]
fn every_row_state_meets_its_14_px_legibility_bar() {
    let measured = mean_ink();
    let mut table = String::new();
    let mut faint = Vec::new();
    for family in OrbFamily::ALL {
        let working = measured
            .iter()
            .find(|(f, s, _)| *f == family && *s == OrbState::Working)
            .map(|(_, _, ink)| *ink)
            .expect("Working is measured");
        for (_, state, ink) in measured.iter().filter(|(f, _, _)| *f == family) {
            let sparse_matrix =
                family == OrbFamily::Matrix && MATRIX_SPARSE_ROW_STATES.contains(state);
            let bar = if sparse_matrix {
                MATRIX_SPARSE_MIN_INK_PX
            } else {
                SHARE_OF_WORKING_INK_BY_OWNER_RULING * working
            };
            let awaits_owner = BACKGROUND_POSE_AWAITS_OWNER_DECISION.contains(&(family, *state));
            let verdict = match (*ink >= bar, awaits_owner) {
                (true, _) => "pass",
                (false, true) => "fail, awaits the owner's Background decision",
                (false, false) => "fail",
            };
            table.push_str(&format!(
                "{family:?}\t{state:?}\t{ink:.1}\t{bar:.1}\t{verdict}\n"
            ));
            if *ink < bar && !awaits_owner {
                let reason = if sparse_matrix {
                    format!("approved sparse 5x5 Matrix bar of {bar:.1}")
                } else {
                    format!("70% of Working's {working:.1}")
                };
                faint.push(format!(
                    "{family:?} {state:?} draws {ink:.1} px of ink per frame at 14 px, under {bar:.1} ({reason})"
                ));
            }
        }
    }
    eprint!("style\tstate\tmean ink px\tbar\tverdict\n{table}");
    if let Some(out) = std::env::var_os("ORB_LEGIBILITY_OUT") {
        std::fs::write(out, &table).expect("the legibility table saves");
    }
    assert!(faint.is_empty(), "{}", faint.join("\n"));
}

struct FlatSheet {
    at: Rc<Cell<usize>>,
    inks: Inks,
}

impl Render for FlatSheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let at = self.at.get();
        let inks = self.inks;
        let cells = OrbFamily::ALL
            .into_iter()
            .enumerate()
            .flat_map(|(row, family)| {
                FLAT_ROW_MOTIONS
                    .into_iter()
                    .enumerate()
                    .map(move |(column, motion)| (row, column, family, motion))
            })
            .map(|(row, column, family, motion)| {
                let (t, age) = match motion {
                    OrbMotion::State(state) => moment(state, at),
                    OrbMotion::TodoPending | OrbMotion::TodoWorking => {
                        let t = IDLE_CYCLE * (at as f64 + 0.5) / MOMENTS as f64;
                        (t, t + SETTLED_AGE)
                    }
                };
                let inset = (CELL - ROW) / 2.;
                div()
                    .absolute()
                    .left(px(column as f32 * CELL + inset))
                    .top(px(row as f32 * CELL + inset))
                    .child(orb_motion_at(
                        family,
                        motion,
                        OrbTier::Flat,
                        px(ROW),
                        t,
                        age,
                        inks,
                    ))
            })
            .collect::<Vec<_>>();
        div().size_full().relative().bg(inks.ground).children(cells)
    }
}

#[test]
fn every_flat_row_and_task_orb_stays_legible_on_dark_and_light_grounds() {
    let palettes = [
        (
            "dark-mono",
            derive_theme(&DEFAULT_APPEARANCE),
            OrbPalette::default(),
        ),
        (
            "dark-full",
            derive_theme(&DEFAULT_APPEARANCE),
            OrbPalette::new(
                OrbPaletteMode::Full,
                OrbStatusColors::Special,
                OrbColors::DEFAULT,
            ),
        ),
        (
            "light-tinted",
            light_theme(),
            OrbPalette::new(
                OrbPaletteMode::Tinted,
                OrbStatusColors::Special,
                OrbColors::DEFAULT,
            ),
        ),
    ];
    let mut failures = Vec::new();
    for (label, theme, palette) in palettes {
        let inks = Inks::for_palette(&theme, palette);
        let mut cx = HeadlessAppContext::with_platform(
            Arc::new(AppleTextSystem::new()),
            Arc::new(IconAssets),
            || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
        );
        cx.allow_parking();
        cx.update(|cx| cx.set_global(theme));
        let at = Rc::new(Cell::new(0));
        let window: AnyWindowHandle = cx
            .open_window(
                size(
                    px(CELL * FLAT_ROW_MOTIONS.len() as f32),
                    px(CELL * OrbFamily::ALL.len() as f32),
                ),
                {
                    let at = at.clone();
                    move |_, cx| cx.new(|_| FlatSheet { at, inks })
                },
            )
            .expect("headless flat legibility sheet")
            .into();
        let side = (CELL * SCALE) as u32;
        let samples = 6usize;
        let count = OrbFamily::ALL.len() * FLAT_ROW_MOTIONS.len();
        let mut totals = vec![0.0_f64; count];
        let mut peaks = vec![0.0_f64; count];
        for step in 0..samples {
            at.set(step * 3 + 1);
            cx.run_until_parked();
            cx.update_window(window, |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
                window.simulate_next_frame(cx);
            })
            .expect("flat legibility window");
            cx.run_until_parked();
            let image: RgbaImage = cx
                .capture_screenshot(window)
                .expect("flat legibility frame");
            for (row, family) in OrbFamily::ALL.iter().enumerate() {
                for (column, motion) in FLAT_ROW_MOTIONS.iter().enumerate() {
                    let (x0, y0) = (column as u32 * side, row as u32 * side);
                    let ink = inks.state_palette(*motion, *family).main;
                    let idx = row * FLAT_ROW_MOTIONS.len() + column;
                    let mut sum = 0.;
                    let mut peak = 0.0_f64;
                    for y in y0..y0 + side {
                        for x in x0..x0 + side {
                            let px = image.get_pixel(x, y).0;
                            let cov = coverage(px, inks.ground, ink);
                            sum += cov;
                            peak = peak.max(cov);
                        }
                    }
                    totals[idx] += sum;
                    peaks[idx] = peaks[idx].max(peak);
                }
            }
        }
        let mut table = String::new();
        for (row, family) in OrbFamily::ALL.iter().enumerate() {
            for (column, motion) in FLAT_ROW_MOTIONS.iter().enumerate() {
                let idx = row * FLAT_ROW_MOTIONS.len() + column;
                let mean = totals[idx] / samples as f64;
                let (min_ink, min_peak) =
                    flat_legibility_bar(*family, *motion == OrbMotion::TodoPending);
                table.push_str(&format!(
                    "{label}\t{family:?}\t{motion:?}\t{mean:.1}\t{min_ink:.1}\t{:.2}\n",
                    peaks[idx]
                ));
                if mean < min_ink {
                    failures.push(format!(
                        "{label} {family:?} {motion:?} flat mean ink {mean:.1} < {min_ink:.1}"
                    ));
                }
                if peaks[idx] < min_peak {
                    failures.push(format!(
                        "{label} {family:?} {motion:?} flat peak coverage {:.2} < {min_peak:.2}",
                        peaks[idx]
                    ));
                }
            }
        }
        if let Some(out) = std::env::var_os("ORB_FLAT_LEGIBILITY_OUT") {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(out)
                .expect("flat legibility log opens");
            file.write_all(table.as_bytes())
                .expect("flat legibility log writes");
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
