//! Tests for the OpenAI-compatible `/models` fetcher (`src/models.rs`).

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use rossii::models::{
    ApiModelInfo, fetch_models, models_url, parse_models_response,
};
use rossii::provider_config::ProviderInfo;

struct MockServer {
    base_url: String,
    requests: Arc<Mutex<Vec<String>>>,
}

fn spawn_server(status: u16, body: String) -> MockServer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    thread::spawn(move || {
        let Ok((mut stream, _)) = listener.accept() else {
            return;
        };
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            let Ok(read) = stream.read(&mut buffer) else {
                break;
            };
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        captured
            .lock()
            .unwrap()
            .push(String::from_utf8_lossy(&request).into_owned());
        let reason = match status {
            200 => "OK",
            401 => "Unauthorized",
            404 => "Not Found",
            _ => "Error",
        };
        let response = format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = stream.write_all(response.as_bytes());
    });
    MockServer {
        base_url: format!("http://{addr}/v1"),
        requests,
    }
}

fn provider(base_url: &str, auth_token: Option<&str>, api_key_env: Option<&str>) -> ProviderInfo {
    ProviderInfo {
        name: "custom_localai".into(),
        model: String::new(),
        engine: Some("openai".into()),
        base_url: Some(base_url.into()),
        auth_token: auth_token.map(str::to_string),
        api_key_env: api_key_env.map(str::to_string),
    }
}

#[test]
fn models_url_appends_v1_only_when_missing() {
    assert_eq!(
        models_url("http://127.0.0.1:9090/v1"),
        "http://127.0.0.1:9090/v1/models"
    );
    assert_eq!(
        models_url("http://127.0.0.1:9090/v1/"),
        "http://127.0.0.1:9090/v1/models"
    );
    assert_eq!(
        models_url("https://api.example.com/"),
        "https://api.example.com/v1/models"
    );
    assert_eq!(
        models_url("https://api.example.com/openai"),
        "https://api.example.com/openai/v1/models"
    );
}

#[test]
fn models_url_strips_chat_completions_suffix() {
    assert_eq!(
        models_url("https://routerai.ru/api/v1/chat/completions"),
        "https://routerai.ru/api/v1/models"
    );
    assert_eq!(
        models_url("https://routerai.ru/api/v1/chat/completions/"),
        "https://routerai.ru/api/v1/models"
    );
    assert_eq!(
        models_url("https://api.example.com/v1/completions"),
        "https://api.example.com/v1/models"
    );
}

#[test]
fn response_parsing_extracts_limits_and_vision() {
    let body = r#"{
        "data": [
            {"id": "z-model", "context_window": "65536",
             "architecture": {"modality": "text+image->text"}},
            {"id": "a-model", "context_length": 1048576, "supports_vision": true},
            {"id": "m-model", "architecture": {"input_modalities": ["Text", "IMAGE"]}},
            {"id": "t-model", "modality": "text->text", "supports_vision": false},
            {"id": "plain-model"},
            {"no_id": true}
        ]
    }"#;
    let models = parse_models_response(body).unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["a-model", "m-model", "plain-model", "t-model", "z-model"]
    );

    let by_id = |id: &str| models.iter().find(|m| m.id == id).unwrap();
    assert_eq!(
        by_id("a-model"),
        &ApiModelInfo {
            id: "a-model".into(),
            context_limit: Some(1_048_576),
            supports_vision: Some(true),
            supports_reasoning: None,
            input_modalities: None,
        }
    );
    assert_eq!(by_id("m-model").supports_vision, Some(true));
    assert_eq!(by_id("m-model").context_limit, None);
    assert_eq!(by_id("t-model").supports_vision, Some(false));
    assert_eq!(by_id("z-model").context_limit, Some(65_536));
    assert_eq!(by_id("z-model").supports_vision, Some(true));
    assert_eq!(by_id("plain-model").supports_vision, None);
    assert_eq!(by_id("plain-model").input_modalities, None);
    // The ready-made values are normalized to lowercase and de-duplicated.
    assert_eq!(
        by_id("m-model").input_modalities,
        Some(vec!["text".to_string(), "image".to_string()])
    );
    assert_eq!(by_id("t-model").input_modalities, Some(vec!["text".to_string()]));
    // `modality: text+image->text` yields the input side.
    assert_eq!(
        by_id("z-model").input_modalities,
        Some(vec!["text".to_string(), "image".to_string()])
    );
}

#[test]
fn parse_models_response_handles_missing_data() {
    assert!(parse_models_response("{}").unwrap().is_empty());
    assert!(parse_models_response(r#"{"data": []}"#).unwrap().is_empty());
    assert!(parse_models_response("not json").is_err());
}

#[tokio::test]
async fn fetch_models_requests_v1_models_with_bearer_and_parses_body() {
    let body = r#"{"data": [
        {"id": "ornith-1.5-35b-a3b-q4"},
        {"id": "qwen3", "context_limit": 32768, "supports_vision": true}
    ]}"#;
    let server = spawn_server(200, body.into());
    let provider = provider(&server.base_url, Some("sekret"), None);
    let models = fetch_models(&provider).await.unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].id, "ornith-1.5-35b-a3b-q4");
    assert_eq!(models[1].id, "qwen3");
    assert_eq!(models[1].context_limit, Some(32_768));
    assert_eq!(models[1].supports_vision, Some(true));

    let requests = server.requests.lock().unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert!(request.starts_with("GET /v1/models HTTP/1.1\r\n"), "{request}");
    let lower = request.to_lowercase();
    assert!(
        lower.contains("authorization: bearer sekret\r\n"),
        "Authorization header missing: {request}"
    );
}

#[tokio::test]
async fn fetch_models_without_key_sends_no_authorization_and_hints_on_401() {
    let server = spawn_server(401, r#"{"error":"unauthorized"}"#.into());
    let provider = provider(&server.base_url, None, None);
    let error = fetch_models(&provider).await.unwrap_err();
    assert!(error.contains("Authentication failed (HTTP 401)"), "{error}");
    assert!(error.contains("$CUSTOM_LOCALAI_API_KEY"), "{error}");
    assert!(error.contains("custom_providers/custom_localai.json"), "{error}");

    let requests = server.requests.lock().unwrap();
    let lower = requests[0].to_lowercase();
    assert!(!lower.contains("authorization:"), "{}", requests[0]);
}

#[tokio::test]
async fn fetch_models_with_key_reports_may_be_invalid() {
    let server = spawn_server(403, "forbidden".into());
    let provider = provider(&server.base_url, Some("bad-key"), Some("MY_CUSTOM_KEY"));
    let error = fetch_models(&provider).await.unwrap_err();
    assert!(error.contains("Authentication failed (HTTP 403)"), "{error}");
    assert!(error.contains("may be invalid or expired"), "{error}");
    assert!(error.contains("$MY_CUSTOM_KEY"), "{error}");
}

#[tokio::test]
async fn fetch_models_reports_http_errors_and_missing_base_url() {
    let server = spawn_server(404, "not found".into());
    let provider = provider(&server.base_url, None, None);
    let error = fetch_models(&provider).await.unwrap_err();
    assert_eq!(error, "HTTP 404: Not Found");

    let no_url = ProviderInfo {
        name: "local_ollama".into(),
        ..Default::default()
    };
    let error = fetch_models(&no_url).await.unwrap_err();
    assert!(error.contains("has no base_url"), "{error}");
}

#[tokio::test]
async fn fetch_models_reports_connection_failure() {
    // Bind and drop the listener to get a port nobody is listening on.
    let addr = {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let provider = provider(&format!("http://{addr}/v1"), None, None);
    let error = fetch_models(&provider).await.unwrap_err();
    assert!(!error.is_empty(), "connection failure should be reported");
}

#[tokio::test]
async fn fetch_models_follows_http_redirects() {
    // Bun's fetch follows redirects; curl only does with --location, so a
    // provider whose /v1/models redirects (http→https, trailing slash) has to
    // resolve too.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let Ok(read) = stream.read(&mut buffer) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            let first_line = String::from_utf8_lossy(&request)
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            let response = if first_line.starts_with("GET /v1/models ") {
                format!(
                    "HTTP/1.1 302 Found\r\nLocation: http://{addr}/v1/models/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                )
            } else if first_line.starts_with("GET /v1/models/ ") {
                let body = r#"{"data":[{"id":"redirected-model"}]}"#;
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
            } else {
                "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
            };
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let provider = provider(&format!("http://{addr}/v1"), None, None);
    let models = fetch_models(&provider).await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].id, "redirected-model");
}

#[test]
fn localai_capabilities_add_context_vision_and_reasoning() {
    let capabilities = r#"{"object":"list","data":[
        {"id":"qwen4-35b-a3b-gsq-iq2s","object":"model",
         "capabilities":["chat","vision","thinking"],
         "input_modalities":["text","image"],"context_size":65536},
        {"id":"plain-model","object":"model","capabilities":["chat"],
         "input_modalities":["text"],"context_size":0}
    ]}"#;
    let parsed = parse_models_response(capabilities).unwrap();
    let qwen = parsed.iter().find(|m| m.id == "qwen4-35b-a3b-gsq-iq2s").unwrap();
    assert_eq!(qwen.context_limit, Some(65_536));
    assert_eq!(qwen.supports_vision, Some(true));
    assert_eq!(qwen.supports_reasoning, Some(true));
    assert_eq!(qwen.input_modalities, Some(vec!["text".to_string(), "image".to_string()]));
    let plain = parsed.iter().find(|m| m.id == "plain-model").unwrap();
    assert_eq!(plain.context_limit, None, "context_size 0 means unknown");
    assert_eq!(plain.supports_vision, Some(false));
    assert_eq!(plain.supports_reasoning, Some(false));
    assert_eq!(plain.input_modalities, Some(vec!["text".to_string()]));
}

#[test]
fn parse_models_response_dedupes_and_lowercases_modalities() {
    let body = r#"{"data": [
        {"id": "dup", "architecture": {"input_modalities": ["TEXT", "text", "Image"]}},
        {"id": "empty", "architecture": {"input_modalities": []}},
        {"id": "weird", "modality": "text+audio->text"}
    ]}"#;
    let models = parse_models_response(body).unwrap();
    let by_id = |id: &str| models.iter().find(|m| m.id == id).unwrap();
    assert_eq!(
        by_id("dup").input_modalities,
        Some(vec!["text".to_string(), "image".to_string()])
    );
    assert_eq!(by_id("empty").input_modalities, None);
    assert_eq!(
        by_id("weird").input_modalities,
        Some(vec!["text".to_string(), "audio".to_string()])
    );
}

#[tokio::test]
async fn fetch_models_merges_localai_capabilities_when_list_has_no_metadata() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let Ok(read) = stream.read(&mut buffer) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let request_text = String::from_utf8_lossy(&request).into_owned();
            captured.lock().unwrap().push(request_text.clone());
            let first_line = request_text.lines().next().unwrap_or("");
            let body = if first_line.starts_with("GET /v1/models HTTP/1.1") {
                r#"{"data":[{"id":"qwen4-35b-a3b-gsq-iq2s"},{"id":"other"}]}"#
            } else if first_line.starts_with("GET /v1/models/capabilities HTTP/1.1") {
                r#"{"data":[{"id":"qwen4-35b-a3b-gsq-iq2s","capabilities":["chat","vision","thinking"],"input_modalities":["text","image"],"context_size":65536}]}"#
            } else {
                ""
            };
            let status = if body.is_empty() { "404 Not Found" } else { "200 OK" };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let provider = provider(&format!("http://{addr}/v1"), None, None);
    let models = fetch_models(&provider).await.unwrap();
    let qwen = models.iter().find(|m| m.id == "qwen4-35b-a3b-gsq-iq2s").unwrap();
    assert_eq!(qwen.context_limit, Some(65_536));
    assert_eq!(qwen.supports_vision, Some(true));
    assert_eq!(qwen.supports_reasoning, Some(true));
    assert_eq!(
        qwen.input_modalities,
        Some(vec!["text".to_string(), "image".to_string()])
    );
    let other = models.iter().find(|m| m.id == "other").unwrap();
    assert_eq!(other.context_limit, None);
    assert_eq!(other.supports_vision, None);
    assert_eq!(other.supports_reasoning, None);
    assert_eq!(other.input_modalities, None);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    assert!(requests[1].starts_with("GET /v1/models/capabilities HTTP/1.1"));
}

#[tokio::test]
async fn fetch_models_ignores_missing_capabilities_endpoint() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    thread::spawn(move || {
        for _ in 0..2 {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let Ok(read) = stream.read(&mut buffer) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let first_line = String::from_utf8_lossy(&request)
                .lines()
                .next()
                .unwrap_or("")
                .to_string();
            let (status, body) = if first_line.starts_with("GET /v1/models HTTP/1.1") {
                ("200 OK", r#"{"data":[{"id":"plain-model"}]}"#)
            } else {
                ("404 Not Found", r#"{"error":"not found"}"#)
            };
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let provider = provider(&format!("http://{addr}/v1"), None, None);
    let models = fetch_models(&provider).await.unwrap();
    assert_eq!(models.len(), 1);
    assert_eq!(models[0].context_limit, None);
}

#[tokio::test]
async fn fetch_models_skips_capabilities_when_list_already_reports_context() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let requests = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&requests);
    thread::spawn(move || {
        loop {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let Ok(read) = stream.read(&mut buffer) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let text = String::from_utf8_lossy(&request).into_owned();
            captured.lock().unwrap().push(text.clone());
            let first_line = text.lines().next().unwrap_or("");
            let body = if first_line.starts_with("GET /v1/models HTTP/1.1") {
                r#"{"data":[{"id":"a","context_limit":131072,"supports_vision":true},
                           {"id":"b","context_length":65536,"supports_vision":false}]}"#
            } else {
                r#"{"data":[{"id":"a","context_size":999}]}"#
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    let provider = provider(&format!("http://{addr}/v1"), None, None);
    let models = fetch_models(&provider).await.unwrap();
    assert_eq!(models.len(), 2);
    assert_eq!(models[0].context_limit, Some(131_072));
    assert_eq!(models[1].context_limit, Some(65_536));
    assert_eq!(requests.lock().unwrap().len(), 1, "must not call capabilities");
}
