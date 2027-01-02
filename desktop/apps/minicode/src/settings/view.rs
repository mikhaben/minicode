#[cfg(test)]
mod a11y_tests;
mod accounts_target;
mod capture;
#[cfg(test)]
pub(crate) mod control_tests;
mod history;
mod inbox_target;
pub use inbox_target::InboxTarget;
mod page;
mod pairing;
mod permissions_target;
#[path = "remaining/routes.rs"]
mod remaining;
mod search;

use gpui::{
    AnyView, App, Context, Entity, EventEmitter, FocusHandle, Focusable, Pixels, Render,
    ScrollHandle, SharedString, Subscription, Task, Window, div, prelude::*, px,
};
use minicode_ui::controls::{SettingsLook, SettingsNav, SettingsNavGroup, SettingsNavItem};
use minicode_ui::{Button, ButtonSize, Field, FieldKind, theme};

use super::PreferencesStore;
use super::accounts::AccountsOverview;
use super::appearance::AppearancePage;
use super::keybindings::{Changed, KeybindingsPage};
use super::machines::MachinesPage;
use super::pair_device::PairDevice;
use super::providers::ProvidersOverview;
use super::remaining::worktree_settings::WorktreeSettings;
use crate::machine::Machine;
use crate::shortcuts::Shortcuts;
use crate::window::TitlebarDrag;
use minicode_ui::type_scale::{LEADING_TIGHT, PX_12, PX_13, SM, TypeScaled};

#[derive(Clone)]
pub struct SettingsTarget {
    pub name: String,
    pub machine: Machine,
}

pub struct Dismiss;

pub(in crate::settings) const PAGE_WIDTH: f32 = 1024.;
pub(in crate::settings) const PAGE_BOTTOM: f32 = 64.;

pub(in crate::settings) fn page_padding(window: &Window) -> (Pixels, Pixels) {
    if window.viewport_size().width - px(200.) >= px(560.) {
        (px(32.), px(32.))
    } else {
        (px(20.), px(24.))
    }
}

pub struct SettingsView {
    history: Option<gpui::WeakEntity<crate::workspace::Workspace>>,
    targets: Vec<SettingsTarget>,
    selected: usize,
    project: Option<(minicode_connection::machines::MachineId, String)>,
    page: SharedString,
    panel: Option<AnyView>,
    pair: Option<Entity<PairDevice>>,
    pair_closed: Option<Subscription>,
    store: PreferencesStore,
    shortcuts: Shortcuts,
    error: Option<String>,
    bindings_changed: Option<Subscription>,
    focus: FocusHandle,
    peer_targets: std::collections::HashSet<minicode_connection::machines::MachineId>,
    _peers_changed: Option<Subscription>,
    appearance: Option<Entity<AppearancePage>>,
    search: Entity<Field>,
    search_active: usize,
    search_activity: minicode_ui::menu::picker::PickerActivity,
    search_anchor: minicode_ui::popover::AnchorSlot,
    _search_changed: Option<Subscription>,
    reveal: super::search::Reveal,
    scroll: ScrollHandle,
    scrollbar_drag: minicode_ui::scrollbar::ScrollbarState,
    pending_scroll: bool,
    remaining_context: super::remaining::context::PageContext,
    reveal_timer: Option<Task<()>>,
    pub(crate) glass: bool,
    platforms: std::collections::HashMap<
        minicode_connection::machines::MachineId,
        minicode_connection::minicode_protocol::backend::Platform,
    >,
    _describing: Vec<Task<()>>,
}

impl EventEmitter<Dismiss> for SettingsView {}
impl Focusable for SettingsView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsView {
    pub fn new(
        targets: Vec<SettingsTarget>,
        store: PreferencesStore,
        shortcuts: Shortcuts,
        cx: &mut Context<Self>,
    ) -> Self {
        let (shortcuts, error) = match shortcuts.reload(&store.borrow()) {
            Ok(shortcuts) => (shortcuts, None),
            Err(error) => (shortcuts, Some(error)),
        };
        let peers_changed = cx
            .try_global::<crate::machine_services::MachineServices>()
            .map(|services| services.peers.clone())
            .map(|peers| cx.observe(&peers, |view: &mut Self, _, cx| view.sync_peer_targets(cx)));
        let search = cx.new(|cx| {
            let mut field = Field::new(FieldKind::SingleLine, cx);
            field.set_label("Search settings");
            field.set_placeholder("Search settings", cx);
            field.set_search();
            field.set_combobox(false, cx);
            field
        });
        let page: SharedString = {
            let stored = store.borrow();
            let page = match stored.get("monocode.settingsSection") {
                Some("connections") => "machines",
                Some("providers") => "clis",
                Some("machines" | "clis") => "general",
                Some(page) => page,
                None => "general",
            };
            if super::sections::GROUPS
                .iter()
                .flat_map(|group| group.sections)
                .any(|(id, _)| *id == page)
            {
                page.to_owned().into()
            } else {
                "general".into()
            }
        };
        let mut view = Self {
            history: None,
            targets,
            selected: 0,
            project: None,
            page: page.clone(),
            panel: None,
            pair: None,
            pair_closed: None,
            store,
            shortcuts,
            error: None,
            bindings_changed: None,
            focus: cx.focus_handle(),
            peer_targets: Default::default(),
            _peers_changed: peers_changed,
            appearance: None,
            search,
            search_active: 0,
            search_activity: Default::default(),
            search_anchor: Default::default(),
            _search_changed: None,
            reveal: Default::default(),
            scroll: ScrollHandle::new(),
            scrollbar_drag: Default::default(),
            pending_scroll: false,
            remaining_context: Default::default(),
            reveal_timer: None,
            glass: false,
            platforms: Default::default(),
            _describing: Vec::new(),
        };
        view.sync_peer_targets(cx);
        view.select(page, cx);
        view.error = error.or(view.error);
        view
    }

    pub fn set_project(
        &mut self,
        project: Option<(minicode_connection::machines::MachineId, String)>,
        cx: &mut Context<Self>,
    ) {
        if self.project == project {
            return;
        }
        self.project = project;
        let selected = self.project.as_ref().and_then(|(machine, _)| {
            self.targets
                .iter()
                .position(|target| target.machine.id == *machine)
        });
        let changed_machine = selected.is_some_and(|selected| selected != self.selected);
        if let Some(selected) = selected {
            self.selected = selected;
        }
        if changed_machine || self.page.as_ref() == "worktrees" {
            self.select(self.page.clone(), cx);
        }
        cx.notify();
    }

    pub fn project_cwd(&self) -> Option<&str> {
        let (machine, cwd) = self.project.as_ref()?;
        self.targets
            .get(self.selected)
            .filter(|target| target.machine.id == *machine)
            .map(|_| cwd.as_str())
    }

    fn sync_peer_targets(&mut self, cx: &mut Context<Self>) {
        let Some(services) = cx
            .try_global::<crate::machine_services::MachineServices>()
            .cloned()
        else {
            return;
        };
        let selected = self
            .targets
            .get(self.selected)
            .map(|target| target.machine.id.clone());
        self.targets
            .retain(|target| !self.peer_targets.contains(&target.machine.id));
        self.peer_targets.clear();
        for peer in &services.peers.read(cx).rows {
            let id = peer.machine();
            if self.targets.iter().any(|target| target.machine.id == id) {
                continue;
            }
            self.peer_targets.insert(id.clone());
            self.targets.push(SettingsTarget {
                name: peer.name.clone(),
                machine: Machine {
                    machines: services.machines.clone(),
                    id,
                },
            });
        }
        self.selected = selected
            .as_ref()
            .and_then(|id| {
                self.targets
                    .iter()
                    .position(|target| &target.machine.id == id)
            })
            .unwrap_or(0);
        if selected.is_some_and(|id| !self.targets.iter().any(|target| target.machine.id == id)) {
            self.select(self.page.clone(), cx);
        }
        cx.notify();
    }

    #[cfg(test)]
    pub(crate) fn tools(&self) -> Option<Entity<super::remaining::tools::Tools>> {
        self.panel.clone()?.downcast().ok()
    }

    pub fn page(&self) -> &str {
        &self.page
    }

    #[cfg(test)]
    pub fn appearance_page(&self) -> Option<Entity<AppearancePage>> {
        self.appearance.clone()
    }

    #[cfg(test)]
    pub fn scroll_extent(&self) -> f32 {
        f32::from(self.scroll.max_offset().y)
    }

    pub fn select(&mut self, page: SharedString, cx: &mut Context<Self>) {
        if page.as_ref() == "pair" {
            self.open_pairing(cx);
            return;
        }
        self.pair = None;
        self.pair_closed = None;
        self.panel = None;
        self.appearance = None;
        self.scroll.set_offset(gpui::point(px(0.), px(0.)));
        self.bindings_changed = None;
        self.error = None;
        self.page = page;
        if self.page.as_ref() == "permissions" {
            self.describe_targets(cx);
            self.prefer_a_mac();
        }
        let target = self
            .targets
            .get(self.selected)
            .map(|target| target.machine.clone());
        self.panel = match self.page.as_ref() {
            "appearance" => {
                let page = cx.new(|cx| {
                    let mut page = AppearancePage::new(self.store.clone(), cx);
                    page.chat = self.page.as_ref() == "chat";
                    page.reveal = self.reveal.clone();
                    page
                });
                self.appearance = Some(page.clone());
                Some(page.into())
            }
            "keybindings" => match self.shortcuts.reload(&self.store.borrow()) {
                Ok(shortcuts) => {
                    let page = cx.new(|cx| {
                        let mut page = KeybindingsPage::new(shortcuts, self.store.clone(), cx);
                        page.reveal = self.reveal.clone();
                        page
                    });
                    self.bindings_changed =
                        Some(cx.subscribe(&page, |view, _, change: &Changed, cx| {
                            change.0.install(&view.shortcuts, cx);
                            crate::app_menu::refresh(cx);
                            view.shortcuts = change.0.clone();
                            if let Some(runtime) =
                                cx.try_global::<super::runtime::SettingsRuntime>().cloned()
                            {
                                cx.set_global(super::runtime::SettingsRuntime {
                                    shortcuts: change.0.clone(),
                                    ..runtime
                                });
                            }
                        }));
                    Some(page.into())
                }
                Err(error) => {
                    self.error = Some(error);
                    None
                }
            },
            "general" | "chat" | "permissions" | "mcp" | "skills" | "plugins" | "inbox"
            | "archive" => self.remaining_panel(target, cx),
            _ if target.is_none() => {
                self.error = Some("Connect a machine to edit its settings".into());
                None
            }
            "accounts" => target.map(|machine| {
                cx.new(|cx| {
                    let mut page = AccountsOverview::new(machine, cx);
                    page.reveal = self.reveal.clone();
                    page
                })
                .into()
            }),
            "clis" => target.map(|machine| {
                cx.new(|cx| {
                    let mut page = ProvidersOverview::new(machine, cx);
                    page.reveal = self.reveal.clone();
                    page
                })
                .into()
            }),
            "machines" => self
                .targets
                .first()
                .map(|target| target.machine.clone())
                .map(|machine| {
                    let page = cx.new(|cx| {
                        let mut page = MachinesPage::new(machine, cx);
                        page.reveal = self.reveal.clone();
                        page
                    });
                    self.bindings_changed = Some(cx.subscribe(
                        &page,
                        |view, _, _: &super::machines::PairRequested, cx| {
                            view.selected = 0;
                            view.select("pair".into(), cx);
                        },
                    ));
                    page.into()
                }),
            "worktrees" => {
                let project = self.project_cwd().unwrap_or_default().to_owned();
                target.map(|machine| {
                    let local = machine.id == minicode_connection::machines::MachineId::local();
                    cx.new(|cx| {
                        let mut page = WorktreeSettings::new(machine, project, local, cx);
                        page.set_reveal(self.reveal.clone(), cx);
                        page.set_machines(
                            self.targets
                                .iter()
                                .map(|target| target.machine.clone())
                                .collect(),
                            cx,
                        );
                        page
                    })
                    .into()
                })
            }
            _ => {
                self.error = Some(format!("Unknown settings page: {}", self.page));
                None
            }
        };
        if super::sections::GROUPS
            .iter()
            .flat_map(|group| group.sections)
            .any(|(id, _)| *id == self.page.as_ref())
        {
            let stored = match self.page.as_ref() {
                "machines" => "connections",
                "clis" => "providers",
                page => page,
            };
            if let Err(error) = self
                .store
                .borrow_mut()
                .set("monocode.settingsSection", stored)
            {
                self.error = Some(error.into());
            }
        }
        cx.notify();
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.bind_search(window, cx);
        if self.pending_scroll {
            let weak = cx.weak_entity();
            window.on_next_frame(move |_, cx| {
                let _ = weak.update(cx, |view, cx| {
                    view.scroll_to_revealed();
                    cx.notify();
                });
            });
        }
        let look = *theme(cx);
        let groups = super::sections::navigation();
        let weak = cx.weak_entity();
        let mut nav_look = SettingsLook::minicode(&look);
        nav_look.nav_text_size = SM.with_leading(LEADING_TIGHT);
        let nav = SettingsNav::new("settings-navigation", groups, self.page.clone(), nav_look)
            .on_select(move |page, _, cx| {
                let _ = weak.update(cx, |view, cx| view.select(page.clone(), cx));
            });
        let weak = cx.weak_entity();
        let back = SettingsNav::new(
            "close-settings",
            vec![SettingsNavGroup {
                heading: None,
                items: vec![SettingsNavItem {
                    id: "back".into(),
                    label: "Back".into(),
                    icon: Some(minicode_ui::HugeIcon::ArrowLeft.into()),
                    lead: None,
                    trailing: None,
                }],
            }],
            "",
            nav_look,
        )
        .on_select(move |_, _, cx| {
            let _ = weak.update(cx, |_, cx| cx.emit(Dismiss));
        });
        let page_header = self.page_header(self.machine_picker(cx), cx);
        let owns_scroll = self.page.as_ref() == "skills";
        let (pad_x, pad_top) = page_padding(window);
        let search = self.render_search(cx);
        let section = search::section_label(&self.page);
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(40.))
            .flex_none()
            .pl_3()
            .pr_2()
            .border_b_1()
            .border_color(look.stroke_separator)
            .titlebar_drag()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .text_step(PX_13)
                    .child(div().text_color(look.text_tertiary).child("Settings"))
                    .child(div().text_color(look.text_faint).child("/"))
                    .child(section),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .outside_titlebar_drag()
                    .when(self.page.as_ref() == "appearance", |row| {
                        row.child(
                            Button::quiet("restore-appearance", "Restore defaults")
                                .size(ButtonSize::Compact)
                                .icon(minicode_ui::HugeIcon::RotateCcw)
                                .on_click(cx.listener(|view, _, _, cx| {
                                    if let Some(page) = &view.appearance {
                                        page.update(cx, |page, cx| page.restore_defaults(cx));
                                    }
                                })),
                        )
                    })
                    .child(search),
            );
        div()
            .id("settings")
            .debug_selector(|| "settings".into())
            .relative()
            .children(minicode_ui::locator::surface(cx, "settings", "Settings"))
            .key_context("Settings")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &gpui::KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(Dismiss);
                }
            }))
            .flex()
            .size_full()
            .bg(crate::glass::body_fill(&look, self.glass, cx))
            .text_color(look.text)
            .child(
                div()
                    .w(px(200.))
                    .flex_none()
                    .flex()
                    .flex_col()
                    .border_r_1()
                    .border_color(look.stroke_separator)
                    .child(self.render_history(cx))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_h_0()
                            .px_2()
                            .pt_3()
                            .pb_2()
                            .child(div().flex_1().min_h_0().child(nav))
                            .child(crate::notice::cards::background::hidden_work(
                                false, window, cx,
                            ))
                            .child(back),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .child(header)
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .when(owns_scroll, |page| {
                                page.child(div().absolute().inset_0().children(self.panel.clone()))
                            })
                            .when(!owns_scroll, |page| {
                                page.child(
                                    div()
                                        .id("settings-page-scroll")
                                        .absolute()
                                        .inset_0()
                                        .overflow_y_scroll()
                                        .track_scroll(&self.scroll)
                                        .child(
                                            div()
                                                .w_full()
                                                .max_w(px(PAGE_WIDTH))
                                                .mx_auto()
                                                .px(pad_x)
                                                .pt(pad_top)
                                                .pb(px(PAGE_BOTTOM))
                                                .children(page_header)
                                                .children(self.panel.clone().map(|panel| {
                                                    let panel = div()
                                                        .when(
                                                            matches!(
                                                                self.page.as_ref(),
                                                                "general"
                                                                    | "chat"
                                                                    | "keybindings"
                                                                    | "archive"
                                                            ),
                                                            |panel| panel.pt(px(32.)),
                                                        )
                                                        .child(panel);
                                                    if self.page.as_ref() == "worktrees" {
                                                        self.reveal.control(
                                                            "project-worktrees",
                                                            panel,
                                                            cx,
                                                        )
                                                    } else {
                                                        panel.into_any_element()
                                                    }
                                                }))
                                                .children(self.page_trail(cx)),
                                        ),
                                )
                                .child(
                                    minicode_ui::scrollbar::scroll_handle_bar(
                                        &self.scroll,
                                        &self.scrollbar_drag,
                                        minicode_ui::scrollbar::ScrollbarColors::minicode(&look),
                                    ),
                                )
                            }),
                    ),
            )
            .children(self.pair.clone())
    }
}

#[cfg(test)]
#[path = "view/layout_tests.rs"]
mod layout_tests;

#[cfg(test)]
mod tests {
    use super::{SettingsTarget, SettingsView};
    use crate::machine::Machine;
    use gpui::{AppContext, TestAppContext};
    use minicode_connection::fake_service::FakeService;
    use minicode_connection::machines::{MachineId, Machines};
    use minicode_connection::minicode_peer_store::{DeviceKey, MemorySecrets, PeerStore};
    use minicode_connection::peers::{Peer, PeerIdentity, PeerPorts};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    #[gpui::test]
    fn settings_starts_on_general_and_reopens_the_saved_section(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated settings navigation");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let runtime = cx.read(|cx| {
            cx.global::<crate::settings::runtime::SettingsRuntime>()
                .clone()
        });
        let view = cx.new(|cx| {
            SettingsView::new(
                Vec::new(),
                runtime.store.clone(),
                runtime.shortcuts.clone(),
                cx,
            )
        });
        assert_eq!(
            view.read_with(cx, |view, _| view.page().to_owned()),
            "general"
        );
        view.update(cx, |view, cx| view.select("keybindings".into(), cx));
        drop(view);
        let reopened =
            cx.new(|cx| SettingsView::new(Vec::new(), runtime.store, runtime.shortcuts, cx));
        assert_eq!(
            reopened.read_with(cx, |view, _| view.page().to_owned()),
            "keybindings"
        );
    }

    #[gpui::test]
    fn invalid_persisted_section_ids_do_not_accept_internal_native_aliases(
        cx: &mut TestAppContext,
    ) {
        let root = tempfile::tempdir().expect("isolated settings navigation");
        cx.update(|cx| crate::settings::runtime::init(root.path(), cx));
        let runtime = cx.read(|cx| {
            cx.global::<crate::settings::runtime::SettingsRuntime>()
                .clone()
        });
        for invalid in ["", "unknown", "machines", "clis"] {
            runtime
                .store
                .borrow_mut()
                .set("monocode.settingsSection", invalid)
                .expect("synthetic saved section");
            let view = cx.new(|cx| {
                SettingsView::new(
                    Vec::new(),
                    runtime.store.clone(),
                    runtime.shortcuts.clone(),
                    cx,
                )
            });
            assert_eq!(
                view.read_with(cx, |view, _| view.page().to_owned()),
                "general",
                "{invalid}"
            );
        }
    }

    #[gpui::test]
    fn worktrees_uses_the_active_project_only_on_its_own_machine(cx: &mut TestAppContext) {
        let root = tempfile::tempdir().expect("isolated settings context");
        let runtime = minicode_connection::runtime().expect("synthetic connection runtime");
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        let view = cx.new(|cx| {
            SettingsView::new(
                vec![
                    SettingsTarget {
                        name: "Local".into(),
                        machine: Machine {
                            machines: machines.clone(),
                            id: MachineId::local(),
                        },
                    },
                    SettingsTarget {
                        name: "Remote".into(),
                        machine: Machine {
                            machines,
                            id: MachineId("remote-env".into()),
                        },
                    },
                ],
                Rc::new(RefCell::new(crate::device::DeviceSettings::load(
                    root.path(),
                ))),
                crate::shortcuts::Shortcuts::from_defaults(crate::shortcuts::default_bindings()),
                cx,
            )
        });
        view.update(cx, |view, cx| {
            view.set_project(
                Some((
                    MachineId("remote-env".into()),
                    "/synthetic/active-project".into(),
                )),
                cx,
            );
            view.select("worktrees".into(), cx);
        });
        let project = |cx: &gpui::App| {
            view.read(cx)
                .panel
                .clone()
                .expect("worktrees panel")
                .downcast::<super::WorktreeSettings>()
                .expect("worktrees page")
                .read(cx)
                .project(cx)
                .to_owned()
        };
        assert_eq!(cx.read(project), "/synthetic/active-project");
        view.update(cx, |view, cx| {
            view.selected = 0;
            view.select("worktrees".into(), cx);
        });
        assert_eq!(
            cx.read(project),
            "",
            "a remote path must not reach the local backend"
        );
    }

    #[gpui::test]
    async fn peer_arrival_updates_the_picker_and_removal_does_not_retarget_a_stale_index(
        cx: &mut TestAppContext,
    ) {
        cx.executor().allow_parking();
        let root = tempfile::tempdir().expect("isolated peer settings");
        let runtime = minicode_connection::runtime().expect("connection runtime");
        let fake = FakeService::default();
        let local = minicode_connection::local::LocalHost::new(
            fake.ports(root.path(), true, false),
            minicode_connection::local::LocalPolicy::InstallOnConnect,
            runtime.handle().clone(),
        );
        let peers = PeerPorts {
            store: PeerStore::new(
                root.path().join("peers.json"),
                Box::new(MemorySecrets::default()),
            ),
            key: DeviceKey::new(root.path().join("key")),
            app: "minicode",
        };
        let machines =
            cx.new(|_| Machines::new(runtime.handle().clone(), crate::app::client_options()));
        cx.update(|cx| {
            crate::machine_services::start(
                &machines,
                local,
                peers,
                PeerIdentity {
                    name: "Synthetic app".into(),
                    icon: None,
                    updated_at: 0,
                },
                runtime.handle().clone(),
                cx,
            )
        });
        let peers = cx.read(|cx| {
            cx.global::<crate::machine_services::MachineServices>()
                .peers
                .clone()
        });
        let (sent, received) = tokio::sync::oneshot::channel();
        let mut sent = Some(sent);
        let _loaded = cx.update(|cx| {
            cx.observe(&peers, move |_, _| {
                if let Some(sent) = sent.take() {
                    let _ = sent.send(());
                }
            })
        });
        runtime
            .spawn(async move { tokio::time::timeout(Duration::from_secs(10), received).await })
            .await
            .expect("initialization task")
            .expect("peer initialization within 10 seconds")
            .expect("peer list notification");
        let settings = Rc::new(RefCell::new(crate::device::DeviceSettings::load(
            root.path(),
        )));
        let view = cx.new(|cx| {
            SettingsView::new(
                vec![SettingsTarget {
                    name: "Synthetic hub".into(),
                    machine: Machine {
                        machines,
                        id: MachineId::local(),
                    },
                }],
                settings,
                crate::shortcuts::Shortcuts::from_defaults(crate::shortcuts::default_bindings()),
                cx,
            )
        });
        peers.update(cx, |peers, cx| {
            peers.rows.push(Peer {
                device_id: "peer-device".into(),
                environment_id: "peer-env".into(),
                name: "Synthetic peer".into(),
                base_url: "https://synthetic.invalid".into(),
                state: "disconnected".into(),
            });
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |view, _| view
                .targets
                .iter()
                .map(|target| target.machine.id.0.clone())
                .collect::<Vec<_>>()),
            vec!["local", "peer-env"]
        );
        view.update(cx, |view, _| view.selected = 1);
        peers.update(cx, |peers, cx| {
            peers.rows.clear();
            cx.notify();
        });
        cx.run_until_parked();
        assert_eq!(
            view.read_with(cx, |view, _| (
                view.selected,
                view.targets[view.selected].machine.id.clone()
            )),
            (0, MachineId::local())
        );
    }
}
