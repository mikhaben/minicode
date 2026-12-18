const OSC_CWD: &[u8] = b"\x1b]7;file://";
const BEL: u8 = 0x07;
const ESC: u8 = 0x1b;
pub const OSC_REST_LIMIT: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OscColor {
    Foreground = 10,
    Background = 11,
    Cursor = 12,
}

pub fn osc_color_reply(code: OscColor, rgb: [u8; 3]) -> Vec<u8> {
    let [r, g, b] = rgb;
    format!(
        "\x1b]{};rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}\x1b\\",
        code as u8
    )
    .into_bytes()
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn hex(byte: u8) -> Option<u8> {
    char::from(byte)
        .to_digit(16)
        .and_then(|digit| u8::try_from(digit).ok())
}

fn decode_path(raw: &[u8]) -> String {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut index = 0;
    while index < raw.len() {
        if raw[index] == b'%' {
            match (
                raw.get(index + 1).copied().and_then(hex),
                raw.get(index + 2).copied().and_then(hex),
            ) {
                (Some(high), Some(low)) => {
                    bytes.push(high * 16 + low);
                    index += 3;
                    continue;
                }
                _ => return String::from_utf8_lossy(raw).into_owned(),
            }
        }
        bytes.push(raw[index]);
        index += 1;
    }
    String::from_utf8(bytes).unwrap_or_else(|_| String::from_utf8_lossy(raw).into_owned())
}

pub fn scan_osc_cwd(chunk: &[u8], rest: &[u8]) -> (Option<String>, Vec<u8>) {
    let merged = [rest, chunk].concat();
    let mut cwd = None;
    let mut last = 0;
    let mut from = 0;
    while let Some(found) = find(&merged[from..], OSC_CWD) {
        let start = from + found;
        let Some(slash) = merged[start + OSC_CWD.len()..]
            .iter()
            .position(|byte| *byte == b'/')
            .map(|at| start + OSC_CWD.len() + at)
        else {
            break;
        };
        let Some(stop) = merged[slash..]
            .iter()
            .position(|byte| *byte == BEL || *byte == ESC)
            .map(|at| slash + at)
        else {
            break;
        };
        let end = match (merged[stop], merged.get(stop + 1)) {
            (BEL, _) => stop + 1,
            (_, Some(b'\\')) => stop + 2,
            (_, None) => break,
            _ => {
                from = start + 1;
                continue;
            }
        };
        let path = decode_path(&merged[slash..stop]);
        if !path.is_empty() {
            cwd = Some(path);
        }
        last = end;
        from = end;
    }
    let tail = &merged[last..];
    let rest = tail[tail.len().saturating_sub(OSC_REST_LIMIT)..].to_vec();
    (cwd, rest)
}
