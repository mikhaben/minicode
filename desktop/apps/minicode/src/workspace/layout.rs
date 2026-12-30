use gpui::{
    AnyElement, ClickEvent, Context, CursorStyle, Div, DragMoveEvent, IntoElement, Pixels,
    SharedString, Window, div, prelude::*, px,
};
use minicode_app_client::rules::appearance_prefs::{
    PROJECT_RAIL_WIDTH_DEFAULT, PROJECT_RAIL_WIDTH_MAX, PROJECT_RAIL_WIDTH_MIN,
    normalize_project_rail_width, stored_flag, stored_number,
};
use minicode_app_client::rules::navigator::SessionSort;
use minicode_theme::Theme;
use minicode_ui::a11y::Named;
use minicode_ui::button::IconButtonTone;
use minicode_ui::icon::HugeIcon;
use minicode_ui::{IconButton, IconButtonSize, theme};

use super::{Menu, Workspace};
use crate::device::DeviceSettings;
use crate::nav;
use crate::rail::Ghost;
use crate::rail::{self, Sidebar};
use crate::settings::appearance::SessionsIn;

pub const PROJECT_RAIL_OPEN: &str = "monocode.projectRailOpen";
pub const SESSION_SIDEBAR_OPEN: &str = "monocode.sessionSidebarOpen";
pub const SIDE_PANEL_OPEN: &str = "minicode.sidePanelOpen";
pub const PROJECT_RAIL_WIDTH: &str = "monocode.projectRailWidth";
pub const SESSIONS_RAIL_WIDTH: &str = "minicode.sessionsRailWidth";
pub const SIDE_PANEL_WIDTH: &str = "minicode.sidePanelWidth";
pub const PANEL_MIN_WIDTH: f32 = 220.;
pub const PANEL_MAX_WIDTH: f32 = 640.;
pub const PANEL_DEFAULT_WIDTH: f32 = 288.;
const PANEL_TOGGLE: IconButtonSize = IconButtonSize::Medium;
const PANEL_TOGGLE_ICON: f32 = 14.;
const PROJECTS_TITLE: &str = "Projects";
const SESSIONS_TITLE: &str = "Sessions";
pub const MIN_WIDTH: f32 = 260.;
pub const MAX_WIDTH: f32 = 560.;
pub const DEFAULT_WIDTH: f32 = 260.;
const MAX_WINDOW_SHARE: f32 = 0.5;
const RAIL_MAX_WINDOW_SHARE: f32 = 0.35;
const SASH_WIDTH: f32 = 6.;

#[cfg(test)]
#[path = "nav_order_tests.rs"]
mod nav_order_tests;

pub struct Layout {
    pub rail_open: bool,
    pub sessions_open: bool,
    pub panel_open: bool,
    pub width: f32,
    pub rail_width: f32,
    pub sessions_width: f32,
    pub panel_width: f32,
    pub nav: nav::NavOrder,
    resizing: Option<(Sash, Pixels, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sash {
    Projects,
    Sessions,
    Column,
    Panel,
}

pub struct SashDrag;

impl Sash {
    fn name(self) -> &'static str {
        match self {
            Sash::Projects => "projects-sash",
            Sash::Sessions => "sessions-sash",
            Sash::Column => "column-sash",
            Sash::Panel => "panel-sash",
        }
    }

    pub fn clamp(self, value: f32, window_width: f32) -> f32 {
        match self {
            Sash::Projects => clamp_rail_width(value, window_width),
            Sash::Sessions | Sash::Column => clamp_width(value, window_width),
            Sash::Panel => clamp_panel_width(value, window_width),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Sash::Projects => "Resize project sidebar",
            Sash::Sessions => "Resize sessions sidebar",
            Sash::Column => "Resize sidebar",
            Sash::Panel => "Resize Explorer",
        }
    }

    fn default_width(self) -> f32 {
        match self {
            Sash::Projects => PROJECT_RAIL_WIDTH_DEFAULT as f32,
            Sash::Sessions | Sash::Column => DEFAULT_WIDTH,
            Sash::Panel => PANEL_DEFAULT_WIDTH,
        }
    }

    fn grows_leftward(self) -> bool {
        self == Sash::Panel
    }
}

fn flag(value: bool) -> &'static str {
    if value { "1" } else { "0" }
}

pub fn clamp_width(value: f32, window_width: f32) -> f32 {
    let max = MAX_WIDTH.min((window_width * MAX_WINDOW_SHARE).floor());
    value.round().max(MIN_WIDTH).min(max)
}

pub fn clamp_panel_width(value: f32, window_width: f32) -> f32 {
    let max = PANEL_MAX_WIDTH
        .min((window_width * MAX_WINDOW_SHARE).floor())
        .max(PANEL_MIN_WIDTH);
    value.round().clamp(PANEL_MIN_WIDTH, max)
}

pub fn clamp_rail_width(value: f32, window_width: f32) -> f32 {
    let max = (PROJECT_RAIL_WIDTH_MAX as f32).min((window_width * RAIL_MAX_WINDOW_SHARE).floor());
    value.round().max(PROJECT_RAIL_WIDTH_MIN as f32).min(max)
}

impl Layout {
    pub fn load(settings: &DeviceSettings) -> Layout {
        let open = |key| stored_flag(settings.get(key)).unwrap_or(true);
        Layout {
            rail_open: open(PROJECT_RAIL_OPEN),
            sessions_open: open(SESSION_SIDEBAR_OPEN),
            panel_open: stored_flag(settings.get(SIDE_PANEL_OPEN)).unwrap_or(false),
            width: DEFAULT_WIDTH,
            rail_width: normalize_project_rail_width(stored_number(
                settings.get(PROJECT_RAIL_WIDTH),
            )) as f32,
            sessions_width: stored_number(settings.get(SESSIONS_RAIL_WIDTH))
                .map_or(DEFAULT_WIDTH, |width| width as f32)
                .clamp(MIN_WIDTH, MAX_WIDTH),
            panel_width: stored_number(settings.get(SIDE_PANEL_WIDTH))
                .map_or(PANEL_DEFAULT_WIDTH, |width| width as f32)
                .clamp(PANEL_MIN_WIDTH, PANEL_MAX_WIDTH),
            nav: nav::NavOrder::load(settings),
            resizing: None,
        }
    }
}

impl Workspace {
    pub fn toggle_project_rail(&mut self, cx: &mut Context<Self>) {
        self.layout.rail_open = !self.layout.rail_open;
        self.close_rail_menu_on_scroll(cx);
        let saved = self
            .settings
            .set(PROJECT_RAIL_OPEN, flag(self.layout.rail_open));
        self.device_saved(saved, cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub fn toggle_session_sidebar(&mut self, cx: &mut Context<Self>) {
        if !self.sessions_in_rail(cx) {
            self.toggle_sessions_column(cx);
            return;
        }
        self.layout.panel_open = !self.layout.panel_open;
        let saved = self
            .settings
            .set(SIDE_PANEL_OPEN, flag(self.layout.panel_open));
        self.device_saved(saved, cx);
        cx.notify();
    }

    pub fn open_sessions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sessions_in_rail(cx) {
            if !self.layout.sessions_open {
                self.toggle_sessions_column(cx);
            }
            self.show_sidebar(Sidebar::Sessions, window, cx);
        }
        if self.decks.active_id().is_none() {
            self.open_home_draft(window, cx);
        } else if !self.deck_shown() {
            self.show_active(window, cx);
        }
        cx.notify();
    }

    pub fn toggle_sessions_column(&mut self, cx: &mut Context<Self>) {
        self.layout.sessions_open = !self.layout.sessions_open;
        let _closed = self.close_list_menus();
        let saved = self
            .settings
            .set(SESSION_SIDEBAR_OPEN, flag(self.layout.sessions_open));
        self.device_saved(saved, cx);
        cx.notify();
    }

    pub(super) fn sessions_in_rail(&self, cx: &gpui::App) -> bool {
        crate::settings::appearance::sessions_in(cx) == SessionsIn::Rail
    }

    pub(super) fn column_open(&self, cx: &gpui::App) -> bool {
        if self.sessions_in_rail(cx) {
            self.layout.panel_open
        } else {
            self.layout.sessions_open
        }
    }

    pub fn can_rail_back(&self) -> bool {
        self.settings_view.is_some() || self.decks.can_back() || !self.deck_shown()
    }

    pub fn can_rail_forward(&self) -> bool {
        self.decks.can_forward()
    }

    pub fn rail_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_rail_back() {
            return;
        }
        if self.settings_view.take().is_some() {
            self.sync_jobs_preview_visibility(cx);
            window.focus(&self.focus, cx);
            cx.notify();
        } else if self.deck_shown() {
            self.back(window, cx);
        } else {
            self.show_active(window, cx);
        }
    }

    pub fn rail_forward(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_rail_forward() {
            return;
        }
        let settings = self.settings_view.take().is_some();
        if self.decks.forward() || !self.deck_shown() {
            self.show_active(window, cx);
        } else if settings {
            self.sync_jobs_preview_visibility(cx);
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn width_of(&self, sash: Sash) -> f32 {
        match sash {
            Sash::Projects => self.layout.rail_width,
            Sash::Sessions => self.layout.sessions_width,
            Sash::Column => self.layout.width,
            Sash::Panel => self.layout.panel_width,
        }
    }

    fn set_width(&mut self, sash: Sash, width: f32, cx: &mut Context<Self>) {
        let slot = match sash {
            Sash::Projects => &mut self.layout.rail_width,
            Sash::Sessions => &mut self.layout.sessions_width,
            Sash::Column => &mut self.layout.width,
            Sash::Panel => &mut self.layout.panel_width,
        };
        if *slot != width {
            *slot = width;
            cx.notify();
        }
    }

    fn save_width(&mut self, sash: Sash, cx: &mut Context<Self>) {
        let key = match sash {
            Sash::Projects => PROJECT_RAIL_WIDTH,
            Sash::Sessions => SESSIONS_RAIL_WIDTH,
            Sash::Panel => SIDE_PANEL_WIDTH,
            Sash::Column => return,
        };
        let saved = self.settings.set(key, &self.width_of(sash).to_string());
        self.device_saved(saved, cx);
    }

    pub(super) fn sash(&self, sash: Sash, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let theme = *theme(cx);
        let dragging = self
            .layout
            .resizing
            .is_some_and(|(resizing, _, _)| resizing == sash);
        div()
            .id(sash.name())
            .debug_selector(|| sash.name().into())
            .named(gpui::Role::Splitter, sash.label())
            .absolute()
            .top_0()
            .bottom_0()
            .map(|handle| match sash.grows_leftward() {
                true => handle.left(px(-1.)),
                false => handle.right(px(-1.)),
            })
            .w(px(SASH_WIDTH))
            .cursor(CursorStyle::ResizeLeftRight)
            .map(|handle| match dragging {
                true => handle.bg(theme.fill_strong),
                false => handle.hover(|style| style.bg(theme.fill_control)),
            })
            .on_drag(SashDrag, |_, _, _, cx| {
                cx.stop_propagation();
                cx.new(|_| Ghost::none())
            })
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |workspace, event: &gpui::MouseDownEvent, _, cx| {
                    workspace.layout.resizing =
                        Some((sash, event.position.x, workspace.width_of(sash)));
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_drag_move::<SashDrag>(cx.listener(
                move |workspace, event: &DragMoveEvent<SashDrag>, window, cx| {
                    let Some((resizing, start, from)) = workspace.layout.resizing else {
                        return;
                    };
                    if resizing != sash {
                        return;
                    }
                    let moved = f32::from(event.event.position.x - start);
                    let moved = if sash.grows_leftward() { -moved } else { moved };
                    let width = sash.clamp(from + moved, f32::from(window.viewport_size().width));
                    workspace.set_width(sash, width, cx);
                },
            ))
            .on_click(
                cx.listener(move |workspace, event: &ClickEvent, window, cx| {
                    if event.click_count() == 2 {
                        let width = sash.clamp(
                            sash.default_width(),
                            f32::from(window.viewport_size().width),
                        );
                        workspace.set_width(sash, width, cx);
                        workspace.save_width(sash, cx);
                    }
                }),
            )
    }

    pub(crate) fn press_nav(
        &mut self,
        action: nav::NavAction,
        shown: &[nav::NavAction],
        gap: f32,
        y: Pixels,
    ) {
        self.layout.nav.press(action, shown, gap, y);
    }

    pub(crate) fn move_nav(&mut self, y: Pixels, cx: &mut Context<Self>) {
        if self.layout.nav.moved(y, cx.background_executor().now()) {
            cx.notify();
        }
    }

    pub(crate) fn drop_nav(&mut self, cx: &mut Context<Self>) {
        if self.layout.nav.release(cx.background_executor().now()) {
            let saved = self.layout.nav.save(&mut self.settings);
            self.device_saved(saved, cx);
            cx.notify();
        }
    }

    pub(super) fn render_nav(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.layout.nav.settle(cx);
        let new_open = matches!(self.menu, Some(Menu::New { .. }));
        let in_rail = self.sessions_in_rail(cx);
        if !self.layout.rail_open || in_rail || self.narrow.sort != SessionSort::Project {
            self.follow_project_diff_stats(Default::default(), cx);
        }
        if !self.layout.rail_open {
            let rail = nav::compact_rail(
                nav::CompactState {
                    order: &self.layout.nav,
                    new_open,
                    inbox_open: self.inbox.is_some(),
                    inbox_unseen: self.inbox_unseen(cx),
                    automations_dot: self.automations_dot(cx),
                    notes_open: self.notes.open,
                    automations_open: self.automations.is_some(),
                    jobs_open: self.jobs.is_some(),
                    sessions_shown: self.deck_shown(),
                    new_anchor: &self.new_anchor,
                    title_bar_above: self.title_bar_above(cx),
                },
                theme,
                window,
                cx,
            )
            .into_any_element();
            return div()
                .flex_none()
                .h_full()
                .bg(crate::glass::pane_fill(theme, self.glass))
                .child(rail)
                .into_any_element();
        }
        let sessions = in_rail.then(|| {
            nav::session_group(Some(self.sessions_title()))
                .child(self.session_rows(theme, window, cx))
                .into_any_element()
        });
        let narrow = self.header_buttons(theme, cx);
        let sash = if in_rail {
            Sash::Sessions
        } else {
            Sash::Projects
        };
        let rail = nav::nav_rail(
            nav::NavState {
                width: self.width_of(sash),
                order: &self.layout.nav,
                sessions,
                projects: (!in_rail && self.narrow.sort == SessionSort::Project).then(|| {
                    nav::ProjectsView {
                        model: self.rail_model(cx),
                        renaming: self
                            .projects_ui
                            .renaming
                            .as_ref()
                            .map(|renaming| (renaming.id.clone(), renaming.field.clone())),
                        inactive: !self.deck_shown(),
                    }
                }),
                can_back: self.can_rail_back(),
                can_forward: self.can_rail_forward(),
                new_open,
                notes_open: self.notes.open,
                automations_open: self.automations.is_some(),
                jobs_open: self.jobs.is_some(),
                selected: self.bucket,
                counts: &self.counts,
                new_anchor: &self.new_anchor,
                scope: self.scope_trigger(cx),
                inbox_open: self.inbox.is_some(),
                inbox_unseen: self.inbox_unseen(cx),
                automations_dot: self.automations_dot(cx),
                narrow,
            },
            theme,
            window,
            cx,
        );
        div()
            .relative()
            .flex()
            .flex_none()
            .h_full()
            .bg(crate::glass::pane_fill(theme, self.glass))
            .child(rail)
            .child(self.sash(sash, cx))
            .into_any_element()
    }

    pub(super) fn title_bar_above(&self, cx: &gpui::App) -> bool {
        cfg!(target_os = "macos")
            && !self.layout.rail_open
            && self.deck_shown()
            && self.title_tab_strip_visible(cx)
    }

    pub(super) fn sessions_title(&self) -> SharedString {
        self.selection_title()
            .unwrap_or(SharedString::new_static(match self.narrow.sort {
                SessionSort::Project => PROJECTS_TITLE,
                SessionSort::Priority => SESSIONS_TITLE,
            }))
    }

    pub(super) fn scope_button(
        &self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let trigger = self.scope_trigger(cx)?;
        Some(nav::scope_trigger(trigger, theme, window, cx).into_any_element())
    }

    fn problems_alone(problems: Vec<Div>, theme: &Theme) -> AnyElement {
        div()
            .absolute()
            .bottom_0()
            .left_0()
            .w(px(DEFAULT_WIDTH))
            .bg(theme.bg)
            .children(problems)
            .into_any_element()
    }

    fn visits(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        (!self.layout.rail_open && !self.title_bar_above(cx)).then(|| {
            nav::visit_header(self.can_rail_back(), self.can_rail_forward(), theme, cx)
                .into_any_element()
        })
    }

    pub(super) fn render_column(
        &mut self,
        problems: Vec<Div>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.sessions_in_rail(cx) {
            return self.render_docked_sessions(problems, theme, window, cx);
        }
        if !self.deck_shown() || !self.layout.sessions_open {
            return Self::problems_alone(problems, theme);
        }
        let sidebar = self.shown_sidebar(cx);
        let header = rail::column_header(
            nav::HEADER_HEIGHT,
            rail::tabs(false),
            sidebar,
            self.changes_counts(),
            px(self.layout.width),
            None,
            theme,
            window,
            cx,
        );
        let rows = if sidebar == Sidebar::Sessions && !self.layout.rail_open {
            let list = self.session_rows(theme, window, cx);
            let scope = self.scope_button(theme, window, cx);
            nav::rail_sessions(
                nav::RailSessions {
                    title: None,
                    failures: Vec::new(),
                    list,
                },
                scope,
                self.header_buttons(theme, cx),
                theme,
            )
            .into_any_element()
        } else {
            self.panel_rows(sidebar, theme, window, cx)
        };
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.layout.width))
            .h_full()
            .bg(crate::glass::body_fill(theme, self.glass, cx))
            .border_r_1()
            .border_color(theme.stroke_separator)
            .children(self.visits(theme, cx))
            .child(header)
            .children(self.load_failure_lines(theme))
            .child(rows)
            .children(problems)
            .child(self.sash(Sash::Column, cx))
            .into_any_element()
    }

    fn render_docked_sessions(
        &mut self,
        problems: Vec<Div>,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.layout.rail_open || !self.deck_shown() {
            return Self::problems_alone(problems, theme);
        }
        let list = self.session_rows(theme, window, cx);
        let scope = self.scope_button(theme, window, cx);
        let sessions = nav::rail_sessions(
            nav::RailSessions {
                title: Some(self.sessions_title()),
                failures: self.load_failure_lines(theme),
                list,
            },
            scope,
            self.header_buttons(theme, cx),
            theme,
        );
        div()
            .relative()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(self.layout.sessions_width))
            .h_full()
            .bg(crate::glass::pane_fill(theme, self.glass))
            .border_r_1()
            .border_color(theme.stroke_separator)
            .children(self.visits(theme, cx))
            .child(sessions)
            .children(problems)
            .child(self.sash(Sash::Sessions, cx))
            .into_any_element()
    }

    pub(super) fn page_title_inset(&self) -> f32 {
        if cfg!(target_os = "macos") && !self.layout.rail_open {
            nav::PAGE_TITLE_INSET
        } else {
            0.
        }
    }

    pub(super) fn sync_page_title_inset(&mut self, cx: &mut Context<Self>) {
        let inset = self.page_title_inset();
        if let Some(inbox) = self.inbox().cloned() {
            inbox.update(cx, |inbox, _| inbox.title_inset = inset);
        }
        if let Some(view) = self.automations_view() {
            view.update(cx, |view, _| view.title_inset = inset);
        }
        if let Some(view) = self.jobs_view() {
            view.update(cx, |view, _| view.title_inset = inset);
        }
        if let Some(notes) = self.notes.view.clone() {
            notes.update(cx, |notes, _| notes.title_inset = inset);
        }
    }

    pub(super) fn side_panel_shown(&self, cx: &gpui::App) -> bool {
        self.sessions_in_rail(cx) && self.layout.panel_open && self.deck_shown()
    }

    pub(super) fn panel_toggle(&self, cx: &mut Context<Self>) -> AnyElement {
        IconButton::new(
            "toggle-explorer",
            HugeIcon::PanelRight,
            px(PANEL_TOGGLE_ICON),
            crate::shortcuts::with_shortcut("Toggle Explorer", "App: Toggle Session Sidebar", cx),
        )
        .size(PANEL_TOGGLE)
        .tone(if self.layout.panel_open {
            IconButtonTone::Active
        } else {
            IconButtonTone::Quiet
        })
        .on_click(cx.listener(|workspace, _, _, cx| workspace.toggle_session_sidebar(cx)))
        .into_any_element()
    }

    pub(super) fn closed_panel_toggle(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        (self.sessions_in_rail(cx) && !self.layout.panel_open && self.deck_shown())
            .then(|| self.panel_toggle(cx))
    }

    pub(super) fn render_side_panel(
        &mut self,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.side_panel_shown(cx) {
            return None;
        }
        let sidebar = self.shown_sidebar(cx);
        let toggle = self.panel_toggle(cx);
        let header = rail::column_header(
            nav::HEADER_HEIGHT,
            rail::tabs(true),
            sidebar,
            self.changes_counts(),
            px(self.layout.panel_width),
            Some((PANEL_TOGGLE.side(), toggle)),
            theme,
            window,
            cx,
        );
        let rows = self.panel_rows(sidebar, theme, window, cx);
        Some(
            div()
                .id("side-panel")
                .debug_selector(|| "side-panel".to_owned())
                .named(gpui::Role::Region, "Explorer")
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(self.layout.panel_width))
                .h_full()
                .bg(crate::glass::body_fill(theme, self.glass, cx))
                .border_l_1()
                .border_color(theme.stroke_separator)
                .child(header)
                .child(rows)
                .child(self.sash(Sash::Panel, cx))
                .into_any_element(),
        )
    }

    pub(super) fn end_column_resize(&mut self, cx: &mut Context<Self>) {
        let Some((sash, _, _)) = self.layout.resizing.take() else {
            return;
        };
        self.save_width(sash, cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, MouseButton, TestAppContext, point};

    use super::*;
    use crate::shortcuts::Invoke;
    use crate::workspace::narrow::tests::{open, open_explorer};

    fn invoke(command: &str) -> Invoke {
        Invoke {
            command: command.into(),
        }
    }

    #[gpui::test]
    fn with_the_rail_collapsed_the_title_tabs_span_above_the_compact_rail_with_the_visit_arrows(
        cx: &mut TestAppContext,
    ) {
        let (workspace, cx, _data) = open(cx);
        workspace.update_in(cx, |workspace, window, cx| {
            let row = workspace
                .sessions
                .rows()
                .next()
                .cloned()
                .expect("a session row");
            workspace.open(&row, window, cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("compact-title-nav").is_none());
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.invoke(&invoke("App: Toggle Sidebar"), window, cx)
        });
        cx.run_until_parked();
        let rail = cx.debug_bounds("compact-rail").expect("the compact rail");
        if !cfg!(target_os = "macos") {
            assert!(cx.debug_bounds("compact-title-nav").is_none());
            assert_eq!(rail.origin.y, px(0.));
            return;
        }
        let arrows = cx
            .debug_bounds("compact-title-nav")
            .expect("the visit arrows");
        assert_eq!(arrows.origin.x, px(0.));
        assert!(arrows.size.width > px(70.));
        assert!(arrows.origin.y >= px(0.) && arrows.bottom() <= px(nav::HEADER_HEIGHT));
        assert_eq!(rail.origin.y, px(nav::HEADER_HEIGHT));
        cx.simulate_a11y_activation();
        cx.update(|window, cx| {
            window.refresh();
            window.simulate_next_frame(cx);
        });
        let named = cx.update(|window, _| {
            minicode_ui::a11y::Tree::read(window).is_some_and(|tree| {
                tree.controls().iter().any(|control| {
                    control.role == "Navigation" && control.name == "Project shortcuts"
                })
            })
        });
        assert!(
            named,
            "the compact rail is the Project shortcuts navigation"
        );
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.invoke(&invoke("App: Toggle Sidebar"), window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("compact-title-nav").is_none());
    }

    #[gpui::test]
    fn the_toggles_hide_the_rail_and_the_column_and_remember_it(cx: &mut TestAppContext) {
        let (workspace, cx, data) = open_explorer(cx);
        assert!(cx.debug_bounds("compact-rail").is_none());
        assert!(cx.debug_bounds("column-sash").is_some());
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.invoke(&invoke("App: Toggle Sidebar"), window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("compact-rail").is_some());
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.invoke(&invoke("App: Toggle Session Sidebar"), window, cx)
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("column-sash").is_none());
        let stored = DeviceSettings::load(data.path());
        assert_eq!(stored.get(PROJECT_RAIL_OPEN), Some("0"));
        assert_eq!(stored.get(SESSION_SIDEBAR_OPEN), Some("0"));
        let reloaded = Layout::load(&stored);
        assert!(!reloaded.rail_open && !reloaded.sessions_open);
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_project_rail(cx);
            workspace.toggle_session_sidebar(cx);
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("compact-rail").is_none());
        assert!(cx.debug_bounds("column-sash").is_some());
        assert_eq!(
            DeviceSettings::load(data.path()).get(PROJECT_RAIL_OPEN),
            Some("1")
        );
    }

    #[gpui::test]
    fn the_sashes_drag_the_rail_and_column_within_their_limits_and_a_double_click_resets_them(
        cx: &mut TestAppContext,
    ) {
        let (workspace, cx, data) = open_explorer(cx);
        let viewport = cx.update(|window, _| f32::from(window.viewport_size().width));
        let drag = |cx: &mut gpui::VisualTestContext, by: f32| drag_sash(cx, "column-sash", by);
        let width = |cx: &mut gpui::VisualTestContext| {
            workspace.read_with(cx, |workspace, _| workspace.layout.width)
        };
        drag(cx, 60.);
        assert_eq!(width(cx), clamp_width(DEFAULT_WIDTH + 60., viewport));
        assert!(width(cx) > DEFAULT_WIDTH, "a {viewport} wide window");
        drag(cx, 2000.);
        assert_eq!(width(cx), clamp_width(MAX_WIDTH, viewport));
        drag(cx, -2000.);
        assert_eq!(width(cx), MIN_WIDTH);
        drag(cx, 40.);
        double_click(cx, "column-sash");
        assert_eq!(width(cx), DEFAULT_WIDTH);
        assert!(workspace.read_with(cx, |workspace, _| workspace.layout.resizing.is_none()));

        let rail = |cx: &mut gpui::VisualTestContext| {
            workspace.read_with(cx, |workspace, _| workspace.layout.rail_width)
        };
        assert_eq!(rail(cx), 200.);
        drag_sash(cx, "projects-sash", 40.);
        assert_eq!(rail(cx), clamp_rail_width(240., viewport));
        assert!(rail(cx) > 200.);
        let saved = DeviceSettings::load(data.path());
        assert_eq!(
            saved.get(PROJECT_RAIL_WIDTH),
            Some(rail(cx).to_string().as_str())
        );
        assert_eq!(Layout::load(&saved).rail_width, rail(cx));
        drag_sash(cx, "projects-sash", -2000.);
        assert_eq!(rail(cx), 180.);
        double_click(cx, "projects-sash");
        assert_eq!(rail(cx), 200.);
        assert_eq!(
            DeviceSettings::load(data.path()).get(PROJECT_RAIL_WIDTH),
            Some("200")
        );
    }

    #[gpui::test]
    fn the_panel_sash_widens_the_explorer_leftward_and_a_double_click_resets_it(
        cx: &mut TestAppContext,
    ) {
        let (workspace, cx, data) = open(cx);
        workspace.update(cx, |workspace, cx| workspace.toggle_session_sidebar(cx));
        cx.run_until_parked();
        let viewport = cx.update(|window, _| f32::from(window.viewport_size().width));
        let width = |cx: &mut gpui::VisualTestContext| {
            workspace.read_with(cx, |workspace, _| workspace.layout.panel_width)
        };
        assert_eq!(width(cx), PANEL_DEFAULT_WIDTH);
        drag_sash(cx, "panel-sash", -60.);
        assert_eq!(
            width(cx),
            PANEL_DEFAULT_WIDTH + 60.,
            "dragging left widens it"
        );
        let saved = DeviceSettings::load(data.path());
        assert_eq!(saved.get(SIDE_PANEL_WIDTH), Some("348"));
        assert_eq!(Layout::load(&saved).panel_width, 348.);
        drag_sash(cx, "panel-sash", -4000.);
        assert_eq!(width(cx), clamp_panel_width(PANEL_MAX_WIDTH, viewport));
        drag_sash(cx, "panel-sash", 4000.);
        assert_eq!(width(cx), PANEL_MIN_WIDTH);
        double_click(cx, "panel-sash");
        assert_eq!(width(cx), PANEL_DEFAULT_WIDTH);
    }

    fn double_click(cx: &mut gpui::VisualTestContext, selector: &'static str) {
        let at = cx.debug_bounds(selector).expect("the sash").center();
        for count in [1, 2] {
            cx.simulate_event(gpui::MouseDownEvent {
                position: at,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: count,
                first_mouse: false,
            });
            cx.simulate_event(gpui::MouseUpEvent {
                position: at,
                modifiers: Modifiers::none(),
                button: MouseButton::Left,
                click_count: count,
            });
        }
        cx.run_until_parked();
    }

    fn drag_sash(cx: &mut gpui::VisualTestContext, selector: &'static str, by: f32) {
        let from = cx.debug_bounds(selector).expect("the sash").center();
        let to = point(from.x + px(by), from.y);
        cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(
            point(from.x + px(by.signum() * 3.), from.y),
            MouseButton::Left,
            Modifiers::none(),
        );
        cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn back_leaves_notes_before_stepping_through_visits(cx: &mut TestAppContext) {
        let (workspace, cx, _data) = open(cx);
        assert!(!workspace.read_with(cx, |workspace, _| workspace.can_rail_back()));
        workspace.update(cx, |workspace, _| workspace.notes.open = true);
        assert!(workspace.read_with(cx, |workspace, _| workspace.can_rail_back()));
        workspace.update_in(cx, |workspace, window, cx| workspace.rail_back(window, cx));
        assert!(!workspace.read_with(cx, |workspace, _| workspace.notes.open));
    }

    #[test]
    fn the_column_stays_between_260_and_560_and_never_takes_more_than_half_the_window() {
        assert_eq!(clamp_width(100., 2000.), 260.);
        assert_eq!(clamp_width(333.4, 2000.), 333.);
        assert_eq!(clamp_width(900., 2000.), 560.);
        assert_eq!(clamp_width(500., 800.), 400.);
        assert_eq!(clamp_width(300., 400.), 200.);
        assert_eq!(clamp_rail_width(100., 2000.), 180.);
        assert_eq!(clamp_rail_width(500., 2000.), 360.);
        assert_eq!(clamp_rail_width(300., 800.), 280.);
        assert_eq!(clamp_panel_width(100., 2000.), 220.);
        assert_eq!(clamp_panel_width(900., 2000.), 640.);
        assert_eq!(clamp_panel_width(500., 800.), 400.);
        assert_eq!(clamp_panel_width(300., 400.), 220.);
    }
}
