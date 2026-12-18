pub const EXCERPT_LINES: usize = 4;
pub const EXCERPT_CHARS: usize = 360;
pub const GLANCE_FILES: usize = 6;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub text: String,
    pub images: usize,
    pub truncated: bool,
}

fn find_ci(haystack: &str, needle: &str, from: usize) -> Option<usize> {
    haystack[from..]
        .to_ascii_lowercase()
        .find(&needle.to_ascii_lowercase())
        .map(|at| at + from)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Unclosed {
    Keep,
    CutToEnd,
}

fn cut_between(
    text: &str,
    open: &str,
    close: &str,
    case_insensitive: bool,
    unclosed: Unclosed,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    loop {
        let start = if case_insensitive {
            find_ci(text, open, at)
        } else {
            text[at..].find(open).map(|found| found + at)
        };
        let Some(start) = start else {
            out.push_str(&text[at..]);
            return out;
        };
        out.push_str(&text[at..start]);
        let after = start + open.len();
        let end = if case_insensitive {
            find_ci(text, close, after)
        } else {
            text[after..].find(close).map(|found| found + after)
        };
        match (end, unclosed) {
            (Some(end), _) => at = end + close.len(),
            (None, Unclosed::Keep) => {
                out.push_str(&text[start..]);
                return out;
            }
            (None, Unclosed::CutToEnd) => return out,
        }
    }
}

fn cut_fences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    loop {
        let next = ["```", "~~~"]
            .iter()
            .filter_map(|fence| text[at..].find(fence).map(|found| (found + at, *fence)))
            .min_by_key(|(found, _)| *found);
        let Some((start, fence)) = next else {
            out.push_str(&text[at..]);
            return out;
        };
        out.push_str(&text[at..start]);
        let after = start + fence.len();
        match text[after..].find(fence) {
            Some(end) => at = after + end + fence.len(),
            None => return out,
        }
    }
}

fn markdown_image_at(text: &str, at: usize) -> Option<usize> {
    let rest = text[at..].strip_prefix("![")?;
    let close = rest.find(']')?;
    let rest = &rest[close + 1..];
    let inner = rest.strip_prefix('(')?;
    let end = inner.find(')')?;
    Some(at + 2 + close + 1 + 1 + end + 1)
}

fn cut_images(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut count = 0;
    let mut at = 0;
    while let Some(found) = text[at..].find("![") {
        let start = at + found;
        match markdown_image_at(text, start) {
            Some(end) => {
                out.push_str(&text[at..start]);
                count += 1;
                at = end;
            }
            None => {
                out.push_str(&text[at..start + 2]);
                at = start + 2;
            }
        }
    }
    out.push_str(&text[at..]);
    (out, count)
}

fn cut_tags(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = text[at..].find('<') {
        let start = at + found;
        match text[start + 1..].find('>') {
            Some(len) if len > 0 => {
                out.push_str(&text[at..start]);
                at = start + 1 + len + 1;
            }
            _ => {
                out.push_str(&text[at..=start]);
                at = start + 1;
            }
        }
    }
    out.push_str(&text[at..]);
    out
}

fn unlink(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = text[at..].find('[') {
        let start = at + found;
        let link = text[start + 1..].find(']').and_then(|close| {
            let label_end = start + 1 + close;
            let inner = text[label_end + 1..].strip_prefix('(')?;
            let end = inner.find(')')?;
            Some((label_end, label_end + 1 + 1 + end + 1))
        });
        match link {
            Some((label_end, end)) => {
                out.push_str(&text[at..start]);
                out.push_str(&text[start + 1..label_end]);
                at = end;
            }
            None => {
                out.push_str(&text[at..=start]);
                at = start + 1;
            }
        }
    }
    out.push_str(&text[at..]);
    out
}

fn strip_marker(line: &str) -> &str {
    let indent = line.len() - line.trim_start_matches(' ').len();
    if indent > 3 {
        return line;
    }
    let rest = &line[indent..];
    let hashes = rest.bytes().take_while(|byte| *byte == b'#').count();
    if (1..=6).contains(&hashes) {
        let after = &rest[hashes..];
        let spaces = after.len() - after.trim_start().len();
        if spaces > 0 {
            return &after[spaces..];
        }
    }
    if let Some(after) = rest.strip_prefix('>') {
        return after.strip_prefix(' ').unwrap_or(after);
    }
    if let Some(bullet) = rest.chars().next().filter(|c| matches!(c, '-' | '*' | '+')) {
        let after = &rest[bullet.len_utf8()..];
        let spaces = after.len() - after.trim_start().len();
        if spaces > 0 {
            let item = &after[spaces..];
            if let Some(task) = item
                .strip_prefix("[ ]")
                .or_else(|| item.strip_prefix("[x]"))
                .or_else(|| item.strip_prefix("[X]"))
            {
                let gap = task.len() - task.trim_start().len();
                if gap > 0 {
                    return &task[gap..];
                }
            }
            return item;
        }
    }
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0
        && let Some(after) = rest[digits..]
            .strip_prefix('.')
            .or_else(|| rest[digits..].strip_prefix(')'))
    {
        let spaces = after.len() - after.trim_start().len();
        if spaces > 0 {
            return &after[spaces..];
        }
    }
    line
}

fn is_rule(line: &str) -> bool {
    let marks = line
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<Vec<_>>();
    marks.len() >= 3
        && marks.first().is_some_and(|first| {
            matches!(first, '-' | '*' | '_') && marks.iter().all(|c| c == first)
        })
}

fn is_table_row(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.len() >= 2 && trimmed.starts_with('|') && trimmed.ends_with('|')
}

fn clean(line: &str) -> String {
    let line = strip_marker(line)
        .replace("**", "")
        .replace("__", "")
        .replace("~~", "")
        .replace('`', "");
    if is_rule(&line) || is_table_row(&line) {
        return String::new();
    }
    line.trim().to_owned()
}

pub fn description_excerpt(body: &str) -> Excerpt {
    let lower = body.to_ascii_lowercase();
    let images = cut_images(body).1 + count_tag(&lower, "<img") + count_tag(&lower, "<video");
    let has_blocks = body.lines().any(|line| {
        let trimmed = line.trim_start();
        trimmed.starts_with("```")
            || trimmed.starts_with("~~~")
            || (trimmed.starts_with('|') && trimmed[1..].contains('|'))
    }) || lower.contains("<details");
    let text = cut_between(body, "<!--", "-->", false, Unclosed::Keep);
    let text = cut_fences(&text);
    let text = cut_between(&text, "<details", "</details>", true, Unclosed::CutToEnd);
    let (text, _) = cut_images(&text);
    let text = unlink(&cut_tags(&text));
    let lines = text
        .split('\n')
        .map(clean)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>();
    let mut excerpt = lines
        .iter()
        .take(EXCERPT_LINES)
        .cloned()
        .collect::<Vec<_>>()
        .join("\n");
    let clipped = excerpt.encode_utf16().count() > EXCERPT_CHARS;
    if clipped {
        let cut = excerpt
            .char_indices()
            .scan(0, |units, (index, c)| {
                *units += c.len_utf16();
                Some((index, *units))
            })
            .find(|(_, units)| *units > EXCERPT_CHARS)
            .map_or(excerpt.len(), |(index, _)| index);
        excerpt = format!("{}…", excerpt[..cut].trim_end());
    }
    Excerpt {
        text: excerpt,
        images,
        truncated: clipped || lines.len() > EXCERPT_LINES || images > 0 || has_blocks,
    }
}

fn count_tag(lower: &str, tag: &str) -> usize {
    lower
        .match_indices(tag)
        .filter(|(at, _)| {
            lower[at + tag.len()..]
                .chars()
                .next()
                .is_none_or(|next| !(next.is_alphanumeric() || next == '_'))
        })
        .count()
}

pub fn churn_bar(additions: u64, deletions: u64, max_churn: u64) -> (f32, f32) {
    let churn = additions + deletions;
    let max = max_churn.max(1) as f64;
    let width = ((churn as f64 / max) * 48.).round().max(8.);
    let added = if churn > 0 {
        additions as f64 / churn as f64 * width
    } else {
        0.
    };
    (width as f32, added as f32)
}

pub fn split_path(path: &str) -> (&str, &str) {
    match path.rfind('/') {
        Some(slash) => (&path[..=slash], &path[slash + 1..]),
        None => ("", path),
    }
}

#[cfg(test)]
mod tests;
