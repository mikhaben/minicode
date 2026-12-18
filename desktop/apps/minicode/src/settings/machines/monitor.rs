use gpui::{
    AnyElement, Context, FontWeight, Hsla, IntoElement, PathBuilder, Window, canvas, div, point,
    prelude::*, px,
};
use minicode_app_client::rules::monitor::{self, MeterTone};
use minicode_theme::RADIUS_DESKTOP;
use minicode_ui::usage_meter::{MeterLook, MeterTone as UiTone, UsageMeter};
use minicode_ui::{Button, theme};

use super::MachinesPage;
use super::topology::Selected;
use minicode_ui::type_scale::{PX_11_5, PX_12, PX_12_5, PX_30, TypeScaled};

impl MachinesPage {
    pub(super) fn monitor_online(&self, cx: &Context<Self>) -> bool {
        let connected = matches!(
            self.detail.status(cx),
            Some(minicode_connection::link::MachineStatus::Open { .. })
        );
        connected && match &self.selected {
            Selected::Ssh(id) => self.machines.iter().any(|machine| &machine.id == id && machine.connection == minicode_connection::minicode_protocol::remote::MachineConnection::Connected),
            Selected::Device(_) => false,
            _ => true,
        }
    }

    pub(super) fn render_monitor(&self, window: &Window, cx: &Context<Self>) -> AnyElement {
        let look = *theme(cx);
        let width = (f32::from(window.viewport_size().width) - 200.).min(1024.) - 110.;
        let cols = if width >= 820. {
            4
        } else if width >= 480. {
            2
        } else {
            1
        };
        let online = self.monitor_online(cx);
        let error = self
            .stream_errors
            .get("Monitor")
            .filter(|_| online)
            .cloned();
        if !online || error.is_some() || (self.monitor_received && self.stats.is_none()) {
            let failed = error.is_some();
            return div()
                .id("monitor-empty")
                .debug_selector(move || {
                    if failed {
                        "monitor-error".into()
                    } else {
                        "monitor-offline".into()
                    }
                })
                .rounded(RADIUS_DESKTOP.lg)
                .border_1()
                .border_color(look.stroke_control)
                .p(px(22.))
                .text_step(PX_12_5)
                .text_color(look.text_tertiary)
                .flex()
                .flex_col()
                .items_center()
                .gap_2()
                .child(if error.is_some() {
                    "Monitor stopped"
                } else {
                    "No live data"
                })
                .child(error.clone().unwrap_or_else(|| {
                    if self.selected == Selected::Hub {
                        format!("Start the backend to see {}’s hardware.", self.hub_name())
                    } else {
                        "Waiting for the machine to reconnect.".into()
                    }
                }))
                .when(error.is_some(), |view| {
                    view.child(
                        Button::secondary("monitor-retry", "Retry").on_click(cx.listener(
                            |page, _, _, cx| {
                                page.select_target(page.detail.clone(), page.selected.clone(), cx)
                            },
                        )),
                    )
                })
                .into_any_element();
        }
        if !self.monitor_received {
            return div()
                .id("monitor-reading")
                .debug_selector(|| "monitor-reading".into())
                .grid()
                .grid_cols(cols)
                .gap(px(10.))
                .children(
                    ["CPU", "GPU", "Memory", "Disk"]
                        .into_iter()
                        .map(|label| card(label, String::new(), None, meter(0., &look), &look)),
                )
                .into_any_element();
        }
        let stats = self
            .stats
            .as_ref()
            .expect("a received live monitor snapshot");
        let gpu = stats.gpus.first();
        let cpu = card(
            "CPU",
            format!("{} · {} cores", stats.cpu.model, stats.cpu.cores),
            Some(f64::from(stats.cpu.usage_percent)),
            sparkline(
                &self.cpu_samples,
                tone(f64::from(stats.cpu.usage_percent), &look),
            ),
            &look,
        )
        .when(width >= 820. && gpu.is_none(), |card| card.col_span(2));
        let mut cards = vec![cpu.into_any_element()];
        if let Some(gpu) = gpu {
            cards.push(
                card(
                    "GPU",
                    gpu.name.clone(),
                    gpu.usage_percent.map(f64::from),
                    sparkline(
                        &self.gpu_samples,
                        tone(f64::from(gpu.usage_percent.unwrap_or(0)), &look),
                    ),
                    &look,
                )
                .into_any_element(),
            );
        }
        let memory = monitor::used_percent(stats.memory.used_bytes, stats.memory.total_bytes);
        cards.push(
            card(
                "Memory",
                format!(
                    "{} of {}",
                    monitor::format_bytes(stats.memory.used_bytes),
                    monitor::format_bytes(stats.memory.total_bytes)
                ),
                Some(memory),
                meter(memory, &look),
                &look,
            )
            .into_any_element(),
        );
        if let Some(disk) = &stats.disk {
            let percent = monitor::used_percent(disk.used_bytes, disk.total_bytes);
            let body = div().child(meter(percent, &look)).child(
                div()
                    .mt_2()
                    .flex()
                    .justify_between()
                    .text_step(PX_11_5)
                    .text_color(look.text_tertiary)
                    .child("Home volume")
                    .child(format!(
                        "{} free",
                        monitor::format_disk_bytes(
                            disk.total_bytes.saturating_sub(disk.used_bytes)
                        )
                    )),
            );
            cards.push(
                card(
                    "Disk",
                    format!(
                        "{} of {}",
                        monitor::format_disk_bytes(disk.used_bytes),
                        monitor::format_disk_bytes(disk.total_bytes)
                    ),
                    Some(percent),
                    body,
                    &look,
                )
                .into_any_element(),
            );
        }
        div()
            .id("monitor-live")
            .debug_selector(|| "monitor-live".into())
            .grid()
            .grid_cols(cols)
            .gap(px(10.))
            .children(cards)
            .into_any_element()
    }
}

fn tone(percent: f64, look: &minicode_theme::Theme) -> Hsla {
    match monitor::meter_tone(percent) {
        MeterTone::Normal => look.working,
        MeterTone::Warm => look.needs,
        MeterTone::Hot => look.failed,
    }
}

fn meter(percent: f64, look: &minicode_theme::Theme) -> UsageMeter {
    let kind = match monitor::meter_tone(percent) {
        MeterTone::Normal => UiTone::Working,
        MeterTone::Warm => UiTone::Warm,
        MeterTone::Hot => UiTone::Hot,
    };
    UsageMeter::bar((percent / 100.) as f32, kind, MeterLook::minicode(look))
}

fn card(
    label: &'static str,
    detail: String,
    value: Option<f64>,
    body: impl IntoElement,
    look: &minicode_theme::Theme,
) -> gpui::Div {
    div()
        .min_w_0()
        .rounded(RADIUS_DESKTOP.lg)
        .border_1()
        .border_color(look.stroke_control)
        .bg(look.fill_subtle)
        .px_4()
        .py(px(14.))
        .child(
            div()
                .flex()
                .items_baseline()
                .justify_between()
                .gap(px(10.))
                .text_color(look.text_tertiary)
                .child(
                    div()
                        .text_step(PX_12)
                        .font_weight(FontWeight::MEDIUM)
                        .child(label),
                )
                .child(div().min_w_0().truncate().text_step(PX_11_5).child(detail)),
        )
        .child(
            div()
                .mt(px(6.))
                .mb(px(10.))
                .text_step(PX_30.with_leading(1.1))
                .letter_spacing(PX_30.tracking(-0.02))
                .font_weight(FontWeight::SEMIBOLD)
                .child(value.map_or_else(|| "—".into(), |value| format!("{}%", value.round()))),
        )
        .child(body)
}

fn sparkline(samples: &[f64], ink: Hsla) -> impl IntoElement {
    let mut samples = samples.to_vec();
    if samples.len() == 1 {
        samples.push(samples[0]);
    }
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if samples.len() < 2 {
                return;
            }
            let mut fill = PathBuilder::fill();
            let mut line = PathBuilder::stroke(px(1.5));
            fill.move_to(point(bounds.left(), bounds.bottom()));
            for (index, value) in samples.iter().enumerate() {
                let x =
                    bounds.left() + bounds.size.width * (index as f32 / (samples.len() - 1) as f32);
                let y = bounds.bottom()
                    - px(1.5)
                    - (bounds.size.height - px(4.)) * (value.clamp(0., 100.) as f32 / 100.);
                let at = point(x, y);
                fill.line_to(at);
                if index == 0 {
                    line.move_to(at);
                } else {
                    line.line_to(at);
                }
            }
            fill.line_to(point(bounds.right(), bounds.bottom()));
            fill.close();
            if let Ok(fill) = fill.build() {
                window.paint_path(fill, ink.opacity(0.13));
            }
            if let Ok(line) = line.build() {
                window.paint_path(line, ink);
            }
        },
    )
    .w_full()
    .h(px(44.))
}

#[cfg(test)]
mod tests {
    use crate::settings::flow_tests::Fixture;
    use gpui::TestAppContext;

    #[gpui::test]
    fn monitor_reading_error_and_offline_do_not_masquerade_as_live_stats(cx: &mut TestAppContext) {
        let fixture = Fixture::new(cx);
        let (page, cx) =
            cx.add_window_view(|_, cx| super::MachinesPage::new(fixture.machine.clone(), cx));
        cx.run_until_parked();
        page.update(cx, |page, cx| {
            page.detail_feeds.clear();
            page.monitor_received = false;
            page.stream_errors.remove("Monitor");
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("monitor-reading").is_some());
        page.update(cx, |page, cx| {
            page.stream_errors
                .insert("Monitor", "Synthetic stream failure".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("monitor-error").is_some());
        assert!(cx.debug_bounds("monitor-live").is_none());
        page.update(cx, |page, cx| {
            page.detail.id = minicode_connection::machines::MachineId("offline-test".into());
            cx.notify();
        });
        cx.run_until_parked();
        assert!(cx.debug_bounds("monitor-offline").is_some());
        assert!(cx.debug_bounds("monitor-error").is_none());
    }
}
