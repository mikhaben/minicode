#[path = "../../../crates/connection/tests/support/mod.rs"]
mod support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    AppContext, Context, Entity, Focusable, IntoElement, ParentElement, Render, Styled,
    TestAppContext, VisualTestContext, Window, div, px,
};
use minicode_app_client::rules::workspace_tabs::new_file_tab;
use minicode_connection::link::ConnectInfo;
use minicode_connection::machines::Machines;
use minicode_connection::minicode_protocol::history::SessionFolder;
use minicode_connection::minicode_protocol::sessions::HostSession;
use minicode_native::composer::operator::{OPERATOR_CONFIRM, OPERATOR_PILL, OPERATOR_ROW};
use minicode_native::composer::{Composer, ComposerEvent};
use minicode_native::composer_menus::{
    ComposerMenus, FOLDER_PICKER, MCP_PICKER, MENTION_PICKER, SKILL_PICKER,
};
use minicode_native::machine::Machine;
use minicode_native::palette::remember_opened;
use minicode_native::workspace::folders::FolderTarget;
use minicode_theme::{DEFAULT_APPEARANCE, derive_theme};

const MINICODE: &str = "/Users/demo/code/minicode";

struct Host {
    composer: Entity<Composer>,
    machine: Machine,
    events: Vec<ComposerEvent>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .flex_col()
            .justify_end()
            .child(div().w(px(560.)).child(self.composer.clone()))
    }
}

type Mounted<'a> = (
    Entity<Host>,
    &'a mut VisualTestContext,
    (support::MockServer, tokio::runtime::Runtime),
);

fn session() -> HostSession {
    serde_json::from_value(serde_json::json!({
        "projectId": "project-minicode", "app": "minicode", "revision": 1, "status": "idle",
        "createdAt": 0, "updatedAt": 0,
        "session": {
            "id": "session-rich", "harness": "claude", "model": "", "modelSettings": {},
            "runtimeMode": "supervised", "title": "S", "cwd": MINICODE, "blocks": []
        }
    }))
    .expect("a session in the demo project")
}

fn menus(host: &Entity<Host>, cx: &mut VisualTestContext) -> Entity<ComposerMenus> {
    host.read_with(cx, |host, cx| host.composer.read(cx).menus().clone())
}

fn text(host: &Entity<Host>, cx: &mut VisualTestContext) -> String {
    host.read_with(cx, |host, cx| {
        host.composer
            .read(cx)
            .draft(cx)
            .map(|draft| draft.text)
            .unwrap_or_default()
    })
}

fn sent(host: &Entity<Host>, cx: &mut VisualTestContext) -> usize {
    host.read_with(cx, |host, _| {
        host.events
            .iter()
            .filter(|event| matches!(event, ComposerEvent::Send { .. }))
            .count()
    })
}

fn until(
    host: &Entity<Host>,
    cx: &mut VisualTestContext,
    label: &str,
    mut probe: impl FnMut(&ComposerMenus, &gpui::App) -> bool,
) {
    let menus = menus(host, cx);
    let started = Instant::now();
    loop {
        cx.run_until_parked();
        if menus.read_with(cx, |menus, cx| probe(menus, cx)) {
            return;
        }
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not happen"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn mount(cx: &mut TestAppContext) -> Option<Mounted<'_>> {
    let followed = session();
    mount_with(cx, move |composer, cx| {
        composer.follow_session(&followed, cx)
    })
}

fn mount_with(
    cx: &mut TestAppContext,
    follow: impl FnOnce(&mut Composer, &mut Context<Composer>),
) -> Option<Mounted<'_>> {
    cx.executor().allow_parking();
    cx.update(|cx| {
        let theme = derive_theme(&DEFAULT_APPEARANCE);
        cx.set_global(minicode_ui::FieldColors::minicode(&theme));
        cx.set_global(theme);
        minicode_ui::field::bind_keys(cx);
    });
    let runtime = minicode_connection::runtime().expect("the connection runtime");
    let server = support::serve("demo");
    let source = Arc::new(ConnectInfo {
        url: server.url.clone(),
        ticket: server.ticket.clone(),
    });
    let machine = cx.update(|cx| {
        let machines = cx.new(|_| Machines::new(runtime.handle().clone(), support::options()));
        Machine::local(machines, source, cx)
    });
    let (host, cx) = cx.add_window_view(|_, cx| {
        let composer = cx.new(|cx| Composer::new(None, false, machine.clone(), cx));
        cx.subscribe(&composer, |host: &mut Host, _, event, _| {
            host.events.push(event.clone())
        })
        .detach();
        Host {
            composer,
            machine,
            events: Vec::new(),
        }
    });
    host.update_in(cx, |host, window, cx| {
        host.composer.update(cx, follow);
        window.focus(&host.composer.focus_handle(cx), cx);
    });
    until(&host, cx, "the project files load", |menus, _| {
        menus.files_listed()
    });
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    until(
        &host,
        cx,
        "the composer's models load so it can send",
        |_, cx| !composer.read(cx).models_pending(cx),
    );
    Some((host, cx, (server, runtime)))
}

#[gpui::test]
fn tab_inserts_the_picked_skill_and_leaves_the_caret_after_its_space(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("é then /rev");
    until(&host, cx, "the session's skills load", |menus, _| {
        menus
            .ranked_skills()
            .first()
            .is_some_and(|skill| skill.invocation == "review")
    });
    assert!(
        cx.debug_bounds(SKILL_PICKER).is_some(),
        "a slash token opens the skill picker above the composer"
    );
    cx.simulate_keystrokes("tab");
    cx.simulate_input("now");
    assert_eq!(
        text(&host, cx),
        "é then /review now",
        "the caret lands after the inserted space, counted in UTF-16 units"
    );
    assert!(cx.debug_bounds(SKILL_PICKER).is_none());
}

#[gpui::test]
fn enter_picks_the_highlighted_file_instead_of_sending(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("see @main");
    until(&host, cx, "files rank for the query", |menus, cx| {
        !menus.ranked_files(cx).is_empty()
    });
    assert!(cx.debug_bounds(MENTION_PICKER).is_some());
    let picked = menus(&host, cx).read_with(cx, |menus, cx| {
        let files = menus.ranked_files(cx);
        files[1 % files.len()].file.name.clone()
    });
    cx.simulate_keystrokes("down enter");
    cx.simulate_input("x");
    assert_eq!(sent(&host, cx), 0, "enter in an open menu never sends");
    let now = text(&host, cx);
    assert!(
        now.starts_with("see @") && now.ends_with(&format!("{picked} x")),
        "down moves to the second row and enter inserts it: {now:?}"
    );
}

#[gpui::test]
fn a_note_ranks_ahead_of_files_and_inserts_its_note_path(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("@review-check");
    until(&host, cx, "the notes load", |menus, cx| {
        menus
            .ranked_files(cx)
            .first()
            .is_some_and(|file| file.file.path.starts_with("note:"))
    });
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&host, cx), "@note/review-checklist ");
}

#[gpui::test]
fn escape_closes_the_menu_and_enter_with_no_match_sends_the_text(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("/");
    until(&host, cx, "the session's skills load", |menus, _| {
        !menus.ranked_skills().is_empty()
    });
    let first =
        menus(&host, cx).read_with(cx, |menus, _| menus.ranked_skills()[0].invocation.clone());
    cx.simulate_keystrokes("enter");
    assert_eq!(
        text(&host, cx),
        format!("/{first} "),
        "enter on a bare slash picks the top row"
    );
    assert_eq!(sent(&host, cx), 0);
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("/zzzz");
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds(SKILL_PICKER).is_none(), "escape closes it");
    assert_eq!(text(&host, cx), "/zzzz", "escape leaves the text alone");
    cx.simulate_input("z");
    assert!(
        cx.debug_bounds(SKILL_PICKER).is_some(),
        "a changed query opens the menu again"
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(
        sent(&host, cx),
        1,
        "with nothing matching, enter closes the menu and sends as usual"
    );
}

#[gpui::test]
fn a_new_chat_lists_its_project_skills_from_the_skills_topic(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount_with(cx, |composer, cx| {
        composer.follow_draft(
            Some("project-minicode".to_owned()),
            MINICODE.to_owned(),
            "claude".to_owned(),
            cx,
        )
    }) else {
        return;
    };
    cx.simulate_input("/des");
    until(&host, cx, "the project's skills load", |menus, _| {
        menus
            .ranked_skills()
            .first()
            .is_some_and(|skill| skill.invocation == "design")
    });
    cx.simulate_keystrokes("tab");
    assert_eq!(text(&host, cx), "/design ");
}

#[gpui::test]
fn a_file_opened_in_the_project_leads_the_bare_mention_list(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    let opened = format!("{MINICODE}/src/lib.rs");
    cx.simulate_input("@");
    until(&host, cx, "files rank", |menus, cx| {
        !menus.ranked_files(cx).is_empty()
    });
    let first = |cx: &mut VisualTestContext| {
        menus(&host, cx).read_with(cx, |menus, cx| {
            menus
                .ranked_files(cx)
                .into_iter()
                .map(|file| file.file.path)
                .find(|path| !path.starts_with("note:"))
        })
    };
    assert_ne!(
        first(cx).as_deref(),
        Some(opened.as_str()),
        "the file is not the first file on its own merit"
    );
    cx.update(|_, cx| {
        let tab = new_file_tab(
            "t".into(),
            &opened,
            &format!("{MINICODE}/"),
            false,
            None,
            None,
        );
        remember_opened(&tab, cx);
    });
    assert_eq!(first(cx).as_deref(), Some(opened.as_str()));
}

fn notice(host: &Entity<Host>, cx: &mut VisualTestContext) -> Option<String> {
    host.read_with(cx, |host, cx| {
        host.composer.read(cx).file_notice().map(str::to_owned)
    })
}

fn settle(host: &Entity<Host>, cx: &mut VisualTestContext, label: &str) {
    let started = Instant::now();
    while !text(host, cx).is_empty() && notice(host, cx).is_none() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{label} did not settle"
        );
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui::test]
fn a_leading_draft_command_saves_the_rest_as_the_session_s_draft(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("/dra");
    until(&host, cx, "the draft command lists", |menus, _| {
        menus
            .ranked_skills()
            .first()
            .is_some_and(|skill| skill.invocation == "draft")
    });
    cx.simulate_keystrokes("tab");
    cx.simulate_input("ship it");
    assert_eq!(text(&host, cx), "/draft ship it");
    cx.simulate_keystrokes("enter");
    settle(&host, cx, "the draft save");
    assert_eq!(sent(&host, cx), 0, "a draft never starts a turn");
    assert_eq!(text(&host, cx), "", "a saved draft leaves the composer");
    assert_eq!(notice(&host, cx), None);
    cx.simulate_input("/draft again");
    cx.simulate_keystrokes("enter");
    settle(&host, cx, "the second draft save");
    assert!(
        notice(&host, cx).is_some_and(|notice| notice.starts_with("Saving the draft failed")),
        "the machine refuses a second draft, which proves the first one reached it"
    );
    assert_eq!(
        text(&host, cx),
        "/draft again",
        "a refused draft keeps its text"
    );
}

#[gpui::test]
fn a_session_holding_a_draft_offers_no_draft_command(cx: &mut TestAppContext) {
    let mut drafted = session();
    drafted.session.blocks = vec![std::sync::Arc::new(
        serde_json::from_value(serde_json::json!({
            "role": "user", "id": "d1", "text": "kept", "draft": true
        }))
        .expect("a draft block"),
    )];
    let Some((host, cx, _server)) = mount_with(cx, move |composer, cx| {
        composer.follow_session(&drafted, cx)
    }) else {
        return;
    };
    cx.simulate_input("/");
    until(&host, cx, "the commands list", |menus, _| {
        menus
            .ranked_skills()
            .iter()
            .any(|skill| skill.invocation == "compact")
    });
    assert!(menus(&host, cx).read_with(cx, |menus, _| {
        menus
            .ranked_skills()
            .iter()
            .all(|skill| skill.invocation != "draft")
    }));
}

#[gpui::test]
fn compact_alone_compacts_and_a_running_turn_keeps_it_as_text(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    composer.update(cx, |composer, cx| composer.set_busy(true, cx));
    cx.simulate_input("/compact");
    cx.simulate_keystrokes("escape enter");
    assert_eq!(text(&host, cx), "/compact", "a running turn cannot compact");
    composer.update(cx, |composer, cx| composer.set_busy(false, cx));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(sent(&host, cx), 0, "compact is not sent as a message");
    assert_eq!(text(&host, cx), "");
    cx.simulate_input("/compact");
    cx.simulate_keystrokes("escape enter");
    let started = Instant::now();
    while notice(&host, cx).is_none() && started.elapsed() < Duration::from_secs(20) {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(
        notice(&host, cx).is_some_and(|notice| notice.starts_with("Compacting failed")),
        "the first compact's turn is still running on the machine, so it reached it"
    );
}

fn folder(id: &str, name: &str) -> SessionFolder {
    SessionFolder {
        id: id.into(),
        project_id: "project-minicode".into(),
        name: name.into(),
        collapsed: true,
        sort: 0,
        color_index: None,
        custom_color: None,
        session_ids: Vec::new(),
    }
}

fn placed(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<FolderTarget> {
    host.read_with(cx, |host, _| {
        host.events
            .iter()
            .filter_map(|event| match event {
                ComposerEvent::PlaceInFolder(target) => Some(target.clone()),
                _ => None,
            })
            .collect()
    })
}

fn sent_texts(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<String> {
    host.read_with(cx, |host, _| {
        host.events
            .iter()
            .filter_map(|event| match event {
                ComposerEvent::Send { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    })
}

fn with_folders(
    host: &Entity<Host>,
    cx: &mut VisualTestContext,
    folders: Option<Vec<SessionFolder>>,
) {
    let composer = host.read_with(cx, |host, _| host.composer.clone());
    composer.update(cx, |composer, cx| composer.set_session_folders(folders, cx));
}

#[gpui::test]
fn picking_add_to_folder_names_a_new_folder_and_sends_only_the_message(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    with_folders(&host, cx, Some(vec![folder("f1", "Design")]));
    cx.simulate_input("/add-to");
    until(&host, cx, "the folder command lists", |menus, _| {
        menus
            .ranked_skills()
            .first()
            .is_some_and(|skill| skill.invocation == "add-to-folder")
    });
    cx.simulate_keystrokes("tab");
    assert!(
        cx.debug_bounds(FOLDER_PICKER).is_some(),
        "the folder picker opens"
    );
    cx.simulate_input("Ops");
    assert_eq!(
        text(&host, cx),
        "/add-to-folder ",
        "typing goes to the picker's own field"
    );
    assert_eq!(
        menus(&host, cx).read_with(cx, |menus, cx| menus.folder_rows(cx)),
        [FolderTarget::New("Ops".into())]
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(placed(&host, cx), [FolderTarget::New("Ops".into())]);
    assert!(cx.debug_bounds(FOLDER_PICKER).is_none());
    cx.simulate_input("fix the rail");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        sent_texts(&host, cx),
        ["fix the rail"],
        "the placed command is taken off and the message goes alone"
    );
}

#[gpui::test]
fn a_space_after_the_command_opens_the_picker_and_escape_returns_to_the_message(
    cx: &mut TestAppContext,
) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    with_folders(
        &host,
        cx,
        Some(vec![folder("f1", "Design"), folder("f2", "Backend")]),
    );
    cx.simulate_input("/add-to-folder");
    cx.simulate_keystrokes("escape space");
    assert!(cx.debug_bounds(FOLDER_PICKER).is_some());
    assert_eq!(
        text(&host, cx),
        "/add-to-folder",
        "the space opened the picker instead"
    );
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds(FOLDER_PICKER).is_none());
    cx.simulate_input("!");
    assert_eq!(
        text(&host, cx),
        "/add-to-folder!",
        "focus is back in the message"
    );
    cx.simulate_keystrokes("backspace enter");
    assert!(
        cx.debug_bounds(FOLDER_PICKER).is_some(),
        "sending an unplaced folder command opens the picker instead"
    );
    assert!(sent_texts(&host, cx).is_empty());
    cx.simulate_keystrokes("down enter");
    assert_eq!(placed(&host, cx), [FolderTarget::Existing("f2".into())]);
    assert_eq!(
        text(&host, cx),
        "/add-to-folder ",
        "a bare command gets its space"
    );
}

#[gpui::test]
fn without_a_project_folder_list_the_command_stays_text(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("/add-to");
    until(&host, cx, "the folder command lists", |menus, _| {
        menus
            .ranked_skills()
            .first()
            .is_some_and(|skill| skill.invocation == "add-to-folder")
    });
    cx.simulate_keystrokes("tab");
    assert!(cx.debug_bounds(FOLDER_PICKER).is_none());
    cx.simulate_input("x");
    cx.simulate_keystrokes("enter");
    assert_eq!(sent_texts(&host, cx), ["/add-to-folder x"]);
}

fn mcp_loaded(host: &Entity<Host>, cx: &mut VisualTestContext) {
    until(host, cx, "the MCP servers load", |menus, cx| {
        menus
            .mcp_rows(cx)
            .first()
            .is_some_and(|row| row.server.name == "docs")
    });
}

#[gpui::test]
fn a_picked_mcp_server_is_tagged_highlighted_and_named_to_the_harness(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("fix /mc");
    until(&host, cx, "the mcp command lists", |menus, _| {
        menus
            .ranked_skills()
            .first()
            .is_some_and(|skill| skill.invocation == "mcp")
    });
    cx.simulate_keystrokes("tab");
    assert!(cx.debug_bounds(MCP_PICKER).is_some());
    assert_eq!(text(&host, cx), "fix ", "the command leaves the message");
    mcp_loaded(&host, cx);
    assert_eq!(
        menus(&host, cx).read_with(cx, |menus, cx| {
            menus
                .mcp_rows(cx)
                .iter()
                .map(|row| (row.server.name.clone(), row.detail))
                .collect::<Vec<_>>()
        }),
        [
            ("docs".to_owned(), "Configured for this provider"),
            ("issues".to_owned(), "Different provider"),
            ("reference".to_owned(), "Different provider"),
        ],
        "only the session's harness's servers can be picked"
    );
    cx.simulate_keystrokes("enter");
    assert!(cx.debug_bounds(MCP_PICKER).is_none());
    assert_eq!(text(&host, cx), "fix @mcp/docs ");
    let link = derive_theme(&DEFAULT_APPEARANCE).link;
    let highlighted = host.read_with(cx, |host, cx| host.composer.read(cx).highlights().to_vec());
    assert!(
        highlighted
            .iter()
            .any(|highlight| highlight.range == (4..13) && highlight.color == link),
        "the tag is drawn as a link: {highlighted:?}"
    );
    cx.simulate_input("now");
    cx.simulate_keystrokes("enter");
    assert_eq!(
        sent_texts(&host, cx),
        [
            "MCP context: Use the configured server \"docs\" (claude) when relevant to this request.\n\nfix @mcp/docs now"
        ]
    );
}

#[gpui::test]
fn sending_mcp_alone_opens_the_picker_and_manage_opens_the_settings(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("/mcp");
    cx.simulate_keystrokes("escape enter");
    assert!(
        cx.debug_bounds(MCP_PICKER).is_some(),
        "/mcp sent alone opens the picker"
    );
    assert_eq!(text(&host, cx), "");
    assert!(sent_texts(&host, cx).is_empty());
    cx.simulate_keystrokes("escape");
    assert!(cx.debug_bounds(MCP_PICKER).is_none());
    cx.simulate_input("x");
    assert_eq!(text(&host, cx), "x", "escape returns to the message");
    cx.simulate_keystrokes("backspace");
    cx.simulate_input("/mcp");
    cx.simulate_keystrokes("escape enter");
    mcp_loaded(&host, cx);
    let manage = cx
        .debug_bounds("mcp-picker-manage")
        .expect("the Manage row")
        .center();
    cx.update(|window, _| window.activate_window());
    cx.simulate_click(manage, gpui::Modifiers::none());
    assert!(cx.debug_bounds(MCP_PICKER).is_none());
    assert!(
        host.read_with(cx, |host, _| {
            host.events
                .iter()
                .any(|event| matches!(event, ComposerEvent::OpenMcpSettings))
        }),
        "Manage asks for the MCP settings"
    );
}

fn mcp_details(host: &Entity<Host>, cx: &mut VisualTestContext) -> Vec<(String, &'static str)> {
    menus(host, cx).read_with(cx, |menus, cx| {
        menus
            .mcp_rows(cx)
            .iter()
            .map(|row| (row.server.name.clone(), row.detail))
            .collect()
    })
}

#[gpui::test]
fn a_new_chat_judges_mcp_servers_by_its_draft_s_harness(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount_with(cx, |composer, cx| {
        composer.follow_draft(
            Some("project-minicode".to_owned()),
            MINICODE.to_owned(),
            "codex".to_owned(),
            cx,
        )
    }) else {
        return;
    };
    cx.simulate_input("/mcp");
    cx.simulate_keystrokes("escape enter");
    until(&host, cx, "the MCP servers load", |menus, cx| {
        !menus.mcp_rows(cx).is_empty()
    });
    assert_eq!(
        mcp_details(&host, cx),
        [
            ("reference".to_owned(), "Configured for this provider"),
            ("docs".to_owned(), "Different provider"),
            ("issues".to_owned(), "Different provider"),
        ],
        "the draft's codex harness can use its own server"
    );
}

#[gpui::test]
fn an_mcp_tag_survives_a_composer_remount_through_its_kept_draft(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("fix /mcp");
    cx.simulate_keystrokes("tab");
    mcp_loaded(&host, cx);
    cx.simulate_keystrokes("enter");
    assert_eq!(text(&host, cx), "fix @mcp/docs ");
    let kept = host.read_with(cx, |host, cx| host.composer.read(cx).draft(cx));
    let followed = session();
    host.update_in(cx, |host, window, cx| {
        let machine = host.machine.clone();
        let composer = cx.new(|cx| Composer::new(kept, false, machine, cx));
        cx.subscribe(&composer, |host: &mut Host, _, event, _| {
            host.events.push(event.clone())
        })
        .detach();
        composer.update(cx, |composer, cx| composer.follow_session(&followed, cx));
        window.focus(&composer.focus_handle(cx), cx);
        host.composer = composer;
        cx.notify();
    });
    cx.run_until_parked();
    assert_eq!(text(&host, cx), "fix @mcp/docs ");
    let link = derive_theme(&DEFAULT_APPEARANCE).link;
    let highlighted = host.read_with(cx, |host, cx| host.composer.read(cx).highlights().to_vec());
    assert!(
        highlighted
            .iter()
            .any(|highlight| highlight.range == (4..13) && highlight.color == link),
        "the remounted tag is still drawn as a link: {highlighted:?}"
    );
    cx.simulate_keystrokes("enter");
    assert_eq!(
        sent_texts(&host, cx),
        [
            "MCP context: Use the configured server \"docs\" (claude) when relevant to this request.\n\nfix @mcp/docs "
        ]
    );
}

fn operator_on(host: &Entity<Host>, cx: &mut VisualTestContext) -> bool {
    host.read_with(cx, |host, cx| host.composer.read(cx).operator_on())
}

fn press_button(cx: &mut VisualTestContext, id: &'static str) {
    cx.update(|window, cx| {
        minicode_ui::locator::start_locating(cx);
        minicode_ui::locator::begin_frame(cx);
        window.refresh();
    });
    cx.run_until_parked();
    cx.update(|window, cx| {
        let located = minicode_ui::locator::located(cx).to_vec();
        let button =
            minicode_ui::locator::find(&located, &minicode_ui::locator::Find::Id(id.into()), None)
                .unwrap_or_else(|| panic!("{id} is not drawn"))
                .clone();
        minicode_ui::locator::press(&button, window, cx);
    });
    cx.run_until_parked();
}

fn press(cx: &mut VisualTestContext, selector: &'static str) {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} is not drawn"));
    cx.simulate_click(bounds.center(), gpui::Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn operator_alone_asks_first_then_turns_on_and_its_pill_turns_it_off(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    cx.simulate_input("/operator");
    cx.simulate_keystrokes("escape enter");
    assert_eq!(text(&host, cx), "", "the command leaves the composer");
    assert_eq!(sent(&host, cx), 0, "nothing goes to the agent");
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds(OPERATOR_CONFIRM).is_some(),
        "Operator asks before it turns on"
    );
    assert!(!operator_on(&host, cx));
    press_button(cx, "operator-confirm-confirm");
    let started = Instant::now();
    while !operator_on(&host, cx) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "Operator did not turn on"
        );
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds(OPERATOR_CONFIRM).is_none());
    press(cx, OPERATOR_PILL);
    assert!(
        cx.debug_bounds(OPERATOR_CONFIRM).is_none(),
        "turning it off asks nothing"
    );
    let started = Instant::now();
    while operator_on(&host, cx) {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "Operator did not turn off"
        );
        std::thread::sleep(Duration::from_millis(10));
        cx.run_until_parked();
    }
    assert!(cx.debug_bounds(OPERATOR_PILL).is_none());
}

#[gpui::test]
fn the_plus_menu_offers_operator_and_cancel_leaves_it_off(cx: &mut TestAppContext) {
    let Some((host, cx, _server)) = mount(cx) else {
        return;
    };
    press(cx, "composer-plus");
    press(cx, OPERATOR_ROW);
    assert!(cx.debug_bounds(OPERATOR_CONFIRM).is_some());
    press_button(cx, "operator-confirm-cancel");
    assert!(cx.debug_bounds(OPERATOR_CONFIRM).is_none());
    assert!(!operator_on(&host, cx));
}

#[gpui::test]
fn a_child_session_offers_no_operator_and_its_command_stays_a_message(cx: &mut TestAppContext) {
    let mut child = session();
    child.session.parent_session_id = Some("session-2".to_owned());
    let Some((host, cx, _server)) =
        mount_with(cx, move |composer, cx| composer.follow_session(&child, cx))
    else {
        return;
    };
    press(cx, "composer-plus");
    assert!(cx.debug_bounds(OPERATOR_ROW).is_none());
    cx.simulate_keystrokes("escape");
    cx.simulate_input("/operator");
    cx.simulate_keystrokes("escape enter");
    assert!(cx.debug_bounds(OPERATOR_CONFIRM).is_none());
    assert_eq!(sent_texts(&host, cx), ["/operator"]);
}
