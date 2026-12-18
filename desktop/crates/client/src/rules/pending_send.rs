use std::collections::HashSet;

use minicode_protocol::sessions::SendingMessage;

pub const UNDO_SEND_DELAY_MS: u32 = 2500;
pub const NOT_SENT_NOTICE: &str = "Not sent:";

pub fn held_send<'a>(
    sending: &'a [SendingMessage],
    own: &HashSet<String>,
) -> Option<&'a SendingMessage> {
    sending
        .iter()
        .rev()
        .find(|message| message.refused.is_none() && own.contains(&message.id))
}

pub fn refused_holds(sending: &[SendingMessage]) -> impl Iterator<Item = &SendingMessage> {
    sending.iter().filter(|message| message.refused.is_some())
}

pub fn countdown_left(until_ms: i64, now_ms: i64) -> f32 {
    ((until_ms - now_ms) as f32 / UNDO_SEND_DELAY_MS as f32).clamp(0., 1.)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn message(id: &str, refused: bool) -> SendingMessage {
        let mut value = json!({ "id": id, "method": "send", "text": id, "until": 10 });
        if refused {
            value["refused"] = json!({ "code": "conflict", "message": "Refused", "retryable": false, "uncertain": false });
        }
        serde_json::from_value(value).expect("a synthetic sending message")
    }

    #[test]
    fn undo_offers_only_this_devices_latest_message_still_in_its_window() {
        let sending = [
            message("mine-1", false),
            message("phone", false),
            message("mine-2", true),
        ];
        let own = HashSet::from(["mine-1".to_owned(), "mine-2".to_owned()]);
        assert_eq!(
            held_send(&sending, &own).map(|held| held.id.as_str()),
            Some("mine-1")
        );
        assert_eq!(held_send(&sending, &HashSet::new()), None);
        let refused: Vec<_> = refused_holds(&sending)
            .map(|held| held.id.as_str())
            .collect();
        assert_eq!(refused, ["mine-2"]);
    }

    #[test]
    fn the_countdown_drains_over_the_undo_window() {
        assert_eq!(countdown_left(2500, 0), 1.);
        assert_eq!(countdown_left(2500, 1250), 0.5);
        assert_eq!(countdown_left(2500, 3000), 0.);
    }
}
