#[cfg(test)]
mod captures;
mod connect;
mod dump;
mod format;
mod macos;
mod notch;
mod prefs;
mod readings;
mod settings;
#[cfg(test)]
#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::rc::Rc;

use gpui::{ActivationPolicy, AppContext, Global, KeyBinding, Menu, MenuItem};
use minicode_connection::runtime;
use minicode_launch::AppIdentity;
use minicode_launch::{Environment, Quit, REAL_DATA_ENV, parse};
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

use crate::connect::Feed;
use crate::notch::Notch;
use crate::prefs::Prefs;
use crate::settings::window::CloseSettings;

const APP: AppIdentity = AppIdentity {
    title: "Minicode Widget",
    data_folder: "Minicode Widget",
    last_window_quits: false,
    app_owns_titlebar_drag: false,
};

const DUMP: &str = "--dump";
const QUIT_TITLE: &str = "Quit Minicode Widget";

struct Root(
    #[allow(dead_code, reason = "holding the notch keeps it and its windows alive")]
    gpui::Entity<Notch>,
);

impl Global for Root {}

struct OpenSettings(Rc<dyn Fn(&mut gpui::App)>);

impl Global for OpenSettings {}

struct Runtime(
    #[allow(
        dead_code,
        reason = "holding the runtime keeps the connection tasks alive"
    )]
    tokio::runtime::Runtime,
);

impl Global for Runtime {}

fn exit_with(message: String) -> ! {
    eprintln!("{message}");
    std::process::exit(2);
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let dump = args.iter().any(|arg| arg == DUMP);
    args.retain(|arg| arg != DUMP);
    let real_data = std::env::var(REAL_DATA_ENV).ok();
    let home = std::env::var("HOME").ok();
    let env = Environment {
        debug_build: cfg!(debug_assertions) && !dump,
        real_data: real_data.as_deref(),
        home: home.as_deref(),
        xdg_config_home: None,
    };
    let launch = parse(&APP, args, &env).unwrap_or_else(|error| exit_with(error));
    let runtime = runtime()
        .unwrap_or_else(|error| exit_with(format!("cannot start the connection runtime: {error}")));
    let handle = runtime.handle().clone();
    let app = gpui_platform::application().with_assets(minicode_ui::icon::IconAssets);
    app.on_reopen(|cx| {
        if let Some(OpenSettings(open)) = cx.try_global::<OpenSettings>() {
            open.clone()(cx);
        }
    });
    app.run(move |cx| {
        cx.set_global(Runtime(runtime));
        cx.set_activation_policy(ActivationPolicy::Accessory);
        let feed = Feed::start(launch.mock.as_ref(), connect::client_id(dump), handle, cx)
            .unwrap_or_else(|error| exit_with(error));
        if dump {
            dump::run(feed, cx);
            return;
        }
        cx.set_global(derive_theme(&DEFAULT_APPEARANCE));
        minicode_platform::reduce_motion::refresh_reduce_motion(cx);
        let prefs = cx.new(|_| Prefs::load(settings::store::path(&launch.data_root)));
        let feed = Rc::new(feed);
        let open_settings: Rc<dyn Fn(&mut gpui::App)> = {
            let (feed, prefs) = (feed.clone(), prefs.clone());
            Rc::new(move |cx| settings::window::open(feed.clone(), prefs.clone(), cx))
        };
        cx.set_global(OpenSettings(open_settings.clone()));
        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.bind_keys([
            KeyBinding::new("cmd-q", Quit, None),
            KeyBinding::new("cmd-w", CloseSettings, Some("WidgetSettings")),
            KeyBinding::new("escape", CloseSettings, Some("WidgetSettings")),
        ]);
        cx.set_menus(vec![Menu {
            name: APP.title.into(),
            items: vec![MenuItem::action(QUIT_TITLE, Quit)],
            disabled: false,
        }]);
        let notch = cx.new(|cx| Notch::new(feed, prefs, open_settings, cx));
        cx.set_global(Root(notch));
    });
}
