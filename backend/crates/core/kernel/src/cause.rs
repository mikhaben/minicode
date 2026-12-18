use std::borrow::Cow;

use crate::LimitExceeded;
use crate::error::BackendError;

pub trait LogCause {
    fn cause(&self) -> Cow<'static, str>;
}

impl LogCause for BackendError {
    fn cause(&self) -> Cow<'static, str> {
        match &self.reason {
            Some(reason) => Cow::Owned(format!("{}/{reason}", self.code.as_str())),
            None => Cow::Borrowed(self.code.as_str()),
        }
    }
}

impl LogCause for std::io::Error {
    fn cause(&self) -> Cow<'static, str> {
        Cow::Owned(match self.raw_os_error() {
            Some(errno) => format!("io.{:?}.{errno}", self.kind()),
            None => format!("io.{:?}", self.kind()),
        })
    }
}

impl LogCause for serde_json::Error {
    fn cause(&self) -> Cow<'static, str> {
        Cow::Borrowed(match self.classify() {
            serde_json::error::Category::Io => "json.io",
            serde_json::error::Category::Syntax => "json.syntax",
            serde_json::error::Category::Data => "json.data",
            serde_json::error::Category::Eof => "json.eof",
        })
    }
}

impl LogCause for LimitExceeded {
    fn cause(&self) -> Cow<'static, str> {
        Cow::Owned(format!("limit.{}", self.name))
    }
}

impl<T: LogCause + ?Sized> LogCause for &T {
    fn cause(&self) -> Cow<'static, str> {
        (**self).cause()
    }
}

impl<T: LogCause + ?Sized> LogCause for std::sync::Arc<T> {
    fn cause(&self) -> Cow<'static, str> {
        (**self).cause()
    }
}

impl<T: LogCause + ?Sized> LogCause for Box<T> {
    fn cause(&self) -> Cow<'static, str> {
        (**self).cause()
    }
}

pub fn variant(prefix: &str, value: &impl std::fmt::Debug) -> Cow<'static, str> {
    let debug = format!("{value:?}");
    let name: String = debug
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    Cow::Owned(format!("{prefix}.{name}"))
}

impl LogCause for crate::testing::TestModeError {
    fn cause(&self) -> Cow<'static, str> {
        variant("test_mode", self)
    }
}

pub struct Named(pub &'static str);

impl LogCause for Named {
    fn cause(&self) -> Cow<'static, str> {
        Cow::Borrowed(self.0)
    }
}

pub fn joined(panicked: bool) -> Named {
    Named(if panicked {
        "join.panic"
    } else {
        "join.cancelled"
    })
}
