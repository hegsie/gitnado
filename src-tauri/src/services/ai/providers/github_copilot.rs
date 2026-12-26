//! GitHub Copilot AI provider
//!
//! Uses the GitHub Copilot OpenAI-compatible API (`api.githubcopilot.com`, or a
//! custom OpenAI-compatible gateway URL) authenticated with a GitHub token.

use crate::services::ai::{
    AiProvider, AiProviderType, GeneratedCommitMessage, COMMIT_MESSAGE_PROMPT,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// OpenAI-style chat completion request
#[derive(Serialize)]
struct ChatCompletionRequest {
    model: String,
    messages: Vec<ChatMessage>,
    max_tokens: u32,
    temperature: f32,
}

/// Chat message
#[derive(Serialize)]
struct ChatMessage {
    role: String,
    content: String,
}

/// Chat completion response
#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<ChatChoice>,
}

/// Chat choice
#[derive(Deserialize)]
struct ChatChoice {
    message: ResponseMessage,
}

/// Response message
#[derive(Deserialize)]
struct ResponseMessage {
    content: String,
}

/// GitHub Copilot available models (curated current selection)
const COPILOT_MODELS: &[&str] = &[
    "gpt-5.4-mini",
    "gpt-5.4-nano",
    "gpt-5.4",
    "claude-sonnet-5-6",
    "gemini-4-neon",
];

/// GitHub Copilot provider implementation
pub struct GithubCopilotProvider {
    endpoint: String,
    api_key: Option<String>,
    client: reqwest::Client,
}

impl GithubCopilotProvider {
    /// Create a new GitHub Copilot provider
    pub fn new(endpoint: String, api_key: Option<String>) -> Self {
        Self {
            endpoint,
            api_key,
            client: super::build_ai_http_client(),
        }
    }

    /// Build the chat completions endpoint URL
    fn chat_url(&self) -> String {
        format!("{}/chat/completions", self.endpoint.trim_end_matches('/'))
    }

    /// Build the models catalog endpoint URL used for lightweight token verification
    fn models_url(&self) -> String {
        format!("{}/models", self.endpoint.trim_end_matches('/'))
    }
}

#[async_trait]
impl AiProvider for GithubCopilotProvider {
    fn provider_type(&self) -> AiProviderType {
        AiProviderType::GithubCopilot
    }

    fn name(&self) -> &str {
        "GitHub Copilot"
    }

    async fn is_available(&self) -> bool {
        // GitHub Copilot requires a token
        self.api_key.is_some()
    }

    async fn verify_connection(&self) -> Result<bool, String> {
        let Some(api_key) = self.api_key.as_deref() else {
            return Ok(false);
        };
        let auth_header = super::sensitive_header(&format!("Bearer {}", api_key))?;

        let response = self
            .client
            .get(self.models_url())
            .header("Authorization", auth_header)
            .header("Copilot-Integration-Id", "gitnado")
            .header("Editor-Version", concat!("gitnado/", env!("CARGO_PKG_VERSION")))
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to GitHub Copilot: {}", e))?;

        if response.status().is_success() {
            Ok(true)
        } else if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            Ok(false)
        } else {
            Err(format!("GitHub Copilot API returned {}", response.status()))
        }
    }

    async fn list_models(&self) -> Result<Vec<String>, String> {
        // Return static list of known models
        Ok(COPILOT_MODELS.iter().map(|s| s.to_string()).collect())
    }

    async fn generate_commit_message(
        &self,
        diff: &str,
        model: Option<&str>,
    ) -> Result<GeneratedCommitMessage, String> {
        let api_key = self
            .api_key
            .as_ref()
            .ok_or("GitHub token not configured. Create a token at github.com/settings/tokens")?;
        let auth_header = super::sensitive_header(&format!("Bearer {}", api_key))?;

        let model_name = model.unwrap_or(AiProviderType::GithubCopilot.default_model());

        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: "You are a helpful assistant that generates concise git commit messages. Follow conventional commit format.".to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: format!("{}{}", COMMIT_MESSAGE_PROMPT, diff),
            },
        ];

        let request_body = ChatCompletionRequest {
            model: model_name.to_string(),
            messages,
            max_tokens: 256,
            temperature: 0.3,
        };

        let response = self
            .client
            .post(self.chat_url())
            .header("Authorization", auth_header)
            .header("Copilot-Integration-Id", "gitnado")
            .header("Editor-Version", concat!("gitnado/", env!("CARGO_PKG_VERSION")))
            .header("Content-Type", "application/json")
            .json(&request_body)
            .timeout(std::time::Duration::from_secs(60))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to GitHub Copilot: {}", e))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("GitHub Copilot API error ({}): {}", status, body));
        }

        let result: ChatCompletionResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse GitHub Copilot response: {}", e))?;

        let content = result
            .choices
            .first()
            .map(|c| c.message.content.clone())
            .ok_or("No response from GitHub Copilot")?;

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
            .ok_or("GitHub token not configured. Create a token at github.com/settings/tokens")?;
        let auth_header = super::sensitive_header(&format!("Bearer {}", api_key))?;

        let model_name = model.unwrap_or(AiProviderType::GithubCopilot.default_model());

        let messages = vec![
            ChatMessage {
                role: "system".to_string(),
                content: system_prompt.to_string(),
            },
            ChatMessage {
                role: "user".to_string(),
                content: user_prompt.to_string(),
            },
        ];

        let request_body = ChatCompletionRequest {
            model: model_name.to_string(),
            messages,
            max_tokens: max_tokens.unwrap_or(2048),
            temperature: 0.2,
        };

        let response = self
            .client
            .post(self.chat_url())
            .header("Authorization", auth_header)
            .header("Copilot-Integration-Id", "gitnado")
            .header("Editor-Version", concat!("gitnado/", env!("CARGO_PKG_VERSION")))
            .header("Content-Type", "application/json")
            .json(&request_body)
            .timeout(std::time::Duration::from_secs(120))
            .send()
            .await
            .map_err(|e| format!("Failed to connect to GitHub Copilot: {}", e))?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(format!("GitHub Copilot API error ({}): {}", status, body));
        }

        let result: ChatCompletionResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse GitHub Copilot response: {}", e))?;

        result
            .choices
            .first()
            .map(|c| c.message.content.trim().to_string())
            .ok_or_else(|| "No response from GitHub Copilot".to_string())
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
                    "HTTP/1.1 {status_line}\r\n{extra_headers}Content-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]"
                );
                let _ = socket.write_all(response.as_bytes()).await;
            }
        });
        (format!("http://{}", addr), rx)
    }

    #[test]
    fn test_copilot_models() {
        assert!(COPILOT_MODELS.contains(&"gpt-5.4-mini"));
        assert!(COPILOT_MODELS.contains(&"gpt-5.4-nano"));
        assert!(COPILOT_MODELS.contains(&"claude-sonnet-5-6"));
        assert!(COPILOT_MODELS.contains(&"gemini-4-neon"));
        assert!(!COPILOT_MODELS.contains(&"o1-preview"));
        assert!(!COPILOT_MODELS.contains(&"o1-mini"));
    }

    #[tokio::test]
    async fn test_verify_connection_checks_token_against_models_endpoint() {
        let missing = GithubCopilotProvider::new("http://127.0.0.1:1".to_string(), None);
        assert!(!missing.verify_connection().await.unwrap());

        let (ok_url, ok_req) = spawn_status_server("200 OK", "").await;
        let ok_provider = GithubCopilotProvider::new(ok_url, Some("ghp_valid".to_string()));
        assert!(ok_provider.verify_connection().await.unwrap());
        let raw_req = ok_req.await.unwrap();
        assert!(raw_req.starts_with("GET /models "));
        assert!(raw_req
            .to_ascii_lowercase()
            .contains("authorization: bearer ghp_valid"));

        for status in ["401 Unauthorized", "403 Forbidden"] {
            let (url, _) = spawn_status_server(status, "").await;
            let provider = GithubCopilotProvider::new(url, Some("bad".to_string()));
            assert!(!provider.verify_connection().await.unwrap());
        }

        let (err_url, _) = spawn_status_server("500 Internal Server Error", "").await;
        let err_provider = GithubCopilotProvider::new(err_url, Some("ghp_valid".to_string()));
        assert!(err_provider.verify_connection().await.is_err());

        // Redirects must never be followed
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
        let redir_provider =
            GithubCopilotProvider::new(redir_url, Some("ghp_secret".to_string()));
        assert!(redir_provider.verify_connection().await.is_err());
        sink_task.abort();
        assert!(!sink_hit.load(std::sync::atomic::Ordering::SeqCst));

        let unreachable =
            GithubCopilotProvider::new("http://127.0.0.1:1".to_string(), Some("t".to_string()));
        assert!(unreachable.verify_connection().await.is_err());
    }

    #[test]
    fn test_parse_commit_message() {
        let result = parse_commit_message("fix: correct typo").unwrap();
        assert_eq!(result.summary, "fix: correct typo");
        assert!(result.body.is_none());
    }
}
