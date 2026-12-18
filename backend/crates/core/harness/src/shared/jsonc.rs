use serde_json::Value;

use minicode_kernel::error::{BackendError, ErrorCode};

pub fn parse_jsonc(text: &str) -> Result<Value, BackendError> {
    serde_json::from_str(text)
        .or_else(|_| {
            strip_jsonc(text)
                .ok_or(())
                .and_then(|clean| serde_json::from_str(&clean).map_err(drop))
        })
        .map_err(|_| BackendError::new(ErrorCode::BadRequest, "Existing config is not valid JSON"))
}

fn strip_jsonc(raw: &str) -> Option<String> {
    let chars: Vec<char> = raw.chars().collect();
    let mut clean = String::with_capacity(raw.len());
    let mut quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            clean.push(c);
            if c == '\\' {
                i += 1;
                if let Some(&next) = chars.get(i) {
                    clean.push(next);
                }
            } else if c == '"' {
                quoted = false;
            }
        } else if c == '"' {
            quoted = true;
            clean.push(c);
        } else if c == '/' && chars.get(i + 1) == Some(&'/') {
            i += 2;
            while i < chars.len() && chars[i] != '\n' {
                i += 1;
            }
            clean.push('\n');
        } else if c == '/' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                i += 1;
            }
            if i + 1 >= chars.len() {
                return None;
            }
            i += 1;
        } else {
            clean.push(c);
        }
        i += 1;
    }
    let chars: Vec<char> = clean.chars().collect();
    let mut out = String::with_capacity(clean.len());
    quoted = false;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if quoted {
            out.push(c);
            if c == '\\' {
                i += 1;
                if let Some(&next) = chars.get(i) {
                    out.push(next);
                }
            } else if c == '"' {
                quoted = false;
            }
        } else {
            if c == '"' {
                quoted = true;
            }
            let closes = chars[i + 1..]
                .iter()
                .find(|next| !super::mcp::js_space(**next))
                .is_some_and(|next| *next == '}' || *next == ']');
            if c != ',' || !closes {
                out.push(c);
            }
        }
        i += 1;
    }
    Some(out)
}
