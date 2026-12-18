use std::fmt;

pub const OBJECTIVES_COUNT: usize = 20;

pub const OBJECTIVES_CHARS: usize = 8_000;

pub fn normalize_objective(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .trim()
        .to_owned()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ObjectivesLimit {
    pub name: &'static str,
    pub max: usize,
    pub asked: usize,
}

impl fmt::Display for ObjectivesLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}={}, asked for {}", self.name, self.max, self.asked)
    }
}

pub fn objectives_limit(texts: &[&str]) -> Option<ObjectivesLimit> {
    let chars = texts.iter().map(|text| text.chars().count()).sum();
    [
        ("objectives_count", OBJECTIVES_COUNT, texts.len()),
        ("objectives_chars", OBJECTIVES_CHARS, chars),
    ]
    .into_iter()
    .find(|(_, max, asked)| asked > max)
    .map(|(name, max, asked)| ObjectivesLimit { name, max, asked })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_ends_and_edges_are_normalized() {
        assert_eq!(
            normalize_objective("\u{a0} Ship it\r\nthen\rtest \n"),
            "Ship it\nthen\ntest"
        );
    }

    #[test]
    fn the_count_then_the_characters_are_limited() {
        let at_count = vec!["a"; OBJECTIVES_COUNT];
        assert_eq!(objectives_limit(&at_count), None);
        let over_count = vec!["a"; OBJECTIVES_COUNT + 1];
        assert_eq!(
            objectives_limit(&over_count)
                .map(|limit| limit.to_string())
                .as_deref(),
            Some("objectives_count=20, asked for 21")
        );
        let long = "é".repeat(OBJECTIVES_CHARS);
        assert_eq!(objectives_limit(&[&long]), None);
        let longer = format!("{long}x");
        assert_eq!(
            objectives_limit(&[&longer])
                .map(|limit| limit.to_string())
                .as_deref(),
            Some("objectives_chars=8000, asked for 8001")
        );
    }
}
