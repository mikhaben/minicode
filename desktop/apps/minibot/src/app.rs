mod actions;
#[cfg(all(test, target_os = "macos"))]
pub(crate) mod animation_perf_tests;
#[cfg(all(test, target_os = "macos"))]
mod drop_light_tests;
mod header;
mod view;

#[cfg(test)]
#[path = "control_audit.rs"]
mod control_audit;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

#[path = "notify_host.rs"]
pub(crate) mod notify_host;
#[path = "settings_host.rs"]
mod settings_host;

#[path = "capture_home.rs"]
pub(crate) mod capture_home;
#[path = "capture_routes.rs"]
mod capture_routes;
#[cfg(test)]
#[path = "drafts_journey.rs"]
mod drafts_journey;
#[cfg(test)]
#[path = "escape_journey.rs"]
mod escape_journey;
#[path = "home_screen.rs"]
mod home_screen;
#[cfg(test)]
#[path = "journey_app.rs"]
mod journey_app;
#[path = "preparing.rs"]
mod preparing;
#[path = "rail_host.rs"]
mod rail_host;
#[path = "search_host.rs"]
mod search_host;
#[cfg(test)]
#[path = "search_journey.rs"]
mod search_journey;

use gpui::{
    App, BoxShadow, ClickEvent, Context, CursorStyle, DispatchPhase, Entity, FocusHandle,
    FontWeight, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Render, SharedString, Styled, Subscription, Task, Window,
    WindowAppearance, canvas, div, point, prelude::*, px,
};
use jiff::tz::TimeZone;
use minibot_native::rail_layout::{
    RAIL_FOLDED, RAIL_RESET, RAIL_STEP, RailState, rail_folded, rail_width,
};
use minibot_native::settings::appearance::FeedWidth;
use minibot_native::settings::{DefaultModels, DevicePreferences, DeviceStore};
use minibot_native::side_chats::{SideKey, column_bounds, stored_share};
use minicode_app_client::rules::requests::TurnRequest;
use minicode_launch::{Launch, Screenshot};
use minicode_platform::date::SystemDateText;
use minicode_platform::{TrafficLights, place_traffic_lights};
use minicode_theme::{MiniMode, MiniTokens};
use minicode_ui::split::{PaneTree, SashLook, SplitDir, split_view};
use minicode_ui::{Backdrop, FieldColors, Icon, LucideIcon, backdrop, minibot_tokens, screenshot};
use tokio::runtime::Runtime;

use crate::cards;
use crate::composer::{Composer, DraftStore};
use crate::conversation::{AwayChanged, Conversation, ExpandCard};
use crate::drive::{Phase, Workload};
use crate::escape_stop::{self, EscapeOwner, escape_owner};
use crate::island::{self, IslandButton, IslandMachine, MACHINE_NAME};
use crate::live::{Live, Status};
use crate::mascot;
use crate::model_pill::ShowModelPicker;
use crate::new_side_chat::{self, NewSideChat};
use crate::platform::{PlatformState, offline_later};
use crate::rail::{self, Rail};
use crate::search::{self, SearchDialog};
use crate::side_column::{
    self, BODY_PAD_X, MiniTab, SideChat, SideView, Sides, TabHead, card_lead, session_column,
};
use crate::side_data::SideData;
use crate::startup::{self, Startup};
use crate::store::{Store, ThemeMode};
use crate::subagent_panel::{self, Subagents};
use crate::unconfirmed;
use minibot_native::machine_choice::{
    MachineChoice, MachineIdentity, MachinePicker, Picked, chosen_machine, machine_name,
    machine_rows, named_machine,
};
use minibot_native::machine_services::MachineServices;
use minibot_native::machines::lucide;
use minibot_native::onboarding::{HomeRow, Onboarding, home_open};
use minibot_native::settings::Page;
use minicode_app_client::rules::machine_status::BannerAction;
use minicode_app_client::rules::machine_storage::storage_dismiss_key;
use minicode_connection::local::{LocalAction, LocalBusy};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_protocol::sessions::{ApprovalDecision, SessionStatus};
use minicode_minibot_logic::rules::home::{HomeState, home_state};
use minicode_minibot_logic::rules::island::LocalService;
use minicode_minibot_logic::rules::machine_glyphs::machine_glyph;
use minicode_ui::a11y::Named;
use minicode_ui::type_scale::{PX_12, PX_15, TextStep, TypeScaled};

const FONTS: &[&[u8]] = &[
    include_bytes!("../assets/fonts/inter/inter-latin-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/inter/inter-latin-ext-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/inter/inter-cyrillic-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/inter/inter-cyrillic-ext-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/inter/inter-greek-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/inter/inter-greek-ext-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/inter/inter-vietnamese-opsz-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-latin-400-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-latin-500-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-latin-ext-400-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-latin-ext-500-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-cyrillic-400-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-cyrillic-500-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-cyrillic-ext-400-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-cyrillic-ext-500-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-vietnamese-400-normal.ttf"),
    include_bytes!("../assets/fonts/ibm-plex-mono/ibm-plex-mono-vietnamese-500-normal.ttf"),
];

const FIELD_SELECTION_OPACITY: f32 = 0.3;
const PILL_HEIGHT: f32 = 48.;
const PILL_LEAD: f32 = 32.;
const PILL_PAD: f32 = 16.;
const MAIN_CONVERSATION: &str = "Main conversation";
const PREVIEW_TAG_HEIGHT: f32 = 26.;
const PREVIEW_DOT: f32 = 6.;
const PILL_GAP: f32 = 8.;
const NAME_SIZE: TextStep = PX_15;
const NAME_TRACK_EM: f32 = -0.01;
const FULL_RADIUS: f32 = 999.;
const GUTTER: f32 = 8.;
const HEADER_INSET: f32 = 12.;
const HEAD_STOP: f32 = 2. * PILL_PAD + 29.;
const HEAD_SUBAGENTS: f32 =
    (PILL_HEIGHT - PILL_LEAD) / 2. + 3. * 20. - 2. * 9. + 8. + 15. + 8. + 14.5 + PILL_PAD;
const HEAD_BUTTONS: f32 =
    HEADER_INSET + HEAD_STOP + PILL_GAP + PILL_HEIGHT + PILL_GAP + HEAD_SUBAGENTS;
const NOTICES_GAP: f32 = 8.;
const NOTICES_WIDTH: f32 = 560.;
const NOTICES_INSET: f32 = 16.;
const RAIL_GAP: f32 = 12.;
const DOCK_INSET: f32 = 16.;
const JUMP_GAP: f32 = 16.;
pub const FEED_EDGE: f32 = HEADER_INSET + PILL_HEIGHT;
const FEED_WIDTH: f32 = 760.;
const FEED_WIDTH_WIDE: f32 = 1000.;
const SIDE_COLUMN_MIN: f32 = 280.;
const HOME_PANE: u64 = 0;
const SIDE_PANES: u64 = 1;
const WINDOW_PILL_HEIGHT: f32 = 36.;
const WINDOW_PILL_WIDTH: f32 = 112.;
const HEADER_CLEAR: f32 = GUTTER + WINDOW_PILL_WIDTH + PILL_GAP - RAIL_FOLDED;

pub fn mode(theme: ThemeMode, appearance: WindowAppearance) -> MiniMode {
    match (theme, appearance) {
        (ThemeMode::Light, _) => MiniMode::Day,
        (ThemeMode::Dark, _) => MiniMode::Night,
        (ThemeMode::System, WindowAppearance::Light | WindowAppearance::VibrantLight) => {
            MiniMode::Day
        }
        (ThemeMode::System, WindowAppearance::Dark | WindowAppearance::VibrantDark) => {
            MiniMode::Night
        }
    }
}

pub fn apply_theme(mode: MiniMode, cx: &mut App) {
    let tokens = minicode_theme::minibot_tokens(mode);
    cx.set_global(FieldColors {
        placeholder: tokens.ink3,
        selection: tokens.accent.opacity(FIELD_SELECTION_OPACITY),
        caret: tokens.ink,
    });
    let mut menu = minicode_theme::derive_theme(&minicode_theme::DEFAULT_APPEARANCE);
    menu.bg = tokens.bg;
    menu.surface_modal = tokens.raised;
    menu.surface_raise = tokens.raised;
    menu.stroke_control = tokens.line;
    menu.stroke_separator = tokens.line2;
    menu.text = tokens.ink;
    menu.text_secondary = tokens.ink2;
    menu.text_tertiary = tokens.ink3;
    menu.text_faint = tokens.ink3;
    menu.fill_hover = tokens.surface;
    menu.accent = tokens.accent;
    menu.thumb = tokens.line2;
    cx.set_global(menu);
    cx.set_global(tokens);
}

pub fn register_fonts(cx: &mut App) -> gpui::Result<()> {
    cx.text_system()
        .add_fonts(FONTS.iter().map(|font| Cow::Borrowed(*font)).collect())
}

pub struct MiniApp {
    notifications: Entity<notify_host::NotifyHost>,
    live: Entity<Live>,
    drafts: Entity<DraftStore>,
    composer: Entity<Composer>,
    conversation: Entity<Conversation>,
    onboarding_view: Option<Entity<Onboarding>>,
    preview: Option<String>,
    theme: ThemeMode,
    startup: Option<Startup>,
    tz: TimeZone,
    date_text: SystemDateText,
    offline_due: bool,
    capture: Option<Screenshot>,
    home_fixture: bool,
    staged: Option<capture_routes::Staged>,
    drive: Option<Workload>,
    driving: Option<Task<()>>,
    allowed: HashSet<String>,
    closed: bool,
    settings_root: std::path::PathBuf,
    sides: Sides,
    chats: HashMap<String, SideChat>,
    side_data: Entity<SideData>,
    new_chat: Entity<NewSideChat>,
    search: Entity<SearchDialog>,
    pending_jump: Option<(String, String)>,
    pending_agent: Option<(String, String, Option<String>)>,
    subagents: Entity<Subagents>,
    preferences: DevicePreferences,
    rail_drag: Option<(f32, f32)>,
    rail_focus: FocusHandle,
    rail_scroll: gpui::ScrollHandle,
    _home_subagents: Option<Subscription>,
    side_scroll: gpui::ScrollHandle,
    side_aligned: std::cell::RefCell<(Vec<String>, f32)>,
    focus: FocusHandle,
    previews: Option<Rc<cards::Cards>>,
    card_load: Option<Result<Rc<cards::Cards>, SharedString>>,
    machine_choice: MachineChoice,
    saved_machine: Option<String>,
    identity: Option<Entity<MachineIdentity>>,
    picker: Entity<MachinePicker>,
    pending_open: Option<String>,
    settings: Entity<settings_host::SettingsHost>,
    recovery: island::Recovery,
    disk_dismissed: Option<String>,
    _back: Option<Task<()>>,
    _machines: Option<Subscription>,
    _expand: Subscription,
    _offline: Option<Task<()>>,
    _appearance: Subscription,
    _observe: Subscription,
    _away: Subscription,
    _placed: Subscription,
    _runtime: Runtime,
}

impl MiniApp {
    pub(crate) fn install_connectivity(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((machines, _)) = self.live.read(cx).machine() {
            match minicode_connection::connectivity::install(&machines, window, cx) {
                Ok(binding) => cx.on_release(move |_, _| drop(binding)).detach(),
                Err(error) => eprintln!("{error}"),
            }
        }
    }

    fn machine_entry(&self, cx: &App) -> Option<(SharedString, LucideIcon)> {
        let (machines, current) = self.live.read(cx).machine()?;
        let rows = self.capture_machine_rows(machine_rows(&machines, cx));
        if !minicode_app_client::rules::machines::has_machine_choice(&rows) {
            return None;
        }
        let identity = self.identity.as_ref().map(|identity| identity.read(cx));
        let name = machine_name(
            identity.and_then(|identity| identity.name.as_deref()),
            &rows,
            &current,
        );
        let icon = machine_glyph(identity.and_then(|identity| identity.icon.as_deref()));
        Some((name.into(), lucide(icon)))
    }

    fn align_newest_side(&self, row_width: f32) {
        let order = self
            .sides
            .strips()
            .iter()
            .chain(self.sides.expanded())
            .map(SideKey::key)
            .collect::<Vec<_>>();
        let mut aligned = self.side_aligned.borrow_mut();
        if aligned.0 == order && aligned.1 == row_width {
            return;
        }
        self.side_scroll
            .set_offset(gpui::point(px(f32::MIN), px(0.)));
        *aligned = (order, row_width);
    }

    fn columns_row(
        &self,
        home: gpui::AnyElement,
        row_width: f32,
        this: gpui::WeakEntity<MiniApp>,
        cx: &App,
    ) -> impl IntoElement {
        let t = minibot_tokens(cx);
        let bounds = column_bounds(row_width, stored_share(self.preferences.main_share));
        let boundary = ((bounds.value + GUTTER / 2.) / row_width.max(1.)).clamp(0., 1.);
        let tree = PaneTree::Split {
            dir: SplitDir::Right,
            children: vec![PaneTree::Leaf(HOME_PANE), PaneTree::Leaf(SIDE_PANES)],
            sizes: vec![boundary, 1. - boundary],
        };
        let expanded = self.sides.expanded().len().max(1) as f32;
        let strips = self.sides.strips().len() as f32;
        let side_width = row_width - bounds.value - GUTTER;
        let column_width = ((side_width - strips * (64. + GUTTER) - (expanded - 1.) * GUTTER)
            / expanded)
            .max(SIDE_COLUMN_MIN);
        let opener = |view: SideView| {
            let opening = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let view = view.clone();
                let _gone = opening.update(cx, |app, cx| app.show_side(view, cx));
            }
        };
        let closer = |key: String| {
            let closing = this.clone();
            move |_: &mut Window, cx: &mut App| {
                let _gone = closing.update(cx, |app, cx| app.close_side(&key, cx));
            }
        };
        let strip_items = self.sides.strips().iter().map(|view| {
            let key = view.key();
            let (label, lead) = match view {
                SideView::Card(kind) => (SharedString::from(kind.title()), card_lead(t, *kind)),
                SideView::Session(session_id) => (
                    self.chats
                        .get(session_id)
                        .map_or("Conversation".into(), |chat| chat.title(cx)),
                    side_column::strip_face(session_id, t),
                ),
            };
            let status = match view {
                SideView::Session(id) => self
                    .chats
                    .get(id)
                    .map(|chat| chat.status(&self.side_data.read(cx).rows, cx)),
                SideView::Card(_) => None,
            };
            side_column::strip(t, &key, label, lead, status, opener(view.clone()))
                .into_any_element()
        });
        let columns = self.sides.expanded().iter().filter_map(|view| {
            let column = match view {
                SideView::Card(kind) => {
                    let cards = self.previews.as_ref()?;
                    side_column::card_column(
                        t,
                        cards,
                        self.preview.clone(),
                        *kind,
                        px(column_width - 2. * BODY_PAD_X),
                        closer(view.key()),
                        cx,
                    )
                    .into_any_element()
                }
                SideView::Session(session_id) => {
                    let chat = self.chats.get(session_id)?;
                    session_column(
                        t,
                        chat,
                        &self.side_data.read(cx).rows,
                        self.feed_width(),
                        false,
                        closer(view.key()),
                        cx,
                    )
                    .into_any_element()
                }
            };
            Some(
                div()
                    .flex_1()
                    .min_w(px(SIDE_COLUMN_MIN))
                    .h_full()
                    .child(column)
                    .into_any_element(),
            )
        });
        let mut home = Some(
            div()
                .size_full()
                .pr(px(GUTTER / 2.))
                .child(home)
                .into_any_element(),
        );
        self.align_newest_side(row_width);
        let mut sides = Some(
            div()
                .id("side-columns")
                .debug_selector(|| "side-columns".to_owned())
                .size_full()
                .pl(px(GUTTER / 2.))
                .flex()
                .gap(px(GUTTER))
                .overflow_x_scroll()
                .track_scroll(&self.side_scroll)
                .children(strip_items)
                .children(columns)
                .into_any_element(),
        );
        let resizing = this;
        div()
            .flex_1()
            .min_w_0()
            .my(px(GUTTER))
            .mr(px(GUTTER))
            .child(
                split_view("live-row", &tree, SashLook::minibot(t), move |pane| {
                    let slot = if pane == HOME_PANE {
                        &mut home
                    } else {
                        &mut sides
                    };
                    slot.take().unwrap_or_else(|| div().into_any_element())
                })
                .on_resize(move |_, _, boundary, _, cx| {
                    let width = boundary * row_width - GUTTER / 2.;
                    let bounds = column_bounds(row_width, width / (row_width - GUTTER).max(1.));
                    let share = bounds.value / bounds.available.max(1.);
                    let _gone = resizing.update(cx, |app, cx| app.save_share(share, cx));
                }),
            )
    }
}

struct MachineViews {
    composer: Entity<Composer>,
    conversation: Entity<Conversation>,
    side_data: Entity<SideData>,
    new_chat: Entity<NewSideChat>,
    search: Entity<SearchDialog>,
    subagents: Entity<Subagents>,
    expand: Subscription,
    away: Subscription,
    placed: Subscription,
    observe: Subscription,
}

fn machine_views(
    live: &Entity<Live>,
    drafts: &Entity<DraftStore>,
    previews: Option<Result<Rc<cards::Cards>, SharedString>>,
    window: &mut Window,
    cx: &mut Context<MiniApp>,
) -> MachineViews {
    let composer = cx.new(|cx| Composer::new(live.clone(), drafts.clone(), window, cx));
    let conversation = cx.new(|cx| Conversation::new(live.clone(), previews, cx));
    let side_data = cx.new(|cx| SideData::new(live.clone(), cx));
    cx.observe(&side_data, |_, _, cx| cx.notify()).detach();
    let new_chat = cx.new(|cx| NewSideChat::new(live.clone(), cx));
    let subagents =
        cx.new(|cx| Subagents::new(live.clone(), side_data.clone(), conversation.clone(), cx));
    cx.observe(&subagents, |_, _, cx| cx.notify()).detach();
    cx.subscribe_in(
        &new_chat,
        window,
        |app, dialog, new_side_chat::Started(session_id), window, cx| {
            dialog.update(cx, |dialog, cx| dialog.close(window, cx));
            app.open_session(session_id.clone(), window, cx);
        },
    )
    .detach();
    let search = cx.new(|cx| SearchDialog::new(live.clone(), cx));
    cx.subscribe_in(
        &search,
        window,
        |app, _, picked: &search::Picked, window, cx| {
            app.route_search(picked, window, cx);
        },
    )
    .detach();
    let expand = cx.subscribe(&conversation, |app, _, ExpandCard(kind), cx| {
        app.show_side(SideView::Card(*kind), cx);
    });
    let away = cx.subscribe(&conversation, |_, _, _: &AwayChanged, cx| cx.notify());
    let placed = cx.observe_in(&conversation, window, |app, _, window, cx| {
        app.capture_when_settled(window, cx);
        app.drive_when_settled(cx);
    });
    let observe = cx.observe_in(live, window, |app, _, window, cx| {
        app.open_pending(window, cx);
        app.capture_when_settled(window, cx);
        app.drive_when_settled(cx);
        cx.notify();
    });
    MachineViews {
        composer,
        conversation,
        side_data,
        new_chat,
        search,
        subagents,
        expand,
        away,
        placed,
        observe,
    }
}

fn onboarding(
    live: &Entity<Live>,
    name: &str,
    covered: bool,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<Onboarding>> {
    let (connection, open, profile, row) = {
        let live = live.read(cx);
        (
            live.settings_connection(),
            matches!(live.status, Status::Open { .. }),
            live.profile.clone(),
            live.home.as_ref().map(HomeRow::of),
        )
    };
    let home = home_open(connection.clone(), name, open, window, cx)?;
    let profile = profile?;
    if !matches!(home_state(&profile), HomeState::Onboarding { .. }) {
        return None;
    }
    let (machines, machine) = connection?;
    let key = SharedString::from(format!("onboarding-{}", machine.0));
    let first = profile.clone();
    let view = window.use_keyed_state(key, cx, move |_, cx| {
        let mut onboarding = Onboarding::connected(machines, machine, home, first, cx);
        onboarding.actions_covered = covered;
        onboarding
    });
    view.update(cx, |view, _| {
        view.set_profile(&profile);
        view.set_row(row);
    });
    Some(view)
}

pub fn glass(tint: gpui::Hsla, radius: gpui::Pixels) -> impl IntoElement {
    backdrop(Backdrop::MINIBOT_GLASS, tint, radius)
}

pub fn card_ring(t: &MiniTokens) -> BoxShadow {
    BoxShadow {
        color: t.line,
        offset: point(px(0.), px(0.)),
        blur_radius: px(0.),
        spread_radius: px(1.),
        inset: false,
    }
}

pub fn preview_tag(t: &MiniTokens, label: String) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(PREVIEW_TAG_HEIGHT))
        .px(px(12.))
        .rounded_full()
        .bg(t.sunk)
        .text_color(t.ink2)
        .text_step(PX_12)
        .font_weight(FontWeight(550.))
        .child(div().size(px(PREVIEW_DOT)).rounded_full().bg(t.tone2))
        .child(label)
}

pub fn glass_pill(t: &MiniTokens, height: gpui::Pixels) -> gpui::Div {
    div()
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(height)
        .rounded_full()
        .shadow(t.glass_ring.clone())
        .child(glass(t.glass_pill, px(FULL_RADIUS)))
}

#[cfg(test)]
mod tests {
    use gpui::{Modifiers, TestAppContext, VisualTestContext};

    use super::*;
    use crate::platform::platform_state;
    use crate::store::STORE_FILE;

    fn starting<'a>(
        cx: &'a mut TestAppContext,
        root: &std::path::Path,
        startup: Startup,
    ) -> (Entity<MiniApp>, &'a mut VisualTestContext) {
        let launch = Launch {
            data_root: root.to_path_buf(),
            mock: None,
            platform_state: None,
            screenshot: None,
            drive: None,
            launch_probe: None,
        };
        let runtime = minicode_connection::runtime().expect("runtime");
        let platform = PlatformState {
            startup: Some(startup),
            ..platform_state(None).expect("no state")
        };
        let (app, cx) = cx.add_window_view(move |window, cx| {
            MiniApp::new(
                launch,
                None,
                ThemeMode::System,
                platform,
                runtime,
                notify_host::Effects::silent(),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        (app, cx)
    }

    fn try_again(cx: &mut VisualTestContext) {
        let button = cx
            .debug_bounds("startup-try-again")
            .expect("Try again is drawn");
        cx.simulate_click(button.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn an_unreadable_store_says_mini_couldnt_start_until_try_again_reads_it(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("tempdir");
        let path = root.path().join(STORE_FILE);
        std::fs::write(&path, "{").expect("write");
        let error = Store::open(root.path()).expect_err("corrupt");
        let (app, cx) = starting(
            cx,
            root.path(),
            Startup::Failed {
                message: error.to_string(),
                store_root: Some(root.path().to_path_buf()),
            },
        );
        assert!(cx.debug_bounds("startup-failed").is_some());
        assert!(cx.debug_bounds("jump-to-end").is_none());
        try_again(cx);
        assert!(
            matches!(
                app.read_with(cx, |app, _| app.startup.clone()),
                Some(Startup::Failed { message, .. }) if message.contains("is not a MiniBot store")
            ),
            "a store still unreadable keeps the failure"
        );
        std::fs::write(&path, r#"{"theme":"light"}"#).expect("write");
        try_again(cx);
        assert_eq!(app.read_with(cx, |app, _| app.startup.clone()), None);
        assert!(cx.debug_bounds("startup-failed").is_none());
        let canvas = cx.update(|_, cx| minibot_tokens(cx).canvas);
        assert_eq!(canvas, minicode_theme::minibot_tokens(MiniMode::Day).canvas);
    }

    #[gpui::test]
    fn a_synthetic_failure_stays_after_try_again_and_the_wait_shows_no_composer(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("tempdir");
        let failure = Startup::synthetic("startup-error").expect("synthetic");
        let (app, cx) = starting(cx, root.path(), failure.clone());
        try_again(cx);
        assert_eq!(
            app.read_with(cx, |app, _| app.startup.clone()),
            Some(failure)
        );
        app.update(cx, |app, cx| {
            app.startup = Some(Startup::Waiting);
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("startup-waiting").is_some());
        assert!(cx.debug_bounds("startup-failed").is_none());
    }

    const UNREACHABLE: &str = "ws://127.0.0.1:9/ws";

    fn on_machines<'a>(
        cx: &'a mut TestAppContext,
        root: &std::path::Path,
    ) -> (Entity<MiniApp>, &'a mut VisualTestContext) {
        cx.executor().allow_parking();
        apply_theme_for_tests(cx);
        let launch = Launch {
            data_root: root.to_path_buf(),
            mock: Some(minicode_launch::MockEndpoint {
                url: UNREACHABLE.into(),
                ticket: "00".into(),
            }),
            platform_state: None,
            screenshot: None,
            drive: None,
            launch_probe: None,
        };
        let runtime = minicode_connection::runtime().expect("runtime");
        let platform = platform_state(None).expect("no state");
        let (app, cx) = cx.add_window_view(move |window, cx| {
            MiniApp::new(
                launch,
                None,
                ThemeMode::System,
                platform,
                runtime,
                notify_host::Effects::silent(),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        (app, cx)
    }

    fn apply_theme_for_tests(cx: &mut TestAppContext) {
        cx.update(|cx| {
            minicode_ui::field::bind_keys(cx);
            apply_theme(MiniMode::Night, cx);
        });
    }

    fn add_boreal(app: &Entity<MiniApp>, cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            let (machines, _) = app.read(cx).live.read(cx).machine().expect("a machine");
            machines.update(cx, |machines, cx| {
                machines.connect_url(MachineId("boreal".into()), UNREACHABLE, "00", cx)
            });
        });
        cx.run_until_parked();
    }

    fn current(app: &Entity<MiniApp>, cx: &mut VisualTestContext) -> String {
        cx.update(|_, cx| app.read(cx).machine_id(cx).expect("a machine").0)
    }

    fn click_id(cx: &mut VisualTestContext, id: &'static str) {
        cx.run_until_parked();
        let bounds = cx
            .debug_bounds(id)
            .unwrap_or_else(|| panic!("{id} is drawn"));
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
    }

    #[gpui::test]
    fn one_machine_hides_the_chooser_and_a_second_shows_it(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("temp");
        let (app, cx) = on_machines(cx, root.path());
        assert!(cx.debug_bounds("rail-machine").is_none());
        add_boreal(&app, cx);
        assert!(cx.debug_bounds("rail-machine").is_some());
        assert_eq!(current(&app, cx), MachineId::local().0);
    }

    #[gpui::test]
    fn choosing_another_machine_moves_mini_there_and_is_remembered(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("temp");
        let (app, cx) = on_machines(cx, root.path());
        add_boreal(&app, cx);
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.show_side(SideView::Card(cards::CARD_KINDS[0]), cx)
            })
        });
        click_id(cx, "rail-machine");
        click_id(cx, "machine-option-boreal");
        assert_eq!(current(&app, cx), "boreal");
        assert!(
            cx.update(|_, cx| app.read(cx).sides.views().is_empty()),
            "a switch leaves the other machine's side chats"
        );
        assert_eq!(
            MachineChoice::new(root.path()).read().expect("readable"),
            Some("boreal".into())
        );
    }

    #[gpui::test]
    fn a_saved_machine_wins_once_it_is_listed(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("temp");
        MachineChoice::new(root.path())
            .write(Some("boreal"))
            .expect("saved");
        let (app, cx) = on_machines(cx, root.path());
        assert_eq!(
            current(&app, cx),
            MachineId::local().0,
            "only This Mac is listed yet"
        );
        add_boreal(&app, cx);
        assert_eq!(current(&app, cx), "boreal");
    }

    #[gpui::test]
    fn a_banner_from_another_machine_switches_then_opens_its_chat(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("temp");
        let (app, cx) = on_machines(cx, root.path());
        add_boreal(&app, cx);
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.open_banner("boreal".into(), "chat-1".into(), window, cx)
            })
        });
        assert_eq!(current(&app, cx), "boreal");
        assert!(cx.update(|_, cx| app.read(cx).pending_open.is_some()));
        cx.update(|_, cx| {
            let live = app.read(cx).live.clone();
            let mint = format!("#{:06X}", minicode_theme::FACE_COLORS[0]);
            live.update(cx, |live, cx| {
                live.profile = Some(
                    serde_json::from_value(serde_json::json!({
                        "name": "Mini", "shape": "squircle", "color": mint, "tone": "warm",
                        "keepInMind": "", "onboarded": true, "updatedAt": 1,
                        "home": { "sessionId": "home-1", "projectId": "p", "cwd": "/synthetic" }
                    }))
                    .expect("a synthetic profile"),
                );
                cx.notify();
            })
        });
        cx.run_until_parked();
        assert!(cx.update(|_, cx| app.read(cx).pending_open.is_none()));
        assert!(
            cx.update(|_, cx| app
                .read(cx)
                .sides
                .views()
                .contains(&SideView::Session("chat-1".into()))),
            "the banner's chat opens on the machine it came from"
        );
    }

    #[test]
    fn a_saved_theme_choice_wins_over_the_system_appearance() {
        assert_eq!(
            mode(ThemeMode::Light, WindowAppearance::Dark),
            MiniMode::Day
        );
        assert_eq!(
            mode(ThemeMode::Dark, WindowAppearance::Light),
            MiniMode::Night
        );
        assert_eq!(
            mode(ThemeMode::System, WindowAppearance::VibrantDark),
            MiniMode::Night
        );
        assert_eq!(
            mode(ThemeMode::System, WindowAppearance::Light),
            MiniMode::Day
        );
    }

    fn settings_page(app: &Entity<MiniApp>, cx: &mut VisualTestContext) -> Option<Page> {
        cx.update(|_, cx| app.read(cx).settings.read(cx).page(cx))
    }

    #[gpui::test]
    fn pair_again_opens_machines_and_a_switch_closes_the_old_machines_settings(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("temp");
        let (app, cx) = on_machines(cx, root.path());
        add_boreal(&app, cx);
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.island_button(IslandButton::Banner(BannerAction::Pair), cx)
            })
        });
        assert_eq!(settings_page(&app, cx), Some(Page::Machines));
        click_id(cx, "rail-machine");
        assert!(
            cx.debug_bounds("machine-option-boreal").is_none(),
            "Settings blocks its background machine chooser"
        );
        cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.choose_machine(MachineId("boreal".into()), window, cx)
            });
        });
        assert_eq!(settings_page(&app, cx), None);
        cx.update(|_, cx| app.update(cx, |app, cx| app.open_settings(Page::Accounts, cx)));
        let followed = cx.update(|_, cx| {
            let app = app.read(cx);
            app.settings.read(cx).live == app.live
        });
        assert!(followed, "Settings opens on the chosen machine's Live");
    }

    #[gpui::test]
    fn settings_with_no_machine_still_opens_its_device_pages(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("temp");
        apply_theme_for_tests(cx);
        let (app, cx) = starting(cx, root.path(), Startup::Waiting);
        cx.update(|_, cx| {
            app.update(cx, |app, cx| {
                app.startup = None;
                app.open_settings(Page::Machines, cx)
            })
        });
        assert_eq!(settings_page(&app, cx), Some(Page::Machines));
    }

    #[gpui::test]
    fn settings_takes_focus_when_it_opens_and_gives_it_back_when_it_closes(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("temp");
        apply_theme_for_tests(cx);
        let (app, cx) = starting(cx, root.path(), Startup::Waiting);
        let opener = cx.update(|window, cx| {
            app.update(cx, |app, cx| {
                app.startup = None;
                window.focus(&app.rail_focus, cx);
            });
            window.focused(cx)
        });
        cx.run_until_parked();
        cx.update(|_, cx| app.update(cx, |app, cx| app.open_settings(Page::Appearance, cx)));
        cx.run_until_parked();
        let inside = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| app.read(cx).settings.read(cx).holds_focus(window, cx))
        };
        assert!(inside(cx), "opening Settings moves focus into it");
        cx.simulate_keystrokes("tab");
        assert!(inside(cx), "the first Tab lands on a Settings control");
        click_id(cx, "settings-close");
        assert_eq!(settings_page(&app, cx), None);
        assert_eq!(
            cx.update(|window, cx| window.focused(cx)),
            opener,
            "closing Settings gives focus back to what opened it"
        );
    }
}
