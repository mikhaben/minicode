use minibot_native::pressable::Pressable;
use std::rc::Rc;

use gpui::{
    AnyElement, AnyView, App, Context, Div, FontWeight, IntoElement, ParentElement, Render, Role,
    SharedString, Stateful, Styled, Window, div, prelude::*, px,
};
use minicode_app_client::rules::agent_rows::AgentStatusFields;
use minicode_app_client::rules::labels::session_display_title;
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
use minicode_minibot_logic::rules::agent_reports::session_tone;
use minicode_minibot_logic::rules::agent_status::{AgentStatusView, AgentTone, agent_status};
use minicode_theme::MiniTokens;
use minicode_ui::{Icon, LucideIcon, minibot_tokens};

use crate::activity;
use crate::mascot;
use crate::new_side_chat;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_11, PX_13, PX_14, TextStep, TypeScaled};

pub const ITEM: f32 = 56.;
pub const FACE: f32 = 34.;
pub const OPEN_HOME_FACE: f32 = 28.;
const OPEN_FACE: f32 = 22.;
const ICON: f32 = 20.;
const OPEN_ICON: f32 = 17.;
const OPEN_ITEM: f32 = 36.;
const OPEN_HOME: f32 = 44.;
const LIST_GAP: f32 = 4.;
const ITEM_GAP: f32 = 8.;
const OPEN_PAD: f32 = 8.;
const DIVIDER: f32 = 28.;
const TEXT: TextStep = PX_13;
const HOME_TEXT: TextStep = PX_14;
const BADGE: f32 = 16.;
const BADGE_PAD: f32 = 4.;
const BADGE_OUT: f32 = -4.;
const STATUS_SLOT: f32 = 16.;
const KEY_TEXT: TextStep = PX_11.with_leading(crate::INTER_NORMAL_LEADING);
const KEY_PAD_X: f32 = 8.;
const KEY_PAD_Y: f32 = 2.;
const KEY_RADIUS: f32 = 6.;
const NOTICE_DOT: f32 = 8.;
const OPEN_NOTICE_DOT: f32 = 7.;
const NOTICE_INSET: f32 = 5.;
const NOTICE_RING: f32 = 2.;
const SETTINGS_TOP: f32 = 8.;
const SETTINGS_BOTTOM: f32 = 4.;
const TIP_PAD_X: f32 = 12.;
const TIP_PAD_Y: f32 = 8.;
pub const HOME_LABEL: &str = "Main thread";
pub const SETTINGS_LABEL: &str = "Settings";
pub const SEARCH_LABEL: &str = "Search";
pub const SEARCH_KEY: &str = "⌘K";
pub const EMPTY: &str = "Side chats show up here.";

#[derive(Clone, Debug, PartialEq)]
pub struct RailRow {
    pub session_id: String,
    pub title: String,
    pub status: AgentStatusView,
    pub selected: bool,
}

impl RailRow {
    pub fn label(&self) -> String {
        format!("{} · {}", self.title, self.status.work.label)
    }
}

pub fn rail_rows<'r>(
    side_chats: impl IntoIterator<Item = &'r HostSessionSummary>,
    selected: impl Fn(&str) -> bool,
) -> Vec<RailRow> {
    side_chats
        .into_iter()
        .map(|row| RailRow {
            session_id: row.id.clone(),
            title: session_display_title(&row.title, &row.harness).to_owned(),
            status: agent_status(&AgentStatusFields::of_summary(row), None),
            selected: selected(&row.id),
        })
        .collect()
}

pub fn home_status(rows: &[HostSessionSummary], home_id: Option<&str>) -> Option<AgentStatusView> {
    let home_id = home_id?;
    let fields = rows
        .iter()
        .find(|row| row.id == home_id)
        .map(AgentStatusFields::of_summary)
        .unwrap_or_default();
    Some(agent_status(&fields, None))
}

pub fn eyes_move(status: Option<&AgentStatusView>) -> bool {
    status.is_some_and(|status| matches!(status.tone, AgentTone::Run | AgentTone::Background))
}

pub type Pick = Rc<dyn Fn(&mut Window, &mut App)>;
pub type OpenSession = Rc<dyn Fn(String, &mut Window, &mut App)>;

pub struct Rail {
    pub folded: bool,
    pub scroll: gpui::ScrollHandle,
    pub width: f32,
    pub name: SharedString,
    pub home_face: AnyElement,
    pub home_status: Option<AgentStatusView>,
    pub home_selected: bool,
    pub machine: Option<(SharedString, LucideIcon)>,
    pub on_machine: Pick,
    pub rows: Vec<RailRow>,
    pub settings_notice: bool,
    pub on_home: Pick,
    pub on_search: Pick,
    pub on_new: Pick,
    pub on_settings: Pick,
    pub on_open: OpenSession,
}

struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = minibot_tokens(cx);
        div()
            .px(px(TIP_PAD_X))
            .py(px(TIP_PAD_Y))
            .rounded(t.r_xs)
            .bg(t.overlay)
            .shadow(t.shadow.clone())
            .text_color(t.ink)
            .text_step(TEXT)
            .font_weight(FontWeight(600.))
            .whitespace_nowrap()
            .child(self.0.clone())
    }
}

pub(crate) fn tip(text: SharedString) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

struct Item {
    id: SharedString,
    label: SharedString,
    lead: AnyElement,
    text: SharedString,
    trailing: Option<AnyElement>,
    badge: Option<AnyElement>,
    selected: bool,
    home: bool,
    pick: Pick,
}

fn item(t: &MiniTokens, folded: bool, item: Item) -> Stateful<Div> {
    let height = match (folded, item.home) {
        (true, _) => ITEM,
        (false, true) => OPEN_HOME,
        (false, false) => OPEN_ITEM,
    };
    let lead = match (folded, item.home) {
        (true, _) => FACE,
        (false, true) => OPEN_HOME_FACE,
        (false, false) => OPEN_FACE,
    };
    let selector = item.id.to_string();
    let pick = item.pick;
    div()
        .id(item.id.clone())
        .group(item.id.clone())
        .debug_selector(move || selector.clone())
        .pressable(t)
        .named(Role::Button, item.label.clone())
        .child(minicode_ui::locator::probe(
            minicode_ui::locator::Target::Press,
            Some(item.id.clone()),
            item.label.clone(),
        ))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(ITEM_GAP))
        .w_full()
        .min_h(px(height))
        .px(px(if folded { (ITEM - FACE) / 2. } else { OPEN_PAD }))
        .rounded(if folded { t.r } else { t.r_sm })
        .text_color(t.ink2)
        .when(item.selected, |row| row.bg(t.raised))
        .when(!item.selected, |row| {
            row.hover(|row| row.bg(t.sunk).text_color(t.ink))
        })
        .cursor_pointer()
        .child(
            div()
                .relative()
                .flex_none()
                .size(px(lead))
                .flex()
                .items_center()
                .justify_center()
                .child(item.lead)
                .when(folded, |lead| lead.children(item.badge)),
        )
        .when(!folded, |row| {
            row.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.ink)
                    .text_step(if item.home { HOME_TEXT } else { TEXT })
                    .font_weight(FontWeight(if item.home { 650. } else { 500. }))
                    .child(item.text),
            )
            .children(item.trailing)
        })
        .when(folded, |row| row.tooltip(tip(item.label)))
        .on_click(move |_, window, cx| pick(window, cx))
}

fn badge(t: &MiniTokens, selector: String, mark: AnyElement) -> AnyElement {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .absolute()
        .right(px(BADGE_OUT))
        .bottom(px(BADGE_OUT))
        .min_w(px(BADGE))
        .h(px(BADGE))
        .px(px(BADGE_PAD))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(t.canvas)
        .child(mark)
        .into_any_element()
}

fn slot(selector: String, mark: AnyElement) -> AnyElement {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex_none()
        .w(px(STATUS_SLOT))
        .flex()
        .items_center()
        .justify_center()
        .child(mark)
        .into_any_element()
}

fn status_parts(
    t: &MiniTokens,
    folded: bool,
    status: Option<&AgentStatusView>,
    id: &str,
) -> (Option<AnyElement>, Option<AnyElement>) {
    let Some(status) = status else {
        return (None, None);
    };
    let mark = activity::mark(t, status.tone, status.work.live, format!("{id}-mark"));
    let selector = format!("{id}-status");
    if folded {
        (Some(badge(t, selector, mark)), None)
    } else {
        (None, Some(slot(selector, mark)))
    }
}

fn glyph(t: &MiniTokens, folded: bool, icon: LucideIcon, group: &str, notice: bool) -> AnyElement {
    let box_size = if folded { FACE } else { OPEN_FACE };
    let dot = if folded { NOTICE_DOT } else { OPEN_NOTICE_DOT };
    let inset = if folded { NOTICE_INSET } else { 0. };
    div()
        .relative()
        .size(px(box_size))
        .flex()
        .items_center()
        .justify_center()
        .child(
            Icon::new(icon, px(if folded { ICON } else { OPEN_ICON }), t.ink2)
                .group_hover_color(SharedString::from(group.to_owned()), t.ink),
        )
        .when(notice, |glyph| {
            glyph.child(
                div()
                    .id("rail-settings-notice")
                    .debug_selector(|| "rail-settings-notice".to_owned())
                    .absolute()
                    .top(px(inset))
                    .right(px(inset))
                    .size(px(dot))
                    .rounded_full()
                    .bg(t.attn)
                    .border(px(NOTICE_RING))
                    .border_color(t.canvas),
            )
        })
        .into_any_element()
}

impl Rail {
    pub fn render(self, t: &MiniTokens, search: bool) -> Div {
        let folded = self.folded;
        let (home_badge, home_trailing) =
            status_parts(t, folded, self.home_status.as_ref(), "rail-home");
        let home = item(
            t,
            folded,
            Item {
                id: "rail-home".into(),
                label: HOME_LABEL.into(),
                lead: self.home_face,
                text: self.name,
                trailing: home_trailing,
                badge: home_badge,
                selected: self.home_selected,
                home: true,
                pick: self.on_home,
            },
        );
        let search = search.then(|| {
            item(
                t,
                folded,
                Item {
                    id: "rail-search".into(),
                    label: SEARCH_LABEL.into(),
                    lead: glyph(t, folded, LucideIcon::Search, "rail-search", false),
                    text: SEARCH_LABEL.into(),
                    trailing: Some(
                        div()
                            .flex_none()
                            .px(px(KEY_PAD_X))
                            .py(px(KEY_PAD_Y))
                            .rounded(px(KEY_RADIUS))
                            .bg(t.sunk)
                            .text_color(t.ink3)
                            .text_step(KEY_TEXT)
                            .font_weight(FontWeight(600.))
                            .child(SEARCH_KEY)
                            .into_any_element(),
                    ),
                    badge: None,
                    selected: false,
                    home: false,
                    pick: self.on_search,
                },
            )
        });
        let new_chat = item(
            t,
            folded,
            Item {
                id: "rail-new-chat".into(),
                label: new_side_chat::TITLE.into(),
                lead: glyph(t, folded, LucideIcon::Plus, "rail-new-chat", false),
                text: new_side_chat::TITLE.into(),
                trailing: None,
                badge: None,
                selected: false,
                home: false,
                pick: self.on_new,
            },
        );
        let divider = div()
            .flex_none()
            .h(px(1.))
            .my(px(ITEM_GAP))
            .bg(t.line2)
            .when(folded, |line| line.w(px(DIVIDER)).mx_auto())
            .when(!folded, |line| line.mx(px(ITEM_GAP)));
        let on_machine = self.on_machine;
        let machine = self.machine.map(|(name, icon)| {
            item(
                t,
                folded,
                Item {
                    id: "rail-machine".into(),
                    label: format!("Machine: {name}").into(),
                    lead: glyph(t, folded, icon, "rail-machine", false),
                    text: name,
                    trailing: None,
                    badge: None,
                    selected: false,
                    home: false,
                    pick: on_machine,
                },
            )
        });
        let empty = self.rows.is_empty() && !folded;
        let on_open = self.on_open;
        let rows = self.rows.into_iter().map(|row| {
            let id = format!("rail-chat-{}", row.session_id);
            let (badge, trailing) = status_parts(t, folded, Some(&row.status), &id);
            let opening = on_open.clone();
            let session_id = row.session_id.clone();
            let label = row.label();
            item(
                t,
                folded,
                Item {
                    id: id.into(),
                    label: label.into(),
                    lead: mascot::task_face(
                        session_tone(&row.session_id),
                        px(if folded { FACE } else { OPEN_FACE }),
                        t,
                    )
                    .into_any_element(),
                    text: row.title.into(),
                    trailing,
                    badge,
                    selected: row.selected,
                    home: false,
                    pick: Rc::new(move |window, cx| opening(session_id.clone(), window, cx)),
                },
            )
        });
        let settings = item(
            t,
            folded,
            Item {
                id: "rail-settings".into(),
                label: SETTINGS_LABEL.into(),
                lead: glyph(
                    t,
                    folded,
                    LucideIcon::Settings,
                    "rail-settings",
                    self.settings_notice,
                ),
                text: SETTINGS_LABEL.into(),
                trailing: None,
                badge: None,
                selected: false,
                home: false,
                pick: self.on_settings,
            },
        );
        div()
            .w(px(if folded {
                minibot_native::rail_layout::RAIL_FOLDED
            } else {
                self.width
            }))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("rail-list")
                    .flex()
                    .flex_col()
                    .gap(px(LIST_GAP))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .child(home)
                    .children(search)
                    .child(new_chat)
                    .child(divider)
                    .children(machine)
                    .children(rows)
                    .when(empty, |list| {
                        list.child(
                            div()
                                .id("rail-empty")
                                .debug_selector(|| "rail-empty".to_owned())
                                .flex_none()
                                .my(px(ITEM_GAP))
                                .mx(px(LIST_GAP))
                                .px(px(ITEM_GAP))
                                .text_color(t.ink3)
                                .text_step(TEXT)
                                .child(EMPTY),
                        )
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .mt(px(SETTINGS_TOP))
                    .mb(px(SETTINGS_BOTTOM))
                    .child(settings),
            )
    }
}
