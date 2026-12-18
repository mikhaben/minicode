use super::line_diff::line_diff;
use super::{Budget, Change, Clock, Diff, DiffConfig, Engine};

type Pos = isize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Span {
    from_a: Pos,
    to_a: Pos,
    from_b: Pos,
    to_b: Pos,
}

const fn span(from_a: Pos, to_a: Pos, from_b: Pos, to_b: Pos) -> Span {
    Span {
        from_a,
        to_a,
        from_b,
        to_b,
    }
}

impl Span {
    fn offset(self, off: Pos) -> Self {
        span(
            self.from_a + off,
            self.to_a + off,
            self.from_b + off,
            self.to_b + off,
        )
    }

    fn change(self) -> Change {
        let unsigned = |pos: Pos| usize::try_from(pos).expect("a diff position below zero");
        Change {
            from_a: unsigned(self.from_a),
            to_a: unsigned(self.to_a),
            from_b: unsigned(self.from_b),
            to_b: unsigned(self.to_b),
        }
    }
}

const NO_SCAN_LIMIT: i64 = 1_000_000_000;

fn len(s: &[u16]) -> Pos {
    s.len() as Pos
}

fn code(s: &[u16], at: Pos) -> Option<u16> {
    usize::try_from(at).ok().and_then(|at| s.get(at).copied())
}

fn js_index(s: &[u16], at: Pos) -> usize {
    let at = if at < 0 {
        (len(s) + at).max(0)
    } else {
        at.min(len(s))
    };
    at as usize
}

fn slice(s: &[u16], from: Pos, to: Pos) -> &[u16] {
    let (from, to) = (js_index(s, from), js_index(s, to));
    if from >= to { &[] } else { &s[from..to] }
}

fn index_of(haystack: &[u16], needle: &[u16], from: Pos) -> Pos {
    let from = from.clamp(0, len(haystack)) as usize;
    if needle.is_empty() {
        return from as Pos;
    }
    if needle.len() > haystack.len() {
        return -1;
    }
    (from..=haystack.len() - needle.len())
        .find(|at| haystack[*at..*at + needle.len()] == *needle)
        .map_or(-1, |at| at as Pos)
}

fn is_surrogate1(unit: Option<u16>) -> bool {
    unit.is_some_and(|unit| (0xD800..=0xDBFF).contains(&unit))
}

fn is_surrogate2(unit: Option<u16>) -> bool {
    unit.is_some_and(|unit| (0xDC00..=0xDFFF).contains(&unit))
}

fn valid_index(s: &[u16], at: Pos) -> bool {
    at == 0 || at == len(s) || !is_surrogate1(code(s, at - 1)) || !is_surrogate2(code(s, at))
}

fn chunk_size(len_a: Pos, len_b: Pos) -> Pos {
    let max = len_a.min(len_b);
    let mut size = 1;
    while size < max {
        size <<= 1;
    }
    size
}

fn common_prefix(a: &[u16], from_a: Pos, to_a: Pos, b: &[u16], from_b: Pos, to_b: Pos) -> Pos {
    if from_a == to_a || from_a == to_b || code(a, from_a) != code(b, from_b) {
        return 0;
    }
    let mut chunk = chunk_size(to_a - from_a, to_b - from_b);
    let (mut p_a, mut p_b) = (from_a, from_b);
    loop {
        let (end_a, end_b) = (p_a + chunk, p_b + chunk);
        if end_a > to_a || end_b > to_b || slice(a, p_a, end_a) != slice(b, p_b, end_b) {
            if chunk == 1 {
                return p_a - from_a - Pos::from(!valid_index(a, p_a));
            }
            chunk >>= 1;
        } else if end_a == to_a || end_b == to_b {
            return end_a - from_a;
        } else {
            (p_a, p_b) = (end_a, end_b);
        }
    }
}

fn common_suffix(a: &[u16], from_a: Pos, to_a: Pos, b: &[u16], from_b: Pos, to_b: Pos) -> Pos {
    if from_a == to_a || from_b == to_b || code(a, to_a - 1) != code(b, to_b - 1) {
        return 0;
    }
    let mut chunk = chunk_size(to_a - from_a, to_b - from_b);
    let (mut p_a, mut p_b) = (to_a, to_b);
    loop {
        let (s_a, s_b) = (p_a - chunk, p_b - chunk);
        if s_a < from_a || s_b < from_b || slice(a, s_a, p_a) != slice(b, s_b, p_b) {
            if chunk == 1 {
                return to_a - p_a - Pos::from(!valid_index(a, p_a));
            }
            chunk >>= 1;
        } else if s_a == from_a || s_b == from_b {
            return to_a - s_a;
        } else {
            (p_a, p_b) = (s_a, s_b);
        }
    }
}

type Shared = (Pos, Pos, Pos);

#[expect(
    clippy::too_many_arguments,
    reason = "the match search takes both sequences with their ranges, the size and the divide point"
)]
fn find_match(
    a: &[u16],
    from_a: Pos,
    to_a: Pos,
    b: &[u16],
    from_b: Pos,
    to_b: Pos,
    mut size: Pos,
    divide_to: Pos,
) -> Option<Shared> {
    let range_b = slice(b, from_b, to_b);
    let mut best: Option<Shared> = None;
    loop {
        if best.is_some() || size < divide_to {
            return best;
        }
        let mut start = from_a + size;
        loop {
            if !valid_index(a, start) {
                start += 1;
            }
            let mut end = start + size;
            if !valid_index(a, end) {
                end += if end == start + 1 { 1 } else { -1 };
            }
            if end >= to_a {
                break;
            }
            let seed = slice(a, start, end);
            let mut found = -1;
            loop {
                found = index_of(range_b, seed, found + 1);
                if found == -1 {
                    break;
                }
                let prefix_after = common_prefix(a, end, to_a, b, from_b + found + len(seed), to_b);
                let suffix_before = common_suffix(a, from_a, start, b, from_b, from_b + found);
                let length = len(seed) + prefix_after + suffix_before;
                if best.is_none_or(|best| best.2 < length) {
                    best = Some((
                        start - suffix_before,
                        from_b + found - suffix_before,
                        length,
                    ));
                }
            }
            start = end;
        }
        if divide_to < 0 {
            return best;
        }
        size >>= 1;
    }
}

fn half_match(
    a: &[u16],
    from_a: Pos,
    to_a: Pos,
    b: &[u16],
    from_b: Pos,
    to_b: Pos,
) -> Option<Shared> {
    let (len_a, len_b) = (to_a - from_a, to_b - from_b);
    if len_a < len_b {
        return half_match(b, from_b, to_b, a, from_a, to_a).map(|(b, a, length)| (a, b, length));
    }
    if len_a < 4 || len_b * 2 < len_a {
        return None;
    }
    find_match(a, from_a, to_a, b, from_b, to_b, len_a / 4, -1)
}

#[derive(Default)]
struct Frontier {
    vec: Vec<i64>,
    len: i64,
    start: i64,
    end: i64,
}

impl Frontier {
    fn reset(&mut self, off: i64) {
        self.len = off << 1;
        let needed = (self.len.max(off + 2)) as usize;
        if self.vec.len() < needed {
            self.vec.resize(needed, -1);
        }
        self.vec[..self.len as usize].fill(-1);
        self.vec[(off + 1) as usize] = 0;
        self.start = 0;
        self.end = 0;
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "a frontier step takes the depth, both lengths, the offset, the opposite frontier and the direction"
    )]
    fn advance(
        &mut self,
        depth: i64,
        len_x: i64,
        len_y: i64,
        v_off: i64,
        other: Option<&Frontier>,
        from_back: bool,
        matches: impl Fn(i64, i64) -> bool,
    ) -> Option<(i64, i64)> {
        let mut k = -depth + self.start;
        while k <= depth - self.end {
            let off = (v_off + k) as usize;
            let mut x = if k == -depth || (k != depth && self.vec[off - 1] < self.vec[off + 1]) {
                self.vec[off + 1]
            } else {
                self.vec[off - 1] + 1
            };
            let mut y = x - k;
            while x < len_x && y < len_y && matches(x, y) {
                x += 1;
                y += 1;
            }
            self.vec[off] = x;
            if x > len_x {
                self.end += 2;
            } else if y > len_y {
                self.start += 2;
            } else if let Some(other) = other {
                let off_other = v_off + (len_x - len_y) - k;
                if off_other >= 0 && off_other < self.len && other.vec[off_other as usize] != -1 {
                    let x_other = other.vec[off_other as usize];
                    if !from_back {
                        if x >= len_x - x_other {
                            return Some((x, y));
                        }
                    } else if x_other >= len_x - x {
                        return Some((x_other, v_off + x_other - off_other));
                    }
                }
            }
            k += 2;
        }
        None
    }
}

struct Differ<'c> {
    scan_limit: i64,
    deadline: i64,
    crude: bool,
    clock: &'c dyn Clock,
    frontier1: Frontier,
    frontier2: Frontier,
}

impl Differ<'_> {
    fn timed_out(&self) -> bool {
        self.deadline > 0 && self.clock.now_ms() > self.deadline
    }

    fn find_diff(
        &mut self,
        a: &[u16],
        from_a: Pos,
        to_a: Pos,
        b: &[u16],
        from_b: Pos,
        to_b: Pos,
    ) -> Vec<Span> {
        let prefix = common_prefix(a, from_a, to_a, b, from_b, to_b);
        let suffix = common_suffix(a, from_a + prefix, to_a, b, from_b + prefix, to_b);
        let (from_a, to_a) = (from_a + prefix, to_a - suffix);
        let (from_b, to_b) = (from_b + prefix, to_b - suffix);
        let (len_a, len_b) = (to_a - from_a, to_b - from_b);
        if len_a == 0 || len_b == 0 {
            return vec![span(from_a, to_a, from_b, to_b)];
        }
        if len_a > len_b {
            let found = index_of(slice(a, from_a, to_a), slice(b, from_b, to_b), 0);
            if found > -1 {
                return vec![
                    span(from_a, from_a + found, from_b, from_b),
                    span(from_a + found + len_b, to_a, to_b, to_b),
                ];
            }
        } else if len_b > len_a {
            let found = index_of(slice(b, from_b, to_b), slice(a, from_a, to_a), 0);
            if found > -1 {
                return vec![
                    span(from_a, from_a, from_b, from_b + found),
                    span(to_a, to_a, from_b + found + len_a, to_b),
                ];
            }
        }
        if len_a == 1 || len_b == 1 {
            return vec![span(from_a, to_a, from_b, to_b)];
        }
        if let Some((shared_a, shared_b, shared_len)) = half_match(a, from_a, to_a, b, from_b, to_b)
        {
            let mut out = self.find_diff(a, from_a, shared_a, b, from_b, shared_b);
            out.extend(self.find_diff(
                a,
                shared_a + shared_len,
                to_a,
                b,
                shared_b + shared_len,
                to_b,
            ));
            return out;
        }
        self.find_snake(a, from_a, to_a, b, from_b, to_b)
    }

    fn find_snake(
        &mut self,
        a: &[u16],
        from_a: Pos,
        to_a: Pos,
        b: &[u16],
        from_b: Pos,
        to_b: Pos,
    ) -> Vec<Span> {
        let (len_a, len_b) = (to_a - from_a, to_b - from_b);
        let shorter = len_a.min(len_b) as i64;
        if (self.scan_limit < NO_SCAN_LIMIT && shorter > self.scan_limit * 16) || self.timed_out() {
            if shorter > self.scan_limit * 64 {
                return vec![span(from_a, to_a, from_b, to_b)];
            }
            return self.crude_match(a, from_a, to_a, b, from_b, to_b);
        }
        let off = (len_a + len_b + 1) as i64 / 2;
        self.frontier1.reset(off);
        self.frontier2.reset(off);
        let forward = |x: i64, y: i64| {
            code(a, from_a + x as Pos).is_some_and(|unit| Some(unit) == code(b, from_b + y as Pos))
        };
        let backward = |x: i64, y: i64| {
            code(a, to_a - x as Pos - 1)
                .is_some_and(|unit| Some(unit) == code(b, to_b - y as Pos - 1))
        };
        let odd = (len_a - len_b) % 2 != 0;
        let (len_a, len_b) = (len_a as i64, len_b as i64);
        for depth in 0..off {
            if depth > self.scan_limit || (self.deadline > 0 && depth & 63 == 0 && self.timed_out())
            {
                return self.crude_match(a, from_a, to_a, b, from_b, to_b);
            }
            let Self {
                frontier1,
                frontier2,
                ..
            } = self;
            let done = if odd {
                frontier1
                    .advance(depth, len_a, len_b, off, Some(&*frontier2), false, forward)
                    .or_else(|| frontier2.advance(depth, len_a, len_b, off, None, true, backward))
            } else {
                frontier1
                    .advance(depth, len_a, len_b, off, None, false, forward)
                    .or_else(|| {
                        frontier2.advance(
                            depth,
                            len_a,
                            len_b,
                            off,
                            Some(&*frontier1),
                            true,
                            backward,
                        )
                    })
            };
            if let Some((x, y)) = done {
                return self.bisect(
                    a,
                    from_a,
                    to_a,
                    from_a + x as Pos,
                    b,
                    from_b,
                    to_b,
                    from_b + y as Pos,
                );
            }
        }
        vec![span(from_a, to_a, from_b, to_b)]
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "bisect takes both sequences with their ranges and split points"
    )]
    fn bisect(
        &mut self,
        a: &[u16],
        from_a: Pos,
        to_a: Pos,
        mut split_a: Pos,
        b: &[u16],
        from_b: Pos,
        to_b: Pos,
        mut split_b: Pos,
    ) -> Vec<Span> {
        let mut stop = false;
        if !valid_index(a, split_a) {
            split_a += 1;
            stop |= split_a == to_a;
        }
        if !valid_index(b, split_b) {
            split_b += 1;
            stop |= split_b == to_b;
        }
        if stop {
            return vec![span(from_a, to_a, from_b, to_b)];
        }
        let mut out = self.find_diff(a, from_a, split_a, b, from_b, split_b);
        out.extend(self.find_diff(a, split_a, to_a, b, split_b, to_b));
        out
    }

    fn crude_match(
        &mut self,
        a: &[u16],
        from_a: Pos,
        to_a: Pos,
        b: &[u16],
        from_b: Pos,
        to_b: Pos,
    ) -> Vec<Span> {
        self.crude = true;
        let (len_a, len_b) = (to_a - from_a, to_b - from_b);
        let found = if len_a < len_b {
            find_match(b, from_b, to_b, a, from_a, to_a, len_a / 6, 50)
                .map(|(b, a, length)| (a, b, length))
        } else {
            find_match(a, from_a, to_a, b, from_b, to_b, len_b / 6, 50)
        };
        let Some((shared_a, shared_b, shared_len)) = found else {
            return vec![span(from_a, to_a, from_b, to_b)];
        };
        let mut out = self.find_diff(a, from_a, shared_a, b, from_b, shared_b);
        out.extend(self.find_diff(
            a,
            shared_a + shared_len,
            to_a,
            b,
            shared_b + shared_len,
            to_b,
        ));
        out
    }
}

fn merge_adjacent(changes: &mut Vec<Span>, min_gap: Pos) {
    let mut i = 1;
    while i < changes.len() {
        let (prev, cur) = (changes[i - 1], changes[i]);
        if prev.to_a > cur.from_a - min_gap && prev.to_b > cur.from_b - min_gap {
            changes[i - 1] = span(prev.from_a, cur.to_a, prev.from_b, cur.to_b);
            changes.remove(i);
        } else {
            i += 1;
        }
    }
}

fn normalize(a: &[u16], b: &[u16], mut changes: Vec<Span>) -> Vec<Span> {
    loop {
        merge_adjacent(&mut changes, 1);
        let mut moved = false;
        for i in 0..changes.len() {
            let mut ch = changes[i];
            let pre = common_prefix(a, ch.from_a, ch.to_a, b, ch.from_b, ch.to_b);
            if pre != 0 {
                ch = span(ch.from_a + pre, ch.to_a, ch.from_b + pre, ch.to_b);
                changes[i] = ch;
            }
            let post = common_suffix(a, ch.from_a, ch.to_a, b, ch.from_b, ch.to_b);
            if post != 0 {
                ch = span(ch.from_a, ch.to_a - post, ch.from_b, ch.to_b - post);
                changes[i] = ch;
            }
            let (len_a, len_b) = (ch.to_a - ch.from_a, ch.to_b - ch.from_b);
            if len_a != 0 && len_b != 0 {
                continue;
            }
            let before_len = ch.from_a - if i > 0 { changes[i - 1].to_a } else { 0 };
            let after_len = changes.get(i + 1).map_or(len(a), |next| next.from_a) - ch.to_a;
            if before_len == 0 || after_len == 0 {
                continue;
            }
            let text = if len_a != 0 {
                slice(a, ch.from_a, ch.to_a)
            } else {
                slice(b, ch.from_b, ch.to_b)
            };
            let text_len = len(text);
            if before_len <= text_len
                && slice(a, ch.from_a - before_len, ch.from_a)
                    == slice(text, text_len - before_len, text_len)
            {
                changes[i] = ch.offset(-before_len);
                moved = true;
            } else if after_len <= text_len
                && slice(a, ch.to_a, ch.to_a + after_len) == slice(text, 0, after_len)
            {
                changes[i] = ch.offset(after_len);
                moved = true;
            }
        }
        if !moved {
            return changes;
        }
    }
}

fn ascii_word_char(code: u16) -> bool {
    (49..58).contains(&code) || (65..91).contains(&code) || (97..123).contains(&code)
}

fn is_word_char(c: char) -> bool {
    c.is_alphabetic() || c.is_numeric()
}

fn any_word_char(units: &[u16]) -> bool {
    char::decode_utf16(units.iter().copied()).any(|decoded| decoded.is_ok_and(is_word_char))
}

fn word_char_after(s: &[u16], pos: Pos) -> Pos {
    let Some(next) = code(s, pos) else {
        return 0;
    };
    if next < 192 {
        return Pos::from(ascii_word_char(next));
    }
    if !is_surrogate1(Some(next)) || pos == len(s) - 1 {
        return Pos::from(any_word_char(&[next]));
    }
    if any_word_char(slice(s, pos, pos + 2)) {
        2
    } else {
        0
    }
}

fn word_char_before(s: &[u16], pos: Pos) -> Pos {
    if pos == 0 {
        return 0;
    }
    let Some(prev) = code(s, pos - 1) else {
        return 0;
    };
    if prev < 192 {
        return Pos::from(ascii_word_char(prev));
    }
    if !is_surrogate2(Some(prev)) || pos == 1 {
        return Pos::from(any_word_char(&[prev]));
    }
    if any_word_char(slice(s, pos - 2, pos)) {
        2
    } else {
        0
    }
}

const MAX_SCAN: usize = 8;

fn find_word_boundary_after(s: &[u16], pos: Pos, max: Pos) -> Pos {
    if pos == len(s) || word_char_before(s, pos) == 0 {
        return pos;
    }
    let (mut cur, end) = (pos, pos + max);
    for _ in 0..MAX_SCAN {
        let size = word_char_after(s, cur);
        if size == 0 || cur + size > end {
            return cur;
        }
        cur += size;
    }
    pos
}

fn find_word_boundary_before(s: &[u16], pos: Pos, max: Pos) -> Pos {
    if pos == 0 || word_char_after(s, pos) == 0 {
        return pos;
    }
    let (mut cur, end) = (pos, pos - max);
    for _ in 0..MAX_SCAN {
        let size = word_char_before(s, cur);
        if size == 0 || cur - size < end {
            return cur;
        }
        cur -= size;
    }
    pos
}

const NEWLINE: u16 = b'\n' as u16;

fn find_line_break_before(s: &[u16], mut pos: Pos, stop: Pos) -> Pos {
    while pos != stop {
        if code(s, pos - 1) == Some(NEWLINE) {
            return pos;
        }
        pos -= 1;
    }
    -1
}

fn find_line_break_after(s: &[u16], mut pos: Pos, stop: Pos) -> Pos {
    while pos != stop {
        if code(s, pos) == Some(NEWLINE) {
            return pos;
        }
        pos += 1;
    }
    -1
}

fn make_presentable(mut changes: Vec<Span>, a: &[u16], b: &[u16]) -> Vec<Span> {
    let mut pos_a = 0;
    for i in 0..changes.len() {
        let mut change = changes[i];
        let (len_a, len_b) = (change.to_a - change.from_a, change.to_b - change.from_b);
        if (len_a != 0 && len_b != 0) || len_a > 3 || len_b > 3 {
            let next_change_a = if i == changes.len() - 1 {
                len(a)
            } else {
                changes[i + 1].from_a
            };
            let max_scan_before = change.from_a - pos_a;
            let max_scan_after = next_change_a - change.to_a;
            let mut bound_before = find_word_boundary_before(a, change.from_a, max_scan_before);
            let mut bound_after = find_word_boundary_after(a, change.to_a, max_scan_after);
            let mut len_before = change.from_a - bound_before;
            let mut len_after = bound_after - change.to_a;
            if (len_a == 0 || len_b == 0) && len_before != 0 && len_after != 0 {
                let change_len = len_a.max(len_b);
                let (change_text, change_from, change_to) = if len_a != 0 {
                    (a, change.from_a, change.to_a)
                } else {
                    (b, change.from_b, change.to_b)
                };
                if change_len > len_before
                    && slice(a, bound_before, change.from_a)
                        == slice(change_text, change_to - len_before, change_to)
                {
                    change = span(
                        bound_before,
                        bound_before + len_a,
                        change.from_b - len_before,
                        change.to_b - len_before,
                    );
                    changes[i] = change;
                    bound_before = change.from_a;
                    bound_after =
                        find_word_boundary_after(a, change.to_a, next_change_a - change.to_a);
                } else if change_len > len_after
                    && slice(a, change.to_a, bound_after)
                        == slice(change_text, change_from, change_from + len_after)
                {
                    change = span(
                        bound_after - len_a,
                        bound_after,
                        change.from_b + len_after,
                        change.to_b + len_after,
                    );
                    changes[i] = change;
                    bound_after = change.to_a;
                    bound_before =
                        find_word_boundary_before(a, change.from_a, change.from_a - pos_a);
                }
                len_before = change.from_a - bound_before;
                len_after = bound_after - change.to_a;
            }
            if len_before != 0 || len_after != 0 {
                change = span(
                    change.from_a - len_before,
                    change.to_a + len_after,
                    change.from_b - len_before,
                    change.to_b + len_after,
                );
                changes[i] = change;
            } else if len_a == 0 {
                let first = find_line_break_after(b, change.from_b, change.to_b);
                let last = if first < 0 {
                    -1
                } else {
                    find_line_break_before(b, change.to_b, change.from_b)
                };
                let ahead = first - change.from_b;
                let behind = change.to_b - last;
                if first > -1
                    && ahead <= max_scan_after
                    && slice(b, change.from_b, first) == slice(b, change.to_b, change.to_b + ahead)
                {
                    change = change.offset(ahead);
                    changes[i] = change;
                } else if last > -1
                    && behind <= max_scan_before
                    && slice(b, change.from_b - behind, change.from_b)
                        == slice(b, last, change.to_b)
                {
                    change = change.offset(-behind);
                    changes[i] = change;
                }
            } else if len_b == 0 {
                let first = find_line_break_after(a, change.from_a, change.to_a);
                let last = if first < 0 {
                    -1
                } else {
                    find_line_break_before(a, change.to_a, change.from_a)
                };
                let ahead = first - change.from_a;
                let behind = change.to_a - last;
                if first > -1
                    && ahead <= max_scan_after
                    && slice(a, change.from_a, first) == slice(a, change.to_a, change.to_a + ahead)
                {
                    change = change.offset(ahead);
                    changes[i] = change;
                } else if last > -1
                    && behind <= max_scan_before
                    && slice(a, change.from_a - behind, change.from_a)
                        == slice(a, last, change.to_a)
                {
                    change = change.offset(-behind);
                    changes[i] = change;
                }
            }
        }
        pos_a = change.to_a;
    }
    merge_adjacent(&mut changes, 3);
    changes
}

pub(crate) fn character_diff(a: &[u16], b: &[u16], budget: Budget, clock: &dyn Clock) -> Diff {
    let mut differ = Differ {
        scan_limit: budget.scan_limit.unwrap_or(NO_SCAN_LIMIT) >> 1,
        deadline: if budget.timeout_ms != 0 {
            clock.now_ms() + budget.timeout_ms
        } else {
            0
        },
        crude: false,
        clock,
        frontier1: Frontier::default(),
        frontier2: Frontier::default(),
    };
    let spans = if a == b {
        Vec::new()
    } else {
        differ.find_diff(a, 0, len(a), b, 0, len(b))
    };
    Diff {
        changes: normalize(a, b, spans)
            .into_iter()
            .map(Span::change)
            .collect(),
        precise: !differ.crude,
    }
}

pub fn diff(a: &[u16], b: &[u16], config: &DiffConfig) -> Diff {
    match config.engine {
        Engine::Characters(budget) => character_diff(a, b, budget, config.clock),
        Engine::Lines => line_diff(a, b, config.clock),
    }
}

fn to_span(change: &Change) -> Span {
    let signed = |pos: usize| pos as Pos;
    span(
        signed(change.from_a),
        signed(change.to_a),
        signed(change.from_b),
        signed(change.to_b),
    )
}

pub fn presentable_diff(a: &[u16], b: &[u16], config: &DiffConfig) -> Diff {
    let Diff { changes, precise } = diff(a, b, config);
    let spans = changes.iter().map(to_span).collect();
    Diff {
        changes: make_presentable(spans, a, b)
            .into_iter()
            .map(Span::change)
            .collect(),
        precise,
    }
}
