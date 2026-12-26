//! AI provider implementations

mod anthropic;
mod gemini;
mod github_copilot;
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
