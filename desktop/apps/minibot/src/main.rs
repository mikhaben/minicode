#[cfg(test)]
mod accessibility;
mod activity;
mod app;
mod archive_dialog;
mod capture;
mod card_stage;
mod cards;
mod chat_head;
mod composer;
mod conversation;
#[cfg(test)]
mod dialog_audit;
mod draft_files;
mod drafts;
mod drive;
mod escape_stop;
mod file_preview;
mod files;
mod identity;
mod island;
#[cfg(test)]
mod journeys;
mod live;
mod model_pill;
mod new_side_chat;
#[cfg(all(test, target_os = "macos"))]
mod parity_capture;
mod platform;
mod queue;
mod rail;
mod receipts;
#[cfg(all(test, target_os = "macos"))]
mod replay_capture;
#[cfg(test)]
mod routines_visuals_capture;
mod search;
mod session_agent;
mod side_column;
mod side_data;
mod startup;
#[cfg(test)]
#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;
#[cfg(test)]
mod switch_archive_visuals_capture;
use minibot_native::states;
mod store;
mod subagent_panel;
mod unconfirmed;
mod viewer;

use minibot_native::{mascot, motion};
use minicode_connection::runtime;
use minicode_launch::{AppIdentity, launch_or_exit, run_with};

use crate::app::{MiniApp, register_fonts};
use crate::capture::launch_state;
use crate::drive::read_workload;
use crate::mascot::MiniAssets;

use minicode_ui::type_scale::INTER_NORMAL_LEADING;

const APP: AppIdentity = AppIdentity {
    title: minibot_native::machine_services::PRODUCT,
    data_folder: "com.mikeben.minibot.native",
    last_window_quits: true,
    app_owns_titlebar_drag: false,
};

fn exit_with(message: String) -> ! {
    eprintln!("{message}");
    std::process::exit(2);
}

fn main() {
    let launch = launch_or_exit(&APP);
    let (platform, theme) = launch_state(&launch).unwrap_or_else(|error| exit_with(error));
    let drive = launch
        .drive
        .as_deref()
        .map(|path| read_workload(path).unwrap_or_else(|error| exit_with(error)));
    let runtime = runtime().unwrap_or_else(|error| {
        eprintln!("cannot start the connection runtime: {error}");
        std::process::exit(1);
    });
    run_with(APP, launch, None, MiniAssets, move |launch, window, cx| {
        if let Err(error) = register_fonts(cx) {
            eprintln!("cannot load the bundled fonts: {error:#}");
            std::process::exit(1);
        }
        minicode_ui::field::bind_keys(cx);
        minicode_ui::text_selection::bind_keys(cx);
        let notifications = if launch.screenshot.is_some() {
            app::notify_host::Effects::silent()
        } else {
            app::notify_host::Effects::system()
        };
        let app = MiniApp::new(
            launch,
            drive,
            theme,
            platform,
            runtime,
            notifications,
            window,
            cx,
        );
        app.install_connectivity(window, cx);
        app
    });
}
