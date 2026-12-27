//! Google Gemini AI provider

use crate::services::ai::{
    AiProvider, AiProviderType, GeneratedCommitMessage, COMMIT_MESSAGE_PROMPT,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// Gemini generateContent request
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerateContentRequest {
    contents: Vec<Content>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system_instruction: Option<Content>,
    #[serde(skip_serializing_if = "Option::is_none")]
    generation_config: Option<GenerationConfig>,
}

/// Content block
#[derive(Serialize)]
struct Content {
    parts: Vec<Part>,
}

/// Part within content
#[derive(Serialize, Deserialize)]
struct Part {
    text: String,
}

/// Generation configuration
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GenerationConfig {
    max_output_tokens: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
}

/// Gemini generateContent response
#[derive(Deserialize)]
struct GenerateContentResponse {
    candidates: Option<Vec<Candidate>>,
}

/// Candidate in response
#[derive(Deserialize)]
struct Candidate {
    content: Option<CandidateContent>,
}

/// Content within a candidate
#[derive(Deserialize)]
struct CandidateContent {
    parts: Option<Vec<Part>>,
}

/// Available Gemini models
const GEMINI_MODELS: &[&str] = &[
    "gemini-3.5-flash-lite",
    "gemini-4-neon",
    "gemini-4-carbon",
    "gemini-4-hydrogen",
];

/// Google Gemini provider implementation
pub struct GeminiProvider {
    endpoint: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl GeminiProvider {
    /// Create a new Gemini provider
    pub fn new(endpoint: String, api_key: Option<String>) -> Self {
        Self {
            endpoint,
            api_key,
            client: super::build_ai_http_client(),
        }
    }

    /// Normalize the configured base URL, enforcing HTTPS for non-loopback hosts
    /// to prevent cleartext transmission of the API key.
    fn normalized_base_url(&self) -> String {
        let base = self.endpoint.trim().trim_end_matches('/');
        if let Ok(mut url) = reqwest::Url::parse(base) {
            let is_loopback = url
                .host_str()
                .is_some_and(|h| matches!(h, "127.0.0.1" | "localhost" | "[::1]"));
            if url.scheme() == "http" && !is_loopback {
                let _ = url.set_scheme("https");
            }
            return url.as_str().trim_end_matches('/').to_string();
        }
        if base
            .as_bytes()
            .get(..7)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"http://"))
        {
            format!("https://{}", &base[7..])
        } else {
            base.to_string()
        }
    }

    /// Build the generateContent endpoint URL for a given model.
    fn generate_url(&self, model: &str) -> String {
        format!(
            "{}/v1beta/models/{}:generateContent",
            self.normalized_base_url(),
            model
        )
    }

    /// Build the models list endpoint URL used for lightweight credential verification.
    fn models_url(&self) -> String {
        format!("{}/v1beta/models", self.normalized_base_url())
    }

    /// Build a POST request for a given model, attaching the API key via header
    /// so it is never leaked in URL query logs.
    fn build_request(&self, model: &str) -> reqwest::RequestBuilder {
        let url = self.generate_url(model);
        let key = self.api_key.as_deref().unwrap_or("");
        let builder = self
            .client
            .post(url)
            .header("content-type", "application/json");
        match super::sensitive_header(key) {
            Ok(header) => builder.header("x-goog-api-key", header),
            Err(_) => builder.header("x-goog-api-key", key),
        }
    }
}

#[async_trait]
impl AiProvider for GeminiProvider {
    fn provider_type(&self) -> AiProviderType {
        AiProviderType::GoogleGemini
    }

    fn name(&self) -> &str {
        "Google Gemini"
    }

    async fn is_available(&self) -> bool {
        self.api_key.is_some()
    }

    async fn verify_connection(&self) -> Result<bool, String> {
        let Some(api_key) = self.api_key.as_deref() else {
            return Ok(false);
        };
        let key_header = super::sensitive_header(api_key)?;

        let response = self
            .client
            .get(self.models_url())
            .header("x-goog-api-key", key_header)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to Gemini: {}", e))?;

        if response.status().is_success() {
            Ok(true)
        } else if response.status() == reqwest::StatusCode::BAD_REQUEST
            || response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            Ok(false)
        } else {
            Err(format!("Gemini API returned {}", response.status()))
        }
    }

    async fn list_models(&self) -> Result<Vec<String>, String> {
        Ok(GEMINI_MODELS.iter().map(|s| s.to_string()).collect())
    }

    async fn generate_commit_message(
        &self,
        diff: &str,
        model: Option<&str>,
    ) -> Result<GeneratedCommitMessage, String> {
        let model_name = model.unwrap_or(AiProviderType::GoogleGemini.default_model());

        let request_body = GenerateContentRequest {
            contents: vec![Content {
                parts: vec![Part {
                    text: format!("{}{}", COMMIT_MESSAGE_PROMPT, diff),
                }],
            }],
            system_instruction: None,
            generation_config: Some(GenerationConfig {
                max_output_tokens: 256,
                temperature: None,
            }),
        };

        let response = self
            .build_request(model_name)
            .json(&request_body)
            .timeout(std::time::Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to Gemini: {}", e))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Gemini API error ({}): {}", status, body));
        }

        let result: GenerateContentResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse Gemini response: {}", e))?;

        let content = result
            .candidates
            .as_ref()
            .and_then(|c| c.first())
            .and_then(|c| c.content.as_ref())
            .and_then(|c| c.parts.as_ref())
            .and_then(|p| p.first())
            .map(|p| p.text.clone())
            .ok_or("No response from Gemini")?;

        parse_commit_message(&content)
    }

    async fn generate_text(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        model: Option<&str>,
        max_tokens: Option<u32>,
    ) -> Result<String, String> {
        let model_name = model.unwrap_or(AiProviderType::GoogleGemini.default_model());

        let request_body = GenerateContentRequest {
            contents: vec![Content {
                parts: vec![Part {
                    text: user_prompt.to_string(),
                }],
            }],
            system_instruction: Some(Content {
                parts: vec![Part {
                    text: system_prompt.to_string(),
                }],
            }),
            generation_config: Some(GenerationConfig {
                max_output_tokens: max_tokens.unwrap_or(2048),
                temperature: None,
            }),
        };

        let response = self
            .build_request(model_name)
            .json(&request_body)
            .timeout(std::time::Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to Gemini: {}", e))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Gemini API error ({}): {}", status, body));
        }

        let result: GenerateContentResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse Gemini response: {}", e))?;

        result
            .candidates
            .as_ref()
            .and_then(|c| c.first())
            .and_then(|c| c.content.as_ref())
            .and_then(|c| c.parts.as_ref())
            .and_then(|p| p.first())
            .map(|p| p.text.trim().to_string())
            .ok_or_else(|| "No response from Gemini".to_string())
    }
}

/// Parse raw AI response into structured commit message
fn parse_commit_message(text: &str) -> Result<GeneratedCommitMessage, String> {
    let text = text.trim();

    // Remove any markdown code blocks if present
    let text = text
        .strip_prefix("```")
        .and_then(|s| s.strip_suffix("```"))
        .unwrap_or(text)
        .trim();

    let lines: Vec<&str> = text.lines().collect();

    if lines.is_empty() {
        return Err("Empty response from AI".to_string());
    }

    // First non-empty line is the summary
    let summary = lines
        .iter()
        .find(|l| !l.trim().is_empty())
        .map(|s| s.trim().to_string())
        .ok_or("No commit message generated")?;

    // Rest becomes the body (if there's content after a blank line)
    let body = if lines.len() > 2 {
        let body_start = lines
            .iter()
            .position(|l| l.trim().is_empty())
            .map(|i| i + 1)
            .unwrap_or(lines.len());

        if body_start < lines.len() {
            let body_text: String = lines[body_start..]
                .iter()
                .map(|s| s.trim())
                .collect::<Vec<_>>()
                .join("\n")
                .trim()
                .to_string();

            if !body_text.is_empty() {
                Some(body_text)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    Ok(GeneratedCommitMessage { summary, body })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;
    use tokio::net::TcpListener;

    async fn spawn_status_server(
        status_line: &'static str,
        extra_headers: &'static str,
    ) -> (String, tokio::sync::oneshot::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let raw_req = super::super::read_http_request_head(&mut socket).await;
                let _ = tx.send(raw_req);
                let response = format!(
                    "HTTP/1.1 {status_line}\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{}", addr), rx)
    }

    #[test]
    fn test_gemini_models() {
        assert!(GEMINI_MODELS.contains(&"gemini-3.5-flash-lite"));
        assert!(GEMINI_MODELS.contains(&"gemini-4-neon"));
        assert!(GEMINI_MODELS.contains(&"gemini-4-carbon"));
        assert!(GEMINI_MODELS.contains(&"gemini-4-hydrogen"));
        assert!(!GEMINI_MODELS.contains(&"gemini-2.0-flash"));
        assert!(!GEMINI_MODELS.contains(&"gemini-1.5-pro"));
    }

    #[tokio::test]
    async fn test_verify_connection_checks_credentials_against_models_endpoint() {
        let missing = GeminiProvider::new("http://127.0.0.1:1".to_string(), None);
        assert!(!missing.verify_connection().await.unwrap());

        let (ok_url, ok_req) = spawn_status_server("200 OK", "").await;
        let ok_provider = GeminiProvider::new(ok_url, Some("AIza-valid".to_string()));
        assert!(ok_provider.verify_connection().await.unwrap());
        let raw_req = ok_req.await.unwrap();
        assert!(raw_req.starts_with("GET /v1beta/models "));
        assert!(!raw_req.contains("key=AIza-valid"));
        assert!(raw_req
            .to_ascii_lowercase()
            .contains("x-goog-api-key: aiza-valid"));

        for status in ["400 Bad Request", "401 Unauthorized", "403 Forbidden"] {
            let (url, _) = spawn_status_server(status, "").await;
            let provider = GeminiProvider::new(url, Some("bad".to_string()));
            assert!(!provider.verify_connection().await.unwrap());
        }

        let (err_url, _) = spawn_status_server("500 Internal Server Error", "").await;
        let err_provider = GeminiProvider::new(err_url, Some("AIza-valid".to_string()));
        assert!(err_provider.verify_connection().await.is_err());

        // Redirects must never be followed (prevents leaking x-goog-api-key cross-host)
        let sink = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let sink_addr = sink.local_addr().unwrap();
        let sink_hit = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let sink_hit_clone = sink_hit.clone();
        let sink_task = tokio::spawn(async move {
            if sink.accept().await.is_ok() {
                sink_hit_clone.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        });
        let loc: &'static str =
            Box::leak(format!("Location: http://{}/steal\r\n", sink_addr).into_boxed_str());
        let (redir_url, _) = spawn_status_server("307 Temporary Redirect", loc).await;
        let redir_provider = GeminiProvider::new(redir_url, Some("AIza-secret".to_string()));
        assert!(redir_provider.verify_connection().await.is_err());
        sink_task.abort();
        assert!(!sink_hit.load(std::sync::atomic::Ordering::SeqCst));

        let unreachable =
            GeminiProvider::new("http://127.0.0.1:1".to_string(), Some("k".to_string()));
        assert!(unreachable.verify_connection().await.is_err());
    }

    #[test]
    fn test_parse_commit_message_simple() {
        let result = parse_commit_message("fix: correct typo in readme").unwrap();
        assert_eq!(result.summary, "fix: correct typo in readme");
        assert!(result.body.is_none());
    }

    #[test]
    fn test_parse_commit_message_with_body() {
        let result =
            parse_commit_message("feat: add user auth\n\nImplements JWT-based auth").unwrap();
        assert_eq!(result.summary, "feat: add user auth");
        assert_eq!(result.body.as_deref(), Some("Implements JWT-based auth"));
    }

    #[test]
    fn test_parse_commit_message_with_code_block() {
        let result = parse_commit_message("```\nfix: remove unused import\n```").unwrap();
        assert_eq!(result.summary, "fix: remove unused import");
    }

    #[test]
    fn test_parse_commit_message_empty() {
        let result = parse_commit_message("");
        assert!(result.is_err());
    }

    #[test]
    fn test_generate_url_enforces_https() {
        let provider = GeminiProvider::new(
            "http://generativelanguage.googleapis.com".to_string(),
            Some("test-key".to_string()),
        );
        let url = provider.generate_url("gemini-3.5-flash-lite");
        assert!(url.starts_with("https://"));
        assert!(url.contains("gemini-3.5-flash-lite"));
        // API key is not in the URL — it is sent in the x-goog-api-key header
        assert!(!url.contains("test-key"));
    }

    #[test]
    fn test_generate_url_preserves_https_and_allows_loopback() {
        let provider = GeminiProvider::new(
            "https://generativelanguage.googleapis.com".to_string(),
            Some("my-key".to_string()),
        );
        let url = provider.generate_url("gemini-4-neon");
        assert!(url.starts_with("https://"));
        assert!(url.contains("gemini-4-neon"));
        assert!(!url.contains("my-key"));

        let loopback = GeminiProvider::new("http://localhost:8080".to_string(), None);
        assert!(loopback.models_url().starts_with("http://localhost:8080/"));

        // Non-URL multi-byte UTF-8 endpoints where byte 7 is mid-character must not panic
        let multibyte = GeminiProvider::new("日本語テスト".to_string(), None);
        assert_eq!(multibyte.normalized_base_url(), "日本語テスト");

        let spoofed = GeminiProvider::new("http://localhost.example.com".to_string(), None);
        assert!(spoofed
            .models_url()
            .starts_with("https://localhost.example.com/"));

        // Uppercase scheme and leading whitespace must still upgrade to HTTPS
        let uppercase = GeminiProvider::new(
            "  HTTP://generativelanguage.googleapis.com/ ".to_string(),
            None,
        );
        assert_eq!(
            uppercase.models_url(),
            "https://generativelanguage.googleapis.com/v1beta/models"
        );

        // Generation requests must send API key via x-goog-api-key header, never query string
        let gen_provider = GeminiProvider::new(
            "https://generativelanguage.googleapis.com".to_string(),
            Some("AIza-gen-secret".to_string()),
        );
        let built = gen_provider
            .build_request("gemini-4-neon")
            .build()
            .expect("request builds");
        assert!(built.url().query().is_none());
        assert_eq!(
            built
                .headers()
                .get("x-goog-api-key")
                .and_then(|v| v.to_str().ok()),
            Some("AIza-gen-secret")
        );
        assert!(built
            .headers()
            .get("x-goog-api-key")
            .unwrap()
            .is_sensitive());
    }
}
