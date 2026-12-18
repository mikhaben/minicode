use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineEnding {
    #[serde(rename = "\n")]
    Lf,
    #[serde(rename = "\r\n")]
    CrLf,
    #[serde(rename = "\r")]
    Cr,
}

impl LineEnding {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Lf => "\n",
            Self::CrLf => "\r\n",
            Self::Cr => "\r",
        }
    }
}

pub fn normalize_line_breaks(value: &str) -> String {
    if value.contains('\r') {
        value.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        value.to_owned()
    }
}

pub fn detect_line_ending(value: &str) -> LineEnding {
    if value.contains("\r\n") {
        LineEnding::CrLf
    } else if value.contains('\r') {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    }
}

pub fn restore_line_ending(value: &str, eol: LineEnding) -> String {
    match eol {
        LineEnding::Lf => value.to_owned(),
        other => value.replace('\n', other.as_str()),
    }
}
