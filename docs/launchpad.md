# Launchpad

**Launchpad** (toolbar or command palette) opens as a tab and collects two things
from every connected GitHub, GitLab, Bitbucket and Azure DevOps account:

- open pull or merge requests that are waiting for your review
- your own open requests, with any failing checks

It works without a repository open. **Open review** and the check buttons lead
to the provider's page. A request found through several accounts is listed once.

Gitnado asks each provider directly with the accounts you already connected.
There is no Gitnado service in between. Offline mode and the remote allowlist
apply: an account they do not permit is not contacted, and Launchpad says so.

Accounts load independently. If one is signed out, rate limited or unreachable,
a notice explains it and the others are still listed. When only some checks
can be read, Launchpad keeps the failures it could verify. A GitLab review
whose state could not be verified stays visible with a warning.

**Last refresh** shows when the account checks finished. If the account list
itself cannot be refreshed, Launchpad identifies the previous results and
keeps their original refresh time. **All clear** requires a complete response
from every account.

## What each provider reports

| Provider | Waiting for your review | Failing checks |
| --- | --- | --- |
| GitHub | Requested from you or one of your teams | Checks and commit statuses of the latest commit |
| GitLab | You are a reviewer and have not finished your review | The latest pipeline |
| Bitbucket | You are a reviewer and have not approved or requested changes | Build statuses |
| Azure DevOps | You are a reviewer and have not voted | Build policies and pull request statuses |

## Limits

- **Bitbucket** lists review requests per repository only. Launchpad checks the 50
  most recently updated repositories and matches your account against the
  reviewers of each open request. It says when there are more repositories. Setting a
  workspace on the account narrows the search.
- **Azure DevOps** leaves out requests addressed only to a team or group you
  belong to, unless you turn off **Direct Review Requests Only** in Settings. An
  account without an organization covers every organization it can see. Its
  requests show when they were opened, as no update time is reported.
- **GitHub** is read with a personal or OAuth token. A GitHub App has no reviews
  of its own.
- Very long lists are cut off, with a notice.
