const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const CSI: u8 = b'[';
const OSC: u8 = b']';
const DCS: u8 = b'P';
const QUERY_FINALS: &[u8] = b"nRcpyqu";

pub(crate) fn filter(bytes: &[u8]) -> Vec<u8> {
    let mut kept = Vec::with_capacity(bytes.len());
    let mut from = 0;
    let mut at = 0;
    while let Some(found) = bytes[at..].iter().position(|byte| *byte == ESC) {
        let escape = at + found;
        match scan(bytes, escape) {
            None => break,
            Some(Sequence { end, query: true }) => {
                kept.extend_from_slice(&bytes[from..escape]);
                from = end;
                at = end;
            }
            Some(Sequence { query: false, .. }) => at = escape + 1,
        }
    }
    kept.extend_from_slice(&bytes[from..]);
    kept
}

struct Sequence {
    end: usize,
    query: bool,
}

fn scan(input: &[u8], at: usize) -> Option<Sequence> {
    let kind = *input.get(at + 1)?;
    let pass = Some(Sequence {
        end: at + 1,
        query: false,
    });
    if kind == CSI {
        for end in at + 2..input.len() {
            let byte = input[end];
            if (0x40..=0x7e).contains(&byte) {
                return Some(Sequence {
                    end: end + 1,
                    query: QUERY_FINALS.contains(&byte) && csi_query(&input[at + 2..end], byte),
                });
            }
            if !(0x20..=0x3f).contains(&byte) {
                return pass;
            }
        }
        return None;
    }
    if kind != OSC && kind != DCS {
        return pass;
    }
    for end in at + 2..input.len() {
        let byte = input[end];
        if byte == BEL || byte == ESC {
            if byte == ESC && end + 1 == input.len() {
                return None;
            }
            if byte == ESC && input[end + 1] != b'\\' {
                return pass;
            }
            let content = &input[at + 2..end];
            return Some(Sequence {
                end: end + if byte == BEL { 1 } else { 2 },
                query: if kind == OSC {
                    osc_query(content)
                } else {
                    dcs_query(content)
                },
            });
        }
        if kind == OSC {
            if !(byte.is_ascii_digit() || byte == b';' || byte == b'?') {
                return pass;
            }
        } else if end - at - 2 < 3 {
            let content = &input[at + 2..=end];
            if !dcs_query(content) && !dcs_query_prefix(content) {
                return pass;
            }
        }
    }
    None
}

fn plain(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .all(|byte| byte.is_ascii_digit() || *byte == b';' || *byte == b'?')
}

fn csi_query(body: &[u8], last: u8) -> bool {
    match last {
        b'n' => true,
        b'R' => plain(body),
        b'c' => body
            .iter()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b';' | b'?' | b'>')),
        b'p' | b'y' => body
            .split_last()
            .is_some_and(|(last, rest)| *last == b'$' && plain(rest)),
        b'q' => body.split_first().is_some_and(|(first, rest)| {
            *first == b'>'
                && rest
                    .iter()
                    .all(|byte| byte.is_ascii_digit() || *byte == b';')
        }),
        b'u' => body.first() == Some(&b'?'),
        _ => false,
    }
}

fn osc_query(content: &[u8]) -> bool {
    if let [b'1', b'0'..=b'2', rest @ ..] = content {
        return !rest.is_empty() && rest.chunks(2).all(|pair| pair == b";?");
    }
    let Some(mut rest) = content.strip_prefix(b"4") else {
        return false;
    };
    if rest.is_empty() {
        return false;
    }
    while !rest.is_empty() {
        let Some(after) = rest.strip_prefix(b";") else {
            return false;
        };
        let digits = after
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return false;
        }
        let Some(after) = after[digits..].strip_prefix(b";?") else {
            return false;
        };
        rest = after;
    }
    true
}

fn dcs_query(content: &[u8]) -> bool {
    let rest = content
        .strip_prefix(b"0")
        .or_else(|| content.strip_prefix(b"1"));
    let rest = rest.unwrap_or(content);
    matches!(rest, [b'$' | b'+', b'q' | b'r', ..])
}

fn dcs_query_prefix(content: &[u8]) -> bool {
    let rest = content
        .strip_prefix(b"0")
        .or_else(|| content.strip_prefix(b"1"));
    let rest = rest.unwrap_or(content);
    matches!(rest, [] | [b'$' | b'+'] | [b'$' | b'+', b'q' | b'r'])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn latin1(text: &str) -> Vec<u8> {
        text.chars().map(|c| c as u8).collect()
    }

    #[test]
    fn drops_stored_terminal_queries() {
        let input = [
            "a\x1b[6n",
            "b\x1b[c\x1b[>0c",
            "c\x1b[?2026$p",
            "d\x1b[>q\x1b[?u",
            "e\x1b[?996n",
            "f\x1b]11;?\x07",
            "g\x1b]10;?;?\x1b\\",
            "h\x1b]4;1;?\x07",
            "i\x1bP$qm\x1b\\",
            "j\x1bP+q544e\x1b\\",
            "k",
        ]
        .concat();
        assert_eq!(filter(&latin1(&input)), b"abcdefghijk");
    }

    #[test]
    fn keeps_every_sequence_that_draws_or_sets_state() {
        let kept = latin1(concat!(
            "\x1b[31mred\x1b[0m\x1b[2J\x1b[H\x1b[?1049h\x1b[2 q\x1b[u\x1b[!p\x1b]0;title\x07",
            "\x1b]11;rgb:00/00/00\x07\x1b]7;file://host/tmp\x1b\\\x1b]8;;https://x.y\x1b\\link",
            "\x1b]8;;\x1b\\\x1bP0;1;0q#0\x1b\\\x1b7\x1b8\u{e9}\n"
        ));
        assert_eq!(filter(&kept), kept);
    }

    #[test]
    fn classifies_split_queries_and_keeps_an_unfinished_sequence() {
        assert_eq!(filter(&latin1("x\x1b[")), latin1("x\x1b["));
        let chunks = ["x\x1b[", "6ny\x1b]1", "1;?\x1b", "\\z\x1b]0;t", "itle\x07"];
        let whole = latin1(&chunks.concat());
        assert_eq!(filter(&whole), latin1("xyz\x1b]0;title\x07"));
        assert_eq!(filter(&latin1("a\x1b]11;?\x1b")), latin1("a\x1b]11;?\x1b"));
        assert_eq!(filter(&latin1("a\x1bP$")), latin1("a\x1bP$"));
    }
}
