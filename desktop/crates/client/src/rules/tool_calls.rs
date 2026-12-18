use minicode_kernel::{js_space, js_trim};

pub fn is_failed_status(status: Option<&str>) -> bool {
    matches!(
        status.unwrap_or("").to_lowercase().as_str(),
        "failed" | "error" | "cancelled" | "canceled"
    )
}

pub fn edit_verb(label: &str) -> &'static str {
    let word = js_trim(label)
        .split(js_space)
        .next()
        .unwrap_or("")
        .to_lowercase();
    match word.as_str() {
        "delete" | "deleted" | "remove" | "removed" => "Delete",
        "move" | "moved" | "rename" | "renamed" => "Move",
        "create" | "created" | "add" | "added" | "new" => "Create",
        "write" | "wrote" | "writing" => "Write",
        _ => "Edit",
    }
}
