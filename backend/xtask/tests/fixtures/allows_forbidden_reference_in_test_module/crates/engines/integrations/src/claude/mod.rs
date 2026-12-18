
pub struct ClaudeHarness;

impl ClaudeHarness {
    #[cfg(test)]
    fn other() -> crate::codex::CodexHarness {
        crate::codex::CodexHarness
    }
}

#[cfg(test)]
mod tests {
    use super::super::codex::CodexHarness;

    #[cfg(target_os = "macos")]
    #[test]
    fn reaches_codex() {
        let _ = CodexHarness;
    }
}

#[cfg(test)]
mod support;
