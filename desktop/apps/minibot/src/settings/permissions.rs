use gpui::{Context, EventEmitter, IntoElement, Render, Window, div, prelude::*};
use minicode_app_client::rules::permissions::{full_disk_access_holder, granted_path};
use minicode_connection::minicode_protocol::backend::{PermissionsReport, Platform};
use minicode_minibot_logic::rules::turn_errors::{full_disk_access_badge, full_disk_access_guide};
use minicode_theme::MiniTokens;
use minicode_ui::LucideIcon;
use minicode_ui::type_scale::{PX_12, TypeScaled};

use super::cells::{
    Size, Status, Tone, actions, button, cell, cell_text, end, group, hint, note, status, tile,
};
use crate::states::{Mood, StatePanel, rows_skeleton, state_panel};

pub const FULL_DISK_ACCESS_URL: &str =
    "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles";
const READING_ROWS: usize = 2;

pub struct Permissions {
    pub report: Option<PermissionsReport>,
    pub machine_name: String,
    pub local: bool,
    pub error: Option<String>,
}

pub struct OpenFullDiskAccess;
impl EventEmitter<OpenFullDiskAccess> for Permissions {}

fn path_row(id: &'static str, path: String, look: &MiniTokens) -> gpui::Stateful<gpui::Div> {
    cell(id, look).child(
        div()
            .flex_1()
            .min_w_0()
            .font_family(look.font_mono)
            .text_step(PX_12)
            .text_color(look.ink)
            .child(path),
    )
}

impl Render for Permissions {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = minicode_ui::minibot_tokens(cx).clone();
        let Some(report) = &self.report else {
            return match &self.error {
                Some(error) => state_panel(
                    &look,
                    StatePanel {
                        mood: Mood::Sad,
                        title: "Couldn’t read permissions".into(),
                        detail: Some(error.clone()),
                        badge: Some(LucideIcon::ShieldCheck),
                        action: None,
                        secondary: None,
                    },
                ),
                None => rows_skeleton(
                    &look,
                    "permissions-reading",
                    format!("Checking permissions on {}", self.machine_name),
                    READING_ROWS,
                ),
            };
        };
        if report.platform != Platform::Darwin {
            return state_panel(
                &look,
                StatePanel {
                    mood: Mood::Empty,
                    title: "Nothing to allow on Linux".into(),
                    detail: None,
                    badge: Some(LucideIcon::ShieldCheck),
                    action: None,
                    secondary: None,
                },
            );
        }
        let current = self.error.is_none();
        let path = granted_path(&report.executable).to_owned();
        let badge = full_disk_access_badge(report.full_disk_access.filter(|_| current));
        let guide = current
            .then(|| full_disk_access_guide(report, &self.machine_name))
            .flatten();
        let mut rows = vec![
            cell("full-disk-access", &look)
                .child(tile(LucideIcon::Lock, &look))
                .child(cell_text("Full Disk Access", None, &look))
                .child(
                    end(&look).child(
                        status(
                            badge.label,
                            if badge.granted {
                                Status::Running
                            } else {
                                Status::Done
                            },
                            &look,
                        )
                        .debug_selector(|| "full-disk-access-badge".into()),
                    ),
                ),
            path_row("permission-path", path.clone(), &look),
        ];
        if report.executable != path {
            rows.push(path_row(
                "permission-executable",
                report.executable.clone(),
                &look,
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap_6()
            .children(self.error.clone().map(|error| note(error, &look)))
            .child(group(
                Some(full_disk_access_holder(report).into()),
                rows,
                &look,
            ))
            .children(guide.map(|guide| hint(guide.text, &look)))
            .when(self.local, |page| {
                page.child(
                    actions().child(
                        button(
                            "open-full-disk-access",
                            "Open System Settings",
                            Some(LucideIcon::Settings),
                            (Tone::Quiet, Size::Regular),
                            true,
                            &look,
                        )
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenFullDiskAccess))),
                    ),
                )
            })
            .into_any_element()
    }
}
