use crate::rules::unified_line::{UnifiedLine, UnifiedLineKind};
use minicode_kernel::js_trim;

pub struct DiffCommentTarget<'a> {
    pub path: &'a str,
    pub line: &'a UnifiedLine,
}

pub fn diff_comment_location(target: &DiffCommentTarget) -> String {
    let number = match target.line.kind {
        UnifiedLineKind::Del => target.line.old_number,
        _ => target.line.new_number,
    };
    match number {
        Some(number) => format!("{}:{number}", target.path),
        None => target.path.to_owned(),
    }
}

pub fn format_diff_comment(target: &DiffCommentTarget, comment: &str) -> String {
    let normalized = comment.replace("\r\n", "\n").replace('\r', "\n");
    let body = js_trim(&normalized);
    if body.is_empty() {
        return String::new();
    }
    let marker = match target.line.kind {
        UnifiedLineKind::Add => "+",
        UnifiedLineKind::Del => "-",
        _ => " ",
    };
    let deleted = if target.line.kind == UnifiedLineKind::Del {
        " (deleted line)"
    } else {
        ""
    };
    let location = diff_comment_location(target).replace('`', "\\`");
    [
        format!("Diff comment on `{location}`{deleted}:"),
        String::new(),
        format!("> {marker}{}", target.line.text),
        String::new(),
        body.to_owned(),
    ]
    .join("\n")
}
