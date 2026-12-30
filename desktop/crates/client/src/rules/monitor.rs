use minicode_protocol::backend::RunningWork;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MeterTone {
    Normal,
    Warm,
    Hot,
}

impl MeterTone {
    pub fn as_str(self) -> &'static str {
        match self {
            MeterTone::Normal => "normal",
            MeterTone::Warm => "warm",
            MeterTone::Hot => "hot",
        }
    }
}

pub fn meter_tone(percent: f64) -> MeterTone {
    if percent >= 90. {
        MeterTone::Hot
    } else if percent >= 80. {
        MeterTone::Warm
    } else {
        MeterTone::Normal
    }
}

pub fn used_percent(used: u64, total: u64) -> f64 {
    if total == 0 {
        return 0.;
    }
    (used as f64 / total as f64 * 100.).clamp(0., 100.)
}

pub fn format_bytes(bytes: u64) -> String {
    in_units(bytes, 1024.)
}

pub fn format_disk_bytes(bytes: u64) -> String {
    in_units(bytes, 1000.)
}

fn in_units(bytes: u64, step: f64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= step && unit < UNITS.len() - 1 {
        value /= step;
        unit += 1;
    }
    let rounded = tenths_rounding_ties_up_like_js_to_fixed(value);
    let shown = rounded.strip_suffix(".0").unwrap_or(&rounded);
    format!("{shown} {}", UNITS[unit])
}

fn tenths_rounding_ties_up_like_js_to_fixed(value: f64) -> String {
    let exact_tie = (value * 4.).fract() == 0. && (value * 2.).fract() != 0.;
    if exact_tie {
        format!("{:.1}", (value * 10.).ceil() / 10.)
    } else {
        format!("{value:.1}")
    }
}

pub(crate) fn work_label(kind: &str, count: u32) -> String {
    let (one, many) = match kind {
        "session" => ("session", "sessions"),
        "terminal" => ("terminal", "terminals"),
        "textRun" => ("text run", "text runs"),
        "accountOperation" => ("account operation", "account operations"),
        "accountRefresh" => ("account refresh", "account refreshes"),
        "automationLaunch" => ("automation launch", "automation launches"),
        "report" => ("agent report", "agent reports"),
        "jobs" => ("job", "jobs"),
        other => return other.to_owned(),
    };
    if count == 1 { one } else { many }.to_owned()
}

pub fn running_summary(running: Option<&RunningWork>) -> Option<String> {
    let items: Vec<String> = running
        .into_iter()
        .flat_map(|running| running.kinds.iter())
        .filter(|(_, count)| **count > 0)
        .map(|(kind, count)| format!("{count} {}", work_label(kind, *count)))
        .collect();
    (!items.is_empty()).then(|| items.join(", "))
}
