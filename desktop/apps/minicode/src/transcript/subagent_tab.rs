use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use gpui::{AnyElement, FontWeight, IntoElement, ParentElement, Pixels, Styled, div, px};
use minicode_app_client::rules::native_agents::native_agent_status;
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_connection::minicode_protocol::sessions::{Block, NativeAgent, ToolBlock};
use minicode_theme::Theme;
use minicode_ui::markdown::MarkdownLook;
use minicode_ui::ticker::Ticked;

use super::{ReplyActions, Transcript};
use crate::activity::{Activity, SubagentRows, subagent_key};

pub struct SubagentPaint<'a> {
    pub theme: &'a Theme,
    pub look: &'a Rc<MarkdownLook>,
    pub actions: &'a ReplyActions,
    pub now: Instant,
    pub live_height: Pixels,
    pub owner: gpui::EntityId,
    pub native_ticked: &'a HashMap<String, Ticked<WorkStatus>>,
}

const HEADING_GAP: f32 = 8.;

pub fn heading_id(native: &NativeAgent) -> String {
    format!("subagent-heading-{}", native.id)
}

impl Transcript {
    fn opened(&self, tool: &ToolBlock, native: Option<&NativeAgent>) -> HashMap<String, bool> {
        let key = subagent_key(tool, native);
        let open = self.subagents_open.get(&key).copied().unwrap_or(true);
        HashMap::from([(key, open)])
    }

    pub fn subagent_rows(
        &self,
        block: &Block,
        native: Option<&NativeAgent>,
        live: bool,
        paint: &SubagentPaint,
    ) -> Option<SubagentRows> {
        let Block::Tool(tool) = block else {
            return None;
        };
        let opened = self.opened(tool, native);
        Some(
            self.activity(&opened, paint)
                .subagent_rows(block, tool, native, live),
        )
    }

    pub fn subagent_row(
        &self,
        block: &Block,
        native: Option<&NativeAgent>,
        live: bool,
        paint: &SubagentPaint,
        rows: &SubagentRows,
        index: usize,
    ) -> AnyElement {
        let Block::Tool(tool) = block else {
            return div().into_any_element();
        };
        let opened = self.opened(tool, native);
        self.activity(&opened, paint)
            .subagent_row(block, tool, native, live, rows, index)
    }

    pub fn native_heading(&self, native: &NativeAgent, paint: &SubagentPaint) -> AnyElement {
        let opened = HashMap::new();
        let status = self.activity(&opened, paint).native_status(
            &heading_id(native),
            native,
            native_agent_status(native),
            &[],
        );
        div()
            .flex()
            .items_center()
            .gap(px(HEADING_GAP))
            .font_weight(FontWeight::MEDIUM)
            .text_color(paint.theme.text)
            .child(native.name.clone())
            .child(status)
            .into_any_element()
    }

    fn activity<'a>(
        &'a self,
        opened: &'a HashMap<String, bool>,
        paint: &'a SubagentPaint<'a>,
    ) -> Activity<'a> {
        Activity {
            cwd: self.cwd.as_deref(),
            home: self.home.as_deref(),
            theme: paint.theme,
            look: paint.look,
            open: &self.phase_open,
            subagents_open: opened,
            documents: &self.documents,
            expanded: &self.expanded,
            live: &self.live,
            live_height: paint.live_height,
            owner: paint.owner,
            arrivals: &self.arrivals,
            now: paint.now,
            native_agents: &self.native_agents,
            native_ticked: paint.native_ticked,
            actions: paint.actions,
            find: None,
            found: None,
        }
    }
}
