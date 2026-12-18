use std::collections::BTreeMap;

use rusqlite::{Connection, ToSql, Transaction, params};
use serde::Serialize;

use super::command::at_most;
use super::errors::SessionError;
use minicode_protocol::AppId;
use minicode_protocol::sessions::{AttrValue, AttributeFilter, Attributes};
use minicode_runtime::ModuleId;

const KEYS: u64 = 32;
const KEY_BYTES: u64 = 64;
const VALUE_BYTES: u64 = 1_024;
const TOTAL_BYTES: u64 = 16_384;
const NAMESPACES: u64 = 8;

pub(crate) fn app_namespace(app: AppId) -> String {
    format!("app:{}", app.as_str())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct AttributePatch {
    pub namespace: String,
    pub changes: BTreeMap<String, Option<AttrValue>>,
}

impl AttributePatch {
    pub(crate) fn check_keys(&self) -> Result<(), SessionError> {
        self.changes.keys().try_for_each(|key| check_key(key))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModuleCreation {
    namespace: String,
    values: BTreeMap<String, AttrValue>,
}

#[derive(Clone)]
pub struct ModuleAttributes {
    namespace: String,
    api: super::api::SessionsApi,
}

impl ModuleAttributes {
    pub(crate) fn new(module: ModuleId, api: super::api::SessionsApi) -> ModuleAttributes {
        ModuleAttributes {
            namespace: format!("module:{module}"),
            api,
        }
    }

    pub fn creation(
        &self,
        values: BTreeMap<String, AttrValue>,
    ) -> Result<ModuleCreation, SessionError> {
        values.keys().try_for_each(|key| check_key(key))?;
        Ok(ModuleCreation {
            namespace: self.namespace.clone(),
            values,
        })
    }

    pub async fn patch(
        &self,
        owner: AppId,
        session: &minicode_kernel::SessionId,
        command_id: minicode_kernel::CommandId,
        changes: BTreeMap<String, Option<AttrValue>>,
    ) -> Result<u64, minicode_kernel::error::BackendError> {
        let patch = AttributePatch {
            namespace: self.namespace.clone(),
            changes,
        };
        patch.check_keys()?;
        self.api
            .patch_attributes(owner, session, command_id, patch)
            .await
    }
}

pub(crate) fn created(
    owner: AppId,
    client: &BTreeMap<String, AttrValue>,
    module: Option<&ModuleCreation>,
) -> Result<Attributes, SessionError> {
    let mut attributes = Attributes::new();
    if !client.is_empty() {
        client.keys().try_for_each(|key| check_key(key))?;
        attributes.insert(app_namespace(owner), client.clone());
    }
    if let Some(module) = module
        && !module.values.is_empty()
    {
        attributes.insert(module.namespace.clone(), module.values.clone());
    }
    check(&attributes)?;
    Ok(attributes)
}

pub(crate) fn patched(
    attributes: &Attributes,
    patch: &AttributePatch,
) -> Result<Attributes, SessionError> {
    let mut next = attributes.clone();
    let keys = next.entry(patch.namespace.clone()).or_default();
    for (key, value) in &patch.changes {
        match value {
            Some(value) => keys.insert(key.clone(), value.clone()),
            None => keys.remove(key),
        };
    }
    if keys.is_empty() {
        next.remove(&patch.namespace);
    }
    check(&next)?;
    Ok(next)
}

fn check_key(key: &str) -> Result<(), SessionError> {
    at_most(
        "An attribute key is too long.",
        "session_attribute_key_bytes",
        KEY_BYTES,
        key.len() as u64,
    )?;
    let mut bytes = key.bytes();
    let first = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit());
    let rest = bytes.all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
    });
    if first && rest {
        return Ok(());
    }
    Err(SessionError::InvalidParams(format!(
        "{key:?} isn't an attribute key: 1 to 64 of a-z, 0-9, '.', '_' and '-', starting with a \
         letter or digit"
    )))
}

fn check(attributes: &Attributes) -> Result<(), SessionError> {
    at_most(
        "A session holds too many attribute namespaces.",
        "session_attribute_namespaces",
        NAMESPACES,
        attributes.len() as u64,
    )?;
    for keys in attributes.values() {
        at_most(
            "A namespace holds too many attributes.",
            "session_attribute_keys",
            KEYS,
            keys.len() as u64,
        )?;
        for value in keys.values() {
            if let AttrValue::Text(text) = value {
                at_most(
                    "An attribute value is too long.",
                    "session_attribute_value_bytes",
                    VALUE_BYTES,
                    text.len() as u64,
                )?;
            }
        }
    }
    let encoded = serde_json::to_vec(attributes).map_err(|source| SessionError::Encode {
        what: "a session's attributes".to_owned(),
        source,
    })?;
    at_most(
        "A session's attributes are too large.",
        "session_attribute_bytes",
        TOTAL_BYTES,
        encoded.len() as u64,
    )
}

pub(crate) fn bound(value: &AttrValue) -> (&'static str, &dyn ToSql) {
    match value {
        AttrValue::Text(text) => ("string", text),
        AttrValue::Int(number) => ("int", number),
        AttrValue::Bool(flag) => ("bool", flag),
    }
}

pub(crate) fn mirror(
    tx: &Transaction<'_>,
    id: &str,
    attributes: &Attributes,
) -> Result<(), rusqlite::Error> {
    tx.prepare_cached("DELETE FROM session_attributes WHERE session_id = ?1")?
        .execute([id])?;
    let mut insert = tx.prepare_cached(
        "INSERT INTO session_attributes (session_id, namespace, key, kind, value) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
    )?;
    for (namespace, keys) in attributes {
        for (key, value) in keys {
            let (kind, value) = bound(value);
            insert.execute(params![id, namespace, key, kind, value])?;
        }
    }
    Ok(())
}

pub(crate) fn matches(
    conn: &Connection,
    id: &str,
    filter: &AttributeFilter,
) -> Result<bool, rusqlite::Error> {
    let (kind, value) = bound(&filter.value);
    conn.prepare_cached(
        "SELECT 1 FROM session_attributes WHERE session_id = ?1 AND namespace = ?2 AND key = ?3 \
         AND kind = ?4 AND value = ?5",
    )?
    .exists(params![id, filter.namespace, filter.key, kind, value])
}

#[cfg(test)]
mod tests {
    use super::*;
    use minicode_kernel::error::{BackendError, ErrorCode};

    fn limit(error: SessionError) -> String {
        let error = BackendError::from(error);
        assert_eq!(error.code, ErrorCode::LimitExceeded, "{}", error.message);
        error
            .limit
            .map(|limit| limit.to_string())
            .unwrap_or_default()
    }

    fn values(count: usize, value: impl Fn(usize) -> AttrValue) -> BTreeMap<String, AttrValue> {
        (0..count).map(|n| (format!("k{n}"), value(n))).collect()
    }

    #[test]
    fn each_limit_names_itself() {
        let owner = AppId::new("minibot");
        let int = |n: usize| AttrValue::Int(n as i64);
        assert!(created(owner, &values(32, int), None).is_ok());
        assert_eq!(
            limit(created(owner, &values(33, int), None).unwrap_err()),
            "session_attribute_keys=32, asked for 33"
        );
        let key = |len: usize| BTreeMap::from([("k".repeat(len), AttrValue::Bool(true))]);
        assert!(created(owner, &key(64), None).is_ok());
        assert_eq!(
            limit(created(owner, &key(65), None).unwrap_err()),
            "session_attribute_key_bytes=64, asked for 65"
        );
        let text =
            |len: usize| BTreeMap::from([("k".to_owned(), AttrValue::Text("x".repeat(len)))]);
        assert!(created(owner, &text(1_024), None).is_ok());
        assert_eq!(
            limit(created(owner, &text(1_025), None).unwrap_err()),
            "session_attribute_value_bytes=1024, asked for 1025"
        );
        let total = values(20, |_| AttrValue::Text("x".repeat(1_000)));
        let encoded =
            serde_json::to_vec(&Attributes::from([(app_namespace(owner), total.clone())]))
                .unwrap()
                .len();
        assert_eq!(
            limit(created(owner, &total, None).unwrap_err()),
            format!("session_attribute_bytes=16384, asked for {encoded}")
        );
        let spread = |count: usize| -> Attributes {
            (0..count)
                .map(|n| (format!("module:m{n}"), values(1, int)))
                .collect()
        };
        let patch = AttributePatch {
            namespace: "module:last".to_owned(),
            changes: BTreeMap::from([("k".to_owned(), Some(AttrValue::Bool(true)))]),
        };
        assert!(patched(&spread(7), &patch).is_ok());
        assert_eq!(
            limit(patched(&spread(8), &patch).unwrap_err()),
            "session_attribute_namespaces=8, asked for 9"
        );
    }

    #[test]
    fn a_key_has_one_shape() {
        for key in ["main", "0", "a.b_c-d"] {
            assert!(check_key(key).is_ok(), "{key}");
        }
        for key in ["", "Main", "_a", ".a", "module:agents", "a b", "é"] {
            let error = BackendError::from(check_key(key).unwrap_err());
            assert_eq!(error.code, ErrorCode::BadRequest, "{key}");
        }
    }

    #[test]
    fn removing_the_last_key_drops_its_namespace() {
        let start = Attributes::from([(
            "app:minibot".to_owned(),
            BTreeMap::from([("main".to_owned(), AttrValue::Bool(true))]),
        )]);
        let patch = AttributePatch {
            namespace: "app:minibot".to_owned(),
            changes: BTreeMap::from([("main".to_owned(), None)]),
        };
        assert!(patched(&start, &patch).unwrap().is_empty());
    }
}
