use super::*;

pub fn is_supported_open_code(version: Option<&str>) -> bool {
    version.is_some_and(|version| version.starts_with("2."))
}

pub fn unsupported_open_code_message(version: Option<&str>) -> String {
    format!(
        "OpenCode {} isn't supported. Update to 2.x.",
        version.unwrap_or("unknown")
    )
}

fn semver_at(text: &str, start: usize) -> Option<usize> {
    let bytes = text.as_bytes();
    let mut index = start;
    for part in 0..3 {
        let digits = bytes[index..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        index += digits;
        if part < 2 {
            if bytes.get(index) != Some(&b'.') {
                return None;
            }
            index += 1;
        }
    }
    Some(index)
}

pub fn parse_open_code_version(output: &str) -> Option<&str> {
    (0..output.len())
        .filter(|start| output.is_char_boundary(*start))
        .find_map(|start| semver_at(output, start).map(|end| &output[start..end]))
}

pub fn compare_semver(left: &str, right: &str) -> std::cmp::Ordering {
    let parts = |text: &str| -> Vec<i64> {
        text.split('.')
            .map(|part| {
                let digits: String = part
                    .trim_start()
                    .chars()
                    .enumerate()
                    .take_while(|(index, c)| {
                        c.is_ascii_digit() || (*index == 0 && (*c == '-' || *c == '+'))
                    })
                    .map(|(_, c)| c)
                    .collect();
                digits.parse().unwrap_or(0)
            })
            .collect()
    };
    let (a, b) = (parts(left), parts(right));
    (0..3)
        .map(|index| {
            a.get(index)
                .copied()
                .unwrap_or(0)
                .cmp(&b.get(index).copied().unwrap_or(0))
        })
        .find(|order| order.is_ne())
        .unwrap_or(std::cmp::Ordering::Equal)
}

fn is_codex_version(version: &str) -> bool {
    version
        .strip_prefix("codex-cli")
        .and_then(|rest| {
            let trimmed = rest.trim_start_matches(js_space);
            (trimmed.len() < rest.len()).then_some(trimmed)
        })
        .is_some_and(|rest| semver_at(rest, 0).is_some())
}

pub const AGY_INSTALL_COMMAND: &str = "curl -fsSL https://antigravity.google/cli/install.sh | bash";

pub fn cli_path_problem(provider: &str, inspection: &ProviderBinary) -> Option<String> {
    if let Some(error) = inspection
        .error
        .as_deref()
        .filter(|error| !error.is_empty())
    {
        return Some(error.to_owned());
    }
    let version = inspection.version.as_deref().unwrap_or("");
    if provider == "codex" && !is_codex_version(version) {
        return Some("Codex CLI returned an invalid version.".to_owned());
    }
    if provider == "opencode" {
        let Some(version) = parse_open_code_version(version) else {
            return Some("OpenCode CLI returned an invalid version.".to_owned());
        };
        if !is_supported_open_code(Some(version)) {
            return Some(unsupported_open_code_message(Some(version)));
        }
    }
    None
}

pub fn folder_problem(harness: &str, inspection: &FolderInspection) -> Option<String> {
    let title = harness_title_text(harness);
    let path = &inspection.path;
    Some(match inspection.error? {
        FolderProblem::NotFound => format!("No folder at {path}."),
        FolderProblem::NotADirectory => format!("{path} is a file."),
        FolderProblem::NoMarkers => format!("{path} has no {title} files."),
        FolderProblem::Unknown => format!("{path} can't be {title}'s folder."),
    })
}

pub fn folder_save_problem(reason: Option<&str>, message: &str) -> String {
    match reason {
        Some("folder_in_use") => {
            let digits: String = message
                .chars()
                .skip_while(|c| !c.is_ascii_digit())
                .take_while(char::is_ascii_digit)
                .collect();
            match digits.parse::<u64>().ok().filter(|count| *count > 0) {
                Some(count) => format!(
                    "Stop {count} {} using it first.",
                    if count == 1 { "session" } else { "sessions" }
                ),
                None => "Stop the sessions using it first.".into(),
            }
        }
        Some("accounts_recovering") => {
            "Logins are being restored after an interrupted change. Try again in a moment.".into()
        }
        _ => message.into(),
    }
}
