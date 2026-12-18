use super::*;
use crate::composer::SendingRow;
use crate::composer::pill::PILL_RADIUS;
use gpui::{AnyElement, IntoElement, Window, div, prelude::*, px};
use minicode_app_client::rules::follow_up::SentPlace;
use minicode_app_client::rules::session_turns::{held_messages, held_place};
use minicode_theme::Theme;
use minicode_ui::tooltip::tooltip;
use minicode_ui::type_scale::{PX_12_5, PX_14, TypeScaled};

impl Composer {
    pub(crate) fn present_delivery(&mut self, outgoing: Vec<SendingRow>, cx: &mut Context<Self>) {
        if let Some(queue) = self.backend_queue.queue.clone() {
            queue.update(cx, |queue, cx| {
                if queue.outgoing == outgoing {
                    return;
                }
                queue.outgoing = outgoing;
                queue.load_files(cx);
                cx.notify();
            });
        }
    }
}

impl Queue {
    pub(super) fn waiting_rows(&self) -> Vec<SendingRow> {
        let host = &self.source;
        let mut rows: Vec<_> = held_messages(&host.session)
            .into_iter()
            .filter_map(|held| {
                let place = held_place(held, host);
                (place != SentPlace::Transcript).then(|| SendingRow {
                    id: held.id.clone(),
                    text: held.text.clone(),
                    attachments: held.attachments.clone(),
                    place,
                })
            })
            .collect();
        for pending in &self.outgoing {
            if !rows.iter().any(|row| row.id == pending.id)
                && !host
                    .session
                    .blocks
                    .iter()
                    .any(|block| block.id() == pending.id)
                && !host
                    .session
                    .queued_messages
                    .iter()
                    .any(|row| row.id == pending.id)
            {
                rows.push(pending.clone());
            }
        }
        rows
    }

    pub(super) fn render_sending(
        &self,
        first: bool,
        look: &Theme,
        window: &mut Window,
        cx: &mut gpui::App,
    ) -> Vec<AnyElement> {
        self.waiting_rows()
            .into_iter()
            .filter(|row| (row.place == SentPlace::QueueFirst) == first)
            .map(|message| {
                let id = message.id.clone();
                let line = message.text.lines().next().unwrap_or_default().to_owned();
                let mut lead = div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .id(gpui::SharedString::from(format!(
                                "sending-text-{}",
                                message.id
                            )))
                            .debug_selector({
                                let id = message.id.clone();
                                move || format!("sending-text-{id}")
                            })
                            .min_w_0()
                            .truncate()
                            .when(!message.text.trim().is_empty(), |text| {
                                text.tooltip(tooltip(
                                    minicode_app_client::rules::automation_mentions::readable_text(
                                        &message.text,
                                    ),
                                ))
                            })
                            .text_step(PX_14)
                            .text_color(look.text_secondary)
                            .child(line),
                    );
                if message.attachments.len() > 1 {
                    lead = lead.child(files::file_count(&message.id, &message.attachments, look));
                } else if let Some(file) = message.attachments.first() {
                    lead = lead.child(self.file_chip(
                        &format!("sending-file-{}-0", message.id),
                        file,
                        window,
                        cx,
                    ));
                }
                div()
                    .id(format!("backend-sending-{id}"))
                    .debug_selector(move || format!("backend-sending-{id}"))
                    .flex()
                    .min_h(px(40.))
                    .items_center()
                    .gap(px(10.))
                    .pl(px(12.))
                    .pr(px(12.))
                    .py(px(6.))
                    .rounded(px(PILL_RADIUS))
                    .border_1()
                    .border_color(look.stroke_control)
                    .bg(look.surface_raise)
                    .child(lead)
                    .child(
                        div()
                            .flex_none()
                            .text_step(PX_12_5)
                            .text_color(look.text_faint)
                            .child("Sending…"),
                    )
                    .into_any_element()
            })
            .collect()
    }
}
