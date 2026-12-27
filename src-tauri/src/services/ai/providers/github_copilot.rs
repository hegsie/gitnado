//! GitHub Copilot AI provider
//!
//! Uses the GitHub Copilot API (`api.githubcopilot.com`, or a custom
//! OpenAI-compatible gateway URL). Against `api.githubcopilot.com`, exchanges
//! the configured GitHub token for a short-lived Copilot session token at
//! `https://api.github.com/copilot_internal/v2/token` and caches it until
//! expiry.

use crate::services::ai::{
    AiProvider, AiProviderType, GeneratedCommitMessage, COMMIT_MESSAGE_PROMPT,
};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::sync::Mutex;

/// GitHub internal endpoint that exchanges a GitHub token for a short-lived
/// Copilot session token accepted by `api.githubcopilot.com`.
pub const COPILOT_TOKEN_EXCHANGE_URL: &str = "https://api.github.com/copilot_internal/v2/token";

const EDITOR_VERSION: &str = concat!("gitnado/", env!("CARGO_PKG_VERSION"));
const EDITOR_PLUGIN_VERSION: &str = concat!("gitnado-copilot/", env!("CARGO_PKG_VERSION"));
const COPILOT_USER_AGENT: &str = concat!("Gitnado/", env!("CARGO_PKG_VERSION"));
const TOKEN_EXPIRY_MARGIN_SECS: u64 = 60;

/// Returns true when `endpoint` targets GitHub's official Copilot gateway and
/// therefore requires exchanging a GitHub token at [`COPILOT_TOKEN_EXCHANGE_URL`].
pub fn uses_github_token_exchange(endpoint: &str) -> bool {
    reqwest::Url::parse(endpoint.trim())
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.eq_ignore_ascii_case("api.githubcopilot.com"))
        })
        .unwrap_or(false)
}

#[derive(Deserialize)]
struct CopilotTokenResponse {
    token: String,
    expires_at: u64,
}

#[derive(Clone)]
struct CachedCopilotToken {
    token: String,
    expires_at: u64,
}

enum SessionTokenOutcome {
    Token(String),
    Unauthorized,
}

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

/// GitHub Copilot available Chat models (GA selection)
const COPILOT_MODELS: &[&str] = &[
    "gpt-6-luna",
    "gpt-6.1-terra",
    "gpt-6.2-sol",
    "gpt-6.3-astra",
    "claude-haiku-5.5",
    "claude-sonnet-5.5",
    "claude-opus-5.5",
    "gpt-5.3-codex",
];

/// GitHub Copilot provider implementation
pub struct GithubCopilotProvider {
    endpoint: String,
    api_key: Option<String>,
    token_exchange_url: Option<String>,
    cached_session: Mutex<Option<CachedCopilotToken>>,
    client: reqwest::Client,
}

impl GithubCopilotProvider {
    /// Create a new GitHub Copilot provider
    pub fn new(endpoint: String, api_key: Option<String>) -> Self {
        let token_exchange_url = if uses_github_token_exchange(&endpoint) {
            Some(COPILOT_TOKEN_EXCHANGE_URL.to_string())
        } else {
            None
        };
        Self {
            endpoint,
            api_key,
            token_exchange_url,
            cached_session: Mutex::new(None),
            client: super::build_ai_http_client(),
        }
    }

    #[cfg(test)]
    fn new_with_token_exchange(
        endpoint: String,
        token_exchange_url: String,
        api_key: Option<String>,
    ) -> Self {
        Self {
            endpoint,
            api_key,
            token_exchange_url: Some(token_exchange_url),
            cached_session: Mutex::new(None),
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

    fn now_secs() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    /// Resolve a bearer token for the Copilot gateway. When talking to
    /// `api.githubcopilot.com`, exchanges the stored GitHub token at
    /// `api.github.com/copilot_internal/v2/token` and caches the short-lived
    /// session token until expiry.
    async fn resolve_bearer_token(
        &self,
        github_token: &str,
        force_refresh: bool,
    ) -> Result<SessionTokenOutcome, String> {
        let Some(exchange_url) = self.token_exchange_url.as_deref() else {
            return Ok(SessionTokenOutcome::Token(github_token.to_string()));
        };

        let mut cache = self.cached_session.lock().await;
        if !force_refresh {
            if let Some(cached) = cache.as_ref() {
                if cached.expires_at > Self::now_secs().saturating_add(TOKEN_EXPIRY_MARGIN_SECS) {
                    return Ok(SessionTokenOutcome::Token(cached.token.clone()));
                }
            }
        } else {
            *cache = None;
        }

        crate::services::security::guard_endpoint(exchange_url).map_err(|e| e.to_string())?;
        let auth_header = super::sensitive_header(&format!("token {}", github_token))?;
        let response = self
            .client
            .get(exchange_url)
            .header("Authorization", auth_header)
            .header("Accept", "application/json")
            .header("Editor-Version", EDITOR_VERSION)
            .header("Editor-Plugin-Version", EDITOR_PLUGIN_VERSION)
            .header("User-Agent", COPILOT_USER_AGENT)
            .timeout(std::time::Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| format!("Failed to exchange GitHub Copilot token: {}", e))?;

        if response.status() == reqwest::StatusCode::UNAUTHORIZED
            || response.status() == reqwest::StatusCode::FORBIDDEN
        {
            *cache = None;
            return Ok(SessionTokenOutcome::Unauthorized);
        }
        if !response.status().is_success() {
            return Err(format!(
                "GitHub Copilot token exchange returned {}",
                response.status()
            ));
        }

        let payload: CopilotTokenResponse = response
            .json()
            .await
            .map_err(|e| format!("Failed to parse GitHub Copilot token response: {}", e))?;
        if payload.token.trim().is_empty() {
            return Err(
                "GitHub Copilot token exchange returned an empty session token".to_string(),
            );
        }

        *cache = Some(CachedCopilotToken {
            token: payload.token.clone(),
            expires_at: payload.expires_at,
        });
        Ok(SessionTokenOutcome::Token(payload.token))
    }

    async fn send_chat_completion(
        &self,
        request_body: &ChatCompletionRequest,
        timeout_secs: u64,
    ) -> Result<ChatCompletionResponse, String> {
        let github_token = self.api_key.as_deref().ok_or(
            "GitHub Copilot token not configured. Sign in with a GitHub account that has an active Copilot subscription.",
        )?;

        for attempt in 0..2 {
            let bearer = match self.resolve_bearer_token(github_token, attempt > 0).await? {
                SessionTokenOutcome::Token(t) => t,
                SessionTokenOutcome::Unauthorized => {
                    return Err(
                        "GitHub Copilot token exchange was rejected (401/403). Verify your GitHub token and Copilot subscription."
                            .to_string(),
                    );
                }
            };
            let auth_header = super::sensitive_header(&format!("Bearer {}", bearer))?;

            let response = self
                .client
                .post(self.chat_url())
                .header("Authorization", auth_header)
                .header("Copilot-Integration-Id", "gitnado")
                .header("Editor-Version", EDITOR_VERSION)
                .header("Editor-Plugin-Version", EDITOR_PLUGIN_VERSION)
                .header("Content-Type", "application/json")
                .json(request_body)
                .timeout(std::time::Duration::from_secs(timeout_secs))
                .send()
                .await
                .map_err(|e| format!("Failed to connect to GitHub Copilot: {}", e))?;

            if response.status() == reqwest::StatusCode::UNAUTHORIZED
                && self.token_exchange_url.is_some()
                && attempt == 0
            {
                continue;
            }

            if !response.status().is_success() {
                let status = response.status();
                let body = response.text().await.unwrap_or_default();
                return Err(format!("GitHub Copilot API error ({}): {}", status, body));
            }

            return response
                .json()
                .await
                .map_err(|e| format!("Failed to parse GitHub Copilot response: {}", e));
        }

        Err(
            "GitHub Copilot API returned 401 Unauthorized after refreshing session token"
                .to_string(),
        )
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
        let Some(github_token) = self.api_key.as_deref() else {
            return Ok(false);
        };

        for attempt in 0..2 {
            let bearer = match self.resolve_bearer_token(github_token, attempt > 0).await? {
                SessionTokenOutcome::Token(t) => t,
                SessionTokenOutcome::Unauthorized => return Ok(false),
            };
            let auth_header = super::sensitive_header(&format!("Bearer {}", bearer))?;

            let response = self
                .client
                .get(self.models_url())
                .header("Authorization", auth_header)
                .header("Copilot-Integration-Id", "gitnado")
                .header("Editor-Version", EDITOR_VERSION)
                .header("Editor-Plugin-Version", EDITOR_PLUGIN_VERSION)
                .timeout(std::time::Duration::from_secs(10))
                .send()
                .await
                .map_err(|e| format!("Failed to connect to GitHub Copilot: {}", e))?;

            if response.status().is_success() {
                return Ok(true);
            } else if response.status() == reqwest::StatusCode::UNAUTHORIZED
                && self.token_exchange_url.is_some()
                && attempt == 0
            {
                continue;
            } else if response.status() == reqwest::StatusCode::UNAUTHORIZED
                || response.status() == reqwest::StatusCode::FORBIDDEN
            {
                return Ok(false);
            } else {
                return Err(format!("GitHub Copilot API returned {}", response.status()));
            }
        }

        Ok(false)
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

        let result = self.send_chat_completion(&request_body, 60).await?;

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

        let result = self.send_chat_completion(&request_body, 120).await?;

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
        assert!(COPILOT_MODELS.contains(&"gpt-6-luna"));
        assert!(COPILOT_MODELS.contains(&"gpt-6.1-terra"));
        assert!(COPILOT_MODELS.contains(&"gpt-6.3-astra"));
        assert!(COPILOT_MODELS.contains(&"claude-sonnet-5.5"));
        assert!(!COPILOT_MODELS.contains(&"gpt-5.4-mini"));
        assert!(!COPILOT_MODELS.contains(&"gpt-5.4-nano"));
        assert!(!COPILOT_MODELS.contains(&"o1-preview"));
        assert!(!COPILOT_MODELS.contains(&"o1-mini"));
        assert!(uses_github_token_exchange("https://api.githubcopilot.com"));
        assert!(uses_github_token_exchange(
            "https://API.GITHUBCOPILOT.COM/v1"
        ));
        assert!(!uses_github_token_exchange(
            "https://proxy.corp.internal/v1"
        ));
    }

    #[tokio::test]
    async fn test_verify_connection_checks_token_against_models_endpoint() {
        let _guard = crate::services::security::test_support::no_policy();
        let missing = GithubCopilotProvider::new("http://127.0.0.1:1".to_string(), None);
        assert!(!missing.verify_connection().await.unwrap());

        let (ok_url, ok_req) = spawn_status_server("200 OK", "").await;
        let ok_provider = GithubCopilotProvider::new(ok_url, Some("ghp_valid".to_string()));
        assert!(ok_provider.verify_connection().await.unwrap());
        let raw_req = ok_req.await.unwrap();
        let lower = raw_req.to_ascii_lowercase();
        assert!(raw_req.starts_with("GET /models "));
        assert!(lower.contains("authorization: bearer ghp_valid"));
        assert!(lower.contains("editor-plugin-version:"));
        assert!(lower.contains("editor-version:"));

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
        let redir_provider = GithubCopilotProvider::new(redir_url, Some("ghp_secret".to_string()));
        assert!(redir_provider.verify_connection().await.is_err());
        sink_task.abort();
        assert!(!sink_hit.load(std::sync::atomic::Ordering::SeqCst));

        let unreachable =
            GithubCopilotProvider::new("http://127.0.0.1:1".to_string(), Some("t".to_string()));
        assert!(unreachable.verify_connection().await.is_err());
    }

    #[tokio::test]
    async fn test_session_token_exchange_caches_token_and_never_sends_raw_github_token_to_gateway()
    {
        let _guard = crate::services::security::test_support::no_policy();
        let exchange_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let exchange_addr = exchange_listener.local_addr().unwrap();
        let exchange_count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let exchange_count_bg = exchange_count.clone();
        let (ex_tx, ex_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let mut tx = Some(ex_tx);
            while let Ok((mut socket, _)) = exchange_listener.accept().await {
                let raw_req = super::super::read_http_request_head(&mut socket).await;
                exchange_count_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if let Some(sender) = tx.take() {
                    let _ = sender.send(raw_req);
                }
                let exp = GithubCopilotProvider::now_secs() + 1800;
                let body = format!(r#"{{"token":"tid=copilot_session_1","expires_at":{exp}}}"#);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let gateway_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let gateway_addr = gateway_listener.local_addr().unwrap();
        let captured_gateway_reqs = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let captured_bg = captured_gateway_reqs.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = gateway_listener.accept().await {
                let raw_req = super::super::read_http_request_head(&mut socket).await;
                captured_bg.lock().await.push(raw_req.clone());
                let body = if raw_req.starts_with("POST /chat/completions ") {
                    r#"{"choices":[{"message":{"content":"hello world"}}]}"#
                } else {
                    "[]"
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let provider = GithubCopilotProvider::new_with_token_exchange(
            format!("http://{}", gateway_addr),
            format!("http://{}/copilot_internal/v2/token", exchange_addr),
            Some("ghu_raw_github_oauth_token".to_string()),
        );

        assert!(provider.verify_connection().await.unwrap());
        let text = provider
            .generate_text("sys", "user", None, Some(64))
            .await
            .unwrap();
        assert_eq!(text, "hello world");

        // Token exchange ran exactly once (cached for generate_text)
        assert_eq!(exchange_count.load(std::sync::atomic::Ordering::SeqCst), 1);
        let exchange_req = ex_rx.await.unwrap().to_ascii_lowercase();
        assert!(exchange_req.starts_with("get /copilot_internal/v2/token "));
        assert!(exchange_req.contains("authorization: token ghu_raw_github_oauth_token"));
        assert!(exchange_req.contains("editor-plugin-version:"));

        let gw_reqs = captured_gateway_reqs.lock().await;
        assert_eq!(gw_reqs.len(), 2);
        for req in gw_reqs.iter() {
            let lower = req.to_ascii_lowercase();
            assert!(lower.contains("authorization: bearer tid=copilot_session_1"));
            assert!(!lower.contains("ghu_raw_github_oauth_token"));
            assert!(lower.contains("editor-plugin-version:"));
            assert!(lower.contains("copilot-integration-id: gitnado"));
        }

        // 401 from token exchange returns Ok(false) in verify_connection
        let (unauth_exchange_url, _) = spawn_status_server("401 Unauthorized", "").await;
        let bad_provider = GithubCopilotProvider::new_with_token_exchange(
            format!("http://{}", gateway_addr),
            unauth_exchange_url,
            Some("ghu_invalid".to_string()),
        );
        assert!(!bad_provider.verify_connection().await.unwrap());
    }

    #[tokio::test]
    async fn test_session_token_expiry_renewal_and_gateway_401_single_retry() {
        let _guard = crate::services::security::test_support::no_policy();

        // 1. Expiry-based renewal: first exchange returns an already-expiring token so the
        //    second call must re-exchange before hitting the gateway.
        let exp_exchange = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let exp_exchange_addr = exp_exchange.local_addr().unwrap();
        let exp_exchange_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let exp_exchange_calls_bg = exp_exchange_calls.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = exp_exchange.accept().await {
                let _ = super::super::read_http_request_head(&mut socket).await;
                let n = exp_exchange_calls_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                // Call 1 returns an expires_at inside the 60s safety window; call 2 returns a fresh token.
                let exp = if n == 1 {
                    GithubCopilotProvider::now_secs() + 10
                } else {
                    GithubCopilotProvider::now_secs() + 1800
                };
                let body = format!(r#"{{"token":"tid=exp_{n}","expires_at":{exp}}}"#);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let exp_gw = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let exp_gw_addr = exp_gw.local_addr().unwrap();
        let seen_tokens = std::sync::Arc::new(Mutex::new(Vec::<String>::new()));
        let seen_tokens_bg = seen_tokens.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = exp_gw.accept().await {
                let req = super::super::read_http_request_head(&mut socket).await;
                seen_tokens_bg.lock().await.push(req);
                let resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n[]";
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let exp_provider = GithubCopilotProvider::new_with_token_exchange(
            format!("http://{}", exp_gw_addr),
            format!("http://{}/copilot_internal/v2/token", exp_exchange_addr),
            Some("ghu_exp_test".to_string()),
        );
        assert!(exp_provider.verify_connection().await.unwrap());
        assert!(exp_provider.verify_connection().await.unwrap());
        assert_eq!(
            exp_exchange_calls.load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        {
            let reqs = seen_tokens.lock().await;
            assert!(reqs[0].to_ascii_lowercase().contains("bearer tid=exp_1"));
            assert!(reqs[1].to_ascii_lowercase().contains("bearer tid=exp_2"));
        }

        // 2. Gateway 401 triggers forced token refresh + single retry on both /models and /chat/completions
        let retry_exchange = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let retry_exchange_addr = retry_exchange.local_addr().unwrap();
        let retry_exchange_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let retry_exchange_calls_bg = retry_exchange_calls.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = retry_exchange.accept().await {
                let _ = super::super::read_http_request_head(&mut socket).await;
                let n =
                    retry_exchange_calls_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                let exp = GithubCopilotProvider::now_secs() + 1800;
                let body = format!(r#"{{"token":"tid=retry_{n}","expires_at":{exp}}}"#);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let retry_gw = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let retry_gw_addr = retry_gw.local_addr().unwrap();
        let retry_gw_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let retry_gw_calls_bg = retry_gw_calls.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = retry_gw.accept().await {
                let req = super::super::read_http_request_head(&mut socket).await;
                let lower = req.to_ascii_lowercase();
                retry_gw_calls_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (status, body) = if req.starts_with("GET /models ") {
                    if lower.contains("bearer tid=retry_1") {
                        ("401 Unauthorized", "stale")
                    } else {
                        ("200 OK", "[]")
                    }
                } else if lower.contains("bearer tid=retry_2") {
                    ("401 Unauthorized", "stale chat token")
                } else {
                    (
                        "200 OK",
                        r#"{"choices":[{"message":{"content":"retried ok"}}]}"#,
                    )
                };
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });

        let retry_provider = GithubCopilotProvider::new_with_token_exchange(
            format!("http://{}", retry_gw_addr),
            format!("http://{}/copilot_internal/v2/token", retry_exchange_addr),
            Some("ghu_retry_test".to_string()),
        );
        assert!(retry_provider.verify_connection().await.unwrap());
        let chat_out = retry_provider
            .generate_text("sys", "usr", None, Some(64))
            .await
            .unwrap();
        assert_eq!(chat_out, "retried ok");
        assert_eq!(
            retry_exchange_calls.load(std::sync::atomic::Ordering::SeqCst),
            3
        );
        assert_eq!(retry_gw_calls.load(std::sync::atomic::Ordering::SeqCst), 4);

        // 3. Repeated 401 on gateway does NOT loop: exchanges twice total (initial + 1 forced refresh)
        let always401_exchange = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let always401_exchange_addr = always401_exchange.local_addr().unwrap();
        let always401_exchange_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let always401_exchange_calls_bg = always401_exchange_calls.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = always401_exchange.accept().await {
                let _ = super::super::read_http_request_head(&mut socket).await;
                let n = always401_exchange_calls_bg
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
                    + 1;
                let exp = GithubCopilotProvider::now_secs() + 1800;
                let body = format!(r#"{{"token":"tid=bad_{n}","expires_at":{exp}}}"#);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        let always401_gw = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let always401_gw_addr = always401_gw.local_addr().unwrap();
        let always401_gw_calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let always401_gw_calls_bg = always401_gw_calls.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = always401_gw.accept().await {
                let _ = super::super::read_http_request_head(&mut socket).await;
                always401_gw_calls_bg.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let resp =
                    "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = socket.write_all(resp.as_bytes()).await;
            }
        });
        let always401_provider = GithubCopilotProvider::new_with_token_exchange(
            format!("http://{}", always401_gw_addr),
            format!(
                "http://{}/copilot_internal/v2/token",
                always401_exchange_addr
            ),
            Some("ghu_always401".to_string()),
        );
        assert!(!always401_provider.verify_connection().await.unwrap());
        assert_eq!(
            always401_exchange_calls.load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        assert_eq!(
            always401_gw_calls.load(std::sync::atomic::Ordering::SeqCst),
            2
        );
        assert!(always401_provider
            .generate_text("sys", "usr", None, Some(64))
            .await
            .is_err());
        // Cached tid=bad_2 hit 401 -> 1 forced refresh -> tid=bad_3 hit 401 -> stopped (3 total exchanges, 4 total gateway calls)
        assert_eq!(
            always401_exchange_calls.load(std::sync::atomic::Ordering::SeqCst),
            3
        );
        assert_eq!(
            always401_gw_calls.load(std::sync::atomic::Ordering::SeqCst),
            4
        );
    }

    #[test]
    fn test_parse_commit_message() {
        let result = parse_commit_message("fix: correct typo").unwrap();
        assert_eq!(result.summary, "fix: correct typo");
        assert!(result.body.is_none());
    }
}
