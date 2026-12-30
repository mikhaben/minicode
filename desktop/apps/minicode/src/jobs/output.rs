use std::time::Duration;

use gpui::{
    AnyElement, ClipboardItem, Context, FollowMode, IntoElement, ListOffset, Task, div, list,
    prelude::*, px,
};
use minicode_connection::minicode_client::Step;
use minicode_connection::minicode_protocol::jobs::{
    Job, JobLogParams, JobLogReadParams, JobStatus, JobsLogRead, JobsLogTopic,
};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::button::ButtonSize;
use minicode_ui::controls::section_label;
use minicode_ui::icon::HugeIcon;
use minicode_ui::type_scale::{PX_11, PX_12, TypeScaled};
use minicode_ui::{Button, InputLook, TextInput, theme};

use super::state::{LOG_VIEW_MAX_BYTES, local_output_notice, queue_removed};
use super::view::JobsView;

const LOG_RECONNECT_DELAY: Duration = Duration::from_secs(1);

#[derive(PartialEq, Eq)]
pub(super) enum LogStatus {
    Loading,
    Streaming,
    Complete,
    Reconnecting,
    Unavailable(String),
}

impl JobsView {
    pub(super) fn follow_job_output(&self, job_id: String, cx: &mut Context<Self>) -> Task<()> {
        let machine = self.machine.clone();
        let head = machine.request::<JobsLogRead>(
            JobLogReadParams {
                app: None,
                job_id: job_id.clone(),
                tail_lines: Some(0),
                max_bytes: Some(0),
            },
            cx,
        );
        cx.spawn(async move |view, cx| {
            let mut offset = head.await.map_or(0, |meta| {
                meta.total_bytes.saturating_sub(LOG_VIEW_MAX_BYTES as u64)
            });
            loop {
                let subscribed = cx.update(|cx| {
                    machine.subscribe::<JobsLogTopic>(
                        JobLogParams {
                            app: None,
                            job_id: job_id.clone(),
                            offset,
                        },
                        cx,
                    )
                });
                if let Ok(mut stream) = subscribed {
                    while let Some(step) = stream.next().await {
                        let data = match step {
                            Ok(Step::Snapshot { data, .. } | Step::Event { data, .. }) => data,
                            Ok(Step::End {
                                error: Some(error), ..
                            }) => {
                                let _ = view.update(cx, |view, cx| {
                                    view.set_log_status(
                                        LogStatus::Unavailable(error.to_string()),
                                        cx,
                                    );
                                });
                                return;
                            }
                            _ => break,
                        };
                        let Some(bytes) = minicode_ui::feed_links::decode_base64(&data.data_base64)
                        else {
                            let _ = view.update(cx, |view, cx| {
                                view.set_log_status(
                                    LogStatus::Unavailable("Invalid output data".into()),
                                    cx,
                                );
                            });
                            return;
                        };
                        let updated = view.update(cx, |view, cx| {
                            if view.selected_id.as_deref() != Some(job_id.as_str()) {
                                return None;
                            }
                            let next = if data.eof {
                                LogStatus::Complete
                            } else {
                                LogStatus::Streaming
                            };
                            view.set_log_status(next, cx);
                            let appended = view.log_buffer.append_chunk(
                                data.offset,
                                data.dropped_before,
                                &bytes,
                            );
                            let finished = data.eof && view.log_buffer.finish_stream();
                            if appended || finished {
                                let had_matches = !view.log_matches.is_empty();
                                view.log_feed.sync(view.log_buffer.rows());
                                view.refresh_log_matches(cx);
                                if !had_matches {
                                    view.reveal_log_match();
                                }
                                cx.notify();
                            }
                            Some(view.log_buffer.next_offset().max(offset))
                        });
                        let Ok(Some(next_offset)) = updated else {
                            return;
                        };
                        offset = next_offset;
                        if data.eof {
                            return;
                        }
                    }
                }
                if view
                    .update(cx, |view, cx| {
                        view.set_log_status(LogStatus::Reconnecting, cx);
                    })
                    .is_err()
                {
                    return;
                }
                cx.background_executor().timer(LOG_RECONNECT_DELAY).await;
            }
        })
    }

    fn set_log_status(&mut self, status: LogStatus, cx: &mut Context<Self>) {
        if self.log_status != status {
            self.log_status = status;
            cx.notify();
        }
    }

    pub(super) fn search_output(&mut self, cx: &mut Context<Self>) {
        self.log_matches.clear();
        self.log_match = 0;
        self.refresh_log_matches(cx);
        self.reveal_log_match();
        if self.log_search.read(cx).text().is_empty() {
            self.log_feed.jump_to_end();
        }
        cx.notify();
    }

    fn refresh_log_matches(&mut self, cx: &Context<Self>) {
        let query = self.log_search.read(cx).text();
        if query.is_empty() {
            return;
        }
        let previous = self.log_matches.get(self.log_match).map(|&(_, id)| id);
        self.log_matches = self.log_buffer.matching_lines(query);
        self.log_match = previous
            .and_then(|id| {
                self.log_matches
                    .binary_search_by_key(&id, |&(_, id)| id)
                    .ok()
            })
            .unwrap_or(0);
    }

    pub(super) fn step_log_match(&mut self, previous: bool, cx: &mut Context<Self>) {
        let len = self.log_matches.len();
        if len == 0 {
            return;
        }
        let step = if previous { len - 1 } else { 1 };
        self.log_match = (self.log_match + step) % len;
        self.reveal_log_match();
        cx.notify();
    }

    fn reveal_log_match(&self) {
        if let Some(&(index, _)) = self.log_matches.get(self.log_match) {
            let state = self.log_feed.state();
            state.set_follow_mode(FollowMode::Normal);
            let viewport = state.viewport_bounds();
            let starts_at = state.logical_scroll_top().item_ix;
            let in_measured_view = state.bounds_for_item(index).is_some_and(|line| {
                line.top() < viewport.bottom()
                    && line.bottom() > viewport.top()
                    && (starts_at..index).all(|row| state.bounds_for_item(row).is_some())
            });
            if in_measured_view {
                state.scroll_to_reveal_item(index);
            } else {
                state.scroll_to(ListOffset {
                    item_ix: index,
                    offset_in_item: px(0.),
                });
            }
        }
    }

    fn render_log_line(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let hit = self
            .log_matches
            .binary_search_by_key(&index, |&(index, _)| index)
            .ok();
        let text = self
            .log_buffer
            .line(index)
            .map(|line| line.text.clone())
            .unwrap_or_default();
        div()
            .w_full()
            .px_3()
            .py(px(1.))
            .font_family(minicode_ui::font::mono_family(cx))
            .text_step(PX_12)
            .text_color(look.text)
            .when_some(hit, |line, hit| {
                let selected = hit == self.log_match;
                #[cfg(test)]
                let line = line.when(selected, |line| {
                    line.debug_selector(|| "jobs-selected-output-match".into())
                });
                line.bg(if selected {
                    look.fill_strong
                } else {
                    look.fill_control
                })
            })
            .child(text)
            .into_any_element()
    }

    fn empty_output(&self, job: &Job) -> &str {
        match &self.log_status {
            LogStatus::Unavailable(error) => return error,
            LogStatus::Reconnecting => return "Reconnecting to job output…",
            _ => {}
        }
        if queue_removed(job) {
            return "Removed before the job started.";
        }
        match job.status {
            JobStatus::Queued => "Waiting for a slot.",
            JobStatus::Preparing => "Sending source.",
            JobStatus::Ended if self.log_status != LogStatus::Loading => {
                local_output_notice(job).unwrap_or("No output was captured.")
            }
            _ if self.log_status == LogStatus::Loading => "Loading output…",
            _ => "No output captured yet.",
        }
    }

    pub(super) fn render_output(&self, job: &Job, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let empty = self.log_buffer.is_empty();
        let count = self.log_matches.len();
        let has_query = !self.log_search.read(cx).text().is_empty();
        let dropped = self.log_buffer.dropped_bytes();
        let entity = cx.entity();
        let copy = Button::quiet("jobs-output-copy", "")
            .size(ButtonSize::Compact)
            .icon(HugeIcon::Copy)
            .name("Copy output")
            .tooltip("Copy output")
            .on_click(cx.listener(|view, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(view.log_buffer.text()));
            }));
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h(px(100.))
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(3.))
                    .child(div().flex_1().child(section_label("Output", cx)))
                    .when(!empty, |header| {
                        header
                            .child(
                                TextInput::new(
                                    "jobs-output-search",
                                    self.log_search.clone(),
                                    InputLook::minicode(&look).fill(look.fill_control),
                                )
                                .width(px(164.))
                                .icon(HugeIcon::Search),
                            )
                            .children(has_query.then(|| {
                                let label = if count == 0 {
                                    "0".into()
                                } else {
                                    format!("{}/{count}", self.log_match + 1)
                                };
                                div()
                                    .text_step(PX_11)
                                    .text_color(look.text_tertiary)
                                    .child(label)
                            }))
                            .children((count > 0).then(|| {
                                div()
                                    .flex()
                                    .child(
                                        Button::quiet("jobs-output-search-previous", "")
                                            .size(ButtonSize::Compact)
                                            .icon(HugeIcon::ChevronUp)
                                            .name("Previous match")
                                            .tooltip("Previous match")
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                view.step_log_match(true, cx)
                                            })),
                                    )
                                    .child(
                                        Button::quiet("jobs-output-search-next", "")
                                            .size(ButtonSize::Compact)
                                            .icon(HugeIcon::ChevronDown)
                                            .name("Next match")
                                            .tooltip("Next match")
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                view.step_log_match(false, cx)
                                            })),
                                    )
                            }))
                            .child(copy)
                    }),
            )
            .children((dropped > 0).then(|| {
                div()
                    .text_step(PX_11)
                    .text_color(look.text_tertiary)
                    .child(format!("{dropped} bytes of earlier output omitted."))
            }))
            .children(
                (!empty)
                    .then_some(&self.log_status)
                    .and_then(|status| match status {
                        LogStatus::Reconnecting => Some("Reconnecting to job output…".to_owned()),
                        LogStatus::Unavailable(error) => Some(error.clone()),
                        _ => None,
                    })
                    .map(|message| {
                        div()
                            .text_step(PX_11)
                            .text_color(look.text_tertiary)
                            .child(message)
                    }),
            )
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .rounded(RADIUS_DESKTOP.sm)
                    .bg(look.fill_subtle)
                    .child(if empty {
                        div()
                            .p_3()
                            .text_step(PX_12)
                            .text_color(look.text_tertiary)
                            .child(self.empty_output(job).to_owned())
                            .into_any_element()
                    } else {
                        div()
                            .absolute()
                            .inset_0()
                            .child(
                                list(self.log_feed.state().clone(), move |ix, _, cx| {
                                    entity.update(cx, |view, cx| view.render_log_line(ix, cx))
                                })
                                .size_full(),
                            )
                            .child(self.log_feed.scrollbar())
                            .into_any_element()
                    }),
            )
            .into_any_element()
    }
}
