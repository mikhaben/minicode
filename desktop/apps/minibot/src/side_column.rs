use gpui::{
    AnyElement, App, AppContext, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, prelude::*, px, relative,
};
use minibot_native::pressable::Pressable;
use minicode_minibot_logic::rules::agent_reports::session_tone;
use minicode_minibot_logic::rules::subagents::agent_mascot;
use minicode_theme::MiniTokens;
use minicode_ui::{Icon, LucideIcon};

use minibot_native::background::BackgroundStops;
use minibot_native::side_chats::SideKey;

use crate::app::{card_ring, glass_pill, preview_tag};
use crate::card_stage;
use crate::cards::{CardKind, Cards};
use crate::chat_head::{HeadStatus, head_status, status_line};
use crate::composer::{Composer, DraftStore};
use crate::conversation::Conversation;
use crate::live::{Live, Status};
use crate::mascot;
use crate::side_data::SideData;
use crate::subagent_panel::Subagents;
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_13, PX_14, PX_15, TextStep, TypeScaled};

const PILL_HEIGHT: f32 = 48.;
const PILL_LEAD: f32 = 32.;
const PILL_INSET: f32 = (PILL_HEIGHT - PILL_LEAD) / 2.;
const PILL_PAD: f32 = 16.;
const PILL_GAP: f32 = 8.;
const TAB_MIN: f32 = 112.;
const TAB_MAX: f32 = 240.;
const TAB_ICON_BOX: f32 = 34.;
const TAB_ICON: f32 = 20.;
const TAB_TITLE: TextStep = PX_15;
const TAB_TITLE_LINE: f32 = 1.2;
const TAB_TITLE_TRACK_EM: f32 = -0.01;
const TAB_CLOSE: f32 = 26.;
const TAB_CLOSE_ICON: f32 = 14.;
const HEAD_MIN: f32 = 64.;
const HEAD_TITLE: TextStep = PX_14;
const HEAD_ICON: f32 = 16.;
const ROUND: f32 = 40.;
const ROUND_ICON: f32 = 18.;
pub const BODY_PAD_X: f32 = 16.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SideView {
    Card(CardKind),
    Session(String),
}

impl SideKey for SideView {
    fn key(&self) -> String {
        match self {
            SideView::Card(kind) => format!("card:{}", kind.id()),
            SideView::Session(session_id) => format!("session:{session_id}"),
        }
    }
}

pub type Sides = minibot_native::side_chats::Sides<SideView>;

pub struct MiniTab {
    pub lead: AnyElement,
    pub title: SharedString,
    pub status: Option<HeadStatus>,
}

pub struct TabHead {
    pub key: String,
    pub lead: AnyElement,
    pub title: SharedString,
    pub status: Option<HeadStatus>,
}

pub fn tab_bar(
    t: &MiniTokens,
    mini: MiniTab,
    heads: Vec<TabHead>,
    active: Option<String>,
    select: impl Fn(Option<String>, &mut Window, &mut App) + Clone + 'static,
    close: impl Fn(String, &mut Window, &mut App) + Clone + 'static,
) -> impl IntoElement {
    let home = {
        let select = select.clone();
        tab(
            t,
            "tab-mini".into(),
            mini.lead,
            mini.title,
            mini.status,
            active.is_none(),
            move |window, cx| select(None, window, cx),
            None,
        )
    };
    div()
        .flex()
        .flex_1()
        .items_center()
        .gap(px(PILL_GAP))
        .min_w_0()
        .child(home)
        .children(heads.into_iter().map(|head| {
            let on = active.as_deref() == Some(head.key.as_str());
            let select = select.clone();
            let close = close.clone();
            let picked = head.key.clone();
            let closed = head.key.clone();
            tab(
                t,
                SharedString::from(format!("tab-{}", head.key)),
                head.lead,
                head.title,
                head.status,
                on,
                move |window, cx| select(Some(picked.clone()), window, cx),
                Some(Box::new(move |window: &mut Window, cx: &mut App| {
                    close(closed.clone(), window, cx)
                })),
            )
        }))
}

pub fn card_lead(t: &MiniTokens, kind: CardKind) -> AnyElement {
    div()
        .size(px(TAB_ICON_BOX))
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(kind.icon(), px(TAB_ICON), t.ink))
        .into_any_element()
}

type Closer = Box<dyn Fn(&mut Window, &mut App)>;

#[allow(
    clippy::too_many_arguments,
    reason = "one tab pill and its two actions"
)]
fn tab(
    t: &MiniTokens,
    id: SharedString,
    lead: AnyElement,
    title: SharedString,
    status: Option<HeadStatus>,
    on: bool,
    select: impl Fn(&mut Window, &mut App) + 'static,
    close: Option<Closer>,
) -> impl IntoElement {
    let closable = close.is_some();
    let ink = if on { t.ink } else { t.ink2 };
    let group = SharedString::from(format!("{id}-group"));
    let pill = glass_pill(t, px(PILL_HEIGHT))
        .id(id.clone())
        .group(group.clone())
        .debug_selector({
            let id = id.clone();
            move || id.to_string()
        })
        .min_w(px(TAB_MIN))
        .max_w(px(TAB_MAX))
        .when(closable, |pill| pill.flex_initial())
        .when(!closable, |pill| pill.flex_none())
        .when(on, |pill| pill.bg(t.sunk2).shadow(t.glass_ring_on.clone()))
        .when(!on, |pill| pill.hover(|pill| pill.bg(t.glass_pill_hover)))
        .text_color(ink);
    let go = div()
        .id(SharedString::from(format!("{id}-go")))
        .pressable(t)
        .named(Role::Tab, title.clone())
        .flex()
        .flex_1()
        .items_center()
        .gap(px(PILL_GAP))
        .min_w_0()
        .h_full()
        .pl(px(PILL_INSET))
        .pr(px(if on && closable {
            PILL_INSET + TAB_CLOSE + PILL_GAP
        } else {
            PILL_PAD
        }))
        .cursor_pointer()
        .on_click(move |_, window, cx| select(window, cx))
        .child(div().flex_none().child(lead))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(
                    div()
                        .text_step(TAB_TITLE)
                        .line_height(relative(TAB_TITLE_LINE))
                        .letter_spacing(px(TAB_TITLE.size() * TAB_TITLE_TRACK_EM))
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(title.clone()),
                )
                .children(status.map(|status| {
                    status_line(t, &status, &id).when(!on, |line| line.text_color(t.ink3))
                })),
        );
    pill.child(go).children(close.map(|close| {
        div()
            .id(SharedString::from(format!("{id}-close")))
            .debug_selector({
                let id = id.clone();
                move || format!("{id}-close")
            })
            .pressable(t)
            .named(Role::Button, SharedString::from(format!("Close {title}")))
            .absolute()
            .top(px((PILL_HEIGHT - TAB_CLOSE) / 2.))
            .right(px(PILL_INSET))
            .size(px(TAB_CLOSE))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .when(!on, |button| {
                button
                    .invisible()
                    .group_hover(group.clone(), |button| button.visible())
            })
            .hover(|button| button.bg(t.tint_light))
            .cursor_pointer()
            .on_click(move |_, window, cx| close(window, cx))
            .child(Icon::new(LucideIcon::X, px(TAB_CLOSE_ICON), t.ink3))
    }))
}

pub fn card_column(
    t: &MiniTokens,
    cards: &Cards,
    preview: Option<String>,
    kind: CardKind,
    body_width: Pixels,
    close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let title = kind.title();
    div()
        .id(SharedString::from(format!("card-col-{}", kind.id())))
        .relative()
        .children(minicode_ui::locator::surface(cx, "card-column", "Card"))
        .debug_selector(move || format!("card-col-{}", kind.id()))
        .named(Role::Region, SharedString::from(format!("{title} preview")))
        .size_full()
        .flex()
        .flex_col()
        .rounded(t.r_xl)
        .bg(t.side)
        .shadow(vec![card_ring(t)])
        .overflow_hidden()
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .min_h(px(HEAD_MIN))
                .pt(px(12.))
                .pr(px(16.))
                .pb(px(8.))
                .pl(px(24.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(t.ink2)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_step(HEAD_TITLE)
                        .child(Icon::new(kind.icon(), px(HEAD_ICON), t.ink2))
                        .child(title),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .id("card-col-close")
                        .debug_selector(|| "card-col-close".to_owned())
                        .pressable(t)
                        .named(Role::Button, SharedString::from(format!("Close {title}")))
                        .size(px(ROUND))
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .rounded_full()
                        .bg(t.sunk)
                        .cursor_pointer()
                        .on_click(move |_, window, cx| close(window, cx))
                        .child(Icon::new(LucideIcon::X, px(ROUND_ICON), t.ink)),
                ),
        )
        .child(
            div()
                .id("card-col-body")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pt(px(4.))
                .px(px(BODY_PAD_X))
                .pb(px(16.))
                .children(preview.map(|label| div().flex().child(preview_tag(t, label))))
                .child(card_stage::stage(t, &cards.stage, kind, body_width)),
        )
}

const STRIP_WIDTH: f32 = 64.;
const STRIP_TOP: f32 = 12. + PILL_HEIGHT + 12.;
const STRIP_GAP: f32 = 16.;
const STRIP_FACE: f32 = 36.;
const SIDE_FACE: f32 = 30.;
const HEADER_INSET: f32 = 12.;
const DOCK_INSET: f32 = 16.;
const UNTITLED: &str = "Conversation";
const REMOVED: &str = "Conversation removed";
const REMOVED_REASON: &str = "not_found";

fn chat_title(live: &Live) -> String {
    if live.ended.as_deref() == Some(REMOVED_REASON) {
        return REMOVED.into();
    }
    live.home
        .as_ref()
        .map(|session| session.session.title.trim().to_owned())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| UNTITLED.to_owned())
}
const STOP: &str = "Stop";
const STOP_TEXT: TextStep = PX_13;
const DISABLED_OPACITY: f32 = 0.4;

pub struct SideChat {
    pub session_id: String,
    pub live: Entity<Live>,
    pub conversation: Entity<Conversation>,
    pub composer: Entity<Composer>,
    pub stops: Option<Entity<BackgroundStops>>,
    pub subagents: Entity<Subagents>,
    pub focus: FocusHandle,
    _stops_feed: Option<Subscription>,
    pub(crate) _subagents_watch: Option<Subscription>,
}

impl SideChat {
    pub fn open(
        home: &Entity<Live>,
        side_data: &Entity<SideData>,
        drafts: &Entity<DraftStore>,
        session_id: String,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<SideChat> {
        let (machines, id) = home.read(cx).machine()?;
        let followed = session_id.clone();
        let live = drafts
            .read(cx)
            .side_live(&id, &session_id)
            .unwrap_or_else(|| cx.new(|cx| Live::following(machines, id, followed, cx)));
        let conversation = cx.new(|cx| Conversation::new(live.clone(), None, cx));
        let composer = cx.new(|cx| Composer::new(live.clone(), drafts.clone(), window, cx));
        let stops = live
            .read(cx)
            .settings_connection()
            .map(|(machines, machine)| {
                let session_id = session_id.clone();
                cx.new(|cx| BackgroundStops::connected(machines, machine, session_id, cx))
            });
        let stops_feed = stops.clone().map(|stops| {
            cx.observe(&live, move |live, cx| {
                let (home, open) = {
                    let live = live.read(cx);
                    (
                        live.home.clone(),
                        matches!(live.status, Status::Open { .. }),
                    )
                };
                stops.update(cx, |stops, cx| {
                    stops.session(home.as_ref());
                    stops.machine(open);
                    cx.notify();
                });
            })
        });
        composer.update(cx, |composer, cx| composer.set_stops(stops.clone(), cx));
        let subagents =
            cx.new(|cx| Subagents::new(live.clone(), side_data.clone(), conversation.clone(), cx));
        Some(SideChat {
            session_id,
            live,
            conversation,
            composer,
            stops,
            subagents,
            focus: cx.focus_handle(),
            _stops_feed: stops_feed,
            _subagents_watch: None,
        })
    }

    pub fn title(&self, cx: &App) -> SharedString {
        chat_title(self.live.read(cx)).into()
    }

    fn subagents_button(&self, key: &str, t: &MiniTokens, cx: &App) -> Option<AnyElement> {
        let subagents = self.subagents.read(cx);
        let panel = subagents.panel(cx)?;
        let entity = self.subagents.clone();
        crate::subagent_panel::header_button(
            SharedString::from(format!("{key}-subagents")),
            t,
            &panel,
            subagents.is_open(),
            move |_, cx| entity.update(cx, |subagents, cx| subagents.toggle(cx)),
        )
    }

    pub fn status(&self, rows: &[HostSessionSummary], cx: &App) -> HeadStatus {
        let row = rows.iter().find(|row| row.id == self.session_id);
        head_status(self.live.read(cx), row, self.conversation.read(cx).turns())
    }

    pub fn face(&self, size: f32, t: &MiniTokens, cx: &App) -> AnyElement {
        let child = self
            .live
            .read(cx)
            .home
            .as_ref()
            .is_some_and(|home| home.session.parent_session_id.is_some());
        if child {
            child_face(&self.session_id, size, t)
        } else {
            session_face(&self.session_id, size, t)
        }
    }

    pub fn head(&self, t: &MiniTokens, rows: &[HostSessionSummary], cx: &App) -> TabHead {
        TabHead {
            key: SideView::Session(self.session_id.clone()).key(),
            lead: session_face(&self.session_id, SIDE_FACE, t),
            title: self.title(cx),
            status: Some(self.status(rows, cx)),
        }
    }
}

pub fn session_face(session_id: &str, size: f32, t: &MiniTokens) -> AnyElement {
    mascot::task_face(session_tone(session_id), px(size), t).into_any_element()
}

fn child_face(session_id: &str, size: f32, t: &MiniTokens) -> AnyElement {
    let mascot = agent_mascot(session_id, None);
    mascot::face(
        mascot::shape(Some(mascot.shape)),
        minicode_theme::face_color(mascot.color),
        px(size),
        t,
    )
    .into_any_element()
}

pub fn session_column(
    t: &MiniTokens,
    chat: &SideChat,
    rows: &[HostSessionSummary],
    feed: f32,
    tabbed: bool,
    close: impl Fn(&mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let title = chat.title(cx);
    let key = SideView::Session(chat.session_id.clone()).key();
    let live = chat.live.read(cx);
    let available = matches!(live.status, Status::Open { .. });
    let archived = live.home.as_ref().is_some_and(|home| home.archived);
    let read_only = live
        .home
        .as_ref()
        .is_some_and(|home| home.session.parent_session_id.is_some());
    let waiting = chat
        .stops
        .as_ref()
        .is_some_and(|stops| stops.read(cx).waiting());
    let blocked = chat
        .stops
        .as_ref()
        .is_some_and(|stops| stops.read(cx).blocked());
    let stoppable = read_only && (live.active_run().is_some() || waiting);
    let stop_enabled = available && !(waiting && blocked);
    let archivable = live.home.is_some() && !archived;
    let actions: Vec<AnyElement> = [
        chat.subagents_button(&key, t, cx),
        archivable.then(|| {
            let conversation = chat.conversation.clone();
            glass_pill(t, px(PILL_HEIGHT))
                .id(SharedString::from(format!("{key}-archive")))
                .debug_selector({
                    let key = key.clone();
                    move || format!("{key}-archive")
                })
                .named(Role::Button, "Archive conversation")
                .w(px(PILL_HEIGHT))
                .justify_center()
                .when(!available, |pill| pill.opacity(DISABLED_OPACITY))
                .when(available, |pill| {
                    pill.cursor_pointer()
                        .pressable(t)
                        .hover(|pill| pill.bg(t.glass_pill_hover))
                        .on_click(move |_, window, cx| {
                            conversation
                                .update(cx, |conversation, cx| conversation.ask_archive(window, cx))
                        })
                })
                .child(Icon::new(LucideIcon::Archive, px(ROUND_ICON), t.ink))
                .into_any_element()
        }),
        stoppable.then(|| {
            let live = chat.live.clone();
            let stops = chat.stops.clone();
            glass_pill(t, px(PILL_HEIGHT))
                .id(SharedString::from(format!("{key}-stop")))
                .debug_selector({
                    let key = key.clone();
                    move || format!("{key}-stop")
                })
                .named(Role::Button, STOP)
                .px(px(PILL_PAD))
                .text_step(STOP_TEXT)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.ink)
                .when(!stop_enabled, |pill| pill.opacity(DISABLED_OPACITY))
                .when(stop_enabled, |pill| {
                    pill.cursor_pointer()
                        .pressable(t)
                        .hover(|pill| pill.bg(t.glass_pill_hover))
                        .on_click(move |_, _, cx| match &stops {
                            Some(stops) if waiting => stops.update(cx, |stops, cx| stops.ask(cx)),
                            _ => live.update(cx, |live, cx| live.stop(cx)),
                        })
                })
                .child(STOP)
                .into_any_element()
        }),
    ]
    .into_iter()
    .flatten()
    .collect();
    let jump =
        crate::conversation::jump_to_latest(&chat.conversation, &format!("{key}-jump"), t, cx)
            .map(|jump| div().flex().justify_end().child(jump));
    let (header_actions, tab_actions) = if tabbed {
        (Vec::new(), actions)
    } else {
        (actions, Vec::new())
    };
    let header = div()
        .absolute()
        .top(px(HEADER_INSET))
        .left(px(HEADER_INSET))
        .right(px(HEADER_INSET))
        .flex()
        .items_center()
        .gap(px(PILL_GAP))
        .child(
            glass_pill(t, px(PILL_HEIGHT))
                .flex_initial()
                .min_w_0()
                .overflow_hidden()
                .gap(px(PILL_GAP))
                .pl(px((PILL_HEIGHT - SIDE_FACE) / 2.))
                .pr(px(PILL_PAD))
                .child(div().flex_none().child(chat.face(SIDE_FACE, t, cx)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(
                            div()
                                .text_step(TAB_TITLE)
                                .line_height(relative(TAB_TITLE_LINE))
                                .letter_spacing(px(TAB_TITLE.size() * TAB_TITLE_TRACK_EM))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(t.ink)
                                .truncate()
                                .child(title.clone()),
                        )
                        .child(status_line(t, &chat.status(rows, cx), &key)),
                ),
        )
        .child(div().flex_1())
        .children(header_actions)
        .child(
            glass_pill(t, px(PILL_HEIGHT))
                .id(SharedString::from(format!("{key}-close")))
                .debug_selector({
                    let key = key.clone();
                    move || format!("{key}-close")
                })
                .pressable(t)
                .named(Role::Button, "Close conversation")
                .w(px(PILL_HEIGHT))
                .justify_center()
                .cursor_pointer()
                .hover(|pill| pill.bg(t.glass_pill_hover))
                .on_click(move |_, window, cx| close(window, cx))
                .child(Icon::new(LucideIcon::X, px(ROUND_ICON), t.ink)),
        );
    div()
        .id(SharedString::from(format!("{key}-column")))
        .children(minicode_ui::locator::surface(
            cx,
            "session-column",
            "Side conversation",
        ))
        .children(
            read_only
                .then(|| {
                    minicode_ui::locator::surface(cx, "session-readonly", "Read-only conversation")
                })
                .flatten(),
        )
        .debug_selector(move || format!("{key}-column"))
        .track_focus(&chat.focus)
        .named(
            Role::Region,
            SharedString::from(format!("Side conversation {title}")),
        )
        .relative()
        .size_full()
        .when(!tabbed, |column| {
            column.rounded(t.r_xl).bg(t.side).shadow(vec![card_ring(t)])
        })
        .overflow_hidden()
        .child(
            div()
                .absolute()
                .inset_0()
                .child(crate::conversation::pane(&chat.conversation)),
        )
        .when(!tabbed, |column| column.child(header))
        .when(!tab_actions.is_empty(), |column| {
            column.child(
                div()
                    .absolute()
                    .top(px(HEADER_INSET))
                    .right(px(HEADER_INSET))
                    .flex()
                    .gap(px(PILL_GAP))
                    .children(tab_actions),
            )
        })
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(DOCK_INSET))
                .flex()
                .justify_center()
                .when(!read_only, |dock| {
                    dock.child(chat.composer.read(cx).lane().probe())
                })
                .child(
                    div()
                        .w_full()
                        .max_w(px(feed))
                        .px(px(DOCK_INSET))
                        .flex()
                        .flex_col()
                        .gap(px(PILL_GAP))
                        .children(jump)
                        .children(chat.stops.clone())
                        .when(!read_only, |dock| dock.child(chat.composer.clone())),
                ),
        )
        .when(!read_only, |column| {
            column.child(crate::composer::drop_target(
                &chat.composer,
                px(HEADER_INSET + PILL_HEIGHT),
                cx,
            ))
        })
}

pub fn strip(
    t: &MiniTokens,
    key: &str,
    label: SharedString,
    lead: AnyElement,
    status: Option<HeadStatus>,
    open: impl Fn(&mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = SharedString::from(format!("{key}-strip"));
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .pressable(t)
        .named(Role::Button, SharedString::from(format!("Open {label}")))
        .flex()
        .flex_none()
        .flex_col()
        .items_center()
        .gap(px(STRIP_GAP))
        .w(px(STRIP_WIDTH))
        .h_full()
        .pt(px(STRIP_TOP))
        .pb(px(STRIP_GAP))
        .rounded(t.r_xl)
        .bg(t.side)
        .shadow(vec![card_ring(t)])
        .cursor_pointer()
        .hover(|strip| strip.bg(t.raised))
        .on_click(move |_, window, cx| open(window, cx))
        .child(lead)
        .child(
            div()
                .debug_selector({
                    let key = key.to_owned();
                    move || format!("{key}-strip-title")
                })
                .w_full()
                .px(px(8.))
                .text_step(PX_13)
                .text_color(t.ink2)
                .child(label),
        )
        .child(div().flex_1())
        .children(status.map(|status| {
            div()
                .debug_selector({
                    let key = key.to_owned();
                    move || format!("{key}-strip-status")
                })
                .w_full()
                .px(px(4.))
                .child(status_line(t, &status, key))
        }))
}

pub fn strip_face(session_id: &str, t: &MiniTokens) -> AnyElement {
    session_face(session_id, STRIP_FACE, t)
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext, TestAppContext};

    const COLUMN_FEED: f32 = 720.;
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_client::ClientOptions;
    use minicode_connection::minicode_protocol::ClientKind;

    use crate::live::Live;

    #[gpui::test]
    fn a_side_chat_the_machine_removed_is_titled_conversation_removed(cx: &mut TestAppContext) {
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let live = cx.new(|cx| Live::new(None, runtime.handle(), cx));
        cx.read(|cx| assert_eq!(super::chat_title(live.read(cx)), "Conversation"));
        live.update(cx, |live, _| {
            live.ended = Some("environment_offline".into())
        });
        cx.read(|cx| assert_eq!(super::chat_title(live.read(cx)), "Conversation"));
        live.update(cx, |live, _| live.ended = Some("not_found".into()));
        cx.read(|cx| assert_eq!(super::chat_title(live.read(cx)), "Conversation removed"));
    }

    #[gpui::test]
    fn a_side_chat_follows_its_own_session_and_the_home_still_reads_its_profile(
        cx: &mut TestAppContext,
    ) {
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let handle = runtime.handle().clone();
        let options = ClientOptions {
            device: None,
            version: None,
            stamp: None,
            id: "minibot-native-test".into(),
            kind: ClientKind::Desktop,
            name: "Mini".into(),
            app: None,
            grant: None,
            features: Vec::new(),
            observer: None,
        };
        let machines = cx.new(|_| Machines::new(handle.clone(), options));
        let side =
            cx.new(|cx| Live::following(machines.clone(), MachineId::local(), "side-1".into(), cx));
        side.read_with(cx, |live, _| {
            assert_eq!(live.home_id(), Some("side-1"));
            assert_eq!(live.machine().map(|(_, id)| id), Some(MachineId::local()));
        });
        let home = cx.new(|cx| Live::new(None, &handle, cx));
        home.read_with(cx, |live, _| {
            assert_eq!(live.home_id(), None, "no profile, no home");
            assert!(live.machine().is_none());
        });
    }

    struct Host {
        chat: super::SideChat,
    }

    impl gpui::Render for Host {
        fn render(
            &mut self,
            _: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            use gpui::{ParentElement, Styled};
            let t = minicode_ui::minibot_tokens(cx).clone();
            gpui::div()
                .w(gpui::px(480.))
                .h(gpui::px(640.))
                .child(super::session_column(
                    &t,
                    &self.chat,
                    &[],
                    COLUMN_FEED,
                    false,
                    |_, _| {},
                    cx,
                ))
        }
    }

    fn side(
        cx: &mut TestAppContext,
        child: bool,
        busy: bool,
    ) -> (gpui::Entity<Live>, &mut gpui::VisualTestContext) {
        side_with(cx, child, busy, false, false)
    }

    fn side_with(
        cx: &mut TestAppContext,
        child: bool,
        busy: bool,
        background: bool,
        archived: bool,
    ) -> (gpui::Entity<Live>, &mut gpui::VisualTestContext) {
        cx.update(|cx| {
            minicode_ui::field::bind_keys(cx);
            crate::app::apply_theme(minicode_theme::MiniMode::Night, cx);
        });
        let runtime = minicode_connection::runtime().expect("the connection runtime");
        let handle = runtime.handle().clone();
        let live = cx.new(|cx| Live::new(None, &handle, cx));
        let session = serde_json::json!({
            "projectId": "p1", "app": "minibot", "revision": 1, "archived": archived,
            "status": if busy { "running" } else { "idle" },
            "createdAt": 1, "updatedAt": 3, "runId": if busy { Some("run-1") } else { None },
            "session": {
                "id": "side-1", "harness": "claude", "model": "claude:opus", "modelSettings": {},
                "runtimeMode": "supervised", "title": "Side", "cwd": "/p", "busy": busy,
                "parentSessionId": if child { Some("home-1") } else { None },
                "backgroundTasks": if background { vec!["pnpm dev"] } else { Vec::new() },
                "blocks": [
                    {"role": "user", "id": "u1", "text": "go",
                        "turn": {"runId": "run-1", "state": if busy { "running" } else { "settled" }}},
                ],
            },
        });
        let session: minicode_connection::minicode_protocol::sessions::HostSession =
            serde_json::from_value(session).expect("a host session");
        live.update(cx, |live, _| {
            live.status = crate::live::Status::Open {
                generation: 1,
                environment: "atlas".into(),
            };
            live.home = Some(session.clone());
        });
        let shown = live.clone();
        let (_, cx) = cx.add_window_view(move |window, cx| {
            let conversation =
                cx.new(|cx| crate::conversation::Conversation::new(shown.clone(), None, cx));
            let drafts = cx.new(|_| crate::composer::DraftStore::default());
            let composer =
                cx.new(|cx| crate::composer::Composer::new(shown.clone(), drafts, window, cx));
            let side_data = cx.new(|cx| crate::side_data::SideData::new(shown.clone(), cx));
            let subagents = cx.new(|cx| {
                super::Subagents::new(shown.clone(), side_data, conversation.clone(), cx)
            });
            Host {
                chat: super::SideChat {
                    session_id: "side-1".into(),
                    live: shown,
                    conversation,
                    composer,
                    stops: background.then(|| {
                        cx.new(|_| {
                            let mut stops = super::BackgroundStops::new("side-1", true);
                            stops.session(Some(&session));
                            stops.projects(vec!["p1".into()]);
                            stops.agents(Vec::new());
                            stops.active(Vec::new());
                            stops
                        })
                    }),
                    focus: cx.focus_handle(),
                    _stops_feed: None,
                    subagents,
                    _subagents_watch: None,
                },
            }
        });
        cx.run_until_parked();
        (live, cx)
    }

    #[gpui::test]
    fn a_working_child_chat_is_read_only_with_stop_and_no_composer(cx: &mut TestAppContext) {
        let (_, cx) = side(cx, true, true);
        let key = super::SideKey::key(&super::SideView::Session("side-1".into()));
        assert!(cx.debug_bounds(format!("{key}-stop").leak()).is_some());
        assert!(cx.debug_bounds(format!("{key}-archive").leak()).is_some());
        assert!(cx.debug_bounds("send").is_none() && cx.debug_bounds("stop").is_none());
        let files = tempfile::tempdir().expect("synthetic files");
        let path = files.path().join("notes.txt");
        std::fs::write(&path, "synthetic").expect("write fixture");
        let position = cx
            .debug_bounds(format!("{key}-column").leak())
            .expect("read-only chat")
            .center();
        cx.simulate_event(gpui::FileDropEvent::Entered {
            position,
            paths: gpui::ExternalPaths(vec![path].into()),
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("drop-light").is_none());
        cx.simulate_event(gpui::FileDropEvent::Submit { position });
    }

    #[gpui::test]
    fn an_own_side_chat_keeps_its_composer_and_offers_no_header_stop(cx: &mut TestAppContext) {
        let (_, cx) = side(cx, false, true);
        let key = super::SideKey::key(&super::SideView::Session("side-1".into()));
        assert!(cx.debug_bounds(format!("{key}-stop").leak()).is_none());
        assert!(
            cx.debug_bounds("send").is_some() || cx.debug_bounds("stop").is_some(),
            "the composer is drawn"
        );
    }

    #[gpui::test]
    fn an_archived_side_chat_can_be_written_to_and_offers_archive_once_it_is_back(
        cx: &mut TestAppContext,
    ) {
        let (live, cx) = side_with(cx, false, false, false, true);
        let key = super::SideKey::key(&super::SideView::Session("side-1".into()));
        let archive: &'static str = format!("{key}-archive").leak();
        assert!(cx.debug_bounds("send").is_some() || cx.debug_bounds("stop").is_some());
        assert!(cx.debug_bounds(archive).is_none());
        live.update(cx, |live, cx| {
            live.home.as_mut().expect("the side session").archived = false;
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds(archive).is_some());
    }

    #[gpui::test]
    fn a_child_chat_with_only_background_work_offers_stop_which_asks_to_stop_all(
        cx: &mut TestAppContext,
    ) {
        let (_, cx) = side_with(cx, true, false, true, false);
        let key = super::SideKey::key(&super::SideView::Session("side-1".into()));
        let stop: &'static str = format!("{key}-stop").leak();
        assert!(cx.debug_bounds(stop).is_some());
        let bounds = cx.debug_bounds(stop).expect("stop drawn");
        cx.simulate_click(bounds.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let asking = cx.update(|window, cx| {
            window
                .root::<Host>()
                .flatten()
                .and_then(|host| host.read(cx).chat.stops.clone())
                .is_some_and(|stops| stops.read(cx).asking())
        });
        assert!(asking);
    }
}
