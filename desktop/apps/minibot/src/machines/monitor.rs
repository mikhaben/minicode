use super::*;
use minicode_ui::type_scale::{PX_12, PX_13, PX_14, PX_15, PX_24, TextStep, TypeScaled};

fn tone(tone: MeterTone, look: &MiniTokens) -> Hsla {
    match tone {
        MeterTone::Normal => look.chart,
        MeterTone::Warm => look.tone2,
        MeterTone::Hot => look.attn,
    }
}

fn unread() -> Vec<MachineMeter> {
    ["Memory", "Disk"]
        .into_iter()
        .map(|label| MachineMeter {
            label,
            percent: None,
            foot: String::new(),
            tone: MeterTone::Normal,
        })
        .collect()
}

fn big_number(value: Option<f64>, step: TextStep, look: &MiniTokens) -> Div {
    let size = step.size();
    match value {
        Some(value) => div()
            .flex()
            .items_baseline()
            .text_step(step)
            .letter_spacing(step.tracking(if size == 72. { -0.055 } else { -0.03 }))
            .text_color(look.ink)
            .font_family(look.font_num)
            .child(format!("{}", value.round() as i64))
            .child(
                div()
                    .text_step(if size == 72. { step.em(0.42) } else { PX_15 })
                    .text_color(look.ink3)
                    .child("%"),
            ),
        None => div().text_step(step).text_color(look.ink3).child("—"),
    }
}

pub(super) fn monitor(
    stats: Option<&MachineStats>,
    samples: &[f64],
    off: Option<&str>,
    look: &MiniTokens,
) -> Div {
    let cpu = stats.map(|stats| &stats.cpu);
    let meter = tone(
        cpu.map_or(MeterTone::Normal, |cpu| {
            meter_tone(f64::from(cpu.usage_percent))
        }),
        look,
    );
    let bars = cpu_bars(if cpu.is_some() { samples } else { &[] });
    let last = bars.len().saturating_sub(1);
    let cpu_card = div()
        .id("machine-cpu")
        .debug_selector(|| "machine-cpu".into())
        .flex()
        .items_end()
        .gap_6()
        .p_5()
        .pl_6()
        .rounded(look.r_lg)
        .bg(look.surface)
        .child(
            div()
                .w(px(196.))
                .flex_none()
                .flex()
                .flex_col()
                .justify_between()
                .self_stretch()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_step(PX_14)
                        .text_color(look.ink2)
                        .child(glyph("cpu", SMALL_ICON, look.ink2))
                        .child("CPU"),
                )
                .child(div().mt_6().mb_2().child(big_number(
                    cpu.map(|cpu| f64::from(cpu.usage_percent)),
                    PX_24.em(3.).with_leading(0.86),
                    look,
                )))
                .child(
                    div()
                        .text_step(PX_13)
                        .text_color(look.ink2)
                        .truncate()
                        .child(cpu.map_or_else(
                            || " ".to_owned(),
                            |cpu| format!("{} · {} cores", cpu.model, cpu.cores),
                        )),
                ),
        )
        .child(div().flex_1().h(px(148.)).flex().gap(px(3.)).children(
            bars.into_iter().enumerate().map(|(index, height)| {
                div()
                    .flex_1()
                    .h_full()
                    .flex()
                    .flex_col()
                    .justify_end()
                    .rounded_full()
                    .bg(look.raised)
                    .overflow_hidden()
                    .children(height.map(|height| {
                        div()
                            .w_full()
                            .min_h(px(4.))
                            .h(relative((height / 100.) as f32))
                            .rounded_full()
                            .bg(if index == last {
                                meter
                            } else {
                                look.surface.blend(meter.opacity(0.42))
                            })
                    }))
            }),
        ));
    let meters = stats.map_or_else(unread, machine_meters);
    let tiles = div()
        .flex()
        .gap_2()
        .children(meters.into_iter().map(|meter| {
            let color = tone(meter.tone, look);
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .px_5()
                .pt_4()
                .pb_5()
                .rounded(look.r_lg)
                .bg(look.surface)
                .child(
                    div()
                        .text_step(PX_12)
                        .text_color(look.ink3)
                        .child(meter.label),
                )
                .child(big_number(
                    meter.percent,
                    PX_14.em(2.).with_leading(1.1),
                    look,
                ))
                .child(
                    div()
                        .mt_2()
                        .h(px(12.))
                        .rounded_full()
                        .bg(look.chart2)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative((meter.percent.unwrap_or(0.) / 100.) as f32))
                                .rounded_full()
                                .bg(color),
                        ),
                )
                .child(
                    div()
                        .mt_1()
                        .text_step(PX_12)
                        .text_color(look.ink3)
                        .truncate()
                        .child(if meter.foot.is_empty() {
                            " ".to_owned()
                        } else {
                            meter.foot
                        }),
                )
        }));
    div()
        .flex()
        .flex_col()
        .gap_2()
        .child(cpu_card)
        .child(tiles)
        .children(off.map(|off| {
            div()
                .id("machine-off")
                .debug_selector(|| "machine-off".into())
                .text_color(look.ink3)
                .child(SharedString::from(off.to_owned()))
        }))
}
