use crate::machine::Machine;
use gpui::{
    ClipboardItem, Context, IntoElement, Render, Subscription, Task, Window, div, prelude::*, px,
};
use minicode_app_client::rules::permissions::{
    full_disk_access_badge, full_disk_access_holder, granted_path,
};
use minicode_connection::machines::MachineId;
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::backend::{
    BackendPermissionsTopic, NoParams, PermissionsReport, Platform,
};
use minicode_ui::controls::{SettingsGroup, SettingsRow};
use minicode_ui::icon::HugeIcon;
use minicode_ui::{Badge, BadgeTone, Button, IconButton, IconButtonTone};

pub const FULL_DISK_ACCESS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";

pub struct Permissions {
    machine: Machine,
    report: Option<PermissionsReport>,
    online: bool,
    error: Option<String>,
    copied: Option<String>,
    _copied: Option<Task<()>>,
    _feed: Option<Task<()>>,
    _status: Subscription,
}

impl Permissions {
    pub fn new(machine: Machine, cx: &mut Context<Self>) -> Self {
        let online = super::online(&machine, cx);
        let status = cx.observe(&machine.machines, |page: &mut Self, _, cx| {
            let online = super::online(&page.machine, cx);
            let reconnect = online && !page.online;
            page.online = online;
            if reconnect {
                page.watch(cx);
            }
            cx.notify();
        });
        let mut page = Self {
            machine,
            report: None,
            online,
            error: None,
            copied: None,
            _copied: None,
            _feed: None,
            _status: status,
        };
        page.watch(cx);
        page
    }
    fn watch(&mut self, cx: &mut Context<Self>) {
        let feed = self
            .machine
            .subscribe::<BackendPermissionsTopic>(NoParams {}, cx);
        self._feed = Some(cx.spawn(async move |page, cx| {
            let mut feed = match feed {
                Ok(feed) => feed,
                Err(error) => {
                    let _ = page.update(cx, |page, cx| {
                        page.error = Some(error.to_string());
                        cx.notify();
                    });
                    return;
                }
            };
            while let Some(step) = feed.next().await {
                if page
                    .update(cx, |page, cx| {
                        match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => {
                                page.report = Some(data);
                                page.error = None;
                            }
                            Err(error) => page.error = Some(error.to_string()),
                            Ok(_) => {
                                page.error =
                                    Some("Permission updates ended. Retry to reconnect.".into())
                            }
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
        }));
    }
    fn path(&self, path: String, cx: &Context<Self>) -> SettingsRow {
        let label = path.clone();
        let local = self.machine.id == MachineId::local();
        let reveal = path.clone();
        let copied = self.copied.as_ref() == Some(&path);
        let mut row = SettingsRow::new(label).code().control(
            IconButton::new(
                format!("copy-permission-{path}"),
                if copied {
                    HugeIcon::Check
                } else {
                    HugeIcon::Copy
                },
                px(14.),
                "Copy path",
            )
            .tone(if copied {
                IconButtonTone::Done
            } else {
                IconButtonTone::Quiet
            })
            .on_click(cx.listener(move |page, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
                page.copied = Some(path.clone());
                page._copied = Some(cx.spawn(async move |page, cx| {
                    cx.background_executor()
                        .timer(std::time::Duration::from_millis(1200))
                        .await;
                    let _ = page.update(cx, |page, cx| {
                        page.copied = None;
                        cx.notify();
                    });
                }));
                cx.notify();
            })),
        );
        if local {
            row = row.control(
                Button::secondary(format!("reveal-permission-{reveal}"), "Reveal in Finder")
                    .icon(HugeIcon::AppleFinder)
                    .on_click(move |_, _, cx| cx.reveal_path(std::path::Path::new(&reveal))),
            );
        }
        row
    }
}

impl Render for Permissions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap_4();
        let state = super::state_text(&self.machine, self.report.is_some(), cx);
        if let Some(state) = state {
            page = page.child(state);
        }
        let Some(report) = self.report.clone() else {
            return page
                .child(if self.error.is_some() {
                    "Couldn’t read permissions"
                } else {
                    "Checking permissions…"
                })
                .children(self.error.clone().map(|error| super::error(error, cx)))
                .child(
                    Button::secondary("retry-permissions", "Retry")
                        .on_click(cx.listener(|page, _, _, cx| page.watch(cx))),
                );
        };
        if report.platform != Platform::Darwin {
            return page
                .child("Nothing to allow on Linux")
                .children(self.error.clone().map(|error| super::error(error, cx)))
                .when(self.error.is_some(), |body| {
                    body.child(
                        Button::secondary("retry-permissions", "Retry")
                            .on_click(cx.listener(|page, _, _, cx| page.watch(cx))),
                    )
                });
        }
        let badge = full_disk_access_badge(report.full_disk_access);
        let tone = if badge.granted {
            BadgeTone::Ok
        } else {
            BadgeTone::Neutral
        };
        let mut row = SettingsRow::new("Full Disk Access")
            .icon(HugeIcon::HardDrive)
            .control(
                Badge::new("full-disk-access", badge.label)
                    .tone(tone)
                    .dot(true),
            );
        if self.machine.id == MachineId::local() {
            row = row.control(
                Button::secondary("full-disk-access-settings", "Open System Settings")
                    .icon(HugeIcon::ExternalLink)
                    .on_click(|_, _, cx| cx.open_url(FULL_DISK_ACCESS_URL)),
            );
        }
        let path = granted_path(&report.executable).to_owned();
        let mut group = SettingsGroup::new(super::look(cx))
            .title(full_disk_access_holder(&report))
            .row(row)
            .row(self.path(path.clone(), cx));
        if report.executable != path {
            group = group.row(self.path(report.executable, cx));
        }
        page.children(self.error.clone().map(|error| super::error(error, cx)))
            .child(group)
            .when(self.error.is_some(), |body| {
                body.child(
                    Button::secondary("retry-permissions", "Retry")
                        .on_click(cx.listener(|page, _, _, cx| page.watch(cx))),
                )
            })
    }
}
