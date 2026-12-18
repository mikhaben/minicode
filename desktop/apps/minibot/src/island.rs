use gpui::{App, FontWeight, IntoElement, ParentElement, Styled, div, prelude::*, px, relative};
use jiff::tz::TimeZone;
use minicode_app_client::rules::machine_status::{
    BannerAction, BannerContext, Clock, ConnectionState, LinkState, banner_info,
};
use minicode_app_client::rules::machine_storage::storage_notice;
use minicode_app_client::rules::time::DateText;
use minicode_connection::minicode_protocol::backend::{MachineStorage, StorageLevel};
use minicode_minibot_logic::rules::island::{
    self as service, Failure, IslandAction, IslandRead, LocalService, is_local_service_refusal,
    machine_island,
};
use minicode_ui::type_scale::{PX_13, PX_14, PX_15, TextStep, TypeScaled};
use minicode_ui::{Icon, LucideIcon, minibot_tokens};

pub const MACHINE_NAME: &str = "Mini’s machine";
pub const BACK_TITLE: &str = "The service is running again";
pub const BACK_MS: u64 = 2600;
const DEVICE: &str = "Mac";
const HEIGHT: f32 = 56.;
const DISC: f32 = 44.;
const GLYPH: f32 = 22.;
const PILL_HEIGHT: f32 = 48.;
const DETAIL_INK: f32 = 0.72;
const TITLE_SIZE: TextStep = PX_15;
const TITLE_TRACK_EM: f32 = -0.01;
const BUTTON_HEIGHT: f32 = 44.;
const BUTTON_GLYPH: f32 = 15.;
const PAD_END: f32 = 24.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandKind {
    Stopped,
    Starting,
    Setup,
    Failed,
    Outdated,
    Offline,
    Connecting,
    Pairing,
    DiskLow,
    DiskFull,
    Back,
}

impl From<service::IslandKind> for IslandKind {
    fn from(kind: service::IslandKind) -> IslandKind {
        match kind {
            service::IslandKind::Stopped => IslandKind::Stopped,
            service::IslandKind::Starting => IslandKind::Starting,
            service::IslandKind::Setup => IslandKind::Setup,
            service::IslandKind::Failed => IslandKind::Failed,
            service::IslandKind::Outdated => IslandKind::Outdated,
            service::IslandKind::Offline => IslandKind::Offline,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandButton {
    Banner(BannerAction),
    Service(IslandAction),
    Dismiss,
}

impl IslandButton {
    pub fn label(self) -> &'static str {
        match self {
            IslandButton::Banner(action) => action.label(),
            IslandButton::Service(action) => action.label(),
            IslandButton::Dismiss => "Dismiss",
        }
    }

    fn icon(self) -> LucideIcon {
        match self {
            IslandButton::Banner(BannerAction::Retry)
            | IslandButton::Service(IslandAction::TryAgain) => LucideIcon::RotateCw,
            IslandButton::Banner(_) => LucideIcon::Link,
            IslandButton::Service(_) => LucideIcon::Play,
            IslandButton::Dismiss => LucideIcon::X,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Island {
    pub kind: IslandKind,
    pub title: String,
    pub detail: Option<String>,
    pub button: Option<IslandButton>,
}

pub struct IslandMachine<'a> {
    pub name: &'a str,
    pub link: &'a LinkState,
    pub state: &'a ConnectionState,
    pub local: Option<LocalService<'a>>,
    pub waiting: bool,
    pub storage: Option<&'a MachineStorage>,
    pub storage_dismissed: bool,
}

fn disk_island(machine: &IslandMachine) -> Option<Island> {
    let notice = storage_notice(machine.name, machine.storage)?;
    if notice.dismissible && machine.storage_dismissed {
        return None;
    }
    Some(Island {
        kind: if notice.level == StorageLevel::Critical {
            IslandKind::DiskFull
        } else {
            IslandKind::DiskLow
        },
        title: notice.title,
        detail: Some(notice.detail),
        button: notice.dismissible.then_some(IslandButton::Dismiss),
    })
}

fn kind(state: &ConnectionState, busy: bool) -> IslandKind {
    match state {
        _ if busy => IslandKind::Connecting,
        ConnectionState::Offline(offline) if offline.update.is_some() => IslandKind::Outdated,
        ConnectionState::Unpaired | ConnectionState::Reset => IslandKind::Pairing,
        _ => IslandKind::Offline,
    }
}

fn service_island(machine: &IslandMachine) -> Option<Island> {
    let failure = match machine.link {
        LinkState::Failed { reason, message }
            if is_local_service_refusal(reason) || reason == "app_outdated" =>
        {
            Some(Failure { reason, message })
        }
        _ => None,
    };
    let down = !matches!(machine.state, ConnectionState::Connected);
    let has_local = machine.local.is_some();
    let shown = if failure.is_some() {
        machine_island(&IslandRead {
            failure,
            local: machine.local.as_ref().map(|local| LocalService {
                busy: local.busy,
                error: local.error,
                running: local.running,
            }),
            offline: false,
            waiting: machine.waiting,
        })
    } else if machine.waiting && down {
        machine_island(&IslandRead {
            failure: None,
            local: None,
            offline: true,
            waiting: true,
        })
    } else {
        None
    }?;
    Some(Island {
        kind: shown.kind.into(),
        title: shown.title,
        detail: shown.detail,
        button: shown
            .action
            .filter(|_| has_local)
            .map(IslandButton::Service),
    })
}

pub fn island(
    machine: &IslandMachine,
    now_ms: i64,
    tz: &TimeZone,
    text: &dyn DateText,
) -> Option<Island> {
    if let Some(own) = service_island(machine) {
        return Some(own);
    }
    let context = BannerContext {
        clock: Clock { now_ms, tz, text },
        device: DEVICE,
        saved_at_ms: None,
    };
    let Some(info) = banner_info(machine.name, machine.state, &context) else {
        return disk_island(machine);
    };
    Some(Island {
        kind: kind(machine.state, info.busy),
        title: info.title,
        detail: info.detail,
        button: info
            .action
            .filter(|action| {
                matches!(
                    action,
                    BannerAction::Retry | BannerAction::Pair | BannerAction::Add
                )
            })
            .map(IslandButton::Banner),
    })
}

#[derive(Default)]
pub struct Recovery {
    waiting: bool,
    back: bool,
    last: Option<IslandKind>,
}

impl Recovery {
    pub fn waiting(&self) -> bool {
        self.waiting
    }

    pub fn seen(&mut self, kind: Option<IslandKind>) -> bool {
        if kind == self.last {
            return false;
        }
        self.last = kind;
        match kind {
            Some(kind) => {
                self.waiting = kind == IslandKind::Starting;
                self.back = false;
                false
            }
            None if self.waiting => {
                self.waiting = false;
                self.back = true;
                true
            }
            None => false,
        }
    }

    pub fn settle(&mut self) {
        self.back = false;
    }

    pub fn shown(&self, island: Option<Island>) -> Option<Island> {
        island.or_else(|| {
            self.back.then(|| Island {
                kind: IslandKind::Back,
                title: BACK_TITLE.into(),
                detail: None,
                button: None,
            })
        })
    }
}

fn action_button(
    button: IslandButton,
    on_button: impl Fn(IslandButton, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let t = minibot_tokens(cx);
    div()
        .id("island-action")
        .debug_selector(|| "island-action".into())
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(BUTTON_HEIGHT))
        .pl(px(16.))
        .pr(px(20.))
        .rounded_full()
        .bg(t.attn_ink)
        .hover(|button| button.bg(t.raised))
        .text_color(t.ink)
        .text_step(PX_14)
        .font_weight(FontWeight(620.))
        .whitespace_nowrap()
        .cursor_pointer()
        .on_click(move |_, _, cx| on_button(button, cx))
        .child(Icon::new(button.icon(), px(BUTTON_GLYPH), t.ink))
        .child(button.label())
}

pub fn render(
    island: &Island,
    on_button: impl Fn(IslandButton, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let t = minibot_tokens(cx);
    let (fill, glyph) = match island.kind {
        IslandKind::Stopped => (t.attn, LucideIcon::Power),
        IslandKind::Starting | IslandKind::Connecting => (t.tone2, LucideIcon::LoaderCircle),
        IslandKind::Setup => (t.tone3, LucideIcon::Download),
        IslandKind::Failed => (t.attn, LucideIcon::CircleAlert),
        IslandKind::Outdated => (t.tone3, LucideIcon::Info),
        IslandKind::Pairing => (t.attn, LucideIcon::Unplug),
        IslandKind::Offline => (t.attn, LucideIcon::WifiOff),
        IslandKind::DiskLow => (t.tone3, LucideIcon::TriangleAlert),
        IslandKind::DiskFull => (t.attn, LucideIcon::TriangleAlert),
        IslandKind::Back => (t.accent, LucideIcon::CircleCheck),
    };
    let pad = if island.detail.is_some() {
        8.
    } else {
        (HEIGHT - DISC) / 2.
    };
    div()
        .id("island")
        .flex()
        .flex_initial()
        .items_center()
        .gap(px(12.))
        .min_w_0()
        .min_h(px(HEIGHT))
        .my(px((PILL_HEIGHT - HEIGHT) / 2.))
        .pl(px(pad))
        .py(px(pad))
        .pr(px(if island.button.is_some() {
            pad
        } else {
            PAD_END
        }))
        .when(island.detail.is_some(), |capsule| capsule.rounded(t.r_lg))
        .when(island.detail.is_none(), |capsule| capsule.rounded_full())
        .bg(fill)
        .text_color(t.attn_ink)
        .shadow(t.shadow_float.clone())
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(DISC))
                .rounded_full()
                .bg(t.tint_dark)
                .child(Icon::new(glyph, px(GLYPH), t.attn_ink)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .min_w_0()
                .child(
                    div()
                        .text_step(TITLE_SIZE)
                        .letter_spacing(px(TITLE_SIZE.size() * TITLE_TRACK_EM))
                        .font_weight(FontWeight(650.))
                        .line_height(relative(1.3))
                        .truncate()
                        .child(island.title.clone()),
                )
                .children(island.detail.clone().map(|detail| {
                    div()
                        .text_step(PX_13)
                        .font_weight(FontWeight(500.))
                        .text_color(t.attn_ink.opacity(DETAIL_INK))
                        .truncate()
                        .child(detail)
                })),
        )
        .children(
            island
                .button
                .map(|button| action_button(button, on_button, cx)),
        )
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use minicode_app_client::rules::machine_status::{
        CONNECTING_SHOWN_AFTER_MS, ConnectionGrace, LinkState, PROTOCOL_MISMATCH_TEXT,
        shown_daemon_state,
    };
    use minicode_platform::date::SystemDateText;

    use super::*;

    const NOW: i64 = 1_800_000_000_000;
    const IDLE: LocalService<'static> = LocalService {
        busy: None,
        error: None,
        running: false,
    };

    fn read(link: LinkState, local: Option<LocalService>, waiting: bool) -> Option<Island> {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(link.clone(), None, NOW);
        let text = SystemDateText::new(Some("en-US"));
        island(
            &IslandMachine {
                name: "Atlas",
                link: &link,
                state: &shown_daemon_state(grace.connection()),
                local,
                waiting,
                storage: None,
                storage_dismissed: false,
            },
            NOW,
            &TimeZone::UTC,
            &text,
        )
    }

    fn shown(link: LinkState) -> Option<Island> {
        read(link, None, false)
    }

    fn after(grace: &mut ConnectionGrace, at: i64) -> Option<Island> {
        grace.advance(at, false);
        let text = SystemDateText::new(Some("en-US"));
        let link = grace.connection().status.clone();
        island(
            &IslandMachine {
                name: "Atlas",
                link: &link,
                state: &shown_daemon_state(grace.connection()),
                local: None,
                waiting: false,
                storage: None,
                storage_dismissed: false,
            },
            at,
            &TimeZone::UTC,
            &text,
        )
    }

    fn stopped() -> LinkState {
        LinkState::Failed {
            reason: "stopped".into(),
            message: "The service is stopped".into(),
        }
    }

    #[test]
    fn a_dropped_connection_stays_quiet_then_reconnects_then_reads_offline() {
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        let reconnecting = LinkState::Reconnecting {
            attempt: 2,
            message: "refused".into(),
        };
        grace.update(reconnecting, None, NOW);
        assert_eq!(after(&mut grace, NOW + CONNECTING_SHOWN_AFTER_MS - 1), None);
        let slow =
            after(&mut grace, NOW + CONNECTING_SHOWN_AFTER_MS).expect("shown after two seconds");
        assert_eq!(
            (slow.kind, slow.title.as_str()),
            (IslandKind::Connecting, "Reconnecting to Atlas")
        );
        let offline = after(&mut grace, NOW + 10_000).expect("shown after the grace");
        assert_eq!(
            (offline.kind, offline.title.as_str()),
            (IslandKind::Offline, "Atlas is offline")
        );
        assert_eq!(
            (offline.button, slow.button),
            (Some(IslandButton::Banner(BannerAction::Retry)), None)
        );
        assert!(
            offline
                .detail
                .as_deref()
                .is_some_and(|detail| detail.starts_with("Reconnecting · attempt 2 · last seen")),
            "{offline:?}"
        );
    }

    #[test]
    fn an_unpaired_machine_offers_pair_again_in_the_shared_words() {
        let unpaired = shown(LinkState::Failed {
            reason: "unpaired".into(),
            message: "Synthetic machine was disconnected. Pair it again.".into(),
        })
        .expect("shown");
        assert_eq!(unpaired.kind, IslandKind::Pairing);
        assert_eq!(unpaired.title, "Atlas needs pairing");
        assert_eq!(unpaired.detail.as_deref(), Some("Atlas unpaired this Mac."));
        assert_eq!(
            unpaired.button,
            Some(IslandButton::Banner(BannerAction::Pair))
        );
        assert_eq!(unpaired.button.map(IslandButton::label), Some("Pair again"));
    }

    #[test]
    fn a_protocol_mismatch_reads_as_an_update_and_an_open_machine_shows_nothing() {
        let outdated = shown(LinkState::Failed {
            reason: "protocol_mismatch".into(),
            message: PROTOCOL_MISMATCH_TEXT.app.into(),
        })
        .expect("shown");
        assert_eq!(outdated.kind, IslandKind::Outdated);
        assert_eq!(outdated.title, "Can’t connect to Atlas");
        assert_eq!(shown(LinkState::Open), None);
    }

    #[test]
    fn this_macs_stopped_service_offers_start_only_with_its_controller() {
        let without = shown(stopped()).expect("shown");
        assert_eq!(without.kind, IslandKind::Stopped);
        assert_eq!(without.title, "The service on this Mac is stopped");
        assert_eq!(without.button, None);
        let with = read(stopped(), Some(IDLE), false).expect("shown");
        assert_eq!(
            with.button,
            Some(IslandButton::Service(IslandAction::Start))
        );
        let not_installed = read(
            LinkState::Failed {
                reason: "not_installed".into(),
                message: "Choose Install and Start to use this Mac.".into(),
            },
            Some(IDLE),
            false,
        )
        .expect("shown");
        assert_eq!(
            (
                not_installed.kind,
                not_installed.button.map(IslandButton::label)
            ),
            (IslandKind::Setup, Some("Install and Start"))
        );
    }

    #[test]
    fn a_start_in_flight_reads_as_starting_and_a_failed_start_offers_try_again() {
        let busy = LocalService {
            busy: Some("starting"),
            ..IDLE
        };
        let starting = read(stopped(), Some(busy), false).expect("shown");
        assert_eq!(
            (starting.kind, starting.button),
            (IslandKind::Starting, None)
        );
        let failed = LocalService {
            error: Some("launchd refused"),
            ..IDLE
        };
        let failed = read(stopped(), Some(failed), false).expect("shown");
        assert_eq!(failed.kind, IslandKind::Failed);
        assert_eq!(failed.detail.as_deref(), Some("launchd refused"));
        assert_eq!(
            failed.button,
            Some(IslandButton::Service(IslandAction::TryAgain))
        );
    }

    #[test]
    fn a_machine_still_down_after_a_start_keeps_reading_as_starting() {
        let down = LinkState::Reconnecting {
            attempt: 1,
            message: "refused".into(),
        };
        let waiting = read(down.clone(), None, true).expect("shown");
        assert_eq!(waiting.kind, IslandKind::Starting);
        assert_eq!(read(down, None, false), None);
    }

    #[test]
    fn the_service_coming_back_after_a_start_holds_running_again_until_settled() {
        let mut recovery = Recovery::default();
        assert!(!recovery.seen(Some(IslandKind::Starting)));
        assert!(recovery.waiting());
        assert!(
            recovery.seen(None),
            "the hold starts once the island clears"
        );
        let back = recovery.shown(None).expect("running again");
        assert_eq!(
            (back.kind, back.title.as_str()),
            (IslandKind::Back, BACK_TITLE)
        );
        assert!(!recovery.seen(None));
        recovery.settle();
        assert_eq!(recovery.shown(None), None);
    }

    #[test]
    fn an_island_that_clears_without_a_start_shows_nothing_after() {
        let mut recovery = Recovery::default();
        assert!(!recovery.seen(Some(IslandKind::Offline)));
        assert!(!recovery.seen(None));
        assert_eq!(recovery.shown(None), None);
        assert!(!recovery.seen(Some(IslandKind::Starting)));
        assert!(!recovery.seen(Some(IslandKind::Failed)));
        assert!(!recovery.waiting());
        assert!(!recovery.seen(None));
        assert_eq!(recovery.shown(None), None);
    }

    struct Host {
        island: Island,
        pressed: Rc<RefCell<Vec<IslandButton>>>,
    }

    impl gpui::Render for Host {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            cx: &mut gpui::Context<Self>,
        ) -> impl IntoElement {
            let pressed = self.pressed.clone();
            div().p(px(20.)).child(render(
                &self.island,
                move |button, _| pressed.borrow_mut().push(button),
                cx,
            ))
        }
    }

    fn draw(
        island: Island,
        cx: &mut gpui::TestAppContext,
    ) -> (Rc<RefCell<Vec<IslandButton>>>, &mut gpui::VisualTestContext) {
        cx.update(|cx| crate::app::apply_theme(minicode_theme::MiniMode::Night, cx));
        let pressed = Rc::new(RefCell::new(Vec::new()));
        let seen = pressed.clone();
        let (_, cx) = cx.add_window_view(move |_, _| Host {
            island,
            pressed: seen,
        });
        cx.run_until_parked();
        (pressed, cx)
    }

    #[gpui::test]
    fn the_service_button_reports_its_action(cx: &mut gpui::TestAppContext) {
        let island = read(stopped(), Some(IDLE), false).expect("stopped");
        let (pressed, cx) = draw(island, cx);
        let button = cx.debug_bounds("island-action").expect("Start is drawn");
        cx.simulate_click(button.center(), gpui::Modifiers::none());
        assert_eq!(
            pressed.borrow().as_slice(),
            [IslandButton::Service(IslandAction::Start)]
        );
    }

    #[gpui::test]
    fn the_running_again_island_draws_no_button(cx: &mut gpui::TestAppContext) {
        let mut recovery = Recovery::default();
        recovery.seen(Some(IslandKind::Starting));
        recovery.seen(None);
        let (_, cx) = draw(recovery.shown(None).expect("back"), cx);
        assert_eq!(cx.debug_bounds("island-action"), None);
    }

    fn disk(level: StorageLevel, dismissed: bool, link: LinkState) -> Option<Island> {
        const GIB: u64 = 1 << 30;
        let storage = MachineStorage {
            level,
            available_bytes: GIB + 4 * GIB / 10,
            total_bytes: 926 * GIB,
            low_bytes: 25 * GIB,
            critical_bytes: 2 * GIB,
        };
        let text = SystemDateText::new(Some("en-US"));
        let mut grace = ConnectionGrace::new(LinkState::Open, true);
        grace.update(link.clone(), None, NOW);
        island(
            &IslandMachine {
                name: "Atlas",
                link: &link,
                state: &shown_daemon_state(grace.connection()),
                local: None,
                waiting: false,
                storage: Some(&storage),
                storage_dismissed: dismissed,
            },
            NOW,
            &TimeZone::UTC,
            &text,
        )
    }

    #[test]
    fn a_full_disk_shows_its_island_and_a_low_one_can_be_dismissed() {
        let full = disk(StorageLevel::Critical, true, LinkState::Open).expect("a full disk island");
        assert_eq!(
            (full.kind, full.title.as_str(), full.button),
            (IslandKind::DiskFull, "Disk full on Atlas", None)
        );
        assert_eq!(
            full.detail.as_deref(),
            Some(
                "1.4 GB free of 926 GB. New worktrees and automation runs are paused below 2 GB. Free space to continue."
            )
        );
        let low = disk(StorageLevel::Low, false, LinkState::Open).expect("a low disk island");
        assert_eq!(
            (low.kind, low.button),
            (IslandKind::DiskLow, Some(IslandButton::Dismiss))
        );
        assert_eq!(disk(StorageLevel::Low, true, LinkState::Open), None);
        assert_eq!(disk(StorageLevel::Ok, false, LinkState::Open), None);
    }

    #[test]
    fn a_connection_problem_comes_before_the_disk() {
        let offline = disk(
            StorageLevel::Critical,
            false,
            LinkState::Failed {
                reason: "unreachable".into(),
                message: "connection refused".into(),
            },
        )
        .expect("an island");
        assert_ne!(offline.kind, IslandKind::DiskFull);
    }
}
