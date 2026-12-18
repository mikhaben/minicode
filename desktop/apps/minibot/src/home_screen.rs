use std::rc::Rc;

use gpui::{
    AnyElement, App, FontWeight, IntoElement, ParentElement, Styled, WeakEntity, Window, div,
    prelude::*, px, relative,
};
use minibot_native::machine_services::MachineServices;
use minibot_native::machines::service_info;
use minibot_native::mascot;
use minibot_native::settings::Page;
use minibot_native::states::{
    Click, Mood, PanelShape, StateAction, StatePanel, details_fold, shaped_state_panel,
};
use minicode_app_client::rules::machine_status::LinkState;
use minicode_connection::machines::MachineId;
use minicode_minibot_logic::rules::home::machine_status_label;
use minicode_minibot_logic::rules::island::{
    Failure, IslandAction, IslandKind, IslandRead, LocalService, is_local_service_refusal,
    machine_island,
};
use minicode_minibot_logic::rules::machines::machine_service;
use minicode_theme::MiniTokens;
use minicode_ui::{Icon, LucideIcon, minibot_tokens};

use super::{FEED_EDGE, MiniApp};
use crate::island::IslandButton;
use crate::live::Status;
use minicode_ui::type_scale::{PX_14, PX_15, PX_32, TextStep, TypeScaled};

pub const LOADING: &str = "Loading Mini…";
pub const GREETING: &str = "Hi, I’m Mini.";
pub const CONNECT_PROMPT: &str = "Connect a machine to start talking.";
pub const CONNECT: &str = "Connect a machine";
pub const MACHINES: &str = "Machines";
const FACE: f32 = 84.;
const GAP: f32 = 16.;
const PAD_Y: f32 = 40.;
const PAD_X: f32 = 12.;
const TITLE_SIZE: TextStep = PX_32;
const TITLE_LINE: f32 = 1.15;
const TEXT_SIZE: TextStep = PX_15;
const TEXT_LINE: f32 = 1.5;
const TEXT_WIDTH: f32 = 420.;
const CHIP_HEIGHT: f32 = 42.;
const CHIP_TEXT: TextStep = PX_14;
const CHIP_ICON: f32 = 16.;
const CHIP_WEIGHT: f32 = 560.;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hello {
    pub paired: bool,
    pub status: Option<String>,
    pub detail: Option<String>,
    pub machines_action: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Down {
    pub title: String,
    pub failed: bool,
    pub badge: Option<LucideIcon>,
    pub detail: Option<String>,
    pub action: Option<IslandAction>,
    pub busy: Option<&'static str>,
    pub details: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HomeView {
    Hello(Hello),
    Down(Down),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocalRead {
    pub error: Option<String>,
    pub running: bool,
    pub busy: bool,
    pub detail: Option<String>,
}

pub struct HomeRead<'a> {
    pub unconfigured: bool,
    pub profile_known: bool,
    pub link: Option<LinkState>,
    pub failure: Option<&'a str>,
    pub name: &'a str,
    pub local: Option<LocalRead>,
}

fn status_hello(status: String) -> HomeView {
    HomeView::Hello(Hello {
        paired: true,
        status: Some(status),
        detail: None,
        machines_action: false,
    })
}

fn working(action: IslandAction) -> &'static str {
    match action {
        IslandAction::Start | IslandAction::TryAgain => "Starting…",
        IslandAction::InstallAndStart => "Installing…",
    }
}

fn service_down(reason: &str, message: &str, local: Option<&LocalRead>) -> HomeView {
    let island = machine_island(&IslandRead {
        failure: Some(Failure { reason, message }),
        local: local.map(|local| LocalService {
            busy: None,
            error: local.error.as_deref(),
            running: local.running,
        }),
        offline: false,
        waiting: false,
    });
    let island = match island {
        Some(island) if island.kind != IslandKind::Starting => island,
        other => {
            return status_hello(other.map_or_else(|| LOADING.to_owned(), |island| island.title));
        }
    };
    let failed = island.kind == IslandKind::Failed;
    let details = failed
        .then(|| {
            local
                .and_then(|local| local.detail.clone())
                .or_else(|| (reason == "start_failed").then(|| message.to_owned()))
        })
        .flatten();
    let action = island.action.filter(|_| local.is_some());
    HomeView::Down(Down {
        title: island.title,
        failed,
        badge: match island.kind {
            IslandKind::Failed => Some(LucideIcon::CircleAlert),
            IslandKind::Stopped => Some(LucideIcon::Power),
            IslandKind::Setup => Some(LucideIcon::Download),
            _ => None,
        },
        detail: local
            .and_then(|local| local.error.clone())
            .filter(|error| Some(error) != details.as_ref()),
        busy: action
            .filter(|_| local.is_some_and(|local| local.busy))
            .map(working),
        action,
        details,
    })
}

pub fn home_view(read: &HomeRead) -> Option<HomeView> {
    if read.unconfigured {
        return Some(HomeView::Hello(Hello {
            paired: false,
            status: None,
            detail: None,
            machines_action: false,
        }));
    }
    if read.profile_known {
        return None;
    }
    if let Some(LinkState::Failed { reason, message }) = &read.link
        && is_local_service_refusal(reason)
    {
        return Some(service_down(reason, message, read.local.as_ref()));
    }
    if let Some(failure) = read.failure {
        return Some(HomeView::Hello(Hello {
            paired: true,
            status: None,
            detail: Some(failure.to_owned()),
            machines_action: true,
        }));
    }
    Some(status_hello(match &read.link {
        Some(link) if *link != LinkState::Open => {
            format!("{} · {}", read.name, machine_status_label(link))
        }
        _ => LOADING.to_owned(),
    }))
}

fn local_read(chosen: Option<&MachineId>, cx: &App) -> Option<LocalRead> {
    if chosen != Some(&MachineId::local()) {
        return None;
    }
    let local = cx.try_global::<MachineServices>()?.local.read(cx);
    let info = local.info.as_ref().map(service_info);
    Some(LocalRead {
        error: local.error.clone(),
        running: local.info.as_ref().is_some_and(|info| {
            info.state == minicode_connection::minicode_desktop_service::State::Running
        }),
        busy: local.busy.is_some(),
        detail: machine_service(info.as_ref(), None).and_then(|service| service.detail),
    })
}

fn on_app(
    this: &WeakEntity<MiniApp>,
    run: impl Fn(&mut MiniApp, &mut gpui::Context<MiniApp>) + 'static,
) -> Click {
    let this = this.clone();
    Rc::new(move |_, cx| {
        let _gone = this.update(cx, |app, cx| run(app, cx));
    })
}

fn chip(id: &'static str, label: &'static str, t: &MiniTokens, on_click: Click) -> AnyElement {
    let ring = t.ink3;
    div()
        .id(id)
        .debug_selector(move || id.to_owned())
        .flex()
        .items_center()
        .gap(px(8.))
        .h(px(CHIP_HEIGHT))
        .px(px(16.))
        .rounded_full()
        .bg(t.surface)
        .shadow(vec![minibot_native::states::ring(t.line2, 1., false)])
        .hover(move |style| style.shadow(vec![minibot_native::states::ring(ring, 1., false)]))
        .text_color(t.ink)
        .text_step(CHIP_TEXT)
        .font_weight(FontWeight(CHIP_WEIGHT))
        .cursor_pointer()
        .on_click(move |_, window, cx| on_click(window, cx))
        .child(Icon::new(LucideIcon::Monitor, px(CHIP_ICON), t.ink2))
        .child(label)
        .into_any_element()
}

fn text(t: &MiniTokens, line: String) -> gpui::Div {
    div()
        .max_w(px(TEXT_WIDTH))
        .text_color(t.ink2)
        .text_step(TEXT_SIZE)
        .line_height(relative(TEXT_LINE))
        .child(line)
}

fn hello(view: Hello, this: &WeakEntity<MiniApp>, t: &MiniTokens) -> AnyElement {
    let face = mascot::face(
        mascot::shape(None),
        mascot::profile_color(None, t),
        px(FACE),
        t,
    );
    let machines = on_app(this, |app, cx| app.open_settings(Page::Machines, cx));
    let greeting = view.status.is_none();
    div()
        .id("home-hello")
        .debug_selector(|| "home-hello".to_owned())
        .flex()
        .flex_col()
        .items_center()
        .text_center()
        .gap(px(GAP))
        .py(px(PAD_Y))
        .px(px(PAD_X))
        .child(face)
        .children(view.status.clone().map(|status| {
            text(t, status)
                .id("home-status")
                .debug_selector(|| "home-status".to_owned())
        }))
        .when(greeting, |hello| {
            hello
                .child(
                    div()
                        .text_color(t.ink)
                        .font_family(t.font_display)
                        .font_weight(t.display_weight)
                        .text_step(TITLE_SIZE)
                        .line_height(relative(TITLE_LINE))
                        .child(GREETING),
                )
                .children(
                    if view.paired {
                        view.detail.clone()
                    } else {
                        Some(CONNECT_PROMPT.to_owned())
                    }
                    .map(|line| text(t, line)),
                )
        })
        .children(
            view.detail
                .filter(|_| !greeting)
                .map(|detail| text(t, detail)),
        )
        .when(!view.paired, |hello| {
            hello.child(chip("home-connect", CONNECT, t, machines.clone()))
        })
        .when(view.paired && view.machines_action, |hello| {
            hello.child(chip("home-machines", MACHINES, t, machines.clone()))
        })
        .into_any_element()
}

fn down(view: Down, this: &WeakEntity<MiniApp>, window: &mut Window, cx: &mut App) -> AnyElement {
    let t = minibot_tokens(cx).clone();
    let details = view
        .details
        .map(|text| details_fold("service-details", text, window, cx));
    shaped_state_panel(
        &t,
        StatePanel {
            mood: if view.failed {
                Mood::Sad
            } else {
                Mood::Curious
            },
            title: view.title,
            detail: view.detail,
            badge: view.badge,
            action: view.action.map(|action| StateAction {
                id: "service-action",
                label: action.label(),
                on_click: on_app(this, move |app, cx| {
                    app.island_button(IslandButton::Service(action), cx)
                }),
            }),
            secondary: Some(StateAction {
                id: "service-machines",
                label: MACHINES,
                on_click: on_app(this, |app, cx| app.open_settings(Page::Machines, cx)),
            }),
        },
        PanelShape {
            busy: view.busy,
            details,
            ..PanelShape::default()
        },
    )
}

pub fn screen(
    app: &MiniApp,
    this: &WeakEntity<MiniApp>,
    window: &mut Window,
    cx: &mut App,
) -> Option<AnyElement> {
    let name = app.machine_name(cx);
    let view = {
        let live = app.live.read(cx);
        let chosen = live.machine().map(|(_, id)| id);
        home_view(&HomeRead {
            unconfigured: matches!(live.status, Status::Unconfigured),
            profile_known: live.profile.is_some(),
            link: live.link(),
            failure: live.failure.as_deref(),
            name: &name,
            local: local_read(chosen.as_ref(), cx),
        })
    }?;
    let t = minibot_tokens(cx).clone();
    let body = match view {
        HomeView::Hello(view) => hello(view, this, &t),
        HomeView::Down(view) => down(view, this, window, cx),
    };
    Some(
        div()
            .absolute()
            .inset_0()
            .pt(px(FEED_EDGE))
            .pb(px(FEED_EDGE))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .child(body)
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(link: Option<LinkState>, local: Option<LocalRead>) -> HomeRead<'static> {
        HomeRead {
            unconfigured: false,
            profile_known: false,
            link,
            failure: None,
            name: "Atlas",
            local,
        }
    }

    fn refused(reason: &str, message: &str) -> Option<LinkState> {
        Some(LinkState::Failed {
            reason: reason.into(),
            message: message.into(),
        })
    }

    fn down(view: Option<HomeView>) -> Down {
        match view {
            Some(HomeView::Down(down)) => down,
            other => panic!("expected ServiceDown, got {other:?}"),
        }
    }

    #[test]
    fn nothing_paired_greets_and_offers_to_connect() {
        let view = home_view(&HomeRead {
            unconfigured: true,
            ..read(None, None)
        });
        assert_eq!(
            view,
            Some(HomeView::Hello(Hello {
                paired: false,
                status: None,
                detail: None,
                machines_action: false,
            }))
        );
    }

    #[test]
    fn a_chosen_machine_still_connecting_names_itself_and_an_open_one_loads() {
        let connecting = home_view(&read(Some(LinkState::Connecting), None));
        assert!(
            matches!(&connecting, Some(HomeView::Hello(Hello { status: Some(status), .. })) if status == "Atlas · Connecting…"),
            "{connecting:?}"
        );
        let open = home_view(&read(Some(LinkState::Open), None));
        assert!(
            matches!(&open, Some(HomeView::Hello(Hello { status: Some(status), .. })) if status == LOADING),
            "{open:?}"
        );
        let loaded = home_view(&HomeRead {
            profile_known: true,
            ..read(Some(LinkState::Open), None)
        });
        assert_eq!(loaded, None, "a known profile leaves the pane to Mini");
    }

    #[test]
    fn a_read_failure_shows_its_words_with_machines() {
        let view = home_view(&HomeRead {
            failure: Some("minibot.profile: refused"),
            ..read(Some(LinkState::Open), None)
        });
        assert_eq!(
            view,
            Some(HomeView::Hello(Hello {
                paired: true,
                status: None,
                detail: Some("minibot.profile: refused".into()),
                machines_action: true,
            }))
        );
    }

    #[test]
    fn a_stopped_service_offers_start_only_with_this_macs_controller() {
        let with = down(home_view(&read(
            refused("stopped", "The shared service is stopped."),
            Some(LocalRead::default()),
        )));
        assert_eq!(with.action, Some(IslandAction::Start));
        assert_eq!(with.badge, Some(LucideIcon::Power));
        assert!(!with.failed);
        let without = down(home_view(&read(
            refused("stopped", "The shared service is stopped."),
            None,
        )));
        assert_eq!(without.action, None);
    }

    #[test]
    fn a_running_install_reads_installing_on_its_button() {
        let busy = down(home_view(&read(
            refused("not_installed", "Choose Install and Start to use this Mac."),
            Some(LocalRead {
                busy: true,
                ..LocalRead::default()
            }),
        )));
        assert_eq!(busy.action, Some(IslandAction::InstallAndStart));
        assert_eq!(busy.busy, Some("Installing…"));
        assert_eq!(busy.badge, Some(LucideIcon::Download));
    }

    #[test]
    fn a_failed_start_puts_the_service_fault_under_details() {
        let failed = down(home_view(&read(
            refused("start_failed", "launchd exited 78"),
            Some(LocalRead::default()),
        )));
        assert!(failed.failed);
        assert_eq!(failed.details.as_deref(), Some("launchd exited 78"));
        assert_eq!(failed.detail, None);
        assert_eq!(failed.action, Some(IslandAction::TryAgain));
        let own = down(home_view(&read(
            refused("start_failed", "launchd exited 78"),
            Some(LocalRead {
                error: Some("Permission denied".into()),
                detail: Some("bootstrap failed: 5".into()),
                ..LocalRead::default()
            }),
        )));
        assert_eq!(own.details.as_deref(), Some("bootstrap failed: 5"));
        assert_eq!(own.detail.as_deref(), Some("Permission denied"));
    }

    #[test]
    fn a_service_coming_up_reads_as_a_status_line() {
        let view = home_view(&read(
            refused("stopped", "The shared service is stopped."),
            Some(LocalRead {
                running: true,
                ..LocalRead::default()
            }),
        ));
        assert!(
            matches!(&view, Some(HomeView::Hello(Hello { status: Some(status), .. })) if status == "Starting the service…"),
            "{view:?}"
        );
    }

    #[gpui::test]
    fn an_app_with_no_machine_greets_and_its_chip_opens_machines(cx: &mut gpui::TestAppContext) {
        let root = tempfile::tempdir().expect("temp");
        cx.update(|cx| {
            minicode_ui::field::bind_keys(cx);
            super::super::apply_theme(minicode_theme::MiniMode::Night, cx);
        });
        let launch = minicode_launch::Launch {
            data_root: root.path().to_path_buf(),
            mock: None,
            platform_state: None,
            screenshot: None,
            drive: None,
            launch_probe: None,
        };
        let runtime = minicode_connection::runtime().expect("runtime");
        let platform = crate::platform::platform_state(None).expect("no state");
        let (app, cx) = cx.add_window_view(move |window, cx| {
            MiniApp::new(
                launch,
                None,
                crate::store::ThemeMode::System,
                platform,
                runtime,
                super::super::notify_host::Effects::silent(),
                window,
                cx,
            )
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("home-hello").is_some());
        assert!(cx.debug_bounds("home-status").is_none());
        let placeholder = cx.update(|_, cx| app.read(cx).composer.read(cx).placeholder(cx));
        assert_eq!(placeholder, "Conversation unavailable");
        let chip = cx
            .debug_bounds("home-connect")
            .expect("Connect a machine is drawn");
        cx.simulate_click(chip.center(), gpui::Modifiers::none());
        cx.run_until_parked();
        let page = cx.update(|_, cx| app.read(cx).settings.read(cx).page(cx));
        assert_eq!(page, Some(Page::Machines));
    }
}
