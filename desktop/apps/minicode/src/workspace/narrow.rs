use gpui::{Context, Window, px};
use minicode_app_client::rules::labels::harness_title;
use minicode_app_client::rules::navigator::SessionSort;
use minicode_app_client::rules::session_filters::{
    SessionSidebarFilters, SessionTimeFilter, harnesses_in_sessions,
};
use minicode_connection::minicode_protocol::HarnessId;
use minicode_ui::menu::{ActionMenu, MenuEntry, MenuItem};
use minicode_ui::popover::{Align, Anchor, AnchorSlot};
use serde_json::{Value, json};

use super::Workspace;
use crate::device::DeviceSettings;
use crate::listing::Narrowing;
use gpui::prelude::FluentBuilder;

pub const SESSION_SORT: &str = "minicode.sessionSort";
pub const SESSION_FILTERS: &str = "monocode.sessionSidebarFilters";
pub const NO_FILTER_MATCH: &str = "No sessions match these filters";
pub const MENU_WIDTH: f32 = 228.;
const PROVIDER_MARK: f32 = 14.;
const TIMES: [(SessionTimeFilter, &str); 4] = [
    (SessionTimeFilter::All, "All time"),
    (SessionTimeFilter::Today, "Today"),
    (SessionTimeFilter::LastWeek, "Last 7 days"),
    (SessionTimeFilter::LastMonth, "Last 30 days"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NarrowMenu {
    Filter,
    Group,
}

pub struct Narrow {
    pub filters: SessionSidebarFilters,
    pub sort: SessionSort,
    pub sort_chosen: bool,
    pub menu: Option<NarrowMenu>,
    pub filter_anchor: AnchorSlot,
    pub group_anchor: AnchorSlot,
    listed: String,
}

pub fn layout_sort(sessions_in_rail: bool) -> SessionSort {
    if sessions_in_rail {
        SessionSort::Project
    } else {
        SessionSort::Priority
    }
}

pub fn read_sort(text: Option<&str>) -> SessionSort {
    if text == Some("project") {
        SessionSort::Project
    } else {
        SessionSort::Priority
    }
}

pub fn sort_text(sort: SessionSort) -> &'static str {
    match sort {
        SessionSort::Project => "project",
        SessionSort::Priority => "priority",
    }
}

pub fn read_filters(text: Option<&str>) -> SessionSidebarFilters {
    let Some(parsed) = text.and_then(|text| serde_json::from_str::<Value>(text).ok()) else {
        return SessionSidebarFilters::default();
    };
    let flag = |value: &Value| value.as_bool() == Some(true);
    let status = &parsed["status"];
    let mut filters = SessionSidebarFilters {
        show_archived: flag(&parsed["showArchived"]),
        hidden_harnesses: parsed["hiddenHarnesses"]
            .as_array()
            .map(|list| {
                list.iter()
                    .filter_map(|item| serde_json::from_value::<HarnessId>(item.clone()).ok())
                    .collect()
            })
            .unwrap_or_default(),
        time: parsed["time"]
            .as_str()
            .and_then(SessionTimeFilter::parse)
            .unwrap_or_default(),
        ..SessionSidebarFilters::default()
    };
    filters.status.working = flag(&status["working"]);
    filters.status.needs_approval = flag(&status["needsApproval"]);
    filters.status.done = flag(&status["done"]);
    filters
}

pub fn filters_text(filters: &SessionSidebarFilters) -> String {
    json!({
        "showArchived": filters.show_archived,
        "hiddenHarnesses": filters.hidden_harnesses,
        "time": filters.time.as_str(),
        "status": {
            "working": filters.status.working,
            "needsApproval": filters.status.needs_approval,
            "done": filters.status.done,
        },
    })
    .to_string()
}

impl Narrow {
    pub fn new(settings: &DeviceSettings, sessions_in_rail: bool) -> Narrow {
        let stored = settings.get(SESSION_SORT);
        Narrow {
            filters: read_filters(settings.get(SESSION_FILTERS)),
            sort: stored.map_or(layout_sort(sessions_in_rail), |text| read_sort(Some(text))),
            sort_chosen: stored.is_some(),
            menu: None,
            filter_anchor: AnchorSlot::default(),
            group_anchor: AnchorSlot::default(),
            listed: String::new(),
        }
    }

    pub fn view(&self) -> Narrowing<'_> {
        Narrowing {
            filters: &self.filters,
            sort: self.sort,
        }
    }

    pub fn lists_anew(
        &mut self,
        project: Option<&str>,
        bucket: minicode_app_client::rules::navigator::NavigatorBucket,
    ) -> bool {
        let key = format!(
            "{:?}\0{project:?}\0{bucket:?}\0{:?}",
            self.sort, self.filters
        );
        let changed = key != self.listed;
        self.listed = key;
        changed
    }

    pub fn empty_message(&self) -> Option<&'static str> {
        self.filters.is_active().then_some(NO_FILTER_MATCH)
    }
}

impl Workspace {
    pub fn toggle_narrow_menu(&mut self, menu: NarrowMenu, cx: &mut Context<Self>) {
        self.narrow.menu = if self.narrow.menu == Some(menu) {
            None
        } else {
            self.menu = None;
            Some(menu)
        };
        cx.notify();
    }

    pub fn set_session_filters(&mut self, filters: SessionSidebarFilters, cx: &mut Context<Self>) {
        self.narrow.filters = filters;
        let saved = self
            .settings
            .set(SESSION_FILTERS, &filters_text(&self.narrow.filters));
        self.device_saved(saved, cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(super) fn follow_layout_sort(&mut self, cx: &mut Context<Self>) {
        let wanted = layout_sort(self.sessions_in_rail(cx));
        if !self.narrow.sort_chosen && self.narrow.sort != wanted {
            self.narrow.sort = wanted;
            self.refresh_rail(cx);
        }
    }

    pub fn set_session_sort(&mut self, sort: SessionSort, cx: &mut Context<Self>) {
        self.narrow.sort = sort;
        self.narrow.sort_chosen = true;
        self.narrow.menu = None;
        let saved = self.settings.set(SESSION_SORT, sort_text(sort));
        self.device_saved(saved, cx);
        self.refresh_rail(cx);
        cx.notify();
    }

    pub(super) fn narrow_menu(&self, cx: &mut Context<Self>) -> Option<ActionMenu> {
        let menu = self.narrow.menu?;
        let workspace = cx.entity().downgrade();
        let close = move |_, _: &mut Window, cx: &mut gpui::App| {
            let _ = workspace.update(cx, |workspace, cx| {
                workspace.narrow.menu = None;
                cx.notify();
            });
        };
        let pick = |change: Box<dyn Fn(&mut SessionSidebarFilters)>, cx: &mut Context<Self>| {
            let workspace = cx.entity().downgrade();
            move |_: &mut Window, cx: &mut gpui::App| {
                let _ = workspace.update(cx, |workspace, cx| {
                    let mut filters = workspace.narrow.filters.clone();
                    change(&mut filters);
                    workspace.set_session_filters(filters, cx);
                });
            }
        };
        match menu {
            NarrowMenu::Group => {
                let item = |label: &'static str, sort: SessionSort, cx: &mut Context<Self>| {
                    let workspace = cx.entity().downgrade();
                    MenuItem::new(label, move |_, cx| {
                        let _ = workspace
                            .update(cx, |workspace, cx| workspace.set_session_sort(sort, cx));
                    })
                    .selected(self.narrow.sort == sort)
                };
                Some(
                    ActionMenu::new(
                        "group-sessions-menu",
                        Anchor::Slot(self.narrow.group_anchor.clone()),
                        "Group by",
                        close,
                    )
                    .explorer()
                    .width(px(MENU_WIDTH))
                    .align(Align::End)
                    .entry(item("Project", SessionSort::Project, cx))
                    .entry(item("Priority", SessionSort::Priority, cx))
                    .when(
                        self.narrow.sort == SessionSort::Project
                            && self.machine_choices_with_states(cx).len() > 1,
                        |menu| {
                            let selected = self
                                .settings
                                .get(crate::listing::repositories::GROUP_ACROSS_MACHINES)
                                != Some("false");
                            let workspace = cx.entity().downgrade();
                            menu.entry(
                                MenuItem::new("Group across machines", move |_, cx| {
                                    let _ = workspace.update(cx, |workspace, cx| {
                                        let saved = workspace.settings.set(
                                            crate::listing::repositories::GROUP_ACROSS_MACHINES,
                                            if selected { "false" } else { "true" },
                                        );
                                        workspace.device_saved(saved, cx);
                                        workspace.narrow.menu = None;
                                        workspace.refresh_rail(cx);
                                        cx.notify();
                                    });
                                })
                                .selected(selected),
                            )
                        },
                    ),
                )
            }
            NarrowMenu::Filter => {
                let filters = &self.narrow.filters;
                let workspace = cx.entity().downgrade();
                let archived = MenuItem::new("Archived", move |_, cx| {
                    let _ = workspace.update(cx, |workspace, cx| {
                        let mut filters = workspace.narrow.filters.clone();
                        filters.show_archived = !filters.show_archived;
                        workspace.narrow.menu = None;
                        workspace.set_session_filters(filters, cx);
                    });
                })
                .selected(filters.show_archived);
                let mut entries = vec![
                    MenuEntry::Item(archived),
                    MenuEntry::Heading("Status".into()),
                ];
                for (label, checked, change) in [
                    (
                        "Working",
                        filters.status.working,
                        Box::new(|filters: &mut SessionSidebarFilters| {
                            filters.status.working = !filters.status.working
                        }) as Box<dyn Fn(&mut SessionSidebarFilters)>,
                    ),
                    (
                        "Needs approval",
                        filters.status.needs_approval,
                        Box::new(|filters: &mut SessionSidebarFilters| {
                            filters.status.needs_approval = !filters.status.needs_approval
                        }),
                    ),
                    (
                        "Done",
                        filters.status.done,
                        Box::new(|filters: &mut SessionSidebarFilters| {
                            filters.status.done = !filters.status.done
                        }),
                    ),
                ] {
                    entries.push(
                        MenuItem::new(label, pick(change, cx))
                            .selected(checked)
                            .into(),
                    );
                }
                entries.push(MenuEntry::Heading("Time".into()));
                for (time, label) in TIMES {
                    entries.push(
                        MenuItem::new(
                            label,
                            pick(Box::new(move |filters| filters.time = time), cx),
                        )
                        .selected(filters.time == time)
                        .into(),
                    );
                }
                let scope = self.shown_scope();
                let harnesses = harnesses_in_sessions(
                    self.sessions
                        .projects()
                        .iter()
                        .filter(|project| scope.shows(project.env.as_deref()))
                        .flat_map(|project| &project.rows),
                );
                if !harnesses.is_empty() {
                    entries.push(MenuEntry::Heading("Provider".into()));
                    for harness in harnesses {
                        let label = harness_title(&harness)
                            .map_or_else(|| harness.to_string(), str::to_owned);
                        let checked = !filters.hidden_harnesses.contains(&harness);
                        let mark = harness;
                        entries.push(
                            MenuItem::new(
                                label,
                                pick(
                                    Box::new(move |filters| {
                                        match filters
                                            .hidden_harnesses
                                            .iter()
                                            .position(|hidden| *hidden == harness)
                                        {
                                            Some(at) => {
                                                filters.hidden_harnesses.remove(at);
                                            }
                                            None => filters.hidden_harnesses.push(harness),
                                        }
                                    }),
                                    cx,
                                ),
                            )
                            .leading(move |cx| {
                                minicode_ui::harness_mark(
                                    &mark,
                                    px(PROVIDER_MARK),
                                    minicode_ui::theme(cx).text_tertiary,
                                )
                            })
                            .selected(checked)
                            .into(),
                        );
                    }
                }
                if filters.is_active() {
                    entries.push(MenuEntry::Separator);
                    entries.push(
                        MenuItem::new(
                            "Clear filters",
                            pick(
                                Box::new(|filters| *filters = SessionSidebarFilters::default()),
                                cx,
                            ),
                        )
                        .into(),
                    );
                }
                Some(
                    ActionMenu::new(
                        "filter-sessions-menu",
                        Anchor::Slot(self.narrow.filter_anchor.clone()),
                        "Filter sessions",
                        close,
                    )
                    .width(px(MENU_WIDTH))
                    .align(Align::End)
                    .entries(entries),
                )
            }
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use gpui::{Entity, TestAppContext, VisualTestContext};
    use minicode_app_client::rules::session_filters::SessionStatusFilter;
    use minicode_connection::minicode_client::Step;
    use minicode_connection::minicode_protocol::Topic;
    use minicode_connection::minicode_protocol::organization::PinsView;
    use serde_json::json;

    use super::*;
    use crate::sessions::Feed;

    fn snapshot<T: Topic>(data: T::Snapshot) -> Result<Step<T>, String> {
        Ok(Step::Snapshot {
            data,
            cursor: "1".into(),
        })
    }

    pub(in crate::workspace) fn explorer_layout(cx: &mut TestAppContext) {
        cx.update(|cx| {
            crate::settings::appearance::lay_out_sessions_in(
                crate::settings::appearance::SESSIONS_IN_EXPLORER,
                cx,
            )
        });
    }

    pub(in crate::workspace) fn explorer_window(cx: &mut VisualTestContext) {
        cx.update(|_, cx| {
            crate::settings::appearance::lay_out_sessions_in(
                crate::settings::appearance::SESSIONS_IN_EXPLORER,
                cx,
            )
        });
        cx.run_until_parked();
    }

    pub(in crate::workspace) fn open_explorer(
        cx: &mut TestAppContext,
    ) -> (Entity<Workspace>, &mut VisualTestContext, tempfile::TempDir) {
        explorer_layout(cx);
        open(cx)
    }

    pub(in crate::workspace) fn open(
        cx: &mut TestAppContext,
    ) -> (Entity<Workspace>, &mut VisualTestContext, tempfile::TempDir) {
        let data = tempfile::tempdir().expect("a temporary data root");
        let settings = DeviceSettings::load(data.path());
        cx.update(crate::app::install_app_hooks);
        let (workspace, cx) =
            cx.add_window_view(|_, cx| Workspace::new(None, settings, None, None, false, cx));
        let summary = |id: &str, updated_at: i64| {
            json!({
                "id": id, "projectId": "p", "revision": 1, "status": "idle", "createdAt": updated_at,
                "updatedAt": updated_at, "title": id, "harness": "claude", "cwd": "/work/p",
                "model": "", "runtimeMode": "supervised"
            })
        };
        let world = vec![
            Feed::Machines(snapshot(Vec::new())),
            Feed::Projects {
                env: None,
                step: snapshot(
                    serde_json::from_value(json!([{ "id": "p", "cwd": "/work/p", "name": "p" }]))
                        .expect("projects"),
                ),
            },
            Feed::Restore(Ok(None)),
            Feed::Reminders(Ok(Vec::new())),
            Feed::Sessions {
                project_id: "p".into(),
                step: snapshot(
                    serde_json::from_value(json!([
                        summary("Plan the trip", 2),
                        summary("Weekly sync", 1)
                    ]))
                    .expect("sessions"),
                ),
            },
            Feed::Folders {
                project_id: "p".into(),
                step: snapshot(
                    serde_json::from_value(json!({ "revision": 1, "folders": [] }))
                        .expect("folders"),
                ),
            },
            Feed::Pins {
                project_id: "p".into(),
                step: snapshot(PinsView {
                    project_id: "p".into(),
                    session_ids: Vec::new(),
                }),
            },
        ];
        workspace.update(cx, |workspace, cx| {
            for item in world {
                workspace.apply(item, cx);
            }
        });
        cx.run_until_parked();
        (workspace, cx, data)
    }

    pub(in crate::workspace) fn listed(
        workspace: &Entity<Workspace>,
        cx: &mut VisualTestContext,
    ) -> Vec<String> {
        workspace.read_with(cx, |workspace, _| {
            workspace
                .rail_items
                .iter()
                .filter_map(|item| match &item.item {
                    crate::rail::Item::Session(card) => Some(card.id.clone()),
                    _ => None,
                })
                .collect()
        })
    }

    #[gpui::test]
    fn the_group_and_filter_menus_persist_their_choice(cx: &mut TestAppContext) {
        let (workspace, cx, data) = open(cx);
        assert_eq!(listed(&workspace, cx), ["Plan the trip", "Weekly sync"]);
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_narrow_menu(NarrowMenu::Group, cx);
            assert_eq!(workspace.narrow.menu, Some(NarrowMenu::Group));
            workspace.set_session_sort(SessionSort::Project, cx);
            assert_eq!(workspace.narrow.menu, None);
            workspace.set_session_filters(
                SessionSidebarFilters {
                    status: SessionStatusFilter {
                        working: true,
                        ..SessionStatusFilter::default()
                    },
                    ..SessionSidebarFilters::default()
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert!(listed(&workspace, cx).is_empty());
        let message = workspace.read_with(cx, |workspace, _| workspace.narrow.empty_message());
        assert_eq!(message, Some(NO_FILTER_MATCH));
        let stored = DeviceSettings::load(data.path());
        assert_eq!(stored.get(SESSION_SORT), Some("project"));
        assert!(read_filters(stored.get(SESSION_FILTERS)).status.working);
    }

    #[gpui::test]
    fn the_group_menus_rows_start_at_the_menu_inset_with_no_icon_column(cx: &mut TestAppContext) {
        use minicode_ui::menu::picker::MENU_INSET;
        let (workspace, cx, _data) = open(cx);
        workspace.update(cx, |workspace, cx| {
            workspace.toggle_narrow_menu(NarrowMenu::Group, cx)
        });
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
        let drawn = |cx: &mut VisualTestContext, selector: &'static str| {
            cx.debug_bounds(selector)
                .unwrap_or_else(|| panic!("{selector} is drawn"))
        };
        let menu = drawn(cx, "group-sessions-menu-items");
        let row = drawn(cx, "group-sessions-menu-item-0");
        let label = drawn(cx, "group-sessions-menu-item-0-label");
        assert_eq!(row.left() - menu.left(), MENU_INSET);
        assert_eq!(row.top() - menu.top(), MENU_INSET);
        assert_eq!(label.left() - row.left(), px(8.), "no empty icon column");
    }

    #[gpui::test]
    fn clicking_group_by_opens_its_menu_and_a_row_picks_the_grouping(cx: &mut TestAppContext) {
        let (workspace, cx, data) = open(cx);
        cx.update(|_, cx| minicode_ui::locator::start_locating(cx));
        let press = |cx: &mut VisualTestContext, find: minicode_ui::locator::Find| {
            cx.update(|window, cx| {
                minicode_ui::locator::begin_frame(cx);
                window.refresh();
                window.simulate_next_frame(cx);
            });
            cx.run_until_parked();
            cx.update(|window, cx| {
                let drawn = minicode_ui::locator::located(cx).to_vec();
                let target = minicode_ui::locator::find(&drawn, &find, None)
                    .unwrap_or_else(|| panic!("{find} is drawn"))
                    .clone();
                minicode_ui::locator::press(&target, window, cx);
            });
            cx.run_until_parked();
        };
        press(cx, minicode_ui::locator::Find::Id("group-sessions".into()));
        assert_eq!(
            workspace.read_with(cx, |workspace, _| workspace.narrow.menu),
            Some(NarrowMenu::Group)
        );
        press(cx, minicode_ui::locator::Find::Label("Project".into()));
        workspace.read_with(cx, |workspace, _| {
            assert_eq!(workspace.narrow.sort, SessionSort::Project);
            assert_eq!(workspace.narrow.menu, None);
        });
        assert_eq!(
            DeviceSettings::load(data.path()).get(SESSION_SORT),
            Some("project")
        );
    }

    #[test]
    fn filters_and_sort_read_and_write_the_desktop_apps_stored_shapes() {
        let stored = r#"{"showArchived":true,"hiddenHarnesses":["codex","not a harness!"],"time":"7d","status":{"working":true,"needsApproval":false,"done":true}}"#;
        let filters = read_filters(Some(stored));
        assert!(filters.show_archived);
        assert_eq!(filters.hidden_harnesses, [HarnessId::new("codex")]);
        assert_eq!(filters.time, SessionTimeFilter::LastWeek);
        assert!(filters.status.working && !filters.status.needs_approval && filters.status.done);
        assert_eq!(read_filters(Some(&filters_text(&filters))), filters);
        assert_eq!(
            read_filters(Some("not json")),
            SessionSidebarFilters::default()
        );
        assert_eq!(read_filters(None), SessionSidebarFilters::default());
        assert_eq!(read_sort(Some("project")), SessionSort::Project);
        assert_eq!(read_sort(Some("anything")), SessionSort::Priority);
        assert_eq!(
            read_sort(Some(sort_text(SessionSort::Project))),
            SessionSort::Project
        );
    }
}
