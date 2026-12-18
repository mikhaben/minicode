use std::ops::Range;

use unicode_normalization::UnicodeNormalization;

pub fn expand_regex_replacement(template: &str, captures: &[Option<&str>]) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(dollar) = rest.find('$') {
        out.push_str(&rest[..dollar]);
        let after = &rest[dollar + 1..];
        if let Some(stripped) = after.strip_prefix('$') {
            out.push('$');
            rest = stripped;
        } else if let Some(stripped) = after.strip_prefix('&') {
            out.push_str(captures[0].unwrap_or(""));
            rest = stripped;
        } else {
            let digits = after.bytes().take_while(u8::is_ascii_digit).count();
            let mut used = 0;
            for len in (1..=digits).rev() {
                if let Ok(group) = after[..len].parse::<usize>()
                    && group > 0
                    && group < captures.len()
                {
                    out.push_str(captures[group].unwrap_or("undefined"));
                    used = len;
                    break;
                }
            }
            if used == 0 {
                out.push('$');
            }
            rest = &after[used..];
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiteralMatch {
    pub range: Range<usize>,
    pub precise: bool,
}

struct PartialMatch {
    from: usize,
    index: usize,
    precise: bool,
}

fn normalized(text: &str, fold: bool) -> String {
    let text = text.nfkd().collect::<String>();
    if fold { text.to_lowercase() } else { text }
}

pub fn literal_matches(
    text: &str,
    query: &str,
    fold: bool,
    cap: Option<usize>,
    test: impl Fn(&Range<usize>) -> bool,
) -> (Vec<LiteralMatch>, bool) {
    let needle = normalized(query, fold).chars().collect::<Vec<_>>();
    if needle.is_empty() {
        return (Vec::new(), false);
    }
    let mut matches = Vec::new();
    let mut partials = Vec::<PartialMatch>::new();
    let mut fragment = String::new();
    let mut units = Vec::new();
    for (start, original) in text.char_indices() {
        let end = start + original.len_utf8();
        units.clear();
        if original.is_ascii() {
            units.push(if fold {
                original.to_ascii_lowercase()
            } else {
                original
            });
        } else {
            fragment.clear();
            unicode_normalization::char::decompose_compatible(original, |ch| fragment.push(ch));
            if fold {
                units.extend(fragment.to_lowercase().chars());
            } else {
                units.extend(fragment.chars());
            }
        }
        for (at, unit) in units.iter().enumerate() {
            let mut matched = None;
            partials.retain_mut(|partial| {
                if needle[partial.index] != *unit {
                    return false;
                }
                if partial.index + 1 == needle.len() {
                    matched = Some(LiteralMatch {
                        range: partial.from..end,
                        precise: partial.precise && at + 1 == units.len(),
                    });
                    false
                } else {
                    partial.index += 1;
                    true
                }
            });
            if needle[0] == *unit {
                if needle.len() == 1 {
                    matched = Some(LiteralMatch {
                        range: start..end,
                        precise: at == 0 && units.len() == 1,
                    });
                } else {
                    partials.push(PartialMatch {
                        from: start,
                        index: 1,
                        precise: at == 0,
                    });
                }
            }
            if let Some(matched) = matched.filter(|matched| test(&matched.range)) {
                matches.push(matched);
                if cap.is_some_and(|cap| matches.len() >= cap) {
                    return (matches, true);
                }
                partials.clear();
                break;
            }
        }
    }
    (matches, false)
}
