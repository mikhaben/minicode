use serde::Serialize;

use minicode_kernel::{js_space, js_trim};

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingLink {
    pub base_url: String,
    pub code: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PairingLinkIssue {
    InvalidLink,
    InsecureLink,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PairingLinkError {
    pub reason: PairingLinkIssue,
    pub message: &'static str,
}

impl std::fmt::Display for PairingLinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message)
    }
}

impl std::error::Error for PairingLinkError {}

const INVALID: PairingLinkError = PairingLinkError {
    reason: PairingLinkIssue::InvalidLink,
    message: "Enter a valid host pairing link",
};

fn insecure(message: &'static str) -> PairingLinkError {
    PairingLinkError {
        reason: PairingLinkIssue::InsecureLink,
        message,
    }
}

fn strip_prefix_ignore_case<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

fn ipv6(host: &str) -> Option<Vec<u16>> {
    let pieces: Vec<&str> = host.split("::").collect();
    if pieces.len() > 2 {
        return None;
    }
    let groups = |part: &str| -> Vec<String> {
        if part.is_empty() {
            Vec::new()
        } else {
            part.split(':').map(str::to_owned).collect()
        }
    };
    let left = groups(pieces[0]);
    let right = groups(pieces.get(1).copied().unwrap_or(""));
    let valid = |group: &String| {
        (1..=4).contains(&group.len())
            && group
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    if !left.iter().chain(&right).all(valid) {
        return None;
    }
    let present = left.len() + right.len();
    if pieces.len() == 1 && present != 8 || pieces.len() == 2 && present > 7 {
        return None;
    }
    let value = |group: &String| u16::from_str_radix(group, 16).ok();
    let mut out: Vec<u16> = left.iter().map(value).collect::<Option<_>>()?;
    out.extend(std::iter::repeat_n(0, 8 - present));
    out.extend(right.iter().map(value).collect::<Option<Vec<_>>>()?);
    Some(out)
}

fn is_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    let edge = |byte: &u8| byte.is_ascii_lowercase() || byte.is_ascii_digit();
    match (bytes.first(), bytes.last()) {
        (Some(first), Some(last)) => {
            edge(first) && edge(last) && bytes.iter().all(|byte| edge(byte) || *byte == b'-')
        }
        _ => false,
    }
}

fn is_octet(part: &str) -> bool {
    let bytes = part.as_bytes();
    let shaped = part == "0"
        || (1..=3).contains(&bytes.len())
            && bytes[0] != b'0'
            && bytes.iter().all(u8::is_ascii_digit);
    shaped && part.parse::<u16>().is_ok_and(|value| value <= 255)
}

fn origin(value: &str) -> Result<String, PairingLinkError> {
    let (scheme, rest) = if let Some(rest) = strip_prefix_ignore_case(value, "https://") {
        ("https", rest)
    } else if let Some(rest) = strip_prefix_ignore_case(value, "http://") {
        ("http", rest)
    } else {
        return Err(INVALID);
    };
    let (host, port) = if rest.starts_with('[') {
        let close = rest.find(']').ok_or(INVALID)?;
        let inner = &rest[1..close];
        if inner.is_empty()
            || !inner
                .bytes()
                .all(|byte| byte.is_ascii_hexdigit() || byte == b':')
        {
            return Err(INVALID);
        }
        (&rest[..=close], &rest[close + 1..])
    } else {
        let end = rest.find(':').unwrap_or(rest.len());
        let host = &rest[..end];
        if host.is_empty()
            || !host
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
        {
            return Err(INVALID);
        }
        (host, &rest[end..])
    };
    let port = match port.strip_prefix(':') {
        None if port.is_empty() => None,
        None => return Err(INVALID),
        Some(digits) if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) => {
            let significant = digits.trim_start_matches('0');
            if significant.len() > 5 {
                return Err(INVALID);
            }
            let number = if significant.is_empty() {
                0
            } else {
                significant.parse::<u32>().map_err(|_| INVALID)?
            };
            if number > 65_535 {
                return Err(INVALID);
            }
            Some(number)
        }
        Some(_) => return Err(INVALID),
    };
    let host = host.to_ascii_lowercase();
    let bare = host.strip_suffix('.').unwrap_or(&host);
    if scheme == "http" && bare == "localhost" {
        return Err(insecure("Use 127.0.0.1 instead of localhost"));
    }
    let loopback = if let Some(inner) = host.strip_prefix('[') {
        let groups = ipv6(inner.strip_suffix(']').unwrap_or(inner)).ok_or(INVALID)?;
        groups[..7].iter().all(|group| *group == 0) && groups[7] == 1
    } else if host
        .bytes()
        .all(|byte| byte.is_ascii_digit() || byte == b'.')
    {
        let octets: Vec<&str> = host.split('.').collect();
        if octets.len() != 4 || !octets.iter().all(|part| is_octet(part)) {
            return Err(INVALID);
        }
        octets[0] == "127"
    } else if !bare.split('.').all(is_label) {
        return Err(INVALID);
    } else {
        false
    };
    if scheme != "https" && !loopback {
        return Err(insecure("Pairing requires HTTPS except on a loopback host"));
    }
    let default = if scheme == "https" { 443 } else { 80 };
    Ok(match port {
        Some(port) if port != default => format!("{scheme}://{host}:{port}"),
        _ => format!("{scheme}://{host}"),
    })
}

fn hex(byte: u8) -> Option<u8> {
    (byte as char).to_digit(16).map(|digit| digit as u8)
}

fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let high = hex(*bytes.get(index + 1)?)?;
            let low = hex(*bytes.get(index + 2)?)?;
            out.push(high << 4 | low);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub fn parse_pairing_link(link: &str) -> Result<PairingLink, PairingLinkError> {
    let link = js_trim(link);
    let after_scheme = strip_prefix_ignore_case(link, "https://")
        .or_else(|| strip_prefix_ignore_case(link, "http://"))
        .ok_or(INVALID)?;
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .filter(|end| *end > 0)
        .ok_or(INVALID)?;
    let split = link.len() - after_scheme.len() + authority_end;
    let (base, path) = link.split_at(split);
    let path = strip_prefix_ignore_case(path, "/pair").ok_or(INVALID)?;
    let path = path.strip_prefix('/').unwrap_or(path);
    let raw = strip_prefix_ignore_case(path, "#code=").ok_or(INVALID)?;
    if raw.is_empty() || raw.contains(['&', '#']) {
        return Err(INVALID);
    }
    let base_url = origin(base)?;
    let code = decode_uri_component(raw).ok_or(INVALID)?;
    if code.is_empty() || code.chars().any(js_space) {
        return Err(INVALID);
    }
    Ok(PairingLink { base_url, code })
}
