//! `session/new` meta for goose — a pure function so both the shape and the
//! deliberate omissions can be pinned by tests.
//!
//! goose reads every *session* field at the TOP level of `_meta`. `client` is
//! what makes goose create a `SessionType::User` session; `provider` is
//! deliberately absent (it makes goose ignore `GOOSE_MODEL`).

use serde_json::{Map, Value};

#[derive(Debug, Clone, Default)]
pub struct NewSessionMetaOptions {
    /// Session name; without it goose keeps its "New Chat" placeholder.
    pub session_title: Option<String>,
    /// Exact extension set (`_meta.enabledExtensions`). When present goose
    /// REPLACES the profile's extensions; an empty array means "none at all".
    pub enabled_extensions: Option<Vec<Value>>,
    /// Client identifier; goose stores `SessionType::User` for any non-empty value.
    pub client: Option<String>,
}

pub fn new_session_meta(opts: NewSessionMetaOptions) -> Value {
    let mut map = Map::new();
    map.insert(
        "client".into(),
        Value::String(opts.client.unwrap_or_else(|| "rossii".into())),
    );
    if let Some(title) = opts.session_title {
        if !title.is_empty() {
            map.insert("sessionTitle".into(), Value::String(title));
        }
    }
    if let Some(extensions) = opts.enabled_extensions {
        map.insert("enabledExtensions".into(), Value::Array(extensions));
    }
    Value::Object(map)
}
