//! Shared HTTP client construction, security gate validation, and response
//! error mapping for Git hosting provider integrations (GitHub, GitLab,
//! Bitbucket, Azure DevOps).

use std::time::Duration;

use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

use crate::error::{GitnadoError, Result};

/// Default User-Agent header sent on outbound provider HTTP requests when
/// a request does not override it.
pub const DEFAULT_PROVIDER_USER_AGENT: &str = "Gitnado/1.0";

/// Default timeout (in seconds) for outbound provider HTTP requests.
pub const DEFAULT_PROVIDER_TIMEOUT_SECS: u64 = 30;

/// Enforce offline mode and the remote host allowlist for an outbound URL.
pub fn ensure_url_allowed(url: &str) -> Result<()> {
    crate::services::security::guard_url(url)
}

fn same_origin(a: &reqwest::Url, b: &reqwest::Url) -> bool {
    a.scheme().eq_ignore_ascii_case(b.scheme())
        && a.host_str()
            .zip(b.host_str())
            .is_some_and(|(ha, hb)| ha.eq_ignore_ascii_case(hb))
        && a.port_or_known_default() == b.port_or_known_default()
}

fn guarded_redirect_policy() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= 10 {
            return attempt.error("too many redirects");
        }
        if let Some(origin) = attempt.previous().first() {
            if !same_origin(origin, attempt.url()) {
                return attempt.error("cross-origin redirect blocked");
            }
        }
        if let Err(err) = ensure_url_allowed(attempt.url().as_str()) {
            return attempt.error(err);
        }
        attempt.follow()
    })
}

/// Construct a configured `reqwest::Client` with the standard provider
/// timeout (`DEFAULT_PROVIDER_TIMEOUT_SECS`), user agent
/// (`DEFAULT_PROVIDER_USER_AGENT`), and a redirect policy that enforces the
/// host allowlist and blocks cross-origin credential forwarding.
pub fn build_provider_http_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(DEFAULT_PROVIDER_TIMEOUT_SECS))
        .user_agent(DEFAULT_PROVIDER_USER_AGENT)
        .redirect(guarded_redirect_policy())
        .build()
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to build HTTP client: {}", e)))
}

/// Validate `url` against the security gate and build a provider HTTP client.
pub fn build_guarded_provider_http_client(url: &str) -> Result<reqwest::Client> {
    ensure_url_allowed(url)?;
    build_provider_http_client()
}

/// Build an HTTP `Basic <base64(username:password)>` `Authorization` header value.
pub fn basic_auth_header(username: &str, password: &str) -> String {
    let credentials = format!("{}:{}", username, password);
    format!("Basic {}", BASE64.encode(credentials.as_bytes()))
}

/// Build an HTTP `Bearer <token>` `Authorization` header value.
pub fn bearer_auth_header(token: &str) -> String {
    format!("Bearer {}", token)
}

/// How a provider's JSON API is signed in to.
pub enum Auth {
    /// A complete `Authorization` header value.
    Header(String),
    /// GitHub's REST and GraphQL APIs, which also want a media type and version.
    GitHub(String),
    /// OAuth tokens go in `Authorization`, personal ones in `PRIVATE-TOKEN`;
    /// they cannot be told apart, so the second is tried when the first is
    /// refused, as everywhere else in `gitlab.rs`.
    GitLab(String),
}

/// Send a request and return its status, headers and JSON body (`Null` when
/// the body is not JSON). Offline mode and the host allowlist are enforced
/// here, against `base`.
pub async fn send_json(
    label: &str,
    base: &str,
    auth: &Auth,
    method: reqwest::Method,
    url: &str,
    body: Option<&serde_json::Value>,
) -> Result<(
    reqwest::StatusCode,
    reqwest::header::HeaderMap,
    serde_json::Value,
)> {
    let client = build_guarded_provider_http_client(base)?;
    ensure_url_allowed(url)?;
    let attempt = |header: &'static str, value: String| {
        let mut request = client.request(method.clone(), url).header(header, value);
        if matches!(auth, Auth::GitHub(_)) {
            request = request
                .header("Accept", "application/vnd.github+json")
                .header("X-GitHub-Api-Version", "2022-11-28");
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        request.send()
    };
    let failed =
        |e: reqwest::Error| GitnadoError::OperationFailed(format!("Could not reach {label}: {e}"));
    let response = match auth {
        Auth::Header(value) => attempt("Authorization", value.clone())
            .await
            .map_err(failed)?,
        Auth::GitHub(token) => attempt("Authorization", bearer_auth_header(token))
            .await
            .map_err(failed)?,
        Auth::GitLab(token) => {
            let first = attempt("Authorization", bearer_auth_header(token))
                .await
                .map_err(failed)?;
            if first.status() == reqwest::StatusCode::UNAUTHORIZED {
                attempt("PRIVATE-TOKEN", token.clone())
                    .await
                    .map_err(failed)?
            } else {
                first
            }
        }
    };
    let status = response.status();
    let headers = response.headers().clone();
    let raw = match response.text().await {
        Ok(text) => text,
        Err(e)
            if status.is_success()
                && status != reqwest::StatusCode::NON_AUTHORITATIVE_INFORMATION =>
        {
            return Err(GitnadoError::OperationFailed(format!(
                "Could not read response from {label}: {e}"
            )));
        }
        Err(_) => String::new(),
    };
    let body = if raw.trim().is_empty() {
        serde_json::Value::Null
    } else {
        match serde_json::from_str(&raw) {
            Ok(v) => v,
            Err(e)
                if status.is_success()
                    && status != reqwest::StatusCode::NON_AUTHORITATIVE_INFORMATION =>
            {
                return Err(GitnadoError::OperationFailed(format!(
                    "Invalid JSON response from {label}: {e}"
                )));
            }
            Err(_) => serde_json::Value::Null,
        }
    };
    Ok((status, headers, body))
}

/// Extract a human-readable rate-limit hint from standard provider response
/// headers (`retry-after`, `x-ratelimit-remaining` / `x-ratelimit-reset`,
/// `ratelimit-remaining` / `ratelimit-reset`) when the request was throttled.
pub fn extract_rate_limit_hint(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> Option<String> {
    if status != reqwest::StatusCode::TOO_MANY_REQUESTS && status != reqwest::StatusCode::FORBIDDEN
    {
        return None;
    }

    if let Some(retry_after) = headers.get("retry-after").and_then(|v| v.to_str().ok()) {
        let trimmed = retry_after.trim();
        if !trimmed.is_empty() {
            return Some(format!("rate limit exceeded (retry after {}s)", trimmed));
        }
    }

    let remaining = headers
        .get("x-ratelimit-remaining")
        .or_else(|| headers.get("ratelimit-remaining"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim);

    if remaining == Some("0") {
        if let Some(reset) = headers
            .get("x-ratelimit-reset")
            .or_else(|| headers.get("ratelimit-reset"))
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(format!("rate limit exhausted (resets at {})", reset));
        }
        return Some("rate limit exhausted".to_string());
    }

    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Some("rate limit exceeded".to_string());
    }

    None
}

/// Map a non-2xx provider API response status and body into the standard
/// `<Provider> API error <status>: <body>` error. When the response body is
/// empty and rate-limit headers indicate throttling, the rate-limit hint is
/// used as the detail message.
pub fn map_provider_api_error_with_headers(
    provider_label: &str,
    status: reqwest::StatusCode,
    headers: Option<&reqwest::header::HeaderMap>,
    body: &str,
) -> GitnadoError {
    if body.trim().is_empty() {
        if let Some(hdrs) = headers {
            if let Some(hint) = extract_rate_limit_hint(status, hdrs) {
                return GitnadoError::OperationFailed(format!(
                    "{} API error {}: {}",
                    provider_label, status, hint
                ));
            }
        }
    }
    GitnadoError::OperationFailed(format!("{} API error {}: {}", provider_label, status, body))
}

/// Map a non-2xx provider API response status and body into
/// `GitnadoError::OperationFailed("<Provider> API error <status>: <body>")`.
pub fn map_provider_api_error(
    provider_label: &str,
    status: reqwest::StatusCode,
    body: &str,
) -> GitnadoError {
    map_provider_api_error_with_headers(provider_label, status, None, body)
}

/// Map a failed repository/project listing response into `AuthenticationRequired`
/// on 401 (and optionally 203 Non-Authoritative Information for Azure DevOps
/// sign-in redirects) or a standard provider API error otherwise.
pub fn map_repository_list_api_error(
    provider_label: &str,
    status: reqwest::StatusCode,
    body: &str,
    treat_203_as_auth_required: bool,
) -> GitnadoError {
    if status == reqwest::StatusCode::UNAUTHORIZED
        || (treat_203_as_auth_required
            && status == reqwest::StatusCode::NON_AUTHORITATIVE_INFORMATION)
    {
        return GitnadoError::AuthenticationRequired;
    }
    map_provider_api_error(provider_label, status, body)
}

/// Ensure a provider HTTP response has a 2xx status, or consume the body and
/// return the formatted `<Provider> API error <status>: <body>` error.
pub async fn check_provider_response(
    response: reqwest::Response,
    provider_label: &str,
) -> Result<reqwest::Response> {
    if response.status().is_success() {
        return Ok(response);
    }
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.text().await.unwrap_or_default();
    Err(map_provider_api_error_with_headers(
        provider_label,
        status,
        Some(&headers),
        &body,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::security::test_support::{self, no_policy};
    use reqwest::header::{HeaderMap, HeaderValue};

    #[test]
    fn test_constants() {
        assert_eq!(DEFAULT_PROVIDER_USER_AGENT, "Gitnado/1.0");
        assert_eq!(DEFAULT_PROVIDER_TIMEOUT_SECS, 30);
    }

    #[test]
    fn test_build_provider_http_client_succeeds() {
        let _guard = crate::services::security::test_support::no_policy();
        let client = build_provider_http_client();
        assert!(client.is_ok());
    }

    #[test]
    fn test_ensure_url_allowed_respects_security_policy() {
        {
            let _guard = no_policy();
            assert!(ensure_url_allowed("https://api.github.com").is_ok());
        }
        {
            let _guard = test_support::offline();
            let err = ensure_url_allowed("https://api.github.com")
                .expect_err("offline mode must block outbound URLs");
            assert!(matches!(err, GitnadoError::NetworkBlocked(_)));
        }
        {
            let _guard = test_support::allowlist(&["gitlab.example.com"]);
            assert!(ensure_url_allowed("https://gitlab.example.com/api/v4/user").is_ok());
            let blocked = ensure_url_allowed("https://api.github.com")
                .expect_err("non-allowlisted host must be blocked");
            assert!(matches!(blocked, GitnadoError::NetworkBlocked(_)));
        }
    }

    #[test]
    fn test_build_guarded_provider_http_client_blocks_when_offline() {
        let _guard = test_support::offline();
        let err = build_guarded_provider_http_client("https://api.bitbucket.org/2.0")
            .expect_err("offline mode must block guarded client creation");
        assert!(matches!(err, GitnadoError::NetworkBlocked(_)));
    }

    #[test]
    fn test_auth_header_builders() {
        assert_eq!(bearer_auth_header("tok_123"), "Bearer tok_123");
        assert_eq!(
            basic_auth_header("alice", "secret"),
            "Basic YWxpY2U6c2VjcmV0"
        );
        assert_eq!(basic_auth_header("", "pat_token"), "Basic OnBhdF90b2tlbg==");
    }

    #[test]
    fn test_extract_rate_limit_hint() {
        let mut headers = HeaderMap::new();
        headers.insert("retry-after", HeaderValue::from_static("45"));
        assert_eq!(
            extract_rate_limit_hint(reqwest::StatusCode::TOO_MANY_REQUESTS, &headers).as_deref(),
            Some("rate limit exceeded (retry after 45s)")
        );

        let mut gh_headers = HeaderMap::new();
        gh_headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        gh_headers.insert("x-ratelimit-reset", HeaderValue::from_static("1700000000"));
        assert_eq!(
            extract_rate_limit_hint(reqwest::StatusCode::FORBIDDEN, &gh_headers).as_deref(),
            Some("rate limit exhausted (resets at 1700000000)")
        );

        let empty_headers = HeaderMap::new();
        assert_eq!(
            extract_rate_limit_hint(reqwest::StatusCode::BAD_REQUEST, &empty_headers),
            None
        );
    }

    #[test]
    fn test_map_provider_api_error_preserves_format_and_uses_rate_limit_fallback() {
        let err = map_provider_api_error("GitHub", reqwest::StatusCode::NOT_FOUND, "Not Found");
        assert_eq!(
            err.to_string(),
            "Operation failed: GitHub API error 404 Not Found: Not Found"
        );

        let mut headers = HeaderMap::new();
        headers.insert("x-ratelimit-remaining", HeaderValue::from_static("0"));
        let throttled = map_provider_api_error_with_headers(
            "GitHub",
            reqwest::StatusCode::FORBIDDEN,
            Some(&headers),
            "",
        );
        assert!(throttled.to_string().contains("rate limit exhausted"));
    }

    #[test]
    fn test_map_repository_list_api_error() {
        let gh_unauth = map_repository_list_api_error(
            "GitHub",
            reqwest::StatusCode::UNAUTHORIZED,
            "Bad credentials",
            false,
        );
        assert!(matches!(gh_unauth, GitnadoError::AuthenticationRequired));

        let gh_203 = map_repository_list_api_error(
            "GitHub",
            reqwest::StatusCode::NON_AUTHORITATIVE_INFORMATION,
            "body",
            false,
        );
        assert!(matches!(gh_203, GitnadoError::OperationFailed(_)));

        let ado_203 = map_repository_list_api_error(
            "Azure DevOps",
            reqwest::StatusCode::NON_AUTHORITATIVE_INFORMATION,
            "<html>sign in</html>",
            true,
        );
        assert!(matches!(ado_203, GitnadoError::AuthenticationRequired));
    }

    #[tokio::test]
    async fn test_send_json_blocks_non_allowlisted_request_url() {
        let _guard = test_support::allowlist(&["allowed.example.com"]);
        let err = send_json(
            "GitLab",
            "https://allowed.example.com",
            &Auth::GitLab("tok".into()),
            reqwest::Method::GET,
            "https://other.example.com/api/v4/user",
            None,
        )
        .await
        .expect_err("non-allowlisted target URL must be rejected");
        assert!(matches!(err, GitnadoError::NetworkBlocked(_)));
    }

    #[test]
    fn test_same_origin_checks_scheme_host_and_port() {
        let a = reqwest::Url::parse("https://gitlab.example.com/api/v4/user").unwrap();
        let b = reqwest::Url::parse("https://GITLAB.EXAMPLE.COM:443/api/v4/projects").unwrap();
        let c = reqwest::Url::parse("https://other.example.com/api/v4/user").unwrap();
        let d = reqwest::Url::parse("http://gitlab.example.com/api/v4/user").unwrap();
        assert!(same_origin(&a, &b));
        assert!(!same_origin(&a, &c));
        assert!(!same_origin(&a, &d));
    }
}
