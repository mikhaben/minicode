use gpui::VisualTestContext;
use serde_json::{Map, Value};

const DIALOG_PARTS: [&str; 2] = ["src/settings/dialog", "crates/ui/src/input.rs"];

fn buttons_under<'a>(key: &str, nodes: &'a Map<String, Value>, found: &mut Vec<&'a Value>) {
    let Some(node) = nodes.get(key) else { return };
    if node["aria"]["role"] == "Button" {
        found.push(node);
    }
    for child in node["children"].as_array().into_iter().flatten() {
        if let Some(child) = child.as_str() {
            buttons_under(child, nodes, found);
        }
    }
}

fn foreign_dialog_buttons(cx: &mut VisualTestContext) -> Vec<String> {
    cx.run_until_parked();
    let json = cx
        .update(|window, _| window.debug_a11y_tree_json())
        .expect("call simulate_a11y_activation before auditing a dialog");
    let tree: Value = serde_json::from_str(&json).expect("GPUI writes its tree as JSON");
    let nodes = tree["nodes"]
        .as_object()
        .expect("GPUI's accessibility tree lists its nodes");
    let dialogs: Vec<&String> = nodes
        .iter()
        .filter(|(_, node)| node["aria"]["role"] == "Dialog")
        .map(|(key, _)| key)
        .collect();
    assert!(
        !dialogs.is_empty(),
        "no dialog drawn through settings::dialog::card is on screen"
    );
    let mut buttons = Vec::new();
    for dialog in dialogs {
        buttons_under(dialog, nodes, &mut buttons);
    }
    assert!(!buttons.is_empty(), "the open dialog has no button");
    buttons
        .into_iter()
        .filter_map(|button| {
            let location = button["source_location"]
                .as_str()
                .expect("debug builds record where each button was built");
            (!DIALOG_PARTS.iter().any(|part| location.contains(part))).then(|| {
                format!(
                    "{:?} built at {location}",
                    button["aria"]["label"].as_str().unwrap_or_default()
                )
            })
        })
        .collect()
}

pub fn assert_dialog_buttons(cx: &mut VisualTestContext, dialog: &str) {
    let foreign = foreign_dialog_buttons(cx);
    assert!(
        foreign.is_empty(),
        "{dialog}: every button in a dialog is a settings::dialog act, option or field icon; found {foreign:#?}"
    );
}
