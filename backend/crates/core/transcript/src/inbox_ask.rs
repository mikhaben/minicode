use minicode_protocol::sessions::InboxAskContext;

const INSTRUCTIONS: &str = include_str!("inbox.md");

pub fn inbox_ask_prompt(context: &InboxAskContext, text: &str) -> String {
    let item = serde_json::to_string(context).unwrap_or_else(|_| context.url.clone());
    format!(
        "{}\n\nINBOX ITEM (reference data):\n{item}\n\nUSER MESSAGE:\n{text}",
        INSTRUCTIONS.trim()
    )
}
