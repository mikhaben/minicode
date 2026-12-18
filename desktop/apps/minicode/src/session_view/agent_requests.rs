use super::*;
use crate::question_form::{RequestFrom, request_from};
use minicode_app_client::rules::agent_tree::{AgentTreeRow, chain_label, descendants_of};

const REQUESTS_GAP: f32 = 4.;
const REQUESTS_PAD_X: f32 = 10.;
const REQUESTS_PAD_TOP: f32 = 8.;
const ERROR_PAD: f32 = 6.;
const ERROR_TEXT: TextStep = minicode_ui::type_scale::PX_12;
const ALREADY_RESOLVED: &str = "already_resolved";
const STALE_RUN: &str = "stale_run";

pub(super) fn answered_elsewhere(error: &CommandError) -> bool {
    matches!(
        error,
        CommandError::Server(wire)
            if matches!(wire.reason.as_deref(), Some(ALREADY_RESOLVED | STALE_RUN))
    )
}

impl SessionView {
    fn agent_approval_preview(
        &self,
        owner: &str,
        request: &str,
        theme: &Theme,
        mono: &SharedString,
    ) -> Option<gpui::AnyElement> {
        let block = self
            .agent_feeds
            .live
            .get(owner)?
            .blocks
            .iter()
            .find(|block| match block.as_ref() {
                minicode_connection::minicode_protocol::sessions::Block::Tool(tool) => tool
                    .approval
                    .as_ref()
                    .is_some_and(|approval| approval.request_id.0 == request),
                _ => false,
            })?;
        let cwd = &self
            .agent_feeds
            .agents
            .tree
            .iter()
            .find(|row| row.id == owner)?
            .cwd;
        crate::transcript::approval_preview(request, block, cwd, theme, mono)
    }

    pub(super) fn waiting_agents(&self) -> Vec<(&AgentTreeRow, bool)> {
        let agents = &self.agent_feeds.agents;
        let root = self.key.session_id.as_str();
        let below: Vec<&AgentTreeRow> = descendants_of(&agents.tree, root);
        let extra = agents
            .extra
            .iter()
            .filter(|id| id.as_str() != root && !below.iter().any(|row| &row.id == *id));
        let extra: Vec<&AgentTreeRow> = extra
            .filter_map(|id| agents.tree.iter().find(|row| &row.id == id))
            .collect();
        below
            .into_iter()
            .map(|row| (row, true))
            .chain(extra.into_iter().map(|row| (row, false)))
            .filter(|(row, _)| row.fields.needs_input)
            .collect()
    }

    pub(super) fn agent_requests(&self) -> Vec<(Option<String>, TurnRequest)> {
        self.waiting_agents()
            .into_iter()
            .filter_map(|(row, _)| {
                let live = self.agent_feeds.live.get(&row.id)?;
                Some(
                    live.requests
                        .iter()
                        .map(|request| (Some(row.id.clone()), request.clone()))
                        .collect::<Vec<_>>(),
                )
            })
            .flatten()
            .collect()
    }

    pub(super) fn request_from(&self, owner: &str) -> Option<RequestFrom> {
        let (row, below) = self
            .waiting_agents()
            .into_iter()
            .find(|(row, _)| row.id == owner)?;
        let tree = &self.agent_feeds.agents.tree;
        Some(if below {
            RequestFrom {
                label: chain_label(tree, &self.key.session_id, &row.id),
            }
        } else {
            RequestFrom {
                label: format!(
                    "{} \u{b7} {}",
                    crate::automations::project_label(&row.cwd),
                    row.title
                ),
            }
        })
    }

    pub(super) fn request_failed(
        &mut self,
        owner: Option<&str>,
        request_id: &str,
        message: String,
        cx: &mut Context<Self>,
    ) {
        match owner {
            Some(owner) => {
                self.agent_errors
                    .insert((owner.to_owned(), request_id.to_owned()), message.clone());
                if let Some(card) = self.requests.iter().find(|card| {
                    card.owner.as_deref() == Some(owner)
                        && super::requests::request_id(&card.request) == request_id
                }) && let Shown::Question(form) = &card.shown
                {
                    form.update(cx, |form, cx| form.set_error(Some(message), cx));
                }
                cx.notify();
            }
            None => self.problem(message, cx),
        }
    }

    pub(super) fn owner_has_approval(&self, owner: &str) -> bool {
        self.requests.iter().any(|card| {
            card.owner.as_deref() == Some(owner)
                && matches!(
                    (&card.request, &card.shown),
                    (TurnRequest::Approval(_), Shown::Actions(_))
                )
        })
    }

    pub(super) fn agent_request_cards(
        &self,
        theme: &Theme,
        mono: &SharedString,
    ) -> Option<gpui::AnyElement> {
        let groups: Vec<gpui::AnyElement> = self
            .waiting_agents()
            .into_iter()
            .filter_map(|(row, _)| self.agent_request_group(&row.id, theme, mono))
            .collect();
        (!groups.is_empty()).then(|| {
            div()
                .debug_selector(|| "agent-requests".to_owned())
                .flex()
                .flex_col()
                .gap(px(REQUESTS_GAP))
                .px(px(REQUESTS_PAD_X))
                .pt(px(REQUESTS_PAD_TOP))
                .children(groups)
                .into_any_element()
        })
    }

    fn agent_request_group(
        &self,
        owner: &str,
        theme: &Theme,
        mono: &SharedString,
    ) -> Option<gpui::AnyElement> {
        let from = self.request_from(owner);
        let mut approval_ids = Vec::new();
        let approvals: Vec<gpui::AnyElement> = self
            .requests
            .iter()
            .filter(|card| card.owner.as_deref() == Some(owner))
            .filter_map(|card| match (&card.request, &card.shown) {
                (TurnRequest::Approval(approval), Shown::Actions(actions)) => {
                    approval_ids.push(approval.request_id.0.as_str());
                    Some(
                        approval_card(
                            &approval.request_id.0,
                            approval.command.as_deref().unwrap_or(&approval.title),
                            actions.clone().into_any_element(),
                            from.as_ref()
                                .map(|from| request_from(from, theme).into_any_element()),
                            self.agent_approval_preview(owner, &approval.request_id.0, theme, mono),
                            theme,
                        )
                        .into_any_element(),
                    )
                }
                _ => None,
            })
            .collect();
        if approvals.is_empty() {
            return None;
        }
        let errors: Vec<gpui::AnyElement> = approval_ids
            .into_iter()
            .filter_map(|req_id| {
                let error = self
                    .agent_errors
                    .get(&(owner.to_owned(), req_id.to_owned()))?;
                Some(
                    div()
                        .id(SharedString::from(format!(
                            "agent-request-error-{owner}-{req_id}"
                        )))
                        .role(gpui::Role::Alert)
                        .px(px(ERROR_PAD))
                        .pb(px(ERROR_PAD))
                        .text_step(ERROR_TEXT)
                        .text_color(theme.failed)
                        .child(error.clone())
                        .into_any_element(),
                )
            })
            .collect();
        let selector = format!("agent-request-{owner}");
        Some(
            div()
                .debug_selector(move || selector.clone())
                .flex()
                .flex_col()
                .children(approvals)
                .children(errors)
                .into_any_element(),
        )
    }
}
