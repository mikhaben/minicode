use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, BoxShadow, Context, Div, DragMoveEvent, Entity, FontWeight, Hitbox,
    HitboxBehavior, Hsla, IntoElement, Pixels, Point, Role, SharedString, Styled, Subscription,
    Window, canvas, div, point, prelude::*, px,
};
use minicode_app_client::rules::attachments::{
    MAX_ATTACHMENT_BYTES, format_file_size, is_skipped_attachment_name,
};
use minicode_theme::{MiniTokens, Theme};

use crate::a11y::Named;
use crate::backdrop::{Backdrop, backdrop};
use crate::draft_files::{self, DraftFile};
use crate::icon::{Icon, LucideIcon};
use crate::motion::{self, CubicBezier, Still};
use crate::type_scale::{PX_13, PX_14, TypeScaled};

const ENTRY: Duration = Duration::from_millis(180);
const EXIT: Duration = Duration::from_millis(160);
const LANDING: Duration = Duration::from_millis(340);
const EDGE_FLASH: Duration = Duration::from_millis(460);
const REDUCED: Duration = Duration::from_millis(120);
const EASE: CubicBezier = CubicBezier::new(0.22, 1., 0.36, 1.);
const BLUR: Pixels = px(0.65);
const DIM: f32 = 0.30;
const IDLE_OUTLINE: f32 = 0.3;
const PILL_HEIGHT: Pixels = px(44.);
const AREA_MIN: Pixels = px(72.);

pub const DROP_TO_ATTACH: &str = "Drop to attach";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Areas {
    One,
    Two {
        top: SharedString,
        bottom: SharedString,
        boundary: Option<Pixels>,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Aim {
    #[default]
    Whole,
    Top,
    Bottom,
}

impl Areas {
    fn aim(&self, bounds: Bounds<Pixels>, at: Point<Pixels>) -> (Aim, Pixels) {
        let Areas::Two { boundary, .. } = self else {
            return (Aim::Whole, px(0.));
        };
        let room = AREA_MIN.min(bounds.size.height / 2.);
        let split = boundary
            .unwrap_or(bounds.center().y)
            .min(bounds.bottom() - room)
            .max(bounds.top() + room);
        let aim = if at.y < split { Aim::Top } else { Aim::Bottom };
        (aim, split - bounds.top())
    }
}

pub struct Payload {
    title: SharedString,
    detail: SharedString,
    refused: bool,
}

impl Payload {
    pub fn from_files(files: &[DraftFile], local: bool) -> Option<Self> {
        let mut files_kept = files
            .iter()
            .filter(|file| !is_skipped_attachment_name(&file.name));
        let first = files_kept.next()?;
        if let Some(file) = draft_files::refused(files, local) {
            return Some(Self::refused(
                format!("{} is {}", file.name, format_file_size(file.size)),
                format!("Limit {} per file", format_file_size(MAX_ATTACHMENT_BYTES)),
            ));
        }
        let remaining = files_kept.count();
        let detail = if remaining == 0 {
            first.name.clone()
        } else {
            format!("{} files", remaining + 1)
        };
        Some(Self::allowed(detail))
    }

    pub fn allowed(detail: impl Into<SharedString>) -> Self {
        Self {
            title: DROP_TO_ATTACH.into(),
            detail: detail.into(),
            refused: false,
        }
    }

    fn refused(title: impl Into<SharedString>, detail: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            refused: true,
        }
    }
}

#[derive(Clone, Copy)]
pub struct Palette {
    dim: Hsla,
    chip: Hsla,
    ink: Hsla,
    detail: Hsla,
    accent: Hsla,
    error: Hsla,
    radius: Pixels,
}

impl Palette {
    pub fn minicode(theme: &Theme) -> Self {
        Self {
            dim: theme.bg,
            chip: theme.surface_raise,
            ink: theme.text,
            detail: theme.text_tertiary,
            accent: theme.accent,
            error: theme.failed,
            radius: px(0.),
        }
    }

    pub fn minibot(tokens: &MiniTokens) -> Self {
        Self {
            dim: tokens.side,
            chip: tokens.raised,
            ink: tokens.ink,
            detail: tokens.ink2,
            accent: tokens.accent,
            error: tokens.attn,
            radius: tokens.r_xl,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Idle,
    Active,
    Leaving {
        dropped: bool,
    },
}

#[derive(Clone, Copy, Default)]
struct Sample {
    opacity: f32,
    glow: f32,
    landing: f32,
    moving: bool,
}

#[derive(Clone, Copy)]
struct Transition {
    start: Instant,
    from: Sample,
    stage: Stage,
}

impl Transition {
    fn sample(self, now: Instant, still: Option<Still>) -> Sample {
        let active = self.stage == Stage::Active;
        if still == Some(Still::Capture) {
            return Sample {
                opacity: if active { 1. } else { 0. },
                glow: 1.,
                ..Sample::default()
            };
        }
        let elapsed = now.saturating_duration_since(self.start);
        let duration = if still == Some(Still::Reduced) {
            REDUCED
        } else {
            match self.stage {
                Stage::Active => ENTRY,
                Stage::Leaving { dropped: true } => LANDING,
                _ => EXIT,
            }
        };
        let progress = (elapsed.as_secs_f32() / duration.as_secs_f32()).min(1.);
        let eased = match (still, self.stage) {
            (Some(Still::Reduced), _) => progress,
            (_, Stage::Leaving { dropped: true }) => EASE.at((progress - 0.3) / 0.7),
            _ => EASE.at(progress),
        };
        let opacity = if active {
            self.from.opacity + (1. - self.from.opacity) * eased
        } else {
            self.from.opacity * (1. - eased)
        };
        let flashing = active && still.is_none() && self.from.opacity == 0. && elapsed < EDGE_FLASH;
        let (glow, landing) = if still == Some(Still::Reduced) {
            (1., 0.)
        } else if active {
            let glow = if flashing {
                entry_glow(elapsed.as_secs_f32() / EDGE_FLASH.as_secs_f32())
            } else {
                self.from.glow + (1. - self.from.glow) * eased
            };
            (glow, self.from.landing * (1. - eased))
        } else if self.stage == (Stage::Leaving { dropped: true }) {
            (1., 1.)
        } else {
            (self.from.glow, self.from.landing)
        };
        Sample {
            opacity,
            glow,
            landing,
            moving: progress < 1. || flashing,
        }
    }
}

fn entry_glow(progress: f32) -> f32 {
    if progress < 0.45 {
        1.7 * EASE.at(progress / 0.45)
    } else {
        1.7 - 0.7 * EASE.at((progress - 0.45) / 0.55)
    }
}

pub struct DropLight {
    palette: fn(&App) -> Palette,
    transition: Option<Transition>,
    payload: Option<Payload>,
    areas: Areas,
    aim: Aim,
    split: Pixels,
    escape: Option<Subscription>,
}

impl DropLight {
    pub fn new(palette: fn(&App) -> Palette) -> Self {
        Self {
            palette,
            transition: None,
            payload: None,
            areas: Areas::One,
            aim: Aim::Whole,
            split: px(0.),
            escape: None,
        }
    }

    pub fn aim(&self) -> Aim {
        self.aim
    }

    fn point_at(&mut self, areas: Areas, (aim, split): (Aim, Pixels), cx: &mut Context<Self>) {
        if self.areas != areas || self.aim != aim || self.split != split {
            self.areas = areas;
            self.aim = aim;
            self.split = split;
            cx.notify();
        }
    }

    pub fn stage(&self) -> Stage {
        self.transition.map_or(Stage::Idle, |state| state.stage)
    }

    fn change(&mut self, stage: Stage, cx: &mut Context<Self>) {
        let now = cx.background_executor().now();
        let from = self.transition.map_or_else(Sample::default, |state| {
            state.sample(now, motion::still(cx))
        });
        self.transition = Some(Transition {
            start: now,
            from,
            stage,
        });
    }

    fn enter(&mut self, payload: Payload, window: &Window, cx: &mut Context<Self>) {
        self.payload = Some(payload);
        self.change(Stage::Active, cx);
        let light = cx.weak_entity();
        let target = window.window_handle().window_id();
        self.escape = Some(cx.intercept_keystrokes(move |event, window, cx| {
            if event.keystroke.key != "escape" || window.window_handle().window_id() != target {
                return;
            }
            let _ = light.update(cx, |light, cx| {
                if light.stage() == Stage::Active && cx.stop_active_drag(window) {
                    light.leave(false, cx);
                    cx.stop_propagation();
                }
            });
        }));
        cx.notify();
    }

    fn leave(&mut self, dropped: bool, cx: &mut Context<Self>) {
        if self.stage() != Stage::Active {
            return;
        }
        self.escape = None;
        self.change(
            Stage::Leaving {
                dropped: dropped
                    && self
                        .payload
                        .as_ref()
                        .is_some_and(|payload| !payload.refused),
            },
            cx,
        );
        cx.notify();
    }
}

pub struct Target {
    element: Div,
    hitbox: Rc<RefCell<Option<Hitbox>>>,
    light: Entity<DropLight>,
    enabled: bool,
}

impl Target {
    pub fn new(element: Div, light: &Entity<DropLight>, enabled: bool) -> Self {
        let hitbox = Rc::new(RefCell::new(None));
        let mouse = Rc::clone(&hitbox);
        let leave = light.clone();
        let element = element
            .on_file_drop_exit(move |_, _, cx| leave.update(cx, |light, cx| light.leave(false, cx)))
            .child(
                canvas(
                    move |bounds, window, _| {
                        *mouse.borrow_mut() =
                            Some(window.insert_hitbox(bounds, HitboxBehavior::Normal));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        Self {
            element,
            hitbox,
            light: light.clone(),
            enabled,
        }
    }

    pub fn route<T: 'static>(
        self,
        can_attach: impl Fn(&App) -> bool + Clone + 'static,
        payload: impl Fn(&T, &App) -> Option<Payload> + 'static,
        attach: impl Fn(&T, &mut App) + 'static,
    ) -> Self {
        self.route_areas(
            move |cx| can_attach(cx).then_some(Areas::One),
            payload,
            move |files, _, cx| attach(files, cx),
        )
    }

    pub fn route_areas<T: 'static>(
        mut self,
        areas: impl Fn(&App) -> Option<Areas> + Clone + 'static,
        payload: impl Fn(&T, &App) -> Option<Payload> + 'static,
        attach: impl Fn(&T, Aim, &mut App) + 'static,
    ) -> Self {
        if !self.enabled {
            return self;
        }
        let hitbox = self.hitbox.clone();
        let light = self.light.clone();
        let drop_light = light.clone();
        let drop_hitbox = hitbox.clone();
        let drop_areas = areas.clone();
        let payload = Rc::new(payload);
        let hover_payload = payload.clone();
        self.element = self
            .element
            .on_drag_move(move |event: &DragMoveEvent<T>, window, cx| {
                let over = hitbox
                    .borrow()
                    .as_ref()
                    .is_some_and(|hit| hit.is_hovered(window));
                let active = light.read(cx).stage() == Stage::Active;
                let Some(areas) = over.then(|| areas(cx)).flatten() else {
                    if active {
                        light.update(cx, |light, cx| light.leave(false, cx));
                    }
                    return;
                };
                let aim = areas.aim(event.bounds, event.event.position);
                if active {
                    light.update(cx, |light, cx| light.point_at(areas, aim, cx));
                } else if let Some(payload) = hover_payload(event.drag(cx), cx) {
                    light.update(cx, |light, cx| {
                        light.point_at(areas, aim, cx);
                        light.enter(payload, window, cx);
                    });
                }
            })
            .on_drop(move |files: &T, window, cx| {
                let aim = drop_areas(cx)
                    .filter(|_| payload(files, cx).is_some())
                    .map(|areas| {
                        let bounds = drop_hitbox
                            .borrow()
                            .as_ref()
                            .map_or_else(Bounds::default, |hit| hit.bounds);
                        let aim = areas.aim(bounds, window.mouse_position());
                        (areas, aim)
                    });
                drop_light.update(cx, |light, cx| {
                    if let Some((areas, aim)) = aim.clone() {
                        light.point_at(areas, aim, cx);
                    }
                    light.leave(aim.is_some(), cx);
                });
                if let Some((_, (aim, _))) = aim {
                    attach(files, aim, cx);
                }
            });
        self
    }

    pub fn content(self, content: impl IntoElement) -> Div {
        self.element.child(content).when(self.enabled, |element| {
            element.child(div().absolute().inset_0().child(self.light))
        })
    }
}

impl gpui::Render for DropLight {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stage() == Stage::Active && !cx.has_active_drag() {
            self.escape = None;
            self.change(Stage::Leaving { dropped: false }, cx);
        }
        let Some(state) = self.transition else {
            return div();
        };
        let now = cx.background_executor().now();
        let frame = state.sample(now, motion::still(cx));
        if state.stage != Stage::Active && !frame.moving {
            self.transition = None;
            self.payload = None;
            return div();
        }
        if frame.moving {
            let view = cx.entity_id();
            window.on_next_frame(move |_, cx| cx.notify_paint(view));
        }
        let payload = self.payload.as_ref().expect("a transition has a payload");
        let palette = (self.palette)(cx);
        div().size_full().child(crate::orb::occluding(layer(
            palette,
            payload,
            &self.areas,
            (self.aim, self.split),
            frame,
        )))
    }
}

fn layer(
    palette: Palette,
    payload: &Payload,
    areas: &Areas,
    (aim, split): (Aim, Pixels),
    frame: Sample,
) -> Div {
    let opacity = frame.opacity;
    let layer = div()
        .debug_selector(|| "drop-light".to_owned())
        .absolute()
        .inset_0()
        .rounded(palette.radius)
        .overflow_hidden()
        .when(opacity > 0., |layer| {
            layer.child(backdrop(
                Backdrop {
                    blur: BLUR * opacity,
                    saturation: 1.,
                },
                palette.dim.opacity(DIM * opacity),
                palette.radius,
            ))
        });
    match areas {
        Areas::Two { top, bottom, .. } if !payload.refused => {
            let half = || div().absolute().left_0().right_0();
            layer
                .child(area(
                    half()
                        .top_0()
                        .h(split)
                        .debug_selector(|| "drop-light-top".to_owned()),
                    palette,
                    payload,
                    top,
                    aim == Aim::Top,
                    frame,
                ))
                .child(area(
                    half()
                        .top(split)
                        .bottom_0()
                        .debug_selector(|| "drop-light-bottom".to_owned()),
                    palette,
                    payload,
                    bottom,
                    aim == Aim::Bottom,
                    frame,
                ))
        }
        _ => layer.child(area(
            div().absolute().inset_0(),
            palette,
            payload,
            &payload.title,
            true,
            frame,
        )),
    }
}

fn area(
    place: Div,
    palette: Palette,
    payload: &Payload,
    title: &SharedString,
    aimed: bool,
    frame: Sample,
) -> Div {
    let Sample {
        opacity,
        glow,
        landing,
        ..
    } = frame;
    let accent = if payload.refused {
        palette.error
    } else {
        palette.accent
    };
    let mix = |active: f32, landed: f32| active + (landed - active) * landing;
    let inset_shadow = |blur: f32, spread: f32, alpha: f32| BoxShadow {
        color: accent.opacity((alpha * glow).min(1.)),
        offset: point(px(0.), px(0.)),
        blur_radius: px(blur),
        spread_radius: px(spread),
        inset: true,
    };
    let outline = if aimed {
        accent.opacity(0.42)
    } else {
        palette.detail.opacity(IDLE_OUTLINE)
    };
    let (ink, mark) = if aimed {
        (palette.ink, accent)
    } else {
        (palette.detail, palette.detail)
    };
    place
        .when(aimed, |place| {
            place.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(palette.radius)
                    .opacity(opacity)
                    .shadow(vec![
                        inset_shadow(mix(130., 150.), mix(26., 40.), mix(0.14, 0.22)),
                        inset_shadow(mix(24., 34.), mix(2., 6.), mix(0.40, 0.55)),
                        inset_shadow(0., mix(1.5, 3.), mix(0.92, 1.)),
                    ]),
            )
        })
        .child(
            div()
                .absolute()
                .inset_0()
                .px(px(20.))
                .flex()
                .items_center()
                .justify_center()
                .opacity(opacity)
                .child(
                    div()
                        .when(aimed, |pill| {
                            pill.debug_selector({
                                let refused = payload.refused;
                                move || {
                                    if refused {
                                        "drop-light-refused"
                                    } else {
                                        "drop-light-pill"
                                    }
                                    .to_owned()
                                }
                            })
                        })
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .h(PILL_HEIGHT)
                        .min_w_0()
                        .max_w_full()
                        .pl(px(13.))
                        .pr(px(18.))
                        .rounded_full()
                        .bg(palette.chip)
                        .shadow(vec![BoxShadow {
                            color: outline,
                            offset: point(px(0.), px(0.)),
                            blur_radius: px(0.),
                            spread_radius: px(1.),
                            inset: false,
                        }])
                        .child(Icon::new(
                            if payload.refused {
                                LucideIcon::CircleAlert
                            } else {
                                LucideIcon::Download
                            },
                            px(18.),
                            mark,
                        ))
                        .child(
                            div()
                                .truncate()
                                .text_step(PX_14)
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink)
                                .child(title.clone()),
                        )
                        .when(aimed, |pill| {
                            pill.child(div().text_step(PX_13).text_color(palette.detail).child("·"))
                                .child(
                                    div()
                                        .truncate()
                                        .text_step(PX_13)
                                        .text_color(if payload.refused {
                                            accent
                                        } else {
                                            palette.detail
                                        })
                                        .child(payload.detail.clone()),
                                )
                        })
                        .map(|pill| {
                            if aimed {
                                pill.id("drop-light-status")
                                    .named(Role::Status, format!("{title}. {}", payload.detail))
                                    .into_any_element()
                            } else {
                                pill.into_any_element()
                            }
                        }),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ExternalPaths, FileDropEvent, Render, TestAppContext};

    struct DropPanes {
        left: Entity<DropLight>,
        right: Entity<DropLight>,
        received: Rc<RefCell<Vec<&'static str>>>,
        covered: bool,
        rerouted: bool,
    }

    impl Render for DropPanes {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let pane = |light: &Entity<DropLight>, name| {
                let received = self.received.clone();
                Target::new(div().relative().flex_1().h_full(), light, true)
                    .route(
                        |_| true,
                        |paths: &ExternalPaths, _| {
                            (!paths.paths().is_empty()).then(|| Payload::allowed("file.txt"))
                        },
                        move |_, _| received.borrow_mut().push(name),
                    )
                    .content(div())
            };
            div()
                .size_full()
                .relative()
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .top(px(40.))
                        .flex()
                        .child(pane(&self.left, "left"))
                        .child(pane(
                            &self.right,
                            if self.rerouted { "new right" } else { "right" },
                        )),
                )
                .when(self.covered, |root| {
                    root.child(div().absolute().inset_0().occlude())
                })
        }
    }

    #[gpui::test]
    fn release_routes_once_to_the_current_pane_without_a_move_there(cx: &mut TestAppContext) {
        let received = Rc::new(RefCell::new(Vec::new()));
        let receipt = received.clone();
        let (root, cx) = cx.add_window_view(move |_, cx| DropPanes {
            left: cx.new(|_| DropLight::new(|cx| Palette::minicode(crate::theme(cx)))),
            right: cx.new(|_| DropLight::new(|cx| Palette::minicode(crate::theme(cx)))),
            received: receipt,
            covered: false,
            rerouted: false,
        });
        cx.update(|_, cx| {
            cx.set_global(minicode_theme::derive_theme(
                &minicode_theme::DEFAULT_APPEARANCE,
            ))
        });
        cx.simulate_resize(gpui::size(px(800.), px(500.)));
        let left = point(px(200.), px(150.));
        let right = point(px(650.), px(150.));
        let header = point(px(650.), px(20.));
        let enter = |position| FileDropEvent::Entered {
            position,
            paths: ExternalPaths(vec!["/tmp/synthetic-drop.txt".into()].into()),
        };
        let submit = |position| FileDropEvent::Submit { position };
        cx.simulate_event(enter(left));
        cx.simulate_event(submit(right));
        cx.simulate_event(submit(right));
        assert_eq!(&*received.borrow(), &["right"]);

        cx.simulate_event(FileDropEvent::Entered {
            position: left,
            paths: ExternalPaths(Default::default()),
        });
        cx.simulate_event(submit(right));
        assert_eq!(&*received.borrow(), &["right"]);

        cx.simulate_event(enter(header));
        cx.simulate_keystrokes("escape");
        cx.simulate_event(submit(right));
        assert_eq!(&*received.borrow(), &["right"]);

        cx.simulate_event(enter(left));
        cx.update(|window, cx| {
            root.update(cx, |root, cx| {
                root.covered = true;
                cx.notify();
            });
            window.dispatch_event(gpui::PlatformInput::FileDrop(submit(right)), cx);
        });
        assert_eq!(&*received.borrow(), &["right"]);

        root.update(cx, |root, cx| {
            root.covered = false;
            cx.notify();
        });
        cx.run_until_parked();
        cx.simulate_event(enter(left));
        cx.update(|window, cx| {
            root.update(cx, |root, cx| {
                root.rerouted = true;
                cx.notify();
            });
            window.dispatch_event(gpui::PlatformInput::FileDrop(submit(right)), cx);
        });
        assert_eq!(&*received.borrow(), &["right", "new right"]);

        cx.simulate_event(enter(right));
        cx.simulate_resize(gpui::size(px(1400.), px(500.)));
        cx.simulate_event(submit(right));
        assert_eq!(&*received.borrow(), &["right", "new right", "left"]);

        let defer = || FileDropEvent::DeferSubmit { position: right };
        let resolve = || FileDropEvent::ResolveSubmit {
            paths: ExternalPaths(vec!["/tmp/synthetic-drop.txt".into()].into()),
        };
        cx.simulate_event(defer());
        cx.simulate_event(resolve());
        cx.simulate_event(resolve());
        assert_eq!(&*received.borrow(), &["right", "new right", "left", "left"]);

        cx.simulate_event(defer());
        cx.simulate_keystrokes("escape");
        cx.simulate_event(resolve());
        cx.simulate_event(defer());
        cx.simulate_resize(gpui::size(px(800.), px(500.)));
        cx.simulate_event(resolve());
        cx.simulate_event(defer());
        root.update(cx, |root, cx| {
            root.rerouted = false;
            cx.notify();
        });
        cx.simulate_event(resolve());
        assert_eq!(&*received.borrow(), &["right", "new right", "left", "left"]);
    }

    #[test]
    fn reentering_inherits_the_visible_opacity_and_glow() {
        let start = Instant::now();
        let entering = Transition {
            start,
            from: Sample::default(),
            stage: Stage::Active,
        };
        let leave_at = start + Duration::from_millis(55);
        let before = entering.sample(leave_at, None);
        let leaving = Transition {
            start: leave_at,
            from: before,
            stage: Stage::Leaving { dropped: false },
        };
        let after = leaving.sample(leave_at, None);
        assert_eq!((after.opacity, after.glow), (before.opacity, before.glow));
        let return_at = leave_at + Duration::from_millis(30);
        let before_return = leaving.sample(return_at, None);
        let returning = Transition {
            start: return_at,
            from: before_return,
            stage: Stage::Active,
        };
        let after_return = returning.sample(return_at, None);
        assert!(before_return.opacity > 0. && before_return.opacity < before.opacity);
        assert_eq!(
            (after_return.opacity, after_return.glow),
            (before_return.opacity, before_return.glow)
        );
        let settled = returning.sample(return_at + ENTRY, None);
        assert_eq!(settled.opacity, 1.);
        assert!(!settled.moving);
    }

    #[test]
    fn reduced_motion_uses_only_the_short_opacity_fade_even_on_drop() {
        let start = Instant::now();
        let still = Some(Still::Reduced);
        let entering = Transition {
            start,
            from: Sample::default(),
            stage: Stage::Active,
        };
        let halfway = entering.sample(start + REDUCED / 2, still);
        assert_eq!(
            (halfway.opacity, halfway.glow, halfway.landing),
            (0.5, 1., 0.)
        );
        let leaving = Transition {
            start,
            from: entering.sample(start + REDUCED, still),
            stage: Stage::Leaving { dropped: true },
        };
        let halfway = leaving.sample(start + REDUCED / 2, still);
        assert_eq!(
            (halfway.opacity, halfway.glow, halfway.landing),
            (0.5, 1., 0.)
        );
        let cleared = leaving.sample(start + REDUCED, still);
        assert_eq!(cleared.opacity, 0.);
        assert!(!cleared.moving);
    }
}
