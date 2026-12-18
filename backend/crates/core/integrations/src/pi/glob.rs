#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Unsupported(pub(super) &'static str);

#[derive(Debug, Clone)]
pub(super) struct Glob {
    negate: bool,
    comment: bool,
    alternatives: Vec<Vec<Segment>>,
}

#[derive(Debug, Clone, PartialEq)]
enum Segment {
    GlobStar,
    Tokens(Vec<Token>),
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Literal(char),
    Any,
    One,
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

impl Glob {
    pub(super) fn new(pattern: &str) -> Result<Glob, Unsupported> {
        if pattern.starts_with('#') {
            return Ok(Glob {
                negate: false,
                comment: true,
                alternatives: Vec::new(),
            });
        }
        let bangs = pattern.chars().take_while(|c| *c == '!').count();
        let body = pattern[bangs..].to_lowercase();
        let alternatives = expand_braces(&body)?
            .iter()
            .map(|alternative| segments(alternative))
            .collect::<Result<_, _>>()?;
        Ok(Glob {
            negate: bangs % 2 == 1,
            comment: false,
            alternatives,
        })
    }

    pub(super) fn matches(&self, text: &str) -> bool {
        if self.comment {
            return false;
        }
        let text = text.to_lowercase();
        let parts: Vec<&str> = text.split('/').filter(|part| !part.is_empty()).collect();
        let hit = self
            .alternatives
            .iter()
            .any(|segments| match_segments(segments, &parts));
        hit != self.negate
    }
}

fn expand_braces(pattern: &str) -> Result<Vec<String>, Unsupported> {
    let chars: Vec<char> = pattern.chars().collect();
    let mut start = 0;
    while let Some(open) = find_unescaped(&chars, start, '{') {
        let Some(close) = matching_brace(&chars, open) else {
            break;
        };
        let inner: String = chars[open + 1..close].iter().collect();
        let items = split_top_level(&chars[open + 1..close]);
        if items.len() < 2 {
            if inner.contains("..") {
                return Err(Unsupported("brace sequence"));
            }
            start = open + 1;
            continue;
        }
        let pre: String = chars[..open].iter().collect();
        let post: String = chars[close + 1..].iter().collect();
        let mut out = Vec::new();
        for item in items {
            out.extend(expand_braces(&format!("{pre}{item}{post}"))?);
        }
        return Ok(out);
    }
    Ok(vec![pattern.to_owned()])
}

fn find_unescaped(chars: &[char], from: usize, wanted: char) -> Option<usize> {
    let mut i = from;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 2,
            c if c == wanted => return Some(i),
            _ => i += 1,
        }
    }
    None
}

fn matching_brace(chars: &[char], open: usize) -> Option<usize> {
    let mut depth = 0;
    let mut i = open;
    while i < chars.len() {
        match chars[i] {
            '\\' => i += 1,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn split_top_level(chars: &[char]) -> Vec<String> {
    let mut items = vec![String::new()];
    let mut depth = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' => {
                let last = items.last_mut().expect("one item");
                last.push(c);
                if let Some(next) = chars.get(i + 1) {
                    last.push(*next);
                }
                i += 2;
                continue;
            }
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                items.push(String::new());
                i += 1;
                continue;
            }
            _ => {}
        }
        items.last_mut().expect("one item").push(c);
        i += 1;
    }
    items
}

fn segments(pattern: &str) -> Result<Vec<Segment>, Unsupported> {
    pattern
        .split('/')
        .filter(|part| !part.is_empty())
        .map(|part| {
            if part == "**" {
                Ok(Segment::GlobStar)
            } else {
                tokens(part).map(Segment::Tokens)
            }
        })
        .collect()
}

fn tokens(part: &str) -> Result<Vec<Token>, Unsupported> {
    let chars: Vec<char> = part.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if matches!(c, '?' | '*' | '+' | '@' | '!') && chars.get(i + 1) == Some(&'(') {
            return Err(Unsupported("extglob"));
        }
        match c {
            '\\' => {
                out.push(Token::Literal(chars.get(i + 1).copied().unwrap_or('\\')));
                i += 2;
            }
            '*' => {
                if out.last() != Some(&Token::Any) {
                    out.push(Token::Any);
                }
                i += 1;
            }
            '?' => {
                out.push(Token::One);
                i += 1;
            }
            '[' => match class(&chars, i)? {
                Some((token, next)) => {
                    out.push(token);
                    i = next;
                }
                None => {
                    out.push(Token::Literal('['));
                    i += 1;
                }
            },
            _ => {
                out.push(Token::Literal(c));
                i += 1;
            }
        }
    }
    Ok(out)
}

fn class(chars: &[char], open: usize) -> Result<Option<(Token, usize)>, Unsupported> {
    let mut i = open + 1;
    let negated = matches!(chars.get(i), Some('!' | '^'));
    if negated {
        i += 1;
    }
    let mut members = Vec::new();
    let first = i;
    while i < chars.len() {
        let c = chars[i];
        if c == ']' && i > first {
            let mut ranges = Vec::new();
            let mut m = 0;
            while m < members.len() {
                if members.get(m + 1) == Some(&'-') && m + 2 < members.len() {
                    ranges.push((members[m], members[m + 2]));
                    m += 3;
                } else {
                    ranges.push((members[m], members[m]));
                    m += 1;
                }
            }
            return Ok(Some((Token::Class { negated, ranges }, i + 1)));
        }
        if c == '[' && chars.get(i + 1) == Some(&':') {
            return Err(Unsupported("POSIX class"));
        }
        if c == '\\' && i + 1 < chars.len() {
            members.push(chars[i + 1]);
            i += 2;
            continue;
        }
        members.push(c);
        i += 1;
    }
    Ok(None)
}

fn match_segments(pattern: &[Segment], parts: &[&str]) -> bool {
    match pattern.split_first() {
        None => parts.is_empty(),
        Some((Segment::GlobStar, rest)) => {
            let least = usize::from(rest.is_empty());
            (least..=parts.len()).any(|taken| {
                parts[..taken].iter().all(|part| !part.starts_with('.'))
                    && match_segments(rest, &parts[taken..])
            })
        }
        Some((Segment::Tokens(tokens), rest)) => match parts.split_first() {
            Some((part, others)) => match_part(tokens, part) && match_segments(rest, others),
            None => false,
        },
    }
}

fn match_part(tokens: &[Token], part: &str) -> bool {
    let chars: Vec<char> = part.chars().collect();
    if chars.first() == Some(&'.') && tokens.first() != Some(&Token::Literal('.')) {
        return false;
    }
    match_from(tokens, &chars)
}

fn match_from(tokens: &[Token], chars: &[char]) -> bool {
    match tokens.split_first() {
        None => chars.is_empty(),
        Some((Token::Any, rest)) => (0..=chars.len()).any(|skip| match_from(rest, &chars[skip..])),
        Some((token, rest)) => match chars.split_first() {
            Some((c, others)) => one_matches(token, *c) && match_from(rest, others),
            None => false,
        },
    }
}

fn one_matches(token: &Token, c: char) -> bool {
    match token {
        Token::Literal(literal) => *literal == c,
        Token::One => true,
        Token::Class { negated, ranges } => {
            ranges.iter().any(|(low, high)| (*low..=*high).contains(&c)) != *negated
        }
        Token::Any => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hits(pattern: &str, text: &str) -> bool {
        Glob::new(pattern).expect("supported").matches(text)
    }

    #[test]
    fn globs_match_as_minimatch_does() {
        for (pattern, text, expected) in [
            ("a/**", "a", false),
            ("a/**", "a/b/c", true),
            ("openrouter/*", "openrouter/openai/gpt-5", false),
            ("openrouter/**", "openrouter/openai/gpt-5", true),
            ("*gpt*", "openai/gpt-5", false),
            ("*", "gpt", true),
            ("*", ".hidden", false),
            ("a/*", "a/.x", false),
            ("**", "a/.b", false),
            ("{x,y}*", "yz", true),
            ("{x,{y,z}}1", "z1", true),
            ("{x}1", "{x}1", true),
            ("!a*", "b", true),
            ("!a*", "ab", false),
            ("!!a*", "ab", true),
            ("#a*", "#ab", false),
            ("[a-c]x", "Bx", true),
            ("[!a]x", "bx", true),
            ("[^a]x", "ax", false),
            ("[]a]x", "]x", true),
            ("[ax", "[ax", true),
            ("a\\*", "a*", true),
            ("a\\*", "ab", false),
            ("**/gpt*", "x/y/gpt-5", true),
            ("**/gpt*", "gpt-5", true),
            ("**gpt*", "x/gpt", false),
            ("a**", "a/b", false),
            ("a/**/b", "a/b", true),
            ("OPENAI/*", "openai/GPT", true),
            ("?pt", "gpt", true),
            ("?", "", false),
            ("a//b", "a/b", true),
            ("openai-codex/gpt-6*", "openai-codex/gpt-6-luna", true),
        ] {
            assert_eq!(hits(pattern, text), expected, "{pattern} on {text}");
        }
    }

    #[test]
    fn unsupported_features_are_refused() {
        for (pattern, feature) in [
            ("*(a|b)", "extglob"),
            ("@(a|b)c", "extglob"),
            ("[[:alpha:]]x", "POSIX class"),
            ("{1..3}*", "brace sequence"),
        ] {
            assert_eq!(
                Glob::new(pattern).map(|_| ()),
                Err(Unsupported(feature)),
                "{pattern}"
            );
        }
    }
}
