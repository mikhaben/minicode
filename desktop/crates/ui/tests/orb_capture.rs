#![cfg(target_os = "macos")]

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, AnyWindowHandle, AppContext, Context, HeadlessAppContext, IntoElement,
    ParentElement, Render, Scene, Styled, Window, div, frame_stats, px, size,
};
use gpui_apple::{AppleTextSystem, metal_renderer::MetalHeadlessRenderer};
use image::RgbaImage;
use minicode_theme::{DEFAULT_APPEARANCE, Theme, derive_theme};
use minicode_ui::icon::IconAssets;
use minicode_ui::orb::{
    Inks, Orb, OrbColors, OrbFamily, OrbMotion, OrbPalette, OrbPaletteMode, OrbState,
    OrbStatusColors, OrbTier, Request, SETTLED_AGE, Track, orb_at, orb_motion_at,
};

const SIZES: [f32; 3] = [14., 20., 34.];
const CELL: f32 = 44.;
const MARGIN: f32 = 8.;

fn theme() -> Theme {
    derive_theme(&DEFAULT_APPEARANCE)
}

#[derive(Clone, Copy)]
enum Pose {
    Live,
    At(f64),
}

struct Grid(Pose);

fn cell(pose: Pose, family: OrbFamily, state: OrbState, side: f32) -> AnyElement {
    match pose {
        Pose::Live => Orb::new(format!("{family:?}-{state:?}-{side}"))
            .family(family)
            .state(state)
            .size(px(side))
            .into_any_element(),
        Pose::At(t) => {
            orb_at(family, state, px(side), t, t, Inks::from_theme(&theme())).into_any_element()
        }
    }
}

impl Render for Grid {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let pose = self.0;
        let rows = SIZES
            .into_iter()
            .flat_map(|side| OrbFamily::ALL.map(|family| (side, family)));
        div()
            .size_full()
            .relative()
            .bg(theme().bg)
            .children(rows.enumerate().flat_map(move |(row, (side, family))| {
                OrbState::ALL
                    .into_iter()
                    .enumerate()
                    .map(move |(column, state)| {
                        let inset = (CELL - side) / 2.;
                        div()
                            .absolute()
                            .left(px(MARGIN + column as f32 * CELL + inset))
                            .top(px(MARGIN + row as f32 * CELL + inset))
                            .child(cell(pose, family, state, side))
                    })
            }))
    }
}

struct Single(OrbFamily, OrbState, f32);

impl Render for Single {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full().bg(theme().bg).p(px(MARGIN)).child(
            Orb::new("single")
                .family(self.0)
                .state(self.1)
                .size(px(self.2)),
        )
    }
}

fn headless() -> HeadlessAppContext {
    let mut cx = HeadlessAppContext::with_platform(
        Arc::new(AppleTextSystem::new()),
        Arc::new(IconAssets),
        || Ok(Some(Box::new(MetalHeadlessRenderer::new()))),
    );
    cx.allow_parking();
    cx.update(|cx| cx.set_global(theme()));
    cx
}

fn draw(cx: &mut HeadlessAppContext, window: AnyWindowHandle) -> RgbaImage {
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.refresh();
        window.draw(cx).clear(cx);
        window.simulate_next_frame(cx);
    })
    .expect("the orb window is open");
    cx.run_until_parked();
    cx.capture_screenshot(window).expect("orb image")
}

fn grid_size() -> gpui::Size<gpui::Pixels> {
    size(
        px(MARGIN * 2. + CELL * OrbState::ALL.len() as f32),
        px(MARGIN * 2. + CELL * (SIZES.len() * OrbFamily::ALL.len()) as f32),
    )
}

fn save(image: &RgbaImage, name: &str) {
    if let Some(out) = std::env::var_os("ORB_CAPTURE_OUT") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).expect("the orb capture directory");
        image.save(out.join(name)).expect("the orb capture saves");
    }
}

fn painted_cells(image: &RgbaImage, scale: f32) -> Vec<(usize, usize)> {
    let background = *image.get_pixel(0, 0);
    let mut blank = Vec::new();
    for row in 0..SIZES.len() * OrbFamily::ALL.len() {
        for column in 0..OrbState::ALL.len() {
            let x0 = ((MARGIN + column as f32 * CELL) * scale) as u32;
            let y0 = ((MARGIN + row as f32 * CELL) * scale) as u32;
            let side = (CELL * scale) as u32;
            let painted = (x0..x0 + side)
                .flat_map(|x| (y0..y0 + side).map(move |y| (x, y)))
                .filter(|(x, y)| *image.get_pixel(*x, *y) != background)
                .count();
            if painted < 12 {
                blank.push((row, column));
            }
        }
    }
    blank
}

#[test]
fn every_family_and_state_paints_at_14_20_and_34_px() {
    let mut cx = headless();
    cx.update(minicode_ui::screenshot::enter_capture_mode);
    let window: AnyWindowHandle = cx
        .open_window(grid_size(), |_, cx| cx.new(|_| Grid(Pose::Live)))
        .expect("headless orb grid")
        .into();
    let image = draw(&mut cx, window);
    let scale = image.width() as f32 / grid_size().width.as_f32();
    assert_eq!(painted_cells(&image, scale), Vec::<(usize, usize)>::new());
    save(&image, "orbs-still.png");
    for t in [0.6, 3.0] {
        let mut cx = headless();
        let window: AnyWindowHandle = cx
            .open_window(grid_size(), |_, cx| cx.new(|_| Grid(Pose::At(t))))
            .expect("headless orb grid")
            .into();
        let image = draw(&mut cx, window);
        assert_eq!(painted_cells(&image, scale), Vec::<(usize, usize)>::new());
        save(&image, &format!("orbs-t{}.png", (t * 10.).round()));
    }
}

const STRIP_SIZES: [f32; 2] = [14., 34.];
const STRIP_FRAMES: usize = 12;

struct Strip(OrbFamily, OrbState, f64);

impl Strip {
    fn at(&self, frame: usize) -> f64 {
        self.2 * frame as f64 / STRIP_FRAMES as f64
    }
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let cells = STRIP_SIZES
            .into_iter()
            .enumerate()
            .flat_map(|(row, side)| (0..STRIP_FRAMES).map(move |frame| (row, side, frame)));
        let cells: Vec<_> = cells
            .map(|(row, side, frame)| {
                let inset = (CELL - side) / 2.;
                div()
                    .absolute()
                    .left(px(MARGIN + frame as f32 * CELL + inset))
                    .top(px(MARGIN + row as f32 * CELL + inset))
                    .child(cell(Pose::At(self.at(frame)), self.0, self.1, side))
            })
            .collect();
        div().size_full().relative().bg(theme().bg).children(cells)
    }
}

#[test]
#[ignore = "frame strips of the Rings astrolabe states for review; ORB_CAPTURE_OUT saves them"]
fn capture_rings_astrolabe_frames_over_one_cycle() {
    let strip_size = size(
        px(MARGIN * 2. + CELL * STRIP_FRAMES as f32),
        px(MARGIN * 2. + CELL * STRIP_SIZES.len() as f32),
    );
    for (state, span) in [
        (OrbState::Working, 12.),
        (OrbState::Idle, 10.),
        (OrbState::Done, 2.4),
        (OrbState::Attention, 12.),
        (OrbState::Web, 12.),
    ] {
        let mut cx = headless();
        let window: AnyWindowHandle = cx
            .open_window(strip_size, |_, cx| {
                cx.new(|_| Strip(OrbFamily::Rings, state, span))
            })
            .expect("headless orb strip")
            .into();
        let image = draw(&mut cx, window);
        save(
            &image,
            &format!("rings-{state:?}-{span}s.png").to_lowercase(),
        );
    }
}

#[test]
#[ignore = "frame strips of the background states beside Working in every family; ORB_CAPTURE_OUT saves them"]
fn capture_background_frames_beside_working_in_every_family() {
    let strip_size = size(
        px(MARGIN * 2. + CELL * STRIP_FRAMES as f32),
        px(MARGIN * 2. + CELL * STRIP_SIZES.len() as f32),
    );
    for family in OrbFamily::ALL {
        for state in [
            OrbState::Working,
            OrbState::Background,
            OrbState::BackgroundCommand,
        ] {
            let mut cx = headless();
            let window: AnyWindowHandle = cx
                .open_window(strip_size, |_, cx| cx.new(|_| Strip(family, state, 8.)))
                .expect("headless orb strip")
                .into();
            let image = draw(&mut cx, window);
            save(&image, &format!("{family:?}-{state:?}.png").to_lowercase());
        }
    }
}

fn two_moments(reduced: bool) -> (RgbaImage, RgbaImage) {
    let mut cx = headless();
    cx.update(|cx| cx.set_reduce_motion(reduced));
    let window: AnyWindowHandle = cx
        .open_window(size(px(52.), px(52.)), |_, cx| {
            cx.new(|_| Single(OrbFamily::Dots, OrbState::Idle, 34.))
        })
        .expect("headless orb")
        .into();
    let first = draw(&mut cx, window);
    cx.advance_clock(Duration::from_millis(1250));
    let second = draw(&mut cx, window);
    (first, second)
}

#[test]
fn under_reduced_motion_the_painted_orb_holds_still() {
    let (first, second) = two_moments(false);
    assert!(first != second, "the idle orb breathes in normal motion");
    let (first, second) = two_moments(true);
    assert!(
        first == second,
        "the idle orb holds still under reduced motion"
    );
}

#[test]
fn a_34_px_lattice_orb_costs_one_canvas_paint_per_frame() {
    const FRAMES: u32 = 240;
    let inks = Inks::from_theme(&theme());
    let request = Request {
        state: OrbState::Working,
        task: None,
        family: OrbFamily::Lattice,
        tier: OrbTier::Auto,
        slot: 34.,
        rest: None,
        then_idle: false,
        looping_done: false,
        vanish: false,
        still: false,
    };
    let mut track = Track::new(&request, 0.);
    let started = Instant::now();
    for frame in 0..FRAMES {
        track.frame(&request, f64::from(frame) / 60., &inks);
    }
    let steady = started.elapsed() / FRAMES;
    let idle = Request {
        state: OrbState::Idle,
        ..request
    };
    let started = Instant::now();
    for frame in 0..FRAMES {
        let now = 10. + f64::from(frame % 45) / 60.;
        let asked = if frame % 45 == 0 { &request } else { &idle };
        track.frame(asked, now, &inks);
    }
    let turning = started.elapsed() / FRAMES;
    let mut cx = headless();
    let window: AnyWindowHandle = cx
        .open_window(size(px(50.), px(50.)), |_, cx| {
            cx.new(|_| Single(OrbFamily::Lattice, OrbState::Working, 34.))
        })
        .expect("headless lattice orb")
        .into();
    draw(&mut cx, window);
    let mut drawn = Duration::ZERO;
    for _ in 0..FRAMES {
        cx.advance_clock(Duration::from_millis(16));
        cx.update_window(window, |_, window, cx| {
            window.refresh();
            let started = Instant::now();
            window.draw(cx).clear(cx);
            drawn += started.elapsed();
        })
        .expect("the orb window is open");
    }
    let report = format!(
        "lattice 34 px working: primitives {steady:?}/frame, turning {turning:?}/frame, window draw {:?}/frame ({} build)\n",
        drawn / FRAMES,
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    eprint!("{report}");
    if let Some(out) = std::env::var_os("ORB_CAPTURE_OUT") {
        let out = std::path::PathBuf::from(out);
        std::fs::create_dir_all(&out).expect("the orb capture directory");
        std::fs::write(out.join("cost.txt"), &report).expect("the cost report saves");
    }
    assert!(
        steady < Duration::from_millis(4),
        "one lattice orb's primitives take {steady:?} a frame"
    );
}

struct Painted {
    quad_orders: Vec<u32>,
    paths: Vec<(u32, f32)>,
}

fn painted(scene: &Scene) -> Painted {
    let background = scene
        .quads
        .iter()
        .map(|quad| quad.order)
        .min()
        .expect("the window background");
    Painted {
        quad_orders: scene
            .quads
            .iter()
            .map(|quad| quad.order)
            .filter(|order| *order != background)
            .collect(),
        paths: scene
            .paths
            .iter()
            .map(|path| {
                let xs = path.vertices.iter().map(|vertex| vertex.xy_position.x.0);
                let ys = path.vertices.iter().map(|vertex| vertex.xy_position.y.0);
                let (left, right) = (
                    xs.clone().fold(f32::MAX, f32::min),
                    xs.fold(f32::MIN, f32::max),
                );
                let (top, bottom) = (
                    ys.clone().fold(f32::MAX, f32::min),
                    ys.fold(f32::MIN, f32::max),
                );
                let bounds = path.bounds;
                let margin = (left - bounds.origin.x.0)
                    .min(top - bounds.origin.y.0)
                    .min(bounds.origin.x.0 + bounds.size.width.0 - right)
                    .min(bounds.origin.y.0 + bounds.size.height.0 - bottom);
                (path.order, margin)
            })
            .collect(),
    }
}

#[test]
fn an_orb_paints_its_dots_in_one_layer_over_strokes_whose_bounds_keep_their_fringe() {
    frame_stats::enable();
    let seen = Rc::new(RefCell::new(None));
    frame_stats::observe_draws({
        let seen = seen.clone();
        move |scene, _, _, _, _| *seen.borrow_mut() = Some(painted(scene))
    });
    let mut cx = headless();
    let window: AnyWindowHandle = cx
        .open_window(size(px(52.), px(52.)), |_, cx| {
            cx.new(|_| Single(OrbFamily::Lattice, OrbState::Working, 34.))
        })
        .expect("headless lattice orb")
        .into();
    draw(&mut cx, window);
    frame_stats::stop_observing_draws();
    let painted = seen.take().expect("the orb frame was drawn");
    assert!(!painted.paths.is_empty() && !painted.quad_orders.is_empty());
    let top_stroke = painted.paths.iter().map(|(order, _)| *order).max();
    let first_dot = painted.quad_orders[0];
    assert!(
        painted.quad_orders.iter().all(|order| *order == first_dot),
        "every dot shares one draw order: {:?}",
        painted.quad_orders
    );
    assert!(
        top_stroke < Some(first_dot),
        "the dots draw above every stroke: strokes up to {top_stroke:?}, dots at {first_dot}"
    );
    let thinnest = painted
        .paths
        .iter()
        .map(|(_, margin)| *margin)
        .fold(f32::MAX, f32::min);
    assert!(
        thinnest >= 0.999,
        "each stroke path's bounds reach one device pixel past its triangles, so its anti-aliased edge is copied; the closest edge is {thinnest} px"
    );
}

struct ApprovedSheet {
    family: OrbFamily,
    rows: Vec<(OrbTier, f32, f64, f64, Inks)>,
}

impl Render for ApprovedSheet {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let family = self.family;
        div()
            .size_full()
            .relative()
            .bg(theme().bg)
            .children(
                self.rows
                    .iter()
                    .enumerate()
                    .map(|(row, (tier, side, t, age, inks))| {
                        let (tier, side, t, age, inks) = (*tier, *side, *t, *age, *inks);
                        div()
                            .absolute()
                            .left(px(0.))
                            .top(px(MARGIN + row as f32 * CELL))
                            .w_full()
                            .h(px(CELL))
                            .bg(inks.ground)
                            .children(OrbMotion::ALL.into_iter().enumerate().map(
                                move |(col, motion)| {
                                    let inset = (CELL - side) / 2.;
                                    div()
                                        .absolute()
                                        .left(px(MARGIN + col as f32 * CELL + inset))
                                        .top(px(inset))
                                        .child(orb_motion_at(
                                            family,
                                            motion,
                                            tier,
                                            px(side),
                                            t,
                                            age,
                                            inks,
                                        ))
                                },
                            ))
                    }),
            )
    }
}

fn light_theme() -> Theme {
    let mut t = theme();
    t.bg = gpui::Rgba {
        r: 0.96,
        g: 0.96,
        b: 0.97,
        a: 1.,
    }
    .into();
    t.text = gpui::Rgba {
        r: 0.1,
        g: 0.1,
        b: 0.12,
        a: 1.,
    }
    .into();
    t
}

#[test]
#[ignore = "approved Matrix & Dots 29-motion tier/palette proof sheets; set ORB_CAPTURE_OUT"]
fn capture_approved_matrix_and_dots_tier_and_palette_sheets() {
    let dark = theme();
    let light = light_theme();
    let full_special = Inks::for_palette(
        &dark,
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    let tinted_special = Inks::for_palette(
        &dark,
        OrbPalette::new(
            OrbPaletteMode::Tinted,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );
    let mono_special = Inks::for_palette(&dark, OrbPalette::default());
    let full_palette = Inks::for_palette(
        &dark,
        OrbPalette::new(
            OrbPaletteMode::Full,
            OrbStatusColors::Palette,
            OrbColors::DEFAULT,
        ),
    );
    let light_tinted = Inks::for_palette(
        &light,
        OrbPalette::new(
            OrbPaletteMode::Tinted,
            OrbStatusColors::Special,
            OrbColors::DEFAULT,
        ),
    );

    let matrix_rows = vec![
        (OrbTier::Large, 34., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Small, 18., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, tinted_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, mono_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_palette),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, light_tinted),
    ];
    let dots_rows = vec![
        (OrbTier::Large, 34., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Small, 18., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, 0.42, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, tinted_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, mono_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_palette),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, light_tinted),
    ];

    let rings_rows = vec![
        (OrbTier::Large, 34., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Small, 18., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, tinted_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, mono_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_palette),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, light_tinted),
    ];

    let lattice_rows = vec![
        (OrbTier::Large, 34., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Small, 18., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, tinted_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, mono_special),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, full_palette),
        (OrbTier::Flat, 16., 1.1, SETTLED_AGE, light_tinted),
    ];

    for (name, family, rows) in [
        ("matrix-tiers-palettes.png", OrbFamily::Matrix, matrix_rows),
        ("dots-tiers-palettes.png", OrbFamily::Dots, dots_rows),
        ("rings-tiers-palettes.png", OrbFamily::Rings, rings_rows),
        (
            "lattice-tiers-palettes.png",
            OrbFamily::Lattice,
            lattice_rows,
        ),
    ] {
        let sheet_size = size(
            px(MARGIN * 2. + CELL * OrbMotion::ALL.len() as f32),
            px(MARGIN * 2. + CELL * rows.len() as f32),
        );
        let mut cx = headless();
        let window: AnyWindowHandle = cx
            .open_window(sheet_size, move |_, cx| {
                cx.new(|_| ApprovedSheet { family, rows })
            })
            .expect("approved orb proof sheet")
            .into();
        let image = draw(&mut cx, window);
        save(&image, name);
    }
}
