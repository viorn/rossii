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
        }
    );
    assert_eq!(by_id("m-model").supports_vision, Some(true));
    assert_eq!(by_id("m-model").context_limit, None);
    assert_eq!(by_id("t-model").supports_vision, Some(false));
    assert_eq!(by_id("z-model").context_limit, Some(65_536));
    assert_eq!(by_id("z-model").supports_vision, Some(true));
    assert_eq!(by_id("plain-model").supports_vision, None);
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
