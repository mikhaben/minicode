use super::workspace_tabs::{BackendTerminal, FilePaneTab};

pub fn basename(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    let trimmed = if trimmed.is_empty() { "/" } else { trimmed };
    let bytes = trimmed.as_bytes();
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return trimmed;
    }
    trimmed
        .split('/')
        .rfind(|part| !part.is_empty())
        .unwrap_or(trimmed)
}

pub fn default_terminal_title(cwd: &str) -> &str {
    let name = basename(cwd);
    if name.is_empty() || name == "/" {
        "Terminal"
    } else {
        name
    }
}

pub fn terminal_tab_label(file: &FilePaneTab) -> &str {
    let title = minicode_kernel::js_trim(&file.path);
    if title.is_empty() {
        default_terminal_title(&file.cwd)
    } else {
        title
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalMetaPatch {
    pub backend_terminal: Option<BackendTerminal>,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub foreground: Option<Option<String>>,
}

pub fn apply_terminal_meta(file: &FilePaneTab, patch: &TerminalMetaPatch) -> Option<FilePaneTab> {
    if !file.terminal {
        return None;
    }
    let path = patch.title.as_ref().unwrap_or(&file.path);
    let cwd = patch.cwd.as_ref().unwrap_or(&file.cwd);
    let foreground = match &patch.foreground {
        None => file.foreground.clone(),
        Some(next) => next
            .as_deref()
            .map(minicode_kernel::js_trim)
            .filter(|text| !text.is_empty())
            .map(str::to_owned),
    };
    if *path == file.path
        && *cwd == file.cwd
        && foreground == file.foreground
        && patch.backend_terminal.is_none()
    {
        return None;
    }
    let mut next = FilePaneTab {
        path: path.clone(),
        cwd: cwd.clone(),
        foreground,
        ..file.clone()
    };
    if let Some(backend) = &patch.backend_terminal {
        next.backend_terminal = Some(backend.clone());
        next.terminal_detached = false;
    }
    Some(next)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RunningTerminal {
    pub id: String,
    pub process: String,
    pub cwd: String,
    pub label: String,
}

pub fn list_running_terminals<'a>(
    files: impl IntoIterator<Item = &'a FilePaneTab>,
) -> Vec<RunningTerminal> {
    files
        .into_iter()
        .filter(|file| file.terminal)
        .filter_map(|file| {
            let process = minicode_kernel::js_trim(file.foreground.as_deref()?);
            (!process.is_empty()).then(|| RunningTerminal {
                id: file.id.clone(),
                process: process.to_owned(),
                cwd: file.cwd.clone(),
                label: default_terminal_title(&file.cwd).to_owned(),
            })
        })
        .collect()
}

pub fn running_terminal_chip_label(terminals: &[RunningTerminal]) -> String {
    let mut order: Vec<(&str, usize)> = Vec::new();
    for terminal in terminals {
        match order.iter_mut().find(|(name, _)| *name == terminal.process) {
            Some((_, count)) => *count += 1,
            None => order.push((&terminal.process, 1)),
        }
    }
    order
        .into_iter()
        .map(|(name, count)| {
            if count > 1 {
                format!("{name} ×{count}")
            } else {
                name.to_owned()
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

const OSC_CWD_START: &str = "\x1b]7;file://";
const OSC_TAIL_UNITS: usize = 256;

fn decode_uri_component(raw: &str) -> Option<String> {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = raw.get(index + 1..index + 3)?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn osc_cwd_at(text: &str) -> Option<(&str, usize)> {
    let rest = text.strip_prefix(OSC_CWD_START)?;
    let host_end = rest.find('/')?;
    let path_start = &rest[host_end..];
    let path_len = path_start
        .find(['\x07', '\x1b'])
        .unwrap_or(path_start.len());
    let after = &path_start[path_len..];
    let end = if after.starts_with('\x07') {
        1
    } else if after.starts_with("\x1b\\") {
        2
    } else {
        return None;
    };
    Some((
        &path_start[..path_len],
        OSC_CWD_START.len() + host_end + path_len + end,
    ))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OscCwdScan {
    pub cwd: Option<String>,
    pub rest: String,
}

pub fn scan_osc_cwd(chunk: &str, buffer: &str) -> OscCwdScan {
    let merged = format!("{buffer}{chunk}");
    let mut cwd = None;
    let mut last = 0;
    let mut search = 0;
    while let Some(offset) = merged[search..].find(OSC_CWD_START) {
        let start = search + offset;
        match osc_cwd_at(&merged[start..]) {
            Some((raw, length)) => {
                let path = decode_uri_component(raw).unwrap_or_else(|| raw.to_owned());
                if !path.is_empty() {
                    cwd = Some(path);
                }
                last = start + length;
                search = last;
            }
            None => search = start + 1,
        }
    }
    let tail = &merged[last..];
    let mut units = 0;
    let mut cut = tail.len();
    for (index, character) in tail.char_indices().rev() {
        units += character.len_utf16();
        if units > OSC_TAIL_UNITS {
            break;
        }
        cut = index;
    }
    let rest = if tail.encode_utf16().count() > OSC_TAIL_UNITS {
        &tail[cut..]
    } else {
        tail
    };
    OscCwdScan {
        cwd,
        rest: rest.to_owned(),
    }
}

pub struct TerminalCwdSession<'a> {
    pub cwd: &'a str,
    pub worktree_cwd: Option<&'a str>,
    pub worktree_removed: bool,
}

pub fn new_terminal_cwd<'a>(
    active_file_cwd: Option<&'a str>,
    session: Option<&TerminalCwdSession<'a>>,
    fallback: &'a str,
) -> &'a str {
    if let Some(worktree) = session
        .filter(|session| !session.worktree_removed)
        .and_then(|session| session.worktree_cwd)
        .filter(|worktree| !worktree.is_empty())
    {
        return worktree;
    }
    active_file_cwd
        .or(session.map(|session| session.cwd))
        .unwrap_or(fallback)
}

pub fn is_osc_color_query(data: &str) -> bool {
    data.starts_with('?')
}

pub fn osc_color_reply(code: u8, hex: &str) -> String {
    let value = hex.strip_prefix('#').unwrap_or(hex);
    if value.chars().count() != 6 || !value.is_ascii() {
        return String::new();
    }
    let (r, g, b) = (&value[0..2], &value[2..4], &value[4..6]);
    format!("\x1b]{code};rgb:{r}{r}/{g}{g}/{b}{b}\x1b\\")
}
