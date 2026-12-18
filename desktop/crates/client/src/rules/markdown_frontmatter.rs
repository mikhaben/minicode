#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkdownDocumentParts<'a> {
    pub metadata: Option<String>,
    pub body: &'a str,
}

fn line_end(text: &str) -> Option<usize> {
    if let Some(rest) = text.strip_prefix("\r\n") {
        return Some(text.len() - rest.len());
    }
    text.strip_prefix('\n').map(|rest| text.len() - rest.len())
}

fn fence_line(line: &str, marks: &[&str]) -> Option<usize> {
    let mark = marks.iter().find(|mark| line.starts_with(**mark))?;
    let after = &line[mark.len()..];
    let blanks = after.len() - after.trim_start_matches([' ', '\t']).len();
    let rest = &after[blanks..];
    let end = if rest.is_empty() { 0 } else { line_end(rest)? };
    Some(mark.len() + blanks + end)
}

pub fn split_markdown_frontmatter(text: &str) -> MarkdownDocumentParts<'_> {
    let plain = MarkdownDocumentParts {
        metadata: None,
        body: text,
    };
    let start = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bom = text.len() - start.len();
    let Some(opening) = fence_line(start, &["---"]).filter(|length| *length > 3) else {
        return plain;
    };
    let remaining = &start[opening..];
    let mut at = 0;
    loop {
        let line = &remaining[at..];
        if let Some(length) = fence_line(line, &["---", "..."]) {
            let metadata = &remaining[..at];
            let metadata = metadata
                .strip_suffix("\r\n")
                .or_else(|| metadata.strip_suffix('\n'))
                .unwrap_or(metadata);
            return MarkdownDocumentParts {
                metadata: Some(metadata.to_owned()),
                body: &text[bom + opening + at + length..],
            };
        }
        match line.find('\n') {
            Some(next) => at += next + 1,
            None => return plain,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(text: &str) -> (Option<&str>, &str) {
        let parts = split_markdown_frontmatter(text);
        let metadata = parts
            .metadata
            .map(|metadata| &*Box::leak(metadata.into_boxed_str()));
        (metadata, parts.body)
    }

    #[test]
    fn a_closed_header_becomes_metadata_and_the_rest_the_body() {
        assert_eq!(
            split("---\ntitle: A\ntags: [b]\n---\n# Heading\n"),
            (Some("title: A\ntags: [b]"), "# Heading\n")
        );
        assert_eq!(
            split("\u{feff}---  \r\nx: 1\r\n...\r\nbody"),
            (Some("x: 1"), "body")
        );
        assert_eq!(split("---\n---\nbody"), (Some(""), "body"));
        assert_eq!(split("---\nx: 1\n---"), (Some("x: 1"), ""));
    }

    #[test]
    fn an_unfinished_or_misplaced_header_stays_document_text() {
        assert_eq!(split("---\nx: 1\nbody"), (None, "---\nx: 1\nbody"));
        assert_eq!(
            split("# Title\n---\nx\n---\n"),
            (None, "# Title\n---\nx\n---\n")
        );
        assert_eq!(split("----\nx\n---\n"), (None, "----\nx\n---\n"));
        assert_eq!(split("---"), (None, "---"));
    }
}
