use minicode_connection::minicode_protocol::minibot::MinibotSideChatAgent;
use minicode_connection::minicode_protocol::sessions::{
    HostSession, SessionCreateParams, SessionMessage,
};
use minicode_minibot_logic::rules::agent_options::{HomeAgent, new_side_chat_agent};

use crate::settings::appearance::SideChats;

pub const EXPANDED_COLUMNS: usize = 2;
pub const GUTTER: f32 = 8.;
pub const MAIN_FLOOR: f32 = 420.;
pub const SIDE_FLOOR: f32 = 280.;
pub const DEFAULT_SHARE: f32 = 0.5;

pub trait SideKey {
    fn key(&self) -> String;
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sides<V> {
    open: Vec<V>,
    front: Option<String>,
}

impl<V> Default for Sides<V> {
    fn default() -> Self {
        Self {
            open: Vec::new(),
            front: None,
        }
    }
}

impl<V: SideKey> Sides<V> {
    pub fn show(&mut self, view: V, mode: SideChats) {
        let key = view.key();
        let at = self.open.iter().position(|open| open.key() == key);
        match (at, mode) {
            (Some(_), SideChats::Tabs) => {}
            (Some(at), SideChats::Columns) => {
                self.open.remove(at);
                self.open.push(view);
            }
            (None, _) => self.open.push(view),
        }
        self.front = Some(key);
    }

    pub fn select(&mut self, key: Option<String>) {
        self.front = key;
    }

    pub fn close(&mut self, key: &str) {
        self.open.retain(|view| view.key() != key);
    }

    pub fn clear(&mut self) {
        self.open.clear();
        self.front = None;
    }

    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }

    pub fn tabbed(&self, mode: SideChats) -> bool {
        mode == SideChats::Tabs && self.is_open()
    }

    pub fn active(&self) -> Option<&V> {
        let front = self.front.as_deref()?;
        self.open.iter().find(|view| view.key() == front)
    }

    pub fn views(&self) -> &[V] {
        &self.open
    }

    pub fn strips(&self) -> &[V] {
        &self.open[..self.open.len().saturating_sub(EXPANDED_COLUMNS)]
    }

    pub fn expanded(&self) -> &[V] {
        &self.open[self.open.len().saturating_sub(EXPANDED_COLUMNS)..]
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnBounds {
    pub available: f32,
    pub min: f32,
    pub max: f32,
    pub value: f32,
}

pub fn column_bounds(row_width: f32, share: f32) -> ColumnBounds {
    let available = (row_width - GUTTER).max(0.);
    let fits = available >= MAIN_FLOOR + SIDE_FLOOR;
    let min = if fits { MAIN_FLOOR } else { 0. };
    let max = if fits {
        available - SIDE_FLOOR
    } else {
        available
    };
    ColumnBounds {
        available,
        min,
        max,
        value: (available * share).min(max).max(min),
    }
}

pub fn stored_share(value: f32) -> f32 {
    if value.is_finite() && (0. ..=1.).contains(&value) {
        value
    } else {
        DEFAULT_SHARE
    }
}

pub fn new_side_chat(
    home: &HostSession,
    side_chat: Option<&MinibotSideChatAgent>,
    default: Option<&HomeAgent>,
    text: &str,
) -> SessionCreateParams {
    let agent = new_side_chat_agent(
        side_chat,
        default,
        &home.session.harness,
        &home.session.model,
        &home.session.model_settings,
    );
    SessionCreateParams {
        project_id: home.project_id.clone(),
        harness: agent.harness,
        model: agent.model,
        model_settings: agent.model_settings,
        runtime_mode: home.session.runtime_mode,
        initial_message: Some(SessionMessage {
            text: text.trim().to_owned(),
            attachments: Vec::new(),
            presentation: None,
            undo_ms: None,
        }),
        presentation: None,
        worktree_cwd: None,
        auto_worktree_branch: None,
        agent_mode: None,
        objectives: None,
        attributes: Default::default(),
        fallback_disabled: false,
        fallback_models: Vec::new(),
        app: None,
    }
}
