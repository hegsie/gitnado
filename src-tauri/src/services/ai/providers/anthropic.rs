//! Anthropic Claude AI provider

use crate::services::ai::{
    AiProvider, AiProviderType, GeneratedCommitMessage, COMMIT_MESSAGE_PROMPT,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

const ANTHROPIC_VERSION: &str = "2023-06-01";

/// Anthropic messages API request
#[derive(Serialize)]
struct MessagesRequest {
    model: String,
    max_tokens: u32,
    messages: Vec<Message>,
    #[serde(skip_serializing_if = "Option::is_none")]
    system: Option<String>,
}

/// Message in the conversation
#[derive(Serialize)]
struct Message {
    role: String,
    content: String,
}

/// Anthropic messages API response
#[derive(Deserialize)]
struct MessagesResponse {
    content: Vec<ContentBlock>,
}

/// Content block in response
#[derive(Deserialize)]
struct ContentBlock {
    text: Option<String>,
}

/// Available Anthropic models
const ANTHROPIC_MODELS: &[&str] = &[
    "claude-haiku-5-5",
    "claude-sonnet-5-6",
    "claude-opus-5-6",
    "claude-fable-5-2",
];

/// Anthropic Claude provider implementation
pub struct AnthropicProvider {
    endpoint: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl AnthropicProvider {
    /// Create a new Anthropic provider
    pub fn new(endpoint: String, api_key: Option<String>) -> Self {
        Self {
            endpoint,
            api_key,
            client: super::build_ai_http_client(),
        }
    }

    /// Build the messages endpoint URL
    fn messages_url(&self) -> String {
        format!("{}/v1/messages", self.endpoint.trim_end_matches('/'))
    }

    /// Build the models endpoint URL used for lightweight credential verification
    fn models_url(&self) -> String {
        format!("{}/v1/models", self.endpoint.trim_end_matches('/'))
    }
}

#[async_trait]
impl AiProvider for AnthropicProvider {
    fn provider_type(&self) -> AiProviderType {
        AiProviderType::Anthropic
    }

    fn name(&self) -> &str {
        "Anthropic Claude"
    }

    async fn is_available(&self) -> bool {
        // Anthropic requires an API key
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
            .header("x-api-key", key_header)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to Anthropic: {}", e))?;

        if response.status().is_success() {
            Ok(true)
        } else if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            Ok(false)
        } else {
            Err(format!("Anthropic API returned {}", response.status()))
        }
    }

    async fn list_models(&self) -> Result<Vec<String>, String> {
        // Return curated list so opening Settings never fires an unprompted network probe.
        Ok(ANTHROPIC_MODELS.iter().map(|s| s.to_string()).collect())
    }

    async fn generate_commit_message(
        &self,
        diff: &str,
        model: Option<&str>,
    ) -> Result<GeneratedCommitMessage, String> {
        let api_key = self
            .api_key
            .as_ref()
            .ok_or("Anthropic API key not configured")?;

        let model_name = model.unwrap_or(AiProviderType::Anthropic.default_model());

        let request_body = MessagesRequest {
            model: model_name.to_string(),
            max_tokens: 256,
            messages: vec![Message {
                role: "user".to_string(),
                content: format!("{}{}", COMMIT_MESSAGE_PROMPT, diff),
            }],
            system: None,
        };

        let response = self
            .client
            .post(self.messages_url())
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("content-type", "application/json")
            .json(&request_body)
            .timeout(std::time::Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to Anthropic: {}", e))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Anthropic API error ({}): {}", status, body));
        }

        let result: MessagesResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse Anthropic response: {}", e))?;

        let content = result
            .content
            .first()
            .and_then(|c| c.text.clone())
            .ok_or("No response from Claude")?;

        // Parse the response
        parse_commit_message(&content)
    }

    async fn generate_text(
        &self,
        system_prompt: &str,
        user_prompt: &str,
        model: Option<&str>,
        max_tokens: Option<u32>,
    ) -> Result<String, String> {
        let api_key = self
            .api_key
            .as_ref()
            .ok_or("Anthropic API key not configured")?;

        let model_name = model.unwrap_or(AiProviderType::Anthropic.default_model());

        let request_body = MessagesRequest {
            model: model_name.to_string(),
            max_tokens: max_tokens.unwrap_or(2048),
            messages: vec![Message {
                role: "user".to_string(),
                content: user_prompt.to_string(),
            }],
            system: Some(system_prompt.to_string()),
        };

        let response = self
            .client
            .post(self.messages_url())
            .header("x-api-key", api_key)
            .header("anthropic-version", ANTHROPIC_VERSION)
            .header("content-type", "application/json")
            .json(&request_body)
            .timeout(std::time::Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to Anthropic: {}", e))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("Anthropic API error ({}): {}", status, body));
        }

        let result: MessagesResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse Anthropic response: {}", e))?;

        result
            .content
            .first()
            .and_then(|c| c.text.clone())
            .map(|t| t.trim().to_string())
            .ok_or_else(|| "No response from Claude".to_string())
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

    async fn spawn_status_server(
        status_line: &'static str,
        extra_headers: &'static str,
    ) -> (String, tokio::sync::oneshot::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = [0u8; 2048];
                let n = socket.read(&mut buf).await.unwrap_or(0);
                let _ = tx.send(String::from_utf8_lossy(&buf[..n]).into_owned());
                let response = format!(
                    "HTTP/1.1 {status_line}\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{}", addr), rx)
    }

    #[test]
    fn test_anthropic_models() {
        assert!(ANTHROPIC_MODELS.contains(&"claude-haiku-5-5"));
        assert!(ANTHROPIC_MODELS.contains(&"claude-sonnet-5-6"));
        assert!(ANTHROPIC_MODELS.contains(&"claude-opus-5-6"));
        assert!(ANTHROPIC_MODELS.contains(&"claude-fable-5-2"));
        // Guard against regressions to retired model ids that 404 at the API.
        assert!(!ANTHROPIC_MODELS.contains(&"claude-sonnet-4-20250514"));
    }

    #[test]
    fn test_default_model_is_current() {
        assert_eq!(
            AiProviderType::Anthropic.default_model(),
            "claude-haiku-5-5"
        );
    }

    #[tokio::test]
    async fn test_verify_connection_checks_credentials_against_models_endpoint() {
        let missing = AnthropicProvider::new("http://127.0.0.1:1".to_string(), None);
        assert_eq!(missing.verify_connection().await.unwrap(), false);

        let (ok_url, ok_req) = spawn_status_server("200 OK", "").await;
        let ok_provider = AnthropicProvider::new(ok_url, Some("sk-ant-valid".to_string()));
        assert_eq!(ok_provider.verify_connection().await.unwrap(), true);
        let raw_req = ok_req.await.unwrap();
        assert!(raw_req.starts_with("GET /v1/models "));
        let lower = raw_req.to_ascii_lowercase();
        assert!(lower.contains("x-api-key: sk-ant-valid"));
        assert!(lower.contains(&format!("anthropic-version: {}", ANTHROPIC_VERSION)));

        let (unauth_url, _) = spawn_status_server("401 Unauthorized", "").await;
        let unauth_provider = AnthropicProvider::new(unauth_url, Some("bad".to_string()));
        assert_eq!(unauth_provider.verify_connection().await.unwrap(), false);

        let (forbidden_url, _) = spawn_status_server("403 Forbidden", "").await;
        let forbidden_provider = AnthropicProvider::new(forbidden_url, Some("bad".to_string()));
        assert_eq!(forbidden_provider.verify_connection().await.unwrap(), false);

        let (err_url, _) = spawn_status_server("500 Internal Server Error", "").await;
        let err_provider = AnthropicProvider::new(err_url, Some("sk-ant-valid".to_string()));
        assert!(err_provider.verify_connection().await.is_err());

        // Redirects must never be followed (prevents leaking x-api-key cross-host)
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
        let (redir_url, _) = spawn_status_server("302 Found", loc).await;
        let redir_provider = AnthropicProvider::new(redir_url, Some("sk-ant-secret".to_string()));
        assert!(redir_provider.verify_connection().await.is_err());
        sink_task.abort();
        assert!(
            !sink_hit.load(std::sync::atomic::Ordering::SeqCst),
            "redirect target must not receive any connection or header"
        );

        let unreachable =
            AnthropicProvider::new("http://127.0.0.1:1".to_string(), Some("k".to_string()));
        assert!(unreachable.verify_connection().await.is_err());
    }

    #[test]
    fn test_parse_commit_message() {
        let result = parse_commit_message("fix: correct typo in readme").unwrap();
        assert_eq!(result.summary, "fix: correct typo in readme");
        assert!(result.body.is_none());
    }
}
