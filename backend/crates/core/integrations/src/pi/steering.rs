use minicode_harness::shared::envelope::envelope_attribute;
use serde_json::Value;

fn receipt(id: &str) -> String {
    format!(
        "<minicode kind=\"delivery\" id=\"{}\"></minicode>",
        envelope_attribute(id)
    )
}

pub(super) fn tracked_text(id: &str, text: &str) -> String {
    format!("{text}\n\n{}", receipt(id))
}

pub(super) fn started(frame: &Value, id: &str) -> bool {
    let Some(message) = frame
        .get("message")
        .filter(|message| message["role"] == "user")
    else {
        return false;
    };
    let marker = receipt(id);
    let contains = |text: &str| text.lines().any(|line| line == marker);
    match message.get("content") {
        Some(Value::String(text)) => contains(text),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .any(|block| block["type"] == "text" && block["text"].as_str().is_some_and(contains)),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn image_resize_hints_and_input_hooks_preserve_the_delivery_receipt() {
        let wire = tracked_text("delivery-1", "Check these images");
        let content = format!(
            "Injected context\n\n{wire}\n\n[Image: original 3024x1744, displayed at 2000x1153. Multiply coordinates by 1.51 to map to original image.]"
        );
        let frame = json!({"message":{"role":"user","content":[
            {"type":"text","text":content}, {"type":"image","data":"synthetic"}
        ]}});
        assert!(started(&frame, "delivery-1"));
        assert!(!started(&frame, "delivery-2"));
        assert!(!started(
            &json!({"message":{"role":"assistant","content":wire}}),
            "delivery-1"
        ));
        assert!(!started(
            &json!({"message":{"role":"user","content":"Check these images"}}),
            "delivery-1"
        ));
        assert!(!started(
            &json!({"message":{"role":"user","content":format!("Quoted: {wire}").replace("\n\n", " ")}}),
            "delivery-1"
        ));
    }
}
