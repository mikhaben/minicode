use std::rc::Rc;

use gpui::{App, Context};
use minicode_app_client::rules::models::CatalogPhase;
use minicode_connection::minicode_protocol::sessions::Block;

use super::SessionView;
use crate::composer::{LOADING_MODELS, RETRY, models_unavailable};
use crate::session_notice::{Notice, NoticeAction};

impl SessionView {
    fn models_phase(&self, cx: &App) -> CatalogPhase {
        self.composer
            .read(cx)
            .models_phase(cx)
            .unwrap_or(CatalogPhase::Idle)
    }

    pub(super) fn models_ready(&self, cx: &App) -> bool {
        self.models_phase(cx) == CatalogPhase::Ready
    }

    fn has_draft(&self) -> bool {
        self.live.value().is_some_and(|host| {
            host.session
                .blocks
                .iter()
                .any(|block| matches!(block.as_ref(), Block::User(user) if user.draft))
        })
    }

    pub(super) fn models_notice(&self, cx: &mut Context<Self>) -> Option<Notice> {
        if !self.has_draft() || self.models_ready(cx) {
            return None;
        }
        let harness = self.live.value()?.session.harness;
        if self.models_phase(cx) != CatalogPhase::Failed {
            return Some(Notice {
                text: LOADING_MODELS.to_owned(),
                detail: None,
                alert: false,
                actions: Vec::new(),
                disabled: false,
            });
        }
        let composer = self.composer.downgrade();
        Some(Notice {
            text: models_unavailable(&harness),
            detail: None,
            alert: true,
            actions: vec![NoticeAction {
                label: RETRY,
                run: Rc::new(move |_, cx| {
                    let _ = composer.update(cx, |composer, cx| composer.retry_models(cx));
                }),
            }],
            disabled: false,
        })
    }
}
