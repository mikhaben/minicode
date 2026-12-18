use gpui::{FontWeight, IntoElement, ParentElement, Styled, div, prelude::*, px};
use minicode_app_client::rules::agent_rows::AgentStatusFields;
use minicode_app_client::rules::machine_status::{
    LinkState, MachineStatusKind, machine_status_kind,
};
use minicode_app_client::rules::session_turns::Turn;
use minicode_connection::minicode_protocol::sessions::HostSessionSummary;
use minicode_minibot_logic::rules::agent_status::{AgentStatusView, conversation_status};
use minicode_theme::MiniTokens;
use minicode_ui::type_scale::{PX_12, TextStep, TypeScaled};
use minicode_ui::{Icon, LucideIcon, Ticked};

use crate::activity::status_words;
use crate::live::{Live, Status};

pub const STATUS_TEXT: TextStep = PX_12;
const STATUS_GAP: f32 = 8.;
const OFFLINE_ICON: f32 = 14.;
const READ_ONLY: &str = " · Read only";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overlay {
    pub label: &'static str,
    pub offline: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeadStatus {
    pub view: AgentStatusView,
    pub overlay: Option<Overlay>,
    pub read_only: bool,
}

fn overlay(link: Option<&LinkState>, shown: bool) -> Option<Overlay> {
    let link = link?;
    let kind = machine_status_kind(link, None);
    match kind {
        MachineStatusKind::Reconnecting
        | MachineStatusKind::Offline
        | MachineStatusKind::NeedsPairing => Some(Overlay {
            label: kind.word(),
            offline: true,
        }),
        _ if !shown || *link == LinkState::Connecting => Some(Overlay {
            label: MachineStatusKind::Connecting.word(),
            offline: false,
        }),
        _ => None,
    }
}

pub fn head_status(live: &Live, row: Option<&HostSessionSummary>, turns: &[Turn]) -> HeadStatus {
    let fields = row.map(AgentStatusFields::of_summary);
    let mut view = conversation_status(fields.as_ref(), live.home.as_ref(), turns);
    let shown = live.home.is_some();
    if !(shown && matches!(live.status, Status::Open { .. })) {
        view.work.live = false;
        view.work.wave = false;
    }
    HeadStatus {
        view,
        overlay: overlay(live.link().as_ref(), shown),
        read_only: live
            .home
            .as_ref()
            .is_some_and(|home| home.session.parent_session_id.is_some()),
    }
}

pub fn status_line(t: &MiniTokens, status: &HeadStatus, id: &str) -> gpui::Div {
    let words = match status.overlay {
        Some(overlay) => div()
            .flex()
            .items_center()
            .gap(px(STATUS_GAP))
            .min_w_0()
            .overflow_hidden()
            .when(overlay.offline, |line| {
                line.child(Icon::new(LucideIcon::WifiOff, px(OFFLINE_ICON), t.ink2))
            })
            .child(overlay.label)
            .into_any_element(),
        None => status_words(
            t,
            &status.view,
            &Ticked::still(&status.view.work),
            STATUS_TEXT,
            id,
        )
        .into_any_element(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(STATUS_GAP))
        .min_w_0()
        .overflow_hidden()
        .whitespace_nowrap()
        .text_step(STATUS_TEXT)
        .font_weight(FontWeight::MEDIUM)
        .text_color(t.ink2)
        .child(words)
        .when(status.read_only, |line| line.child(READ_ONLY))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_machine_names_its_state_instead_of_the_agents_words() {
        let reconnecting = LinkState::Reconnecting {
            attempt: 1,
            message: "Synthetic drop".into(),
        };
        assert_eq!(
            overlay(Some(&reconnecting), true),
            Some(Overlay {
                label: "Reconnecting…",
                offline: true
            })
        );
        assert_eq!(
            overlay(Some(&LinkState::Open), false).map(|overlay| overlay.label),
            Some("Connecting…")
        );
        assert_eq!(overlay(Some(&LinkState::Open), true), None);
    }
}
