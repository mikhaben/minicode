use minicode_protocol::sessions::NoteComposerCard;

pub fn compose_note_message(card: Option<&NoteComposerCard>, text: &str) -> String {
    let Some(card) = card else {
        return text.trim().to_owned();
    };
    let lead = match text.trim() {
        "" => "Use this note.",
        text => text,
    };
    let heading = match card.title.trim() {
        "" => "Untitled",
        title => title,
    };
    [
        lead.trim_end(),
        "",
        "---",
        &format!("Referenced note \"{heading}\":"),
        "",
        card.body.trim(),
    ]
    .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card() -> NoteComposerCard {
        NoteComposerCard {
            id: "n1".into(),
            slug: "auth".into(),
            title: "Auth".into(),
            source_cwd: None,
            body: "Use a cookie.".into(),
        }
    }

    #[test]
    fn sends_a_lead_in_plus_the_note_when_the_text_is_empty() {
        assert_eq!(
            compose_note_message(Some(&card()), "  "),
            "Use this note.\n\n---\nReferenced note \"Auth\":\n\nUse a cookie."
        );
    }

    #[test]
    fn keeps_the_users_message_and_appends_the_note() {
        assert_eq!(
            compose_note_message(Some(&card()), "Start with the cookie."),
            "Start with the cookie.\n\n---\nReferenced note \"Auth\":\n\nUse a cookie."
        );
    }

    #[test]
    fn passes_the_text_through_when_there_is_no_card() {
        assert_eq!(compose_note_message(None, " hello "), "hello");
    }

    #[test]
    fn an_untitled_note_is_named_untitled() {
        let untitled = NoteComposerCard {
            title: " ".into(),
            ..card()
        };
        assert!(
            compose_note_message(Some(&untitled), "x").contains("Referenced note \"Untitled\":")
        );
    }
}
