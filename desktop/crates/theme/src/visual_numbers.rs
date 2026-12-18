fn round_half_away(value: f64, decimals: u8) -> f64 {
    let scale = 10f64.powi(i32::from(decimals));
    let rounded = (value.abs() * scale).round() / scale;
    if rounded == 0. {
        0.
    } else {
        rounded.copysign(value)
    }
}

fn trimmed(value: f64, decimals: u8) -> String {
    let text = format!(
        "{:.*}",
        usize::from(decimals),
        round_half_away(value, decimals)
    );
    if text.contains('.') {
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        text
    }
}

pub fn short_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".to_owned();
    }
    let magnitude = value.abs();
    if magnitude >= 1e6 {
        format!("{}M", trimmed(value / 1e6, 1))
    } else if magnitude >= 1e3 {
        let decimals = u8::from(magnitude < 1e4);
        format!("{}K", trimmed(value / 1e3, decimals))
    } else {
        trimmed(value, 1)
    }
}

pub fn value_text(value: f64, unit: Option<&str>) -> String {
    let value = if value.is_finite() { value } else { 0. };
    let number = if value.abs() >= 1e4 {
        short_number(value)
    } else {
        trimmed(value, 2)
    };
    match unit.map(str::trim).filter(|unit| !unit.is_empty()) {
        Some(unit) if unit.starts_with(|letter: char| letter.is_alphanumeric()) => {
            format!("{number} {unit}")
        }
        Some(unit) => format!("{number}{unit}"),
        None => number,
    }
}

pub fn share_text(value: f64, total: f64) -> String {
    if !value.is_finite() || !total.is_finite() || total <= 0. {
        return String::new();
    }
    format!("{}%", trimmed(value / total * 100., 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_shorten_like_the_mock_and_units_attach_by_their_first_letter() {
        assert_eq!(short_number(1_240_000.), "1.2M");
        assert_eq!(short_number(2500.), "2.5K");
        assert_eq!(short_number(25_000.), "25K");
        assert_eq!(short_number(7.26), "7.3");
        assert_eq!(value_text(8.3, Some("ms")), "8.3 ms");
        assert_eq!(value_text(71., Some("%")), "71%");
        assert_eq!(value_text(4.0, None), "4");
    }

    #[test]
    fn an_exact_tie_rounds_away_from_zero_on_either_side_of_it() {
        assert_eq!(short_number(2.25), "2.3");
        assert_eq!(short_number(-2.25), "-2.3");
        assert_eq!(short_number(1_250_000.), "1.3M");
        assert_eq!(value_text(0.125, Some("s")), "0.13 s");
        assert_eq!(share_text(1., 8.), "13%");
        assert_eq!(short_number(-0.04), "0");
    }

    #[test]
    fn non_finite_inputs_format_without_nan_or_infinity() {
        assert_eq!(short_number(f64::NAN), "0");
        assert_eq!(short_number(f64::INFINITY), "0");
        assert_eq!(value_text(f64::NEG_INFINITY, Some("ms")), "0 ms");
        assert_eq!(share_text(f64::NAN, 10.), "");
        assert_eq!(share_text(5., f64::INFINITY), "");
    }
}
