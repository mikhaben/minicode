use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, AppContext, Context, Entity, Window};
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_client::ClientOptions;
use minicode_connection::minicode_protocol::{AppId, ClientKind, EDITOR_PREFLIGHT_FEATURE};
use minicode_connection::runtime;
use minicode_launch::{AppIdentity, Screenshot, launch_or_exit, run_with};
use minicode_platform::{TrafficLights, place_traffic_lights};

use crate::device::DeviceSettings;
use crate::drive::Workload;
use crate::machine::Machine;
use crate::notifications::host::{self as notification_host, Effects};
use crate::offline::Shell;
use crate::workspace::Workspace;

pub const APP: AppIdentity = AppIdentity {
    title: crate::machine_services::PRODUCT,
    data_folder: "com.minicode.native",
    last_window_quits: !cfg!(target_os = "macos"),
    app_owns_titlebar_drag: true,
};

pub const BINARY_FEATURE: &str = "binary";
pub const TERMINAL_FEATURE: &str = "terminal-v1";

pub fn client_options() -> ClientOptions {
    let release = minicode_release::app_release(env!("CARGO_PKG_VERSION"));
    ClientOptions {
        device: None,
        version: release.version,
        stamp: release.stamp,
        id: "minicode-native".into(),
        kind: ClientKind::Desktop,
        name: "Minicode".into(),
        app: Some(AppId::MINICODE),
        grant: None,
        features: [BINARY_FEATURE, TERMINAL_FEATURE, EDITOR_PREFLIGHT_FEATURE]
            .map(str::to_owned)
            .to_vec(),
        observer: None,
    }
}

pub fn install_app_hooks(cx: &mut App) {
    crate::source_control::resource::install_file_watch_invalidator(
        crate::files::watch::shared::invalidate,
        cx,
    );
}

pub fn run() {
    let launch = launch_or_exit(&APP);
    if launch.drive.is_some() && launch.screenshot.is_some() {
        refuse("--screenshot and --drive are separate runs");
    }
    let drive = launch.drive.as_deref().map(|path| {
        if launch.mock.is_none() {
            refuse("--drive needs --mock-url and --ticket for an isolated mock workload");
        }
        Workload::load(path).unwrap_or_else(|problem| refuse(&problem))
    });
    if let Some(workload) = &drive {
        workload
            .prepare_device(&launch.data_root)
            .unwrap_or_else(|problem| refuse(&problem));
    }
    if let Some(shot) = &launch.screenshot {
        let state =
            minicode_launch::parity_state(&shot.state).unwrap_or_else(|error| refuse(&error));
        if state.app != "minicode" {
            refuse(&format!(
                "--screenshot {} belongs to {}, not minicode",
                shot.state, state.app
            ));
        }
        if launch.mock.is_none() {
            refuse("--screenshot needs --mock-url and --ticket for the state's scenario");
        }
        crate::device::seed_parity_settings(&launch.data_root, &state.storage)
            .unwrap_or_else(|problem| refuse(&problem));
    }
    let runtime = runtime().unwrap_or_else(|error| {
        eprintln!("cannot start the connection runtime: {error}");
        std::process::exit(1);
    });
    let handle = runtime.handle().clone();
    let prepared = launch
        .mock
        .is_none()
        .then(|| crate::machine_services::prepare(&launch.data_root, &handle))
        .flatten();
    let local_lists = launch
        .mock
        .is_none()
        .then(|| crate::workspace::local_lists::read_ahead(&launch.data_root))
        .flatten();
    let _ = std::thread::Builder::new()
        .name("svg-font-warm".into())
        .spawn(gpui::SvgRenderer::warm_system_fonts);
    let glass = cfg!(target_os = "macos");
    let device_settings = DeviceSettings::load(&launch.data_root);
    let restored = crate::window::state::restored(&device_settings, crate::window::state::MAIN);
    run_with(
        APP,
        launch,
        restored,
        minicode_ui::IconAssets,
        move |launch, window, cx| {
            decorate(glass, window, cx);
            let svg = cx.svg_renderer();
            svg.begin_warming_fonts();
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .spawn(async move {
                        svg.warm_fonts();
                    })
                    .await;
                cx.update(|cx| cx.refresh_windows());
            })
            .detach();
            crate::confirm::draw_prompts_as_dialogs(cx);
            install_app_hooks(cx);
            crate::settings::runtime::init(&launch.data_root, cx);
            minicode_platform::http::install_background(handle.clone(), cx, |error, cx| {
                let mut settings = cx
                    .global::<crate::settings::runtime::SettingsRuntime>()
                    .clone();
                settings.problem = Some(format!("Cannot load web images: {error}"));
                cx.set_global(settings);
            });
            let global_hotkey = launch.mock.is_none();
            let notifications = if launch.screenshot.is_some() {
                Effects::silent()
            } else {
                let (notifier, clicks) = notification_host::notifier();
                Effects {
                    notifier,
                    clicks,
                    player: Some(notification_host::player()),
                    badge: std::rc::Rc::new(minicode_platform::set_dock_badge),
                }
            };
            cx.set_global(crate::files::desktop_os::DesktopOs::system());
            cx.set_global(crate::composer_files::clipboard::SeparateItems::system());
            let machine = if let Some(mock) = launch.mock {
                let machines = cx.new(|_| Machines::new(handle.clone(), client_options()));
                let source = Arc::new(ConnectInfo {
                    url: mock.url,
                    ticket: mock.ticket,
                });
                Some(Machine::local(machines, source, cx))
            } else {
                if let Some(local_lists) = local_lists {
                    cx.set_global(local_lists);
                }
                match crate::machine_services::connect(
                    &launch.data_root,
                    handle.clone(),
                    prepared,
                    cx,
                ) {
                    Ok(machine) => machine,
                    Err(error) => {
                        let mut settings = cx
                            .global::<crate::settings::runtime::SettingsRuntime>()
                            .clone();
                        settings.problem = Some(format!("Cannot connect to this machine: {error}"));
                        cx.set_global(settings);
                        None
                    }
                }
            };
            main_shell_with_settings(
                MainWindow {
                    machine,
                    data_root: launch.data_root,
                    screenshot: launch.screenshot,
                    drive,
                    glass,
                    global_hotkey,
                    notifications,
                },
                device_settings,
                window,
                cx,
            )
        },
    );
}

pub struct MainWindow {
    pub machine: Option<Machine>,
    pub data_root: PathBuf,
    pub screenshot: Option<Screenshot>,
    pub drive: Option<Workload>,
    pub glass: bool,
    pub global_hotkey: bool,
    pub notifications: Effects,
}

pub fn main_shell(main: MainWindow, window: &mut Window, cx: &mut Context<Shell>) -> Shell {
    let settings = DeviceSettings::load(&main.data_root);
    main_shell_with_settings(main, settings, window, cx)
}

fn main_shell_with_settings(
    main: MainWindow,
    settings: DeviceSettings,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Shell {
    install_app_hooks(cx);
    let machine = main.machine;
    let glass = main.glass;
    if let Some(machine) = &machine {
        match minicode_connection::connectivity::install(&machine.machines, window, cx) {
            Ok(binding) => cx.on_release(move |_, _| drop(binding)).detach(),
            Err(error) => eprintln!("{error}"),
        }
        crate::notifications::prefs::install(machine.clone(), cx);
    }
    let workspace = cx.new(|cx| {
        Workspace::new(
            machine.clone(),
            settings,
            main.screenshot,
            main.drive,
            glass,
            cx,
        )
    });
    let notify = machine
        .clone()
        .map(|machine| notification_host::install(machine, main.notifications, cx));
    crate::window::watch(&workspace, crate::window::state::MAIN, window, cx);
    let (opened, fresh) = (machine.clone(), machine.clone());
    let (opened_root, fresh_root) = (main.data_root.clone(), main.data_root.clone());
    crate::app_menu::install(machine.clone(), cx);
    crate::window::install(
        move |label, cx| open_window(opened.clone(), &opened_root, glass, label, cx),
        move |cx| workspace_for(fresh.clone(), &fresh_root, glass, cx),
        cx,
    );
    crate::workspace::quick_composer::install_quick_composer(&workspace, main.global_hotkey, cx);
    let mut shell = Shell::new(machine, workspace, cx);
    shell.notify = notify;
    shell
}

fn decorate(glass: bool, window: &mut Window, cx: &mut Context<Shell>) {
    cx.defer_in(window, move |_, window, cx| {
        place_traffic_lights(window, TrafficLights::MINICODE);
        if let Some(prefs) = cx.try_global::<crate::settings::appearance::Preferences>() {
            let zoom = prefs.ui_scale;
            window.set_content_zoom(zoom, cx);
        }
        if glass {
            crate::glass::apply_window(window, crate::glass::window_glass(cx));
        }
    });
}

pub(crate) fn workspace_for(
    machine: Option<Machine>,
    data_root: &Path,
    glass: bool,
    cx: &mut App,
) -> Entity<Workspace> {
    cx.new(|cx| {
        Workspace::new(
            machine,
            DeviceSettings::load(data_root),
            None,
            None,
            glass,
            cx,
        )
    })
}

pub(crate) fn open_window(
    machine: Option<Machine>,
    data_root: &Path,
    glass: bool,
    label: String,
    cx: &mut App,
) -> gpui::Result<()> {
    let settings = DeviceSettings::load(data_root);
    let restored = crate::window::state::restored(&settings, &label);
    let options =
        minicode_launch::window_options(APP.title, true, APP.app_owns_titlebar_drag, restored, cx);
    cx.open_window(options, move |window, cx| {
        cx.new(|cx| {
            decorate(glass, window, cx);
            if let Some(machine) = &machine {
                match minicode_connection::connectivity::install(&machine.machines, window, cx) {
                    Ok(binding) => cx.on_release(move |_, _| drop(binding)).detach(),
                    Err(error) => eprintln!("{error}"),
                }
            }
            let workspace =
                cx.new(|cx| Workspace::new(machine.clone(), settings, None, None, glass, cx));
            crate::window::watch(&workspace, &label, window, cx);
            let mut shell = Shell::new(machine, workspace, cx);
            shell.notify = notification_host::shared(cx);
            shell
        })
    })?;
    Ok(())
}

fn refuse(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(2);
}
