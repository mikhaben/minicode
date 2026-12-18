use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, list,
    prelude::FluentBuilder, px,
};
use minicode_app_client::rules::work_status::WorkStatus;
use minicode_connection::minicode_protocol::sessions::{Block, NativeAgent};
use minicode_ui::list::RowList;
use minicode_ui::markdown::MarkdownLook;
use minicode_ui::theme::theme;
use minicode_ui::ticker::Ticked;

use super::{MAX_WIDTH, PAD_X, PAD_Y, SubagentTab};
use crate::activity::{SubagentKey, SubagentRows, live_window_height};
use crate::transcript::ReplyActions;
use crate::transcript::subagent_tab::SubagentPaint;

const OVERDRAW: f32 = 600.;
const ESTIMATED_ROW: f32 = 32.;

pub(super) struct Drawn {
    pub block: Option<Block>,
    pub native: Option<NativeAgent>,
    pub live: bool,
    pub look: Rc<MarkdownLook>,
    pub actions: ReplyActions,
    pub native_ticked: HashMap<String, Ticked<WorkStatus>>,
}

pub(super) struct Trail {
    list: RowList<SubagentKey>,
    rows: Option<SubagentRows>,
    drawn: Option<Drawn>,
}

impl Default for Trail {
    fn default() -> Self {
        Self {
            list: RowList::with_uniform_item_height(px(OVERDRAW), px(ESTIMATED_ROW)),
            rows: None,
            drawn: None,
        }
    }
}

impl Trail {
    pub(super) fn draw(&mut self, rows: Option<SubagentRows>, drawn: Drawn) {
        self.list.sync(
            rows.as_ref()
                .map(|rows| rows.rows.clone())
                .unwrap_or_default(),
        );
        self.rows = rows;
        self.drawn = Some(drawn);
    }

    #[cfg(test)]
    pub(super) fn list(&self) -> &RowList<SubagentKey> {
        &self.list
    }
}

fn column() -> gpui::Div {
    div().mx_auto().w_full().max_w(px(MAX_WIDTH)).px(px(PAD_X))
}

impl SubagentTab {
    pub(super) fn render_trail(
        &self,
        heading: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let frame = div().flex_1().min_h_0();
        match heading {
            Some(heading) => frame
                .child(column().py(px(PAD_Y)).child(heading))
                .into_any_element(),
            None => frame
                .child(
                    list(
                        self.trail.list.state().clone(),
                        cx.processor(|tab, index, window, cx| tab.render_row(index, window, cx)),
                    )
                    .size_full(),
                )
                .into_any_element(),
        }
    }

    fn render_row(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (Some(rows), Some(drawn)) = (&self.trail.rows, &self.trail.drawn) else {
            return div().into_any_element();
        };
        let Some(block) = &drawn.block else {
            return div().into_any_element();
        };
        let theme = *theme(cx);
        let paint = SubagentPaint {
            theme: &theme,
            look: &drawn.look,
            actions: &drawn.actions,
            now: cx.background_executor().now(),
            live_height: live_window_height(window.viewport_size().height),
            owner: cx.entity_id(),
            native_ticked: &drawn.native_ticked,
        };
        let row = self.transcript.subagent_row(
            block,
            drawn.native.as_ref(),
            drawn.live,
            &paint,
            rows,
            index,
        );
        column()
            .when(index == 0, |row| row.pt(px(PAD_Y)))
            .when(index + 1 == rows.rows.len(), |row| row.pb(px(PAD_Y)))
            .child(row)
            .into_any_element()
    }
}
