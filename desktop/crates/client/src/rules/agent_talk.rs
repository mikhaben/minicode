use minicode_protocol::sessions::{AgentMessage, AgentMessageKind, AgentMessageStatus};

const DONE_STATUS: &str = "done";
const STATUS_LABEL: &str = "status";
const EFFORTS: [&str; 7] = ["minimal", "low", "medium", "high", "xhigh", "max", "ultra"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TalkTone {
    Message,
    Done,
    Stopped,
    Failed,
}

pub fn talk_tone(message: &AgentMessage) -> TalkTone {
    if message.kind != AgentMessageKind::Outcome {
        return TalkTone::Message;
    }
    match message.status {
        Some(AgentMessageStatus::Settled) => TalkTone::Done,
        Some(AgentMessageStatus::Failed) => TalkTone::Failed,
        Some(AgentMessageStatus::Stopped | AgentMessageStatus::Interrupted) => TalkTone::Stopped,
        _ => TalkTone::Message,
    }
}

fn after_word<'a>(text: &'a str, word: &str) -> Option<&'a str> {
    text.get(..word.len())
        .filter(|start| start.eq_ignore_ascii_case(word))
        .map(|_| &text[word.len()..])
}

pub fn without_done_status(body: &str) -> &str {
    let text = body.trim();
    let emphasis = |c: char| matches!(c, '*' | '`' | ' ' | '\t');
    let rest = text.trim_start_matches(|c| c == '#' || emphasis(c));
    let after = after_word(rest, STATUS_LABEL)
        .and_then(|rest| rest.trim_start_matches(emphasis).strip_prefix(':'))
        .and_then(|rest| after_word(rest.trim_start_matches(emphasis), DONE_STATUS))
        .map(|rest| rest.trim_start_matches(emphasis));
    match after {
        Some(rest) if rest.is_empty() || rest.starts_with(['.', '\n', '\r']) => rest
            .strip_prefix('.')
            .unwrap_or(rest)
            .trim_start_matches(emphasis)
            .trim_start(),
        _ => text,
    }
}

fn without_marker(line: &str) -> &str {
    let mut line = line.trim();
    loop {
        let next = line.trim_start_matches(['#', '>']).trim_start();
        let next = ["- ", "* ", "+ ", "[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|marker| next.strip_prefix(marker))
            .unwrap_or(next)
            .trim_start();
        if next == line {
            return line;
        }
        line = next;
    }
}

fn without_links(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let label = &rest[open + 1..];
        let link = label.find("](").and_then(|close| {
            let end = label[close + 2..].find(')')?;
            (!label[..close].contains('[')).then_some((close, close + 2 + end + 1))
        });
        match link {
            Some((close, end)) => {
                out.push_str(&rest[..open]);
                out.push_str(&label[..close]);
                rest = &label[end..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = label;
            }
        }
    }
    out.push_str(rest);
    out
}

fn plain_line(line: &str) -> String {
    without_links(without_marker(line))
        .replace("**", "")
        .replace('`', "")
        .trim()
        .to_owned()
}

fn is_rule(line: &str) -> bool {
    line.chars()
        .all(|c| matches!(c, '-' | '*' | '_' | '=' | ' ' | '|' | ':'))
}

pub fn talk_preview(body: &str) -> String {
    let mut fenced = false;
    for line in body.lines() {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || is_rule(line) || line.starts_with('|') {
            continue;
        }
        let plain = plain_line(line);
        if !plain.is_empty() {
            return plain;
        }
    }
    body.lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with("```") && !line.starts_with("~~~"))
        .unwrap_or_default()
        .to_owned()
}

pub fn has_more_lines(body: &str) -> bool {
    body.lines()
        .filter(|line| !line.trim().is_empty())
        .nth(1)
        .is_some()
}

pub fn without_model_suffix(title: &str) -> &str {
    let Some((name, suffix)) = title
        .strip_suffix(')')
        .and_then(|title| title.rsplit_once(" ("))
    else {
        return title;
    };
    let named_model = suffix.rsplit_once(' ').is_some_and(|(_, effort)| {
        EFFORTS
            .iter()
            .any(|known| known.eq_ignore_ascii_case(effort))
    });
    if named_model && !name.trim().is_empty() {
        name.trim_end()
    } else {
        title
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_plain_done_status_leaves_the_body() {
        for (body, left) in [
            (
                "Status: DONE.\nAll nine moves are in.",
                "All nine moves are in.",
            ),
            ("**Status:** DONE\n\nMerged.", "Merged."),
            ("## Status: `DONE`\nMerged.", "Merged."),
            ("Status: DONE. Merged.", "Merged."),
            ("status: done", ""),
        ] {
            assert_eq!(without_done_status(body), left, "{body:?}");
        }
        for kept in [
            "Status: BLOCKED\nNo disk space.",
            "Status: DONE_WITH_CONCERNS\nOne test is flaky.",
            "Status: DONE with concerns. One test is flaky.",
            "Status: DONE, but nothing is committed.",
            "The status is done.",
            "Статус: готово",
        ] {
            assert_eq!(without_done_status(kept), kept);
        }
    }

    #[test]
    fn the_preview_is_the_first_line_a_person_would_read() {
        for (body, line) in [
            (
                "\n\nLetters are committed.\nMore.",
                "Letters are committed.",
            ),
            ("## **Summary** of `walk`\ntext", "Summary of walk"),
            (
                "---\n- [x] See [the plan](docs/plan.md) first",
                "See the plan first",
            ),
            ("| a | b |\n|---|---|\n\nBoth pass.", "Both pass."),
            ("```rust\nfn main() {}\n```\nIt compiles.", "It compiles."),
            ("```\ncargo test\n```", "cargo test"),
            ("Use items[0] and [a](b", "Use items[0] and [a](b"),
            ("Keep snake_case * 2", "Keep snake_case * 2"),
            ("", ""),
        ] {
            assert_eq!(talk_preview(body), line, "{body:?}");
        }
        assert!(!has_more_lines("One line.\n\n"));
        assert!(has_more_lines("One line.\n\nTwo."));
    }

    #[test]
    fn a_sender_name_drops_only_its_model_and_effort() {
        for (title, name) in [
            ("More magic pets (Opus High)", "More magic pets"),
            ("Review (GPT 5.6 xhigh)", "Review"),
            ("Fix parser (second pass)", "Fix parser (second pass)"),
            ("Fix parser (high)", "Fix parser (high)"),
            ("(Opus High)", "(Opus High)"),
        ] {
            assert_eq!(without_model_suffix(title), name);
        }
    }

    #[test]
    fn only_an_outcome_carries_a_finished_tone() {
        let message = |kind: &str, status: Option<&str>| {
            serde_json::from_value(serde_json::json!({
                "version": 1, "kind": kind, "status": status, "from": "a", "to": "b", "body": "x"
            }))
            .expect("an agent message")
        };
        for (kind, status, tone) in [
            ("outcome", Some("settled"), TalkTone::Done),
            ("outcome", Some("failed"), TalkTone::Failed),
            ("outcome", Some("interrupted"), TalkTone::Stopped),
            ("attention", Some("question"), TalkTone::Message),
            ("message", None, TalkTone::Message),
        ] {
            assert_eq!(talk_tone(&message(kind, status)), tone, "{kind} {status:?}");
        }
    }
}
