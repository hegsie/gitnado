//! Azure DevOps Integration Commands
//!
//! Provides integration with Azure DevOps for pull requests, work items, and pipelines.

use crate::error::{GitnadoError, Result};
use crate::models::{ProviderRepository, ProviderRepositoryPage, ProviderUserStatus};
use crate::services::provider_http;
use serde::{Deserialize, Serialize};
use tauri::command;
use tracing::{debug, error, info};

const AZURE_DEVOPS_API_VERSION: &str = "7.1";

/// Helper to resolve token from parameter
/// Returns an error if no token is provided
pub(crate) fn resolve_ado_token(token: Option<String>) -> Result<String> {
    match token {
        Some(t) if !t.is_empty() => Ok(t),
        _ => Err(GitnadoError::OperationFailed(
            "Azure DevOps token not configured".to_string(),
        )),
    }
}

// ============================================================================
// Types
// ============================================================================

/// Azure DevOps user info
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoUser {
    pub id: String,
    pub display_name: String,
    pub unique_name: String,
    pub image_url: Option<String>,
}

/// Azure DevOps connection status
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoConnectionStatus {
    pub connected: bool,
    pub user: Option<AdoUser>,
    pub organization: Option<String>,
}

/// Detected Azure DevOps repository info
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedAdoRepo {
    pub organization: String,
    pub project: String,
    pub repository: String,
    pub remote_name: String,
}

/// Pull request summary
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoPullRequest {
    pub pull_request_id: u32,
    pub title: String,
    pub description: Option<String>,
    pub status: String,
    pub created_by: AdoUser,
    pub creation_date: String,
    pub source_ref_name: String,
    pub target_ref_name: String,
    pub is_draft: bool,
    pub url: String,
    pub repository_id: String,
    pub head_sha: Option<String>,
    #[serde(default)]
    pub is_cross_repository: bool,
    #[serde(default)]
    pub merged_at: Option<String>,
}

/// Create pull request input
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAdoPullRequestInput {
    pub title: String,
    pub description: Option<String>,
    pub source_ref_name: String,
    pub target_ref_name: String,
    pub is_draft: Option<bool>,
}

/// Azure DevOps Pull Request Comment
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoPrComment {
    pub id: String,
    pub author: String,
    pub avatar_url: Option<String>,
    pub body: String,
    pub created_at: String,
    pub file_path: Option<String>,
    pub line: Option<u32>,
}

/// Work item summary
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoWorkItem {
    pub id: u32,
    pub title: String,
    pub work_item_type: String,
    pub state: String,
    pub assigned_to: Option<AdoUser>,
    pub created_date: String,
    pub url: String,
}

/// Create work item input
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateAdoWorkItemInput {
    pub work_item_type: Option<String>,
    pub title: String,
    pub description: Option<String>,
    /// Identity (unique name / UPN) to assign the new work item to. The dialog
    /// passes the signed-in user so a created item shows up in the `@Me`-scoped
    /// Work Items list instead of being created unassigned and vanishing.
    pub assigned_to: Option<String>,
}

/// Pipeline run summary
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoPipelineRun {
    pub id: u32,
    pub name: String,
    pub state: String,
    pub result: Option<String>,
    pub created_date: String,
    pub finished_date: Option<String>,
    pub source_branch: String,
    pub url: String,
}

/// Azure DevOps organization (account) the signed-in user belongs to.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoOrganization {
    pub id: String,
    pub name: String,
    pub url: String,
}

// ============================================================================
// Helper Functions
// ============================================================================

pub(crate) fn get_auth_header(token: &str) -> String {
    // OAuth tokens (from Entra ID) use Bearer auth
    // PATs use Basic auth with empty username
    if token.starts_with("ey") {
        // JWT/OAuth token — use Bearer
        format!("Bearer {}", token)
    } else {
        // PAT — use Basic auth with empty username
        provider_http::basic_auth_header("", token)
    }
}

/// The API host every outbound Azure DevOps call in this module reaches.
///
/// The identity endpoints live on `vssps.dev.azure.com` and
/// `app.vssps.visualstudio.com`, but the allowlist is checked against
/// `dev.azure.com` — the same host the frontend gate checks
/// (`providerApiHost` in src/services/git.service.ts). Being stricter here
/// would refuse an operation the user can see being allowed in Settings.
const ADO_API_HOST: &str = "https://dev.azure.com";

/// The HTTP client every outbound Azure DevOps call goes through — see the note
/// on GitHub's `api_client` for why the gate lives on the client constructor.
fn api_client() -> Result<reqwest::Client> {
    provider_http::ensure_url_allowed(ADO_API_HOST)?;
    provider_http::build_provider_http_client()
}

fn build_api_url(organization: &str, project: &str, path: &str) -> String {
    format!(
        "https://dev.azure.com/{}/{}/_apis/{}?api-version={}",
        organization, project, path, AZURE_DEVOPS_API_VERSION
    )
}

fn build_api_url_with_params(
    organization: &str,
    project: &str,
    path: &str,
    params: &str,
) -> String {
    format!(
        "https://dev.azure.com/{}/{}/_apis/{}?api-version={}&{}",
        organization, project, path, AZURE_DEVOPS_API_VERSION, params
    )
}

/// Build the `searchCriteria.status` query fragment for a PR status filter.
///
/// Azure DevOps defaults `searchCriteria.status` to `active` when the parameter
/// is omitted, so omitting it is *not* "All" — a caller wanting every state must
/// pass the `all` status explicitly. `None` here means only "no filter
/// supplied", which leaves that server default in place.
fn ado_pr_status_param(status: Option<&str>) -> Option<String> {
    status.map(|s| format!("searchCriteria.status={}", s))
}

/// Default page size for the pull-request listing.
///
/// Kept in sync with PULL_REQUESTS_PAGE_SIZE in gn-azure-devops-dialog.ts, which
/// discloses it to the user.
const PULL_REQUESTS_DEFAULT_TOP: u32 = 100;

/// Build the `pullrequests` query fragment: an explicit page size plus the
/// optional status filter.
///
/// Omitting `$top` does not mean "everything" — Azure DevOps still applies a
/// server-side default page size, so the list was silently truncated with no
/// number the UI could disclose. Sending `$top` makes the cap ours and lets the
/// dialog say how many it is showing.
fn ado_pr_query_params(status: Option<&str>, top: u32, skip: Option<u32>) -> String {
    let mut base = match ado_pr_status_param(status) {
        Some(status_param) => format!("$top={}&{}", top, status_param),
        None => format!("$top={}", top),
    };
    if let Some(s) = skip {
        if s > 0 {
            base.push_str(&format!("&$skip={}", s));
        }
    }
    base
}

// ============================================================================
// Connection Commands
// ============================================================================

/// Check Azure DevOps connection status
#[command]
pub async fn check_ado_connection(
    organization: String,
    token: Option<String>,
) -> Result<AdoConnectionStatus> {
    debug!("Checking Azure DevOps connection for org: {}", organization);

    // Use provided token - no fallback to file storage
    let token = match token {
        Some(t) if !t.is_empty() => {
            debug!("Using provided token (length: {})", t.len());
            t
        }
        _ => {
            debug!("No Azure DevOps token provided");
            return Ok(AdoConnectionStatus {
                connected: false,
                user: None,
                organization: Some(organization),
            });
        }
    };

    let client = api_client()?;

    // Use the profile endpoint to verify connection and get user info
    let url = format!(
        "https://vssps.dev.azure.com/{}/_apis/profile/profiles/me?api-version={}",
        organization, AZURE_DEVOPS_API_VERSION
    );
    debug!("Requesting: {}", url);

    let response = client
        .get(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            error!("HTTP request failed: {}", e);
            GitnadoError::OperationFailed(format!("Failed to check connection: {}", e))
        })?;

    debug!("Response status: {}", response.status());

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        let error_msg = if body.is_empty() {
            match status.as_u16() {
                401 => "Invalid or expired token. Please check your PAT.".to_string(),
                403 => "Access denied. Ensure your PAT has the required scopes.".to_string(),
                404 => "Organization not found. Please check the organization name.".to_string(),
                _ => "Unknown error".to_string(),
            }
        } else {
            body.clone()
        };
        error!(
            "Azure DevOps API error: status={}, body={}",
            status,
            if body.is_empty() { "<empty>" } else { &body }
        );
        return Err(GitnadoError::OperationFailed(format!(
            "Azure DevOps connection failed ({}): {}",
            status, error_msg
        )));
    }

    #[derive(Deserialize)]
    struct ProfileData {
        id: String,
        #[serde(rename = "displayName")]
        display_name: String,
        #[serde(rename = "emailAddress")]
        email_address: Option<String>,
    }

    let data: ProfileData = response.json().await.map_err(|e| {
        error!("Failed to parse profile data: {}", e);
        GitnadoError::OperationFailed(format!("Failed to parse profile data: {}", e))
    })?;

    info!(
        "Successfully connected to Azure DevOps as: {}",
        data.display_name
    );

    Ok(AdoConnectionStatus {
        connected: true,
        user: Some(AdoUser {
            id: data.id.clone(),
            display_name: data.display_name.clone(),
            unique_name: data
                .email_address
                .unwrap_or_else(|| data.display_name.clone()),
            image_url: None,
        }),
        organization: Some(organization),
    })
}

/// Detect Azure DevOps repository from git remotes
#[command]
pub async fn detect_ado_repo(
    path: String,
    remote_name: Option<String>,
) -> Result<Option<DetectedAdoRepo>> {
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
                    if let Some(repo_info) = parse_ado_url(url) {
                        return Ok(Some(DetectedAdoRepo {
                            organization: repo_info.0,
                            project: repo_info.1,
                            repository: repo_info.2,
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

/// Get a single pull request by ID
#[command]
pub async fn get_ado_pull_request(
    organization: String,
    project: String,
    repository: String,
    pull_request_id: u32,
    token: Option<String>,
) -> Result<AdoPullRequest> {
    let token = resolve_ado_token(token)?;

    let url = build_api_url(
        &organization,
        &project,
        &format!(
            "git/repositories/{}/pullrequests/{}",
            repository, pull_request_id
        ),
    );

    let client = api_client()?;
    let response = client
        .get(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to fetch pull request: {}", e))
        })?;
    let response = provider_http::check_provider_response(response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct ApiPullRequest {
        #[serde(rename = "pullRequestId")]
        pull_request_id: u32,
        title: String,
        description: Option<String>,
        status: String,
        #[serde(rename = "createdBy")]
        created_by: ApiUser,
        #[serde(rename = "creationDate")]
        creation_date: String,
        #[serde(rename = "sourceRefName")]
        source_ref_name: String,
        #[serde(rename = "targetRefName")]
        target_ref_name: String,
        #[serde(rename = "isDraft")]
        is_draft: Option<bool>,
        repository: ApiRepository,
        #[serde(rename = "lastMergeSourceCommit", default)]
        last_merge_source_commit: Option<ApiCommitRef>,
    }

    #[derive(Deserialize)]
    struct ApiCommitRef {
        #[serde(rename = "commitId")]
        commit_id: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: String,
        #[serde(rename = "displayName")]
        display_name: String,
        #[serde(rename = "uniqueName")]
        unique_name: String,
        #[serde(rename = "imageUrl")]
        image_url: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiRepository {
        id: String,
    }

    let pr: ApiPullRequest = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse pull request: {}", e))
    })?;

    Ok(AdoPullRequest {
        pull_request_id: pr.pull_request_id,
        title: pr.title,
        description: pr.description,
        status: pr.status,
        created_by: AdoUser {
            id: pr.created_by.id,
            display_name: pr.created_by.display_name,
            unique_name: pr.created_by.unique_name,
            image_url: pr.created_by.image_url,
        },
        creation_date: pr.creation_date,
        source_ref_name: pr.source_ref_name.replace("refs/heads/", ""),
        target_ref_name: pr.target_ref_name.replace("refs/heads/", ""),
        is_draft: pr.is_draft.unwrap_or(false),
        url: format!(
            "https://dev.azure.com/{}/{}/_git/{}/pullrequest/{}",
            organization, project, repository, pr.pull_request_id
        ),
        repository_id: pr.repository.id,
        head_sha: pr.last_merge_source_commit.and_then(|c| c.commit_id),
        is_cross_repository: false,
        merged_at: None,
    })
}

fn parse_ado_url(url: &str) -> Option<(String, String, String)> {
    // Azure DevOps URLs can be in multiple formats:
    // https://dev.azure.com/{org}/{project}/_git/{repo}
    // https://{org}@dev.azure.com/{org}/{project}/_git/{repo}
    // https://{org}.visualstudio.com/{project}/_git/{repo}
    // git@ssh.dev.azure.com:v3/{org}/{project}/{repo}

    // Check SSH format first (before HTTPS check since it also contains dev.azure.com)
    if url.starts_with("git@ssh.dev.azure.com:v3/") {
        let path = url.trim_start_matches("git@ssh.dev.azure.com:v3/");
        let parts: Vec<&str> = path.split('/').collect();
        if parts.len() >= 3 {
            let org = parts[0].to_string();
            let project = parts[1].to_string();
            let repo = parts[2].trim_end_matches(".git").to_string();
            return Some((org, project, repo));
        }
    }

    if url.contains("dev.azure.com") || url.contains("visualstudio.com") {
        // HTTPS format
        let url = url
            .trim_start_matches("https://")
            .trim_start_matches("http://");

        // Remove username@ prefix if present
        let url = if let Some(at_pos) = url.find('@') {
            &url[at_pos + 1..]
        } else {
            url
        };

        // dev.azure.com/{org}/{project}/_git/{repo}
        if url.starts_with("dev.azure.com/") {
            let parts: Vec<&str> = url.split('/').collect();
            if parts.len() >= 5 && parts[3] == "_git" {
                let org = parts[1].to_string();
                let project = parts[2].to_string();
                let repo = parts[4].trim_end_matches(".git").to_string();
                return Some((org, project, repo));
            }
        }

        // {org}.visualstudio.com/{project}/_git/{repo}
        if url.contains(".visualstudio.com/") {
            let parts: Vec<&str> = url.split('/').collect();
            if parts.len() >= 4 && parts[2] == "_git" {
                let org = parts[0].split('.').next().unwrap_or("").to_string();
                let project = parts[1].to_string();
                let repo = parts[3].trim_end_matches(".git").to_string();
                return Some((org, project, repo));
            }
        }
    }

    None
}

// ============================================================================
// Pull Request Commands
// ============================================================================

/// List pull requests for a repository
#[command]
#[allow(clippy::too_many_arguments)]
pub async fn list_ado_pull_requests(
    organization: String,
    project: String,
    repository: String,
    status: Option<String>,
    top: Option<u32>,
    skip: Option<u32>,
    token: Option<String>,
    source_branch: Option<String>,
) -> Result<Vec<AdoPullRequest>> {
    let token = resolve_ado_token(token)?;

    let top = top.unwrap_or(PULL_REQUESTS_DEFAULT_TOP);
    let path = format!("git/repositories/{}/pullrequests", repository);
    let url = build_api_url_with_params(
        &organization,
        &project,
        &path,
        &ado_pr_query_params(status.as_deref(), top, skip),
    );

    let client = api_client()?;
    let mut request = client.get(&url);
    if let Some(branch) = source_branch.as_deref().filter(|b| !b.is_empty()) {
        request = request.query(&[(
            "searchCriteria.sourceRefName",
            format!("refs/heads/{}", branch),
        )]);
    }
    let response = request
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to fetch pull requests: {}", e))
        })?;
    let response = provider_http::check_provider_response(response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct ApiResponse {
        value: Vec<ApiPullRequest>,
    }

    #[derive(Deserialize)]
    struct ApiPullRequest {
        #[serde(rename = "pullRequestId")]
        pull_request_id: u32,
        title: String,
        description: Option<String>,
        status: String,
        #[serde(rename = "createdBy")]
        created_by: ApiUser,
        #[serde(rename = "creationDate")]
        creation_date: String,
        #[serde(rename = "sourceRefName")]
        source_ref_name: String,
        #[serde(rename = "targetRefName")]
        target_ref_name: String,
        #[serde(rename = "isDraft")]
        is_draft: Option<bool>,
        repository: ApiRepository,
        #[serde(rename = "lastMergeSourceCommit", default)]
        last_merge_source_commit: Option<ApiCommitRef>,
        #[serde(rename = "forkSource", default)]
        fork_source: Option<serde_json::Value>,
        #[serde(rename = "closedDate", default)]
        closed_date: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiCommitRef {
        #[serde(rename = "commitId")]
        commit_id: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: String,
        #[serde(rename = "displayName")]
        display_name: String,
        #[serde(rename = "uniqueName")]
        unique_name: String,
        #[serde(rename = "imageUrl")]
        image_url: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiRepository {
        id: String,
    }

    let data: ApiResponse = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse pull requests: {}", e))
    })?;

    Ok(data
        .value
        .into_iter()
        .map(|pr| AdoPullRequest {
            pull_request_id: pr.pull_request_id,
            title: pr.title,
            description: pr.description,
            status: pr.status,
            created_by: AdoUser {
                id: pr.created_by.id,
                display_name: pr.created_by.display_name,
                unique_name: pr.created_by.unique_name,
                image_url: pr.created_by.image_url,
            },
            creation_date: pr.creation_date,
            source_ref_name: pr.source_ref_name.replace("refs/heads/", ""),
            target_ref_name: pr.target_ref_name.replace("refs/heads/", ""),
            is_draft: pr.is_draft.unwrap_or(false),
            url: format!(
                "https://dev.azure.com/{}/{}/_git/{}/pullrequest/{}",
                organization, project, repository, pr.pull_request_id
            ),
            repository_id: pr.repository.id,
            head_sha: pr.last_merge_source_commit.and_then(|c| c.commit_id),
            is_cross_repository: pr.fork_source.is_some(),
            merged_at: pr.closed_date,
        })
        .collect())
}

/// Create a pull request
#[command]
pub async fn create_ado_pull_request(
    organization: String,
    project: String,
    repository: String,
    input: CreateAdoPullRequestInput,
    token: Option<String>,
) -> Result<AdoPullRequest> {
    let token = resolve_ado_token(token)?;

    let url = build_api_url(
        &organization,
        &project,
        &format!("git/repositories/{}/pullrequests", repository),
    );

    #[derive(Serialize)]
    struct CreatePrBody {
        #[serde(rename = "sourceRefName")]
        source_ref_name: String,
        #[serde(rename = "targetRefName")]
        target_ref_name: String,
        title: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(rename = "isDraft", skip_serializing_if = "Option::is_none")]
        is_draft: Option<bool>,
    }

    let body = CreatePrBody {
        source_ref_name: format!("refs/heads/{}", input.source_ref_name),
        target_ref_name: format!("refs/heads/{}", input.target_ref_name),
        title: input.title,
        description: input.description,
        is_draft: input.is_draft,
    };

    let client = api_client()?;
    let response = client
        .post(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .json(&body)
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to create pull request: {}", e))
        })?;
    let response = provider_http::check_provider_response(response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct ApiPullRequest {
        #[serde(rename = "pullRequestId")]
        pull_request_id: u32,
        title: String,
        description: Option<String>,
        status: String,
        #[serde(rename = "createdBy")]
        created_by: ApiUser,
        #[serde(rename = "creationDate")]
        creation_date: String,
        #[serde(rename = "sourceRefName")]
        source_ref_name: String,
        #[serde(rename = "targetRefName")]
        target_ref_name: String,
        #[serde(rename = "isDraft")]
        is_draft: Option<bool>,
        repository: ApiRepository,
        #[serde(rename = "lastMergeSourceCommit", default)]
        last_merge_source_commit: Option<ApiCommitRef>,
    }

    #[derive(Deserialize)]
    struct ApiCommitRef {
        #[serde(rename = "commitId")]
        commit_id: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiUser {
        id: String,
        #[serde(rename = "displayName")]
        display_name: String,
        #[serde(rename = "uniqueName")]
        unique_name: String,
        #[serde(rename = "imageUrl")]
        image_url: Option<String>,
    }

    #[derive(Deserialize)]
    struct ApiRepository {
        id: String,
    }

    let pr: ApiPullRequest = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse pull request: {}", e))
    })?;

    Ok(AdoPullRequest {
        pull_request_id: pr.pull_request_id,
        title: pr.title,
        description: pr.description,
        status: pr.status,
        created_by: AdoUser {
            id: pr.created_by.id,
            display_name: pr.created_by.display_name,
            unique_name: pr.created_by.unique_name,
            image_url: pr.created_by.image_url,
        },
        creation_date: pr.creation_date,
        source_ref_name: pr.source_ref_name.replace("refs/heads/", ""),
        target_ref_name: pr.target_ref_name.replace("refs/heads/", ""),
        is_draft: pr.is_draft.unwrap_or(false),
        url: format!(
            "https://dev.azure.com/{}/{}/_git/{}/pullrequest/{}",
            organization, project, repository, pr.pull_request_id
        ),
        repository_id: pr.repository.id,
        head_sha: pr.last_merge_source_commit.and_then(|c| c.commit_id),
        is_cross_repository: false,
        merged_at: None,
    })
}

#[derive(Deserialize)]
struct AdoThreadPosition {
    line: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdoThreadContext {
    #[serde(default)]
    file_path: Option<String>,
    #[serde(default)]
    right_file_start: Option<AdoThreadPosition>,
    #[serde(default)]
    left_file_start: Option<AdoThreadPosition>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdoCommentAuthor {
    display_name: String,
    #[serde(default)]
    image_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdoThreadComment {
    id: u64,
    author: AdoCommentAuthor,
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    published_date: Option<String>,
    #[serde(default)]
    is_deleted: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AdoPrThread {
    id: u64,
    #[serde(default)]
    comments: Vec<AdoThreadComment>,
    #[serde(default)]
    thread_context: Option<AdoThreadContext>,
}

#[derive(Deserialize)]
struct AdoPrThreadsResponse {
    value: Vec<AdoPrThread>,
}

fn map_ado_thread_comments(thread: AdoPrThread) -> Vec<AdoPrComment> {
    let file_path = thread
        .thread_context
        .as_ref()
        .and_then(|tc| tc.file_path.clone())
        .filter(|s| !s.is_empty());
    let line = thread
        .thread_context
        .as_ref()
        .and_then(|tc| tc.right_file_start.as_ref().or(tc.left_file_start.as_ref()))
        .map(|pos| pos.line);
    let thread_id = thread.id;

    thread
        .comments
        .into_iter()
        .filter(|c| !c.is_deleted.unwrap_or(false))
        .filter_map(|c| {
            let body = c.content.unwrap_or_default();
            if body.trim().is_empty() {
                return None;
            }
            Some(AdoPrComment {
                id: format!("{}-{}", thread_id, c.id),
                author: c.author.display_name,
                avatar_url: c.author.image_url.filter(|s| !s.is_empty()),
                body,
                created_at: c.published_date.unwrap_or_default(),
                file_path: file_path.clone(),
                line,
            })
        })
        .collect()
}

fn parse_ado_pr_threads(json: &str) -> Result<Vec<AdoPrComment>> {
    let parsed: AdoPrThreadsResponse = serde_json::from_str(json).map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse ADO PR threads: {}", e))
    })?;
    Ok(parsed
        .value
        .into_iter()
        .flat_map(map_ado_thread_comments)
        .collect())
}

fn parse_ado_created_thread(json: &str) -> Result<AdoPrComment> {
    let thread: AdoPrThread = serde_json::from_str(json).map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse created ADO PR thread: {}", e))
    })?;
    map_ado_thread_comments(thread)
        .into_iter()
        .next()
        .ok_or_else(|| {
            GitnadoError::OperationFailed("Created ADO PR thread contained no comment".to_string())
        })
}

fn build_ado_pr_comment_payload(
    content: &str,
    file_path: Option<&str>,
    line: Option<u32>,
) -> serde_json::Value {
    let clean_path = file_path.map(str::trim).filter(|p| !p.is_empty());
    let mut payload = serde_json::json!({
        "comments": [
            {
                "parentCommentId": 0,
                "content": content,
                "commentType": 1
            }
        ],
        "status": 1
    });

    if let Some(path) = clean_path {
        let normalized_path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{}", path)
        };
        let mut tc = serde_json::json!({
            "filePath": normalized_path
        });
        if let Some(line_num) = line {
            tc["rightFileStart"] = serde_json::json!({ "line": line_num, "offset": 1 });
            tc["rightFileEnd"] = serde_json::json!({ "line": line_num, "offset": 1 });
        }
        payload["threadContext"] = tc;
    }

    payload
}

/// Get comments from all pull request threads
#[command]
pub async fn get_ado_pr_comments(
    organization: String,
    project: String,
    repository: String,
    pull_request_id: u32,
    token: Option<String>,
) -> Result<Vec<AdoPrComment>> {
    let client = api_client()?;
    let token = resolve_ado_token(token)?;

    // `parse_ado_url` retains percent-encoded segments, so follow the exact URL
    // construction pattern used by `list_ado_pull_requests` / `get_ado_pull_request`.
    let url = build_api_url(
        &organization,
        &project,
        &format!(
            "git/repositories/{}/pullRequests/{}/threads",
            repository, pull_request_id
        ),
    );

    let response = client
        .get(&url)
        .header("Authorization", get_auth_header(&token))
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to fetch ADO PR comments: {}", e))
        })?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "Failed to fetch ADO PR comments ({}): {}",
            status, body
        )));
    }

    let body = response.text().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to read ADO PR comments: {}", e))
    })?;

    parse_ado_pr_threads(&body)
}

/// Add a pull request comment thread (general or inline)
#[allow(clippy::too_many_arguments)]
#[command]
pub async fn add_ado_pr_comment(
    organization: String,
    project: String,
    repository: String,
    pull_request_id: u32,
    content: String,
    file_path: Option<String>,
    line: Option<u32>,
    token: Option<String>,
) -> Result<AdoPrComment> {
    let client = api_client()?;
    let token = resolve_ado_token(token)?;

    let url = build_api_url(
        &organization,
        &project,
        &format!(
            "git/repositories/{}/pullRequests/{}/threads",
            repository, pull_request_id
        ),
    );

    let payload = build_ado_pr_comment_payload(&content, file_path.as_deref(), line);

    let response = client
        .post(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .json(&payload)
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to post ADO PR comment: {}", e))
        })?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(format!(
            "Failed to post ADO PR comment ({}): {}",
            status, body
        )));
    }

    let body = response.text().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to read ADO PR comment response: {}", e))
    })?;

    parse_ado_created_thread(&body)
}

// ============================================================================
// Work Item Commands
// ============================================================================

/// Get work items by IDs
#[command]
pub async fn get_ado_work_items(
    organization: String,
    project: String,
    ids: Vec<u32>,
    token: Option<String>,
) -> Result<Vec<AdoWorkItem>> {
    if ids.is_empty() {
        return Ok(vec![]);
    }

    let token = resolve_ado_token(token)?;

    let ids_str = ids
        .iter()
        .map(|id| id.to_string())
        .collect::<Vec<_>>()
        .join(",");

    let url = build_api_url_with_params(
        &organization,
        &project,
        "wit/workitems",
        &format!("ids={}&fields=System.Id,System.Title,System.WorkItemType,System.State,System.AssignedTo,System.CreatedDate", ids_str),
    );

    let client = api_client()?;
    let response = client
        .get(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to fetch work items: {}", e)))?;
    let response = provider_http::check_provider_response(response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct ApiResponse {
        value: Vec<ApiWorkItem>,
    }

    #[derive(Deserialize)]
    struct ApiWorkItem {
        id: u32,
        fields: ApiFields,
    }

    #[derive(Deserialize)]
    struct ApiFields {
        #[serde(rename = "System.Title")]
        title: String,
        #[serde(rename = "System.WorkItemType")]
        work_item_type: String,
        #[serde(rename = "System.State")]
        state: String,
        #[serde(rename = "System.AssignedTo")]
        assigned_to: Option<ApiIdentity>,
        #[serde(rename = "System.CreatedDate")]
        created_date: String,
    }

    #[derive(Deserialize)]
    struct ApiIdentity {
        id: String,
        #[serde(rename = "displayName")]
        display_name: String,
        #[serde(rename = "uniqueName")]
        unique_name: String,
        #[serde(rename = "imageUrl")]
        image_url: Option<String>,
    }

    let data: ApiResponse = response
        .json()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse work items: {}", e)))?;

    Ok(data
        .value
        .into_iter()
        .map(|wi| AdoWorkItem {
            id: wi.id,
            title: wi.fields.title,
            work_item_type: wi.fields.work_item_type,
            state: wi.fields.state,
            assigned_to: wi.fields.assigned_to.map(|u| AdoUser {
                id: u.id,
                display_name: u.display_name,
                unique_name: u.unique_name,
                image_url: u.image_url,
            }),
            created_date: wi.fields.created_date,
            url: format!(
                "https://dev.azure.com/{}/_workitems/edit/{}",
                organization, wi.id
            ),
        })
        .collect())
}

/// Default number of work items fetched for the "My Work Items" list. When the
/// caller receives exactly this many, more may exist — the dialog surfaces a
/// "capped" hint.
///
/// Kept in sync with WORK_ITEMS_PAGE_SIZE in gn-azure-devops-dialog.ts, which
/// discloses it to the user.
const WORK_ITEMS_DEFAULT_LIMIT: u32 = 50;

/// Resolve how many work items to fetch details for.
///
/// The dialog discloses the size it asked for ("Showing your N most recent"), so
/// taking the size from the caller keeps the number the request caps at and the
/// number the hint quotes the same value, instead of two literals that drift.
fn work_items_limit(limit: Option<u32>) -> usize {
    limit.unwrap_or(WORK_ITEMS_DEFAULT_LIMIT) as usize
}

/// Build the WIQL for the work-items list.
///
/// Scoped to the signed-in user's assigned items (`@Me`): a project-wide flat
/// query returns every work item, which Azure DevOps rejects with VS402337
/// ("size limit of 20000") on large projects — and "my work items" is the
/// intended result anyway. `@Me` keeps the result set well under the cap. The
/// optional `state` value is single-quote-escaped so it can't break out of the
/// WIQL string literal.
fn build_work_items_wiql(state: Option<&str>) -> String {
    let state_clause = state
        .map(|s| format!(" AND [System.State] = '{}'", s.replace('\'', "''")))
        .unwrap_or_default();
    format!(
        "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.AssignedTo] = @Me{} ORDER BY [System.CreatedDate] DESC",
        state_clause
    )
}

/// Map an Azure DevOps WIQL error body to a friendly, actionable message.
/// Returns `None` when the body is not a recognized size-limit error.
fn map_wiql_error_body(body: &str) -> Option<String> {
    if body.contains("VS402337") || body.contains("QueryResultSizeLimitExceeded") {
        // The list is already scoped to the signed-in user, so this only happens
        // with an unusually large personal backlog — point the user at the web UI.
        Some(
            "You have too many assigned work items to list here. Open this project in Azure DevOps to view them.".to_string(),
        )
    } else {
        None
    }
}

/// Query work items assigned to current user
#[command]
pub async fn query_ado_work_items(
    organization: String,
    project: String,
    state: Option<String>,
    limit: Option<u32>,
    token: Option<String>,
) -> Result<Vec<AdoWorkItem>> {
    let token = resolve_ado_token(token)?;

    let wiql = build_work_items_wiql(state.as_deref());

    let url = build_api_url(&organization, &project, "wit/wiql");

    #[derive(Serialize)]
    struct WiqlQuery {
        query: String,
    }

    let client = api_client()?;
    let response = client
        .post(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .json(&WiqlQuery { query: wiql })
        .send()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to query work items: {}", e)))?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        // Azure DevOps caps a flat WIQL result at 20000 work items (VS402337).
        // Surface a clear, actionable message instead of the raw API JSON.
        if let Some(message) = map_wiql_error_body(&body) {
            return Err(GitnadoError::OperationFailed(message));
        }
        return Err(GitnadoError::OperationFailed(format!(
            "Azure DevOps API error {}: {}",
            status, body
        )));
    }

    #[derive(Deserialize)]
    struct WiqlResponse {
        #[serde(rename = "workItems")]
        work_items: Vec<WorkItemRef>,
    }

    #[derive(Deserialize)]
    struct WorkItemRef {
        id: u32,
    }

    let data: WiqlResponse = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse WIQL response: {}", e))
    })?;

    // Fetch full details for at most the caller's page size of the user's
    // most-recent items. The dialog flags the list as capped when it receives
    // exactly this many, and it asks for the number it discloses.
    let ids: Vec<u32> = data
        .work_items
        .into_iter()
        .take(work_items_limit(limit))
        .map(|w| w.id)
        .collect();

    if ids.is_empty() {
        return Ok(vec![]);
    }

    get_ado_work_items(organization, project, ids, Some(token)).await
}

/// Build the JSON-Patch document Azure DevOps requires for work item creation.
/// Each field is an add operation onto `/fields/<ref name>`.
fn build_create_work_item_patch(input: &CreateAdoWorkItemInput) -> serde_json::Value {
    let mut ops = vec![serde_json::json!({
        "op": "add",
        "path": "/fields/System.Title",
        "value": input.title,
    })];

    if let Some(description) = &input.description {
        if !description.is_empty() {
            ops.push(serde_json::json!({
                "op": "add",
                "path": "/fields/System.Description",
                "value": description,
            }));
        }
    }

    // Assign to the given identity so a created item appears in the @Me-scoped
    // Work Items list (the dialog passes the signed-in user).
    if let Some(assigned_to) = &input.assigned_to {
        if !assigned_to.is_empty() {
            ops.push(serde_json::json!({
                "op": "add",
                "path": "/fields/System.AssignedTo",
                "value": assigned_to,
            }));
        }
    }

    serde_json::Value::Array(ops)
}

/// Create a new work item
#[command]
pub async fn create_azure_devops_work_item(
    organization: String,
    project: String,
    input: CreateAdoWorkItemInput,
    token: Option<String>,
) -> Result<AdoWorkItem> {
    let token = resolve_ado_token(token)?;

    let work_item_type = input
        .work_item_type
        .clone()
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| "Task".to_string());

    // Path includes a $-prefixed type: wit/workitems/$Task. URL-encode the type
    // so valid multi-word types (e.g. "User Story") produce a valid path.
    let url = build_api_url(
        &organization,
        &project,
        &format!("wit/workitems/${}", urlencoding::encode(&work_item_type)),
    );

    let patch = build_create_work_item_patch(&input);

    let client = api_client()?;
    let response = client
        .post(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json-patch+json")
        .json(&patch)
        .send()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to create work item: {}", e)))?;
    let response = provider_http::check_provider_response(response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct ApiWorkItem {
        id: u32,
        fields: ApiFields,
    }

    #[derive(Deserialize)]
    struct ApiFields {
        #[serde(rename = "System.Title")]
        title: String,
        #[serde(rename = "System.WorkItemType")]
        work_item_type: String,
        #[serde(rename = "System.State")]
        state: String,
        #[serde(rename = "System.AssignedTo")]
        assigned_to: Option<ApiIdentity>,
        #[serde(rename = "System.CreatedDate")]
        created_date: String,
    }

    #[derive(Deserialize)]
    struct ApiIdentity {
        id: String,
        #[serde(rename = "displayName")]
        display_name: String,
        #[serde(rename = "uniqueName")]
        unique_name: String,
        #[serde(rename = "imageUrl")]
        image_url: Option<String>,
    }

    let wi: ApiWorkItem = response
        .json()
        .await
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse work item: {}", e)))?;

    Ok(AdoWorkItem {
        id: wi.id,
        title: wi.fields.title,
        work_item_type: wi.fields.work_item_type,
        state: wi.fields.state,
        assigned_to: wi.fields.assigned_to.map(|u| AdoUser {
            id: u.id,
            display_name: u.display_name,
            unique_name: u.unique_name,
            image_url: u.image_url,
        }),
        created_date: wi.fields.created_date,
        url: format!(
            "https://dev.azure.com/{}/_workitems/edit/{}",
            organization, wi.id
        ),
    })
}

// ============================================================================
// Pipeline Commands
// ============================================================================

/// Path of the repository-metadata endpoint for `repository` (name or GUID).
///
/// `repository` comes from `parse_ado_url`, which keeps the remote URL's path
/// segment verbatim, and Azure DevOps clone URLs already percent-encode the
/// names that need it (`My Repo` is cloned from `.../_git/My%20Repo`). Encoding
/// again here would request `My%2520Repo` and 404, so the segment is used as-is
/// — exactly like the sibling `git/repositories/{repository}/pullrequests`.
fn ado_repository_lookup_path(repository: &str) -> String {
    format!("git/repositories/{}", repository)
}

/// Build the `build/builds` query fragment for a repository-scoped run listing.
///
/// Without a repository filter Azure DevOps returns builds for *every* repository
/// in the project, so `$top` fills with unrelated repos' runs. `repositoryId` is
/// matched by GUID only (never by name) and the API ignores it unless
/// `repositoryType` is sent alongside it.
fn ado_pipeline_query_params(top: u32, repository_id: &str) -> String {
    format!(
        "$top={}&queryOrder=queueTimeDescending&repositoryId={}&repositoryType=TfsGit",
        top,
        urlencoding::encode(repository_id)
    )
}

/// Frame a repository-lookup failure so the Pipelines tab names the repository.
fn map_repository_lookup_error(repository: &str, detail: &str) -> String {
    format!("Failed to resolve repository '{}': {}", repository, detail)
}

/// Resolve an Azure DevOps repository name (or GUID) to its GUID.
///
/// The build API matches `repositoryId` by GUID only, so the Pipelines listing
/// has to translate the detected repository name first. Passing an already
/// resolved GUID is a no-op — `git/repositories/{x}` accepts either form.
async fn resolve_ado_repository_id(
    organization: &str,
    project: &str,
    repository: &str,
    token: &str,
) -> Result<String> {
    let url = build_api_url(
        organization,
        project,
        &ado_repository_lookup_path(repository),
    );

    let client = api_client()?;
    let response = client
        .get(&url)
        .header("Authorization", get_auth_header(token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(map_repository_lookup_error(repository, &e.to_string()))
        })?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        return Err(GitnadoError::OperationFailed(map_repository_lookup_error(
            repository,
            &format!("Azure DevOps API error {}: {}", status, body),
        )));
    }

    #[derive(Deserialize)]
    struct ApiRepositoryRef {
        id: String,
    }

    let repo: ApiRepositoryRef = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(map_repository_lookup_error(repository, &e.to_string()))
    })?;

    Ok(repo.id)
}

/// List pipeline runs for a repository
#[command]
pub async fn list_ado_pipeline_runs(
    organization: String,
    project: String,
    repository: String,
    top: Option<u32>,
    token: Option<String>,
) -> Result<Vec<AdoPipelineRun>> {
    let token = resolve_ado_token(token)?;

    let top = top.unwrap_or(20);
    // Scope the listing to this repository — an Azure DevOps project commonly
    // hosts many repos, and an unfiltered listing fills `$top` with their builds.
    let repository_id =
        resolve_ado_repository_id(&organization, &project, &repository, &token).await?;
    let url = build_api_url_with_params(
        &organization,
        &project,
        "build/builds",
        &ado_pipeline_query_params(top, &repository_id),
    );

    let client = api_client()?;
    let response = client
        .get(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to fetch pipeline runs: {}", e))
        })?;
    let response = provider_http::check_provider_response(response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct ApiResponse {
        value: Vec<ApiBuild>,
    }

    #[derive(Deserialize)]
    struct ApiBuild {
        id: u32,
        #[serde(rename = "buildNumber")]
        build_number: String,
        status: String,
        result: Option<String>,
        #[serde(rename = "queueTime")]
        queue_time: String,
        #[serde(rename = "finishTime")]
        finish_time: Option<String>,
        #[serde(rename = "sourceBranch")]
        source_branch: String,
        #[serde(rename = "_links")]
        links: ApiLinks,
        definition: ApiDefinition,
    }

    #[derive(Deserialize)]
    struct ApiLinks {
        web: ApiLink,
    }

    #[derive(Deserialize)]
    struct ApiLink {
        href: String,
    }

    #[derive(Deserialize)]
    struct ApiDefinition {
        name: String,
    }

    let data: ApiResponse = response.json().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse pipeline runs: {}", e))
    })?;

    Ok(data
        .value
        .into_iter()
        .map(|b| AdoPipelineRun {
            id: b.id,
            name: format!("{} #{}", b.definition.name, b.build_number),
            state: b.status,
            result: b.result,
            created_date: b.queue_time,
            finished_date: b.finish_time,
            source_branch: b.source_branch.replace("refs/heads/", ""),
            url: b.links.web.href,
        })
        .collect())
}

// ============================================================================
// Organization Commands
// ============================================================================

/// List the Azure DevOps organizations the authenticated user is a member of.
/// Used to auto-resolve the organization after an Entra sign-in when it cannot be
/// detected from the repo remote. Uses the org-less vssps host so it works before
/// any organization is known.
#[command]
pub async fn list_ado_organizations(token: Option<String>) -> Result<Vec<AdoOrganization>> {
    let token = resolve_ado_token(token)?;

    let client = api_client()?;

    // Step 1: Resolve the member id via the org-less profile endpoint.
    let profile_url =
        "https://app.vssps.visualstudio.com/_apis/profile/profiles/me?api-version=7.1";
    provider_http::ensure_url_allowed(profile_url)?;
    debug!("Requesting: {}", profile_url);

    let profile_response = client
        .get(profile_url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            error!("HTTP request failed: {}", e);
            GitnadoError::OperationFailed(format!("Failed to fetch profile: {}", e))
        })?;

    let profile_response =
        provider_http::check_provider_response(profile_response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct ProfileData {
        id: String,
    }

    let profile: ProfileData = profile_response.json().await.map_err(|e| {
        error!("Failed to parse profile data: {}", e);
        GitnadoError::OperationFailed(format!("Failed to parse profile data: {}", e))
    })?;

    // Step 2: List accounts for the resolved member id.
    let accounts_url = format!(
        "https://app.vssps.visualstudio.com/_apis/accounts?memberId={}&api-version=7.1",
        profile.id
    );
    debug!("Requesting: {}", accounts_url);

    let accounts_response = client
        .get(&accounts_url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            error!("HTTP request failed: {}", e);
            GitnadoError::OperationFailed(format!("Failed to fetch accounts: {}", e))
        })?;

    let accounts_response =
        provider_http::check_provider_response(accounts_response, "Azure DevOps").await?;

    #[derive(Deserialize)]
    struct AccountsResponse {
        value: Vec<ApiAccount>,
    }

    #[derive(Deserialize)]
    struct ApiAccount {
        #[serde(rename = "accountId")]
        account_id: String,
        #[serde(rename = "accountName")]
        account_name: String,
    }

    let data: AccountsResponse = accounts_response.json().await.map_err(|e| {
        error!("Failed to parse accounts data: {}", e);
        GitnadoError::OperationFailed(format!("Failed to parse accounts data: {}", e))
    })?;

    Ok(data
        .value
        .into_iter()
        .map(|a| AdoOrganization {
            id: a.account_id,
            url: format!("https://dev.azure.com/{}", a.account_name),
            name: a.account_name,
        })
        .collect())
}

// ============================================================================
// Repository Listing Commands
// ============================================================================

/// Default page size for the account repository listing.
///
/// Kept in sync with REPO_PICKER_PAGE_SIZE in gn-account-repo-picker.ts, which
/// discloses it to the user.
/// The error a failed repository listing reports.
///
/// A 401 means the account's PAT/OAuth token is dead — reported as
/// `AUTH_REQUIRED` so the picker can offer "reconnect this account" instead of
/// a raw API string. Azure DevOps also answers an unusable credential with 203
/// and an HTML sign-in page, which is treated the same way. Anything else keeps
/// the module's usual message shape.
fn map_repository_list_error(status: reqwest::StatusCode, body: &str) -> GitnadoError {
    provider_http::map_repository_list_api_error("Azure DevOps", status, body, true)
}

#[derive(Deserialize)]
struct ApiRepoListResponse {
    value: Vec<ApiRepoListEntry>,
}

#[derive(Deserialize)]
struct ApiRepoListEntry {
    id: String,
    name: String,
    project: Option<ApiRepoProject>,
    #[serde(rename = "defaultBranch")]
    default_branch: Option<String>,
    #[serde(rename = "remoteUrl")]
    remote_url: Option<String>,
    #[serde(rename = "webUrl")]
    web_url: Option<String>,
    #[serde(rename = "isDisabled")]
    is_disabled: Option<bool>,
}

#[derive(Deserialize)]
struct ApiRepoProject {
    name: String,
    visibility: Option<String>,
}

/// Turn the org-wide repository list into one page of the shared listing shape.
///
/// Azure DevOps' `git/repositories` endpoint takes no paging parameters and
/// answers with every repository at once. When `per_page` is `Some(n)`, a slice
/// is cut here; when `per_page` is `None`, all repositories are returned at
/// once (sorted case-insensitively by `full_name`) so the client never has to
/// re-download the entire organization payload to paginate or filter.
fn parse_ado_repository_page(
    body: &str,
    per_page: Option<u32>,
    page: u32,
) -> Result<ProviderRepositoryPage> {
    let data: ApiRepoListResponse = serde_json::from_str(body).map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to parse repositories: {}", e))
    })?;

    let mut all: Vec<ProviderRepository> = data
        .value
        .into_iter()
        // A disabled repository cannot be cloned, so offering it would be a
        // dead end.
        .filter(|repo| !repo.is_disabled.unwrap_or(false))
        .filter_map(|repo| {
            let clone_url = repo.remote_url?;
            let (owner, visibility) = match repo.project {
                Some(p) => (p.name, p.visibility),
                None => (String::new(), None),
            };
            let full_name = if owner.is_empty() {
                repo.name.clone()
            } else {
                format!("{}/{}", owner, repo.name)
            };
            Some(ProviderRepository {
                id: repo.id,
                name: repo.name,
                owner,
                full_name,
                // Azure DevOps repositories carry no description; the project
                // does, and it is not the repository's own.
                description: None,
                is_private: visibility.as_deref() != Some("public"),
                clone_url,
                web_url: repo.web_url,
                default_branch: repo
                    .default_branch
                    .map(|b| b.strip_prefix("refs/heads/").unwrap_or(&b).to_string()),
                // The endpoint reports no push date.
                last_pushed_at: None,
            })
        })
        .collect();

    let Some(per_page) = per_page else {
        all.sort_by_cached_key(|repo| repo.full_name.to_lowercase());
        return Ok(ProviderRepositoryPage {
            repositories: all,
            next_page: None,
        });
    };

    let per_page = per_page.max(1) as usize;
    let start = (page.max(1) as usize - 1).saturating_mul(per_page);
    let end = start.saturating_add(per_page).min(all.len());
    let repositories = if start >= all.len() {
        Vec::new()
    } else {
        all[start..end].to_vec()
    };
    let next_page = if end < all.len() {
        Some(page.max(1) + 1)
    } else {
        None
    };

    Ok(ProviderRepositoryPage {
        repositories,
        next_page,
    })
}

/// List the Git repositories in an Azure DevOps organization.
///
/// Scoped to the organization the account is configured with, across every
/// project the token can see. Because the Azure DevOps endpoint always returns
/// the entire organization's repository list in one HTTP response, omitting
/// `per_page` returns the full sorted list in a single page (`next_page: None`).
#[command]
pub async fn list_ado_repositories(
    organization: String,
    per_page: Option<u32>,
    page: Option<u32>,
    token: Option<String>,
) -> Result<ProviderRepositoryPage> {
    let token = resolve_ado_token(token)?;
    let page = page.unwrap_or(1).max(1);

    // Organization-scoped: no project segment, so one call covers every project
    // the token can read.
    let url = format!(
        "https://dev.azure.com/{}/_apis/git/repositories?api-version={}",
        organization, AZURE_DEVOPS_API_VERSION
    );
    debug!("Requesting: {}", url);

    let client = api_client()?;
    let response = client
        .get(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .send()
        .await
        .map_err(|e| {
            error!("HTTP request failed: {}", e);
            GitnadoError::OperationFailed(format!("Failed to fetch repositories: {}", e))
        })?;

    if !response.status().is_success() {
        let status = response.status();
        let body = response.text().await.unwrap_or_default();
        error!("Azure DevOps API error: status={}", status);
        return Err(map_repository_list_error(status, &body));
    }

    let body = response.text().await.map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to read repositories: {}", e))
    })?;

    parse_ado_repository_page(&body, per_page, page)
}

// ============================================================================
// User Existence Check Commands
// ============================================================================

#[derive(Deserialize)]
struct ApiAdoIdentitiesResponse {
    value: Vec<ApiAdoIdentityEntry>,
}

#[derive(Deserialize)]
struct ApiAdoIdentityEntry {
    #[serde(rename = "providerDisplayName")]
    provider_display_name: Option<String>,
    #[serde(rename = "customDisplayName")]
    custom_display_name: Option<String>,
    #[serde(rename = "isActive")]
    is_active: Option<bool>,
}

fn parse_ado_identities_status(body: &str) -> Result<ProviderUserStatus> {
    let data: ApiAdoIdentitiesResponse = serde_json::from_str(body)
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to parse identities: {}", e)))?;

    if data.value.is_empty() {
        return Ok(ProviderUserStatus {
            status: "not_found".to_string(),
            matched_name: None,
        });
    }

    if let Some(active) = data.value.iter().find(|i| i.is_active.unwrap_or(true)) {
        return Ok(ProviderUserStatus {
            status: "active".to_string(),
            matched_name: active
                .custom_display_name
                .clone()
                .or_else(|| active.provider_display_name.clone()),
        });
    }

    let first = &data.value[0];
    Ok(ProviderUserStatus {
        status: "inactive".to_string(),
        matched_name: first
            .custom_display_name
            .clone()
            .or_else(|| first.provider_display_name.clone()),
    })
}

/// Check whether a commit author exists and is active in an Azure DevOps organization.
#[command]
pub async fn check_ado_user_exists(
    organization: String,
    author_name: Option<String>,
    author_email: Option<String>,
    token: Option<String>,
) -> Result<ProviderUserStatus> {
    let token = resolve_ado_token(token)?;
    let client = api_client()?;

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

    for filter_val in queries {
        let url = format!(
            "https://vssps.dev.azure.com/{}/_apis/identities?searchFilter=General&filterValue={}&queryMembership=None&api-version={}",
            organization,
            urlencoding::encode(&filter_val),
            AZURE_DEVOPS_API_VERSION
        );
        let response = client
            .get(&url)
            .header("Authorization", get_auth_header(&token))
            .header("Content-Type", "application/json")
            .send()
            .await
            .map_err(|e| {
                GitnadoError::OperationFailed(format!("Failed to check user identity: {}", e))
            })?;

        if !response.status().is_success() {
            return Ok(ProviderUserStatus {
                status: "unknown".to_string(),
                matched_name: None,
            });
        }

        let body = response.text().await.map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to read identity response: {}", e))
        })?;

        let status = parse_ado_identities_status(&body)?;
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

/// Fields to change on a pull request; `None` leaves a field as it is.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAdoPullRequestInput {
    pub title: Option<String>,
    pub description: Option<String>,
    /// New target branch (short name): retargets the pull request.
    pub target_ref_name: Option<String>,
}

fn build_update_ado_pr_body(input: &UpdateAdoPullRequestInput) -> serde_json::Value {
    let mut body = serde_json::Map::new();
    if let Some(title) = &input.title {
        body.insert("title".into(), title.clone().into());
    }
    if let Some(description) = &input.description {
        body.insert("description".into(), description.clone().into());
    }
    if let Some(target) = &input.target_ref_name {
        let full = if target.starts_with("refs/") {
            target.clone()
        } else {
            format!("refs/heads/{}", target)
        };
        body.insert("targetRefName".into(), full.into());
    }
    serde_json::Value::Object(body)
}

/// Update a pull request's title, description or target branch.
#[command]
pub async fn update_ado_pull_request(
    organization: String,
    project: String,
    repository: String,
    pull_request_id: u32,
    input: UpdateAdoPullRequestInput,
    token: Option<String>,
) -> Result<()> {
    let token = resolve_ado_token(token)?;
    let url = build_api_url(
        &organization,
        &project,
        &format!(
            "git/repositories/{}/pullrequests/{}",
            repository, pull_request_id
        ),
    );
    let response = api_client()?
        .patch(&url)
        .header("Authorization", get_auth_header(&token))
        .header("Content-Type", "application/json")
        .json(&build_update_ado_pr_body(&input))
        .send()
        .await
        .map_err(|e| {
            GitnadoError::OperationFailed(format!("Failed to update pull request: {}", e))
        })?;
    provider_http::check_provider_response(response, "Azure DevOps").await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::security::test_support::no_policy;
    use base64::engine::general_purpose::STANDARD as BASE64;
    #[test]
    fn update_ado_pr_body_qualifies_the_target_ref() {
        let body = build_update_ado_pr_body(&UpdateAdoPullRequestInput {
            title: None,
            description: Some("stack".into()),
            target_ref_name: Some("feat-a".into()),
        });
        assert_eq!(
            body,
            serde_json::json!({ "description": "stack", "targetRefName": "refs/heads/feat-a" })
        );
        let full = build_update_ado_pr_body(&UpdateAdoPullRequestInput {
            target_ref_name: Some("refs/heads/x".into()),
            ..Default::default()
        });
        assert_eq!(full["targetRefName"], "refs/heads/x");
    }

    // ========================================================================
    // Repository Listing Tests
    // ========================================================================

    const ADO_REPO_LIST_JSON: &str = r#"{
        "count": 3,
        "value": [
            {
                "id": "r1",
                "name": "gitnado",
                "project": { "name": "Tools", "visibility": "private" },
                "defaultBranch": "refs/heads/main",
                "remoteUrl": "https://dev.azure.com/org/Tools/_git/gitnado",
                "webUrl": "https://dev.azure.com/org/Tools/_git/gitnado"
            },
            {
                "id": "r2",
                "name": "docs",
                "project": { "name": "Tools", "visibility": "public" },
                "defaultBranch": null,
                "remoteUrl": "https://dev.azure.com/org/Tools/_git/docs",
                "webUrl": null
            },
            {
                "id": "r3",
                "name": "retired",
                "project": { "name": "Tools", "visibility": "private" },
                "defaultBranch": "refs/heads/main",
                "remoteUrl": "https://dev.azure.com/org/Tools/_git/retired",
                "webUrl": null,
                "isDisabled": true
            }
        ]
    }"#;

    #[test]
    fn test_parse_ado_repository_page_maps_fields() {
        let page =
            parse_ado_repository_page(ADO_REPO_LIST_JSON, Some(30), 1).expect("page should parse");

        // The disabled repository cannot be cloned, so it is not offered.
        assert_eq!(page.repositories.len(), 2);
        let first = &page.repositories[0];
        assert_eq!(first.id, "r1");
        assert_eq!(first.name, "gitnado");
        assert_eq!(first.owner, "Tools");
        assert_eq!(first.full_name, "Tools/gitnado");
        assert!(first.is_private);
        assert_eq!(
            first.clone_url,
            "https://dev.azure.com/org/Tools/_git/gitnado"
        );
        // The ref prefix is stripped so the branch reads like every other
        // provider's default branch.
        assert_eq!(first.default_branch.as_deref(), Some("main"));
        // The endpoint reports no push date, and inventing one would be a lie.
        assert_eq!(first.last_pushed_at, None);
        assert!(!page.repositories[1].is_private);
    }

    #[test]
    fn test_parse_ado_repository_page_returns_all_sorted_when_unpaged() {
        let page =
            parse_ado_repository_page(ADO_REPO_LIST_JSON, None, 1).expect("page should parse");
        assert_eq!(page.repositories.len(), 2);
        assert_eq!(page.repositories[0].full_name, "Tools/docs");
        assert_eq!(page.repositories[1].full_name, "Tools/gitnado");
        assert_eq!(page.next_page, None);
    }

    #[test]
    fn test_parse_ado_repository_page_paginates_in_memory() {
        // The endpoint takes no paging parameters, so the page is cut here.
        let first =
            parse_ado_repository_page(ADO_REPO_LIST_JSON, Some(1), 1).expect("page should parse");
        assert_eq!(first.repositories.len(), 1);
        assert_eq!(first.repositories[0].name, "gitnado");
        assert_eq!(first.next_page, Some(2));

        let second =
            parse_ado_repository_page(ADO_REPO_LIST_JSON, Some(1), 2).expect("page should parse");
        assert_eq!(second.repositories.len(), 1);
        assert_eq!(second.repositories[0].name, "docs");
        // Two clonable repositories, so page 2 is the last one.
        assert_eq!(second.next_page, None);

        // A page past the end is empty rather than an error or a panic.
        let beyond =
            parse_ado_repository_page(ADO_REPO_LIST_JSON, Some(1), 9).expect("page should parse");
        assert!(beyond.repositories.is_empty());
        assert_eq!(beyond.next_page, None);
    }

    #[test]
    fn test_parse_ado_repository_page_empty() {
        let page = parse_ado_repository_page(r#"{ "count": 0, "value": [] }"#, Some(30), 1)
            .expect("page should parse");
        assert!(page.repositories.is_empty());
        assert_eq!(page.next_page, None);
    }

    #[test]
    fn test_map_repository_list_error_auth() {
        let unauthorized = map_repository_list_error(reqwest::StatusCode::UNAUTHORIZED, "TF400813");
        assert!(matches!(unauthorized, GitnadoError::AuthenticationRequired));

        // Azure DevOps answers a dead credential with a 203 sign-in page rather
        // than a 401, so that is an auth failure too.
        let sign_in = map_repository_list_error(
            reqwest::StatusCode::NON_AUTHORITATIVE_INFORMATION,
            "<html>sign in</html>",
        );
        assert!(matches!(sign_in, GitnadoError::AuthenticationRequired));

        let other = map_repository_list_error(reqwest::StatusCode::NOT_FOUND, "org not found");
        assert!(matches!(other, GitnadoError::OperationFailed(_)));
        assert!(other.to_string().contains("org not found"));
    }

    #[tokio::test]
    async fn test_list_ado_repositories_no_token() {
        let _policy = no_policy();
        let result = list_ado_repositories("myorg".to_string(), None, None, None).await;
        assert!(result.is_err());
    }

    #[test]
    fn test_build_work_items_wiql_scopes_to_me() {
        let wiql = build_work_items_wiql(None);
        // Must scope to the current user so a large project's flat query can't
        // exceed Azure DevOps' 20000-item WIQL limit (VS402337).
        assert!(wiql.contains("[System.AssignedTo] = @Me"));
        assert!(wiql.contains("[System.TeamProject] = @project"));
        // No state filter when none is given.
        assert!(!wiql.contains("[System.State]"));
    }

    #[test]
    fn test_build_work_items_wiql_adds_and_escapes_state() {
        let wiql = build_work_items_wiql(Some("Active"));
        assert!(wiql.contains("[System.State] = 'Active'"));
        // A single quote in the state value is escaped (doubled) so it can't
        // break out of the WIQL string literal.
        let injected = build_work_items_wiql(Some("O'Brien"));
        assert!(injected.contains("'O''Brien'"));
    }

    #[test]
    fn test_build_work_items_wiql_orders_by_created_date() {
        // Must match the date the UI displays (System.CreatedDate) so the list
        // isn't sorted by a hidden key.
        assert!(build_work_items_wiql(None).contains("ORDER BY [System.CreatedDate] DESC"));
    }

    #[test]
    fn test_map_wiql_error_body() {
        assert!(map_wiql_error_body("...\"message\":\"VS402337: ...\"").is_some());
        assert!(map_wiql_error_body("QueryResultSizeLimitExceededException").is_some());
        // Unrelated errors are not swallowed by the friendly mapping.
        assert_eq!(map_wiql_error_body("TF401019: project not found"), None);
        assert_eq!(map_wiql_error_body(""), None);
    }

    #[test]
    fn test_create_work_item_patch_includes_assigned_to() {
        let input = CreateAdoWorkItemInput {
            work_item_type: Some("Task".into()),
            title: "T".into(),
            description: None,
            assigned_to: Some("user@example.com".into()),
        };
        let patch = build_create_work_item_patch(&input).to_string();
        assert!(patch.contains("/fields/System.AssignedTo"));
        assert!(patch.contains("user@example.com"));

        // Omitted when not provided.
        let unassigned = CreateAdoWorkItemInput {
            assigned_to: None,
            ..input
        };
        assert!(!build_create_work_item_patch(&unassigned)
            .to_string()
            .contains("System.AssignedTo"));
    }

    #[test]
    fn test_ado_pr_status_param() {
        // A concrete status yields the searchCriteria fragment.
        assert_eq!(
            ado_pr_status_param(Some("active")).as_deref(),
            Some("searchCriteria.status=active")
        );
        assert_eq!(
            ado_pr_status_param(Some("completed")).as_deref(),
            Some("searchCriteria.status=completed")
        );
        // "All" (None) omits the filter so every PR state is returned.
        assert_eq!(ado_pr_status_param(None), None);
    }

    /// Credential selection is scoped to the remote the operation actually
    /// targets, so detection must answer for THAT remote — not for whichever
    /// one happens to sort first. Without the filter a fetch of `upstream`
    /// resolved `origin`'s organization, and with it the wrong account.
    #[tokio::test]
    async fn test_detect_ado_repo_targets_requested_remote() {
        use crate::test_utils::TestRepo;

        let repo = TestRepo::with_initial_commit();
        repo.add_remote(
            "origin",
            "https://dev.azure.com/personalorg/Proj/_git/frontend",
        );
        repo.add_remote(
            "upstream",
            "https://dev.azure.com/workorg/Proj/_git/frontend",
        );

        let detected = detect_ado_repo(repo.path_str(), Some("upstream".to_string()))
            .await
            .unwrap()
            .unwrap();

        assert_eq!(detected.organization, "workorg");
        assert_eq!(detected.remote_name, "upstream");
    }

    #[test]
    fn test_ado_pr_query_params_always_sends_top() {
        // Without $top the Azure DevOps server default silently caps the list,
        // leaving the dialog no number to disclose.
        assert_eq!(
            ado_pr_query_params(Some("active"), 100, None),
            "$top=100&searchCriteria.status=active"
        );
        // "All" is a real Azure DevOps status, so it is sent like any other —
        // omitting it would leave the API's `active` default in place and hide
        // completed and abandoned pull requests.
        assert_eq!(
            ado_pr_query_params(Some("all"), 100, None),
            "$top=100&searchCriteria.status=all"
        );
        // No filter supplied still gets an explicit page size.
        assert_eq!(ado_pr_query_params(None, 100, None), "$top=100");
        assert_eq!(ado_pr_query_params(None, 5, None), "$top=5");
        assert_eq!(
            ado_pr_query_params(Some("active"), 100, Some(0)),
            "$top=100&searchCriteria.status=active"
        );
        assert_eq!(
            ado_pr_query_params(Some("active"), 100, Some(100)),
            "$top=100&searchCriteria.status=active&$skip=100"
        );
    }

    #[test]
    fn test_work_items_limit() {
        // The caller's page size wins, so the size requested is the size the
        // dialog discloses.
        assert_eq!(work_items_limit(Some(50)), 50);
        assert_eq!(work_items_limit(Some(3)), 3);
        // No caller size falls back to this file's default.
        assert_eq!(work_items_limit(None), WORK_ITEMS_DEFAULT_LIMIT as usize);
    }

    #[test]
    fn test_parse_ado_url_https_standard() {
        let url = "https://dev.azure.com/mycompany/MyProject/_git/frontend";
        let result = parse_ado_url(url);

        assert!(result.is_some());
        let (org, project, repo) = result.unwrap();
        assert_eq!(org, "mycompany");
        assert_eq!(project, "MyProject");
        assert_eq!(repo, "frontend");
    }

    #[test]
    fn test_parse_ado_url_https_with_username() {
        let url = "https://mycompany@dev.azure.com/mycompany/MyProject/_git/backend";
        let result = parse_ado_url(url);

        assert!(result.is_some());
        let (org, project, repo) = result.unwrap();
        assert_eq!(org, "mycompany");
        assert_eq!(project, "MyProject");
        assert_eq!(repo, "backend");
    }

    #[test]
    fn test_parse_ado_url_https_with_git_suffix() {
        let url = "https://dev.azure.com/mycompany/MyProject/_git/repo.git";
        let result = parse_ado_url(url);

        assert!(result.is_some());
        let (_, _, repo) = result.unwrap();
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_ado_url_visualstudio() {
        let url = "https://mycompany.visualstudio.com/MyProject/_git/repo";
        let result = parse_ado_url(url);

        assert!(result.is_some());
        let (org, project, repo) = result.unwrap();
        assert_eq!(org, "mycompany");
        assert_eq!(project, "MyProject");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_ado_url_ssh() {
        let url = "git@ssh.dev.azure.com:v3/mycompany/MyProject/repo";
        let result = parse_ado_url(url);

        assert!(result.is_some());
        let (org, project, repo) = result.unwrap();
        assert_eq!(org, "mycompany");
        assert_eq!(project, "MyProject");
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_ado_url_ssh_with_git_suffix() {
        let url = "git@ssh.dev.azure.com:v3/mycompany/MyProject/repo.git";
        let result = parse_ado_url(url);

        assert!(result.is_some());
        let (_, _, repo) = result.unwrap();
        assert_eq!(repo, "repo");
    }

    #[test]
    fn test_parse_ado_url_github_returns_none() {
        let url = "https://github.com/user/repo";
        let result = parse_ado_url(url);
        assert!(result.is_none());
    }

    #[test]
    fn test_parse_ado_url_gitlab_returns_none() {
        let url = "https://gitlab.com/user/repo";
        let result = parse_ado_url(url);
        assert!(result.is_none());
    }

    #[test]
    fn test_parse_ado_url_malformed_returns_none() {
        let url = "https://dev.azure.com/org/project";
        let result = parse_ado_url(url);
        assert!(result.is_none());
    }

    #[test]
    fn test_parse_ado_url_empty_returns_none() {
        let url = "";
        let result = parse_ado_url(url);
        assert!(result.is_none());
    }

    #[test]
    fn test_get_auth_header() {
        let token = "myToken123";
        let header = get_auth_header(token);

        assert!(header.starts_with("Basic "));
        // Decode and verify format
        let encoded = header.trim_start_matches("Basic ");
        let decoded = String::from_utf8(base64::Engine::decode(&BASE64, encoded).unwrap()).unwrap();
        assert_eq!(decoded, ":myToken123");
    }

    #[test]
    fn test_build_api_url() {
        let url = build_api_url("myorg", "myproject", "git/repositories");

        assert!(url.contains("dev.azure.com/myorg/myproject"));
        assert!(url.contains("_apis/git/repositories"));
        assert!(url.contains("api-version=7.1"));
    }

    #[test]
    fn test_ado_pipeline_query_params_scopes_to_repository() {
        let params = ado_pipeline_query_params(20, "0d1a2b3c-4d5e-6f70-8191-a2b3c4d5e6f7");

        assert!(
            params.contains("repositoryId=0d1a2b3c-4d5e-6f70-8191-a2b3c4d5e6f7"),
            "expected a repositoryId filter, got: {}",
            params
        );
        assert!(
            params.contains("repositoryType=TfsGit"),
            "repositoryId is ignored without repositoryType, got: {}",
            params
        );
    }

    #[test]
    fn test_ado_pipeline_query_params_keeps_top_and_order() {
        let params = ado_pipeline_query_params(5, "0d1a2b3c-4d5e-6f70-8191-a2b3c4d5e6f7");

        assert!(params.contains("$top=5"), "got: {}", params);
        assert!(
            params.contains("queryOrder=queueTimeDescending"),
            "got: {}",
            params
        );
    }

    #[test]
    fn test_ado_repository_lookup_path_preserves_encoded_name() {
        // `parse_ado_url` hands back the clone URL's path segment verbatim, and
        // Azure DevOps already percent-encodes it. Re-encoding would look up
        // `My%2520Repo` and 404.
        assert_eq!(
            ado_repository_lookup_path("My%20Repo"),
            "git/repositories/My%20Repo"
        );
    }

    #[test]
    fn test_ado_repository_lookup_path_matches_pull_request_path() {
        // The pipeline lookup must scope by the same segment the repo-scoped PR
        // listing already uses, otherwise one of the two tabs resolves a
        // different repository for the same detected remote.
        let (_, _, repository) =
            parse_ado_url("https://dev.azure.com/mycompany/MyProject/_git/My%20Repo").unwrap();

        assert_eq!(repository, "My%20Repo");
        assert_eq!(
            ado_repository_lookup_path(&repository),
            format!("git/repositories/{}", repository)
        );
    }

    #[test]
    fn test_map_repository_lookup_error_names_repository() {
        let msg = map_repository_lookup_error("test-repo", "Azure DevOps API error 404: not found");

        assert!(msg.contains("test-repo"), "got: {}", msg);
        assert!(msg.contains("404"), "got: {}", msg);
    }

    #[test]
    fn test_build_api_url_with_params() {
        let url = build_api_url_with_params(
            "myorg",
            "myproject",
            "git/pullrequests",
            "status=active&top=10",
        );

        assert!(url.contains("api-version=7.1"));
        assert!(url.contains("status=active"));
        assert!(url.contains("top=10"));
    }

    #[test]
    fn test_resolve_ado_token_valid() {
        let result = resolve_ado_token(Some("valid-token".to_string()));
        assert!(result.is_ok());
        assert_eq!(result.unwrap(), "valid-token");
    }

    #[test]
    fn test_resolve_ado_token_empty() {
        let result = resolve_ado_token(Some("".to_string()));
        assert!(result.is_err());
    }

    #[test]
    fn test_resolve_ado_token_none() {
        let result = resolve_ado_token(None);
        assert!(result.is_err());
    }

    #[test]
    fn test_ado_user_serialization() {
        let user = AdoUser {
            id: "user-123".to_string(),
            display_name: "John Doe".to_string(),
            unique_name: "john@company.com".to_string(),
            image_url: Some("https://example.com/avatar.png".to_string()),
        };

        let json = serde_json::to_string(&user).unwrap();
        assert!(json.contains("displayName"));
        assert!(json.contains("John Doe"));
        assert!(json.contains("uniqueName"));
    }

    #[test]
    fn test_ado_connection_status_connected() {
        let status = AdoConnectionStatus {
            connected: true,
            user: Some(AdoUser {
                id: "1".to_string(),
                display_name: "User".to_string(),
                unique_name: "user@test.com".to_string(),
                image_url: None,
            }),
            organization: Some("myorg".to_string()),
        };

        assert!(status.connected);
        assert!(status.user.is_some());
    }

    #[test]
    fn test_ado_connection_status_disconnected() {
        let status = AdoConnectionStatus {
            connected: false,
            user: None,
            organization: Some("myorg".to_string()),
        };

        assert!(!status.connected);
        assert!(status.user.is_none());
    }

    #[test]
    fn test_detected_ado_repo_serialization() {
        let repo = DetectedAdoRepo {
            organization: "mycompany".to_string(),
            project: "MyProject".to_string(),
            repository: "frontend".to_string(),
            remote_name: "origin".to_string(),
        };

        let json = serde_json::to_string(&repo).unwrap();
        assert!(json.contains("organization"));
        assert!(json.contains("mycompany"));
        assert!(json.contains("remoteName"));
    }

    #[test]
    fn test_ado_pull_request_serialization() {
        let pr = AdoPullRequest {
            pull_request_id: 123,
            title: "Test PR".to_string(),
            description: Some("Description".to_string()),
            status: "active".to_string(),
            created_by: AdoUser {
                id: "1".to_string(),
                display_name: "User".to_string(),
                unique_name: "user@test.com".to_string(),
                image_url: None,
            },
            creation_date: "2024-01-15T10:00:00Z".to_string(),
            source_ref_name: "feature/test".to_string(),
            target_ref_name: "main".to_string(),
            is_draft: false,
            url: "https://dev.azure.com/org/proj/_git/repo/pullrequest/123".to_string(),
            repository_id: "repo-id".to_string(),
            head_sha: Some("deadbeef".to_string()),
            is_cross_repository: false,
            merged_at: None,
        };

        let json = serde_json::to_string(&pr).unwrap();
        assert!(json.contains("pullRequestId"));
        assert!(json.contains("123"));
        assert!(json.contains("sourceRefName"));
        assert!(json.contains("isDraft"));
    }

    #[test]
    fn test_create_ado_pull_request_input_serialization() {
        let input = CreateAdoPullRequestInput {
            title: "New Feature".to_string(),
            description: Some("Adds a new feature".to_string()),
            source_ref_name: "feature/new".to_string(),
            target_ref_name: "main".to_string(),
            is_draft: Some(true),
        };

        let json = serde_json::to_string(&input).unwrap();
        assert!(json.contains("title"));
        assert!(json.contains("sourceRefName"));
    }

    #[test]
    fn test_ado_work_item_serialization() {
        let work_item = AdoWorkItem {
            id: 456,
            title: "Implement feature".to_string(),
            work_item_type: "User Story".to_string(),
            state: "Active".to_string(),
            assigned_to: None,
            created_date: "2024-01-10T08:00:00Z".to_string(),
            url: "https://dev.azure.com/org/_workitems/edit/456".to_string(),
        };

        let json = serde_json::to_string(&work_item).unwrap();
        assert!(json.contains("workItemType"));
        assert!(json.contains("User Story"));
    }

    #[test]
    fn test_create_ado_work_item_input_serialization() {
        let input = CreateAdoWorkItemInput {
            work_item_type: Some("Bug".to_string()),
            title: "Fix the thing".to_string(),
            description: Some("It is broken".to_string()),
            assigned_to: None,
        };

        let json = serde_json::to_string(&input).unwrap();
        assert!(json.contains("workItemType"));
        assert!(json.contains("title"));
        assert!(json.contains("Fix the thing"));
    }

    #[test]
    fn test_build_create_work_item_patch_full() {
        let input = CreateAdoWorkItemInput {
            work_item_type: Some("Task".to_string()),
            title: "My Task".to_string(),
            description: Some("Do the work".to_string()),
            assigned_to: None,
        };

        let patch = build_create_work_item_patch(&input);
        let ops = patch.as_array().expect("patch should be an array");
        assert_eq!(ops.len(), 2);

        // Title op
        assert_eq!(ops[0]["op"], "add");
        assert_eq!(ops[0]["path"], "/fields/System.Title");
        assert_eq!(ops[0]["value"], "My Task");

        // Description op
        assert_eq!(ops[1]["op"], "add");
        assert_eq!(ops[1]["path"], "/fields/System.Description");
        assert_eq!(ops[1]["value"], "Do the work");
    }

    #[test]
    fn test_build_create_work_item_patch_title_only() {
        let input = CreateAdoWorkItemInput {
            work_item_type: None,
            title: "Title only".to_string(),
            description: None,
            assigned_to: None,
        };

        let patch = build_create_work_item_patch(&input);
        let ops = patch.as_array().expect("patch should be an array");
        assert_eq!(ops.len(), 1);
        assert_eq!(ops[0]["path"], "/fields/System.Title");
        assert_eq!(ops[0]["value"], "Title only");
    }

    #[test]
    fn test_build_create_work_item_patch_skips_empty_description() {
        let input = CreateAdoWorkItemInput {
            work_item_type: Some("Task".to_string()),
            title: "Title".to_string(),
            description: Some(String::new()),
            assigned_to: None,
        };

        let patch = build_create_work_item_patch(&input);
        let ops = patch.as_array().expect("patch should be an array");
        assert_eq!(ops.len(), 1);
    }

    #[test]
    fn test_ado_pipeline_run_serialization() {
        let run = AdoPipelineRun {
            id: 1234,
            name: "Build #1234".to_string(),
            state: "completed".to_string(),
            result: Some("succeeded".to_string()),
            created_date: "2024-01-15T10:00:00Z".to_string(),
            finished_date: Some("2024-01-15T10:15:00Z".to_string()),
            source_branch: "main".to_string(),
            url: "https://dev.azure.com/org/proj/_build/results?buildId=1234".to_string(),
        };

        let json = serde_json::to_string(&run).unwrap();
        assert!(json.contains("sourceBranch"));
        assert!(json.contains("finishedDate"));
    }

    #[test]
    fn test_ado_organization_serialization() {
        let org = AdoOrganization {
            id: "acct-123".to_string(),
            name: "mycompany".to_string(),
            url: "https://dev.azure.com/mycompany".to_string(),
        };

        let json = serde_json::to_string(&org).unwrap();
        assert!(json.contains("\"id\":\"acct-123\""));
        assert!(json.contains("\"name\":\"mycompany\""));
        assert!(json.contains("\"url\":\"https://dev.azure.com/mycompany\""));
    }

    #[test]
    fn test_ado_accounts_response_deserialization() {
        // Mirrors the accounts API `value` array shape used by list_ado_organizations.
        #[derive(Deserialize)]
        struct AccountsResponse {
            value: Vec<ApiAccount>,
        }

        #[derive(Deserialize)]
        struct ApiAccount {
            #[serde(rename = "accountId")]
            account_id: String,
            #[serde(rename = "accountName")]
            account_name: String,
        }

        let raw = r#"{
            "count": 2,
            "value": [
                { "accountId": "id-1", "accountName": "orgOne" },
                { "accountId": "id-2", "accountName": "orgTwo" }
            ]
        }"#;

        let parsed: AccountsResponse = serde_json::from_str(raw).unwrap();
        assert_eq!(parsed.value.len(), 2);
        assert_eq!(parsed.value[0].account_id, "id-1");
        assert_eq!(parsed.value[0].account_name, "orgOne");
        assert_eq!(parsed.value[1].account_id, "id-2");
        assert_eq!(parsed.value[1].account_name, "orgTwo");

        // Verify the mapping list_ado_organizations performs.
        let orgs: Vec<AdoOrganization> = parsed
            .value
            .into_iter()
            .map(|a| AdoOrganization {
                id: a.account_id,
                url: format!("https://dev.azure.com/{}", a.account_name),
                name: a.account_name,
            })
            .collect();
        assert_eq!(orgs[0].name, "orgOne");
        assert_eq!(orgs[0].url, "https://dev.azure.com/orgOne");
        assert_eq!(orgs[1].id, "id-2");
    }

    #[test]
    fn test_parse_ado_pr_threads_and_inline_context() {
        let json = r#"{
            "value": [
                {
                    "id": 10,
                    "comments": [
                        {
                            "id": 1,
                            "author": {
                                "displayName": "Alice Dev",
                                "imageUrl": "https://dev.azure.com/avatar/alice.png"
                            },
                            "content": "Overall looks great",
                            "publishedDate": "2024-06-01T09:00:00Z",
                            "isDeleted": false
                        }
                    ]
                },
                {
                    "id": 11,
                    "threadContext": {
                        "filePath": "/src/commands/azure_devops.rs",
                        "rightFileStart": { "line": 88, "offset": 1 }
                    },
                    "comments": [
                        {
                            "id": 2,
                            "author": {
                                "displayName": "Bob Reviewer",
                                "imageUrl": null
                            },
                            "content": "Preserve percent-encoded segments here",
                            "publishedDate": "2024-06-01T09:05:00Z",
                            "isDeleted": false
                        }
                    ]
                }
            ]
        }"#;

        let comments = parse_ado_pr_threads(json).expect("ADO threads should parse");
        assert_eq!(comments.len(), 2);

        assert_eq!(comments[0].id, "10-1");
        assert_eq!(comments[0].author, "Alice Dev");
        assert_eq!(
            comments[0].avatar_url.as_deref(),
            Some("https://dev.azure.com/avatar/alice.png")
        );
        assert_eq!(comments[0].body, "Overall looks great");
        assert_eq!(comments[0].file_path, None);
        assert_eq!(comments[0].line, None);

        assert_eq!(comments[1].id, "11-2");
        assert_eq!(comments[1].author, "Bob Reviewer");
        assert_eq!(
            comments[1].file_path.as_deref(),
            Some("/src/commands/azure_devops.rs")
        );
        assert_eq!(comments[1].line, Some(88));
    }

    #[test]
    fn test_build_ado_pr_comment_payload_general_and_inline() {
        let general = build_ado_pr_comment_payload("Ship it", None, None);
        assert_eq!(general["comments"][0]["content"], "Ship it");
        assert!(general.get("threadContext").is_none());

        let inline = build_ado_pr_comment_payload("Inline note", Some("src/main.rs"), Some(15));
        assert_eq!(inline["comments"][0]["content"], "Inline note");
        assert_eq!(inline["threadContext"]["filePath"], "/src/main.rs");
        assert_eq!(inline["threadContext"]["rightFileStart"]["line"], 15);
    }

    #[tokio::test]
    async fn test_ado_pr_comments_refused_in_offline_mode() {
        let _guard = crate::services::security::test_support::offline();

        let get_err = get_ado_pr_comments(
            "my-org".to_string(),
            "My%20Project".to_string(),
            "my-repo".to_string(),
            7,
            Some("ado-pat".to_string()),
        )
        .await
        .expect_err("offline mode should block get_ado_pr_comments");
        assert!(matches!(get_err, GitnadoError::NetworkBlocked(_)));

        let post_err = add_ado_pr_comment(
            "my-org".to_string(),
            "My%20Project".to_string(),
            "my-repo".to_string(),
            7,
            "Blocked comment".to_string(),
            None,
            None,
            Some("ado-pat".to_string()),
        )
        .await
        .expect_err("offline mode should block add_ado_pr_comment");
        assert!(matches!(post_err, GitnadoError::NetworkBlocked(_)));
    }
}
