use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, ClipboardItem, Context, IntoElement, ParentElement, Pixels, SharedString, Styled,
    div, list, prelude::FluentBuilder, px,
};
use minicode_connection::minicode_protocol::inbox::InboxKind;
use minicode_markdown::Block;
use minicode_theme::Theme;
use minicode_ui::list::{Row, RowList};
use minicode_ui::markdown::{Markdown, MarkdownLook, collapsed_gaps};
use minicode_ui::theme::theme;
use minicode_ui::type_scale::{PX_13, TypeScaled};

use crate::inbox::card::label_chip;
use crate::inbox::comments::TimelineItem;
use crate::inbox::detail::{CONTENT_WIDTH, InboxDetail, NO_DESCRIPTION, Rendered, body_look};
use crate::inbox::media::media_block;
use minicode_source_control::changes::spinner;

const OVERDRAW: Pixels = px(600.);
const ESTIMATED_ROW: Pixels = px(64.);
const EDGE: Pixels = px(20.);
const STOP_GAP: Pixels = px(12.);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SummaryRow {
    Header,
    Labels,
    Loading,
    Error,
    Description,
    Block { part: usize, block: usize },
    Media { part: usize },
    Glance,
    CommentsNotice,
    Activity,
    ThreadError,
    Stop { item: usize, sub: usize },
    Form,
}

pub struct SummaryRows {
    list: RowList<SummaryRow>,
    tops: Vec<Pixels>,
}

impl Default for SummaryRows {
    fn default() -> Self {
        Self {
            list: RowList::with_uniform_item_height(OVERDRAW, ESTIMATED_ROW),
            tops: Vec::new(),
        }
    }
}

impl SummaryRows {
    pub fn state(&self) -> &gpui::ListState {
        self.list.state()
    }

    pub fn rows(&self) -> &[Row<SummaryRow>] {
        self.list.rows()
    }
}

struct Plan {
    rows: Vec<Row<SummaryRow>>,
    tops: Vec<Pixels>,
    content_start: usize,
}

impl Plan {
    fn push(&mut self, key: SummaryRow, signature: u64, gap: Pixels) {
        let top = if self.rows.len() == self.content_start {
            EDGE
        } else {
            gap
        };
        self.rows.push(Row { key, signature });
        self.tops.push(top);
    }
}

fn signature(value: impl Hash) -> u64 {
    let mut hasher = std::hash::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

fn is_heading(block: &Block) -> bool {
    matches!(block, Block::Heading { .. })
}

impl InboxDetail {
    fn summary_plan(&self, look: &MarkdownLook) -> Plan {
        let panel = self.context.panel;
        let gap = px(if panel { 24. } else { 20. });
        let mut plan = Plan {
            rows: Vec::new(),
            tops: Vec::new(),
            content_start: 0,
        };
        if panel {
            plan.rows.push(Row {
                key: SummaryRow::Header,
                signature: signature(&self.item.title),
            });
            plan.tops.push(px(0.));
            plan.content_start = 1;
        }
        if !self.item.labels.is_empty() {
            plan.push(SummaryRow::Labels, signature(self.item.labels.len()), gap);
        }
        if (self.details.loading && self.details.data.is_none()) || self.settling() {
            plan.push(SummaryRow::Loading, 0, gap);
            return plan;
        }
        if self.details.error.is_some() {
            plan.push(SummaryRow::Error, 0, gap);
            return plan;
        }
        let body_empty = self
            .details
            .data
            .as_ref()
            .is_none_or(|details| details.body.trim().is_empty());
        if panel || body_empty {
            plan.push(
                SummaryRow::Description,
                signature((self.description_open, self.description.len())),
                gap,
            );
        } else {
            let mut first = true;
            for (part, rendered) in self.description.iter().enumerate() {
                let before = if first { gap } else { px(0.) };
                first = false;
                match rendered {
                    Rendered::Markdown(blocks) => {
                        for (block, top) in blocks.iter().enumerate() {
                            let spacing = look.spacing(&top.block);
                            let between = match block.checked_sub(1) {
                                None => before,
                                Some(previous) => {
                                    let collapsed = collapsed_gaps(&[
                                        look.spacing(&blocks[previous].block),
                                        spacing,
                                    ])[1];
                                    let inner = if is_heading(&top.block) {
                                        spacing.top
                                    } else {
                                        px(0.)
                                    };
                                    collapsed - inner
                                }
                            };
                            plan.push(
                                SummaryRow::Block { part, block },
                                Arc::as_ptr(top) as usize as u64,
                                between,
                            );
                        }
                    }
                    Rendered::Media { url, .. } => {
                        plan.push(SummaryRow::Media { part }, signature(url), before)
                    }
                }
            }
        }
        if panel && self.item.kind == InboxKind::Pr {
            plan.push(SummaryRow::Glance, 0, gap);
        }
        match &self.thread.data {
            None => {
                if self.thread.error.is_some() || self.thread.loading {
                    plan.push(SummaryRow::CommentsNotice, 0, gap);
                }
            }
            Some(thread)
                if thread.comments.is_empty() && thread.commits.is_empty() && !thread.truncated =>
            {
                if self.thread.loading {
                    plan.push(SummaryRow::CommentsNotice, 0, gap);
                }
            }
            Some(_) => {
                plan.push(SummaryRow::Activity, 0, gap);
                if self.thread.error.is_some() {
                    plan.push(SummaryRow::ThreadError, 0, STOP_GAP);
                }
                let timeline = Rc::as_ptr(&self.timeline) as *const () as usize;
                for (item, entry) in self.timeline.iter().enumerate() {
                    let expanded = match entry {
                        TimelineItem::Comment(comment) => self.expanded.contains(&comment.id),
                        TimelineItem::Commits { .. } => false,
                    };
                    for sub in 0..Self::timeline_rows(entry) {
                        plan.push(
                            SummaryRow::Stop { item, sub },
                            signature((timeline, expanded)),
                            if item == 0 && sub == 0 {
                                STOP_GAP
                            } else {
                                px(0.)
                            },
                        );
                    }
                }
            }
        }
        plan.push(
            SummaryRow::Form,
            signature((
                self.reply_to.is_some(),
                self.post_error.is_some(),
                self.posting,
            )),
            gap,
        );
        plan
    }

    pub(super) fn summary_list(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let look = body_look(theme(cx), cx);
        let plan = self.summary_plan(&look);
        if self.summary.list.rows() != plan.rows.as_slice() {
            self.summary.list.sync(plan.rows);
        }
        self.summary.tops = plan.tops;
        list(
            self.summary.list.state().clone(),
            cx.processor(move |detail, index, _, cx| detail.summary_row(index, &look, cx)),
        )
        .size_full()
        .into_any_element()
    }

    fn summary_row(
        &mut self,
        index: usize,
        look: &Rc<MarkdownLook>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        #[cfg(any(test, feature = "testing"))]
        gpui::frame_stats::count("inbox detail rows rendered");
        let theme = *theme(cx);
        let Some(row) = self.summary.list.rows().get(index).map(|row| row.key) else {
            return div().into_any_element();
        };
        let content = match row {
            SummaryRow::Header => return self.header(&theme, cx),
            SummaryRow::Labels => self.labels(&theme).into_any_element(),
            SummaryRow::Loading => div()
                .flex()
                .justify_center()
                .py(px(40.))
                .child(spinner("inbox-detail-loading", 16., theme.text_faint))
                .into_any_element(),
            SummaryRow::Error => div()
                .text_step(PX_13)
                .text_color(theme.text_tertiary)
                .children(self.details.error.clone())
                .into_any_element(),
            SummaryRow::Description => self.description_row(&theme, cx),
            SummaryRow::Block { part, block } => self.description_block(part, block, look),
            SummaryRow::Media { part } => self.description_media(part, &theme, cx),
            SummaryRow::Glance => self.changes_glance(&theme, cx),
            SummaryRow::CommentsNotice => self.comments_notice(&theme),
            SummaryRow::Activity => self.activity_head(&theme),
            SummaryRow::ThreadError => self.thread_error(&theme),
            SummaryRow::Stop { item, sub } => self.timeline_row(item, sub, &theme, cx),
            SummaryRow::Form => self.render_form(&theme, cx),
        };
        let top = self.summary.tops.get(index).copied().unwrap_or_default();
        let last = index + 1 == self.summary.tops.len();
        div()
            .w_full()
            .child(
                div()
                    .mx_auto()
                    .w_full()
                    .max_w(px(CONTENT_WIDTH))
                    .px(px(if self.context.panel { 16. } else { 32. }))
                    .pt(top)
                    .when(last, |row| row.pb(EDGE))
                    .child(content),
            )
            .into_any_element()
    }

    pub(super) fn labels(&self, theme: &Theme) -> gpui::Div {
        div().flex().flex_wrap().gap(px(4.)).children(
            self.item
                .labels
                .iter()
                .map(|label| label_chip(label, false, theme))
                .collect::<Vec<_>>(),
        )
    }

    fn description_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        if self.context.panel {
            let body = self
                .details
                .data
                .as_ref()
                .map(|details| details.body.clone())
                .unwrap_or_default();
            return self.description_summary(&body, theme, cx);
        }
        div()
            .text_step(PX_13)
            .text_color(theme.text_tertiary)
            .child(NO_DESCRIPTION)
            .into_any_element()
    }

    fn description_block(&self, part: usize, block: usize, look: &Rc<MarkdownLook>) -> AnyElement {
        let Some(Rendered::Markdown(blocks)) = self.description.get(part) else {
            return div().into_any_element();
        };
        let Some(top) = blocks.get(block) else {
            return div().into_any_element();
        };
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .text_color(look.ink)
            .child(
                Markdown::new(
                    SharedString::from(format!("inbox-description-md-{part}-{block}")),
                    vec![top.clone()],
                    look.clone(),
                )
                .on_copy(|text, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()))
                }),
            )
            .into_any_element()
    }

    fn description_media(&self, part: usize, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(Rendered::Media { url, alt }) = self.description.get(part) else {
            return div().into_any_element();
        };
        media_block(
            format!("inbox-description-media-{part}"),
            url,
            alt,
            self.media(url, cx),
            self.state.downgrade(),
            theme,
        )
    }
}
