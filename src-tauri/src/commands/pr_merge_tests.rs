use super::*;
use crate::services::security::test_support::{self, no_policy};
use crate::test_utils::MockHttp;

fn expected() -> ExpectedPullRequest {
    ExpectedPullRequest {
        head_sha: "head1".into(),
        base_sha: Some("base1".into()),
        source_branch: "feat-a".into(),
        target_branch: "main".into(),
    }
}

fn host(repo: Repo, server: &MockHttp) -> Host {
    Host {
        repo,
        base: server.url.clone(),
        auth: Auth::Header("Bearer t".into()),
        poll_delay: Duration::from_millis(1),
    }
}

fn github(server: &MockHttp) -> Host {
    let repo = Repo::GitHub {
        owner: "octo".into(),
        repo: "app".into(),
    };
    host(repo, server)
}

fn gitlab(server: &MockHttp) -> Host {
    let mut h = host(
        Repo::GitLab {
            project: "group/app".into(),
        },
        server,
    );
    h.auth = Auth::GitLab("t".into());
    h
}

fn bitbucket(server: &MockHttp) -> Host {
    let repo = Repo::Bitbucket {
        workspace: "ws".into(),
        slug: "app".into(),
    };
    host(repo, server)
}

fn azure(server: &MockHttp) -> Host {
    let repo = Repo::Azure {
        organization: "org".into(),
        project: "proj".into(),
        repository: "app".into(),
    };
    host(repo, server)
}

/// `base` with the fields of `change` replaced.
fn with(mut base: Value, change: Value) -> Value {
    for (key, value) in change.as_object().unwrap() {
        base[key] = value.clone();
    }
    base
}

fn github_pr(change: Value) -> Value {
    with(
        json!({
            "number": 7, "title": "Add A", "state": "open", "merged": false, "draft": false,
            "html_url": "https://github.com/octo/app/pull/7",
            "head": { "ref": "feat-a", "sha": "head1" }, "base": { "ref": "main", "sha": "b" },
            "mergeable": true, "mergeable_state": "clean",
        }),
        change,
    )
}

fn gitlab_mr(change: Value) -> Value {
    with(
        json!({
            "iid": 7, "title": "Add A", "state": "opened", "sha": "head1",
            "web_url": "https://gitlab.com/group/app/-/merge_requests/7",
            "source_branch": "feat-a", "target_branch": "main", "squash": false,
            "detailed_merge_status": "mergeable", "user": { "can_merge": true },
        }),
        change,
    )
}

fn bitbucket_pr(change: Value) -> Value {
    with(
        json!({
            "id": 7, "title": "Add A", "state": "OPEN",
            "links": { "html": { "href": "https://bitbucket.org/ws/app/pull-requests/7" } },
            "source": { "branch": { "name": "feat-a" }, "commit": { "hash": "head1" } },
            "destination": { "branch": {
                "name": "main",
                "merge_strategies": ["merge_commit", "squash"],
                "default_merge_strategy": "squash",
            } },
        }),
        change,
    )
}

fn azure_pr(change: Value) -> Value {
    with(
        json!({
            "pullRequestId": 7, "title": "Add A", "status": "active", "isDraft": false,
            "sourceRefName": "refs/heads/feat-a", "targetRefName": "refs/heads/main",
            "mergeStatus": "succeeded", "lastMergeSourceCommit": { "commitId": "head1" },
            "repository": { "project": { "id": "pid" } },
        }),
        change,
    )
}

fn ids(info: &PullRequestMergeInfo) -> Vec<&str> {
    info.methods.iter().map(|m| m.id.as_str()).collect()
}

const GH_PR: &str = "GET /repos/octo/app/pulls/7";
const GH_REPO: &str = "GET /repos/octo/app";
const GH_BASE_REF: &str = "GET /repos/octo/app/git/ref/heads/";
const GH_MERGE: &str = "PUT /repos/octo/app/pulls/7/merge";
const GL_MR: &str = "GET /api/v4/projects/group%2Fapp/merge_requests/7";
const GL_PROJECT: &str = "GET /api/v4/projects/group%2Fapp";
const GL_BASE_BRANCH: &str = "GET /api/v4/projects/group%2Fapp/repository/branches/";
const GL_MERGE: &str = "PUT /api/v4/projects/group%2Fapp/merge_requests/7/merge";
const BB_PR: &str = "GET /repositories/ws/app/pullrequests/7";
const BB_STATUSES: &str = "GET /repositories/ws/app/pullrequests/7/statuses";
const BB_MERGE: &str = "POST /repositories/ws/app/pullrequests/7/merge";
const ADO_PR: &str = "GET /org/proj/_apis/git/repositories/app/pullrequests/7";
const ADO_POLICY: &str = "GET /org/proj/_apis/policy/evaluations";
const ADO_MERGE: &str = "PATCH /org/proj/_apis/git/repositories/app/pullrequests/7";

#[tokio::test]
async fn github_info_names_the_methods_and_what_blocks_the_merge() {
    let _guard = no_policy();
    let server = MockHttp::start(vec![
        (
            GH_PR,
            vec![(200, github_pr(json!({ "mergeable_state": "blocked" })))],
        ),
        (
            GH_REPO,
            vec![(
                200,
                json!({ "allow_merge_commit": false, "permissions": { "push": false } }),
            )],
        ),
        (
            GH_BASE_REF,
            vec![(200, json!({ "object": { "sha": "base1" } }))],
        ),
        (
            "GET /repos/octo/app/commits/head1/check-runs",
            vec![(
                200,
                json!({ "check_runs": [
                    { "name": "lint", "status": "completed", "conclusion": "success" },
                    { "name": "unit", "status": "completed", "conclusion": "failure" },
                    { "name": "e2e", "status": "in_progress", "conclusion": null },
                ] }),
            )],
        ),
        (
            "GET /repos/octo/app/commits/head1/status",
            vec![(
                200,
                json!({ "statuses": [{ "context": "legacy", "state": "error" }] }),
            )],
        ),
    ]);
    let info = github(&server).info(7).await.unwrap();
    assert_eq!(
        (info.source_branch.as_str(), info.target_branch.as_str()),
        ("feat-a", "main")
    );
    assert_eq!(ids(&info), ["squash", "rebase"]);
    assert_eq!(info.blockers.len(), 2, "{:?}", info.blockers);
    assert!(info.blockers[0].contains("permission"));
    assert!(info.blockers[1].contains("branch rules"));
    assert_eq!(
        info.warnings,
        ["Failing checks: unit, legacy", "Checks still running: e2e"]
    );
}

#[tokio::test]
async fn github_waits_for_mergeability_and_says_so_when_it_never_comes() {
    let _guard = no_policy();
    let unknown = github_pr(json!({ "mergeable": null, "mergeable_state": "unknown" }));
    let server = MockHttp::start(vec![
        (
            GH_PR,
            vec![(200, unknown.clone()), (200, github_pr(json!({})))],
        ),
        (GH_REPO, vec![(200, json!({}))]),
        (
            GH_BASE_REF,
            vec![(200, json!({ "object": { "sha": "base1" } }))],
        ),
    ]);
    assert!(github(&server).info(7).await.unwrap().blockers.is_empty());

    let server = MockHttp::start(vec![
        (GH_PR, vec![(200, unknown)]),
        (GH_REPO, vec![(200, json!({}))]),
        (
            GH_BASE_REF,
            vec![(200, json!({ "object": { "sha": "base1" } }))],
        ),
    ]);
    let info = github(&server).info(7).await.unwrap();
    assert!(
        info.blockers[0].contains("still working out"),
        "{:?}",
        info.blockers
    );
}

#[tokio::test]
async fn github_merges_the_confirmed_head_with_the_chosen_method() {
    let _guard = no_policy();
    let server = MockHttp::start(vec![
        (GH_PR, vec![(200, github_pr(json!({})))]),
        (GH_REPO, vec![(200, json!({}))]),
        (
            GH_BASE_REF,
            vec![(200, json!({ "object": { "sha": "base1" } }))],
        ),
        (GH_MERGE, vec![(200, json!({ "sha": "m", "merged": true }))]),
    ]);
    let result = github(&server)
        .merge(7, &expected(), "squash")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Merged);
    let sent = server.requests(GH_MERGE);
    assert_eq!(sent.len(), 1);
    assert_eq!(
        sent[0].1,
        json!({ "sha": "head1", "merge_method": "squash" })
    );
}

#[tokio::test]
async fn a_request_that_changed_since_it_was_confirmed_is_not_merged() {
    let _guard = no_policy();
    for (change, words) in [
        (
            json!({ "head": { "ref": "feat-a", "sha": "head2" } }),
            "New commits",
        ),
        (
            json!({ "base": { "ref": "release", "sha": "b" } }),
            "into release",
        ),
    ] {
        let server = MockHttp::start(vec![
            (GH_PR, vec![(200, github_pr(change))]),
            (GH_REPO, vec![(200, json!({}))]),
            (
                GH_BASE_REF,
                vec![(200, json!({ "object": { "sha": "base1" } }))],
            ),
        ]);
        let result = github(&server)
            .merge(7, &expected(), "merge")
            .await
            .unwrap();
        assert_eq!(result.status, MergeStatus::Stale);
        assert!(result.messages[0].contains(words), "{:?}", result.messages);
        assert!(server.requests("PUT").is_empty(), "nothing may be sent");
    }
}

#[tokio::test]
async fn blocked_closed_and_disallowed_merges_are_never_sent() {
    let _guard = no_policy();
    let repo = json!({ "allow_rebase_merge": false });
    for (change, method, words) in [
        (
            json!({ "mergeable": false, "mergeable_state": "dirty" }),
            "merge",
            "conflicts",
        ),
        (json!({ "draft": true }), "merge", "draft"),
        (json!({ "state": "closed" }), "merge", "closed"),
        (json!({}), "rebase", "no longer allows"),
    ] {
        let server = MockHttp::start(vec![
            (GH_PR, vec![(200, github_pr(change))]),
            (GH_REPO, vec![(200, repo.clone())]),
            (
                GH_BASE_REF,
                vec![(200, json!({ "object": { "sha": "base1" } }))],
            ),
        ]);
        let result = github(&server).merge(7, &expected(), method).await.unwrap();
        assert_eq!(result.status, MergeStatus::Blocked);
        assert!(result.messages[0].contains(words), "{:?}", result.messages);
        assert!(server.requests("PUT").is_empty(), "nothing may be sent");
    }
}

#[tokio::test]
async fn an_already_merged_request_is_reported_and_not_merged_again() {
    let _guard = no_policy();
    let merged = github_pr(json!({ "state": "closed", "merged": true }));
    let server = MockHttp::start(vec![(GH_PR, vec![(200, merged)])]);
    let result = github(&server)
        .merge(7, &expected(), "merge")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::AlreadyMerged);
    assert!(server.requests("PUT").is_empty());
}

#[tokio::test]
async fn a_lost_answer_is_looked_up_instead_of_guessed() {
    let _guard = no_policy();
    let merged = github_pr(json!({ "state": "closed", "merged": true }));
    let server = MockHttp::start(vec![
        (GH_PR, vec![(200, github_pr(json!({}))), (200, merged)]),
        (GH_REPO, vec![(200, json!({}))]),
        (
            GH_BASE_REF,
            vec![(200, json!({ "object": { "sha": "base1" } }))],
        ),
        (GH_MERGE, vec![(0, Value::Null)]),
    ]);
    let result = github(&server)
        .merge(7, &expected(), "merge")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Merged);

    let server = MockHttp::start(vec![
        (GH_PR, vec![(200, github_pr(json!({})))]),
        (GH_REPO, vec![(200, json!({}))]),
        (
            GH_BASE_REF,
            vec![(200, json!({ "object": { "sha": "base1" } }))],
        ),
        (GH_MERGE, vec![(502, Value::Null)]),
    ]);
    let result = github(&server)
        .merge(7, &expected(), "merge")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Unconfirmed);
    assert_eq!(
        server.requests(GH_MERGE).len(),
        1,
        "the merge itself is not repeated"
    );
}

#[tokio::test]
async fn a_refusal_from_the_provider_keeps_its_own_words() {
    let _guard = no_policy();
    for (code, status, message) in [
        (
            405,
            MergeStatus::Blocked,
            "Required status check \"ci\" is expected.",
        ),
        (409, MergeStatus::Stale, "Head branch was modified."),
    ] {
        let server = MockHttp::start(vec![
            (GH_PR, vec![(200, github_pr(json!({})))]),
            (GH_REPO, vec![(200, json!({}))]),
            (
                GH_BASE_REF,
                vec![(200, json!({ "object": { "sha": "base1" } }))],
            ),
            (GH_MERGE, vec![(code, json!({ "message": message }))]),
        ]);
        let result = github(&server)
            .merge(7, &expected(), "merge")
            .await
            .unwrap();
        assert_eq!(result.status, status);
        assert_eq!(result.messages, [message]);
    }
}

#[tokio::test]
async fn gitlab_follows_the_project_and_sends_the_head() {
    let _guard = no_policy();
    let project = json!({ "merge_method": "ff", "squash_option": "default_on" });
    let server = MockHttp::start(vec![
        (GL_MR, vec![(200, gitlab_mr(json!({ "squash": true })))]),
        (GL_PROJECT, vec![(200, project)]),
        (
            GL_BASE_BRANCH,
            vec![(200, json!({ "commit": { "id": "base1" } }))],
        ),
        (GL_MERGE, vec![(200, json!({ "state": "merged" }))]),
    ]);
    let info = gitlab(&server).info(7).await.unwrap();
    assert_eq!(ids(&info), ["squash", "merge"]);
    assert_eq!(info.methods[1].label, "Fast-forward");
    let result = gitlab(&server)
        .merge(7, &expected(), "squash")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Merged);
    assert_eq!(
        server.requests(GL_MERGE)[0].1,
        json!({ "sha": "head1", "squash": true, "should_remove_source_branch": false })
    );
}

#[tokio::test]
async fn gitlab_reports_missing_approvals_permissions_and_merge_trains() {
    let _guard = no_policy();
    let change = json!({
        "detailed_merge_status": "not_approved",
        "user": { "can_merge": false },
        "head_pipeline": { "status": "failed" },
    });
    let server = MockHttp::start(vec![
        (GL_MR, vec![(200, gitlab_mr(change))]),
        (
            GL_PROJECT,
            vec![(
                200,
                json!({ "squash_option": "never", "merge_trains_enabled": true }),
            )],
        ),
        (
            GL_BASE_BRANCH,
            vec![(200, json!({ "commit": { "id": "base1" } }))],
        ),
    ]);
    let info = gitlab(&server).info(7).await.unwrap();
    assert_eq!(ids(&info), ["merge"]);
    assert_eq!(info.blockers.len(), 3, "{:?}", info.blockers);
    assert_eq!(info.warnings, ["The latest pipeline failed"]);
    assert_eq!(
        gitlab_blocker("some_new_rule").unwrap(),
        "GitLab reports \"some new rule\""
    );
}

#[tokio::test]
async fn bitbucket_puts_its_default_first_and_waits_for_an_async_merge() {
    let _guard = no_policy();
    let merged = bitbucket_pr(json!({ "state": "MERGED" }));
    let builds = json!({ "values": [{ "name": "build", "state": "FAILED" }] });
    let server = MockHttp::start(vec![
        (
            BB_PR,
            vec![
                (200, bitbucket_pr(json!({}))),
                (200, bitbucket_pr(json!({}))),
                (200, bitbucket_pr(json!({}))),
                (200, merged),
            ],
        ),
        (BB_STATUSES, vec![(200, builds)]),
        (
            "GET /repositories/ws/app/refs/branches/main",
            vec![(200, json!({ "target": { "hash": "base1" } }))],
        ),
        (BB_MERGE, vec![(202, Value::Null)]),
    ]);
    let info = bitbucket(&server).info(7).await.unwrap();
    assert_eq!(ids(&info), ["squash", "merge_commit"]);
    assert_eq!(info.warnings, ["Failing checks: build"]);
    let result = bitbucket(&server)
        .merge(7, &expected(), "squash")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Merged);
    assert_eq!(server.requests(BB_MERGE).len(), 1);
    assert_eq!(server.requests(BB_MERGE)[0].1["merge_strategy"], "squash");
}

#[tokio::test]
async fn bitbucket_merge_checks_are_its_own_refusal() {
    let _guard = no_policy();
    let error = json!({ "type": "error", "error": { "message": "2 approvals required" } });
    let server = MockHttp::start(vec![
        (BB_PR, vec![(200, bitbucket_pr(json!({})))]),
        (BB_STATUSES, vec![(200, json!({ "values": [] }))]),
        (
            "GET /repositories/ws/app/refs/branches/main",
            vec![(200, json!({ "target": { "hash": "base1" } }))],
        ),
        (BB_MERGE, vec![(400, error)]),
    ]);
    let result = bitbucket(&server)
        .merge(7, &expected(), "squash")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Blocked);
    assert_eq!(result.messages, ["2 approvals required"]);
}

#[tokio::test]
async fn azure_policies_block_advise_and_limit_the_methods() {
    let _guard = no_policy();
    let policy = |status: &str, blocking: bool, name: &str| {
        json!({ "status": status, "configuration": {
            "isEnabled": true, "isBlocking": blocking,
            "type": { "id": "x", "displayName": name }, "settings": {},
        } })
    };
    let evaluations = json!({ "value": [
        policy("rejected", true, "Build"),
        policy("queued", false, "Optional scan"),
        policy("approved", true, "Minimum number of reviewers"),
        { "status": "approved", "configuration": {
            "isEnabled": true, "isBlocking": true,
            "type": { "id": ADO_MERGE_STRATEGY_POLICY },
            "settings": { "allowSquash": true, "allowRebaseMerge": true },
        } },
    ] });
    let server = MockHttp::start(vec![
        (ADO_PR, vec![(200, azure_pr(json!({})))]),
        (ADO_POLICY, vec![(200, evaluations)]),
        (
            "GET /org/proj/_apis/git/repositories/app/refs",
            vec![(
                200,
                json!({ "value": [{ "name": "refs/heads/main", "objectId": "base1" }] }),
            )],
        ),
    ]);
    let info = azure(&server).info(7).await.unwrap();
    assert_eq!(info.blockers, ["Build: not satisfied"]);
    assert_eq!(info.warnings, ["Optional scan: still pending"]);
    assert_eq!(ids(&info), ["squash", "rebaseMerge"]);
    let asked = &server.requests(ADO_POLICY)[0].0;
    assert!(asked.contains("CodeReviewId%2Fpid%2F7"), "{asked}");
}

#[tokio::test]
async fn azure_completion_is_followed_to_its_end() {
    let _guard = no_policy();
    let queued = azure_pr(json!({ "mergeStatus": "queued" }));
    for (last, status) in [
        (
            azure_pr(json!({ "status": "completed" })),
            MergeStatus::Merged,
        ),
        (
            azure_pr(json!({ "mergeStatus": "rejectedByPolicy" })),
            MergeStatus::Blocked,
        ),
    ] {
        let server = MockHttp::start(vec![
            (
                ADO_PR,
                vec![
                    (200, azure_pr(json!({}))),
                    (200, queued.clone()),
                    (200, last),
                ],
            ),
            (ADO_POLICY, vec![(200, json!({ "value": [] }))]),
            (
                "GET /org/proj/_apis/git/repositories/app/refs",
                vec![(
                    200,
                    json!({ "value": [{ "name": "refs/heads/main", "objectId": "base1" }] }),
                )],
            ),
            (ADO_MERGE, vec![(200, queued.clone())]),
        ]);
        let result = azure(&server)
            .merge(7, &expected(), "noFastForward")
            .await
            .unwrap();
        assert_eq!(result.status, status);
        let body = &server.requests(ADO_MERGE)[0].1;
        assert_eq!(body["lastMergeSourceCommit"]["commitId"], "head1");
        assert_eq!(body["completionOptions"]["bypassPolicy"], false);
    }
}

#[tokio::test]
async fn offline_mode_refuses_every_provider() {
    let _guard = test_support::offline();
    // Built at run time: static analysis flags a literal token, tests included
    let token = || Some(std::process::id().to_string());
    let s = |v: &str| v.to_string();
    let errors = [
        merge_github_pull_request(s("o"), s("r"), 1, expected(), s("merge"), token())
            .await
            .unwrap_err(),
        merge_gitlab_merge_request(
            s("https://gitlab.com"),
            s("g/p"),
            1,
            expected(),
            s("merge"),
            token(),
        )
        .await
        .unwrap_err(),
        merge_bitbucket_pull_request(s("w"), s("r"), 1, expected(), s("squash"), token())
            .await
            .unwrap_err(),
        merge_ado_pull_request(s("o"), s("p"), s("r"), 1, expected(), s("squash"), token())
            .await
            .unwrap_err(),
    ];
    for error in errors {
        assert!(matches!(error, GitnadoError::NetworkBlocked(_)), "{error}");
    }
}

#[tokio::test]
async fn stale_target_base_sha_stops_merge_for_all_providers() {
    let _guard = no_policy();
    let old_base = "1".repeat(40);
    let new_base = "2".repeat(40);
    let full_head = "a".repeat(40);
    let bb_head = "abcdef123456";
    let bb_old_base = "111111111111";
    let bb_new_base = "222222222222";

    // GitHub: PR payload stays unchanged while live target branch tip advances
    let gh_server = MockHttp::start(vec![
        (
            GH_PR,
            vec![(
                200,
                github_pr(json!({
                    "head": { "ref": "feat-a", "sha": full_head },
                    "base": { "ref": "main", "sha": old_base },
                })),
            )],
        ),
        (GH_REPO, vec![(200, json!({ "allow_merge_commit": true }))]),
        (
            GH_BASE_REF,
            vec![(200, json!({ "object": { "sha": new_base } }))],
        ),
    ]);
    let res = github(&gh_server)
        .merge(
            7,
            &ExpectedPullRequest {
                head_sha: full_head.clone(),
                base_sha: Some(old_base.clone()),
                source_branch: "feat-a".into(),
                target_branch: "main".into(),
            },
            "merge",
        )
        .await
        .unwrap();
    assert_eq!(res.status, MergeStatus::Stale);
    assert!(res.messages[0].contains("main"));
    assert!(gh_server.requests(GH_MERGE).is_empty());

    // GitLab: MR diff_refs stays unchanged while live target branch tip advances
    let gl_server = MockHttp::start(vec![
        (
            GL_MR,
            vec![(
                200,
                gitlab_mr(json!({
                    "sha": full_head,
                    "diff_refs": { "base_sha": old_base },
                })),
            )],
        ),
        (GL_PROJECT, vec![(200, json!({ "merge_method": "merge" }))]),
        (
            GL_BASE_BRANCH,
            vec![(200, json!({ "commit": { "id": new_base } }))],
        ),
    ]);
    let res = gitlab(&gl_server)
        .merge(
            7,
            &ExpectedPullRequest {
                head_sha: full_head.clone(),
                base_sha: Some(old_base.clone()),
                source_branch: "feat-a".into(),
                target_branch: "main".into(),
            },
            "merge",
        )
        .await
        .unwrap();
    assert_eq!(res.status, MergeStatus::Stale);
    assert!(gl_server.requests(GL_MERGE).is_empty());

    // Bitbucket (12-char abbreviated hashes): PR payload stays unchanged while live target branch tip advances
    let bb_server = MockHttp::start(vec![
        (
            BB_PR,
            vec![(
                200,
                bitbucket_pr(json!({
                    "source": { "branch": { "name": "feat-a" }, "commit": { "hash": bb_head } },
                    "destination": {
                        "branch": {
                            "name": "main",
                            "merge_strategies": ["merge_commit", "squash"],
                            "default_merge_strategy": "squash",
                        },
                        "commit": { "hash": bb_old_base },
                    },
                })),
            )],
        ),
        (BB_STATUSES, vec![(200, json!({ "values": [] }))]),
        (
            "GET /repositories/ws/app/refs/branches/main",
            vec![(200, json!({ "target": { "hash": bb_new_base } }))],
        ),
    ]);
    let res = bitbucket(&bb_server)
        .merge(
            7,
            &ExpectedPullRequest {
                head_sha: bb_head.into(),
                base_sha: Some(bb_old_base.into()),
                source_branch: "feat-a".into(),
                target_branch: "main".into(),
            },
            "squash",
        )
        .await
        .unwrap();
    assert_eq!(res.status, MergeStatus::Stale);
    assert!(bb_server.requests(BB_MERGE).is_empty());

    // Azure DevOps: PR lastMergeTargetCommit stays unchanged while live refs/heads/main advances
    let ado_server = MockHttp::start(vec![
        (
            ADO_PR,
            vec![(
                200,
                azure_pr(json!({
                    "lastMergeSourceCommit": { "commitId": full_head },
                    "lastMergeTargetCommit": { "commitId": old_base },
                })),
            )],
        ),
        (ADO_POLICY, vec![(200, json!({ "value": [] }))]),
        (
            "GET /org/proj/_apis/git/repositories/app/refs",
            vec![(
                200,
                json!({
                    "value": [
                        { "name": "refs/heads/main-other", "objectId": old_base },
                        { "name": "refs/heads/main", "objectId": new_base },
                    ]
                }),
            )],
        ),
    ]);
    let res = azure(&ado_server)
        .merge(
            7,
            &ExpectedPullRequest {
                head_sha: full_head,
                base_sha: Some(old_base),
                source_branch: "feat-a".into(),
                target_branch: "main".into(),
            },
            "noFastForward",
        )
        .await
        .unwrap();
    assert_eq!(res.status, MergeStatus::Stale);
    assert!(ado_server.requests(ADO_MERGE).is_empty());
}

#[tokio::test]
async fn failed_live_target_ref_lookup_fails_closed_for_bitbucket_and_azure() {
    let _guard = no_policy();
    // Bitbucket: /refs/branches/main returns 500 -> merge fails closed, never posts /merge
    let bb_server = MockHttp::start(vec![
        (BB_PR, vec![(200, bitbucket_pr(json!({})))]),
        (BB_STATUSES, vec![(200, json!({ "values": [] }))]),
        (
            "GET /repositories/ws/app/refs/branches/main",
            vec![(500, json!({ "error": { "message": "upstream error" } }))],
        ),
    ]);
    assert!(bitbucket(&bb_server)
        .merge(7, &expected(), "squash")
        .await
        .is_err());
    assert!(bb_server.requests(BB_MERGE).is_empty());

    // Azure DevOps: /refs returns 500 -> merge fails closed, never patches PR
    let ado_server = MockHttp::start(vec![
        (ADO_PR, vec![(200, azure_pr(json!({})))]),
        (ADO_POLICY, vec![(200, json!({ "value": [] }))]),
        (
            "GET /org/proj/_apis/git/repositories/app/refs",
            vec![(500, json!({ "message": "upstream error" }))],
        ),
    ]);
    assert!(azure(&ado_server)
        .merge(7, &expected(), "noFastForward")
        .await
        .is_err());
    assert!(ado_server.requests(ADO_MERGE).is_empty());
}

#[tokio::test]
async fn azure_203_signin_page_is_blocked_immediately_without_polling() {
    let _guard = no_policy();
    let server = MockHttp::start(vec![
        (ADO_PR, vec![(200, azure_pr(json!({})))]),
        (ADO_POLICY, vec![(200, json!({ "value": [] }))]),
        (
            "GET /org/proj/_apis/git/repositories/app/refs",
            vec![(
                200,
                json!({ "value": [{ "name": "refs/heads/main", "objectId": "base1" }] }),
            )],
        ),
        (ADO_MERGE, vec![(203, Value::Null)]),
    ]);
    let result = azure(&server)
        .merge(7, &expected(), "noFastForward")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Blocked);
    assert!(result.messages[0].contains("authentication failed"));
    // Must not have polled ADO_PR again after the 203 response
    assert_eq!(server.requests(ADO_PR).len(), 1);
}

#[tokio::test]
async fn empty_live_target_sha_fails_closed_for_bitbucket_and_azure() {
    let _guard = no_policy();
    // Bitbucket: live branch lookup returns empty hash -> fails closed, never POSTs merge
    let bb_server = MockHttp::start(vec![
        (BB_PR, vec![(200, bitbucket_pr(json!({})))]),
        (
            "GET /repositories/acme/app/refs/branches/main",
            vec![(200, json!({ "target": { "hash": "" } }))],
        ),
    ]);
    assert!(bitbucket(&bb_server)
        .merge(7, &expected(), "merge_commit")
        .await
        .is_err());
    assert!(bb_server.requests(BB_MERGE).is_empty());

    // Azure DevOps: live ref lookup returns empty objectId -> fails closed, never PATCHes merge
    let ado_server = MockHttp::start(vec![
        (ADO_PR, vec![(200, azure_pr(json!({})))]),
        (ADO_POLICY, vec![(200, json!({ "value": [] }))]),
        (
            "GET /org/proj/_apis/git/repositories/app/refs",
            vec![(
                200,
                json!({ "value": [{ "name": "refs/heads/main", "objectId": "" }] }),
            )],
        ),
    ]);
    assert!(azure(&ado_server)
        .merge(7, &expected(), "noFastForward")
        .await
        .is_err());
    assert!(ado_server.requests(ADO_MERGE).is_empty());
}

#[tokio::test]
async fn another_head_landing_during_recovery_is_stale() {
    let _guard = no_policy();
    let mut merged = github_pr(json!({ "state": "closed", "merged": true }));
    merged["head"]["sha"] = json!("pushed-later");
    let server = MockHttp::start(vec![
        (GH_PR, vec![(200, github_pr(json!({}))), (200, merged)]),
        (GH_BASE_REF, vec![(200, json!({"object":{"sha":"base1"}}))]),
        (GH_REPO, vec![(200, json!({}))]),
        (GH_MERGE, vec![(502, Value::Null)]),
    ]);
    let result = github(&server)
        .merge(7, &expected(), "merge")
        .await
        .unwrap();
    assert_eq!(result.status, MergeStatus::Stale);
    assert_eq!(server.requests(GH_MERGE).len(), 1);
}
