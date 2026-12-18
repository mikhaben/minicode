use std::collections::HashSet;
use std::hash::{DefaultHasher, Hash, Hasher};

use gpui::{
    AnyElement, Context, ElementId, Entity, FontWeight, KeyDownEvent, MouseButton, Pixels, Role,
    SharedString, Window, div, prelude::*, px, relative,
};
use minicode_theme::{RADIUS_DESKTOP, Theme};
use minicode_ui::icon::{HugeIcon, Icon};
use minicode_ui::popover::AnchorSlot;
use minicode_ui::row_fill::row_fill;
use minicode_ui::text::tabular_nums;
use minicode_ui::title_morph;
use minicode_ui::{
    Field, IconButton, IconButtonTone, Orb, OrbFamily, OrbState, Row, a11y::Named, focus,
    focus::TracksButton, orb_family, paint_color,
};

use minicode_app_client::rules::appearance::Paint;
pub use minicode_app_client::rules::appearance::ProjectMark;
use minicode_app_client::rules::session_list::{RowIndicatorKind, SessionRowIndicator};
use minicode_connection::minicode_protocol::sessions::LinkedWorkItem;

use crate::inbox::badges::linked_update_dot;
use crate::workspace::Workspace;
use crate::workspace::drag::{self, RowDrag};
use crate::workspace::narrow::{Narrow, NarrowMenu};
use card_lines::{card_footer, rename_box};

mod archive;
mod card_lines;
mod column;
mod ghost;
mod header;
use crate::settings::appearance::vivid_status;
pub use ghost::{Ghost, GhostLook, gliding};
use header::{RowOrb, header_glyph, header_title, spinner, swap_on_hover};

pub use column::{
    COLLAPSE_ALL, EXPAND_ALL, HEADER_BUTTON_ICON, NO_PROJECT_FOLDER, Sidebar, changes_label,
    column_header, empty_sessions, fold_projects_button, narrow_buttons, narrowed_empty,
    no_project_folder, tabs,
};
use minicode_ui::type_scale::{PX_11, PX_13, TextStep, TypeScaled};
pub const LIST_PAD_X: f32 = 6.;

pub fn list_pad_top(chrome_in_list: bool) -> Pixels {
    if chrome_in_list {
        px(0.)
    } else {
        px(LIST_PAD_X)
    }
}

const PICKED_TINT: f32 = 0.16;
const PICKED_OPEN_TINT: f32 = 0.26;
const BOX_GAP: u8 = 6;
const BOX_PAD: u8 = 4;
pub const ROW_GAP: u8 = 1;
const FLAT_END: u8 = 6;
pub const HEADER_HEIGHT: f32 = 32.;
const HEADER_PAD_X: f32 = 8.;
const HEADER_GAP: f32 = 6.;
const GLYPH_SLOT: f32 = 16.;
const GLYPH: f32 = 14.;
const CARD_PAD_X: f32 = 10.;
pub const CARD_PAD_Y: f32 = 6.;
pub(crate) const CARD_GAP: f32 = 6.;
const TITLE_TEXT: TextStep = PX_13;
const TITLE_LEADING: f32 = 1.375;
const TITLE_LINE: f32 = TITLE_TEXT.size() * TITLE_LEADING;
pub const ESTIMATED_CARD_HEIGHT: f32 = CARD_PAD_Y * 2. + TITLE_LINE + 2.;
const META_TEXT: TextStep = PX_11;
const META_ICON: f32 = 12.;
const FOOTER_GAP: f32 = 4.;
const FOOTER_SPACE: f32 = 8.;
const FOOTER_ICON_GAP: f32 = 4.;
const AUTOMATION_SLOT: f32 = 20.;
const AUTOMATION_MARK: &str = "Started by an automation";
pub const STATUS_GAP: f32 = 4.;
const META_GAP: f32 = STATUS_GAP;
const NEW_SESSION_GAP: f32 = 4.;
const HOVER_GROUP: &str = "rail-row";
const CARD_BORDER: f32 = 1.;
const RENAME_PAD_X: f32 = 8.;
const RENAME_PAD_Y: f32 = 2.;
const RENAME_RING_OPACITY: f32 = 0.4;
const PROJECT_MARK: f32 = 14.;
const FOLDER_TINT: f32 = 0.18;
const DRAGGED_OPACITY: f32 = 0.4;
const UNREACHABLE_OPACITY: f32 = 0.6;
const DROP_TINT: f32 = 0.2;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SectionKind {
    Reminders,
    Pinned,
    Project {
        project: String,
        mark: Option<ProjectMark>,
    },
    Folder {
        project: String,
        folder_id: String,
        collapsed: bool,
        mark: Option<ProjectMark>,
        tint: Option<Paint>,
    },
    Flat,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub label: String,
    pub time: String,
    pub scheduled_resume: Option<String>,
    pub usage_limited: bool,
    pub updated_at: i64,
    pub activity_at: i64,
    pub order_at: i64,
    pub pinned: bool,
    pub archived: bool,
    pub indicator: SessionRowIndicator,
    pub works_on: Option<RowIndicatorKind>,
    pub agents: u32,
    pub needs_approval: bool,
    pub done: bool,
    pub linked: Option<LinkedWorkItem>,
    pub branch: Option<String>,
    pub automation: bool,
    pub draft: bool,
    pub cwd: String,
    pub unread_at: Option<i64>,
}

impl Card {
    pub fn limited(&self) -> bool {
        self.scheduled_resume.is_some() || self.usage_limited
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    pub kind: SectionKind,
    pub key: String,
    pub title: String,
    pub cards: Vec<Card>,
}

impl Section {
    fn is_boxed(&self) -> bool {
        !matches!(self.kind, SectionKind::Flat | SectionKind::Project { .. })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Needs,
    Busy,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProjectCounts {
    pub needs: usize,
    pub working: usize,
    pub failed: usize,
    pub done: usize,
    pub latest: RowIndicatorKind,
}

impl ProjectCounts {
    fn total(self) -> usize {
        self.needs + self.working + self.failed + self.done
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum RailKey {
    Header(String),
    Session { section: String, id: String },
    NewSession(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Item {
    Header {
        kind: SectionKind,
        title: String,
        count: usize,
        expanded: bool,
        mark: Option<Mark>,
        counts: Option<ProjectCounts>,
    },
    Session(Box<Card>),
    NewSession {
        project: String,
        folder_id: String,
    },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Piece {
    pub boxed: bool,
    pub round_top: bool,
    pub round_bottom: bool,
    pub rule_above: bool,
    pub inset_x: u8,
    pub pad_top: u8,
    pub pad_bottom: u8,
    pub margin_bottom: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RailItem {
    pub key: RailKey,
    pub item: Item,
    pub piece: Piece,
    pub tint: Option<Paint>,
}

impl RailItem {
    pub fn row(&self) -> Row<RailKey> {
        let mut hasher = DefaultHasher::new();
        format!("{:?}{:?}{:?}", self.item, self.piece, self.tint).hash(&mut hasher);
        Row {
            key: self.key.clone(),
            signature: hasher.finish(),
        }
    }
}

fn expanded(section: &Section, folded: &HashSet<String>) -> bool {
    match &section.kind {
        SectionKind::Folder { collapsed, .. } => !collapsed,
        SectionKind::Reminders | SectionKind::Pinned | SectionKind::Project { .. } => {
            !folded.contains(&section.key)
        }
        SectionKind::Flat => true,
    }
}

fn shows_pin(key: &RailKey, card: &Card) -> bool {
    card.pinned
        && !matches!(key, RailKey::Session { section, .. } if section == minicode_app_client::rules::navigator::PINNED_SECTION)
}

fn shows_working(card: &Card) -> bool {
    matches!(
        card.indicator.kind,
        RowIndicatorKind::Working | RowIndicatorKind::Sending | RowIndicatorKind::Background
    )
}

fn collapsed_mark(cards: &[Card]) -> Option<Mark> {
    if cards.iter().any(|card| card.needs_approval) {
        Some(Mark::Needs)
    } else if cards.iter().any(shows_working) {
        Some(Mark::Busy)
    } else if cards.iter().any(|card| card.done) {
        Some(Mark::Done)
    } else {
        None
    }
}

fn section_items(section: &Section, expanded: bool, spaced: bool, items: &mut Vec<RailItem>) {
    let footer = match &section.kind {
        SectionKind::Folder {
            project, folder_id, ..
        } if expanded => Some(Item::NewSession {
            project: project.clone(),
            folder_id: folder_id.clone(),
        }),
        _ => None,
    };
    let boxed = section.is_boxed();
    let tint = match &section.kind {
        SectionKind::Folder { tint, .. } => tint.clone(),
        _ => None,
    };
    let margin = if spaced { BOX_GAP } else { 0 };
    if boxed || matches!(section.kind, SectionKind::Project { .. }) {
        let closes = !expanded;
        items.push(RailItem {
            tint: tint.clone(),
            key: RailKey::Header(section.key.clone()),
            item: Item::Header {
                kind: section.kind.clone(),
                title: section.title.clone(),
                count: section.cards.len(),
                expanded,
                counts: None,
                mark: if expanded {
                    None
                } else {
                    collapsed_mark(&section.cards)
                },
            },
            piece: Piece {
                boxed,
                round_top: true,
                round_bottom: closes,
                margin_bottom: if closes { margin } else { 0 },
                ..Piece::default()
            },
        });
    }
    if !expanded {
        return;
    }
    let count = section.cards.len();
    for (index, card) in section.cards.iter().enumerate() {
        let last = index + 1 == count;
        let closes_box = boxed && last && footer.is_none();
        let piece = if boxed {
            Piece {
                boxed,
                round_bottom: closes_box,
                inset_x: BOX_PAD,
                pad_top: if index == 0 { BOX_PAD } else { 0 },
                pad_bottom: if last { BOX_PAD } else { ROW_GAP },
                margin_bottom: if closes_box { margin } else { 0 },
                ..Piece::default()
            }
        } else {
            Piece {
                pad_bottom: if last { FLAT_END } else { ROW_GAP },
                ..Piece::default()
            }
        };
        items.push(RailItem {
            tint: tint.clone(),
            key: RailKey::Session {
                section: section.key.clone(),
                id: card.id.clone(),
            },
            item: Item::Session(Box::new(card.clone())),
            piece,
        });
    }
    if let Some(footer) = footer {
        items.push(RailItem {
            tint: tint.clone(),
            key: RailKey::NewSession(section.key.clone()),
            item: footer,
            piece: Piece {
                boxed,
                round_bottom: true,
                rule_above: true,
                inset_x: BOX_PAD,
                pad_top: BOX_PAD,
                pad_bottom: BOX_PAD,
                margin_bottom: margin,
                ..Piece::default()
            },
        });
    }
}

pub fn rail_items(sections: &[Section], folded: &HashSet<String>) -> Vec<RailItem> {
    project_sections::items(sections, folded)
}

mod project_sections;
fn drop_overlay(theme: &Theme) -> impl IntoElement + use<> {
    row_fill()
        .rounded(RADIUS_DESKTOP.sm)
        .bg(theme.accent.opacity(DROP_TINT))
}

fn card_fill(
    card: &Card,
    selected: bool,
    chosen: bool,
    drop_target: bool,
    theme: &Theme,
) -> gpui::Div {
    row_fill()
        .rounded(RADIUS_DESKTOP.sm)
        .border_1()
        .map(|fill| match (card.needs_approval, selected) {
            _ if drop_target => fill.border_color(gpui::transparent_black()),
            _ if chosen => fill
                .bg(theme.accent.opacity(if selected {
                    PICKED_OPEN_TINT
                } else {
                    PICKED_TINT
                }))
                .border_color(gpui::transparent_black()),
            (true, _) => fill
                .bg(theme.fill_strong)
                .border_color(theme.stroke_strong)
                .border_dashed(),
            (false, true) if card.draft => fill
                .bg(theme.fill_selected)
                .border_color(theme.stroke_strong)
                .border_dashed(),
            (false, true) => fill
                .bg(theme.fill_selected)
                .border_color(gpui::transparent_black()),
            (false, false) if card.draft => fill
                .border_color(theme.stroke_strong)
                .border_dashed()
                .group_hover(HOVER_GROUP, |style| style.bg(theme.fill_subtle)),
            (false, false) => fill
                .border_color(gpui::transparent_black())
                .group_hover(HOVER_GROUP, |style| style.bg(theme.fill_subtle)),
        })
}

fn piece(
    piece: Piece,
    tint: Option<&Paint>,
    drag: &RowDrag,
    dimmed: bool,
    content: AnyElement,
    theme: &Theme,
) -> AnyElement {
    let fill = tint.map_or(theme.fill_subtle, |tint| {
        paint_color(tint).opacity(FOLDER_TINT)
    });
    let radius = RADIUS_DESKTOP.sm;
    div()
        .px(px(LIST_PAD_X))
        .pb(px(f32::from(piece.margin_bottom)))
        .when(drag.lifted, |outer| outer.opacity(DRAGGED_OPACITY))
        .when(dimmed && !drag.lifted, |outer| {
            outer.opacity(UNREACHABLE_OPACITY)
        })
        .when(drag.target, |outer| {
            outer.child(
                row_fill()
                    .rounded(radius)
                    .bg(theme.accent.opacity(DROP_TINT)),
            )
        })
        .child(
            div()
                .when(drag.whole, |inner| inner.relative().top(px(drag.shift)))
                .when(piece.boxed, |inner| inner.bg(fill))
                .when(piece.round_top, |inner| inner.rounded_t(radius))
                .when(piece.round_bottom, |inner| inner.rounded_b(radius))
                .when(piece.rule_above, |inner| {
                    inner.border_t_1().border_color(theme.stroke_separator)
                })
                .px(px(f32::from(piece.inset_x)))
                .pt(px(f32::from(piece.pad_top)))
                .pb(px(f32::from(piece.pad_bottom)))
                .map(|inner| {
                    if drag.whole || drag.shift == 0. {
                        inner.child(content)
                    } else {
                        inner.child(div().relative().top(px(drag.shift)).child(content))
                    }
                }),
        )
        .into_any_element()
}

mod indicator;
pub(crate) use indicator::indicator;

pub fn selector(key: &RailKey) -> String {
    match key {
        RailKey::Header(section) => format!("rail-header-{section}"),
        RailKey::Session { section, id } => format!("rail-session-{section}-{id}"),
        RailKey::NewSession(section) => format!("rail-new-{section}"),
    }
}

fn element_id(key: &RailKey) -> ElementId {
    ElementId::Name(selector(key).into())
}

fn header_mark(kind: &SectionKind, cx: &gpui::App) -> Option<AnyElement> {
    let (SectionKind::Project {
        mark: Some(mark), ..
    }
    | SectionKind::Folder {
        mark: Some(mark), ..
    }) = kind
    else {
        return None;
    };
    crate::project_appearance::project_mark(
        mark,
        px(PROJECT_MARK),
        crate::project_appearance::MarkPlace::Sidebar,
        cx,
    )
}

fn activates(event: &KeyDownEvent) -> bool {
    matches!(event.keystroke.key.as_str(), "enter" | "space")
}

fn renames(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "f2"
}

fn deletes(event: &KeyDownEvent) -> bool {
    matches!(event.keystroke.key.as_str(), "delete" | "backspace")
}

fn focus_ring(focused: bool, theme: &Theme) -> Option<impl IntoElement + use<>> {
    focused.then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent))
}

pub struct RowState<'a> {
    pub active: Option<&'a str>,
    pub picked: &'a HashSet<String>,
    pub renaming: Option<Entity<Field>>,
    pub drag: RowDrag,
    pub linked_update: bool,
    pub dimmed: bool,
}

mod sticky;
pub use sticky::{render_item, render_sticky_item};

fn render_item_mode(
    workspace: &Workspace,
    item: &RailItem,
    state: RowState,
    sticky: bool,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let RowState {
        active,
        picked,
        renaming,
        drag,
        linked_update,
        dimmed,
    } = state;
    let named = format!(
        "{}{}",
        if sticky { "sticky-" } else { "" },
        selector(&item.key)
    );
    let id = if sticky {
        ElementId::Name(named.clone().into())
    } else {
        element_id(&item.key)
    };
    let handle = focus::tab_stop(id.clone(), window, cx);
    let ring = focus_ring(handle.is_focus_visible(window), theme);
    if drag.moving {
        window.request_animation_frame();
    }
    let content = match &item.item {
        Item::Header {
            kind,
            title,
            count,
            expanded,
            mark,
            counts,
        } => {
            let (resting, hovered) = header_glyph(kind, *expanded, theme);
            let is_project = matches!(kind, SectionKind::Project { .. });
            let is_renaming = renaming.is_some();
            let section = match &item.key {
                RailKey::Header(section) => section.clone(),
                _ => unreachable!("a header item carries a header key"),
            };
            let toggle = section.clone();
            let toggle_key = section.clone();
            let folder = match kind {
                SectionKind::Folder {
                    project, folder_id, ..
                } => Some((project.clone(), folder_id.clone())),
                _ => None,
            };
            div()
                .id(id.clone())
                .named(
                    Role::Button,
                    SharedString::from(if is_project {
                        title.clone()
                    } else {
                        format!("{title} {count}")
                    }),
                )
                .aria_expanded(*expanded)
                .group(HOVER_GROUP)
                .relative()
                .track_button(&handle)
                .flex()
                .items_center()
                .gap(px(HEADER_GAP))
                .h(px(HEADER_HEIGHT))
                .px(px(if is_project { 10. } else { HEADER_PAD_X }))
                .when(item.piece.round_top, |row| row.rounded_t(RADIUS_DESKTOP.sm))
                .when(item.piece.round_bottom, |row| {
                    row.rounded_b(RADIUS_DESKTOP.sm)
                })
                .child(
                    row_fill()
                        .when(item.piece.round_top, |fill| {
                            fill.rounded_t(RADIUS_DESKTOP.sm)
                        })
                        .when(item.piece.round_bottom, |fill| {
                            fill.rounded_b(RADIUS_DESKTOP.sm)
                        })
                        .group_hover(HOVER_GROUP, |style| style.bg(theme.fill_control)),
                )
                .children((!is_project).then(|| {
                    swap_on_hover(
                        ElementId::Name(format!("{section}-glyph").into()),
                        resting,
                        hovered,
                    )
                }))
                .children(header_mark(kind, cx))
                .child(match renaming {
                    Some(field) => {
                        rename_box("folder-rename", field, theme, Workspace::finish_rename, cx)
                            .into_any_element()
                    }
                    None => header_title(title, is_project, theme),
                })
                .children(match kind {
                    SectionKind::Project { project, .. } => workspace
                        .group_machine_badges(&section, project, &named, cx)
                        .into_iter()
                        .map(|badge| badge.focused(&handle))
                        .collect(),
                    _ => Vec::new(),
                })
                .children(match kind {
                    SectionKind::Project { project, .. } => {
                        workspace.project_loading_orb(&section, project, cx)
                    }
                    _ => None,
                })
                .children(counts.map(|counts| {
                    header::project_counts(&section, counts, theme, minicode_ui::orb_palette(cx))
                }))
                .children((!is_project && !is_renaming).then(|| {
                    div()
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(px(META_GAP))
                        .text_step(META_TEXT)
                        .font_features(tabular_nums())
                        .text_color(theme.text_tertiary)
                        .children(mark.map(|mark| {
                            match mark {
                                Mark::Needs => spinner(
                                    format!("{section}-spinner"),
                                    OrbState::Attention,
                                    orb_family(cx),
                                    cx,
                                ),
                                Mark::Busy => spinner(
                                    format!("{section}-spinner"),
                                    OrbState::Working,
                                    orb_family(cx),
                                    cx,
                                ),
                                Mark::Done => Orb::new(format!("{section}-spinner"))
                                    .state(OrbState::Done)
                                    .family(orb_family(cx))
                                    .looping_done()
                                    .into_any_element(),
                            }
                        }))
                        .child(SharedString::from(count.to_string()))
                }))
                .on_click(
                    cx.listener(move |workspace, _, _, cx| workspace.toggle_section(&toggle, cx)),
                )
                .on_key_down(cx.listener(move |workspace, event, _, cx| {
                    if activates(event) {
                        workspace.toggle_section(&toggle_key, cx);
                    }
                }))
                .when_some(folder, |row, (place, folder_id)| {
                    let (rename_place, rename_id) = (place.clone(), folder_id.clone());
                    row.on_key_down(cx.listener(move |workspace, event, window, cx| {
                        if renames(event) {
                            workspace.start_rename(&rename_place, &rename_id, window, cx);
                        }
                    }))
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |workspace, event: &gpui::MouseDownEvent, _, cx| {
                            workspace.open_folder_menu(&place, &folder_id, event.position, cx)
                        }),
                    )
                })
                .when_some(
                    match kind {
                        SectionKind::Project { project, .. } => Some(project.clone()),
                        _ => None,
                    },
                    |row, project| {
                        let anchor = AnchorSlot::default();
                        let keyed = project.clone();
                        row.child(anchor.probe())
                            .child(Icon::new(
                                if *expanded {
                                    HugeIcon::ChevronDown
                                } else {
                                    HugeIcon::ChevronRight
                                },
                                px(12.),
                                theme.text_tertiary,
                            ))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(
                                    move |workspace, event: &gpui::MouseDownEvent, window, cx| {
                                        workspace.open_project_menu(
                                            &project,
                                            event.position,
                                            window,
                                            cx,
                                        );
                                    },
                                ),
                            )
                            .on_key_down(cx.listener(
                                move |workspace, event: &KeyDownEvent, window, cx| {
                                    if (event.keystroke.key == "contextmenu"
                                        || event.keystroke.key == "f10"
                                            && event.keystroke.modifiers.shift)
                                        && let Some(bounds) = anchor.bounds()
                                    {
                                        cx.stop_propagation();
                                        workspace.open_project_menu(
                                            &keyed,
                                            bounds.bottom_left(),
                                            window,
                                            cx,
                                        );
                                    }
                                },
                            ))
                    },
                )
                .map(|row| drag::attach(row, &drag, cx))
                .debug_selector(|| named)
                .children(drag.target.then(|| drop_overlay(theme)))
                .children(ring)
                .into_any_element()
        }
        Item::Session(card) => {
            let selected = active == Some(card.id.as_str());
            let chosen = picked.contains(&card.id);
            let is_renaming = renaming.is_some();
            let open = card.id.clone();
            let open_key = card.id.clone();
            let menu_id = card.id.clone();
            let card_focus = handle.clone();
            let archivable = !is_renaming && card.indicator.kind == RowIndicatorKind::Time;
            let archive_focus = archivable.then(|| archive::focus(&item.key, window, cx));
            let focused = handle.contains_focused(window, cx)
                || archive_focus
                    .as_ref()
                    .is_some_and(|focus| focus.is_focused(window));
            let pin = (!is_renaming && shows_pin(&item.key, card))
                .then(|| Icon::new(HugeIcon::Pin, px(META_ICON), theme.text_tertiary));
            let shown_title = SharedString::from(card.title.clone());
            let morphing = title_morph::track(
                SharedString::from(format!("{named}-title")),
                &shown_title,
                window,
                cx,
            );
            let title = match renaming {
                Some(field) => rename_box(
                    "session-rename",
                    field,
                    theme,
                    Workspace::finish_session_rename,
                    cx,
                )
                .into_any_element(),
                None => div()
                    .debug_selector({
                        let title = format!("{named}-title");
                        move || title
                    })
                    .flex_1()
                    .min_w_0()
                    .when(morphing.is_none(), |title| title.truncate())
                    .text_step(TITLE_TEXT)
                    .line_height(relative(TITLE_LEADING))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.text)
                    .map(|title| match morphing {
                        Some(morphing) => {
                            let morph_selector = format!("{named}-title-morph");
                            title
                                .debug_selector(move || morph_selector)
                                .child(title_morph::morph(morphing, theme.accent))
                        }
                        None => title.child(shown_title),
                    })
                    .into_any_element(),
            };
            let dot = card
                .linked
                .as_ref()
                .filter(|_| linked_update && !is_renaming)
                .map(|linked| linked_update_dot(&card.id, linked, theme));
            let machine = (!is_renaming)
                .then(|| {
                    workspace.row_machine_badge(
                        &card.id,
                        format!("{named}-machine"),
                        matches!(
                            &item.key,
                            RailKey::Session { section, .. }
                                if section.starts_with("project:") || section.starts_with("folder:")
                        ),
                        cx,
                    )
                })
                .flatten()
                .map(|badge| badge.focused(&handle));
            let age = (!is_renaming).then(|| {
                div()
                    .id(SharedString::from(format!("{named}-age")))
                    .debug_selector({
                        let age = format!("{named}-age");
                        move || age
                    })
                    .flex_none()
                    .when(archivable, |age| {
                        if card.limited() {
                            archive::make_room(age, focused)
                        } else {
                            age.when(focused, |age| age.invisible())
                                .group_hover(HOVER_GROUP, |age| age.invisible())
                        }
                    })
                    .child(indicator(
                        card.id.clone(),
                        card,
                        selected,
                        orb_family(cx),
                        theme,
                    ))
            });
            let row = div()
                .id(id.clone())
                .named(Role::Button, SharedString::from(card.label.clone()))
                .relative()
                .track_div_stop(&handle)
                .flex()
                .items_center()
                .gap_x(px(CARD_GAP))
                .px(px(CARD_PAD_X + CARD_BORDER))
                .py(px(CARD_PAD_Y + CARD_BORDER))
                .rounded(RADIUS_DESKTOP.sm)
                .child(card_fill(card, selected, chosen, drag.target, theme))
                .children(pin)
                .child(title)
                .children(dot)
                .children(machine)
                .children(age)
                .when(card.branch.is_some() || card.automation, |row| {
                    row.flex_wrap().child(card_footer(card, theme))
                })
                .cursor_pointer()
                .on_click(
                    cx.listener(move |workspace, event: &gpui::ClickEvent, window, cx| {
                        workspace.select_card(&open, event.modifiers(), window, cx)
                    }),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|workspace, _, _, _| workspace.press_card()),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener({
                        let menu_id = menu_id.clone();
                        move |workspace, event: &gpui::MouseDownEvent, _, cx| {
                            workspace.open_session_menu(&menu_id, event.position, cx)
                        }
                    }),
                )
                .on_key_down(cx.listener(move |workspace, event, window, cx| {
                    if !card_focus.is_focused(window) {
                        return;
                    }
                    if activates(event) {
                        workspace.select_card(&open_key, event.keystroke.modifiers, window, cx);
                    } else if renames(event) {
                        workspace.start_session_rename(&menu_id, window, cx);
                    } else if deletes(event) {
                        workspace.delete_sessions(vec![menu_id.clone()], window, cx);
                    }
                }))
                .map(|row| drag::attach(row, &drag, cx))
                .debug_selector(|| named)
                .children(drag.target.then(|| drop_overlay(theme)))
                .children(ring)
                .into_any_element();
            div()
                .id(SharedString::from(format!("{}-card", selector(&item.key))))
                .group(HOVER_GROUP)
                .relative()
                .w_full()
                .child(row)
                .children(archive_focus.map(|focus| {
                    archive::button(card, &item.key, &focus, focused, theme, window, cx)
                }))
                .into_any_element()
        }
        Item::NewSession { project, folder_id } => {
            let (project, pressed) = (project.clone(), project.clone());
            let (folder_id, pressed_folder) = (folder_id.clone(), folder_id.clone());
            let ink = theme.text_tertiary;
            div()
                .id(id.clone())
                .named(Role::Button, "New session")
                .group(HOVER_GROUP)
                .relative()
                .track_button(&handle)
                .flex()
                .items_center()
                .gap(px(NEW_SESSION_GAP))
                .px(px(CARD_PAD_X + CARD_BORDER))
                .py(px(CARD_PAD_Y + CARD_BORDER))
                .rounded(RADIUS_DESKTOP.sm)
                .text_color(ink)
                .hover(|style| style.text_color(theme.text))
                .child(
                    row_fill()
                        .rounded(RADIUS_DESKTOP.sm)
                        .group_hover(HOVER_GROUP, |style| style.bg(theme.fill_control)),
                )
                .child(
                    Icon::new(HugeIcon::Plus, px(META_ICON), ink)
                        .group_hover_color(HOVER_GROUP, theme.text),
                )
                .child(
                    div()
                        .text_step(TITLE_TEXT)
                        .line_height(relative(TITLE_LEADING))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("New session"),
                )
                .on_click(cx.listener(move |workspace, _, window, cx| {
                    workspace.new_session_in_folder(project.clone(), folder_id.clone(), window, cx)
                }))
                .on_key_down(cx.listener(move |workspace, event, window, cx| {
                    if activates(event) {
                        workspace.new_session_in_folder(
                            pressed.clone(),
                            pressed_folder.clone(),
                            window,
                            cx,
                        );
                    }
                }))
                .map(|row| drag::attach(row, &drag, cx))
                .children(ring)
                .into_any_element()
        }
    };
    piece(
        item.piece,
        item.tint.as_ref(),
        &drag,
        dimmed,
        content,
        theme,
    )
}

#[cfg(all(test, target_os = "macos"))]
mod status_capture_tests;
#[cfg(test)]
mod tests;
