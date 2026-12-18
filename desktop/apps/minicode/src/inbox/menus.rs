use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Window, px,
};
use minicode_app_client::rules::inbox::{
    InboxSource, default_filters, has_active_filters, time_filter,
};
use minicode_app_client::rules::session_filters::SessionTimeFilter;
use minicode_connection::minicode_protocol::sessions::WorkItemKind;
use minicode_theme::Theme;
use minicode_ui::focus::{Reachable, minicode_outline};
use minicode_ui::forge_mark;
use minicode_ui::icon::HugeIcon;
use minicode_ui::popover::{Align, Anchor, PopoverOptions};
use minicode_ui::{ActionMenu, MenuEntry, MenuItem};

use crate::inbox::{Inbox, Menu};
use minicode_ui::a11y::Named;

pub const FILTER_MENU_WIDTH: f32 = 228.;
pub const CONNECT_MENU_WIDTH: f32 = 188.;
pub const NOT_CONNECTED: &str = "Not connected";
pub const CLEAR_FILTERS: &str = "Clear filters";

pub const TIMES: [(SessionTimeFilter, &str); 4] = [
    (SessionTimeFilter::All, "All time"),
    (SessionTimeFilter::Today, "Today"),
    (SessionTimeFilter::LastWeek, "Last 7 days"),
    (SessionTimeFilter::LastMonth, "Last 30 days"),
];

pub fn connect_text(source: InboxSource) -> String {
    format!("Connect {}", source.label())
}

impl Inbox {
    fn change(
        &self,
        cx: &mut Context<Self>,
        change: impl Fn(&mut Inbox, &mut Context<Inbox>) + 'static,
    ) -> impl Fn(&mut Window, &mut gpui::App) + 'static {
        let inbox = cx.entity().downgrade();
        move |_, cx| {
            let _ = inbox.update(cx, |inbox, cx| change(inbox, cx));
        }
    }

    fn filter_menu(&self, cx: &mut Context<Self>) -> ActionMenu {
        let filters = self.filters.clone();
        let gitlab = self.source == InboxSource::Gitlab;
        let mut status = |label: &'static str,
                          checked: bool,
                          pick: fn(
            &mut minicode_connection::minicode_protocol::settings::InboxFilters,
        )| {
            MenuItem::new(
                label,
                self.change(cx, move |inbox, cx| {
                    let mut filters = inbox.filters.clone();
                    pick(&mut filters);
                    inbox.set_filters(filters, cx);
                }),
            )
            .selected(checked)
        };
        let mut entries = vec![MenuEntry::Item(status(
            if gitlab {
                "Needs attention"
            } else {
                "Assigned to me"
            },
            filters.assigned_to_me,
            |filters| filters.assigned_to_me = !filters.assigned_to_me,
        ))];
        entries.push(MenuEntry::Heading("Status".into()));
        entries.push(
            status("Open", filters.status.open, |filters| {
                filters.status.open = !filters.status.open
            })
            .into(),
        );
        entries.push(
            status("Draft", filters.status.draft, |filters| {
                filters.status.draft = !filters.status.draft
            })
            .into(),
        );
        entries.push(
            status("Closed", filters.status.closed, |filters| {
                filters.status.closed = !filters.status.closed
            })
            .into(),
        );
        entries.push(
            status("Merged", filters.status.merged, |filters| {
                filters.status.merged = !filters.status.merged
            })
            .into(),
        );
        entries.push(MenuEntry::Heading("Time".into()));
        for (time, label) in TIMES {
            entries.push(
                MenuItem::new(
                    label,
                    self.change(cx, move |inbox, cx| {
                        let mut filters = inbox.filters.clone();
                        filters.time = minicode_app_client::rules::inbox::inbox_time(time);
                        inbox.set_filters(filters, cx);
                    }),
                )
                .selected(time_filter(filters.time) == time)
                .into(),
            );
        }
        entries.push(MenuEntry::Heading("Type".into()));
        for (kind, label, icon) in [
            (WorkItemKind::Issue, "Issues", HugeIcon::CircleDot),
            (
                WorkItemKind::Pr,
                if gitlab {
                    "Merge requests"
                } else {
                    "Pull requests"
                },
                HugeIcon::GitPullRequest,
            ),
        ] {
            entries.push(
                MenuItem::new(
                    label,
                    self.change(cx, move |inbox, cx| inbox.toggle_kind(kind, cx)),
                )
                .icon(icon)
                .selected(!filters.hidden_kinds.contains(&kind))
                .into(),
            );
        }
        if !(gitlab && filters.assigned_to_me) && !self.projects.is_empty() {
            entries.push(MenuEntry::Heading("Projects".into()));
            for project in &self.projects {
                let path = project.path.clone();
                entries.push(
                    MenuItem::new(
                        project.name.clone(),
                        self.change(cx, move |inbox, cx| inbox.toggle_project(&path, cx)),
                    )
                    .selected(!filters.hidden_projects.contains(&project.path))
                    .into(),
                );
            }
        }
        if has_active_filters(&filters) {
            entries.push(MenuEntry::Separator);
            entries.push(
                MenuItem::new(
                    CLEAR_FILTERS,
                    self.change(cx, |inbox, cx| inbox.set_filters(default_filters(), cx)),
                )
                .into(),
            );
        }
        let inbox = cx.entity().downgrade();
        ActionMenu::new(
            "inbox-filter-menu",
            Anchor::Slot(self.filter_anchor.clone()),
            "Filter inbox",
            move |_, _, cx| {
                let _ = inbox.update(cx, |inbox, cx| inbox.close_menu(cx));
            },
        )
        .width(px(FILTER_MENU_WIDTH))
        .align(Align::End)
        .entries(entries)
    }

    fn connect_menu(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let rows = self
            .connectable()
            .into_iter()
            .map(|source| {
                let label = connect_text(source);
                minicode_ui::menu::picker::picker_line(
                    SharedString::from(format!("inbox-connect-{}", source.as_str())),
                    Role::MenuItem,
                    forge_mark(source.as_str(), px(16.), theme.text),
                    label,
                    false,
                    minicode_ui::menu::picker::PickerRowState::Idle,
                    theme,
                )
                .reachable(minicode_outline(theme))
                .on_click(cx.listener(move |inbox, _, _, cx| {
                    inbox.close_menu(cx);
                    cx.emit(crate::inbox::InboxEvent::OpenIntegrations(source));
                }))
            })
            .collect::<Vec<_>>();
        let inbox = cx.entity().downgrade();
        minicode_ui::menu::picker::picker_popover(
            "inbox-connect-menu",
            Anchor::Slot(self.connect_anchor.clone()),
        )
        .options(PopoverOptions {
            gap: px(4.),
            viewport_margin: px(4.),
            width: Some(px(CONNECT_MENU_WIDTH)),
            ..PopoverOptions::default()
        })
        .on_dismiss(move |_, _, cx| {
            let _ = inbox.update(cx, |inbox, cx| inbox.close_menu(cx));
        })
        .child(
            minicode_ui::menu::picker::picker_panel()
                .id("inbox-connect-options")
                .named(Role::Menu, "Connect an inbox source")
                .child(minicode_ui::menu::picker::picker_header(
                    NOT_CONNECTED,
                    theme,
                ))
                .children(rows),
        )
        .into_any_element()
    }

    pub(super) fn render_menu(
        &self,
        theme: &Theme,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        match self.menu? {
            Menu::Filter => Some(self.filter_menu(cx).into_any_element()),
            Menu::Connect if !self.connectable().is_empty() => Some(self.connect_menu(theme, cx)),
            Menu::Connect => None,
        }
    }
}
