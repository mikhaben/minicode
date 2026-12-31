use super::*;
use minicode_ui::type_scale::TypeScaled;

#[allow(
    clippy::too_many_arguments,
    reason = "the reply row and its document context"
)]
pub(super) fn reply_row(
    id: &str,
    document: &Document,
    under_work: bool,
    marks: Option<FindMarks>,
    theme: &Theme,
    look: &Rc<MarkdownLook>,
    actions: &ReplyActions,
    root: (Option<&str>, Option<&str>),
    references: Rc<dyn minicode_ui::markdown::LinkReferences>,
    code_scrolls: CodeScrolls,
    focus: Option<Rc<Vec<minicode_ui::markdown::ChunkFocus>>>,
) -> impl IntoElement {
    let selector = format!("reply-{id}");
    div()
        .debug_selector(move || selector.clone())
        .w_full()
        .min_w_0()
        .px(px(REPLY_PAD_X))
        .pt(px(if under_work {
            REPLY_PAD_TOP_UNDER_WORK
        } else {
            REPLY_PAD_TOP
        }))
        .pb(px(REPLY_PAD_BOTTOM))
        .text_color(theme.text_secondary)
        .child(
            document_markdown(format!("reply-{id}"), document, marks, look, actions, root)
                .link_references(references)
                .code_scrolls(code_scrolls)
                .when_some(focus, Markdown::chunk_focus),
        )
}

pub(super) fn document_markdown(
    key: String,
    document: &Document,
    marks: Option<FindMarks>,
    look: &Rc<MarkdownLook>,
    actions: &ReplyActions,
    root: (Option<&str>, Option<&str>),
) -> Markdown {
    let copy = actions.copy.clone();
    let open = actions.open_path.clone();
    Markdown::new(
        SharedString::from(key.clone()),
        document.blocks().to_vec(),
        look.clone(),
    )
    .web_context_menu()
    .find(marks)
    .when_some(actions.image.clone(), |reply, image| {
        reply.on_image(move |inline, size| image(inline, size))
    })
    .when_some(actions.selection.clone(), |reply, selection| {
        reply.selectable(selection, key)
    })
    .on_copy(move |text, window, cx| copy(text, window, cx))
    .when_some(actions.path_menu.clone(), |reply, menu| {
        reply.on_path_menu(move |path, position, window, cx| menu(path, position, window, cx))
    })
    .when_some(actions.open_inline_path.clone(), |reply, open| {
        reply.on_inline_code_path(move |path, window, cx| open(path, window, cx))
    })
    .on_code_path(move |path, window, cx| open(path, window, cx))
    .link_root(root.0, root.1)
}

pub(super) struct Divider<'a> {
    pub(super) id: &'a str,
    pub(super) meta: &'a Interjection,
    pub(super) text: &'a str,
    pub(super) open: bool,
    pub(super) lines: Rc<Cell<usize>>,
}

pub(super) fn interjection_divider(
    divider: Divider,
    theme: &Theme,
    actions: &ReplyActions,
) -> AnyElement {
    let Divider {
        id,
        meta,
        text,
        open,
        lines,
    } = divider;
    let chrome = interjection_chrome(meta, theme);
    let rule = || {
        div()
            .h(px(1.))
            .min_w(px(DIVIDER_RULE_MIN))
            .flex_1()
            .bg(theme.fill_selected)
    };
    let selector = format!("interjection-{id}");
    let heading = div()
        .flex()
        .items_center()
        .gap(px(DIVIDER_GAP))
        .child(rule())
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(DIVIDER_LABEL_GAP))
                .px(px(DIVIDER_LABEL_PAD_X))
                .text_step(DIVIDER_LABEL_TEXT)
                .text_color(theme.text_tertiary)
                .child(chrome.label)
                .children(chrome.severity.map(|(words, tone)| {
                    div()
                        .text_step(DIVIDER_SEVERITY_TEXT)
                        .text_color(tone)
                        .child(words)
                })),
        )
        .child(rule());
    let body = (!text.is_empty()).then(|| {
        let measured = lines.clone();
        let wrapped = text.to_owned();
        let clamp = interjection_body(text, theme)
            .when(!open, |body| body.line_clamp(DIVIDER_CLAMP).text_ellipsis());
        let toggle = actions.toggle_row.clone();
        let row = id.to_owned();
        let more = (open || lines.get() > DIVIDER_CLAMP).then(|| {
            let selector = format!("interjection-{row}-more");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .mt(px(DIVIDER_MORE_TOP))
                .py(px(DIVIDER_MORE_PAD_Y))
                .text_step(DIVIDER_MORE_TEXT)
                .text_color(theme.text_tertiary)
                .hover(|style| style.text_color(theme.text))
                .named(Role::Button, if open { SHOW_LESS } else { SHOW_MORE })
                .aria_expanded(open)
                .cursor_pointer()
                .reachable(minicode_outline(theme))
                .on_click(move |_, window, cx| {
                    cx.stop_propagation();
                    toggle(&row, !open, window, cx);
                })
                .child(if open { SHOW_LESS } else { SHOW_MORE })
        });
        div()
            .mt(px(DIVIDER_BODY_TOP))
            .px(px(DIVIDER_BODY_PAD_X))
            .child(
                div()
                    .min_w_0()
                    .on_children_prepainted(count_lines(wrapped, INTERJECTION_TEXT.px(), measured))
                    .child(clamp),
            )
            .children(more)
    });
    div()
        .debug_selector(move || selector.clone())
        .px(px(DIVIDER_PAD))
        .py(px(DIVIDER_PAD))
        .child(heading)
        .children(body)
        .into_any_element()
}

const ROUNDED_WIDTH: Pixels = px(1.);

pub(super) fn count_lines(
    text: String,
    size: Pixels,
    lines: Rc<Cell<usize>>,
) -> impl Fn(Vec<gpui::Bounds<Pixels>>, &mut Window, &mut App) + 'static {
    move |bounds, window, _| {
        let Some(width) = bounds.first().map(|bounds| bounds.size.width) else {
            return;
        };
        let run = gpui::TextRun {
            len: text.len(),
            font: window.text_style().font(),
            color: gpui::black(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let counted = window
            .text_system()
            .shape_text(
                SharedString::from(text.clone()),
                size,
                &[run],
                Some(width + ROUNDED_WIDTH),
                None,
            )
            .map(|shaped| {
                shaped
                    .iter()
                    .map(|line| 1 + line.wrap_boundaries.len())
                    .sum::<usize>()
            })
            .unwrap_or(0);
        if lines.replace(counted) != counted {
            redraw_next_frame(window);
        }
    }
}

pub(super) fn conversation_line(
    selector: String,
    icon: Option<AnyElement>,
    text: String,
    theme: &Theme,
) -> impl IntoElement {
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .min_w_0()
        .max_w_full()
        .items_center()
        .justify_center()
        .gap(px(CONVERSATION_GAP))
        .px(px(CONVERSATION_PAD_X))
        .pt(px(CONVERSATION_PAD_TOP))
        .text_step(CONVERSATION_TEXT)
        .text_color(theme.text_tertiary)
        .children(icon)
        .child(div().min_w_0().truncate().child(text))
}

impl Transcript {
    pub(super) fn system_notice(
        &self,
        selector: String,
        system: &minicode_connection::minicode_protocol::sessions::SystemBlock,
        paint: &Paint,
    ) -> AnyElement {
        use super::status_card::{CARD_ICON, CardTone, StatusCard, card_body};
        let theme = paint.theme;
        let mono = paint.look.mono_family.clone();
        let Some(paths) = minicode_app_client::rules::session_turns::checkpoint_paths(system)
        else {
            return notice_row(selector, &system.text, theme, mono).into_any_element();
        };
        let key = format!("checkpoint-{}", system.id);
        let title = "Undo unavailable for some edits";
        let toggle = paint.actions.toggle_phase.clone();
        let open = self.phase_open.get(&key).copied().unwrap_or(false);
        let reason = div().child("Minicode couldn't verify which changes belonged to this turn. Review these files before reverting any edits.");
        StatusCard {
            selector: key.clone(),
            toggle: format!("checkpoint-toggle-{}", system.id),
            name: title.into(),
            tone: CardTone::Needs,
            mark: Icon::new(HugeIcon::AlertCircle, px(CARD_ICON), theme.needs).into_any_element(),
            title: title.into_any_element(),
            summary: None,
            body: card_body(
                &key,
                Some(reason.into_any_element()),
                open.then(|| (paths.to_owned(), mono)),
                None,
            ),
            open,
        }
        .draw(theme, move |open, window, cx| {
            toggle(&key, open, window, cx)
        })
        .into_any_element()
    }
}

fn notice_row(selector: String, text: &str, theme: &Theme, mono: SharedString) -> impl IntoElement {
    div()
        .debug_selector(move || selector.clone())
        .w_full()
        .min_w_0()
        .px(px(NOTICE_PAD_X))
        .py(px(NOTICE_PAD_Y))
        .font_family(mono)
        .text_step(NOTICE_TEXT)
        .line_height(px(NOTICE_LINE))
        .text_color(theme.text_tertiary)
        .child(SharedString::from(text.to_owned()))
}

pub(super) fn initial_thinking_row(theme: &Theme) -> impl IntoElement {
    div()
        .debug_selector(|| "initial-thinking".to_owned())
        .min_w_0()
        .px(px(REPLY_PAD_X))
        .pt(px(REPLY_PAD_TOP))
        .pb(px(REPLY_PAD_BOTTOM))
        .text_step(NO_REPLY_TEXT)
        .line_height(px(NO_REPLY_LINE))
        .text_color(theme.text_tertiary)
        .child(INITIAL_THINKING)
}

#[derive(Default)]
pub struct TurnTail {
    pub accessory: Option<AnyElement>,
    pub pending: Vec<AnyElement>,
    pub footer: Vec<AnyElement>,
    pub approvals: Vec<AnyElement>,
}

#[derive(Clone, Copy)]
pub struct Paint<'a> {
    pub live_height: Pixels,
    pub owner: gpui::EntityId,
    pub now: Instant,
    pub theme: &'a Theme,
    pub look: &'a Rc<MarkdownLook>,
    pub actions: &'a ReplyActions,
    pub clock: &'a Clock,
    pub ticked: Option<&'a Ticked<WorkStatus>>,
    pub native_ticked: &'a HashMap<String, Ticked<WorkStatus>>,
    pub photos: &'a FilesLook,
    pub editing: bool,
    pub find: Option<&'a FindPaint>,
    pub layout: TranscriptLayout,
    pub anchor: Option<Pixels>,
    pub rise: Option<&'a RisingPrompt>,
    pub user_accent: bool,
    pub reconnecting: bool,
    pub history: bool,
    pub appear: bool,
    pub shown_tasks: Option<&'a str>,
}

pub(super) fn work_status_of(
    turn: &AgentTurnView,
    waiting: Option<&BackgroundWork>,
    drawn: &Drawn,
) -> WorkStatus {
    let settled = turn.state != TurnViewState::Running;
    let question = matches!(turn.request, Some(TurnRequest::Question { .. }));
    let status = match (waiting, &drawn.settled_status) {
        (Some(work), _) => background_wait_status(work),
        (None, Some(status)) => status.clone(),
        (None, None) => turn_work_status(
            turn.work_blocks(),
            !settled,
            question,
            turn.background.as_ref(),
        ),
    };
    super::simple::live_status(turn, status)
}

pub(super) struct Drawn {
    pub(super) signature: u64,
    pub(super) items: Vec<TurnItem>,
    settled_status: Option<WorkStatus>,
}

impl Drawn {
    pub(super) fn of(turn: &AgentTurnView, signature: u64) -> Drawn {
        let settled = turn.state != TurnViewState::Running;
        let items = group_turn_items(&turn.blocks, settled);
        Drawn {
            signature,
            items: if turn.compact {
                compaction_turn_items(&items)
            } else {
                items
            },
            settled_status: (settled && !turn.continues)
                .then(|| turn_work_status(turn.work_blocks(), false, false, None)),
        }
    }
}

pub fn no_reply(turn: &AgentTurnView) -> Option<&'static str> {
    let settled = turn.state != TurnViewState::Running;
    let draft = turn.user.as_ref().is_some_and(|user| user.draft);
    let silent = turn
        .work_blocks()
        .iter()
        .all(|block| matches!(block.as_ref(), Block::User(_) | Block::Reasoning(_)));
    if !settled || turn.duration_ms.is_none() || turn.compact || draft || !silent {
        return None;
    }
    let not_sent = stopped_before_sending(turn.user.as_ref().and_then(|user| user.turn.as_ref()));
    Some(if not_sent {
        STOPPED_BEFORE_SENDING
    } else {
        ENDED_WITHOUT_REPLY
    })
}

fn metrics_badge(
    turn_id: &str,
    summary: TurnMetricsSummary,
    open: Option<&AnchorSlot>,
    theme: &Theme,
    actions: &ReplyActions,
) -> impl IntoElement {
    MetricsBadge {
        turn_id: turn_id.to_owned(),
        summary,
        open: open.cloned(),
        theme: *theme,
        hover: actions.hover_metrics.clone(),
    }
}

#[derive(gpui::IntoElement)]
struct MetricsBadge {
    turn_id: String,
    summary: TurnMetricsSummary,
    open: Option<AnchorSlot>,
    theme: Theme,
    hover: HoverMetricsAction,
}

impl gpui::RenderOnce for MetricsBadge {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        use minicode_ui::focus::{TracksButton, tab_stop};
        let Self {
            turn_id,
            summary,
            open,
            theme,
            hover,
        } = self;
        let theme = &theme;
        let focus = tab_stop(
            SharedString::from(format!("metrics-focus-{turn_id}")),
            window,
            cx,
        );
        let anchor = window
            .use_keyed_state(
                SharedString::from(format!("metrics-anchor-{turn_id}")),
                cx,
                |_, _| AnchorSlot::default(),
            )
            .read(cx)
            .clone();
        let open = open.or_else(|| focus.is_focused(window).then_some(anchor));
        let id = format!("turn-metrics-{turn_id}");
        let selector = id.clone();
        let group = SharedString::from(id.clone());
        let turn = turn_id.to_owned();
        let fill = theme.fill_hover;
        let ring = minicode_outline(theme);
        let spoken = [summary.headline.as_str(), summary.detail.as_str()]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(". ");
        let popover = open.as_ref().map(|anchor| {
            let selector = format!("turn-metrics-popover-{turn_id}");
            (
                anchor.probe(),
                minicode_ui::menu::picker::picker_popover(
                    SharedString::from(selector.clone()),
                    Anchor::Slot(anchor.clone()),
                )
                .options(PopoverOptions {
                    side: Side::Top,
                    align: Align::Start,
                    ..PopoverOptions::default()
                })
                .child(
                    minicode_ui::menu::picker::picker_card()
                        .debug_selector(move || selector.clone())
                        .whitespace_nowrap()
                        .child(
                            div()
                                .text_step(METRICS_HEADLINE)
                                .line_height(px(METRICS_LINE))
                                .text_color(theme.text)
                                .child(summary.headline),
                        )
                        .when(!summary.detail.is_empty(), |content| {
                            content.child(
                                div()
                                    .text_step(METRICS_DETAIL)
                                    .line_height(px(METRICS_LINE))
                                    .text_color(theme.text_tertiary)
                                    .child(summary.detail),
                            )
                        }),
                ),
            )
        });
        let (probe, popover) = popover.unzip();
        div()
            .id(SharedString::from(id))
            .debug_selector(move || selector.clone())
            .group(group.clone())
            .relative()
            .flex_shrink_0()
            .ml(px(METRICS_INSET))
            .p(px(FOOT_BUTTON_PAD))
            .rounded(RADIUS_DESKTOP.sm)
            .hover(move |style| style.bg(fill))
            .named(Role::Image, format!("Turn metrics: {spoken}"))
            .track_button(&focus)
            .focus_visible(move |style| style.outline(ring.width, ring.offset, ring.color))
            .on_hover(move |hovered, window, cx| hover(&turn, *hovered, window, cx))
            .child(
                Icon::new(
                    HugeIcon::ChartBreakoutSquare,
                    px(FOOT_ICON),
                    theme.text_faint,
                )
                .group_hover_color(group, theme.text_secondary),
            )
            .children(probe)
            .children(popover)
    }
}

fn foot_dot(selector: String, theme: &Theme) -> impl IntoElement {
    div()
        .debug_selector(move || selector)
        .flex_shrink_0()
        .size(px(FOOT_DOT))
        .rounded_full()
        .bg(theme.text_faint)
}

#[allow(
    clippy::too_many_arguments,
    reason = "the footer row and how the feed draws it"
)]
pub(super) fn foot_row(
    turn_id: &str,
    foot: TurnFoot,
    copied: bool,
    note: Option<AnyElement>,
    metrics_open: Option<&AnchorSlot>,
    look: simple::FootLook,
    theme: &Theme,
    actions: &ReplyActions,
) -> impl IntoElement {
    let simple::FootLook { orb, history } = look;
    let (gap, text) = (SIMPLE_FOOT_GAP, SIMPLE_FOOT_TEXT);
    let selector = format!("turn-foot-{turn_id}");
    let badge = foot
        .metrics
        .map(|summary| metrics_badge(turn_id, summary, metrics_open, theme, actions));
    let tool = match foot.copy {
        Some(text) => {
            let copy = actions.copy_turn.clone();
            let id = turn_id.to_owned();
            let button_selector = format!("turn-copy-{turn_id}");
            let group = SharedString::from(button_selector.clone());
            let hover = theme.fill_hover;
            Some(
                div()
                    .id(SharedString::from(button_selector.clone()))
                    .debug_selector(move || button_selector.clone())
                    .group(group.clone())
                    .ml(px(-FOOT_BUTTON_PAD))
                    .p(px(FOOT_BUTTON_PAD))
                    .rounded(RADIUS_DESKTOP.sm)
                    .hover(move |style| style.bg(hover))
                    .named(
                        Role::Button,
                        if copied { "Copied" } else { "Copy response" },
                    )
                    .tooltip(tooltip(if copied { "Copied" } else { "Copy response" }))
                    .cursor_pointer()
                    .reachable(minicode_outline(theme))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        copy(&id, &text, &[], window, cx);
                    })
                    .child(
                        Icon::new(
                            if copied {
                                HugeIcon::Check
                            } else {
                                HugeIcon::Copy
                            },
                            px(FOOT_ICON),
                            theme.text_faint,
                        )
                        .group_hover_color(group, theme.text_secondary),
                    )
                    .into_any_element(),
            )
        }
        None => None,
    };
    let tools = (tool.is_some() || note.is_some() || badge.is_some()).then(|| {
        div()
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(FOOT_TOOLS_GAP))
            .children(tool)
            .children(note)
            .children(badge)
    });
    let dot = |name: &str| foot_dot(format!("turn-dot-{name}-{turn_id}"), theme);
    let worked = simple::WorkedFor {
        turn_id: turn_id.to_owned(),
        worked: foot.worked,
        history,
        theme: *theme,
    }
    .into_any_element();
    let finished = foot.finished.map(|finished| {
        let selector = format!("turn-time-{turn_id}");
        div()
            .debug_selector(move || selector)
            .flex_shrink_0()
            .child(finished)
    });
    let lead_dot = tools.is_some();
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .w_full()
        .min_w_0()
        .items_center()
        .gap(px(gap))
        .overflow_hidden()
        .px(px(FOOT_PAD_X))
        .pt(px(FOOT_PAD_TOP))
        .pb(px(FOOT_PAD_BOTTOM))
        .min_h(px(FOOT_PAD_TOP + simple::FEED_ORB + FOOT_PAD_BOTTOM))
        .text_step(text)
        .line_height(px(FOOT_LINE))
        .text_color(theme.text_faint)
        .children(orb.map(|orb| div().flex_none().mr(px(simple::ORB_GAP - gap)).child(orb)))
        .children(tools)
        .when(lead_dot, |row| row.child(dot("worked")))
        .child(worked)
        .when_some(finished, |row, finished| {
            row.child(dot("time")).child(finished)
        })
}

pub(super) fn resume(
    turn: &AgentTurnView,
    line: &str,
    last: bool,
    actions: &ReplyActions,
) -> Option<(ContinueAction, Option<UserMessage>)> {
    let action = actions.continue_turn.clone().filter(|_| last)?;
    Some((
        action,
        turn.user.clone().filter(|_| line == STOPPED_BEFORE_SENDING),
    ))
}

pub(super) fn continue_button(
    turn_id: &str,
    action: ContinueAction,
    unsent: Option<UserMessage>,
    theme: &Theme,
) -> impl IntoElement {
    let label = if unsent.is_some() {
        "Resend"
    } else {
        "Continue"
    };
    card_button(
        format!("continue-{turn_id}"),
        label,
        HugeIcon::CornerDownRight,
        theme,
        move |window, cx| action(unsent.as_deref(), window, cx),
    )
}

pub(super) fn card_button(
    selector: String,
    label: &'static str,
    icon: HugeIcon,
    theme: &Theme,
    run: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let group = SharedString::from(selector.clone());
    let (selected, text) = (theme.fill_selected, theme.text);
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .group(group.clone())
        .named(Role::Button, label)
        .reachable(minicode_outline(theme))
        .cursor_pointer()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(CONTINUE_GAP))
        .h(px(CONTINUE_HEIGHT))
        .px(px(CONTINUE_PAD_X))
        .rounded(RADIUS_DESKTOP.sm)
        .bg(theme.fill_hover)
        .text_step(CONTINUE_TEXT)
        .text_color(theme.text_secondary)
        .hover(move |style| style.bg(selected).text_color(text))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            run(window, cx);
        })
        .child(
            Icon::new(icon, px(NO_REPLY_ICON), theme.text_secondary)
                .group_hover_color(group, theme.text),
        )
        .child(label)
}

pub(super) fn no_reply_line(
    turn_id: &str,
    line: &'static str,
    resume: Option<(ContinueAction, Option<UserMessage>)>,
    theme: &Theme,
) -> impl IntoElement {
    let button = resume.map(|(action, unsent)| continue_button(turn_id, action, unsent, theme));
    let selector = format!("no-reply-{turn_id}");
    div()
        .debug_selector(move || selector.clone())
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(NO_REPLY_GAP))
        .px(px(NOTICE_PAD_X))
        .py(px(NO_REPLY_PAD_Y))
        .text_step(NO_REPLY_TEXT)
        .line_height(px(NO_REPLY_LINE))
        .text_color(theme.text_tertiary)
        .child(Icon::new(
            HugeIcon::CircleDashed,
            px(NO_REPLY_ICON),
            theme.text_tertiary,
        ))
        .child(div().min_w_0().child(line))
        .children(button)
}
