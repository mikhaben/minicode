use serde_json::Value;

pub fn nonblank(value: Option<&Value>) -> Option<&str> {
    value?.as_str().filter(|text| !text.trim().is_empty())
}

pub fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    nonblank(value.get(key))
}

pub fn trimmed(value: Option<&Value>) -> Option<String> {
    nonblank(value).map(|text| text.trim().to_owned())
}
