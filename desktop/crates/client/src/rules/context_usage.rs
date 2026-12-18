use minicode_protocol::sessions::ContextUsage;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContextTooltip {
    pub headline: String,
    pub detail: String,
}

pub fn context_ratio(usage: Option<&ContextUsage>) -> Option<f64> {
    let usage = usage?;
    let window = usage.window.filter(|window| *window > 0)?;
    Some((usage.used as f64 / window as f64).min(1.))
}

pub fn context_percent(usage: Option<&ContextUsage>) -> Option<u64> {
    context_ratio(usage).map(|ratio| (ratio * 100.).round() as u64)
}

fn one_decimal(tenths: u64) -> String {
    match tenths % 10 {
        0 => (tenths / 10).to_string(),
        rest => format!("{}.{rest}", tenths / 10),
    }
}

pub fn format_tokens(count: u64) -> String {
    match count {
        0..1_000 => count.to_string(),
        1_000..10_000 => format!("{}K", one_decimal((count + 50) / 100)),
        10_000..1_000_000 => format!("{}K", (count + 500) / 1_000),
        1_000_000..10_000_000 => format!("{}M", one_decimal((count + 50_000) / 100_000)),
        _ => format!("{}M", (count + 500_000) / 1_000_000),
    }
}

pub fn context_tooltip(usage: &ContextUsage) -> ContextTooltip {
    let headline = match context_percent(Some(usage)) {
        Some(percent) => format!("{percent}% context used"),
        None => "Context used".to_owned(),
    };
    let detail = match usage.window.filter(|window| *window > 0) {
        Some(window) => format!(
            "{} / {} tokens",
            format_tokens(usage.used),
            format_tokens(window)
        ),
        None => format!("{} tokens", format_tokens(usage.used)),
    };
    ContextTooltip { headline, detail }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(used: u64, window: Option<u64>) -> ContextUsage {
        ContextUsage { used, window }
    }

    #[test]
    fn tokens_read_as_core_formats_them_with_halves_rounding_up() {
        let cases = [
            (980, "980"),
            (1_000, "1K"),
            (1_250, "1.3K"),
            (9_960, "10K"),
            (176_400, "176K"),
            (1_200_000, "1.2M"),
            (1_250_000, "1.3M"),
            (12_500_000, "13M"),
        ];
        for (count, shown) in cases {
            assert_eq!(format_tokens(count), shown, "{count}");
        }
    }

    #[test]
    fn a_ring_needs_both_halves_and_caps_at_full() {
        assert_eq!(context_ratio(None), None);
        assert_eq!(context_ratio(Some(&usage(10, None))), None);
        assert_eq!(context_ratio(Some(&usage(10, Some(0)))), None);
        assert_eq!(context_ratio(Some(&usage(300, Some(200)))), Some(1.));
    }

    #[test]
    fn the_tooltip_names_the_percent_and_the_tokens() {
        assert_eq!(
            context_tooltip(&usage(88_000, Some(200_000))),
            ContextTooltip {
                headline: "44% context used".into(),
                detail: "88K / 200K tokens".into(),
            }
        );
        assert_eq!(
            context_tooltip(&usage(1_500, None)),
            ContextTooltip {
                headline: "Context used".into(),
                detail: "1.5K tokens".into(),
            }
        );
    }
}
