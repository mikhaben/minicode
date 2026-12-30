use super::*;
use crate::window::TitlebarDrag;
use minicode_ui::a11y::Named;
use minicode_ui::focus::TracksButton;
use minicode_ui::type_scale::{LABEL_LEADING, PX_12, PX_13, TextStep, TypeScaled};

const TABS_PAD_X: f32 = 8.;
const TAB_HEIGHT: f32 = 24.;
const TAB_TEXT: TextStep = PX_12;
const NOTE_TEXT: TextStep = PX_12;
pub const HEADER_BUTTON_ICON: f32 = 12.;
const TAB_GAP: f32 = 1.;
const TAB_PAD_X: f32 = 6.;
const STAT_TEXT: f32 = 11.;
const STAT_GAP_EM: f32 = 0.55;
const STAT_COMMA_PULL: f32 = 1.;

pub const NO_PROJECT_FOLDER: &str = "No project folder";
pub type Tab = (&'static str, &'static str, Sidebar);
const EXPLORER_TABS: [Tab; 4] = [
    ("tab-sessions", "Sessions", Sidebar::Sessions),
    ("tab-explorer", "Explorer", Sidebar::Explorer),
    ("tab-changes", "Changes", Sidebar::Changes),
    ("tab-history", "History", Sidebar::History),
];

pub fn tabs(sessions_in_rail: bool) -> &'static [Tab] {
    if sessions_in_rail {
        &EXPLORER_TABS[1..]
    } else {
        &EXPLORER_TABS
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Sidebar {
    #[default]
    Sessions,
    Explorer,
    Changes,
    History,
}

fn narrow_button(
    menu: NarrowMenu,
    lit: bool,
    anchor: &AnchorSlot,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let (id, glyph, label) = match menu {
        NarrowMenu::Filter => ("filter-sessions", HugeIcon::ListFilter, "Filter sessions"),
        NarrowMenu::Group => ("group-sessions", HugeIcon::ArrowUpDown, "Group by"),
    };
    div()
        .relative()
        .flex_none()
        .rounded(RADIUS_DESKTOP.sm)
        .when(lit, |slot| slot.bg(theme.fill_selected))
        .child(
            IconButton::new(id, glyph, px(HEADER_BUTTON_ICON), label)
                .size(minicode_ui::IconButtonSize::Medium)
                .tone(if lit {
                    IconButtonTone::Active
                } else {
                    IconButtonTone::Quiet
                })
                .on_click(
                    cx.listener(move |workspace, _, _, cx| workspace.toggle_narrow_menu(menu, cx)),
                ),
        )
        .child(anchor.probe())
}

fn roving_tab(index: usize, count: usize, key: &str) -> Option<usize> {
    match key {
        "right" => Some((index + 1) % count),
        "left" => Some((index + count - 1) % count),
        "home" => Some(0),
        "end" => Some(count - 1),
        _ => None,
    }
}

pub fn changes_label(counts: Option<(u64, u64)>) -> String {
    let Some((additions, deletions)) = counts else {
        return "Changes".to_owned();
    };
    std::iter::once("Changes".to_owned())
        .chain((additions > 0).then(|| format!("+{additions}")))
        .chain((deletions > 0).then(|| format!("-{deletions}")))
        .collect::<Vec<_>>()
        .join(" ")
}

fn stat_words((additions, deletions): (u64, u64)) -> String {
    let grouped = minicode_source_control::diff_view::grouped;
    [
        (additions > 0).then(|| format!("+{}", grouped(additions))),
        (deletions > 0).then(|| format!("-{}", grouped(deletions))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" ")
}

fn tight_number(value: u64) -> impl IntoElement {
    let grouped = minicode_source_control::diff_view::grouped(value);
    let mut parts = grouped.split(',');
    let first = parts.next().unwrap_or_default().to_owned();
    div().flex().child(first).children(parts.map(|part| {
        div()
            .flex()
            .child(div().mr(px(-STAT_COMMA_PULL)).child(","))
            .child(part.to_owned())
    }))
}

fn stat_size(text: &str, commas: usize, available: gpui::Pixels, window: &Window) -> gpui::Pixels {
    let mut font = window.text_style().font();
    font.weight = FontWeight::SEMIBOLD;
    font.features = tabular_nums();
    let run = gpui::TextRun {
        len: text.len(),
        font,
        color: gpui::Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let measured = window
        .text_system()
        .shape_line(
            SharedString::from(text.to_owned()),
            px(STAT_TEXT),
            &[run],
            None,
        )
        .width
        - px(STAT_COMMA_PULL * commas as f32);
    if measured <= available || measured <= px(0.) {
        px(STAT_TEXT)
    } else {
        px(STAT_TEXT) * (available / measured)
    }
}

fn diff_stat(
    (additions, deletions): (u64, u64),
    available: gpui::Pixels,
    theme: &Theme,
    window: &Window,
) -> impl IntoElement + use<> {
    let words = stat_words((additions, deletions));
    let commas = words.matches(',').count();
    let size = stat_size(&words, commas, available, window);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(size * STAT_GAP_EM)
        .whitespace_nowrap()
        .text_size(size)
        .font_weight(FontWeight::SEMIBOLD)
        .font_features(tabular_nums())
        .children((additions > 0).then(|| {
            div()
                .flex()
                .text_color(theme.done)
                .child("+")
                .child(tight_number(additions))
        }))
        .children((deletions > 0).then(|| {
            div()
                .flex()
                .text_color(theme.failed)
                .child("-")
                .child(tight_number(deletions))
        }))
}

pub const COLLAPSE_ALL: &str = "Collapse all";
pub const EXPAND_ALL: &str = "Expand all";

pub fn fold_projects_button(all_folded: bool, cx: &mut Context<Workspace>) -> AnyElement {
    let (glyph, label) = if all_folded {
        (HugeIcon::UnfoldVertical, EXPAND_ALL)
    } else {
        (HugeIcon::FoldVertical, COLLAPSE_ALL)
    };
    IconButton::new("fold-projects", glyph, px(HEADER_BUTTON_ICON), label)
        .size(minicode_ui::IconButtonSize::Medium)
        .tone(IconButtonTone::Quiet)
        .on_click(cx.listener(|workspace, _, _, cx| workspace.fold_all_projects(cx)))
        .into_any_element()
}

pub fn narrow_buttons(
    narrow: &Narrow,
    fold: Option<AnyElement>,
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> Vec<AnyElement> {
    let narrow = [
        narrow_button(
            NarrowMenu::Filter,
            narrow.menu == Some(NarrowMenu::Filter) || narrow.filters.is_active(),
            &narrow.filter_anchor,
            theme,
            cx,
        )
        .into_any_element(),
        narrow_button(
            NarrowMenu::Group,
            narrow.menu == Some(NarrowMenu::Group),
            &narrow.group_anchor,
            theme,
            cx,
        )
        .into_any_element(),
    ];
    fold.into_iter().chain(narrow).collect()
}

#[expect(
    clippy::too_many_arguments,
    reason = "the rail column header draws from its tabs, sidebar, change counts, width and trailing control"
)]
pub fn column_header(
    header_height: f32,
    tabs: &'static [Tab],
    sidebar: Sidebar,
    changes: Option<(u64, u64)>,
    width: gpui::Pixels,
    trailing: Option<(gpui::Pixels, AnyElement)>,
    theme: &Theme,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) -> impl IntoElement + use<> {
    let trailing_width = trailing
        .as_ref()
        .map_or(px(0.), |(width, _)| *width + px(TAB_GAP));
    let tab_width =
        (width - trailing_width - px(2. * TABS_PAD_X + TAB_GAP * (tabs.len() - 1) as f32))
            / tabs.len() as f32
            - px(2. * TAB_PAD_X);
    let handles = tabs
        .iter()
        .map(|&(id, _, _)| focus::tab_stop(ElementId::Name(id.into()), window, cx))
        .collect::<Vec<_>>();
    let count = tabs.len();
    let strip = tabs
        .iter()
        .enumerate()
        .map(|(index, &(id, label, target))| {
            let active = sidebar == target;
            let counts = changes.filter(|_| target == Sidebar::Changes);
            let name = if target == Sidebar::Changes {
                changes_label(counts)
            } else {
                label.to_owned()
            };
            let id = ElementId::Name(id.into());
            let handle = handles[index].clone();
            let ring = handle
                .is_focus_visible(window)
                .then(|| focus::ring(RADIUS_DESKTOP.sm, px(0.), theme.accent));
            let roving = handles.clone();
            let selector = tabs[index].0;
            div()
                .id(id)
                .debug_selector(move || selector.to_owned())
                .named(Role::Tab, SharedString::from(name))
                .aria_selected(active)
                .relative()
                .track_button(&handle)
                .on_key_down(
                    cx.listener(move |workspace, event: &KeyDownEvent, window, cx| {
                        let Some(next) = roving_tab(index, count, &event.keystroke.key) else {
                            return;
                        };
                        cx.stop_propagation();
                        workspace.show_sidebar(tabs[next].2, window, cx);
                        roving[next].focus(window, cx);
                    }),
                )
                .flex()
                .flex_auto()
                .min_w_0()
                .items_center()
                .justify_center()
                .h(px(TAB_HEIGHT))
                .px(px(TAB_PAD_X))
                .rounded(RADIUS_DESKTOP.sm)
                .text_step(TAB_TEXT)
                .line_height(relative(1.))
                .when(active, |tab| {
                    tab.bg(theme.fill_selected).text_color(theme.text)
                })
                .when(!active, |tab| {
                    tab.text_color(theme.text_tertiary).on_click(cx.listener(
                        move |workspace, _, window, cx| workspace.show_sidebar(target, window, cx),
                    ))
                })
                .map(|tab| match counts {
                    Some(counts) => tab
                        .overflow_hidden()
                        .tooltip(minicode_ui::tooltip::tooltip(format!(
                            "{} uncommitted",
                            stat_words(counts)
                        )))
                        .child(diff_stat(counts, tab_width, theme, window)),
                    None => tab.child(
                        div()
                            .debug_selector(move || format!("{selector}-label"))
                            .truncate()
                            .line_height(relative(LABEL_LEADING))
                            .child(label),
                    ),
                })
                .children(ring)
        })
        .collect::<Vec<_>>();
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(TAB_GAP))
        .h(px(header_height))
        .px(px(TABS_PAD_X))
        .border_b_1()
        .border_color(theme.stroke_separator)
        .titlebar_drag()
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(TAB_GAP))
                .outside_titlebar_drag()
                .children(strip),
        )
        .children(trailing.map(|(_, element)| {
            div()
                .flex()
                .flex_none()
                .outside_titlebar_drag()
                .child(element)
        }))
}

const EMPTY_MESSAGE: &str = "Sessions you start will show up here";
const EMPTY_TEXT: TextStep = PX_13;
const EMPTY_LEADING: f32 = 1.625;
const EMPTY_GAP: f32 = 20.;
const EMPTY_PAD_X: f32 = 24.;
const EMPTY_PAD_Y: f32 = 40.;
const EMPTY_ART_WIDTH: f32 = 96.;
const GLOW_OPACITY: f32 = 0.4;

const TERMINAL: [&str; 12] = [
    "..############..",
    ".##..........##.",
    ".#............#.",
    ".#..#.........#.",
    ".#...#...###..#.",
    ".#..#....###..#.",
    ".#............#.",
    ".#............#.",
    ".##..........##.",
    "..############..",
    "......####......",
    "....########....",
];

const GLOW: [&str; 12] = [
    "#.#..........#.#",
    "................",
    "#..............#",
    "................",
    "................",
    "................",
    "................",
    "#..............#",
    "................",
    "#.#..........#.#",
    "................",
    "..#..........#..",
];

fn pixels(grid: &[&str], cell: f32, opacity: f32, theme: &Theme) -> Vec<gpui::Div> {
    grid.iter()
        .enumerate()
        .flat_map(|(row, line)| {
            line.char_indices()
                .filter(|(_, mark)| *mark == '#')
                .map(move |(column, _)| (row, column))
        })
        .map(|(row, column)| {
            div()
                .absolute()
                .left(px(column as f32 * cell))
                .top(px(row as f32 * cell))
                .size(px(cell))
                .bg(theme.text_faint)
                .opacity(opacity)
        })
        .collect()
}

pub fn narrowed_empty(message: &'static str, theme: &Theme) -> impl IntoElement + use<> {
    div()
        .px(px(12.))
        .py(px(8.))
        .text_step(NOTE_TEXT)
        .text_color(theme.text_tertiary)
        .child(message)
}

pub fn no_project_folder(theme: &Theme) -> impl IntoElement + use<> {
    div()
        .debug_selector(|| NO_PROJECT_FOLDER.to_owned())
        .px(px(12.))
        .py(px(8.))
        .text_step(NOTE_TEXT)
        .text_color(theme.text_tertiary)
        .child(NO_PROJECT_FOLDER)
}

pub fn empty_sessions(theme: &Theme) -> impl IntoElement + use<> {
    let columns = TERMINAL[0].len() as f32;
    let cell = EMPTY_ART_WIDTH / columns;
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(px(EMPTY_GAP))
        .px(px(EMPTY_PAD_X))
        .py(px(EMPTY_PAD_Y))
        .child(
            div()
                .text_center()
                .text_step(EMPTY_TEXT)
                .line_height(relative(EMPTY_LEADING))
                .text_color(theme.text_tertiary)
                .child(EMPTY_MESSAGE),
        )
        .child(
            div()
                .relative()
                .w(px(EMPTY_ART_WIDTH))
                .h(px(cell * TERMINAL.len() as f32))
                .children(pixels(&GLOW, cell, GLOW_OPACITY, theme))
                .children(pixels(&TERMINAL, cell, 1., theme)),
        )
}
