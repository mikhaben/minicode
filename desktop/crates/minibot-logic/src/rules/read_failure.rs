#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FailureCopy {
    pub title: String,
    pub detail: String,
    pub retry: bool,
}

pub fn failure_copy(reason: &str, machine: Option<&str>) -> FailureCopy {
    let machine = machine.unwrap_or("This machine");
    let (title, detail, retry) = match reason {
        "environment_offline" => (
            format!("{machine} is offline"),
            "This conversation loads again when it reconnects.".to_owned(),
            true,
        ),
        "forbidden" => (
            "This device can’t open it".to_owned(),
            format!("Pair this device with {machine} again to restore access."),
            false,
        ),
        "not_found" => (
            "Conversation not found".to_owned(),
            format!("It may have been deleted on {machine}."),
            false,
        ),
        _ => (
            "Couldn’t load this conversation".to_owned(),
            if reason.chars().any(char::is_whitespace) {
                reason.to_owned()
            } else {
                format!("Error code: {reason}")
            },
            true,
        ),
    };
    FailureCopy {
        title,
        detail,
        retry,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_feed_failure_reads_as_react_words_it() {
        let offline = failure_copy("environment_offline", Some("Studio"));
        assert_eq!(offline.title, "Studio is offline");
        assert!(offline.retry);
        let gone = failure_copy("not_found", None);
        assert_eq!(gone.detail, "It may have been deleted on This machine.");
        assert!(!gone.retry);
        assert!(!failure_copy("forbidden", None).retry);
        assert_eq!(failure_copy("gap", None).detail, "Error code: gap");
        assert_eq!(
            failure_copy("The link dropped", None).detail,
            "The link dropped"
        );
    }
}
