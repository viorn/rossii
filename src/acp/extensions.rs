//! Parsing of goose extension specs into ACP MCP-server objects and goose's
//! typed `_meta.enabledExtensions` list.

use std::collections::{BTreeMap, HashSet};

use serde_json::{Value, json};
use url::Url;

// ─── ACP McpServer shapes ────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpEnvVariable {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerStdio {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub env: Vec<McpEnvVariable>,
}

impl McpServerStdio {
    pub fn to_json(&self) -> Value {
        json!({
            "type": "stdio",
            "name": self.name,
            "command": self.command,
            "args": self.args,
            "env": self.env.iter().map(|e| json!({"name": e.name, "value": e.value})).collect::<Vec<_>>(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpServerHttp {
    pub name: String,
    pub url: String,
    pub headers: Option<Vec<McpEnvVariable>>,
}

impl McpServerHttp {
    pub fn to_json(&self) -> Value {
        let mut map = serde_json::Map::new();
        map.insert("type".into(), json!("http"));
        map.insert("name".into(), json!(self.name));
        map.insert("url".into(), json!(self.url));
        if let Some(headers) = &self.headers {
            map.insert(
                "headers".into(),
                json!(
                    headers
                        .iter()
                        .map(|h| json!({"name": h.name, "value": h.value}))
                        .collect::<Vec<_>>()
                ),
            );
        }
        Value::Object(map)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpServer {
    Stdio(McpServerStdio),
    Http(McpServerHttp),
}

impl McpServer {
    pub fn name(&self) -> &str {
        match self {
            McpServer::Stdio(server) => &server.name,
            McpServer::Http(server) => &server.name,
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            McpServer::Stdio(server) => server.to_json(),
            McpServer::Http(server) => server.to_json(),
        }
    }
}

// ─── Naming helpers ──────────────────────────────────────────────────────────

/// Sanitize a human-readable string into an MCP server name.
fn sanitize_name(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = replaced.trim_matches('-');
    let mut out = String::with_capacity(trimmed.len());
    let mut prev_dash = false;
    for c in trimmed.chars() {
        if c == '-' {
            if !prev_dash {
                out.push('-');
            }
            prev_dash = true;
        } else {
            out.push(c);
            prev_dash = false;
        }
    }
    out
}

/// Derive an MCP server name from a command path (basename, sanitized).
pub fn command_to_name(command: &str) -> String {
    let base = command
        .split(|c| c == '/' || c == '\\')
        .next_back()
        .unwrap_or(command);
    let sanitized = sanitize_name(base);
    if sanitized.is_empty() {
        "extension".into()
    } else {
        sanitized
    }
}

/// Derive an MCP server name from a URL (host + path, sanitized).
pub fn http_to_name(url: &str) -> String {
    match Url::parse(url) {
        Ok(parsed) => {
            let mut host = parsed.host_str().unwrap_or("").to_string();
            if let Some(port) = parsed.port() {
                host.push(':');
                host.push_str(&port.to_string());
            }
            let path = parsed.path().trim_end_matches('/');
            let sanitized = sanitize_name(&format!("{host}{path}"));
            if sanitized.is_empty() {
                "http-extension".into()
            } else {
                sanitized
            }
        }
        Err(_) => command_to_name(url),
    }
}

/// Split the optional `name:` prefix off a stdio spec.
pub fn split_name_prefix(spec: &str) -> (Option<String>, String) {
    let Some(colon) = spec.find(':') else {
        return (None, spec.to_string());
    };
    if colon == 0 {
        return (None, spec.to_string());
    }
    let prefix = &spec[..colon];
    let after = &spec[colon + 1..];

    // URL scheme (`https://…`) — never a name.
    if after.starts_with("//") {
        return (None, spec.to_string());
    }
    // Windows drive path (`C:\…` / `C:/…`).
    if prefix.chars().count() == 1 && (after.starts_with('\\') || after.starts_with('/')) {
        return (None, spec.to_string());
    }
    // The prefix must be a bare identifier (no spaces/slashes/braces).
    let is_identifier = prefix
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-');
    if !is_identifier {
        return (None, spec.to_string());
    }

    (Some(prefix.to_string()), after.trim().to_string())
}

// ─── Parsers ─────────────────────────────────────────────────────────────────

fn is_env_assignment(token: &str) -> bool {
    let Some(eq) = token.find('=') else {
        return false;
    };
    eq > 0
        && token[..eq]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Parse a goose stdio spec `[name:]ENV=val cmd args...`.
pub fn parse_stdio_spec(spec: &str) -> Option<McpServerStdio> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (name, rest) = split_name_prefix(trimmed);
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    let mut env = Vec::new();
    let mut i = 0;
    while i < tokens.len() && is_env_assignment(tokens[i]) {
        if let Some(eq) = tokens[i].find('=') {
            env.push(McpEnvVariable {
                name: tokens[i][..eq].to_string(),
                value: tokens[i][eq + 1..].to_string(),
            });
        }
        i += 1;
    }
    if i >= tokens.len() {
        return None;
    }
    let command = tokens[i].to_string();
    let args = tokens[i + 1..].iter().map(|s| s.to_string()).collect();
    let server_name = name.unwrap_or_else(|| command_to_name(&command));
    Some(McpServerStdio {
        name: server_name,
        command,
        args,
        env,
    })
}

/// Parse a goose streamable-http spec `url timeout=N`.
pub fn parse_http_spec(spec: &str) -> Option<McpServerHttp> {
    let url = spec.split_whitespace().next()?;
    Some(McpServerHttp {
        name: http_to_name(url),
        url: url.to_string(),
        headers: None,
    })
}

// ─── Building the `mcpServers` array ─────────────────────────────────────────

fn unique_name(name: &str, used: &mut HashSet<String>) -> String {
    if used.insert(name.to_string()) {
        return name.to_string();
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{name}-{suffix}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

/// Build the ACP `session/new.mcpServers` payload from raw set specs.
pub fn build_mcp_servers(stdio: &[String], http: &[String]) -> Vec<McpServer> {
    let mut used = HashSet::new();
    let mut servers = Vec::new();

    for spec in stdio {
        if let Some(mut server) = parse_stdio_spec(spec) {
            server.name = unique_name(&server.name, &mut used);
            servers.push(McpServer::Stdio(server));
        }
    }
    for spec in http {
        if let Some(mut server) = parse_http_spec(spec) {
            server.name = unique_name(&server.name, &mut used);
            servers.push(McpServer::Http(server));
        }
    }

    servers
}

// ─── Building `_meta.enabledExtensions` ──────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct GooseExtensionSpecs {
    pub builtins: Vec<String>,
    pub stdio: Vec<String>,
    pub http: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GooseExtensionsPlan {
    /// Typed list for `session/new._meta.enabledExtensions`. An EMPTY array is
    /// meaningful (`--no-profile` semantics).
    pub extensions: Vec<Value>,
    /// Specs that cannot be expressed in `enabledExtensions`.
    pub unsupported: Vec<String>,
}

/// Name an extension is stored under, used for diffs and remove requests.
pub fn extension_name(extension: &Value) -> String {
    if extension.get("type").and_then(Value::as_str) == Some("mcp") {
        extension
            .get("server")
            .and_then(|server| server.get("name"))
            .and_then(Value::as_str)
            .map(str::to_string)
            .unwrap_or_else(|| "mcp".into())
    } else {
        extension
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string()
    }
}

/// Name of a listed extension entry (`_goose/unstable/session/extensions/list`).
pub fn listed_extension_name(entry: &Value) -> Option<String> {
    let ext = entry.get("extension");
    if let Some(name) = ext
        .and_then(|e| e.get("server"))
        .and_then(|s| s.get("name"))
        .and_then(Value::as_str)
    {
        return Some(name.to_string());
    }
    if let Some(name) = ext.and_then(|e| e.get("name")).and_then(Value::as_str) {
        return Some(name.to_string());
    }
    entry
        .get("name")
        .and_then(Value::as_str)
        .or_else(|| entry.get("extensionKey").and_then(Value::as_str))
        .map(str::to_string)
}

/// Key goose uses to remove this entry (falls back to the name).
pub fn listed_extension_key(entry: &Value) -> Option<String> {
    entry
        .get("extensionKey")
        .and_then(Value::as_str)
        .map(str::to_string)
        .or_else(|| listed_extension_name(entry))
}

/// Build the `_meta.enabledExtensions` payload for a session set.
pub fn plan_goose_extensions(specs: GooseExtensionSpecs) -> GooseExtensionsPlan {
    let mut used = HashSet::new();
    let mut extensions = Vec::new();
    let mut unsupported = Vec::new();

    for name in specs.builtins {
        if name.is_empty() || !used.insert(name.clone()) {
            continue;
        }
        extensions.push(json!({"type": "builtin", "name": name}));
    }

    for spec in specs.stdio {
        let Some(mut server) = parse_stdio_spec(&spec) else {
            continue;
        };
        if !server.env.is_empty() {
            // goose rejects inline env values in its extension API; keep the
            // server on the `mcpServers` channel.
            unsupported.push(spec);
            continue;
        }
        server.name = unique_name(&server.name, &mut used);
        extensions.push(json!({"type": "mcp", "server": McpServer::Stdio(server).to_json()}));
    }

    for spec in specs.http {
        let Some(mut server) = parse_http_spec(&spec) else {
            continue;
        };
        server.name = unique_name(&server.name, &mut used);
        extensions.push(json!({"type": "mcp", "server": McpServer::Http(server).to_json()}));
    }

    GooseExtensionsPlan {
        extensions,
        unsupported,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemovedExtension {
    pub name: String,
    pub key: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExtensionDiff {
    pub add: Vec<Value>,
    pub remove: Vec<RemovedExtension>,
}

/// Compare the desired extension list with what a session actually has.
/// Matching is by extension NAME, removals use the key goose expects.
pub fn diff_extensions(expected: &[Value], actual: &[Value]) -> ExtensionDiff {
    let mut wanted: Vec<(String, Value)> = Vec::new();
    for extension in expected {
        let name = extension_name(extension);
        if let Some(existing) = wanted.iter_mut().find(|(n, _)| *n == name) {
            existing.1 = extension.clone();
        } else {
            wanted.push((name, extension.clone()));
        }
    }

    let mut present: Vec<(String, String)> = Vec::new();
    for entry in actual {
        let Some(name) = listed_extension_name(entry) else {
            continue;
        };
        let key = listed_extension_key(entry).unwrap_or_else(|| name.clone());
        if let Some(existing) = present.iter_mut().find(|(n, _)| *n == name) {
            existing.1 = key;
        } else {
            present.push((name, key));
        }
    }

    let add = wanted
        .iter()
        .filter(|(name, _)| !present.iter().any(|(p, _)| p == name))
        .map(|(_, extension)| extension.clone())
        .collect();
    let remove = present
        .iter()
        .filter(|(name, _)| !wanted.iter().any(|(w, _)| w == name))
        .map(|(name, key)| RemovedExtension {
            name: name.clone(),
            key: key.clone(),
        })
        .collect();

    ExtensionDiff { add, remove }
}

/// One entry of goose's config.yaml `extensions:` map.
#[derive(Debug, Clone, Default)]
pub struct ProfileExtensionEntry {
    pub key: String,
    pub name: String,
    pub ext_type: String,
    pub enabled: bool,
    pub cmd: Option<String>,
    pub args: Option<Vec<String>>,
    pub envs: Option<BTreeMap<String, String>>,
    pub uri: Option<String>,
    pub headers: Option<BTreeMap<String, String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnsupportedExtension {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ProfileExtensionsPlan {
    pub extensions: Vec<Value>,
    pub unsupported: Vec<UnsupportedExtension>,
}

/// Rebuild the Default profile (goose's enabled extensions from config.yaml)
/// as a typed extension list.
pub fn plan_profile_extensions(entries: &[ProfileExtensionEntry]) -> ProfileExtensionsPlan {
    let mut used = HashSet::new();
    let mut extensions = Vec::new();
    let mut unsupported = Vec::new();
    let display_name = |entry: &ProfileExtensionEntry| -> String {
        if entry.name.is_empty() {
            entry.key.clone()
        } else {
            entry.name.clone()
        }
    };

    for entry in entries {
        if !entry.enabled {
            continue;
        }
        let raw_type = if entry.ext_type.is_empty() {
            "stdio"
        } else {
            entry.ext_type.as_str()
        };
        let kind = raw_type.to_lowercase();

        if kind == "builtin" || kind == "platform" {
            let name = display_name(entry);
            if name.is_empty() || !used.insert(name.clone()) {
                continue;
            }
            extensions.push(json!({"type": kind, "name": name}));
            continue;
        }

        if kind == "streamable_http" || kind == "streamable-http" {
            let Some(uri) = entry.uri.as_deref().filter(|s| !s.is_empty()) else {
                unsupported.push(UnsupportedExtension {
                    name: display_name(entry),
                    reason: "no \"uri\"".into(),
                });
                continue;
            };
            let name = unique_name(&display_name(entry), &mut used);
            let headers: Vec<Value> = entry
                .headers
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|(name, value)| json!({"name": name, "value": value}))
                .collect();
            extensions.push(json!({
                "type": "mcp",
                "server": {
                    "type": "http",
                    "name": name,
                    "url": uri,
                    "headers": headers,
                }
            }));
            continue;
        }

        if kind == "stdio" {
            let envs = entry.envs.as_ref().map(|e| e.len()).unwrap_or(0);
            if envs > 0 {
                unsupported.push(UnsupportedExtension {
                    name: display_name(entry),
                    reason: "inline env values".into(),
                });
                continue;
            }
            let Some(cmd) = entry.cmd.as_deref().filter(|s| !s.is_empty()) else {
                unsupported.push(UnsupportedExtension {
                    name: display_name(entry),
                    reason: "no \"cmd\"".into(),
                });
                continue;
            };
            let name = unique_name(&display_name(entry), &mut used);
            let args = entry.args.clone().unwrap_or_default();
            extensions.push(json!({
                "type": "mcp",
                "server": {
                    "type": "stdio",
                    "name": name,
                    "command": cmd,
                    "args": args,
                    "env": [],
                }
            }));
            continue;
        }

        unsupported.push(UnsupportedExtension {
            name: display_name(entry),
            reason: format!("unsupported type \"{}\"", entry.ext_type),
        });
    }

    ProfileExtensionsPlan {
        extensions,
        unsupported,
    }
}
