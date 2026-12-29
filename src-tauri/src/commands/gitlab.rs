//! GitLab Integration Commands
//!
//! Provides integration with GitLab for merge requests, issues, and pipelines.
//! Token storage is handled by the frontend credential service (OS keyring).
//! All API functions accept an optional token parameter from the frontend.

use crate::error::{GitnadoError, Result};
use crate::models::{ProviderRepository, ProviderRepositoryPage, ProviderUserStatus};
use crate::services::provider_http;
use serde::{Deserialize, Serialize};
use tauri::command;

const GITLAB_API_VERSION: &str = "v4";

/// Helper to resolve token from parameter
/// Returns an error if no token is provided
pub(crate) fn resolve_token(token: Option<String>) -> Result<String> {
    match token {
        Some(t) if !t.is_empty() => Ok(t),
        _ => Err(GitnadoError::OperationFailed(
            "GitLab token not configured".to_string(),
        )),
    }
}

/// The HTTP client every outbound GitLab API call in this module goes through.
///
/// GitLab is self-hostable, so the host to check is the instance URL the call
/// is aimed at rather than a fixed constant — the same value the frontend gate
/// passes (`providerApiHost` in src/services/git.service.ts).
fn api_client(instance_url: &str) -> Result<reqwest::Client> {
    provider_http::ensure_url_allowed(instance_url)?;
    provider_http::build_provider_http_client()
}

/// Helper to make authenticated GitLab API GET requests
/// Tries Bearer auth first (for OAuth tokens), falls back to PRIVATE-TOKEN (for PATs)
async fn gitlab_get(url: &str, token: &str) -> Result<reqwest::Response> {
    let client = api_client(url)?;

    // Try Bearer auth first (for OAuth tokens)
    let response = client
        .get(url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Request failed: {}", e)))?;

    // If Bearer auth fails with 401, try PRIVATE-TOKEN (for PATs)
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return client
            .get(url)
            .header("PRIVATE-TOKEN", token)
            .send()
            .await
            .map_err(|e| GitnadoError::OperationFailed(format!("Request failed: {}", e)));
    }

    Ok(response)
}

/// Helper to make authenticated GitLab API POST requests
/// Tries Bearer auth first (for OAuth tokens), falls back to PRIVATE-TOKEN (for PATs)
async fn gitlab_post<T: Serialize + ?Sized>(
    url: &str,
    token: &str,
    body: &T,
) -> Result<reqwest::Response> {
    let client = api_client(url)?;

    // Try Bearer auth first (for OAuth tokens)
    let response = client
        .post(url)
        .header("Authorization", format!("Bearer {}", token))
        .header("Content-Type", "application/json")
        .json(body)
        .send()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Request failed: {}", e)))?;

    // If Bearer auth fails with 401, try PRIVATE-TOKEN (for PATs)
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        return client
            .post(url)
            .header("PRIVATE-TOKEN", token)
            .header("Content-Type", "application/json")
            .json(body)
            .send()
            .await
            .map_err(|e| GitnadoError::OperationFailed(format!("Request failed: {}", e)));
    }

    Ok(response)
}

// ============================================================================
// Types
// ============================================================================

/// GitLab user info
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLabUser {
    pub id: u64,
    pub username: String,
    pub name: String,
    pub avatar_url: Option<String>,
    pub web_url: String,
}

/// GitLab connection status
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLabConnectionStatus {
    pub connected: bool,
    pub user: Option<GitLabUser>,
    pub instance_url: String,
}

/// Detected GitLab repository info
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedGitLabRepo {
    pub instance_url: String,
    pub project_path: String,
    pub remote_name: String,
}

/// Merge request summary
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLabMergeRequest {
    pub iid: u64,
    pub title: String,
    pub description: Option<String>,
    pub state: String,
    pub author: GitLabUser,
    pub created_at: String,
    pub source_branch: String,
    pub target_branch: String,
    pub draft: bool,
    pub web_url: String,
    pub merge_status: String,
    pub head_sha: Option<String>,
    #[serde(default)]
    pub is_cross_repository: bool,
    #[serde(default)]
    pub merged_at: Option<String>,
}

/// Create merge request input
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMergeRequestInput {
    pub title: String,
    pub description: Option<String>,
    pub source_branch: String,
    pub target_branch: String,
    pub draft: Option<bool>,
}

/// GitLab Merge Request Comment / Note
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLabMrComment {
    pub id: String,
    pub author: String,
    pub avatar_url: Option<String>,
    pub body: String,
    pub created_at: String,
    pub file_path: Option<String>,
    pub line: Option<u32>,
}

/// Issue summary
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLabIssue {
    pub iid: u64,
    pub title: String,
    pub description: Option<String>,
    pub state: String,
    pub author: GitLabUser,
    pub assignees: Vec<GitLabUser>,
    pub labels: Vec<String>,
    pub created_at: String,
    pub web_url: String,
}

/// Create issue input
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateGitLabIssueInput {
    pub title: String,
    pub description: Option<String>,
    pub labels: Option<Vec<String>>,
}

/// Pipeline summary
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitLabPipeline {
    pub id: u64,
    pub iid: u64,
    pub status: String,
    pub source: String,
    pub r#ref: String,
    pub sha: String,
    pub created_at: String,
    pub updated_at: String,
    pub web_url: String,
}

// ============================================================================
// Helper Functions
// ============================================================================

fn build_api_url(instance_url: &str, path: &str) -> String {
    let base = instance_url.trim_end_matches('/');
    format!("{}/api/{}/{}", base, GITLAB_API_VERSION, path)
}

fn url_encode(s: &str) -> String {
    urlencoding::encode(s).into_owned()
}

/// Build the `&state=<x>` query fragment for a MR/issue state filter.
///
/// GitLab's REST API returns items in *all* states when the `state` query
/// parameter is omitted. A `None` state therefore means "All" and must not
/// append any `state` param (previously this defaulted to `opened`, hiding
/// closed/merged items from the "All" filter).
fn state_query_param(state: Option<&str>) -> String {
    match state {
        Some(s) => format!("&state={}", s),
        None => String::new(),
    }
}

/// Default page size for the merge-request and issue listings.
///
/// Kept in sync with GITLAB_LIST_PAGE_SIZE in gn-gitlab-dialog.ts, which
/// discloses it to the user.
const LIST_DEFAULT_PER_PAGE: u32 = 30;

/// Default page size for the pipeline listing.
///
/// Kept in sync with GITLAB_PIPELINE_PAGE_SIZE in gn-gitlab-dialog.ts.
const PIPELINES_DEFAULT_PER_PAGE: u32 = 20;

/// Build the `per_page=<n>` query fragment for a listing.
///
/// The dialog discloses the page size it asked for ("Showing the first N ...").
/// Taking the size from the caller keeps the number the request caps at and the
/// number the hint quotes the same value, instead of two literals that drift.
fn per_page_query_param(per_page: Option<u32>, default_per_page: u32) -> String {
    format!("per_page={}", per_page.unwrap_or(default_per_page))
}

fn page_query_param(page: Option<u32>) -> String {
    match page {
        Some(p) if p > 1 => format!("&page={}", p),
        _ => String::new(),
    }
}

// ============================================================================
// Connection Commands
// ============================================================================

/// Check GitLab connection status
/// Supports both OAuth tokens (Bearer auth) and Personal Access Tokens (PRIVATE-TOKEN header)
#[command]
pub async fn check_gitlab_connection(
    instance_url: String,
    token: Option<String>,
) -> Result<GitLabConnectionStatus> {
    // Use provided token - no fallback to file storage
    let token = match token {
        Some(t) if !t.is_empty() => t,
        _ => {
            return Ok(GitLabConnectionStatus {
                connected: false,
                user: None,
                instance_url,
            })
        }
    };

    let api_url = build_api_url(&instance_url, "user");
    let client = api_client(&api_url)?;

    // Try Bearer auth first (for OAuth tokens)
    let response = client
        .get(&api_url)
        .header("Authorization", format!("Bearer {}", token))
        .send()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to check connection: {}", e)))?;

    // If Bearer auth fails with 401, try PRIVATE-TOKEN (for PATs)
    let response = if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        tracing::debug!("Bearer auth failed, trying PRIVATE-TOKEN header");
        client
            .get(&api_url)
            .header("PRIVATE-TOKEN", &token)
            .send()
            .await
            .map_err(|e| {
                GitnadoError::OperationFailed(format!("Failed to check connection: {}", e))
            })?
    } else {
        response
    };

    if !response.status().is_success() {
        return Ok(GitLabConnectionStatus {
            connected: false,
            user: None,
            instance_url,
        });
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: u64,
        username: String,
        name: String,
        avatar_url: Option<String>,
        web_url: String,
    }

    let api_user: ApiUser = response
        .json()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse user data: {}", e)))?;

    Ok(GitLabConnectionStatus {
        connected: true,
        user: Some(GitLabUser {
            id: api_user.id,
            username: api_user.username,
            name: api_user.name,
            avatar_url: api_user.avatar_url,
            web_url: api_user.web_url,
        }),
        instance_url,
    })
}

/// Detect GitLab repository from git remotes
#[command]
pub async fn detect_gitlab_repo(
    path: String,
    remote_name: Option<String>,
) -> Result<Option<DetectedGitLabRepo>> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(&path).map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to open repository: {}", e))
        })?;

        let remotes = repo
            .remotes()
            .map_err(|e| GitnadoError::OperationFailed(format!("Failed to get remotes: {}", e)))?;

        for candidate in remotes.iter().flatten().flatten() {
            if remote_name
                .as_deref()
                .is_some_and(|wanted| wanted != candidate)
            {
                continue;
            }
            if let Ok(remote) = repo.find_remote(candidate) {
                if let Ok(url) = remote.url() {
                    if let Some(repo_info) = parse_gitlab_url(url) {
                        return Ok(Some(DetectedGitLabRepo {
                            instance_url: repo_info.0,
                            project_path: repo_info.1,
                            remote_name: candidate.to_string(),
                        }));
                    }
                }
            }
        }

        Ok(None)
    })
    .await
}

fn parse_gitlab_url(url: &str) -> Option<(String, String)> {
    // GitLab URLs can be in multiple formats:
    // https://gitlab.com/{namespace}/{project}.git
    // git@gitlab.com:{namespace}/{project}.git
    // https://{custom-domain}/{namespace}/{project}.git

    // SSH format: git@gitlab.com:namespace/project.git
    if url.starts_with("git@") {
        let without_prefix = url.trim_start_matches("git@");
        if let Some(colon_pos) = without_prefix.find(':') {
            let host = &without_prefix[..colon_pos];
            let path = without_prefix[colon_pos + 1..]
                .trim_end_matches(".git")
                .to_string();

            // Check if it's a GitLab instance (gitlab.com or contains gitlab)
            if host.contains("gitlab") {
                let instance_url = format!("https://{}", host);
                return Some((instance_url, path));
            }
        }
    }

    // HTTPS format
    if url.starts_with("https://") || url.starts_with("http://") {
        let url_parsed = url::Url::parse(url).ok()?;
        let host = url_parsed.host_str()?;

        // Check if it's a GitLab instance
        if host.contains("gitlab") {
            let instance_url = format!("{}://{}", url_parsed.scheme(), host);
            let path = url_parsed
                .path()
                .trim_start_matches('/')
                .trim_end_matches(".git")
                .to_string();

            if !path.is_empty() {
                return Some((instance_url, path));
            }
        }
    }

    None
}

// ============================================================================
// Merge Request Commands
// ============================================================================

/// List merge requests for a project
#[command]
pub async fn list_gitlab_merge_requests(
    instance_url: String,
    project_path: String,
    state: Option<String>,
    per_page: Option<u32>,
    page: Option<u32>,
    token: Option<String>,
    source_branch: Option<String>,
) -> Result<Vec<GitLabMergeRequest>> {
    let token = resolve_token(token)?;

    let encoded_path = url_encode(&project_path);
    let source_branch_param = source_branch
        .as_deref()
        .filter(|b| !b.is_empty())
        .map(|b| format!("&source_branch={}", url_encode(b)))
        .unwrap_or_default();
    let url = format!(
        "{}?{}{}{}{}",
        build_api_url(
            &instance_url,
            &format!("projects/{}/merge_requests", encoded_path)
        ),
        per_page_query_param(per_page, LIST_DEFAULT_PER_PAGE),
        state_query_param(state.as_deref()),
        page_query_param(page),
        source_branch_param
    );

    let response = gitlab_get(&url, &token).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct ApiMR {
        iid: u64,
        title: String,
        description: Option<String>,
        state: String,
        author: ApiUser,
        created_at: String,
        source_branch: String,
        target_branch: String,
        draft: bool,
        web_url: String,
        merge_status: String,
        #[serde(default)]
        sha: Option<String>,
        #[serde(default)]
        source_project_id: Option<u64>,
        #[serde(default)]
        target_project_id: Option<u64>,
        #[serde(default)]
        merged_at: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: u64,
        username: String,
        name: String,
        avatar_url: Option<String>,
        web_url: String,
    }

    let mrs: Vec<ApiMR> = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse merge requests: {}", e))
    })?;

    Ok(mrs
        .into_iter()
        .map(|mr| {
            let is_cross_repository = match (mr.source_project_id, mr.target_project_id) {
                (Some(src), Some(dst)) => src != dst,
                // Unverified repository identity cannot select a stack request.
                _ => true,
            };
            GitLabMergeRequest {
                iid: mr.iid,
                title: mr.title,
                description: mr.description,
                state: mr.state,
                author: GitLabUser {
                    id: mr.author.id,
                    username: mr.author.username,
                    name: mr.author.name,
                    avatar_url: mr.author.avatar_url,
                    web_url: mr.author.web_url,
                },
                created_at: mr.created_at,
                source_branch: mr.source_branch,
                target_branch: mr.target_branch,
                draft: mr.draft,
                web_url: mr.web_url,
                merge_status: mr.merge_status,
                head_sha: mr.sha,
                is_cross_repository,
                merged_at: mr.merged_at,
            }
        })
        .collect())
}

/// Get a single merge request
#[command]
pub async fn get_gitlab_merge_request(
    instance_url: String,
    project_path: String,
    mr_iid: u64,
    token: Option<String>,
) -> Result<GitLabMergeRequest> {
    let token = resolve_token(token)?;

    let encoded_path = url_encode(&project_path);
    let url = build_api_url(
        &instance_url,
        &format!("projects/{}/merge_requests/{}", encoded_path, mr_iid),
    );

    let response = gitlab_get(&url, &token).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct ApiMR {
        iid: u64,
        title: String,
        description: Option<String>,
        state: String,
        author: ApiUser,
        created_at: String,
        source_branch: String,
        target_branch: String,
        draft: bool,
        web_url: String,
        merge_status: String,
        #[serde(default)]
        sha: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: u64,
        username: String,
        name: String,
        avatar_url: Option<String>,
        web_url: String,
    }

    let mr: ApiMR = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse merge request: {}", e))
    })?;

    Ok(GitLabMergeRequest {
        iid: mr.iid,
        title: mr.title,
        description: mr.description,
        state: mr.state,
        author: GitLabUser {
            id: mr.author.id,
            username: mr.author.username,
            name: mr.author.name,
            avatar_url: mr.author.avatar_url,
            web_url: mr.author.web_url,
        },
        created_at: mr.created_at,
        source_branch: mr.source_branch,
        target_branch: mr.target_branch,
        draft: mr.draft,
        web_url: mr.web_url,
        merge_status: mr.merge_status,
        head_sha: mr.sha,
        is_cross_repository: false,
        merged_at: None,
    })
}

/// Create a merge request
#[command]
pub async fn create_gitlab_merge_request(
    instance_url: String,
    project_path: String,
    input: CreateMergeRequestInput,
    token: Option<String>,
) -> Result<GitLabMergeRequest> {
    let token = resolve_token(token)?;

    let encoded_path = url_encode(&project_path);
    let url = build_api_url(
        &instance_url,
        &format!("projects/{}/merge_requests", encoded_path),
    );

    #[derive(Serialize)]
    struct CreateMrBody {
        source_branch: String,
        target_branch: String,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    }

    let mut title = input.title;
    if input.draft.unwrap_or(false) && !title.starts_with("Draft:") {
        title = format!("Draft: {}", title);
    }

    let body = CreateMrBody {
        source_branch: input.source_branch,
        target_branch: input.target_branch,
        title,
        description: input.description,
    };

    let response = gitlab_post(&url, &token, &body).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct ApiMR {
        iid: u64,
        title: String,
        description: Option<String>,
        state: String,
        author: ApiUser,
        created_at: String,
        source_branch: String,
        target_branch: String,
        draft: bool,
        web_url: String,
        merge_status: String,
        #[serde(default)]
        sha: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: u64,
        username: String,
        name: String,
        avatar_url: Option<String>,
        web_url: String,
    }

    let mr: ApiMR = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse merge request: {}", e))
    })?;

    Ok(GitLabMergeRequest {
        iid: mr.iid,
        title: mr.title,
        description: mr.description,
        state: mr.state,
        author: GitLabUser {
            id: mr.author.id,
            username: mr.author.username,
            name: mr.author.name,
            avatar_url: mr.author.avatar_url,
            web_url: mr.author.web_url,
        },
        created_at: mr.created_at,
        source_branch: mr.source_branch,
        target_branch: mr.target_branch,
        draft: mr.draft,
        web_url: mr.web_url,
        merge_status: mr.merge_status,
        head_sha: mr.sha,
        is_cross_repository: false,
        merged_at: None,
    })
}

#[derive(Deserialize)]
struct GitLabNotePosition {
    #[serde(default)]
    new_path: Option<String>,
    #[serde(default)]
    old_path: Option<String>,
    #[serde(default)]
    new_line: Option<u32>,
    #[serde(default)]
    old_line: Option<u32>,
}

#[derive(Deserialize)]
struct GitLabNoteAuthor {
    username: String,
    #[serde(default)]
    avatar_url: Option<String>,
}

#[derive(Deserialize)]
struct GitLabNoteResponse {
    id: u64,
    body: String,
    author: GitLabNoteAuthor,
    created_at: String,
    #[serde(default)]
    position: Option<GitLabNotePosition>,
}

fn map_gitlab_note(note: GitLabNoteResponse) -> GitLabMrComment {
    let file_path = note
        .position
        .as_ref()
        .and_then(|p| p.new_path.clone().or_else(|| p.old_path.clone()))
        .filter(|s| !s.is_empty());
    let line = note
        .position
        .as_ref()
        .and_then(|p| p.new_line.or(p.old_line));

    GitLabMrComment {
        id: note.id.to_string(),
        author: note.author.username,
        avatar_url: note.author.avatar_url.filter(|s| !s.is_empty()),
        body: note.body,
        created_at: note.created_at,
        file_path,
        line,
    }
}

fn parse_gitlab_mr_comments(json: &str) -> Result<Vec<GitLabMrComment>> {
    let notes: Vec<GitLabNoteResponse> = serde_json::from_str(json)
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse MR notes: {}", e)))?;
    Ok(notes.into_iter().map(map_gitlab_note).collect())
}

fn parse_gitlab_mr_comment_item(json: &str) -> Result<GitLabMrComment> {
    let note: GitLabNoteResponse = serde_json::from_str(json)
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse MR note: {}", e)))?;
    Ok(map_gitlab_note(note))
}

fn build_gitlab_mr_comment_payload(body: &str) -> serde_json::Value {
    serde_json::json!({ "body": body })
}

/// Get merge request comments / notes
#[command]
pub async fn get_gitlab_mr_comments(
    instance_url: String,
    project_path: String,
    mr_iid: u64,
    token: Option<String>,
) -> Result<Vec<GitLabMrComment>> {
    let url = build_api_url(
        &instance_url,
        &format!(
            "projects/{}/merge_requests/{}/notes?per_page=100&sort=asc",
            url_encode(&project_path),
            mr_iid
        ),
    );
    api_client(&url)?;
    let token = resolve_token(token)?;

    let response = gitlab_get(&url, &token).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    let body = response
        .text()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to read MR notes: {}", e)))?;

    parse_gitlab_mr_comments(&body)
}

/// Add a merge request comment / note
#[command]
pub async fn add_gitlab_mr_comment(
    instance_url: String,
    project_path: String,
    mr_iid: u64,
    body: String,
    token: Option<String>,
) -> Result<GitLabMrComment> {
    let url = build_api_url(
        &instance_url,
        &format!(
            "projects/{}/merge_requests/{}/notes",
            url_encode(&project_path),
            mr_iid
        ),
    );
    api_client(&url)?;
    let token = resolve_token(token)?;

    let payload = build_gitlab_mr_comment_payload(&body);
    let response = provider_http::check_provider_response(
        gitlab_post(&url, &token, &payload).await?,
        "GitLab",
    )
    .await?;

    let resp_body = response
        .text()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to read MR note: {}", e)))?;

    parse_gitlab_mr_comment_item(&resp_body)
}

// ============================================================================
// Issue Commands
// ============================================================================

/// List issues for a project
#[command]
pub async fn list_gitlab_issues(
    instance_url: String,
    project_path: String,
    state: Option<String>,
    labels: Option<String>,
    per_page: Option<u32>,
    token: Option<String>,
) -> Result<Vec<GitLabIssue>> {
    let token = resolve_token(token)?;

    let encoded_path = url_encode(&project_path);
    let mut url = format!(
        "{}?{}{}",
        build_api_url(&instance_url, &format!("projects/{}/issues", encoded_path)),
        per_page_query_param(per_page, LIST_DEFAULT_PER_PAGE),
        state_query_param(state.as_deref())
    );

    if let Some(label_str) = labels {
        url.push_str(&format!("&labels={}", url_encode(&label_str)));
    }

    let response = gitlab_get(&url, &token).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct ApiIssue {
        iid: u64,
        title: String,
        description: Option<String>,
        state: String,
        author: ApiUser,
        assignees: Vec<ApiUser>,
        labels: Vec<String>,
        created_at: String,
        web_url: String,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: u64,
        username: String,
        name: String,
        avatar_url: Option<String>,
        web_url: String,
    }

    let issues: Vec<ApiIssue> = response
        .json()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse issues: {}", e)))?;

    Ok(issues
        .into_iter()
        .map(|issue| GitLabIssue {
            iid: issue.iid,
            title: issue.title,
            description: issue.description,
            state: issue.state,
            author: GitLabUser {
                id: issue.author.id,
                username: issue.author.username,
                name: issue.author.name,
                avatar_url: issue.author.avatar_url,
                web_url: issue.author.web_url,
            },
            assignees: issue
                .assignees
                .into_iter()
                .map(|u| GitLabUser {
                    id: u.id,
                    username: u.username,
                    name: u.name,
                    avatar_url: u.avatar_url,
                    web_url: u.web_url,
                })
                .collect(),
            labels: issue.labels,
            created_at: issue.created_at,
            web_url: issue.web_url,
        })
        .collect())
}

/// Create an issue
#[command]
pub async fn create_gitlab_issue(
    instance_url: String,
    project_path: String,
    input: CreateGitLabIssueInput,
    token: Option<String>,
) -> Result<GitLabIssue> {
    let token = resolve_token(token)?;

    let encoded_path = url_encode(&project_path);
    let url = build_api_url(&instance_url, &format!("projects/{}/issues", encoded_path));

    #[derive(Serialize)]
    struct CreateIssueBody {
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        labels: Option<String>,
    }

    let body = CreateIssueBody {
        title: input.title,
        description: input.description,
        labels: input.labels.map(|l| l.join(",")),
    };

    let response = gitlab_post(&url, &token, &body).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct ApiIssue {
        iid: u64,
        title: String,
        description: Option<String>,
        state: String,
        author: ApiUser,
        assignees: Vec<ApiUser>,
        labels: Vec<String>,
        created_at: String,
        web_url: String,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: u64,
        username: String,
        name: String,
        avatar_url: Option<String>,
        web_url: String,
    }

    let issue: ApiIssue = response
        .json()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse issue: {}", e)))?;

    Ok(GitLabIssue {
        iid: issue.iid,
        title: issue.title,
        description: issue.description,
        state: issue.state,
        author: GitLabUser {
            id: issue.author.id,
            username: issue.author.username,
            name: issue.author.name,
            avatar_url: issue.author.avatar_url,
            web_url: issue.author.web_url,
        },
        assignees: issue
            .assignees
            .into_iter()
            .map(|u| GitLabUser {
                id: u.id,
                username: u.username,
                name: u.name,
                avatar_url: u.avatar_url,
                web_url: u.web_url,
            })
            .collect(),
        labels: issue.labels,
        created_at: issue.created_at,
        web_url: issue.web_url,
    })
}

// ============================================================================
// Pipeline Commands
// ============================================================================

/// List pipelines for a project
#[command]
pub async fn list_gitlab_pipelines(
    instance_url: String,
    project_path: String,
    status: Option<String>,
    per_page: Option<u32>,
    token: Option<String>,
) -> Result<Vec<GitLabPipeline>> {
    let token = resolve_token(token)?;

    let encoded_path = url_encode(&project_path);
    let mut url = format!(
        "{}?{}&order_by=updated_at&sort=desc",
        build_api_url(
            &instance_url,
            &format!("projects/{}/pipelines", encoded_path)
        ),
        per_page_query_param(per_page, PIPELINES_DEFAULT_PER_PAGE)
    );

    if let Some(status_str) = status {
        url.push_str(&format!("&status={}", status_str));
    }

    let response = gitlab_get(&url, &token).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct ApiPipeline {
        id: u64,
        iid: u64,
        status: String,
        source: String,
        #[serde(rename = "ref")]
        ref_name: String,
        sha: String,
        created_at: String,
        updated_at: String,
        web_url: String,
    }

    let pipelines: Vec<ApiPipeline> = response
        .json()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse pipelines: {}", e)))?;

    Ok(pipelines
        .into_iter()
        .map(|p| GitLabPipeline {
            id: p.id,
            iid: p.iid,
            status: p.status,
            source: p.source,
            r#ref: p.ref_name,
            sha: p.sha,
            created_at: p.created_at,
            updated_at: p.updated_at,
            web_url: p.web_url,
        })
        .collect())
}

/// Get project labels
#[command]
pub async fn get_gitlab_labels(
    instance_url: String,
    project_path: String,
    token: Option<String>,
) -> Result<Vec<String>> {
    let token = resolve_token(token)?;

    let encoded_path = url_encode(&project_path);
    let url = format!(
        "{}?per_page=100",
        build_api_url(&instance_url, &format!("projects/{}/labels", encoded_path))
    );

    let response = gitlab_get(&url, &token).await?;

    if !response.status().is_success() {
        // Only a missing project means "no labels"; a bad token or server error
        // must surface, not silently render an empty labels dropdown.
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(vec![]);
        }
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct ApiLabel {
        name: String,
    }

    let labels: Vec<ApiLabel> = response.json().await.unwrap_or_default();

    Ok(labels.into_iter().map(|l| l.name).collect())
}

// ============================================================================
// Repository Listing Commands
// ============================================================================

/// Default page size for the account project listing.
///
/// Kept in sync with REPO_PICKER_PAGE_SIZE in gn-account-repo-picker.ts, which
/// discloses it to the user.
const PROJECTS_DEFAULT_PER_PAGE: u32 = 30;

/// The error a failed project listing reports.
///
/// A 401 means the account's stored token is dead — reported as
/// `AUTH_REQUIRED` so the picker can offer "reconnect this account" instead of
/// a raw API string. Anything else keeps the module's usual message shape.
fn map_project_list_error(status: reqwest::StatusCode, body: &str) -> GitnadoError {
    provider_http::map_repository_list_api_error("GitLab", status, body, false)
}

/// One project as `/projects` returns it.
#[derive(Deserialize)]
struct ApiProjectListEntry {
    id: u64,
    name: String,
    path_with_namespace: String,
    description: Option<String>,
    visibility: Option<String>,
    http_url_to_repo: String,
    web_url: Option<String>,
    default_branch: Option<String>,
    last_activity_at: Option<String>,
}

/// Turn one page of `/projects` into the shared listing shape.
///
/// Split out from the request so the mapping, the empty case and the next-page
/// arithmetic are testable without a network.
fn parse_gitlab_project_page(
    body: &str,
    per_page: u32,
    page: u32,
) -> Result<ProviderRepositoryPage> {
    let entries: Vec<ApiProjectListEntry> = serde_json::from_str(body)
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse projects: {}", e)))?;

    // A short page is the last one. GitLab reports totals in headers that
    // self-hosted instances may omit above 10k projects, so page length is the
    // reliable signal.
    let next_page = if per_page > 0 && entries.len() >= per_page as usize {
        Some(page + 1)
    } else {
        None
    };

    Ok(ProviderRepositoryPage {
        repositories: entries
            .into_iter()
            .map(|project| {
                let owner = project
                    .path_with_namespace
                    .rsplit_once('/')
                    .map(|(namespace, _)| namespace.to_string())
                    .unwrap_or_default();
                ProviderRepository {
                    id: project.id.to_string(),
                    name: project.name,
                    owner,
                    full_name: project.path_with_namespace,
                    description: project.description,
                    // "internal" is visible to instance members only, so it is
                    // not public — treat everything but "public" as private.
                    is_private: project.visibility.as_deref() != Some("public"),
                    clone_url: project.http_url_to_repo,
                    web_url: project.web_url,
                    default_branch: project.default_branch,
                    last_pushed_at: project.last_activity_at,
                }
            })
            .collect(),
        next_page,
    })
}

/// List the projects the authenticated account is a member of.
///
/// One page per call — an account can belong to hundreds of projects, and the
/// picker asks for the next page only when the user wants it. Ordered by last
/// activity so the project someone is most likely to want comes first.
#[command]
pub async fn list_gitlab_projects(
    instance_url: String,
    per_page: Option<u32>,
    page: Option<u32>,
    token: Option<String>,
) -> Result<ProviderRepositoryPage> {
    let token = resolve_token(token)?;
    let per_page = per_page.unwrap_or(PROJECTS_DEFAULT_PER_PAGE);
    let page = page.unwrap_or(1).max(1);

    let url = format!(
        "{}?{}&page={}&membership=true&order_by=last_activity_at&sort=desc",
        build_api_url(&instance_url, "projects"),
        per_page_query_param(Some(per_page), PROJECTS_DEFAULT_PER_PAGE),
        page
    );

    let response = gitlab_get(&url, &token).await?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(map_project_list_error(status, &body));
    }

    let body = response
        .text()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to read projects: {}", e)))?;

    parse_gitlab_project_page(&body, per_page, page)
}

// ============================================================================
// User Existence Check Commands
// ============================================================================

#[derive(Deserialize)]
struct ApiGitLabUserEntry {
    username: String,
    name: String,
    state: Option<String>,
}

fn parse_gitlab_users_status(body: &str) -> Result<ProviderUserStatus> {
    let entries: Vec<ApiGitLabUserEntry> = serde_json::from_str(body)
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse users: {}", e)))?;

    if entries.is_empty() {
        return Ok(ProviderUserStatus {
            status: "not_found".to_string(),
            matched_name: None,
        });
    }

    if let Some(active) = entries
        .iter()
        .find(|u| u.state.as_deref().unwrap_or("active") == "active")
    {
        return Ok(ProviderUserStatus {
            status: "active".to_string(),
            matched_name: Some(if active.name.is_empty() {
                active.username.clone()
            } else {
                active.name.clone()
            }),
        });
    }

    let first = &entries[0];
    Ok(ProviderUserStatus {
        status: "inactive".to_string(),
        matched_name: Some(if first.name.is_empty() {
            first.username.clone()
        } else {
            first.name.clone()
        }),
    })
}

/// Check whether a commit author exists and is active on a GitLab instance.
#[command]
pub async fn check_gitlab_user_exists(
    instance_url: String,
    author_name: Option<String>,
    author_email: Option<String>,
    token: Option<String>,
) -> Result<ProviderUserStatus> {
    api_client(&instance_url)?;
    let token = resolve_token(token)?;

    let mut queries = Vec::new();
    if let Some(email) = author_email
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        queries.push(email.to_string());
    }
    if let Some(name) = author_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !queries.iter().any(|q| q.eq_ignore_ascii_case(name)) {
            queries.push(name.to_string());
        }
    }

    if queries.is_empty() {
        return Ok(ProviderUserStatus {
            status: "unknown".to_string(),
            matched_name: None,
        });
    }

    let mut saw_inactive: Option<ProviderUserStatus> = None;

    for q in queries {
        let url = format!(
            "{}?search={}&per_page=10",
            build_api_url(&instance_url, "users"),
            url_encode(&q)
        );
        let response = gitlab_get(&url, &token).await?;

        if !response.status().is_success() {
            return Ok(ProviderUserStatus {
                status: "unknown".to_string(),
                matched_name: None,
            });
        }

        let body = response
            .text()
            .await
            .map_err(|e| GitnadoError::OperationFailed(format!("Failed to read users: {}", e)))?;

        let status = parse_gitlab_users_status(&body)?;
        if status.status == "active" {
            return Ok(status);
        }
        if status.status == "inactive" && saw_inactive.is_none() {
            saw_inactive = Some(status);
        }
    }

    if let Some(inactive) = saw_inactive {
        return Ok(inactive);
    }

    Ok(ProviderUserStatus {
        status: "not_found".to_string(),
        matched_name: None,
    })
}

/// Fields to change on a merge request; `None` leaves a field as it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMergeRequestInput {
    pub title: Option<String>,
    pub description: Option<String>,
    /// New target branch: retargets the merge request.
    pub target_branch: Option<String>,
}

fn build_update_merge_request_body(input: &UpdateMergeRequestInput) -> serde_json::Value {
    let mut body = serde_json::Map::new();
    if let Some(title) = &input.title {
        body.insert("title".into(), title.clone().into());
    }
    if let Some(description) = &input.description {
        body.insert("description".into(), description.clone().into());
    }
    if let Some(target) = &input.target_branch {
        body.insert("target_branch".into(), target.clone().into());
    }
    serde_json::Value::Object(body)
}

/// Update a merge request's title, description or target branch.
#[command]
pub async fn update_gitlab_merge_request(
    instance_url: String,
    project_path: String,
    iid: u64,
    input: UpdateMergeRequestInput,
    token: Option<String>,
) -> Result<()> {
    let token = resolve_token(token)?;
    let url = build_api_url(
        &instance_url,
        &format!(
            "projects/{}/merge_requests/{}",
            url_encode(&project_path),
            iid
        ),
    );
    let body = build_update_merge_request_body(&input);
    let client = api_client(&url)?;
    let send = |auth: (&'static str, String)| {
        client
            .put(&url)
            .header(auth.0, auth.1)
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
    };
    // Bearer first (OAuth), PRIVATE-TOKEN on 401 (PATs), as gitlab_post does.
    let mut response = send(("Authorization", format!("Bearer {}", token)))
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Request failed: {}", e)))?;
    if response.status() == reqwest::StatusCode::UNAUTHORIZED {
        response = send(("PRIVATE-TOKEN", token.clone()))
            .await
            .map_err(|e| GitnadoError::OperationFailed(format!("Request failed: {}", e)))?;
    }
    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "GitLab API error {}: {}",
            status, body
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::security::test_support::no_policy;
    use crate::test_utils::TestRepo;
    #[test]
    fn update_merge_request_body_uses_gitlab_field_names() {
        let body = build_update_merge_request_body(&UpdateMergeRequestInput {
            title: None,
            description: Some("stack".into()),
            target_branch: Some("feat-a".into()),
        });
        assert_eq!(
            body,
            serde_json::json!({ "description": "stack", "target_branch": "feat-a" })
        );
    }

    #[test]
    fn test_build_api_url() {
        assert_eq!(
            build_api_url("https://gitlab.com", "user"),
            "https://gitlab.com/api/v4/user"
        );
        assert_eq!(
            build_api_url("https://gitlab.com/", "user"),
            "https://gitlab.com/api/v4/user"
        );
        assert_eq!(
            build_api_url("https://gitlab.example.com", "projects/123"),
            "https://gitlab.example.com/api/v4/projects/123"
        );
    }

    #[test]
    fn test_per_page_query_param() {
        // The caller's page size wins, so the size requested is the size the
        // dialog discloses.
        assert_eq!(per_page_query_param(Some(30), 30), "per_page=30");
        assert_eq!(per_page_query_param(Some(5), 30), "per_page=5");
        // No caller size falls back to this file's default.
        assert_eq!(per_page_query_param(None, 30), "per_page=30");
        assert_eq!(per_page_query_param(None, 20), "per_page=20");
        assert_eq!(page_query_param(None), "");
        assert_eq!(page_query_param(Some(1)), "");
        assert_eq!(page_query_param(Some(2)), "&page=2");
    }

    #[test]
    fn test_state_query_param() {
        // A concrete state appends the filter.
        assert_eq!(state_query_param(Some("opened")), "&state=opened");
        assert_eq!(state_query_param(Some("closed")), "&state=closed");
        assert_eq!(state_query_param(Some("merged")), "&state=merged");
        // "All" (None) omits the param entirely so GitLab returns every state.
        assert_eq!(state_query_param(None), "");
    }

    #[test]
    fn test_url_encode() {
        assert_eq!(url_encode("user/repo"), "user%2Frepo");
        assert_eq!(
            url_encode("group/subgroup/project"),
            "group%2Fsubgroup%2Fproject"
        );
        assert_eq!(url_encode("simple"), "simple");
    }

    #[test]
    fn test_resolve_token_with_valid_token() {
        let result = resolve_token(Some("valid_token".to_string()));
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), "valid_token");
    }

    #[test]
    fn test_resolve_token_with_empty_token() {
        let result = resolve_token(Some("".to_string()));
        assert!(result.is_err());
    }

    #[test]
    fn test_resolve_token_with_none() {
        let result = resolve_token(None);
        assert!(result.is_err());
    }

    #[test]
    fn test_parse_gitlab_url_https() {
        let result = parse_gitlab_url("https://gitlab.com/user/repo.git");
        assert!(result.is_some());
        let (instance, path) = result.unwrap();
        assert_eq!(instance, "https://gitlab.com");
        assert_eq!(path, "user/repo");
    }

    #[test]
    fn test_parse_gitlab_url_https_with_subgroups() {
        let result = parse_gitlab_url("https://gitlab.com/group/subgroup/project.git");
        assert!(result.is_some());
        let (instance, path) = result.unwrap();
        assert_eq!(instance, "https://gitlab.com");
        assert_eq!(path, "group/subgroup/project");
    }

    #[test]
    fn test_parse_gitlab_url_ssh() {
        let result = parse_gitlab_url("git@gitlab.com:user/repo.git");
        assert!(result.is_some());
        let (instance, path) = result.unwrap();
        assert_eq!(instance, "https://gitlab.com");
        assert_eq!(path, "user/repo");
    }

    #[test]
    fn test_parse_gitlab_url_ssh_with_subgroups() {
        let result = parse_gitlab_url("git@gitlab.com:group/subgroup/project.git");
        assert!(result.is_some());
        let (instance, path) = result.unwrap();
        assert_eq!(instance, "https://gitlab.com");
        assert_eq!(path, "group/subgroup/project");
    }

    #[test]
    fn test_parse_gitlab_url_non_gitlab() {
        // Should return None for non-GitLab URLs
        let result = parse_gitlab_url("https://github.com/user/repo.git");
        assert!(result.is_none());

        let result = parse_gitlab_url("git@github.com:user/repo.git");
        assert!(result.is_none());
    }

    #[test]
    fn test_parse_gitlab_url_custom_instance() {
        let result = parse_gitlab_url("https://gitlab.example.com/user/repo.git");
        assert!(result.is_some());
        let (instance, path) = result.unwrap();
        assert_eq!(instance, "https://gitlab.example.com");
        assert_eq!(path, "user/repo");
    }

    #[tokio::test]
    async fn test_detect_gitlab_repo_no_gitlab_remote() {
        let repo = TestRepo::with_initial_commit();
        // Add a non-GitLab remote
        repo.add_remote("origin", "https://github.com/user/repo.git");

        let result = detect_gitlab_repo(repo.path_str(), None).await;
        assert!(result.is_ok());
        assert!(result.unwrap().is_none());
    }

    #[tokio::test]
    async fn test_detect_gitlab_repo_with_gitlab_remote() {
        let repo = TestRepo::with_initial_commit();
        // Add a GitLab remote
        repo.add_remote("origin", "https://gitlab.com/user/repo.git");

        let result = detect_gitlab_repo(repo.path_str(), None).await;
        assert!(result.is_ok());
        let detected = result.unwrap();
        assert!(detected.is_some());

        let info = detected.unwrap();
        assert_eq!(info.instance_url, "https://gitlab.com");
        assert_eq!(info.project_path, "user/repo");
        assert_eq!(info.remote_name, "origin");
    }

    #[tokio::test]
    async fn test_detect_gitlab_repo_targets_requested_remote() {
        let repo = TestRepo::with_initial_commit();
        repo.add_remote("origin", "https://gitlab.com/personal/repo.git");
        repo.add_remote("upstream", "https://gitlab.com/work/repo.git");

        let detected = detect_gitlab_repo(repo.path_str(), Some("upstream".to_string()))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(detected.project_path, "work/repo");
        assert_eq!(detected.remote_name, "upstream");
    }

    #[tokio::test]
    async fn test_detect_gitlab_repo_with_ssh_remote() {
        let repo = TestRepo::with_initial_commit();
        // Add a GitLab SSH remote
        repo.add_remote("origin", "git@gitlab.com:user/repo.git");

        let result = detect_gitlab_repo(repo.path_str(), None).await;
        assert!(result.is_ok());
        let detected = result.unwrap();
        assert!(detected.is_some());

        let info = detected.unwrap();
        assert_eq!(info.instance_url, "https://gitlab.com");
        assert_eq!(info.project_path, "user/repo");
    }

    #[tokio::test]
    async fn test_check_gitlab_connection_no_token() {
        let _policy = no_policy();
        let result = check_gitlab_connection("https://gitlab.com".to_string(), None).await;
        assert!(result.is_ok());
        let status = result.unwrap();
        assert!(!status.connected);
        assert!(status.user.is_none());
    }

    #[tokio::test]
    async fn test_check_gitlab_connection_empty_token() {
        let _policy = no_policy();
        let result =
            check_gitlab_connection("https://gitlab.com".to_string(), Some("".to_string())).await;
        assert!(result.is_ok());
        let status = result.unwrap();
        assert!(!status.connected);
    }

    // ========================================================================
    // Project Listing Tests
    // ========================================================================

    const PROJECT_PAGE_JSON: &str = r#"[
        {
            "id": 11,
            "name": "Gitnado",
            "path_with_namespace": "group/sub/gitnado",
            "description": "A git client",
            "visibility": "private",
            "http_url_to_repo": "https://gitlab.com/group/sub/gitnado.git",
            "web_url": "https://gitlab.com/group/sub/gitnado",
            "default_branch": "main",
            "last_activity_at": "2024-05-01T10:00:00Z"
        },
        {
            "id": 12,
            "name": "Docs",
            "path_with_namespace": "group/docs",
            "description": null,
            "visibility": "public",
            "http_url_to_repo": "https://gitlab.com/group/docs.git",
            "web_url": "https://gitlab.com/group/docs",
            "default_branch": null,
            "last_activity_at": null
        }
    ]"#;

    #[test]
    fn test_parse_gitlab_project_page_maps_fields() {
        let page = parse_gitlab_project_page(PROJECT_PAGE_JSON, 30, 1).expect("page should parse");

        assert_eq!(page.repositories.len(), 2);
        let first = &page.repositories[0];
        assert_eq!(first.id, "11");
        assert_eq!(first.name, "Gitnado");
        // The namespace is everything before the last path segment, so a
        // subgroup is preserved rather than truncated to the top-level group.
        assert_eq!(first.owner, "group/sub");
        assert_eq!(first.full_name, "group/sub/gitnado");
        assert!(first.is_private);
        assert_eq!(first.clone_url, "https://gitlab.com/group/sub/gitnado.git");
        assert_eq!(first.default_branch.as_deref(), Some("main"));
        assert_eq!(
            first.last_pushed_at.as_deref(),
            Some("2024-05-01T10:00:00Z")
        );
        assert!(!page.repositories[1].is_private);
    }

    #[test]
    fn test_parse_gitlab_project_page_internal_is_not_public() {
        // "internal" is visible to instance members only — showing it as public
        // would misreport who can see the project.
        let json = r#"[{
            "id": 1,
            "name": "x",
            "path_with_namespace": "g/x",
            "description": null,
            "visibility": "internal",
            "http_url_to_repo": "https://gitlab.com/g/x.git",
            "web_url": null,
            "default_branch": null,
            "last_activity_at": null
        }]"#;
        let page = parse_gitlab_project_page(json, 30, 1).expect("page should parse");
        assert!(page.repositories[0].is_private);
    }

    #[test]
    fn test_parse_gitlab_project_page_pagination() {
        // A full page means there may be another one; a short page ends it.
        assert_eq!(
            parse_gitlab_project_page(PROJECT_PAGE_JSON, 2, 1)
                .expect("page should parse")
                .next_page,
            Some(2)
        );
        assert_eq!(
            parse_gitlab_project_page(PROJECT_PAGE_JSON, 30, 1)
                .expect("page should parse")
                .next_page,
            None
        );
        assert_eq!(
            parse_gitlab_project_page(PROJECT_PAGE_JSON, 2, 3)
                .expect("page should parse")
                .next_page,
            Some(4)
        );
    }

    #[test]
    fn test_parse_gitlab_project_page_empty() {
        let page = parse_gitlab_project_page("[]", 30, 1).expect("page should parse");
        assert!(page.repositories.is_empty());
        assert_eq!(page.next_page, None);
    }

    #[test]
    fn test_map_project_list_error_auth() {
        let err = map_project_list_error(reqwest::StatusCode::UNAUTHORIZED, "401 Unauthorized");
        assert!(matches!(err, GitnadoError::AuthenticationRequired));

        let other = map_project_list_error(reqwest::StatusCode::INTERNAL_SERVER_ERROR, "boom");
        assert!(matches!(other, GitnadoError::OperationFailed(_)));
        assert!(other.to_string().contains("boom"));
    }

    #[tokio::test]
    async fn test_list_gitlab_projects_no_token() {
        let _policy = no_policy();
        let result = list_gitlab_projects("https://gitlab.com".to_string(), None, None, None).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_list_gitlab_merge_requests_no_token() {
        let _policy = no_policy();
        let result = list_gitlab_merge_requests(
            "https://gitlab.com".to_string(),
            "user/repo".to_string(),
            None,
            None,
            None,
            None,
            None,
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_get_gitlab_merge_request_no_token() {
        let _policy = no_policy();
        let result = get_gitlab_merge_request(
            "https://gitlab.com".to_string(),
            "user/repo".to_string(),
            1,
            None,
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_list_gitlab_issues_no_token() {
        let _policy = no_policy();
        let result = list_gitlab_issues(
            "https://gitlab.com".to_string(),
            "user/repo".to_string(),
            None,
            None,
            None,
            None,
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_list_gitlab_pipelines_no_token() {
        let _policy = no_policy();
        let result = list_gitlab_pipelines(
            "https://gitlab.com".to_string(),
            "user/repo".to_string(),
            None,
            None,
            None,
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_get_gitlab_labels_no_token() {
        let _policy = no_policy();
        let result = get_gitlab_labels(
            "https://gitlab.com".to_string(),
            "user/repo".to_string(),
            None,
        )
        .await;
        assert!(result.is_err());
    }

    #[test]
    fn test_gitlab_user_struct() {
        let user = GitLabUser {
            id: 123,
            username: "testuser".to_string(),
            name: "Test User".to_string(),
            avatar_url: Some("https://gitlab.com/avatar.png".to_string()),
            web_url: "https://gitlab.com/testuser".to_string(),
        };

        assert_eq!(user.id, 123);
        assert_eq!(user.username, "testuser");
        assert_eq!(user.name, "Test User");
    }

    #[test]
    fn test_gitlab_connection_status_struct() {
        let status = GitLabConnectionStatus {
            connected: true,
            user: Some(GitLabUser {
                id: 1,
                username: "test".to_string(),
                name: "Test".to_string(),
                avatar_url: None,
                web_url: "https://gitlab.com/test".to_string(),
            }),
            instance_url: "https://gitlab.com".to_string(),
        };

        assert!(status.connected);
        assert!(status.user.is_some());
    }

    #[test]
    fn test_detected_gitlab_repo_struct() {
        let repo_info = DetectedGitLabRepo {
            instance_url: "https://gitlab.com".to_string(),
            project_path: "user/repo".to_string(),
            remote_name: "origin".to_string(),
        };

        assert_eq!(repo_info.instance_url, "https://gitlab.com");
        assert_eq!(repo_info.project_path, "user/repo");
        assert_eq!(repo_info.remote_name, "origin");
    }

    #[test]
    fn test_create_merge_request_input_struct() {
        let input = CreateMergeRequestInput {
            title: "Test MR".to_string(),
            description: Some("Description".to_string()),
            source_branch: "feature".to_string(),
            target_branch: "main".to_string(),
            draft: Some(true),
        };

        assert_eq!(input.title, "Test MR");
        assert_eq!(input.source_branch, "feature");
        assert_eq!(input.target_branch, "main");
        assert_eq!(input.draft, Some(true));
    }

    #[test]
    fn test_create_gitlab_issue_input_struct() {
        let input = CreateGitLabIssueInput {
            title: "Test Issue".to_string(),
            description: Some("Issue description".to_string()),
            labels: Some(vec!["bug".to_string(), "urgent".to_string()]),
        };

        assert_eq!(input.title, "Test Issue");
        assert!(input.description.is_some());
        assert_eq!(input.labels.as_ref().unwrap().len(), 2);
    }

    #[test]
    fn test_gitlab_merge_request_struct() {
        let user = GitLabUser {
            id: 1,
            username: "author".to_string(),
            name: "Author Name".to_string(),
            avatar_url: None,
            web_url: "https://gitlab.com/author".to_string(),
        };

        let mr = GitLabMergeRequest {
            iid: 42,
            title: "Test MR".to_string(),
            description: Some("MR description".to_string()),
            state: "opened".to_string(),
            author: user,
            created_at: "2024-01-01T00:00:00Z".to_string(),
            source_branch: "feature".to_string(),
            target_branch: "main".to_string(),
            draft: false,
            web_url: "https://gitlab.com/user/repo/-/merge_requests/42".to_string(),
            merge_status: "can_be_merged".to_string(),
            head_sha: Some("deadbeef".to_string()),
            is_cross_repository: false,
            merged_at: None,
        };

        assert_eq!(mr.iid, 42);
        assert_eq!(mr.state, "opened");
        assert!(!mr.draft);
    }

    #[test]
    fn test_gitlab_issue_struct() {
        let author = GitLabUser {
            id: 1,
            username: "author".to_string(),
            name: "Author Name".to_string(),
            avatar_url: None,
            web_url: "https://gitlab.com/author".to_string(),
        };

        let issue = GitLabIssue {
            iid: 10,
            title: "Test Issue".to_string(),
            description: Some("Issue description".to_string()),
            state: "opened".to_string(),
            author,
            assignees: vec![],
            labels: vec!["bug".to_string()],
            created_at: "2024-01-01T00:00:00Z".to_string(),
            web_url: "https://gitlab.com/user/repo/-/issues/10".to_string(),
        };

        assert_eq!(issue.iid, 10);
        assert_eq!(issue.labels.len(), 1);
        assert!(issue.assignees.is_empty());
    }

    #[test]
    fn test_gitlab_pipeline_struct() {
        let pipeline = GitLabPipeline {
            id: 1000,
            iid: 50,
            status: "success".to_string(),
            source: "push".to_string(),
            r#ref: "main".to_string(),
            sha: "abc123".to_string(),
            created_at: "2024-01-01T00:00:00Z".to_string(),
            updated_at: "2024-01-01T01:00:00Z".to_string(),
            web_url: "https://gitlab.com/user/repo/-/pipelines/1000".to_string(),
        };

        assert_eq!(pipeline.id, 1000);
        assert_eq!(pipeline.iid, 50);
        assert_eq!(pipeline.status, "success");
        assert_eq!(pipeline.r#ref, "main");
    }

    #[test]
    fn test_parse_gitlab_mr_comments_and_inline_position() {
        let json = r#"[
            {
                "id": 301,
                "body": "General MR note",
                "created_at": "2024-06-01T10:00:00Z",
                "author": {
                    "id": 1,
                    "username": "alice",
                    "name": "Alice",
                    "avatar_url": "https://gitlab.com/uploads/alice.png",
                    "web_url": "https://gitlab.com/alice"
                }
            },
            {
                "id": 302,
                "body": "Diff note on line 25",
                "created_at": "2024-06-01T10:05:00Z",
                "author": {
                    "id": 2,
                    "username": "bob",
                    "name": "Bob",
                    "avatar_url": null,
                    "web_url": "https://gitlab.com/bob"
                },
                "position": {
                    "new_path": "src/service.rs",
                    "new_line": 25
                }
            }
        ]"#;

        let comments = parse_gitlab_mr_comments(json).expect("notes should parse");
        assert_eq!(comments.len(), 2);

        assert_eq!(comments[0].id, "301");
        assert_eq!(comments[0].author, "alice");
        assert_eq!(
            comments[0].avatar_url.as_deref(),
            Some("https://gitlab.com/uploads/alice.png")
        );
        assert_eq!(comments[0].body, "General MR note");
        assert_eq!(comments[0].file_path, None);
        assert_eq!(comments[0].line, None);

        assert_eq!(comments[1].id, "302");
        assert_eq!(comments[1].author, "bob");
        assert_eq!(comments[1].avatar_url, None);
        assert_eq!(comments[1].file_path.as_deref(), Some("src/service.rs"));
        assert_eq!(comments[1].line, Some(25));
    }

    #[test]
    fn test_gitlab_mr_comment_payload_and_serialization() {
        let payload = build_gitlab_mr_comment_payload("LGTM!");
        assert_eq!(payload["body"], "LGTM!");

        let single_json = r#"{
            "id": 999,
            "body": "LGTM!",
            "created_at": "2024-06-01T10:10:00Z",
            "author": {
                "id": 1,
                "username": "alice",
                "name": "Alice",
                "avatar_url": null,
                "web_url": "https://gitlab.com/alice"
            }
        }"#;
        let parsed = parse_gitlab_mr_comment_item(single_json).expect("note item should parse");
        let serialized = serde_json::to_string(&parsed).expect("serialize should succeed");
        assert!(serialized.contains("\"createdAt\""));
        assert!(serialized.contains("\"filePath\""));
        assert!(!serialized.contains("created_at"));
    }

    #[tokio::test]
    async fn test_gitlab_mr_comments_refused_in_offline_mode() {
        let _guard = crate::services::security::test_support::offline();

        let get_err = get_gitlab_mr_comments(
            "https://gitlab.com".to_string(),
            "group/project".to_string(),
            42,
            Some("glpat-test".to_string()),
        )
        .await
        .expect_err("offline mode should block get_gitlab_mr_comments");
        assert!(matches!(get_err, GitnadoError::NetworkBlocked(_)));

        let post_err = add_gitlab_mr_comment(
            "https://gitlab.com".to_string(),
            "group/project".to_string(),
            42,
            "Blocked note".to_string(),
            Some("glpat-test".to_string()),
        )
        .await
        .expect_err("offline mode should block add_gitlab_mr_comment");
        assert!(matches!(post_err, GitnadoError::NetworkBlocked(_)));
    }
}
