use minicode_display::text::js_round;
use minicode_protocol::sessions::TurnMetrics;

const COMPACT_UNITS: [&str; 5] = ["", "K", "M", "B", "T"];
const COMPACT_STEP: u64 = 1000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnMetricsSummary {
    pub headline: String,
    pub detail: String,
}

pub fn has_turn_metrics(metrics: &TurnMetrics) -> bool {
    metrics.cache_hit_percent.is_some()
        || metrics.input_tokens.unwrap_or(0) > 0
        || metrics.output_tokens.unwrap_or(0) > 0
        || metrics.cache_read_tokens.unwrap_or(0) > 0
        || metrics.cache_write_tokens.unwrap_or(0) > 0
}

fn compact_digits(count: u64, unit: u64, fraction_digits: u32) -> u64 {
    let step = unit / 10u64.pow(fraction_digits);
    (count + step / 2) / step
}

pub fn format_metric_count(value: f64) -> String {
    let count = js_round(value).max(0.) as u64;
    let fraction_digits = u32::from(value >= 1000.);
    let mut exponent = 0;
    while exponent + 1 < COMPACT_UNITS.len() && count >= COMPACT_STEP.pow(exponent as u32 + 1) {
        exponent += 1;
    }
    let scale = 10u64.pow(fraction_digits);
    let mut digits = compact_digits(count, COMPACT_STEP.pow(exponent as u32), fraction_digits);
    if digits >= COMPACT_STEP * scale && exponent + 1 < COMPACT_UNITS.len() {
        exponent += 1;
        digits = compact_digits(count, COMPACT_STEP.pow(exponent as u32), fraction_digits);
    }
    let (whole, fraction) = (digits / scale, digits % scale);
    let number = if fraction == 0 {
        whole.to_string()
    } else {
        format!("{whole}.{fraction}")
    };
    format!("{number}{}", COMPACT_UNITS[exponent])
}

pub fn turn_metrics_summary(
    metrics: &TurnMetrics,
    elapsed_ms: Option<f64>,
) -> Option<TurnMetricsSummary> {
    if !has_turn_metrics(metrics) {
        return None;
    }
    let output_rate = metrics
        .output_tokens
        .zip(elapsed_ms.filter(|elapsed| *elapsed > 0.))
        .map(|(output, elapsed)| output as f64 / (elapsed / 1000.));
    let headline = [
        metrics
            .cache_hit_percent
            .map(|percent| format!("Cache hit {}%", js_round(percent))),
        output_rate.map(|rate| format!("Output {} tok/s", format_metric_count(rate))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    let detail = [
        metrics
            .input_tokens
            .map(|count| format!("{} input", format_metric_count(count as f64))),
        metrics
            .output_tokens
            .map(|count| format!("{} output", format_metric_count(count as f64))),
        metrics
            .cache_read_tokens
            .map(|count| format!("{} cached", format_metric_count(count as f64))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");
    Some(TurnMetricsSummary {
        headline: if headline.is_empty() {
            "Turn tokens".to_owned()
        } else {
            headline
        },
        detail,
    })
}
