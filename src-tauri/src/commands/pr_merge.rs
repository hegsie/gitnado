//! Merge one pull/merge request on its hosting provider (roadmap 4.3, #796).
//!
//! Every provider goes through the same two steps:
//!
//! * `get_*_merge_info` reads what the user has to see before confirming:
//!   source, target, head commit, the merge methods the repository allows, and
//!   everything the provider says stands in the way (conflicts, required
//!   checks, reviews, permissions). It changes nothing.
//! * `merge_*` reads all of that AGAIN, and only sends the merge when the head
//!   commit and both branches are still what the user confirmed and nothing
//!   blocks it. The head commit is also passed to the provider wherever its API
//!   takes one (GitHub, GitLab, Azure DevOps), which closes the gap between
//!   that read and the merge.
//!
//! No bypass is ever requested, so branch protection stays the provider's
//! decision. A request that has already landed is reported as such rather than
//! merged again, and a merge whose answer got lost is looked up before anything
//! is said about it: retrying is always safe.

use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::command;

use crate::commands::{azure_devops, bitbucket, github, gitlab};
use crate::error::{GitnadoError, Result};
use crate::services::provider_http::{self, Auth};

/// How often a provider still computing mergeability, or still finishing an
/// accepted merge, is asked again.
const POLL_DELAY: Duration = Duration::from_secs(1);
const MERGEABILITY_ATTEMPTS: u32 = 4;
const COMPLETION_ATTEMPTS: u32 = 15;

/// Azure DevOps' built-in "Require a merge strategy" policy.
const ADO_MERGE_STRATEGY_POLICY: &str = "fa4e907d-c16b-4a4c-9dfa-4916e5d171ab";

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum RequestState {
    Open,
    Merged,
    Closed,
}

/// One way of merging, by the id the provider's API uses.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MergeMethod {
    pub id: String,
    pub label: String,
}

/// What the user confirms before a merge.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestMergeInfo {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub state: RequestState,
    pub source_branch: String,
    pub target_branch: String,
    pub head_sha: String,
    #[serde(default)]
    pub base_sha: Option<String>,
    /// The methods this repository allows, the default first.
    pub methods: Vec<MergeMethod>,
    /// Why it cannot be merged now. Empty when nothing the provider reports
    /// stands in the way.
    pub blockers: Vec<String>,
    /// Worth knowing, but not something the provider refuses a merge over.
    pub warnings: Vec<String>,
}

/// What the user saw when confirming; anything else is stale.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpectedPullRequest {
    pub head_sha: String,
    #[serde(default)]
    pub base_sha: Option<String>,
    pub source_branch: String,
    pub target_branch: String,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum MergeStatus {
    Merged,
    /// It had already landed; nothing was sent.
    AlreadyMerged,
    /// The head or a branch is no longer what was confirmed.
    Stale,
    /// The provider's rules, a conflict or a missing permission stopped it.
    Blocked,
    /// The merge was sent, but the provider has not confirmed that it landed.
    Unconfirmed,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestMergeResult {
    pub status: MergeStatus,
    pub messages: Vec<String>,
}

impl PullRequestMergeResult {
    fn new(status: MergeStatus, message: impl Into<String>) -> Self {
        Self {
            status,
            messages: vec![message.into()],
        }
    }
}

enum Repo {
    GitHub {
        owner: String,
        repo: String,
    },
    GitLab {
        project: String,
    },
    Bitbucket {
        workspace: String,
        slug: String,
    },
    Azure {
        organization: String,
        project: String,
        repository: String,
    },
}

struct Host {
    repo: Repo,
    base: String,
    auth: Auth,
    poll_delay: Duration,
}

/// What the provider made of the merge request itself.
#[derive(Debug, PartialEq)]
enum Sent {
    Merged,
    /// Accepted, or no usable answer: ask what became of it.
    Unknown,
    Stale(String),
    Blocked(String),
}

pub(crate) fn text<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

fn required(value: &Value, pointer: &str, label: &str) -> Result<String> {
    text(value, pointer)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            GitnadoError::OperationFailed(format!("{label} returned a request without {pointer}"))
        })
}

pub(crate) fn items(value: &Value, pointer: &str) -> Vec<Value> {
    value
        .pointer(pointer)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

fn method(id: &str, label: &str) -> MergeMethod {
    MergeMethod {
        id: id.to_string(),
        label: label.to_string(),
    }
}

/// The provider's own words from an error body, whichever field holds them.
pub(crate) fn error_message(body: &Value) -> Option<String> {
    ["/message", "/error/message", "/error_description", "/error"]
        .iter()
        .find_map(|p| match body.pointer(p) {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim().to_string()),
            Some(v @ (Value::Array(_) | Value::Object(_))) => Some(v.to_string()),
            _ => None,
        })
}

/// "Failing checks: a, b" and "Checks still running: c".
fn describe_checks(failing: Vec<String>, running: Vec<String>) -> Vec<String> {
    let mut lines = Vec::new();
    if !failing.is_empty() {
        lines.push(format!("Failing checks: {}", failing.join(", ")));
    }
    if !running.is_empty() {
        lines.push(format!("Checks still running: {}", running.join(", ")));
    }
    lines
}

impl Host {
    fn label(&self) -> &'static str {
        match self.repo {
            Repo::GitHub { .. } => "GitHub",
            Repo::GitLab { .. } => "GitLab",
            Repo::Bitbucket { .. } => "Bitbucket",
            Repo::Azure { .. } => "Azure DevOps",
        }
    }

    /// The repository's API root, without a trailing slash.
    fn repo_url(&self) -> String {
        let base = &self.base;
        match &self.repo {
            Repo::GitHub { owner, repo } => format!("{base}/repos/{owner}/{repo}"),
            Repo::GitLab { project } => {
                format!("{base}/api/v4/projects/{}", urlencoding::encode(project))
            }
            Repo::Bitbucket { workspace, slug } => {
                format!("{base}/repositories/{workspace}/{slug}")
            }
            Repo::Azure {
                organization,
                project,
                repository,
            } => format!("{base}/{organization}/{project}/_apis/git/repositories/{repository}"),
        }
    }

    fn request_url(&self, number: u64) -> String {
        let root = self.repo_url();
        match self.repo {
            Repo::GitHub { .. } => format!("{root}/pulls/{number}"),
            Repo::GitLab { .. } => format!("{root}/merge_requests/{number}"),
            // The merge strategies are left out of the default representation.
            Repo::Bitbucket { .. } => format!(
                "{root}/pullrequests/{number}?fields=%2Bdestination.branch.merge_strategies,\
                 %2Bdestination.branch.default_merge_strategy"
            ),
            Repo::Azure { .. } => format!("{root}/pullrequests/{number}?api-version=7.1"),
        }
    }

    /// Send a request and return its status and JSON body (`Null` when the body
    /// is not JSON). Offline mode and the host allowlist are enforced here.
    async fn send(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> Result<(StatusCode, Value)> {
        let (status, _, body) =
            provider_http::send_json(self.label(), &self.base, &self.auth, method, url, body)
                .await?;
        Ok((status, body))
    }

    async fn get(&self, url: &str) -> Result<Value> {
        let (status, body) = self.send(Method::GET, url, None).await?;
        // 203 is Azure DevOps' sign-in page, not an answer.
        if status.is_success() && status != StatusCode::NON_AUTHORITATIVE_INFORMATION {
            return Ok(body);
        }
        Err(provider_http::map_provider_api_error(
            self.label(),
            status,
            &error_message(&body).unwrap_or_default(),
        ))
    }

    fn state(&self, request: &Value) -> RequestState {
        let state = match self.repo {
            Repo::Azure { .. } => text(request, "/status"),
            _ => text(request, "/state"),
        }
        .unwrap_or_default();
        match state.to_ascii_lowercase().as_str() {
            _ if request["merged"] == Value::Bool(true) => RequestState::Merged,
            "merged" | "completed" => RequestState::Merged,
            // GitLab locks a request while it is merging it.
            "open" | "opened" | "active" | "locked" => RequestState::Open,
            _ => RequestState::Closed,
        }
    }

    async fn info(&self, number: u64) -> Result<PullRequestMergeInfo> {
        let mut attempt = 1;
        loop {
            let request = self.get(&self.request_url(number)).await?;
            let state = self.state(&request);
            let computing = state == RequestState::Open && self.still_computing(&request);
            if computing && attempt < MERGEABILITY_ATTEMPTS {
                attempt += 1;
                tokio::time::sleep(self.poll_delay).await;
                continue;
            }
            let mut info = match self.repo {
                Repo::GitHub { .. } => self.github_info(number, &request, state).await?,
                Repo::GitLab { .. } => self.gitlab_info(number, &request, state).await?,
                Repo::Bitbucket { .. } => self.bitbucket_info(number, &request, state).await?,
                Repo::Azure { .. } => self.azure_info(number, &request, state).await?,
            };
            if computing {
                info.blockers.push(format!(
                    "{} is still working out whether this can be merged. Try again in a moment.",
                    self.label()
                ));
            }
            return Ok(info);
        }
    }

    /// Whether the provider has not finished computing mergeability.
    fn still_computing(&self, request: &Value) -> bool {
        match self.repo {
            Repo::GitHub { .. } => {
                request["mergeable"].is_null()
                    || text(request, "/mergeable_state") == Some("unknown")
            }
            Repo::GitLab { .. } => matches!(
                text(request, "/detailed_merge_status").or(text(request, "/merge_status")),
                Some("checking" | "unchecked" | "preparing" | "approvals_syncing")
            ),
            Repo::Bitbucket { .. } => false,
            Repo::Azure { .. } => {
                matches!(text(request, "/mergeStatus"), Some("queued" | "notSet"))
            }
        }
    }

    async fn github_info(
        &self,
        number: u64,
        request: &Value,
        state: RequestState,
    ) -> Result<PullRequestMergeInfo> {
        let label = self.label();
        let head_sha = required(request, "/head/sha", label)?;
        let target_branch = required(request, "/base/ref", label)?;
        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut methods = Vec::new();
        let mut base_sha = text(request, "/base/sha").map(str::to_string);
        if state == RequestState::Open {
            let encoded_base = target_branch
                .split('/')
                .map(|seg| urlencoding::encode(seg).into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let base_ref = self
                .get(&format!("{}/git/ref/heads/{encoded_base}", self.repo_url()))
                .await?;
            base_sha = Some(required(&base_ref, "/object/sha", label)?);
            let repository = self.get(&self.repo_url()).await?;
            // Absent for a token that may not see the setting: GitHub then
            // refuses a method the repository does not allow.
            let allowed = |field: &str| repository[field].as_bool().unwrap_or(true);
            for (field, id, name) in [
                ("allow_merge_commit", "merge", "Merge commit"),
                ("allow_squash_merge", "squash", "Squash and merge"),
                ("allow_rebase_merge", "rebase", "Rebase and merge"),
            ] {
                if allowed(field) {
                    methods.push(method(id, name));
                }
            }
            if repository.pointer("/permissions/push") == Some(&Value::Bool(false)) {
                blockers.push("This account does not have permission to merge here".to_string());
            }
            let merge_state = text(request, "/mergeable_state").unwrap_or_default();
            if request["draft"] == Value::Bool(true) {
                blockers.push("It is still a draft".to_string());
            }
            if request["mergeable"] == Value::Bool(false) || merge_state == "dirty" {
                blockers.push("It conflicts with the target branch".to_string());
            }
            match merge_state {
                "blocked" => blockers.push(
                    "The branch rules are not satisfied: a required review or check is missing"
                        .to_string(),
                ),
                "behind" => blockers.push(
                    "The branch rules require it to be up to date with the target branch"
                        .to_string(),
                ),
                _ => {}
            }
            if matches!(merge_state, "blocked" | "unstable") {
                warnings.extend(self.github_checks(&head_sha).await);
            }
        }
        Ok(PullRequestMergeInfo {
            number,
            title: required(request, "/title", label)?,
            url: required(request, "/html_url", label)?,
            state,
            source_branch: required(request, "/head/ref", label)?,
            target_branch,
            head_sha,
            base_sha,
            methods,
            blockers,
            warnings,
        })
    }

    /// The names behind "blocked" and "unstable". Only explanatory, so a
    /// failure to read them is said and does not hide the rest.
    async fn github_checks(&self, sha: &str) -> Vec<String> {
        let root = self.repo_url();
        let runs = self
            .get(&format!("{root}/commits/{sha}/check-runs?per_page=100"))
            .await;
        let statuses = self
            .get(&format!("{root}/commits/{sha}/status?per_page=100"))
            .await;
        let unreadable = runs.is_err() && statuses.is_err();
        let mut failing = Vec::new();
        let mut running = Vec::new();
        for run in items(&runs.unwrap_or_default(), "/check_runs") {
            let name = text(&run, "/name").unwrap_or("check").to_string();
            match (text(&run, "/status"), text(&run, "/conclusion")) {
                (Some("completed"), Some("success" | "neutral" | "skipped")) => {}
                (Some("completed"), _) => failing.push(name),
                _ => running.push(name),
            }
        }
        for status in items(&statuses.unwrap_or_default(), "/statuses") {
            let name = text(&status, "/context").unwrap_or("status").to_string();
            match text(&status, "/state") {
                Some("failure" | "error") => failing.push(name),
                Some("pending") => running.push(name),
                _ => {}
            }
        }
        if unreadable {
            return vec!["The checks on this commit could not be read".to_string()];
        }
        describe_checks(failing, running)
    }

    async fn gitlab_info(
        &self,
        number: u64,
        request: &Value,
        state: RequestState,
    ) -> Result<PullRequestMergeInfo> {
        let label = self.label();
        let target_branch = required(request, "/target_branch", label)?;
        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut methods = Vec::new();
        let mut base_sha = text(request, "/diff_refs/base_sha").map(str::to_string);
        if state == RequestState::Open {
            let branch = self
                .get(&format!(
                    "{}/repository/branches/{}",
                    self.repo_url(),
                    urlencoding::encode(&target_branch)
                ))
                .await?;
            base_sha = Some(required(&branch, "/commit/id", label)?);
            let project = self.get(&self.repo_url()).await?;
            let merge = match text(&project, "/merge_method") {
                Some("ff") => method("merge", "Fast-forward"),
                Some("rebase_merge") => method("merge", "Merge commit with semi-linear history"),
                _ => method("merge", "Merge commit"),
            };
            let squash = method("squash", "Squash commits");
            methods = match text(&project, "/squash_option") {
                Some("never") => vec![merge],
                Some("always") => vec![squash],
                // The request's own choice, which starts as the project default.
                _ if request["squash"] == Value::Bool(true) => vec![squash, merge],
                _ => vec![merge, squash],
            };
            if project["merge_trains_enabled"] == Value::Bool(true) {
                blockers.push(
                    "This project merges through a merge train. Add it to the train on GitLab."
                        .to_string(),
                );
            }
            if request.pointer("/user/can_merge") == Some(&Value::Bool(false)) {
                blockers.push("This account does not have permission to merge here".to_string());
            }
            let status = text(request, "/detailed_merge_status")
                .or(text(request, "/merge_status"))
                .unwrap_or_default();
            blockers.extend(gitlab_blocker(status));
            match text(request, "/head_pipeline/status") {
                Some("failed") => warnings.push("The latest pipeline failed".to_string()),
                Some("running" | "pending" | "created" | "preparing" | "waiting_for_resource") => {
                    warnings.push("The latest pipeline has not finished".to_string());
                }
                _ => {}
            }
        }
        Ok(PullRequestMergeInfo {
            number,
            title: required(request, "/title", label)?,
            url: required(request, "/web_url", label)?,
            state,
            source_branch: required(request, "/source_branch", label)?,
            target_branch,
            head_sha: required(request, "/sha", label)?,
            base_sha,
            methods,
            blockers,
            warnings,
        })
    }

    async fn bitbucket_info(
        &self,
        number: u64,
        request: &Value,
        state: RequestState,
    ) -> Result<PullRequestMergeInfo> {
        let label = self.label();
        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut methods = Vec::new();
        if state == RequestState::Open {
            methods = bitbucket_methods(request);
            if request["draft"] == Value::Bool(true) {
                blockers.push("It is still a draft".to_string());
            }
            // Bitbucket only says which merge checks are required to an admin,
            // so these are reported and Bitbucket itself refuses the merge when
            // one of them is enforced.
            if items(request, "/participants")
                .iter()
                .any(|p| text(p, "/state") == Some("changes_requested"))
            {
                warnings.push("A reviewer has requested changes".to_string());
            }
            let url = format!(
                "{}/pullrequests/{number}/statuses?pagelen=100",
                self.repo_url()
            );
            match self.get(&url).await {
                Ok(statuses) => {
                    let mut failing = Vec::new();
                    let mut running = Vec::new();
                    for status in items(&statuses, "/values") {
                        let name = text(&status, "/name")
                            .or(text(&status, "/key"))
                            .unwrap_or("build")
                            .to_string();
                        match text(&status, "/state") {
                            Some("FAILED" | "STOPPED") => failing.push(name),
                            Some("INPROGRESS") => running.push(name),
                            _ => {}
                        }
                    }
                    warnings.extend(describe_checks(failing, running));
                }
                Err(_) => {
                    warnings.push("The builds on this commit could not be read".to_string());
                }
            }
        }
        let target_branch = required(request, "/destination/branch/name", label)?;
        let mut base_sha = text(request, "/destination/commit/hash").map(str::to_string);
        if state == RequestState::Open {
            let encoded_base = target_branch
                .split('/')
                .map(|seg| urlencoding::encode(seg).into_owned())
                .collect::<Vec<_>>()
                .join("/");
            let branch_url = format!("{}/refs/branches/{encoded_base}", self.repo_url());
            let branch_body = self.get(&branch_url).await?;
            base_sha = Some(required(&branch_body, "/target/hash", label)?);
        }
        Ok(PullRequestMergeInfo {
            number,
            title: required(request, "/title", label)?,
            url: required(request, "/links/html/href", label)?,
            state,
            source_branch: required(request, "/source/branch/name", label)?,
            target_branch,
            head_sha: required(request, "/source/commit/hash", label)?,
            base_sha,
            methods,
            blockers,
            warnings,
        })
    }

    async fn azure_info(
        &self,
        number: u64,
        request: &Value,
        state: RequestState,
    ) -> Result<PullRequestMergeInfo> {
        let label = self.label();
        let Repo::Azure {
            organization,
            project,
            repository,
        } = &self.repo
        else {
            unreachable!("azure_info is only called for Azure DevOps");
        };
        let mut blockers = Vec::new();
        let mut warnings = Vec::new();
        let mut methods = Vec::new();
        let branch = |pointer: &str| -> Result<String> {
            let name = required(request, pointer, label)?;
            Ok(name
                .strip_prefix("refs/heads/")
                .unwrap_or(&name)
                .to_string())
        };
        let source_branch = branch("/sourceRefName")?;
        let target_branch = branch("/targetRefName")?;
        let mut base_sha = text(request, "/lastMergeTargetCommit/commitId").map(str::to_string);
        if state == RequestState::Open {
            if request["isDraft"] == Value::Bool(true) {
                blockers.push("It is still a draft".to_string());
            }
            match text(request, "/mergeStatus") {
                Some("conflicts") => {
                    blockers.push("It conflicts with the target branch".to_string());
                }
                Some("failure") => blockers.push(
                    text(request, "/mergeFailureMessage")
                        .unwrap_or("Azure DevOps could not prepare the merge")
                        .to_string(),
                ),
                _ => {}
            }
            let project_id = required(request, "/repository/project/id", label)?;
            let artifact = format!("vstfs:///CodeReview/CodeReviewId/{project_id}/{number}");
            let url = format!(
                "{}/{organization}/{project}/_apis/policy/evaluations?artifactId={}&api-version=7.1-preview.1",
                self.base,
                urlencoding::encode(&artifact)
            );
            let evaluations = match self.get(&url).await {
                Ok(body) => items(&body, "/value"),
                Err(_) => {
                    warnings.push(
                        "The branch policies could not be read. Azure DevOps still enforces them."
                            .to_string(),
                    );
                    Vec::new()
                }
            };
            let (blocking, optional) = azure_policies(&evaluations);
            blockers.extend(blocking);
            warnings.extend(optional);
            methods = azure_methods(&evaluations);
            let refs_url = format!(
                "{}/{organization}/{project}/_apis/git/repositories/{repository}/refs?filter=heads/{}&api-version=7.1",
                self.base,
                urlencoding::encode(&target_branch)
            );
            let refs_body = self.get(&refs_url).await?;
            let exact_ref = format!("refs/heads/{target_branch}");
            let live_sha = items(&refs_body, "/value")
                .iter()
                .find(|r| text(r, "/name") == Some(exact_ref.as_str()))
                .and_then(|r| {
                    text(r, "/objectId")
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                })
                .ok_or_else(|| {
                    GitnadoError::OperationFailed(format!(
                        "{label} did not return the current commit for {target_branch}"
                    ))
                })?;
            base_sha = Some(live_sha);
        }
        Ok(PullRequestMergeInfo {
            number,
            title: required(request, "/title", label)?,
            url: format!(
                "https://dev.azure.com/{organization}/{project}/_git/{repository}/pullrequest/{number}"
            ),
            state,
            source_branch,
            target_branch,
            head_sha: required(request, "/lastMergeSourceCommit/commitId", label)?,
            base_sha,
            methods,
            blockers,
            warnings,
        })
    }

    async fn merge(
        &self,
        number: u64,
        expected: &ExpectedPullRequest,
        method: &str,
    ) -> Result<PullRequestMergeResult> {
        let info = self.info(number).await?;
        if info.source_branch != expected.source_branch
            || info.target_branch != expected.target_branch
        {
            return Ok(PullRequestMergeResult::new(
                MergeStatus::Stale,
                format!(
                    "It now merges {} into {}, not {} into {}",
                    info.source_branch,
                    info.target_branch,
                    expected.source_branch,
                    expected.target_branch
                ),
            ));
        }
        if info.head_sha != expected.head_sha {
            return Ok(PullRequestMergeResult::new(
                MergeStatus::Stale,
                format!("New commits were pushed to {}", info.source_branch),
            ));
        }
        match info.state {
            RequestState::Merged => {
                return Ok(PullRequestMergeResult::new(
                    MergeStatus::AlreadyMerged,
                    format!("It was already merged on {}", self.label()),
                ))
            }
            RequestState::Closed => {
                return Ok(PullRequestMergeResult::new(
                    MergeStatus::Blocked,
                    "It was closed without being merged",
                ))
            }
            RequestState::Open => {}
        }
        if expected
            .base_sha
            .as_deref()
            .is_none_or(|sha| sha.trim().is_empty())
            || info.base_sha != expected.base_sha
        {
            return Ok(PullRequestMergeResult::new(
                MergeStatus::Stale,
                format!(
                    "New commits were pushed to {} or its original tip is unknown",
                    info.target_branch
                ),
            ));
        }
        if !info.blockers.is_empty() {
            return Ok(PullRequestMergeResult {
                status: MergeStatus::Blocked,
                messages: info.blockers,
            });
        }
        if !info.methods.iter().any(|m| m.id == method) {
            return Ok(PullRequestMergeResult::new(
                MergeStatus::Blocked,
                "This repository no longer allows that merge method",
            ));
        }

        let (http_method, url, body) = self.merge_request(number, &expected.head_sha, method);
        let sent = match self.send(http_method, &url, Some(&body)).await {
            Ok((status, body)) => self.classify(status, &body),
            // Refused before it left: nothing was merged.
            Err(e @ GitnadoError::NetworkBlocked(_)) => return Err(e),
            // The connection dropped: the merge may or may not have landed.
            Err(_) => Sent::Unknown,
        };
        match sent {
            Sent::Merged => Ok(PullRequestMergeResult {
                status: MergeStatus::Merged,
                messages: Vec::new(),
            }),
            Sent::Stale(m) => Ok(PullRequestMergeResult::new(MergeStatus::Stale, m)),
            Sent::Blocked(m) => Ok(PullRequestMergeResult::new(MergeStatus::Blocked, m)),
            Sent::Unknown => Ok(self.await_completion(number, expected).await),
        }
    }

    /// The call that merges the request.
    fn merge_request(&self, number: u64, head_sha: &str, method: &str) -> (Method, String, Value) {
        let root = self.repo_url();
        // The source branch is always kept: deleting it is a separate decision,
        // and the next request in a stack still targets it.
        match self.repo {
            Repo::GitHub { .. } => (
                Method::PUT,
                format!("{root}/pulls/{number}/merge"),
                json!({ "sha": head_sha, "merge_method": method }),
            ),
            Repo::GitLab { .. } => (
                Method::PUT,
                format!("{root}/merge_requests/{number}/merge"),
                json!({
                    "sha": head_sha,
                    "squash": method == "squash",
                    "should_remove_source_branch": false,
                }),
            ),
            Repo::Bitbucket { .. } => (
                Method::POST,
                format!("{root}/pullrequests/{number}/merge"),
                json!({
                    "type": "pullrequest",
                    "merge_strategy": method,
                    "close_source_branch": false,
                }),
            ),
            Repo::Azure { .. } => (
                Method::PATCH,
                format!("{root}/pullrequests/{number}?api-version=7.1"),
                json!({
                    "status": "completed",
                    "lastMergeSourceCommit": { "commitId": head_sha },
                    "completionOptions": {
                        "mergeStrategy": method,
                        "deleteSourceBranch": false,
                        "bypassPolicy": false,
                    },
                }),
            ),
        }
    }

    fn classify(&self, status: StatusCode, body: &Value) -> Sent {
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::NON_AUTHORITATIVE_INFORMATION
        {
            return Sent::Blocked(format!(
                "{} authentication failed. Please reconnect your account.",
                self.label()
            ));
        }
        if status.is_success() {
            return if self.state(body) == RequestState::Merged {
                Sent::Merged
            } else {
                Sent::Unknown
            };
        }
        if status.is_server_error() || status == StatusCode::REQUEST_TIMEOUT {
            // Includes Bitbucket's 555, "the merge took too long".
            return Sent::Unknown;
        }
        let said = error_message(body);
        if status == StatusCode::CONFLICT && !matches!(self.repo, Repo::Azure { .. }) {
            return Sent::Stale(said.unwrap_or_else(|| "The request changed".to_string()));
        }
        Sent::Blocked(said.unwrap_or_else(|| format!("{} refused it ({status})", self.label())))
    }

    /// Ask what became of a merge the provider accepted but has not finished,
    /// or whose answer never arrived.
    async fn await_completion(
        &self,
        number: u64,
        expected: &ExpectedPullRequest,
    ) -> PullRequestMergeResult {
        let label = self.label();
        for attempt in 0..COMPLETION_ATTEMPTS {
            if attempt > 0 {
                tokio::time::sleep(self.poll_delay).await;
            }
            let Ok(request) = self.get(&self.request_url(number)).await else {
                continue;
            };
            match self.state(&request) {
                RequestState::Merged => {
                    // An accepted or interrupted request can finish elsewhere.
                    // Do not treat a different merge as permission to retarget.
                    let (head, source, target) = match self.repo {
                        Repo::GitHub { .. } => ("/head/sha", "/head/ref", "/base/ref"),
                        Repo::GitLab { .. } => ("/sha", "/source_branch", "/target_branch"),
                        Repo::Bitbucket { .. } => (
                            "/source/commit/hash",
                            "/source/branch/name",
                            "/destination/branch/name",
                        ),
                        Repo::Azure { .. } => (
                            "/lastMergeSourceCommit/commitId",
                            "/sourceRefName",
                            "/targetRefName",
                        ),
                    };
                    let branch = |pointer| {
                        text(&request, pointer).map(|name| {
                            if matches!(self.repo, Repo::Azure { .. }) {
                                name.strip_prefix("refs/heads/").unwrap_or(name)
                            } else {
                                name
                            }
                        })
                    };
                    if text(&request, head) != Some(expected.head_sha.as_str())
                        || branch(source) != Some(expected.source_branch.as_str())
                        || branch(target) != Some(expected.target_branch.as_str())
                    {
                        return PullRequestMergeResult::new(
                            MergeStatus::Stale,
                            "The merged request differs from the one you confirmed",
                        );
                    }
                    return PullRequestMergeResult {
                        status: MergeStatus::Merged,
                        messages: Vec::new(),
                    };
                }
                RequestState::Closed => {
                    return PullRequestMergeResult::new(
                        MergeStatus::Blocked,
                        "It was closed without being merged",
                    )
                }
                RequestState::Open => {}
            }
            if matches!(self.repo, Repo::Azure { .. }) {
                if let Some(reason @ ("conflicts" | "rejectedByPolicy" | "failure")) =
                    text(&request, "/mergeStatus")
                {
                    let said = text(&request, "/mergeFailureMessage").map(str::to_string);
                    return PullRequestMergeResult::new(
                        MergeStatus::Blocked,
                        said.unwrap_or_else(|| match reason {
                            "conflicts" => "It conflicts with the target branch".to_string(),
                            "rejectedByPolicy" => "A branch policy rejected the merge".to_string(),
                            _ => "Azure DevOps could not complete the merge".to_string(),
                        }),
                    );
                }
            }
        }
        PullRequestMergeResult::new(
            MergeStatus::Unconfirmed,
            format!("{label} has not confirmed the merge. Retry to check again; it will not be merged twice."),
        )
    }
}

/// Why GitLab's `detailed_merge_status` stops a merge, or `None` when it does
/// not. The still-computing states are handled before this.
fn gitlab_blocker(status: &str) -> Option<String> {
    let reason = match status {
        "mergeable" | "can_be_merged" | "checking" | "unchecked" | "preparing"
        | "approvals_syncing" | "" => return None,
        "ci_must_pass" => "A pipeline must succeed first",
        "ci_still_running" => "The required pipeline is still running",
        "conflict" | "broken_status" | "cannot_be_merged" | "cannot_be_merged_recheck" => {
            "It conflicts with the target branch"
        }
        "discussions_not_resolved" => "Every thread must be resolved first",
        "draft_status" => "It is still a draft",
        "not_approved" => "A required approval is missing",
        "requested_changes" => "A reviewer has requested changes",
        "need_rebase" => "It must be rebased onto the target branch first",
        "status_checks_must_pass" => "A required status check has not passed",
        "security_policy_violations" => "A security policy is not satisfied",
        "merge_request_blocked" => "Another merge request blocks it",
        "locked_paths" | "locked_lfs_files" => "It changes files that are locked",
        other => return Some(format!("GitLab reports \"{}\"", other.replace('_', " "))),
    };
    Some(reason.to_string())
}

fn bitbucket_methods(request: &Value) -> Vec<MergeMethod> {
    let known = [
        ("merge_commit", "Merge commit"),
        ("squash", "Squash"),
        ("fast_forward", "Fast-forward"),
        ("squash_fast_forward", "Squash, fast-forward only"),
        ("rebase_fast_forward", "Rebase, fast-forward"),
        ("rebase_merge", "Rebase, merge commit"),
    ];
    let allowed: Vec<String> = items(request, "/destination/branch/merge_strategies")
        .iter()
        .filter_map(|s| s.as_str().map(str::to_string))
        .collect();
    let mut methods: Vec<MergeMethod> = if allowed.is_empty() {
        known[..3].iter().map(|(id, l)| method(id, l)).collect()
    } else {
        allowed
            .iter()
            .map(|id| {
                let label = known.iter().find(|(k, _)| k == id).map(|(_, l)| *l);
                method(id, label.unwrap_or(id))
            })
            .collect()
    };
    if let Some(default) = text(request, "/destination/branch/default_merge_strategy") {
        // Stable, so the rest keep their order behind the default.
        methods.sort_by_key(|m| m.id != default);
    }
    methods
}

/// Azure DevOps' policy evaluations, split into those that stop a merge and
/// those that only advise.
fn azure_policies(evaluations: &[Value]) -> (Vec<String>, Vec<String>) {
    let mut blocking = Vec::new();
    let mut optional = Vec::new();
    for evaluation in evaluations {
        let configuration = &evaluation["configuration"];
        if configuration["isEnabled"] == Value::Bool(false)
            // Satisfied by the method chosen here, not before it.
            || text(configuration, "/type/id") == Some(ADO_MERGE_STRATEGY_POLICY)
        {
            continue;
        }
        let state = match text(evaluation, "/status") {
            Some("approved" | "notApplicable") | None => continue,
            Some("rejected") => "not satisfied",
            Some("broken") => "could not be evaluated",
            Some(_) => "still pending",
        };
        let name = text(configuration, "/settings/displayName")
            .filter(|n| !n.is_empty())
            .or(text(configuration, "/type/displayName"))
            .unwrap_or("Branch policy");
        let line = format!("{name}: {state}");
        if configuration["isBlocking"] == Value::Bool(true) {
            blocking.push(line);
        } else {
            optional.push(line);
        }
    }
    (blocking, optional)
}

fn azure_methods(evaluations: &[Value]) -> Vec<MergeMethod> {
    let policies: Vec<&Value> = evaluations
        .iter()
        .map(|e| &e["configuration"])
        .filter(|c| {
            text(c, "/type/id") == Some(ADO_MERGE_STRATEGY_POLICY)
                && c["isEnabled"] != Value::Bool(false)
                && c["isBlocking"] != Value::Bool(false)
        })
        .collect();
    [
        ("noFastForward", "allowNoFastForward", "Merge commit"),
        ("squash", "allowSquash", "Squash commit"),
        ("rebase", "allowRebase", "Rebase and fast-forward"),
        ("rebaseMerge", "allowRebaseMerge", "Semi-linear merge"),
    ]
    .into_iter()
    .filter(|(id, setting, _)| {
        policies.iter().all(|c| {
            c["settings"][*setting] == Value::Bool(true)
                // The older form of the policy only knew "squash or not".
                || (*id == "squash" && c["settings"]["useSquashMerge"] == Value::Bool(true))
        })
    })
    .map(|(id, _, label)| method(id, label))
    .collect()
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

async fn github_host(owner: String, repo: String, token: Option<String>) -> Result<Host> {
    let token = github::resolve_github_token(token).await?;
    Ok(Host {
        repo: Repo::GitHub { owner, repo },
        base: "https://api.github.com".to_string(),
        auth: Auth::GitHub(token),
        poll_delay: POLL_DELAY,
    })
}

fn gitlab_host(instance_url: String, project: String, token: Option<String>) -> Result<Host> {
    Ok(Host {
        repo: Repo::GitLab { project },
        base: instance_url.trim_end_matches('/').to_string(),
        auth: Auth::GitLab(gitlab::resolve_token(token)?),
        poll_delay: POLL_DELAY,
    })
}

fn bitbucket_host(workspace: String, slug: String, token: Option<String>) -> Result<Host> {
    let auth = bitbucket::get_auth_header_with_token(token.as_deref(), None, None)?;
    Ok(Host {
        repo: Repo::Bitbucket { workspace, slug },
        base: "https://api.bitbucket.org/2.0".to_string(),
        auth: Auth::Header(auth),
        poll_delay: POLL_DELAY,
    })
}

fn azure_host(
    organization: String,
    project: String,
    repository: String,
    token: Option<String>,
) -> Result<Host> {
    let token = azure_devops::resolve_ado_token(token)?;
    Ok(Host {
        repo: Repo::Azure {
            organization,
            project,
            repository,
        },
        base: "https://dev.azure.com".to_string(),
        auth: Auth::Header(azure_devops::get_auth_header(&token)),
        poll_delay: POLL_DELAY,
    })
}

/// What merging a GitHub pull request would involve.
#[command]
pub async fn get_github_merge_info(
    owner: String,
    repo: String,
    number: u64,
    token: Option<String>,
) -> Result<PullRequestMergeInfo> {
    github_host(owner, repo, token).await?.info(number).await
}

/// Merge a GitHub pull request, if it is still what was confirmed.
#[command]
pub async fn merge_github_pull_request(
    owner: String,
    repo: String,
    number: u64,
    expected: ExpectedPullRequest,
    method: String,
    token: Option<String>,
) -> Result<PullRequestMergeResult> {
    github_host(owner, repo, token)
        .await?
        .merge(number, &expected, &method)
        .await
}

/// What merging a GitLab merge request would involve.
#[command]
pub async fn get_gitlab_merge_info(
    instance_url: String,
    project_path: String,
    number: u64,
    token: Option<String>,
) -> Result<PullRequestMergeInfo> {
    gitlab_host(instance_url, project_path, token)?
        .info(number)
        .await
}

/// Merge a GitLab merge request, if it is still what was confirmed.
#[command]
pub async fn merge_gitlab_merge_request(
    instance_url: String,
    project_path: String,
    number: u64,
    expected: ExpectedPullRequest,
    method: String,
    token: Option<String>,
) -> Result<PullRequestMergeResult> {
    gitlab_host(instance_url, project_path, token)?
        .merge(number, &expected, &method)
        .await
}

/// What merging a Bitbucket pull request would involve.
#[command]
pub async fn get_bitbucket_merge_info(
    workspace: String,
    repo_slug: String,
    number: u64,
    token: Option<String>,
) -> Result<PullRequestMergeInfo> {
    bitbucket_host(workspace, repo_slug, token)?
        .info(number)
        .await
}

/// Merge a Bitbucket pull request, if it is still what was confirmed.
///
/// Bitbucket's API takes no expected head, so a push landing between the
/// re-read and the merge cannot be ruled out here as it is elsewhere.
#[command]
pub async fn merge_bitbucket_pull_request(
    workspace: String,
    repo_slug: String,
    number: u64,
    expected: ExpectedPullRequest,
    method: String,
    token: Option<String>,
) -> Result<PullRequestMergeResult> {
    bitbucket_host(workspace, repo_slug, token)?
        .merge(number, &expected, &method)
        .await
}

/// What completing an Azure DevOps pull request would involve.
#[command]
pub async fn get_ado_merge_info(
    organization: String,
    project: String,
    repository: String,
    number: u64,
    token: Option<String>,
) -> Result<PullRequestMergeInfo> {
    azure_host(organization, project, repository, token)?
        .info(number)
        .await
}

/// Complete an Azure DevOps pull request, if it is still what was confirmed.
#[command]
pub async fn merge_ado_pull_request(
    organization: String,
    project: String,
    repository: String,
    number: u64,
    expected: ExpectedPullRequest,
    method: String,
    token: Option<String>,
) -> Result<PullRequestMergeResult> {
    azure_host(organization, project, repository, token)?
        .merge(number, &expected, &method)
        .await
}

#[cfg(test)]
#[path = "pr_merge_tests.rs"]
mod tests;
