const HIT: &str = "hit your ";
const REACHED: &str = "usage limit reached";
const NAME_MAX_BYTES: usize = 24;

fn hit_limit(text: &str) -> Option<&str> {
    let lower = text.to_ascii_lowercase();
    let from = lower.find(HIT)? + HIT.len();
    let rest = &lower[from..];
    let length = if rest.starts_with("limit") {
        0
    } else {
        rest.find(" limit")?
    };
    let name = &text[from..from + length];
    let named = length <= NAME_MAX_BYTES
        && name
            .chars()
            .all(|char| char.is_alphanumeric() || matches!(char, ' ' | '-'))
        && !name.eq_ignore_ascii_case("rate");
    named.then_some(name)
}

pub fn says_usage_limit(text: &str) -> bool {
    hit_limit(text).is_some() || text.to_ascii_lowercase().contains(REACHED)
}

pub fn usage_limit_name(text: &str) -> Option<&str> {
    hit_limit(text).filter(|name| !name.is_empty() && !name.eq_ignore_ascii_case("usage"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_lines_name_the_window_or_model_that_ran_out() {
        for (line, name) in [
            (
                "You've hit your 5-hour limit · resets 12:30pm",
                Some("5-hour"),
            ),
            (
                "You've hit your weekly limit · resets Nov 11 at 5pm",
                Some("weekly"),
            ),
            (
                "You've hit your Fable limit · resets Dec 10 at 8pm. Switch to another model to continue.",
                Some("Fable"),
            ),
            ("You've hit your limit · resets 3am", None),
            (
                "You\u{2019}ve hit your usage limit. Visit https://chatgpt.com",
                None,
            ),
            ("Usage limit reached", None),
        ] {
            assert!(says_usage_limit(line), "{line}");
            assert_eq!(usage_limit_name(line), name, "{line}");
        }
    }

    #[test]
    fn a_request_rate_limit_is_not_a_usage_limit() {
        for line in [
            "You've hit your rate limit, slow down",
            "You hit your stride. There is no limit",
            "API Error: 429 rate_limit_error",
        ] {
            assert!(!says_usage_limit(line), "{line}");
            assert_eq!(usage_limit_name(line), None, "{line}");
        }
    }
}
