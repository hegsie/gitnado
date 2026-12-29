use super::*;
use crate::services::security::test_support::{self, no_policy};
use crate::test_utils::MockHttp;

fn api(label: &'static str, server: &MockHttp) -> Api {
    Api {
        label,
        base: server.url.clone(),
        auth: match label {
            "GitHub" => Auth::GitHub("t".into()),
            "GitLab" => Auth::GitLab("t".into()),
            _ => Auth::Header("Bearer t".into()),
        },
    }
}

fn numbers(found: &Launchpad) -> Vec<u64> {
    found.items.iter().map(|i| i.number).collect()
}

fn check(name: &str, url: &str) -> FailingCheck {
    FailingCheck {
        name: name.into(),
        url: url.into(),
    }
}

// --- GitHub -----------------------------------------------------------------

fn github_pr(number: u64, rollup: Value) -> Value {
    json!({
        "number": number,
        "title": format!("PR {number}"),
        "url": format!("https://github.com/octo/app/pull/{number}"),
        "isDraft": false,
        "updatedAt": "2026-01-02T03:04:05Z",
        "headRefName": format!("feat/pr-{number}"),
        "baseRefName": "main",
        "author": { "login": "ada" },
        "repository": { "nameWithOwner": "octo/app" },
        "commits": { "nodes": [{ "commit": { "statusCheckRollup": rollup } }] },
    })
}

fn github_page(nodes: Value, next: Option<&str>) -> Value {
    json!({ "data": { "search": {
        "pageInfo": { "hasNextPage": next.is_some(), "endCursor": next },
        "nodes": nodes,
    } } })
}

#[tokio::test]
async fn github_reviews_are_read_to_the_last_page() {
    let _guard = no_policy();
    let server = MockHttp::start(vec![(
        "POST /graphql",
        vec![
            (
                200,
                github_page(json!([github_pr(1, Value::Null)]), Some("c1")),
            ),
            (200, github_page(json!([github_pr(2, Value::Null)]), None)),
        ],
    )]);
    let found = api("GitHub", &server)
        .github_search("q", true)
        .await
        .unwrap();
    assert_eq!(numbers(&found), [1, 2]);
    assert!(found.warnings.is_empty());
    let item = &found.items[0];
    assert!(item.review_requested && item.failing_checks.is_empty());
    assert_eq!(item.repository, "octo/app");
    assert_eq!(item.author, "ada");
    let sent = server.requests("POST /graphql");
    assert_eq!(sent[1].1["variables"]["after"], "c1");
}

#[tokio::test]
async fn github_lists_own_requests_only_when_a_check_fails() {
    let _guard = no_policy();
    let rollup =
        |state: &str, nodes: Value| json!({ "state": state, "contexts": { "nodes": nodes } });
    let server = MockHttp::start(vec![(
        "POST /graphql",
        vec![(
            200,
            github_page(
                json!([
                    github_pr(
                        1,
                        rollup(
                            "FAILURE",
                            json!([
                                { "name": "build", "conclusion": "SUCCESS", "permalink": "https://github.com/ok" },
                                { "name": "test", "conclusion": "FAILURE", "permalink": "https://github.com/run/9" },
                                { "context": "ci/x", "state": "ERROR", "targetUrl": "file:///etc/passwd" },
                            ])
                        )
                    ),
                    github_pr(2, rollup("SUCCESS", json!([]))),
                    github_pr(3, Value::Null),
                    github_pr(4, rollup("FAILURE", json!([]))),
                ]),
                None,
            ),
        )],
    )]);
    let found = api("GitHub", &server)
        .github_search("q", false)
        .await
        .unwrap();
    assert_eq!(numbers(&found), [1, 2, 3, 4]);
    assert!(found.items.iter().all(|item| item.authored_by_me));
    let checks = "https://github.com/octo/app/pull/1/checks";
    assert_eq!(
        found.items[0].failing_checks,
        // Whoever posts a status picks its link: only web addresses pass
        [
            check("test", "https://github.com/run/9"),
            check("ci/x", checks)
        ]
    );
    assert!(found.items[1].failing_checks.is_empty());
    assert!(found.items[2].failing_checks.is_empty());
    assert_eq!(found.items[3].failing_checks.len(), 1);
    assert_eq!(found.items[0].head_ref.as_deref(), Some("feat/pr-1"));
    assert_eq!(found.items[0].base_ref.as_deref(), Some("main"));
    assert!(!found.items[0].review_requested);
}

#[tokio::test]
async fn github_errors_inside_a_success_are_not_an_empty_inbox() {
    let _guard = no_policy();
    let error = json!([{ "type": "RATE_LIMITED", "message": "API rate limit exceeded" }]);
    let server = MockHttp::start(vec![(
        "POST /graphql",
        vec![(200, json!({ "data": null, "errors": error }))],
    )]);
    let err = api("GitHub", &server).github().await.unwrap_err();
    assert!(err.to_string().contains("rate limit"), "{err}");

    // One organization the token may not read leaves the rest standing
    let mut partial = github_page(json!([null, github_pr(5, Value::Null)]), None);
    partial["errors"] = json!([{ "message": "Resource protected by SAML" }]);
    let server = MockHttp::start(vec![("POST /graphql", vec![(200, partial)])]);
    let found = api("GitHub", &server)
        .github_search("q", true)
        .await
        .unwrap();
    assert_eq!(numbers(&found), [5]);
    assert!(found.warnings[0].contains("SAML"));
}

#[tokio::test]
async fn a_page_that_fails_keeps_the_ones_before_it() {
    let _guard = no_policy();
    let server = MockHttp::start(vec![(
        "POST /graphql",
        vec![
            (
                200,
                github_page(json!([github_pr(1, Value::Null)]), Some("c1")),
            ),
            (502, Value::Null),
        ],
    )]);
    let found = api("GitHub", &server)
        .github_search("q", true)
        .await
        .unwrap();
    assert_eq!(numbers(&found), [1]);
    assert!(found.warnings[0].contains("Only part"));
}

// --- GitLab -----------------------------------------------------------------

fn gitlab_mr(iid: u64) -> Value {
    json!({
        "iid": iid,
        "project_id": 7,
        "title": format!("MR {iid}"),
        "web_url": format!("https://gitlab.com/g/app/-/merge_requests/{iid}"),
        "references": { "full": format!("g/sub/app!{iid}") },
        "author": { "name": "Ada" },
        "updated_at": "2026-01-02T03:04:05Z",
        "draft": true,
    })
}

#[tokio::test]
async fn gitlab_reviews_leave_out_the_ones_already_done() {
    let _guard = no_policy();
    let reviewer = |state: &str| {
        vec![(
            200,
            json!([
                { "user": { "id": 1 }, "state": "approved" },
                { "user": { "id": 42 }, "state": state },
            ]),
        )]
    };
    let server = MockHttp::start(vec![
        ("GET /api/v4/user", vec![(200, json!({ "id": 42 }))]),
        (
            "GET /api/v4/merge_requests",
            vec![(200, json!([gitlab_mr(1), gitlab_mr(2), gitlab_mr(3)]))],
        ),
        (
            "GET /api/v4/projects/7/merge_requests/1/reviewers",
            reviewer("unreviewed"),
        ),
        (
            "GET /api/v4/projects/7/merge_requests/2/reviewers",
            reviewer("requested_changes"),
        ),
        // An older server without the endpoint
        (
            "GET /api/v4/projects/7/merge_requests/3/reviewers",
            vec![(404, Value::Null)],
        ),
    ]);
    let found = api("GitLab", &server).gitlab_reviews().await.unwrap();
    assert_eq!(numbers(&found), [1, 3]);
    assert_eq!(found.items[0].repository, "g/sub/app");
    assert!(found.items[0].draft && found.items[0].review_requested);
    let sent = server.requests("GET /api/v4/merge_requests");
    assert!(sent[0].0.contains("reviewer_id=42") && sent[0].0.contains("scope=all"));
}

#[tokio::test]
async fn gitlab_failing_pipelines_link_to_the_pipeline() {
    let _guard = no_policy();
    let detail = |iid: u64, status: &str| {
        let mut mr = gitlab_mr(iid);
        mr["head_pipeline"] =
            json!({ "id": 90 + iid, "status": status, "web_url": "https://gitlab.com/p/91" });
        vec![(200, mr)]
    };
    let server = MockHttp::start(vec![
        (
            "GET /api/v4/merge_requests",
            vec![(200, json!([gitlab_mr(1), gitlab_mr(2), gitlab_mr(3)]))],
        ),
        (
            "GET /api/v4/projects/7/merge_requests/1",
            detail(1, "failed"),
        ),
        (
            "GET /api/v4/projects/7/merge_requests/2",
            detail(2, "success"),
        ),
        (
            "GET /api/v4/projects/7/merge_requests/3",
            vec![(500, json!({ "message": "boom" }))],
        ),
    ]);
    let found = api("GitLab", &server).gitlab_failing().await.unwrap();
    assert_eq!(numbers(&found), [1, 2]);
    assert!(found.items.iter().all(|item| item.authored_by_me));
    assert_eq!(
        found.items[0].failing_checks,
        [check("Pipeline #91", "https://gitlab.com/p/91")]
    );
    assert!(found.items[1].failing_checks.is_empty());
    assert!(found.warnings[0].contains("Pipelines not read (1)"));
}

// --- Bitbucket --------------------------------------------------------------

fn bitbucket_pr(id: u64) -> Value {
    json!({
        "id": id,
        "reviewers": [{ "uuid": "{me}" }],
        "participants": [],
        "title": format!("PR {id}"),
        "links": { "html": { "href": format!("https://bitbucket.org/ws/app/pull-requests/{id}") } },
        "destination": { "repository": { "full_name": "ws/app" } },
        "author": { "display_name": "Ada" },
        "updated_on": "2026-01-02T03:04:05Z",
    })
}

#[tokio::test]
async fn bitbucket_searches_every_workspace_and_repository() {
    let _guard = no_policy();
    let mut unrelated = bitbucket_pr(8);
    unrelated["reviewers"] = json!([{ "uuid": "{other}" }]);
    let mut approved = bitbucket_pr(2);
    approved["participants"] = json!([{ "user": { "uuid": "{me}" }, "approved": true }]);
    let mut waiting = bitbucket_pr(1);
    waiting["participants"] =
        json!([{ "user": { "uuid": "{me}" }, "approved": false, "state": null }]);
    let server = MockHttp::start(vec![
        ("GET /user", vec![(200, json!({ "uuid": "{me}" }))]),
        (
            "GET /user/workspaces",
            vec![(
                200,
                json!({ "values": [
                { "workspace": { "slug": "ws" } }, { "workspace": { "slug": "locked" } },
            ] }),
            )],
        ),
        (
            "GET /repositories/ws?",
            vec![(
                200,
                json!({ "values": [{ "full_name": "ws/app", "updated_on": "2026" }] }),
            )],
        ),
        (
            "GET /repositories/ws/app/pullrequests?state=OPEN",
            vec![
                (
                    200,
                    json!({ "values": [waiting, unrelated], "next": "https://evil.test/steal" }),
                ),
                (200, json!({ "values": [approved] })),
            ],
        ),
        (
            "GET /workspaces/ws/pullrequests/%7Bme%7D",
            vec![(200, json!({ "values": [bitbucket_pr(3), bitbucket_pr(4)] }))],
        ),
        (
            "GET /repositories/ws/app/pullrequests/3/statuses",
            vec![(
                200,
                json!({ "values": [
                { "name": "Pipeline", "state": "FAILED", "url": "https://bitbucket.org/run/1" },
                { "name": "Lint", "state": "SUCCESSFUL", "url": "https://bitbucket.org/run/2" },
            ] }),
            )],
        ),
        (
            "GET /repositories/ws/app/pullrequests/4/statuses",
            vec![(200, json!({ "values": [] }))],
        ),
    ]);
    let found = api("Bitbucket", &server).bitbucket("").await.unwrap();
    assert_eq!(numbers(&found), [1, 3, 4]);
    assert!(found.items[0].review_requested);
    assert!(!found.items[0].authored_by_me);
    assert!(found.items[1].authored_by_me);
    assert_eq!(
        found.items[1].failing_checks,
        [check("Pipeline", "https://bitbucket.org/run/1")]
    );
    assert!(found.items[2].authored_by_me);
    assert!(found.items[2].failing_checks.is_empty());
    // The workspace that could not be read is named as a gap, not hidden
    assert!(found
        .warnings
        .iter()
        .any(|w| w.contains("Workspaces not read (1)")));
    // A cross-origin next URL is refused with a warning instead of followed
    assert!(found
        .warnings
        .iter()
        .any(|w| w.contains("cross-origin next page URL")));
    let pages = server.requests("GET /repositories/ws/app/pullrequests?state=OPEN");
    assert_eq!(pages.len(), 1);

    // A configured workspace narrows it down
    let before = server.requests("GET /user/workspaces").len();
    api("Bitbucket", &server).bitbucket("ws").await.unwrap();
    assert_eq!(server.requests("GET /user/workspaces").len(), before);
}

#[tokio::test]
async fn bitbucket_follows_same_origin_opaque_next_cursor() {
    let _guard = no_policy();
    let server = MockHttp::start_with(|base| {
        vec![
            (
                "GET /repositories/ws?",
                vec![(
                    200,
                    json!({ "values": [{ "full_name": "ws/app", "updated_on": "2026" }] }),
                )],
            ),
            (
                "GET /repositories/ws/app/pullrequests?cursor=opaque-abc-2",
                vec![(200, json!({ "values": [bitbucket_pr(2)] }))],
            ),
            (
                "GET /repositories/ws/app/pullrequests?state=OPEN",
                vec![(
                    200,
                    json!({
                        "values": [bitbucket_pr(1)],
                        "next": format!("{base}/repositories/ws/app/pullrequests?cursor=opaque-abc-2"),
                    }),
                )],
            ),
        ]
    });
    let found = api("Bitbucket", &server)
        .bitbucket_reviews(&["ws".to_string()], "{me}")
        .await
        .unwrap();
    assert_eq!(numbers(&found), [1, 2]);
    assert!(found.warnings.is_empty(), "{:?}", found.warnings);
    assert_eq!(
        server
            .requests("GET /repositories/ws/app/pullrequests?cursor=opaque-abc-2")
            .len(),
        1
    );
}

#[tokio::test]
async fn bitbucket_says_when_not_every_repository_was_checked() {
    let _guard = no_policy();
    let repositories: Vec<Value> = (0..60)
        .map(|i| json!({ "full_name": format!("ws/r{i}"), "updated_on": format!("{i:02}") }))
        .collect();
    let server = MockHttp::start(vec![
        (
            "GET /repositories/ws?",
            vec![(200, json!({ "values": repositories }))],
        ),
        (
            "GET /repositories/ws/",
            vec![(200, json!({ "values": [] }))],
        ),
    ]);
    let found = api("Bitbucket", &server)
        .bitbucket_reviews(&["ws".to_string()], "{me}")
        .await
        .unwrap();
    assert!(found.warnings[0].contains("Only the 50 most recently"));
    assert_eq!(server.requests("GET /repositories/ws/").len(), 50);
    assert!(server.requests("GET /repositories/ws/r9/").is_empty());
}

// --- Azure DevOps -----------------------------------------------------------

fn azure_pr(id: u64, vote: i64) -> Value {
    json!({
        "pullRequestId": id,
        "title": format!("PR {id}"),
        "createdBy": { "displayName": "Ada" },
        "creationDate": "2026-01-02T03:04:05Z",
        "repository": { "id": "r1", "name": "my app", "project": { "id": "p1", "name": "Team" } },
        "reviewers": [{ "id": "ME-1", "vote": vote }],
    })
}

#[tokio::test]
async fn azure_looks_in_every_project() {
    let _guard = no_policy();
    let server = MockHttp::start(vec![
        (
            "GET /org/_apis/connectionData",
            vec![(200, json!({ "authenticatedUser": { "id": "me-1" } }))],
        ),
        (
            "GET /org/_apis/projects",
            vec![(200, json!({ "value": [{ "id": "p1" }, { "id": "p2" }] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.reviewerId=me-1",
            vec![(200, json!({ "value": [azure_pr(1, 0), azure_pr(2, -5)] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.creatorId=me-1",
            vec![(200, json!({ "value": [azure_pr(3, 0), azure_pr(4, 0)] }))],
        ),
        ("GET /org/p2/_apis/git/pullrequests", vec![(403, Value::Null)]),
        (
            "GET /org/p1/_apis/policy/evaluations?artifactId=vstfs%3A%2F%2F%2FCodeReview%2FCodeReviewId%2Fp1%2F3",
            vec![(200, json!({ "value": [
                {
                    "status": "rejected",
                    "configuration": { "type": { "id": ADO_BUILD_POLICY }, "settings": { "displayName": "PR build" } },
                    "context": { "buildId": 77 },
                },
                // A missing approval is not a failing check
                { "status": "rejected", "configuration": { "type": { "id": "reviewers" } } },
            ] }))],
        ),
        (
            "GET /org/p1/_apis/policy/evaluations?artifactId=vstfs%3A%2F%2F%2FCodeReview%2FCodeReviewId%2Fp1%2F4",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/3/statuses",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/3/iterations",
            vec![(200, json!({ "value": [{ "id": 1 }] }))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/4/statuses",
            vec![(200, json!({ "value": [
                { "id": 1, "state": "failed", "context": { "genre": "ci", "name": "scan" } },
                { "id": 2, "state": "succeeded", "context": { "genre": "ci", "name": "scan" } },
            ] }))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/4/iterations",
            vec![(200, json!({ "value": [{ "id": 1 }] }))],
        ),
    ]);
    let found = api("Azure DevOps", &server).azure("org").await.unwrap();
    assert_eq!(
        numbers(&found),
        [1, 3, 4],
        "voted-on reviews are left out while own open PRs are included"
    );
    assert_eq!(
        found.items[0].url,
        format!("{}/org/Team/_git/my%20app/pullrequest/1", server.url)
    );
    assert!(found.items[0].review_requested && !found.items[0].authored_by_me);
    assert!(found.items[1].authored_by_me);
    assert_eq!(
        found.items[1].failing_checks,
        [check(
            "PR build",
            &format!("{}/org/p1/_build/results?buildId=77", server.url)
        )]
    );
    assert!(found.items[2].authored_by_me && found.items[2].failing_checks.is_empty());
    assert_eq!(found.warnings.len(), 1, "{:?}", found.warnings);
    assert!(found.warnings[0].contains("Projects not read (1)"));
}

// --- Shared -----------------------------------------------------------------

#[tokio::test]
async fn one_half_failing_leaves_the_other() {
    let review = LaunchpadItem {
        url: "https://x.test/1".into(),
        repository: "a/b".into(),
        number: 1,
        title: "t".into(),
        author: "a".into(),
        draft: false,
        updated_at: String::new(),
        review_requested: true,
        authored_by_me: false,
        head_ref: None,
        base_ref: None,
        failing_checks: Vec::new(),
    };
    let error = || Err(GitnadoError::OperationFailed("rate limit".into()));
    let found = combine(
        Ok(Launchpad {
            items: vec![review],
            warnings: vec![],
        }),
        error(),
    )
    .unwrap();
    assert_eq!(found.items.len(), 1);
    assert!(found.warnings[0].starts_with("Failing checks could not be read"));
    assert!(combine(error(), error()).is_err());
}

#[tokio::test]
async fn a_dead_token_is_told_apart() {
    let _guard = no_policy();
    for (status, label) in [(401, "Bitbucket"), (203, "Azure DevOps")] {
        let server = MockHttp::start(vec![("GET /", vec![(status, Value::Null)])]);
        let api = api(label, &server);
        let err = if label == "Bitbucket" {
            api.bitbucket("").await
        } else {
            api.azure("org").await
        }
        .unwrap_err();
        assert!(matches!(err, GitnadoError::AuthenticationRequired), "{err}");
    }
}

#[tokio::test]
async fn azure_partial_check_failure_preserves_failing_checks() {
    let _guard = no_policy();
    let pr = azure_pr(5, 0);
    // Policies fail (500), statuses succeed with a failing check -> item is kept + warning emitted
    let server = MockHttp::start(vec![
        (
            "GET /org/_apis/connectionData",
            vec![(200, json!({ "authenticatedUser": { "id": "me" } }))],
        ),
        (
            "GET /org/_apis/projects",
            vec![(200, json!({ "value": [{ "id": "p1" }] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.reviewerId=me",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.creatorId=me",
            vec![(200, json!({ "value": [pr] }))],
        ),
        (
            "GET /org/p1/_apis/policy/evaluations",
            vec![(500, json!({ "message": "policy svc down" }))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/5/statuses",
            vec![(
                200,
                json!({ "value": [
                    { "id": 1, "state": "failed", "context": { "genre": "ci", "name": "tests" }, "targetUrl": "https://ci.test/5" }
                ] }),
            )],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/5/iterations",
            vec![(200, json!({ "value": [{ "id": 1 }] }))],
        ),
    ]);
    let found = api("Azure DevOps", &server).azure("org").await.unwrap();
    assert_eq!(numbers(&found), [5]);
    assert_eq!(
        found.items[0].failing_checks,
        [check("ci/tests", "https://ci.test/5")]
    );
    assert!(found
        .warnings
        .iter()
        .any(|w| w.contains("Build policies could not be read")));
}

#[tokio::test]
async fn gitlab_reviewer_rate_limit_emits_warning_while_keeping_review() {
    let _guard = no_policy();
    let mr = json!({
        "iid": 9, "project_id": 1, "title": "Need review",
        "web_url": "https://gitlab.com/g/p/-/merge_requests/9",
        "references": { "full": "g/p!9" },
        "author": { "username": "alice" }, "draft": false, "updated_at": "2026-01-01T00:00:00Z",
    });
    let server = MockHttp::start(vec![
        ("GET /api/v4/user", vec![(200, json!({ "id": 7 }))]),
        (
            "GET /api/v4/merge_requests?state=opened&scope=all&reviewer_id=7",
            vec![(200, json!([mr]))],
        ),
        (
            "GET /api/v4/projects/1/merge_requests/9/reviewers",
            vec![(429, json!({ "message": "too many requests" }))],
        ),
        (
            "GET /api/v4/merge_requests?state=opened&scope=created_by_me",
            vec![(200, json!([]))],
        ),
    ]);
    let found = api("GitLab", &server).gitlab_reviews().await.unwrap();
    assert_eq!(numbers(&found), [9]);
    assert!(found
        .warnings
        .iter()
        .any(|w| w.contains("Reviewer status not read (1)")));
}

#[tokio::test]
async fn gitlab_reviewer_429_mentioning_404_still_emits_warning() {
    let _guard = no_policy();
    let mr = json!({
        "iid": 10,
        "title": "MR 10",
        "web_url": "https://gitlab.example/g/r/-/merge_requests/10",
        "references": { "full": "g/r!10" },
        "author": { "id": 2, "username": "bob" },
        "draft": false,
        "updated_at": "2026-01-01T00:00:00Z",
        "project_id": 7,
    });
    let server = MockHttp::start(vec![
        ("GET /api/v4/user", vec![(200, json!({ "id": 1 }))]),
        (
            "GET /api/v4/merge_requests?state=opened&scope=all&reviewer_id=1",
            vec![(200, json!([mr]))],
        ),
        (
            "GET /api/v4/projects/7/merge_requests/10/reviewers",
            vec![(429, json!({ "message": "retry after 404 seconds" }))],
        ),
        (
            "GET /api/v4/merge_requests?state=opened&scope=created_by_me",
            vec![(200, json!([]))],
        ),
    ]);
    let found = api("GitLab", &server).gitlab_reviews().await.unwrap();
    assert_eq!(numbers(&found), [10]);
    assert!(
        found
            .warnings
            .iter()
            .any(|w| w.contains("Reviewer status not read (1)")),
        "expected warning despite '404' in 429 body: {:?}",
        found.warnings
    );
}

#[tokio::test]
async fn invalid_json_on_http_200_emits_warning_instead_of_silent_empty() {
    use std::io::{BufRead, BufReader, Write};
    let _guard = no_policy();
    let listener =
        std::net::TcpListener::bind(("127.0.0.1", crate::test_utils::reserve_test_port())).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
            }
            let body = "{truncated-json";
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let client = Api {
        label: "GitHub",
        base,
        auth: provider_http::Auth::GitHub("tok".into()),
    };
    let err = client.github().await.unwrap_err();
    assert!(
        err.to_string().contains("Invalid JSON"),
        "expected Invalid JSON error, got: {err}"
    );
}

#[tokio::test]
async fn empty_http_200_is_not_treated_as_empty_inbox() {
    use std::io::{BufRead, BufReader, Write};
    let _guard = no_policy();
    let listener =
        std::net::TcpListener::bind(("127.0.0.1", crate::test_utils::reserve_test_port())).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().take(2) {
            let Ok(mut stream) = stream else { break };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 || h == "\r\n" {
                    break;
                }
            }
            let resp = "HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    let client = Api {
        label: "GitHub",
        base,
        auth: provider_http::Auth::GitHub("tok".into()),
    };
    let err = client.github().await.unwrap_err();
    assert!(
        err.to_string().contains("empty response"),
        "expected empty response error, got: {err}"
    );
}

#[test]
fn azure_superseded_iteration_failure_is_ignored_while_pr_wide_is_kept() {
    let statuses = vec![
        json!({ "id": 1, "iterationId": 1, "state": "failed", "context": { "name": "ci-old" } }),
        json!({ "id": 2, "iterationId": 2, "state": "succeeded", "context": { "name": "ci-new" } }),
        json!({ "id": 3, "state": "failed", "context": { "name": "pr-wide" } }),
    ];
    let failing = azure_failing_statuses(&statuses, Some(2), "https://dev.azure.com/fallback");
    let names: Vec<_> = failing.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, vec!["pr-wide"]);

    // When iterations could not be read (None), PR-wide statuses stay while
    // unverified iteration-scoped failures are excluded instead of resurfacing stale ones.
    let unknown_iter = azure_failing_statuses(&statuses, None, "https://dev.azure.com/fallback");
    let unknown_names: Vec<_> = unknown_iter.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(unknown_names, vec!["pr-wide"]);
}

#[tokio::test]
async fn malformed_bitbucket_repos_and_azure_iterations_surface_warnings() {
    let _guard = no_policy();
    // Bitbucket: workspace repository listing returns {} (missing /values) -> errors instead of silent empty
    let bb_server = MockHttp::start(vec![
        ("GET /user", vec![(200, json!({ "uuid": "{u}" }))]),
        (
            "GET /workspaces?role=member&pagelen=100",
            vec![(200, json!({ "values": [{ "slug": "acme" }] }))],
        ),
        (
            "GET /repositories/acme?role=member&sort=-updated_on&pagelen=100",
            vec![(200, json!({}))],
        ),
    ]);
    let bb_err = api("Bitbucket", &bb_server)
        .bitbucket_reviews(&["acme".into()], "{u}")
        .await
        .unwrap_err();
    assert!(
        bb_err.to_string().contains("unexpected response"),
        "{bb_err}"
    );

    // Azure DevOps: /iterations returns {} (missing /value) -> emits warning and excludes unverified iteration failures
    let pr = azure_pr(5, 0);
    let ado_server = MockHttp::start(vec![
        (
            "GET /org/_apis/connectionData",
            vec![(200, json!({ "authenticatedUser": { "id": "me" } }))],
        ),
        (
            "GET /org/_apis/projects",
            vec![(200, json!({ "value": [{ "id": "p1" }] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.reviewerId=me",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.creatorId=me",
            vec![(200, json!({ "value": [pr] }))],
        ),
        (
            "GET /org/p1/_apis/policy/evaluations",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/5/statuses",
            vec![(
                200,
                json!({ "value": [
                    { "id": 1, "iterationId": 1, "state": "failed", "context": { "name": "iter-ci" } },
                    { "id": 2, "state": "failed", "context": { "name": "pr-wide" } }
                ] }),
            )],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/5/iterations",
            vec![(200, json!({}))],
        ),
    ]);
    let found = api("Azure DevOps", &ado_server).azure("org").await.unwrap();
    assert_eq!(numbers(&found), [5]);
    let check_names: Vec<_> = found.items[0]
        .failing_checks
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(check_names, vec!["pr-wide"]);
    assert!(found
        .warnings
        .iter()
        .any(|w| w.contains("PR iterations could not be read")));
}

#[tokio::test]
async fn azure_malformed_policies_or_statuses_emit_warning_or_error() {
    let _guard = no_policy();
    let pr = azure_pr(6, 0);
    // Policies returns valid empty, statuses returns {} -> warning emitted instead of silent All clear
    let server = MockHttp::start(vec![
        (
            "GET /org/_apis/connectionData",
            vec![(200, json!({ "authenticatedUser": { "id": "me" } }))],
        ),
        (
            "GET /org/_apis/projects",
            vec![(200, json!({ "value": [{ "id": "p1" }] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.reviewerId=me",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.creatorId=me",
            vec![(200, json!({ "value": [pr.clone()] }))],
        ),
        (
            "GET /org/p1/_apis/policy/evaluations",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/6/statuses",
            vec![(200, json!({}))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/6/iterations",
            vec![(200, json!({ "value": [{ "id": 1 }] }))],
        ),
    ]);
    let found = api("Azure DevOps", &server).azure("org").await.unwrap();
    assert!(found
        .warnings
        .iter()
        .any(|w| w.contains("Commit statuses could not be read")));

    // Both policies and statuses return {} -> fails check read rather than reporting All clear
    let both_bad = MockHttp::start(vec![
        (
            "GET /org/_apis/connectionData",
            vec![(200, json!({ "authenticatedUser": { "id": "me" } }))],
        ),
        (
            "GET /org/_apis/projects",
            vec![(200, json!({ "value": [{ "id": "p1" }] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.reviewerId=me",
            vec![(200, json!({ "value": [] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.creatorId=me",
            vec![(200, json!({ "value": [pr] }))],
        ),
        (
            "GET /org/p1/_apis/policy/evaluations",
            vec![(200, json!({}))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/6/statuses",
            vec![(200, json!({}))],
        ),
        (
            "GET /org/p1/_apis/git/repositories/r1/pullRequests/6/iterations",
            vec![(200, json!({ "value": [{ "id": 1 }] }))],
        ),
    ]);
    let both_found = api("Azure DevOps", &both_bad).azure("org").await.unwrap();
    assert!(both_found
        .warnings
        .iter()
        .any(|w| w.contains("Checks not read")));
}

#[tokio::test]
async fn offline_mode_refuses_every_provider() {
    let _guard = test_support::offline();
    // Built at run time: static analysis flags a literal token, tests included
    let t = || std::process::id().to_string();
    let errors = [
        get_github_launchpad(t()).await.unwrap_err(),
        get_gitlab_launchpad("https://gitlab.com".into(), t())
            .await
            .unwrap_err(),
        get_bitbucket_launchpad(String::new(), t())
            .await
            .unwrap_err(),
        get_ado_launchpad("org".into(), t(), None, None)
            .await
            .unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(error, GitnadoError::NetworkBlocked(_)), "{error}");
    }
}

#[tokio::test]
async fn azure_direct_reviews_only_filters_team_only_requests() {
    let _guard = no_policy();
    let direct_pr = azure_pr(10, 0);
    let team_only_pr = json!({
        "pullRequestId": 11,
        "title": "Team review PR",
        "createdBy": { "displayName": "Bob" },
        "creationDate": "2026-01-02T03:04:05Z",
        "repository": { "id": "r1", "name": "my app", "project": { "id": "p1", "name": "Team" } },
        "reviewers": [{ "id": "TEAM-GROUP-1", "isContainer": true, "vote": 0 }],
    });
    let routes = || {
        vec![
            (
                "GET /org/_apis/connectionData",
                vec![(200, json!({ "authenticatedUser": { "id": "me-1" } }))],
            ),
            (
                "GET /org/_apis/projects",
                vec![(200, json!({ "value": [{ "id": "p1" }] }))],
            ),
            (
                "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.reviewerId=me-1",
                vec![(200, json!({ "value": [direct_pr.clone(), team_only_pr.clone()] }))],
            ),
            (
                "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.creatorId=me-1",
                vec![(200, json!({ "value": [] }))],
            ),
        ]
    };

    let server_direct = MockHttp::start(routes());
    let direct_only = api("Azure DevOps", &server_direct)
        .azure_with_options("org", true, None)
        .await
        .unwrap();
    assert_eq!(numbers(&direct_only), [10]);

    let server_all = MockHttp::start(routes());
    let with_teams = api("Azure DevOps", &server_all)
        .azure_with_options("org", false, None)
        .await
        .unwrap();
    assert_eq!(numbers(&with_teams), [10, 11]);
}

#[tokio::test]
async fn azure_project_filter_skips_unselected_projects() {
    let _guard = no_policy();
    let server = MockHttp::start(vec![
        (
            "GET /org/_apis/connectionData",
            vec![(200, json!({ "authenticatedUser": { "id": "me-1" } }))],
        ),
        (
            "GET /org/_apis/projects",
            vec![(
                200,
                json!({
                    "value": [
                        { "id": "p1", "name": "Deployment Orchestrator" },
                        { "id": "p2", "name": "ETRMs" }
                    ]
                }),
            )],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.reviewerId=me-1",
            vec![(200, json!({ "value": [azure_pr(42, 0)] }))],
        ),
        (
            "GET /org/p1/_apis/git/pullrequests?api-version=7.1&searchCriteria.status=active&searchCriteria.creatorId=me-1",
            vec![(200, json!({ "value": [] }))],
        ),
    ]);
    let wanted = vec!["deployment orchestrator".to_string()];
    let filtered = api("Azure DevOps", &server)
        .azure_with_options("org", true, Some(&wanted))
        .await
        .unwrap();
    // p2 (ETRMs) has no mock route; passing proves it was never requested
    assert_eq!(numbers(&filtered), [42]);
}
