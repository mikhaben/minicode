use super::*;
use crate::pins::{PillPlace, pins_pill};
use minicode_ui::type_scale::PX_18;

const EMPTY_PAD_X: f32 = 6.;
const EMPTY_PAD_Y: f32 = 48.;
const HEADING_GAP: f32 = 12.;
const HEADING_PAD_X: f32 = 10.;
const HEADING_TEXT: TextStep = PX_18;
const PROJECT_LEAD: f32 = 6.;

pub(crate) const FEED: &str = "session-feed";
pub const EMPTY_HEADING: &str = "What should we work on in";

pub fn empty_column() -> gpui::Div {
    div()
        .mx_auto()
        .flex()
        .flex_col()
        .justify_center()
        .w_full()
        .max_w(px(COLUMN_WIDTH))
        .flex_1()
        .px(px(EMPTY_PAD_X))
        .py(px(EMPTY_PAD_Y))
}

pub fn empty_heading(theme: &Theme, project: impl IntoElement) -> gpui::Div {
    div()
        .debug_selector(|| "empty-heading".to_owned())
        .mb(px(HEADING_GAP))
        .px(px(HEADING_PAD_X))
        .flex()
        .flex_wrap()
        .min_w_0()
        .items_center()
        .text_step(HEADING_TEXT)
        .text_color(theme.text)
        .child(
            div()
                .debug_selector(|| "empty-heading-lead".to_owned())
                .min_w_0()
                .child(EMPTY_HEADING),
        )
        .child(
            div()
                .ml(px(PROJECT_LEAD))
                .flex()
                .max_w_full()
                .min_w_0()
                .items_center()
                .child(project)
                .child(
                    div()
                        .debug_selector(|| "empty-heading-question".to_owned())
                        .flex_none()
                        .child("?"),
                ),
        )
}

impl SessionView {
    pub(super) fn render_empty(&self, theme: &Theme) -> gpui::Stateful<gpui::Div> {
        div()
            .id("empty-session")
            .debug_selector(|| "empty-session".to_owned())
            .relative()
            .flex()
            .flex_1()
            .min_h_0()
            .child(
                empty_column()
                    .child(empty_heading(theme, self.empty_project.picker.clone()))
                    .child(div().w_full().child(self.composer.clone())),
            )
    }

    pub(super) fn floating_above_composer(
        &mut self,
        docked: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let docked = docked && !self.is_run_session();
        let tasks = (docked && self.reading != Reading::Loading)
            .then(|| self.render_tasks_pill(PillPlace::AboveComposer, window, cx))
            .flatten();
        let row = self.composer.update(cx, |composer, cx| {
            composer.float_above(docked);
            docked.then(|| composer.render_above(tasks, cx)).flatten()
        });
        self.floating_pad = px(if row.is_some() {
            crate::composer::FLOATING_ABOVE
        } else {
            0.
        });
        row.map(|row| {
            div()
                .debug_selector(|| FLOATING_ROW.to_owned())
                .absolute()
                .bottom(gpui::relative(1.))
                .left(px(COMPOSER_INSET))
                .right(px(COMPOSER_INSET))
                .pb(px(crate::composer::FLOATING_GAP))
                .flex()
                .flex_col()
                .child(row)
        })
    }

    fn render_tasks_pill(
        &self,
        place: PillPlace,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        pins_pill(&self.pins, place, self.feed_slot.bounds(), window, cx)
            .map(|pill| minicode_ui::orb::occluding(pill).into_any_element())
    }

    pub(super) fn render_feed(
        &mut self,
        theme: &Theme,
        look: &Rc<MarkdownLook>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (gpui::AnyElement, Vec<gpui::AnyElement>) {
        let (pill, jump) = self.render_reading_controls(theme, window, cx);
        let floating = self.floating_pad;
        let overview = self.render_overview_button(theme, cx);
        let tasks = self
            .is_run_session()
            .then(|| self.render_tasks_pill(PillPlace::TopControls, window, cx))
            .flatten();
        let bar = self.render_find_bar(theme, cx);
        let find = self.find.paint(theme, &self.find_query(cx));
        let shown_tasks = self.pins.read(cx).shown_tasks().map(str::to_owned);
        let layout = self.chat.layout;
        let anchor = (self.chat.anchor && self.anchor.on())
            .then(|| self.transcript.anchor_floor())
            .flatten()
            .map(|floor| (floor - floating).max(px(0.)));
        let now = cx.background_executor().now();
        let appear = minicode_ui::motion::still(cx).is_none();
        let viewport = self.transcript.feed().state().viewport_bounds();
        self.follow_selection_past_edge(viewport, cx);
        let measured = self
            .anchor
            .rise()
            .filter(|_| anchor.is_some())
            .and_then(|rise| self.transcript.prompt_row_top(&rise.prompt))
            .map(|top| rise_distance(viewport, top));
        self.anchor.measure(measured);
        let rise = self
            .anchor
            .rise()
            .filter(|_| {
                layout == TranscriptLayout::Chat
                    && self.chat.anchor
                    && minicode_ui::motion::still(cx).is_none()
            })
            .and_then(|rise| {
                rise_frame(now.saturating_duration_since(rise.started)).map(|frame| RisingPrompt {
                    prompt: rise.prompt.clone(),
                    frame,
                    from: rise.from.unwrap_or(
                        viewport.size.height * crate::transcript_prefs::PROMPT_RISE_FROM,
                    ),
                })
            });
        let settling = self.transcript.pending_moves(now);
        let reconnecting = matches!(
            self.machine.status(cx),
            Some(minicode_connection::link::MachineStatus::Reconnecting { .. })
        );
        let theme = *theme;
        let look = look.clone();
        let ticked_turn = std::cell::RefCell::new(
            None::<(
                usize,
                Option<Ticked<WorkStatus>>,
                Rc<HashMap<String, Ticked<WorkStatus>>>,
            )>,
        );
        let actions = self.reply_actions(cx);
        let body = div()
            .debug_selector(|| FEED.to_owned())
            .relative()
            .on_key_down(cx.listener(Self::scroll_key))
            .flex()
            .flex_1()
            .min_h_0()
            .child(self.feed_slot.probe())
            .child(
                list(
                    self.transcript.feed().state().clone(),
                    cx.processor(move |view, index, window, cx| {
                        #[cfg(all(test, target_os = "macos"))]
                        super::scroll_perf_tests::note_rendered_row(index);
                        if rise.is_some() || settling {
                            let _moving = minicode_ui::motion::request(
                                minicode_ui::motion::Rate::Smooth,
                                window,
                                cx,
                            );
                        }
                        let user_accent = cx
                            .try_global::<crate::settings::appearance::Preferences>()
                            .is_some_and(|prefs| prefs.tint().accent.is_some());
                        let (ticked, native_ticked) =
                            view.transcript
                                .turn_of_row(index)
                                .map(|turn| {
                                    let mut drawn = ticked_turn.borrow_mut();
                                    let known = drawn.as_ref().filter(|(at, ..)| *at == turn).map(
                                        |(_, ticked, native)| (ticked.clone(), native.clone()),
                                    );
                                    let ticked = known.unwrap_or_else(|| {
                                        (
                                            view.ticked(turn, window, cx),
                                            Rc::new(view.native_ticked(turn, window, cx)),
                                        )
                                    });
                                    *drawn = Some((turn, ticked.0.clone(), ticked.1.clone()));
                                    ticked
                                })
                                .unwrap_or_default();
                        let photos = files_look(&theme);
                        let tail = if index == view.transcript.tail_row() {
                            crate::transcript::TurnTail {
                                accessory: Some(crate::session_review::docked_slot([
                                    view.pins.clone().into_any_element(),
                                    view.review.clone().into_any_element(),
                                ])),
                                pending: view.pending_backend_messages(&theme, &look, window, cx),
                                footer: view
                                    .agent_request_cards(&theme, &look.mono_family)
                                    .into_iter()
                                    .collect(),
                                approvals: view.open_approvals(&theme, &look.mono_family),
                            }
                        } else {
                            crate::transcript::TurnTail::default()
                        };
                        view.transcript.render_row(
                            index,
                            &Paint {
                                live_height: live_window_height(window.viewport_size().height),
                                owner: cx.entity_id(),
                                now: cx.background_executor().now(),
                                theme: &theme,
                                look: &look,
                                actions: &actions,
                                clock: &view.clock,
                                ticked: ticked.as_ref(),
                                native_ticked: &native_ticked,
                                photos: &photos,
                                editing: view.composer.read(cx).is_editing(),
                                find: find.as_ref(),
                                layout,
                                anchor,
                                rise: rise.as_ref(),
                                user_accent,
                                reconnecting,
                                history: false,
                                appear,
                                shown_tasks: shown_tasks.as_deref(),
                            },
                            tail,
                        )
                    }),
                )
                .flex_1()
                .min_w_0()
                .h_full()
                .pt(px(CONTROLS_TOP) + crate::prompt_history::controls_height(window, cx))
                .pb(floating),
            )
            .child(self.transcript.feed().scrollbar())
            .children(jump.map(|jump| {
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom(px(CONTROLS_TOP) + floating)
                    .flex()
                    .justify_center()
                    .child(minicode_ui::orb::occluding(jump))
            }));
        let controls = div()
            .debug_selector(|| "transcript-top-controls".to_owned())
            .absolute()
            .top(px(CONTROLS_TOP))
            .right(px(CONTROLS_RIGHT))
            .flex()
            .items_center()
            .gap(px(CONTROLS_GAP))
            .children(pill.map(minicode_ui::orb::occluding))
            .children(tasks)
            .child(minicode_ui::orb::occluding(overview));
        let bar = bar.map(|bar| {
            div()
                .absolute()
                .top(px(CONTROLS_TOP))
                .right(px(CONTROLS_RIGHT))
                .child(minicode_ui::orb::occluding(bar))
                .into_any_element()
        });
        (
            body.into_any_element(),
            std::iter::once(controls.into_any_element())
                .chain(bar)
                .collect(),
        )
    }
}
