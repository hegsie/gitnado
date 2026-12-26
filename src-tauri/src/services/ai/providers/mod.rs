//! AI provider implementations

mod anthropic;
mod gemini;
pub(crate) mod github_copilot;
mod local_inference;
mod ollama;
mod openai_compatible;

pub use anthropic::AnthropicProvider;
pub use gemini::GeminiProvider;
pub use github_copilot::GithubCopilotProvider;
pub use local_inference::{
    InferenceEngine, LoadedModelMeta, LocalInferenceProvider, LocalModelStatus,
};
pub use ollama::OllamaProvider;
pub use openai_compatible::OpenAiCompatibleProvider;

/// Build an HTTP client for AI providers that never follows redirects.
///
/// Disabling automatic redirects prevents cross-host redirects from forwarding
/// non-standard API key headers (`x-api-key`, `x-goog-api-key`) or 307/308 POST
/// bodies containing repository diffs to hosts outside the configured endpoint
/// and security allowlist.
pub(crate) fn build_ai_http_client() -> reqwest::Client {
    reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .expect("failed to build AI HTTP client")
}

/// Construct a sensitive HTTP header value so credentials are redacted in debug logs.
pub(crate) fn sensitive_header(value: &str) -> Result<reqwest::header::HeaderValue, String> {
    let mut header = reqwest::header::HeaderValue::from_str(value)
        .map_err(|_| "API key contains invalid header characters".to_string())?;
    header.set_sensitive(true);
    Ok(header)
}

#[cfg(test)]
pub(crate) async fn read_http_request_head(socket: &mut tokio::net::TcpStream) -> String {
    use tokio::io::AsyncReadExt;

    let mut received = Vec::with_capacity(1024);
    let mut chunk = [0u8; 512];
    loop {
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                received.extend_from_slice(&chunk[..n]);
                if received.windows(4).any(|w| w == b"\r\n\r\n") || received.len() >= 16384 {
                    break;
                }
            }
        }
    }
    String::from_utf8_lossy(&received).into_owned()
}
