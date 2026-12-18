pub const PLACEHOLDER_SLUG: &str = "untitled";

pub fn is_placeholder_slug(slug: &str) -> bool {
    match slug.strip_prefix(PLACEHOLDER_SLUG) {
        Some("") => true,
        Some(rest) => rest
            .strip_prefix('-')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())),
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_untitled_and_its_numbered_forms_are_placeholders() {
        for slug in ["untitled", "untitled-2", "untitled-1000"] {
            assert!(is_placeholder_slug(slug), "{slug}");
        }
        for slug in [
            "untitled-",
            "untitled-x",
            "untitledness",
            "untitled-2b",
            "notes",
        ] {
            assert!(!is_placeholder_slug(slug), "{slug}");
        }
    }
}
