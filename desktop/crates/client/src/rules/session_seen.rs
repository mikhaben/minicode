#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeenFocus {
    pub row: Option<String>,
    pub unseen: bool,
}

pub fn seen_marks(was: &SeenFocus, now: &SeenFocus) -> Vec<String> {
    if was.row != now.row {
        return was.row.iter().chain(now.row.iter()).cloned().collect();
    }
    match &now.row {
        Some(row) if now.unseen && !was.unseen => vec![row.clone()],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn focus(row: Option<&str>, unseen: bool) -> SeenFocus {
        SeenFocus {
            row: row.map(str::to_owned),
            unseen,
        }
    }

    #[test]
    fn focusing_a_session_marks_it_once_while_the_daemon_has_not_answered() {
        let opened = focus(Some("a"), true);
        assert_eq!(seen_marks(&SeenFocus::default(), &opened), ["a"]);
        assert!(seen_marks(&opened, &focus(Some("a"), true)).is_empty());
        assert!(seen_marks(&opened, &focus(Some("a"), false)).is_empty());
    }

    #[test]
    fn switching_marks_the_session_left_then_the_one_opened() {
        assert_eq!(
            seen_marks(&focus(Some("a"), false), &focus(Some("b"), true)),
            ["a", "b"]
        );
        assert_eq!(
            seen_marks(&focus(Some("a"), false), &focus(None, false)),
            ["a"]
        );
    }

    #[test]
    fn a_turn_finishing_while_focused_marks_it_again() {
        assert_eq!(
            seen_marks(&focus(Some("a"), false), &focus(Some("a"), true)),
            ["a"]
        );
    }

    #[test]
    fn nothing_focused_marks_nothing() {
        assert!(seen_marks(&SeenFocus::default(), &focus(None, true)).is_empty());
    }
}
