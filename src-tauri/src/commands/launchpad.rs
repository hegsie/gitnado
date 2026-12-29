//! Launchpad (roadmap 4.5, #793): what is waiting for one account on its
//! hosting provider, across every repository it can see.
//!
//! Two things count: open requests whose review is still up to this account,
//! and its own open requests with a failing check. Each command serves one
//! account, so accounts load, fail and hit rate limits independently. Within
//! an account the same rule applies on a smaller scale: whatever could not be
//! read ends up in `warnings` next to what could.
//!
//! No provider but GitHub answers this in one call. The rest need a lookup per
//! project, repository or request, which run a few at a time.

use std::future::Future;

use futures_util::future::{BoxFuture, FutureExt};
use futures_util::stream::{self, StreamExt};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde_json::{json, Value};
use tauri::command;

use crate::commands::pr_merge::{error_message, items, text};
use crate::commands::{azure_devops, bitbucket, gitlab};
use crate::error::{GitnadoError, Result};
use crate::services::provider_http::{self, Auth};

/// Lookups in flight at a time, per account.
const CONCURRENCY: usize = 12;
/// Pages read of any one listing.
const MAX_PAGES: usize = 10;
const PER_PAGE: usize = 100;
/// GitHub's GraphQL API charges for the checks nested in each request.
const GITHUB_PER_PAGE: usize = 50;
/// Bitbucket allows no more for pull requests.
const BITBUCKET_PER_PAGE: usize = 50;
/// Bitbucket can only be asked for a reviewer's requests one repository at a
/// time, and allows about a thousand calls an hour.
const BITBUCKET_MAX_REPOSITORIES: usize = 50;
/// Azure DevOps' built-in "Build" policy.
const ADO_BUILD_POLICY: &str = "0609b952-1397-4640-95ec-e00a01b2c241";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FailingCheck {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LaunchpadItem {
    pub url: String,
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub author: String,
    pub draft: bool,
    /// ISO 8601. When it was last updated, or opened where the provider does
    /// not say (Azure DevOps).
    pub updated_at: String,
    pub review_requested: bool,
    /// True when this request was opened by the signed-in account.
    pub authored_by_me: bool,
    /// Source branch name (without `refs/heads/`), when reported by the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_ref: Option<String>,
    /// Target/base branch name (without `refs/heads/`), when reported by the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ref: Option<String>,
    /// Only filled for the account's own requests
    pub failing_checks: Vec<FailingCheck>,
}

#[derive(Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Launchpad {
    pub items: Vec<LaunchpadItem>,
    /// What is missing from `items`, and why
    pub warnings: Vec<String>,
}

/// One provider's API, signed in as one account.
struct Api {
    label: &'static str,
    base: String,
    auth: Auth,
}

fn string(value: &Value, pointer: &str) -> String {
    text(value, pointer).unwrap_or_default().to_string()
}

/// Links come from the provider, and check links from whoever posted the
/// check. Only web addresses are passed on.
fn web_url(value: Option<&str>) -> Option<String> {
    value
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"))
        .map(str::to_string)
}

/// Run the lookups a few at a time, keeping their order. Boxed, because the
/// compiler cannot tell that streams of borrowing closures are `Send`.
fn each<'a, T, F>(lookups: impl IntoIterator<Item = F>) -> BoxFuture<'a, Vec<T>>
where
    T: Send + 'a,
    F: Future<Output = T> + Send + 'a,
{
    let lookups: Vec<BoxFuture<'a, T>> = lookups.into_iter().map(|f| f.boxed()).collect();
    stream::iter(lookups)
        .buffered(CONCURRENCY)
        .collect()
        .boxed()
}

/// Report failed lookups once instead of per request: they tend to share a
/// cause, such as a rate limit.
fn split<T>(results: Vec<Result<T>>, what: &str, warnings: &mut Vec<String>) -> Vec<T> {
    let mut found = Vec::new();
    let mut failed = 0;
    let mut reason = None;
    for result in results {
        match result {
            Ok(value) => found.push(value),
            Err(e) => {
                failed += 1;
                reason.get_or_insert(e.to_string());
            }
        }
    }
    if let Some(reason) = reason {
        warnings.push(format!("{what} ({failed}): {reason}"));
    }
    found
}

/// Put the two halves together. One of them failing leaves the other standing;
/// both failing is the account failing.
fn combine(reviews: Result<Launchpad>, mine: Result<Launchpad>) -> Result<Launchpad> {
    let mut all = Launchpad::default();
    let mut errors = Vec::new();
    for (half, what) in [(reviews, "Review requests"), (mine, "Failing checks")] {
        match half {
            Ok(half) => {
                all.items.extend(half.items);
                for warning in half.warnings {
                    if !all.warnings.contains(&warning) {
                        all.warnings.push(warning);
                    }
                }
            }
            Err(e) => {
                all.warnings.push(format!("{what} could not be read: {e}"));
                errors.push(e);
            }
        }
    }
    if errors.len() == 2 {
        return Err(errors.swap_remove(0));
    }
    Ok(all)
}

impl Api {
    async fn call_with_status(
        &self,
        method: Method,
        url: &str,
        body: Option<&Value>,
    ) -> std::result::Result<Value, (Option<StatusCode>, GitnadoError)> {
        let (status, headers, body) =
            provider_http::send_json(self.label, &self.base, &self.auth, method, url, body)
                .await
                .map_err(|e| (None, e))?;
        // 203 is Azure DevOps' sign-in page, not an answer.
        if status == StatusCode::UNAUTHORIZED || status == StatusCode::NON_AUTHORITATIVE_INFORMATION
        {
            return Err((Some(status), GitnadoError::AuthenticationRequired));
        }
        if status.is_success() {
            if body.is_null() {
                return Err((
                    Some(status),
                    GitnadoError::OperationFailed(format!(
                        "{} returned an empty response",
                        self.label
                    )),
                ));
            }
            return Ok(body);
        }
        if let Some(hint) = provider_http::extract_rate_limit_hint(status, &headers) {
            return Err((
                Some(status),
                GitnadoError::OperationFailed(format!("{} {hint}", self.label)),
            ));
        }
        Err((
            Some(status),
            provider_http::map_provider_api_error(
                self.label,
                status,
                &error_message(&body).unwrap_or_default(),
            ),
        ))
    }

    async fn call(&self, method: Method, url: &str, body: Option<&Value>) -> Result<Value> {
        self.call_with_status(method, url, body)
            .await
            .map_err(|(_, e)| e)
    }

    async fn get(&self, url: &str) -> Result<Value> {
        self.call(Method::GET, url, None).await
    }

    /// Read a listing page by page. `url` gives the address of a page counted
    /// from zero, `more` whether another follows.
    async fn list(
        &self,
        pointer: &str,
        url: impl Fn(usize) -> String,
        more: impl Fn(&Value, usize) -> bool,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Value>> {
        let mut all = Vec::new();
        for page in 0..MAX_PAGES {
            let parsed = self.get(&url(page)).await.and_then(|body| {
                let found = body
                    .pointer(pointer)
                    .and_then(Value::as_array)
                    .cloned()
                    .ok_or_else(|| {
                        GitnadoError::OperationFailed(format!(
                            "{} returned an unexpected response",
                            self.label
                        ))
                    })?;
                Ok((body, found))
            });
            let (body, found) = match parsed {
                Ok(pair) => pair,
                // What the earlier pages held is still worth having
                Err(e) if page > 0 => {
                    warnings.push(format!("Only part of a long list could be read: {e}"));
                    return Ok(all);
                }
                Err(e) => return Err(e),
            };
            let count = found.len();
            all.extend(found);
            if count == 0 || !more(&body, count) {
                return Ok(all);
            }
        }
        warnings.push(format!(
            "Only the first {} entries of a long list were read",
            all.len()
        ));
        Ok(all)
    }
}

// ---------------------------------------------------------------------------
// GitHub
// ---------------------------------------------------------------------------

const GITHUB_QUERY: &str = "query($q: String!, $after: String, $first: Int!) {
  search(query: $q, type: ISSUE, first: $first, after: $after) {
    pageInfo { hasNextPage endCursor }
    nodes { ... on PullRequest {
      number title url isDraft updatedAt headRefName baseRefName
      author { login }
      repository { nameWithOwner }
      commits(last: 1) { nodes { commit { statusCheckRollup {
        state
        contexts(first: 100) { nodes {
          ... on CheckRun { name conclusion permalink }
          ... on StatusContext { context state targetUrl }
        } }
      } } } }
    } }
  }
}";

fn github_failing_checks(request: &Value, url: &str) -> Vec<FailingCheck> {
    let Some(rollup) = request
        .pointer("/commits/nodes/0/commit/statusCheckRollup")
        .filter(|r| !r.is_null())
    else {
        return Vec::new();
    };
    let checks_url = format!("{url}/checks");
    let mut failing: Vec<FailingCheck> = items(rollup, "/contexts/nodes")
        .iter()
        .filter_map(|check| {
            let bad = matches!(
                text(check, "/conclusion").or(text(check, "/state")),
                Some(
                    "FAILURE"
                        | "ERROR"
                        | "TIMED_OUT"
                        | "STARTUP_FAILURE"
                        | "CANCELLED"
                        | "ACTION_REQUIRED"
                )
            );
            bad.then(|| FailingCheck {
                name: text(check, "/name")
                    .or(text(check, "/context"))
                    .unwrap_or("Check")
                    .to_string(),
                url: web_url(text(check, "/permalink").or(text(check, "/targetUrl")))
                    .unwrap_or_else(|| checks_url.clone()),
            })
        })
        .collect();
    // GitHub's own verdict counts, also when the culprit is past the hundredth
    if failing.is_empty() && matches!(text(rollup, "/state"), Some("FAILURE" | "ERROR")) {
        failing.push(FailingCheck {
            name: "Checks".to_string(),
            url: checks_url,
        });
    }
    failing
}

impl Api {
    async fn github_search(&self, query: &str, reviews: bool) -> Result<Launchpad> {
        let mut found = Launchpad::default();
        let mut after = Value::Null;
        for page in 0..MAX_PAGES {
            let body = json!({
                "query": GITHUB_QUERY,
                "variables": { "q": query, "after": after, "first": GITHUB_PER_PAGE },
            });
            let answer = self
                .call(Method::POST, &format!("{}/graphql", self.base), Some(&body))
                .await;
            // GraphQL reports problems, rate limits included, with status 200
            let answer = answer.and_then(|body| {
                let error = body
                    .pointer("/errors/0/message")
                    .and_then(Value::as_str)
                    .map(|m| format!("GitHub: {m}"));
                match error {
                    Some(e) if body.pointer("/data/search").is_none_or(Value::is_null) => {
                        Err(GitnadoError::OperationFailed(e))
                    }
                    // Typically an organization this token may not read
                    Some(e) => {
                        found.warnings.push(e);
                        Ok(body)
                    }
                    None => Ok(body),
                }
            });
            let (answer, nodes) = match answer.and_then(|body| {
                let nodes = body
                    .pointer("/data/search/nodes")
                    .and_then(Value::as_array)
                    .cloned()
                    .ok_or_else(|| {
                        GitnadoError::OperationFailed(format!(
                            "{} returned an unexpected response",
                            self.label
                        ))
                    })?;
                Ok((body, nodes))
            }) {
                Ok(pair) => pair,
                Err(e) if page > 0 => {
                    found
                        .warnings
                        .push(format!("Only part of a long list could be read: {e}"));
                    return Ok(found);
                }
                Err(e) => return Err(e),
            };
            for request in nodes {
                let Some(url) = web_url(text(&request, "/url")) else {
                    continue;
                };
                let failing_checks = if reviews {
                    Vec::new()
                } else {
                    github_failing_checks(&request, &url)
                };
                found.items.push(LaunchpadItem {
                    url,
                    repository: string(&request, "/repository/nameWithOwner"),
                    number: request["number"].as_u64().unwrap_or_default(),
                    title: string(&request, "/title"),
                    author: string(&request, "/author/login"),
                    draft: request["isDraft"] == Value::Bool(true),
                    updated_at: string(&request, "/updatedAt"),
                    review_requested: reviews,
                    authored_by_me: !reviews,
                    head_ref: branch_name(text(&request, "/headRefName")),
                    base_ref: branch_name(text(&request, "/baseRefName")),
                    failing_checks,
                });
            }
            let info = &answer["data"]["search"]["pageInfo"];
            if info["hasNextPage"] != Value::Bool(true) {
                return Ok(found);
            }
            after = info["endCursor"].clone();
        }
        found.warnings.push(format!(
            "Only the first {} matching requests were read",
            MAX_PAGES * GITHUB_PER_PAGE
        ));
        Ok(found)
    }

    async fn github(&self) -> Result<Launchpad> {
        let (reviews, mine) = tokio::join!(
            self.github_search(
                "is:open is:pr archived:false review-requested:@me sort:updated-desc",
                true
            ),
            self.github_search(
                "is:open is:pr archived:false author:@me sort:updated-desc",
                false
            )
        );
        combine(reviews, mine)
    }
}

// ---------------------------------------------------------------------------
// GitLab
// ---------------------------------------------------------------------------

fn branch_name(raw: Option<&str>) -> Option<String> {
    let name = raw?.trim();
    let stripped = name.strip_prefix("refs/heads/").unwrap_or(name);
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

fn gitlab_item(request: &Value) -> Option<LaunchpadItem> {
    let full = string(request, "/references/full");
    Some(LaunchpadItem {
        url: web_url(text(request, "/web_url"))?,
        repository: full.split('!').next().unwrap_or_default().to_string(),
        number: request["iid"].as_u64()?,
        title: string(request, "/title"),
        author: text(request, "/author/name")
            .or(text(request, "/author/username"))
            .unwrap_or_default()
            .to_string(),
        draft: request["draft"] == Value::Bool(true),
        updated_at: string(request, "/updated_at"),
        review_requested: false,
        authored_by_me: false,
        head_ref: branch_name(text(request, "/source_branch")),
        base_ref: branch_name(text(request, "/target_branch")),
        failing_checks: Vec::new(),
    })
}

impl Api {
    async fn gitlab_requests(
        &self,
        filter: &str,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Value>> {
        let base = &self.base;
        self.list(
            "",
            |page| {
                format!(
                    "{base}/api/v4/merge_requests?state=opened&{filter}&order_by=updated_at\
                     &per_page={PER_PAGE}&page={}",
                    page + 1
                )
            },
            |_, count| count == PER_PAGE,
            warnings,
        )
        .await
    }

    fn gitlab_request_url(&self, request: &Value) -> String {
        format!(
            "{}/api/v4/projects/{}/merge_requests/{}",
            self.base, request["project_id"], request["iid"]
        )
    }

    async fn gitlab_reviews(&self) -> Result<Launchpad> {
        let user = self.get(&format!("{}/api/v4/user", self.base)).await?;
        let mut found = Launchpad::default();
        let filter = format!("scope=all&reviewer_id={}", user["id"]);
        let requests = self.gitlab_requests(&filter, &mut found.warnings).await?;
        // GitLab keeps a reviewer on the request after the review, so whose
        // turn it is has to be looked up
        let waiting = each(requests.iter().map(|request| async {
            let url = format!("{}/reviewers", self.gitlab_request_url(request));
            match self.call_with_status(Method::GET, &url, None).await {
                Ok(reviewers) => (
                    !items(&reviewers, "").iter().any(|r| {
                        r.pointer("/user/id") == Some(&user["id"])
                            && matches!(
                                text(r, "/state"),
                                Some("reviewed" | "requested_changes" | "approved")
                            )
                    }),
                    None,
                ),
                // Older servers do not have /reviewers (404). Better a review too many.
                Err((Some(StatusCode::NOT_FOUND), _)) => (true, None),
                Err((_, e)) => (true, Some(e)),
            }
        }))
        .await;
        let mut reviewer_errors = 0usize;
        let mut first_reviewer_error = None;
        for (request, (waiting, err)) in requests.iter().zip(waiting) {
            if let Some(e) = err {
                reviewer_errors += 1;
                if first_reviewer_error.is_none() {
                    first_reviewer_error = Some(e);
                }
            }
            if let Some(mut item) = gitlab_item(request).filter(|_| waiting) {
                item.review_requested = true;
                found.items.push(item);
            }
        }
        if let Some(err) = first_reviewer_error {
            found.warnings.push(format!(
                "Reviewer status not read ({reviewer_errors}): {err}"
            ));
        }
        Ok(found)
    }

    async fn gitlab_failing(&self) -> Result<Launchpad> {
        let mut found = Launchpad::default();
        let requests = self
            .gitlab_requests("scope=created_by_me", &mut found.warnings)
            .await?;
        // The list leaves the pipeline out
        let details = each(
            requests
                .iter()
                .map(|request| async { self.get(&self.gitlab_request_url(request)).await }),
        )
        .await;
        for request in split(details, "Pipelines not read", &mut found.warnings) {
            let pipeline = &request["head_pipeline"];
            if let Some(mut item) = gitlab_item(&request) {
                item.authored_by_me = true;
                if text(pipeline, "/status") == Some("failed") {
                    item.failing_checks.push(FailingCheck {
                        name: format!("Pipeline #{}", pipeline["id"]),
                        url: web_url(text(pipeline, "/web_url"))
                            .unwrap_or_else(|| format!("{}/pipelines", item.url)),
                    });
                }
                found.items.push(item);
            }
        }
        Ok(found)
    }
}

// ---------------------------------------------------------------------------
// Bitbucket
// ---------------------------------------------------------------------------

fn bitbucket_item(request: &Value) -> Option<LaunchpadItem> {
    Some(LaunchpadItem {
        url: web_url(text(request, "/links/html/href"))?,
        repository: string(request, "/destination/repository/full_name"),
        number: request["id"].as_u64()?,
        title: string(request, "/title"),
        author: string(request, "/author/display_name"),
        draft: request["draft"] == Value::Bool(true),
        updated_at: string(request, "/updated_on"),
        review_requested: false,
        authored_by_me: false,
        head_ref: branch_name(text(request, "/source/branch/name")),
        base_ref: branch_name(text(request, "/destination/branch/name")),
        failing_checks: Vec::new(),
    })
}

impl Api {
    /// A Bitbucket listing; `path` already has a query string.
    /// Follows Bitbucket's opaque `next` continuation URL while verifying it
    /// stays on the same origin as `self.base`.
    async fn bitbucket_list(
        &self,
        path: &str,
        pagelen: usize,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Value>> {
        let base_origin = reqwest::Url::parse(&self.base).ok();
        let mut next_url = format!("{}/{path}&pagelen={pagelen}", self.base);
        let mut all = Vec::new();
        for page in 0..MAX_PAGES {
            let parsed = self.get(&next_url).await.and_then(|body| {
                let found = body
                    .pointer("/values")
                    .and_then(Value::as_array)
                    .cloned()
                    .ok_or_else(|| {
                        GitnadoError::OperationFailed(format!(
                            "{} returned an unexpected response",
                            self.label
                        ))
                    })?;
                Ok((body, found))
            });
            let (body, found) = match parsed {
                Ok(pair) => pair,
                Err(e) if page > 0 => {
                    warnings.push(format!("Only part of a long list could be read: {e}"));
                    return Ok(all);
                }
                Err(e) => return Err(e),
            };
            let count = found.len();
            all.extend(found);
            let Some(next) = text(&body, "/next").filter(|s| !s.is_empty()) else {
                return Ok(all);
            };
            if count == 0 {
                return Ok(all);
            }
            let Ok(parsed) = reqwest::Url::parse(next) else {
                warnings.push("Bitbucket returned an invalid next page URL".to_string());
                return Ok(all);
            };
            let same_origin = base_origin.as_ref().is_some_and(|origin| {
                origin.scheme().eq_ignore_ascii_case(parsed.scheme())
                    && origin
                        .host_str()
                        .zip(parsed.host_str())
                        .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                    && origin.port_or_known_default() == parsed.port_or_known_default()
            });
            if !same_origin {
                warnings.push("Bitbucket returned a cross-origin next page URL".to_string());
                return Ok(all);
            }
            next_url = next.to_string();
        }
        warnings.push(format!(
            "Only the first {} entries of a long list were read",
            all.len()
        ));
        Ok(all)
    }

    async fn bitbucket(&self, workspace: &str) -> Result<Launchpad> {
        let user = self.get(&format!("{}/user", self.base)).await?;
        let user = string(&user, "/uuid");
        let mut warnings = Vec::new();
        // There is no listing across workspaces any more
        let workspaces: Vec<String> = if workspace.is_empty() {
            self.bitbucket_list("user/workspaces?sort=slug", PER_PAGE, &mut warnings)
                .await?
                .iter()
                .filter_map(|w| text(w, "/workspace/slug").map(str::to_string))
                .collect()
        } else {
            vec![urlencoding::encode(workspace).into_owned()]
        };
        let (reviews, mine) = tokio::join!(
            self.bitbucket_reviews(&workspaces, &user),
            self.bitbucket_failing(&workspaces, &user)
        );
        let mut all = combine(reviews, mine)?;
        warnings.append(&mut all.warnings);
        all.warnings = warnings;
        Ok(all)
    }

    async fn bitbucket_reviews(&self, workspaces: &[String], user: &str) -> Result<Launchpad> {
        let mut found = Launchpad::default();
        // Newest first and one page per workspace: more than are looked at
        let listings = each(workspaces.iter().map(|workspace| async move {
            let url = format!(
                "{}/repositories/{workspace}?role=member&sort=-updated_on&pagelen={PER_PAGE}",
                self.base
            );
            let body = self.get(&url).await?;
            if body.pointer("/values").and_then(Value::as_array).is_none() {
                return Err(GitnadoError::OperationFailed(format!(
                    "{} returned an unexpected response",
                    self.label
                )));
            }
            Ok(body)
        }))
        .await;
        if !workspaces.is_empty() && listings.iter().all(Result::is_err) {
            return Err(listings
                .into_iter()
                .find_map(Result::err)
                .expect("an error"));
        }
        let mut more = false;
        let mut repositories: Vec<(String, String)> = Vec::new();
        for page in split(listings, "Workspaces not read", &mut found.warnings) {
            more |= page["next"].is_string();
            repositories.extend(
                items(&page, "/values")
                    .iter()
                    .map(|r| (string(r, "/updated_on"), string(r, "/full_name"))),
            );
        }
        repositories.sort_by(|a, b| b.cmp(a));
        if more || repositories.len() > BITBUCKET_MAX_REPOSITORIES {
            repositories.truncate(BITBUCKET_MAX_REPOSITORIES);
            found.warnings.push(format!(
                "Bitbucket lists review requests per repository. Only the {} most recently \
                 updated ones were checked.",
                repositories.len()
            ));
        }

        // Request the two otherwise omitted arrays explicitly. Match UUIDs
        // locally so a host need not support filtering on reviewers.uuid.
        let requests = each(repositories.iter().map(|(_, repository)| {
            let path = format!(
                "repositories/{repository}/pullrequests?state=OPEN&fields=%2Bvalues.reviewers,%2Bvalues.participants"
            );
            async move {
                let mut warnings = Vec::new();
                self.bitbucket_list(&path, BITBUCKET_PER_PAGE, &mut warnings)
                    .await
                    .map(|requests| (requests, warnings))
            }
        }))
        .await;
        for (requests, warnings) in split(requests, "Repositories not read", &mut found.warnings) {
            found.warnings.extend(warnings);
            for request in requests {
                let Some(reviewers) = request["reviewers"].as_array() else {
                    found.warnings.push(format!(
                        "Bitbucket omitted reviewers for PR #{}",
                        request["id"]
                    ));
                    continue;
                };
                if !reviewers.iter().any(|r| text(r, "/uuid") == Some(user)) {
                    continue;
                }
                if !request["participants"].is_array() {
                    found.warnings.push(format!(
                        "Bitbucket omitted review decisions for PR #{}",
                        request["id"]
                    ));
                }
                let done = items(&request, "/participants").iter().any(|p| {
                    text(p, "/user/uuid") == Some(user)
                        && (p["approved"] == Value::Bool(true) || p["state"].is_string())
                });
                if let Some(mut item) = bitbucket_item(&request).filter(|_| !done) {
                    item.review_requested = true;
                    found.items.push(item);
                }
            }
        }
        Ok(found)
    }

    async fn bitbucket_failing(&self, workspaces: &[String], user: &str) -> Result<Launchpad> {
        let mut found = Launchpad::default();
        let user = urlencoding::encode(user).into_owned();
        let listings = each(workspaces.iter().map(|workspace| {
            let path = format!("workspaces/{workspace}/pullrequests/{user}?state=OPEN");
            async move {
                let mut warnings = Vec::new();
                self.bitbucket_list(&path, BITBUCKET_PER_PAGE, &mut warnings)
                    .await
                    .map(|requests| (requests, warnings))
            }
        }))
        .await;
        if !workspaces.is_empty() && listings.iter().all(Result::is_err) {
            return Err(listings
                .into_iter()
                .find_map(Result::err)
                .expect("an error"));
        }
        let mut own = Vec::new();
        for (requests, warnings) in split(listings, "Workspaces not read", &mut found.warnings) {
            found.warnings.extend(warnings);
            own.extend(requests.iter().filter_map(bitbucket_item));
        }
        let checked = each(own.into_iter().map(|mut item| async move {
            let path = format!(
                "repositories/{}/pullrequests/{}/statuses?sort=-updated_on",
                item.repository, item.number
            );
            let mut warnings = Vec::new();
            let statuses = self.bitbucket_list(&path, PER_PAGE, &mut warnings).await?;
            item.failing_checks = statuses
                .iter()
                .filter(|s| text(s, "/state") == Some("FAILED"))
                .map(|s| FailingCheck {
                    name: text(s, "/name")
                        .or(text(s, "/key"))
                        .unwrap_or("Build")
                        .to_string(),
                    url: web_url(text(s, "/url")).unwrap_or_else(|| item.url.clone()),
                })
                .collect();
            Ok((item, warnings))
        }))
        .await;
        for (mut item, warnings) in split(checked, "Builds not read", &mut found.warnings) {
            found.warnings.extend(warnings);
            item.authored_by_me = true;
            found.items.push(item);
        }
        Ok(found)
    }
}

// ---------------------------------------------------------------------------
// Azure DevOps
// ---------------------------------------------------------------------------

/// The latest status per context: a check that was fixed posts a new one and
/// leaves the old one in place. Iteration-scoped statuses only apply to the
/// current iteration; PR-wide statuses (no iterationId or 0) always apply.
fn azure_failing_statuses(
    statuses: &[Value],
    current_iteration: Option<u64>,
    fallback: &str,
) -> Vec<FailingCheck> {
    let mut latest: Vec<(String, u64, &Value)> = Vec::new();
    for status in statuses {
        let iter_id = status["iterationId"].as_u64().filter(|&id| id > 0);
        if let Some(iter) = iter_id {
            if current_iteration != Some(iter) {
                continue;
            }
        }
        let genre = string(status, "/context/genre");
        let name = string(status, "/context/name");
        let name = if genre.is_empty() {
            name
        } else {
            format!("{genre}/{name}")
        };
        let id = status["id"].as_u64().unwrap_or_default();
        match latest.iter_mut().find(|(known, _, _)| *known == name) {
            Some(entry) if entry.1 < id => *entry = (name, id, status),
            Some(_) => {}
            None => latest.push((name, id, status)),
        }
    }
    latest
        .into_iter()
        .filter(|(_, _, s)| matches!(text(s, "/state"), Some("failed" | "error")))
        .map(|(name, _, status)| FailingCheck {
            name,
            url: web_url(text(status, "/targetUrl")).unwrap_or_else(|| fallback.to_string()),
        })
        .collect()
}

impl Api {
    #[cfg_attr(not(test), allow(dead_code))]
    async fn azure(&self, organization: &str) -> Result<Launchpad> {
        self.azure_with_options(organization, true, None).await
    }

    async fn azure_with_options(
        &self,
        organization: &str,
        direct_reviews_only: bool,
        project_filter: Option<&[String]>,
    ) -> Result<Launchpad> {
        let root = format!("{}/{}", self.base, urlencoding::encode(organization));
        let me = self
            .get(&format!(
                "{root}/_apis/connectionData?api-version=7.1-preview.1"
            ))
            .await?;
        let me = text(&me, "/authenticatedUser/id")
            .ok_or_else(|| {
                GitnadoError::OperationFailed(
                    "Azure DevOps did not say who this account is".to_string(),
                )
            })?
            .to_string();
        let mut warnings = Vec::new();
        let filter = project_filter.filter(|list| !list.is_empty());
        let projects: Vec<String> = self
            .list(
                "/value",
                |page| {
                    format!(
                        "{root}/_apis/projects?api-version=7.1&$top={PER_PAGE}&$skip={}",
                        page * PER_PAGE
                    )
                },
                |_, count| count == PER_PAGE,
                &mut warnings,
            )
            .await?
            .iter()
            .filter(|p| {
                let Some(allowed) = filter else {
                    return true;
                };
                let name = text(p, "/name");
                let id = text(p, "/id");
                allowed.iter().any(|wanted| {
                    name.is_some_and(|n| n.eq_ignore_ascii_case(wanted))
                        || id.is_some_and(|i| i.eq_ignore_ascii_case(wanted))
                })
            })
            .filter_map(|p| text(p, "/id").map(str::to_string))
            .collect();
        let (reviews, mine) = tokio::join!(
            self.azure_reviews(&root, &projects, &me, direct_reviews_only),
            self.azure_failing(&root, &projects, &me)
        );
        let mut all = combine(reviews, mine)?;
        warnings.append(&mut all.warnings);
        all.warnings = warnings;
        Ok(all)
    }

    /// Active requests in every project where `role` is this account.
    async fn azure_requests(
        &self,
        root: &str,
        projects: &[String],
        role: &str,
        me: &str,
        warnings: &mut Vec<String>,
    ) -> Result<Vec<Value>> {
        let listings = each(projects.iter().map(|project| async move {
            let mut warnings = Vec::new();
            self.list(
                "/value",
                |page| {
                    format!(
                        "{root}/{project}/_apis/git/pullrequests?api-version=7.1\
                         &searchCriteria.status=active&searchCriteria.{role}={me}\
                         &$top={PER_PAGE}&$skip={}",
                        page * PER_PAGE
                    )
                },
                |_, count| count == PER_PAGE,
                &mut warnings,
            )
            .await
            .map(|requests| (requests, warnings))
        }))
        .await;
        if !projects.is_empty() && listings.iter().all(Result::is_err) {
            return Err(listings
                .into_iter()
                .find_map(Result::err)
                .expect("an error"));
        }
        let mut all = Vec::new();
        for (requests, partial) in split(listings, "Projects not read", warnings) {
            warnings.extend(partial);
            all.extend(requests);
        }
        Ok(all)
    }

    async fn azure_reviews(
        &self,
        root: &str,
        projects: &[String],
        me: &str,
        direct_reviews_only: bool,
    ) -> Result<Launchpad> {
        let mut found = Launchpad::default();
        let requests = self
            .azure_requests(root, projects, "reviewerId", me, &mut found.warnings)
            .await?;
        for request in requests {
            let reviewers = items(&request, "/reviewers");
            let mine = reviewers.iter().find(|r| {
                text(r, "/id").is_some_and(|id| id.eq_ignore_ascii_case(me))
                    && r["isContainer"] != Value::Bool(true)
            });
            if direct_reviews_only && mine.is_none() {
                // ADO's reviewerId filter also returns PRs assigned only to a
                // team/group the user belongs to; skip those unless opted in.
                continue;
            }
            // Any vote, "waiting for author" included, passes the turn on
            let done = mine.is_some_and(|r| {
                r["vote"].as_i64().unwrap_or_default() != 0 || r["hasDeclined"] == Value::Bool(true)
            });
            if let Some(mut item) = azure_item(root, &request).filter(|_| !done) {
                item.review_requested = true;
                found.items.push(item);
            }
        }
        Ok(found)
    }

    async fn azure_failing(&self, root: &str, projects: &[String], me: &str) -> Result<Launchpad> {
        let mut found = Launchpad::default();
        let requests = self
            .azure_requests(root, projects, "creatorId", me, &mut found.warnings)
            .await?;
        let checked = each(requests.iter().map(|request| async move {
            let mut item = azure_item(root, request)?;
            Some(match self.azure_checks(root, request, &item.url).await {
                Ok((checks, warnings)) => {
                    item.failing_checks = checks;
                    Ok((item, warnings))
                }
                Err(e) => Err(e),
            })
        }))
        .await;
        for (mut item, warnings) in split(
            checked.into_iter().flatten().collect(),
            "Checks not read",
            &mut found.warnings,
        ) {
            for warning in warnings {
                if !found.warnings.contains(&warning) {
                    found.warnings.push(warning);
                }
            }
            item.authored_by_me = true;
            found.items.push(item);
        }
        Ok(found)
    }

    /// Builds run as branch policies; everything else posts a status.
    async fn azure_checks(
        &self,
        root: &str,
        request: &Value,
        url: &str,
    ) -> Result<(Vec<FailingCheck>, Vec<String>)> {
        let project = string(request, "/repository/project/id");
        let number = &request["pullRequestId"];
        let artifact = format!("vstfs:///CodeReview/CodeReviewId/{project}/{number}");
        let policies = format!(
            "{root}/{project}/_apis/policy/evaluations?artifactId={}&api-version=7.1-preview.1",
            urlencoding::encode(&artifact)
        );
        let repo_id = string(request, "/repository/id");
        let statuses = format!(
            "{root}/{project}/_apis/git/repositories/{repo_id}/pullRequests/{number}/statuses?api-version=7.1"
        );
        let iterations = format!(
            "{root}/{project}/_apis/git/repositories/{repo_id}/pullRequests/{number}/iterations?api-version=7.1"
        );
        let (policies, statuses, iterations) = tokio::join!(
            self.get(&policies),
            self.get(&statuses),
            self.get(&iterations)
        );
        let mut failing = Vec::new();
        let mut warnings = Vec::new();
        let current_iteration = match iterations {
            Ok(body) => match body.pointer("/value").and_then(Value::as_array) {
                Some(list) => list
                    .iter()
                    .filter_map(|i| i["id"].as_u64())
                    .filter(|&id| id > 0)
                    .max(),
                None => {
                    warnings.push(format!(
                        "PR iterations could not be read: {} returned an unexpected response",
                        self.label
                    ));
                    None
                }
            },
            Err(e) => {
                warnings.push(format!("PR iterations could not be read: {e}"));
                None
            }
        };
        let mut policies_err = None;
        match policies {
            Ok(body) => match body.pointer("/value").and_then(Value::as_array) {
                Some(list) => {
                    failing.extend(
                        list.iter()
                            .filter(|p| {
                                text(p, "/configuration/type/id") == Some(ADO_BUILD_POLICY)
                                    && matches!(text(p, "/status"), Some("rejected" | "broken"))
                            })
                            .map(|p| FailingCheck {
                                name: text(p, "/configuration/settings/displayName")
                                    .filter(|n| !n.is_empty())
                                    .or(text(p, "/context/buildDefinitionName"))
                                    .unwrap_or("Build")
                                    .to_string(),
                                url: match p.pointer("/context/buildId").and_then(Value::as_u64) {
                                    Some(id) => {
                                        format!("{root}/{project}/_build/results?buildId={id}")
                                    }
                                    None => url.to_string(),
                                },
                            }),
                    );
                }
                None => {
                    policies_err = Some(GitnadoError::OperationFailed(format!(
                        "{} returned an unexpected response",
                        self.label
                    )));
                }
            },
            Err(e) => policies_err = Some(e),
        }
        let statuses_res = match statuses {
            Ok(body) => match body.pointer("/value").and_then(Value::as_array) {
                Some(list) => Ok(list.clone()),
                None => Err(GitnadoError::OperationFailed(format!(
                    "{} returned an unexpected response",
                    self.label
                ))),
            },
            Err(e) => Err(e),
        };
        match statuses_res {
            Ok(list) => {
                failing.extend(azure_failing_statuses(&list, current_iteration, url));
            }
            Err(e) => {
                if let Some(pe) = policies_err {
                    return Err(pe);
                }
                warnings.push(format!("Commit statuses could not be read: {e}"));
            }
        }
        if let Some(pe) = policies_err {
            warnings.push(format!("Build policies could not be read: {pe}"));
        }
        Ok((failing, warnings))
    }
}

fn azure_item(root: &str, request: &Value) -> Option<LaunchpadItem> {
    let project = text(request, "/repository/project/name")?;
    let repository = text(request, "/repository/name")?;
    let number = request["pullRequestId"].as_u64()?;
    Some(LaunchpadItem {
        // The API only links to itself
        url: format!(
            "{root}/{}/_git/{}/pullrequest/{number}",
            urlencoding::encode(project),
            urlencoding::encode(repository)
        ),
        repository: format!("{project}/{repository}"),
        number,
        title: string(request, "/title"),
        author: string(request, "/createdBy/displayName"),
        draft: request["isDraft"] == Value::Bool(true),
        updated_at: string(request, "/creationDate"),
        review_requested: false,
        authored_by_me: false,
        head_ref: branch_name(text(request, "/sourceRefName")),
        base_ref: branch_name(text(request, "/targetRefName")),
        failing_checks: Vec::new(),
    })
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[command]
pub async fn get_github_launchpad(token: String) -> Result<Launchpad> {
    Api {
        label: "GitHub",
        base: "https://api.github.com".to_string(),
        auth: Auth::GitHub(token),
    }
    .github()
    .await
}

#[command]
pub async fn get_gitlab_launchpad(instance_url: String, token: String) -> Result<Launchpad> {
    let api = Api {
        label: "GitLab",
        base: instance_url.trim_end_matches('/').to_string(),
        auth: Auth::GitLab(gitlab::resolve_token(Some(token))?),
    };
    let (reviews, mine) = tokio::join!(api.gitlab_reviews(), api.gitlab_failing());
    combine(reviews, mine)
}

/// `workspace` limits the search to the one the account is set up with; empty
/// searches all of them.
#[command]
pub async fn get_bitbucket_launchpad(workspace: String, token: String) -> Result<Launchpad> {
    Api {
        label: "Bitbucket",
        base: "https://api.bitbucket.org/2.0".to_string(),
        auth: Auth::Header(bitbucket::get_auth_header_with_token(
            Some(&token),
            None,
            None,
        )?),
    }
    .bitbucket(workspace.trim())
    .await
}

#[command]
pub async fn get_ado_launchpad(
    organization: String,
    token: String,
    direct_reviews_only: Option<bool>,
    projects: Option<Vec<String>>,
) -> Result<Launchpad> {
    Api {
        label: "Azure DevOps",
        base: "https://dev.azure.com".to_string(),
        auth: Auth::Header(azure_devops::get_auth_header(&token)),
    }
    .azure_with_options(
        organization.trim(),
        direct_reviews_only.unwrap_or(true),
        projects.as_deref(),
    )
    .await
}

#[cfg(test)]
#[path = "launchpad_tests.rs"]
mod tests;
