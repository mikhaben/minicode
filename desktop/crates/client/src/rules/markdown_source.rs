use std::ops::Range;

use minicode_kernel::js_space;

pub fn is_atx_heading_line(line: &str) -> bool {
    let spaces = line.chars().take_while(|ch| js_space(*ch)).count();
    if spaces > 3 {
        return false;
    }
    let text = line.trim_start_matches(js_space);
    let hashes = text.bytes().take_while(|byte| *byte == b'#').count();
    (1..=6).contains(&hashes) && text[hashes..].chars().next().is_none_or(js_space)
}

pub fn heading_ranges(text: &str) -> Vec<Range<usize>> {
    let mut offset = 0;
    text.split('\n')
        .filter_map(|line| {
            let count = line.encode_utf16().count();
            let range = is_atx_heading_line(line).then_some(offset..offset + count);
            offset += count + 1;
            range
        })
        .collect()
}

pub fn line_count(text: &str) -> usize {
    text.split('\n').count()
}
