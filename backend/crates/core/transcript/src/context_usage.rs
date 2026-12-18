use minicode_protocol::sessions::ContextUsage;

pub(crate) fn merge_context_usage(
    previous: Option<&ContextUsage>,
    used: Option<u64>,
    window: Option<u64>,
) -> ContextUsage {
    ContextUsage {
        used: used.or(previous.map(|usage| usage.used)).unwrap_or(0),
        window: window
            .or(previous.and_then(|usage| usage.window))
            .filter(|window| *window > 0),
    }
}

pub fn drop_context_window(usage: Option<&ContextUsage>) -> Option<ContextUsage> {
    usage.map(|usage| ContextUsage {
        used: usage.used,
        window: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(used: u64, window: Option<u64>) -> ContextUsage {
        ContextUsage { used, window }
    }

    #[test]
    fn drops_back_down_after_the_harness_compacts() {
        let full = merge_context_usage(None, Some(190_000), Some(200_000));
        assert_eq!(
            merge_context_usage(Some(&full), Some(40_000), None),
            usage(40_000, Some(200_000))
        );
    }

    #[test]
    fn a_zero_window_is_no_window() {
        let known = usage(10_000, Some(200_000));
        assert_eq!(
            merge_context_usage(Some(&known), None, Some(0)),
            usage(10_000, None)
        );
    }

    #[test]
    fn keeps_the_level_but_forgets_the_model_specific_window() {
        assert_eq!(
            drop_context_window(Some(&usage(30_000, Some(1_000_000)))),
            Some(usage(30_000, None))
        );
    }
}
