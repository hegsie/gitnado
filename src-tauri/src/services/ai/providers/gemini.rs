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
            client: reqwest::Client::new(),
        }
    }

    /// Normalize the configured base URL, enforcing HTTPS for non-loopback hosts
    /// to prevent cleartext transmission of the API key.
    fn normalized_base_url(&self) -> String {
        let base = self.endpoint.trim_end_matches('/');
        let is_loopback = reqwest::Url::parse(base)
            .ok()
            .and_then(|u| u.host_str().map(|h| matches!(h, "127.0.0.1" | "localhost" | "[::1]")))
            .unwrap_or(false);
        if base.starts_with("http://") && !is_loopback {
            base.replacen("http://", "https://", 1)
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
        self.client
            .post(url)
            .header("x-goog-api-key", key)
            .header("content-type", "application/json")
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

        let response = self
            .client
            .get(self.models_url())
            .header("x-goog-api-key", api_key)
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
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn spawn_status_server(status_line: &'static str) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 1024];
                let _ = socket.read(&mut buf).await;
                let response = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        format!("http://{}", addr)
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
        assert_eq!(missing.verify_connection().await.unwrap(), false);

        let ok_url = spawn_status_server("200 OK").await;
        let ok_provider = GeminiProvider::new(ok_url, Some("AIza-valid".to_string()));
        assert_eq!(ok_provider.verify_connection().await.unwrap(), true);

        for status in ["400 Bad Request", "401 Unauthorized", "403 Forbidden"] {
            let url = spawn_status_server(status).await;
            let provider = GeminiProvider::new(url, Some("bad".to_string()));
            assert_eq!(provider.verify_connection().await.unwrap(), false);
        }

        let err_url = spawn_status_server("500 Internal Server Error").await;
        let err_provider = GeminiProvider::new(err_url, Some("AIza-valid".to_string()));
        assert!(err_provider.verify_connection().await.is_err());

        let unreachable = GeminiProvider::new("http://127.0.0.1:1".to_string(), Some("k".to_string()));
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

        let spoofed = GeminiProvider::new("http://localhost.example.com".to_string(), None);
        assert!(spoofed.models_url().starts_with("https://localhost.example.com/"));
    }
}
