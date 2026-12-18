use std::collections::HashMap;

use super::merge::character_diff;
use super::{Change, Clock, Diff, LINE_PASS};

const SURROGATE_START: usize = 0xD800;
const SURROGATE_SIZE: usize = 0x800;
pub const MAX_LINE_IDS: usize = 0x10000 - SURROGATE_SIZE;

const NEWLINE: u16 = b'\n' as u16;

fn split_keeping_newlines(text: &[u16]) -> Vec<&[u16]> {
    text.split_inclusive(|unit| *unit == NEWLINE).collect()
}

fn encode<'t>(lines: &[&'t [u16]], ids: &mut HashMap<&'t [u16], usize>) -> Option<Vec<u16>> {
    lines
        .iter()
        .map(|line| {
            let id = match ids.get(line) {
                Some(id) => *id,
                None => {
                    let id = ids.len();
                    if id >= MAX_LINE_IDS {
                        return None;
                    }
                    ids.insert(line, id);
                    id
                }
            };
            let unit = if id < SURROGATE_START {
                id
            } else {
                id + SURROGATE_SIZE
            };
            Some(unit as u16)
        })
        .collect()
}

fn offsets(lines: &[&[u16]]) -> Vec<usize> {
    std::iter::once(0)
        .chain(lines.iter().scan(0, |at, line| {
            *at += line.len();
            Some(*at)
        }))
        .collect()
}

pub fn line_diff(a: &[u16], b: &[u16], clock: &dyn Clock) -> Diff {
    let lines_a = split_keeping_newlines(a);
    let lines_b = split_keeping_newlines(b);
    let mut ids = HashMap::new();
    let encoded = encode(&lines_a, &mut ids)
        .and_then(|encoded_a| Some((encoded_a, encode(&lines_b, &mut ids)?)));
    let Some((encoded_a, encoded_b)) = encoded else {
        return character_diff(a, b, LINE_PASS, clock);
    };
    let (offsets_a, offsets_b) = (offsets(&lines_a), offsets(&lines_b));
    let Diff { changes, precise } = character_diff(&encoded_a, &encoded_b, LINE_PASS, clock);
    Diff {
        changes: changes
            .into_iter()
            .map(|change| Change {
                from_a: offsets_a[change.from_a],
                to_a: offsets_a[change.to_a],
                from_b: offsets_b[change.from_b],
                to_b: offsets_b[change.to_b],
            })
            .collect(),
        precise,
    }
}
