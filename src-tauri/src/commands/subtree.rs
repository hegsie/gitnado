//! Local subtree history operations.

use std::path::{Component, Path};

use crate::error::{GitnadoError, Result};

fn require_subtree() -> Result<()> {
    let probe = crate::utils::create_command("git")
        .args(["subtree", "-h"])
        .output();
    check_subtree_help(probe.ok().and_then(|output| output.status.code()))
}

fn check_subtree_help(status: Option<i32>) -> Result<()> {
    // Git's parse-options prints usage and returns 129 for -h.
    match status {
        Some(0 | 129) => Ok(()),
        _ => Err(GitnadoError::OperationFailed(
            "Install Git with the optional git-subtree command and verify `git subtree -h`.".into(),
        )),
    }
}

fn validate_prefix(prefix: &str) -> Result<()> {
    crate::utils::reject_flag_like(prefix, "Subtree prefix")?;
    if prefix.is_empty()
        || prefix.contains('\0')
        || Path::new(prefix)
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(GitnadoError::OperationFailed(
            "Subtree prefix must be a relative directory inside the repository".into(),
        ));
    }
    Ok(())
}

fn split_oid(repo: &git2::Repository, output: Vec<u8>) -> Result<String> {
    let oid = String::from_utf8(output)
        .map_err(|_| GitnadoError::OperationFailed("Invalid subtree split output".into()))?;
    let oid = oid.trim();
    crate::utils::parse_oid(repo, oid)?;
    Ok(oid.to_string())
}

fn split_commit(repo: &git2::Repository, prefix: &str) -> Result<String> {
    split_commit_with(repo, prefix, |root, prefix| {
        require_subtree()?;
        Ok(crate::utils::create_command("git")
            .current_dir(root)
            .args(["subtree", "split", "--quiet", "--prefix", prefix])
            .output()?)
    })
}

fn split_commit_with(
    repo: &git2::Repository,
    prefix: &str,
    execute: impl FnOnce(&Path, &str) -> Result<std::process::Output>,
) -> Result<String> {
    validate_prefix(prefix)?;
    let root = repo.workdir().ok_or_else(|| {
        GitnadoError::OperationFailed("Subtree operations require a working tree".into())
    })?;
    let output = execute(root, prefix)?;
    if !output.status.success() {
        return Err(GitnadoError::OperationFailed(format!(
            "git subtree split failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    split_oid(repo, output.stdout)
}

fn integrate_commit(
    repo: &git2::Repository,
    prefix: &str,
    commit: &str,
    squash: bool,
    operation: &str,
) -> Result<()> {
    validate_prefix(prefix)?;
    let root = repo.workdir().ok_or_else(|| {
        GitnadoError::OperationFailed("Subtree operations require a working tree".into())
    })?;
    let oid = crate::utils::parse_oid(repo, commit)?;
    repo.find_commit(oid)?;
    let mut command = crate::utils::create_command("git");
    command
        .current_dir(root)
        .env("GIT_MERGE_AUTOEDIT", "no")
        .env("GIT_EDITOR", "true")
        .args(["subtree", operation, "--prefix", prefix]);
    if squash {
        command.arg("--squash");
    }
    let output = command.arg(oid.to_string()).output()?;
    if !output.status.success() {
        let recovery = if repo.state() == git2::RepositoryState::Merge {
            "Merge in progress: resolve any conflicts and commit the merge or run `git merge --abort`.\n"
        } else {
            ""
        };
        let detail = format!(
            "{}\n{}",
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout)
        );
        return Err(GitnadoError::OperationFailed(format!(
            "{recovery}git subtree {operation} failed: {}",
            detail.trim()
        )));
    }
    Ok(())
}

fn remove_temporary_ref(repo: &git2::Repository, name: &str) -> Result<()> {
    match repo.find_reference(name) {
        Ok(mut reference) => reference.delete()?,
        Err(error) if error.code() == git2::ErrorCode::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn subtree_branch_ref(branch: &str) -> Result<String> {
    let remote_ref = format!("refs/heads/{branch}");
    if branch.starts_with('-') || !git2::Reference::is_valid_name(&remote_ref) {
        return Err(GitnadoError::OperationFailed(
            "Invalid subtree branch".into(),
        ));
    }
    Ok(remote_ref)
}

fn validate_subtree_transport(url: &str) -> Result<()> {
    if let Ok(parsed) = url::Url::parse(url) {
        if matches!(parsed.scheme(), "http" | "https") {
            return Err(GitnadoError::OperationFailed(
                "HTTP subtree transfers are not supported until redirects can be constrained safely"
                    .into(),
            ));
        }
    }
    Ok(())
}

fn resolve_subtree_url(repo: &git2::Repository, url: &str) -> Result<String> {
    // Git treats a colon after the first slash as part of a local path.
    if url.split('/').next().unwrap_or_default().contains(':') {
        return Ok(url.to_owned());
    }
    local_subtree_path(repo.workdir().unwrap_or(repo.path()), url)
}

fn local_subtree_path(root: &Path, url: &str) -> Result<String> {
    let path = root.join(url).into_os_string().into_string().map_err(|_| {
        GitnadoError::OperationFailed("Subtree destination is not valid UTF-8".into())
    })?;
    #[cfg(unix)]
    if path.contains(':') {
        // libgit2 otherwise selects SSH even for an absolute path containing ':'.
        return url::Url::from_file_path(path)
            .map(String::from)
            .map_err(|_| GitnadoError::OperationFailed("Invalid local subtree URL".into()));
    }
    Ok(path)
}

fn fetch_subtree_commit(
    repo: &git2::Repository,
    remote_name: &str,
    branch: &str,
    token: Option<String>,
    token_url: Option<String>,
    expected_url: Option<String>,
) -> Result<(git2::Oid, String)> {
    crate::utils::reject_flag_like(remote_name, "Remote")?;
    let remote_ref = subtree_branch_ref(branch)?;
    let mut remote = repo.find_remote(remote_name)?;
    let url = remote.url().map_err(|_| {
        GitnadoError::OperationFailed("Subtree remote has no valid fetch URL".into())
    })?;
    if url.is_empty() {
        return Err(GitnadoError::OperationFailed(
            "Subtree remote has no valid fetch URL".into(),
        ));
    }
    let resolved = resolve_subtree_url(repo, url)?;
    if expected_url
        .as_deref()
        .is_some_and(|expected| expected != resolved)
    {
        return Err(GitnadoError::OperationFailed(
            "Subtree fetch destination changed; retry the operation".into(),
        ));
    }
    crate::services::security::guard_remote_url(&resolved)?;
    validate_subtree_transport(&resolved)?;
    if token.is_some() && token_url.as_deref() != Some(&resolved) {
        return Err(GitnadoError::OperationFailed(
            "Subtree credential does not match the fetch destination".into(),
        ));
    }
    if resolved != url {
        let candidate = repo.remote_anonymous(&resolved)?;
        if candidate.url()? != resolved {
            return Err(GitnadoError::OperationFailed(
                "Subtree fetch destination changed during resolution; retry the operation".into(),
            ));
        }
        remote = candidate;
    }
    let temporary_ref = format!("refs/gitnado/subtree/{}", uuid::Uuid::new_v4());
    let refspec = format!("{remote_ref}:{temporary_ref}");
    let mut options = crate::services::credentials_service::get_fetch_options(token);
    options
        .download_tags(git2::AutotagOption::None)
        .update_fetchhead(false)
        .follow_redirects(git2::RemoteRedirect::None);
    let result = remote
        .fetch(&[&refspec], Some(&mut options), None)
        .map_err(GitnadoError::from)
        .and_then(|()| {
            repo.refname_to_id(&temporary_ref)
                .map_err(GitnadoError::from)
        });
    match result {
        Ok(oid) => Ok((oid, temporary_ref)),
        Err(error) => {
            remove_temporary_ref(repo, &temporary_ref)?;
            Err(error)
        }
    }
}

struct SubtreeSource {
    remote: String,
    branch: String,
    token: Option<String>,
    token_url: Option<String>,
    expected_url: Option<String>,
}

fn integrate_remote(
    repo: &git2::Repository,
    prefix: &str,
    source: SubtreeSource,
    squash: bool,
    operation: &str,
) -> Result<()> {
    validate_prefix(prefix)?;
    if repo.workdir().is_none() {
        return Err(GitnadoError::OperationFailed(
            "Subtree operations require a working tree".into(),
        ));
    }
    require_subtree()?;
    let (oid, temporary_ref) = fetch_subtree_commit(
        repo,
        &source.remote,
        &source.branch,
        source.token,
        source.token_url,
        source.expected_url,
    )?;
    let result = integrate_commit(repo, prefix, &oid.to_string(), squash, operation);
    remove_temporary_ref(repo, &temporary_ref)?;
    result
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn add_subtree(
    path: String,
    prefix: String,
    remote: String,
    branch: String,
    squash: bool,
    token: Option<String>,
    token_url: Option<String>,
    expected_url: Option<String>,
) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(path)?;
        let source = SubtreeSource {
            remote,
            branch,
            token,
            token_url,
            expected_url,
        };
        integrate_remote(&repo, &prefix, source, squash, "add")
    })
    .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn pull_subtree(
    path: String,
    prefix: String,
    remote: String,
    branch: String,
    squash: bool,
    token: Option<String>,
    token_url: Option<String>,
    expected_url: Option<String>,
) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(path)?;
        let source = SubtreeSource {
            remote,
            branch,
            token,
            token_url,
            expected_url,
        };
        integrate_remote(&repo, &prefix, source, squash, "merge")
    })
    .await
}

fn require_single_push_destination(repo: &git2::Repository, remote: &str) -> Result<()> {
    let config = repo.config()?;
    for field in ["pushurl", "url"] {
        let mut entries = config.multivar(&format!("remote.{remote}.{field}"), None)?;
        if entries.next().transpose()?.is_none() {
            continue;
        }
        if entries.next().transpose()?.is_some() {
            return Err(GitnadoError::OperationFailed(
                "Subtree push requires a remote with a single push URL".into(),
            ));
        }
        break;
    }
    Ok(())
}

fn subtree_remote_url(repo: &git2::Repository, name: &str, push: bool) -> Result<String> {
    crate::utils::reject_flag_like(name, "Remote")?;
    let remote = repo.find_remote(name)?;
    if push {
        require_single_push_destination(repo, name)?;
    }
    let invalid_url =
        || GitnadoError::OperationFailed("Subtree remote has no valid destination URL".into());
    let url = if push {
        match remote.pushurl().map_err(|_| invalid_url())? {
            Some(url) => url,
            None => remote.url().map_err(|_| invalid_url())?,
        }
    } else {
        remote.url().map_err(|_| invalid_url())?
    };
    if url.is_empty() {
        return Err(invalid_url());
    }
    resolve_subtree_url(repo, url)
}

#[tauri::command]
pub async fn get_subtree_remote_url(path: String, remote: String, push: bool) -> Result<String> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(path)?;
        subtree_remote_url(&repo, &remote, push)
    })
    .await
}

fn check_push_ref_status(
    reference: &str,
    status: Option<&str>,
) -> std::result::Result<(), git2::Error> {
    match status {
        Some(message) => Err(git2::Error::from_str(&format!("{reference}: {message}"))),
        None => Ok(()),
    }
}

fn push_commit(repo: &git2::Repository, prefix: &str, source: SubtreeSource) -> Result<String> {
    validate_prefix(prefix)?;
    crate::utils::reject_flag_like(&source.remote, "Remote")?;
    let destination_ref = subtree_branch_ref(&source.branch)?;
    let mut remote = repo.find_remote(&source.remote)?;
    require_single_push_destination(repo, &source.remote)?;
    let invalid_url =
        |_| GitnadoError::OperationFailed("Subtree remote has no valid push URL".into());
    let url = match remote.pushurl().map_err(invalid_url)? {
        Some(url) => url,
        None => remote.url().map_err(invalid_url)?,
    };
    if url.is_empty() {
        return Err(GitnadoError::OperationFailed(
            "Subtree remote has no valid push URL".into(),
        ));
    }
    let url = resolve_subtree_url(repo, url)?;
    if source
        .expected_url
        .as_deref()
        .is_some_and(|expected| expected != url)
    {
        return Err(GitnadoError::OperationFailed(
            "Subtree push destination changed; retry the operation".into(),
        ));
    }
    crate::services::security::guard_remote_url(&url)?;
    validate_subtree_transport(&url)?;
    if source.token.is_some() && source.token_url.as_deref() != Some(url.as_str()) {
        return Err(GitnadoError::OperationFailed(
            "Subtree credential does not match the push destination".into(),
        ));
    }
    // libgit2's local push transport opens remote.url even when it selected
    // remote.pushurl. Use an in-memory remote pinned to the guarded destination.
    if crate::services::security::is_local_remote_target(&url) {
        let candidate = repo.remote_anonymous(&url)?;
        let candidate_url = candidate.url().map_err(invalid_url)?;
        let candidate_push_url = candidate.pushurl().map_err(invalid_url)?;
        if candidate_url != url || candidate_push_url.is_some_and(|push_url| push_url != url) {
            return Err(GitnadoError::OperationFailed(
                "Subtree push destination changed during resolution; retry the operation".into(),
            ));
        }
        remote = candidate;
    }
    let root = repo.workdir().ok_or_else(|| {
        GitnadoError::OperationFailed("Subtree operations require a working tree".into())
    })?;
    let commit = split_commit(repo, prefix)?;
    let hook_repo = root.to_path_buf();
    let hook_remote = source.remote;
    let hook_url = url;
    let mut callbacks =
        crate::services::credentials_service::CredentialsHelper::new_with_token(source.token)
            .get_callbacks();
    callbacks.push_negotiation(move |updates| {
        let mut input = String::new();
        for update in updates {
            input.push_str(&format!(
                "{} {} {} {}\n",
                update.src_refname()?,
                update.dst(),
                update.dst_refname()?,
                update.src()
            ));
        }
        let hook_repo = git2::Repository::open(&hook_repo)?;
        crate::commands::hooks::run_hook_blocking(
            &hook_repo,
            "pre-push",
            &[&hook_remote, &hook_url],
            Some(&input),
        )
        .map_err(|error| git2::Error::from_str(&error.to_string()))
    });
    callbacks.push_update_reference(check_push_ref_status);
    let mut options = git2::PushOptions::new();
    options
        .remote_callbacks(callbacks)
        .follow_redirects(git2::RemoteRedirect::None);
    remote.push(&[format!("{commit}:{destination_ref}")], Some(&mut options))?;
    Ok(commit)
}

#[tauri::command]
pub async fn push_subtree(
    path: String,
    prefix: String,
    remote: String,
    branch: String,
    token: Option<String>,
    token_url: Option<String>,
    expected_url: Option<String>,
) -> Result<String> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(path)?;
        let source = SubtreeSource {
            remote,
            branch,
            token,
            token_url,
            expected_url,
        };
        push_commit(&repo, &prefix, source)
    })
    .await
}

#[tauri::command]
pub async fn split_subtree(path: String, prefix: String) -> Result<String> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(&path)?;
        split_commit(&repo, &prefix)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    #[test]
    fn recognizes_subtree_help_and_explains_missing_installations() {
        for status in [0, 129] {
            check_subtree_help(Some(status)).unwrap();
        }
        for status in [None, Some(1)] {
            let error = check_subtree_help(status).unwrap_err();
            assert!(error.to_string().contains("Install Git"));
            assert!(error.to_string().contains("git-subtree"));
        }
    }

    #[test]
    fn validates_relative_subtree_prefixes() {
        for prefix in ["vendor/library", "dir with spaces"] {
            assert!(validate_prefix(prefix).is_ok());
        }
        for prefix in [
            "",
            "-option",
            "../outside",
            "/absolute",
            "a/../b",
            "a\nb",
            "a\0b",
        ] {
            assert!(validate_prefix(prefix).is_err(), "{prefix:?}");
        }
    }

    #[test]
    fn validates_git_split_output() {
        let repo = TestRepo::with_initial_commit();
        let git = repo.repo();
        let oid = repo.head_oid().to_string();
        assert_eq!(
            split_oid(&git, format!("{oid}\n").into_bytes()).unwrap(),
            oid
        );
        assert!(split_oid(&git, vec![0xff]).is_err());
        assert!(split_oid(&git, b"not-an-object-id\n".to_vec()).is_err());
    }

    #[test]
    fn reports_a_failure_to_start_git_subtree() {
        let repo = TestRepo::with_initial_commit();
        let error = split_commit_with(&repo.repo(), "vendor", |_, _| {
            Err(std::io::Error::other("could not start Git").into())
        })
        .unwrap_err();
        assert!(error.to_string().contains("could not start Git"));
    }

    #[test]
    fn refuses_push_from_a_bare_repository() {
        let _policy = crate::services::security::test_support::no_policy();
        let directory = tempfile::tempdir().unwrap();
        let bare = git2::Repository::init_bare(directory.path()).unwrap();
        bare.remote("sink", directory.path().to_str().unwrap())
            .unwrap();
        let error = push_commit(
            &bare,
            "vendor",
            SubtreeSource {
                remote: "sink".into(),
                branch: "main".into(),
                token: None,
                token_url: None,
                expected_url: None,
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("require a working tree"));
    }

    #[test]
    fn refuses_http_transfers_until_redirects_are_origin_safe() {
        for url in [
            "http://example.invalid/repo",
            "HTTPS://example.invalid/repo",
        ] {
            assert!(validate_subtree_transport(url).is_err());
        }
        for url in [
            "ssh://git@example.invalid/repo",
            "git@example.invalid:repo",
            "/tmp/repository",
        ] {
            assert!(validate_subtree_transport(url).is_ok());
        }
    }

    #[test]
    fn integrates_subtree_commits_with_and_without_squashing() {
        if require_subtree().is_err() {
            return;
        }
        for squash in [false, true] {
            let source = TestRepo::with_initial_commit();
            source.create_commit("initial subtree", &[("lib.txt", "first")]);
            let target = TestRepo::with_initial_commit();
            let repo = target.repo();
            repo.config()
                .unwrap()
                .set_str("core.editor", "false")
                .unwrap();
            #[cfg(unix)]
            target.install_hook(
                "prepare-commit-msg",
                "#!/bin/sh\ntest \"$GIT_MERGE_AUTOEDIT\" = no || exit 1\ntest \"$GIT_EDITOR\" = : || test \"$GIT_EDITOR\" = true\n",
            );
            repo.remote("source", &source.path_str()).unwrap();
            let branch = source
                .repo()
                .head()
                .unwrap()
                .shorthand()
                .unwrap()
                .to_string();
            let (first, first_ref) =
                fetch_subtree_commit(&repo, "source", &branch, None, None, None).unwrap();
            let first = first.to_string();
            integrate_commit(&repo, "vendor/lib", &first, squash, "add").unwrap();
            remove_temporary_ref(&repo, &first_ref).unwrap();
            assert_eq!(
                std::fs::read_to_string(target.path.join("vendor/lib/lib.txt")).unwrap(),
                "first"
            );
            source.create_commit("update subtree", &[("lib.txt", "second")]);
            let (second, second_ref) =
                fetch_subtree_commit(&repo, "source", &branch, None, None, None).unwrap();
            let second = second.to_string();
            integrate_commit(&repo, "vendor/lib", &second, squash, "merge").unwrap();
            remove_temporary_ref(&repo, &second_ref).unwrap();
            assert_eq!(
                std::fs::read_to_string(target.path.join("vendor/lib/lib.txt")).unwrap(),
                "second"
            );
            assert!(integrate_commit(&repo, "vendor/lib", &first, squash, "add").is_err());
            assert!(integrate_commit(&repo, "missing", &first, squash, "merge").is_err());
            let local = target.create_commit("local edit", &[("vendor/lib/lib.txt", "local")]);
            source.create_commit("remote edit", &[("lib.txt", "remote")]);
            let error = integrate_remote(
                &repo,
                "vendor/lib",
                SubtreeSource {
                    remote: "source".into(),
                    branch,
                    token: None,
                    token_url: None,
                    expected_url: None,
                },
                squash,
                "merge",
            )
            .unwrap_err();
            assert!(error.to_string().contains("conflicts"));
            assert!(error.to_string().contains("git merge --abort"));
            assert!(error.to_string().contains("vendor/lib/lib.txt"));
            assert_eq!(target.head_oid(), local);
            assert_eq!(repo.state(), git2::RepositoryState::Merge);
            assert!(repo.index().unwrap().has_conflicts());
            assert_eq!(
                repo.references_glob("refs/gitnado/subtree/*")
                    .unwrap()
                    .count(),
                0
            );
        }
    }

    #[test]
    fn refuses_invalid_subtree_fetches_without_leaving_refs() {
        let target = TestRepo::with_initial_commit();
        let repo = target.repo();
        repo.remote("source", &target.path_str()).unwrap();
        assert!(fetch_subtree_commit(&repo, "-remote", "main", None, None, None).is_err());
        assert!(fetch_subtree_commit(&repo, "source", "-branch", None, None, None).is_err());
        assert!(fetch_subtree_commit(&repo, "source", "../outside", None, None, None).is_err());
        assert!(fetch_subtree_commit(&repo, "missing", "main", None, None, None).is_err());
        assert!(fetch_subtree_commit(&repo, "source", "missing-branch", None, None, None).is_err());
        repo.config()
            .unwrap()
            .set_str("remote.orphan.pushurl", &target.path_str())
            .unwrap();
        assert!(fetch_subtree_commit(&repo, "orphan", "main", None, None, None).is_err());
        assert!(fetch_subtree_commit(
            &repo,
            "source",
            "main",
            Some("token".into()),
            Some("https://other.invalid/repo".into()),
            None
        )
        .is_err());
        let branch = repo.head().unwrap().shorthand().unwrap().to_string();
        let (oid, reference) = fetch_subtree_commit(
            &repo,
            "source",
            &branch,
            Some("token".into()),
            Some(target.path_str()),
            None,
        )
        .unwrap();
        assert_eq!(oid, target.head_oid());
        remove_temporary_ref(&repo, &reference).unwrap();
        assert!(remove_temporary_ref(&repo, "refs/../invalid").is_err());
        assert_eq!(
            repo.references_glob("refs/gitnado/subtree/*")
                .unwrap()
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn relative_remotes_use_the_selected_worktree_for_fetch_and_push() {
        if require_subtree().is_err() {
            return;
        }
        let target = TestRepo::with_initial_commit();
        target.create_commit("subtree", &[("vendor/file.txt", "content")]);
        let repo = target.repo();
        #[cfg(unix)]
        let relative = "./backup:mirror.git";
        #[cfg(not(unix))]
        let relative = "backup.git";
        let sink = target.path.join(relative);
        let bare = git2::Repository::init_bare(&sink).unwrap();
        repo.remote("backup", relative).unwrap();
        let url = subtree_remote_url(&repo, "backup", true).unwrap();
        #[cfg(unix)]
        assert_eq!(
            url::Url::parse(&url).unwrap().to_file_path().unwrap(),
            repo.workdir().unwrap().join(relative)
        );
        #[cfg(not(unix))]
        assert_eq!(Path::new(&url), repo.workdir().unwrap().join(relative));
        let commit = push_subtree(
            target.path_str(),
            "vendor".into(),
            "backup".into(),
            "main".into(),
            None,
            None,
            Some(url.clone()),
        )
        .await
        .unwrap();
        assert_eq!(
            bare.refname_to_id("refs/heads/main").unwrap().to_string(),
            commit
        );
        let (oid, temporary) =
            fetch_subtree_commit(&repo, "backup", "main", None, None, Some(url.clone())).unwrap();
        assert_eq!(oid.to_string(), commit);
        remove_temporary_ref(&repo, &temporary).unwrap();
        repo.config()
            .unwrap()
            .set_str("url.https://other.invalid/.insteadOf", &url)
            .unwrap();
        let error =
            fetch_subtree_commit(&repo, "backup", "main", None, None, Some(url)).unwrap_err();
        assert!(error.to_string().contains("changed during resolution"));
    }

    #[test]
    #[cfg(unix)]
    fn rejects_relative_destinations_under_non_utf8_worktrees() {
        use std::os::unix::ffi::OsStrExt;
        let root = Path::new(std::ffi::OsStr::from_bytes(b"repo\xff"));
        assert!(local_subtree_path(root, "backup.git").is_err());
        assert!(local_subtree_path(Path::new("relative"), "backup:mirror.git").is_err());
    }

    #[test]
    fn rejects_multiple_fallback_urls_unless_push_has_a_single_explicit_destination() {
        let target = TestRepo::with_initial_commit();
        let repo = target.repo();
        repo.remote("backup", "/first").unwrap();
        let mut config = repo.config().unwrap();
        config
            .set_multivar("remote.backup.url", "^$", "/second")
            .unwrap();
        assert!(subtree_remote_url(&repo, "backup", true)
            .unwrap_err()
            .to_string()
            .contains("single push URL"));
        config
            .set_str("remote.backup.pushurl", "ssh://example.invalid/repo")
            .unwrap();
        assert_eq!(
            subtree_remote_url(&repo, "backup", true).unwrap(),
            "ssh://example.invalid/repo"
        );
    }

    #[tokio::test]
    async fn pins_resolved_fetch_and_push_destinations() {
        if require_subtree().is_err() {
            return;
        }
        let source = TestRepo::with_initial_commit();
        let target = TestRepo::with_initial_commit();
        target.create_commit("subtree", &[("vendor/lib/file.txt", "content")]);
        let sink = tempfile::tempdir().unwrap();
        let bare = git2::Repository::init_bare(sink.path()).unwrap();
        let repo = target.repo();
        repo.remote("source", &source.path_str()).unwrap();
        repo.remote_set_pushurl("source", Some(sink.path().to_str().unwrap()))
            .unwrap();
        let fetch_url = get_subtree_remote_url(target.path_str(), "source".into(), false)
            .await
            .unwrap();
        let push_url = get_subtree_remote_url(target.path_str(), "source".into(), true)
            .await
            .unwrap();
        assert_eq!(fetch_url, source.path_str());
        assert_eq!(push_url, sink.path().to_str().unwrap());
        assert!(
            get_subtree_remote_url(target.path_str(), "-invalid".into(), false)
                .await
                .is_err()
        );
        let branch = source
            .repo()
            .head()
            .unwrap()
            .shorthand()
            .unwrap()
            .to_string();
        assert!(
            fetch_subtree_commit(&repo, "source", &branch, None, None, Some(push_url.clone()))
                .is_err()
        );
        let (_, temporary_ref) = fetch_subtree_commit(
            &repo,
            "source",
            &branch,
            None,
            None,
            Some(fetch_url.clone()),
        )
        .unwrap();
        remove_temporary_ref(&repo, &temporary_ref).unwrap();
        assert!(push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "source".into(),
            "main".into(),
            None,
            None,
            Some(fetch_url)
        )
        .await
        .is_err());
        assert!(bare.find_reference("refs/heads/main").is_err());
        push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "source".into(),
            "main".into(),
            None,
            None,
            Some(push_url),
        )
        .await
        .unwrap();
        assert!(bare.find_reference("refs/heads/main").is_ok());
    }

    #[tokio::test]
    async fn refuses_second_rewrite_when_pinning_a_local_push() {
        let target = TestRepo::with_initial_commit();
        target.create_commit("subtree", &[("vendor/lib/file.txt", "content")]);
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let third = tempfile::tempdir().unwrap();
        git2::Repository::init_bare(second.path()).unwrap();
        let third_repo = git2::Repository::init_bare(third.path()).unwrap();
        let repo = target.repo();
        repo.remote("sink", &target.path_str()).unwrap();
        repo.remote_set_pushurl("sink", first.path().to_str())
            .unwrap();
        let mut config = repo.config().unwrap();
        config
            .set_str(
                &format!("url.{}.insteadOf", second.path().display()),
                first.path().to_str().unwrap(),
            )
            .unwrap();
        config
            .set_str(
                &format!("url.{}.insteadOf", third.path().display()),
                second.path().to_str().unwrap(),
            )
            .unwrap();
        let error = push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("changed during resolution"));
        assert!(third_repo.find_reference("refs/heads/main").is_err());
    }

    #[tokio::test]
    async fn refuses_push_rewrite_on_the_pinned_remote() {
        let target = TestRepo::with_initial_commit();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let repo = target.repo();
        repo.remote("sink", &target.path_str()).unwrap();
        repo.remote_set_pushurl("sink", first.path().to_str())
            .unwrap();
        repo.config()
            .unwrap()
            .set_str(
                &format!("url.{}.pushInsteadOf", second.path().display()),
                first.path().to_str().unwrap(),
            )
            .unwrap();
        let error = push_subtree(
            target.path_str(),
            "vendor".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("changed during resolution"));
    }

    #[tokio::test]
    async fn classifies_push_transports_before_splitting() {
        if require_subtree().is_err() {
            return;
        }
        let target = TestRepo::with_initial_commit();
        let repo = target.repo();
        repo.remote("ssh", "ssh://git@127.0.0.1:1/missing").unwrap();
        repo.remote("relative", "unqualified.git").unwrap();
        for remote in ["ssh", "relative"] {
            let error = push_subtree(
                target.path_str(),
                "missing".into(),
                remote.into(),
                "main".into(),
                None,
                None,
                None,
            )
            .await
            .unwrap_err();
            assert!(error.to_string().contains("subtree split failed"));
        }
    }

    #[test]
    fn refuses_non_utf8_remote_urls_without_falling_back() {
        use std::io::Write;

        let target = TestRepo::with_initial_commit();
        let mut config = std::fs::OpenOptions::new()
            .append(true)
            .open(target.path.join(".git/config"))
            .unwrap();
        config
            .write_all(
                b"\n[remote \"bad-fetch\"]\n\turl = \xff\n\
                  [remote \"bad-push\"]\n\turl = /safe\n\tpushurl = \xff\n",
            )
            .unwrap();
        drop(config);
        let repo = target.repo();
        assert!(fetch_subtree_commit(&repo, "bad-fetch", "main", None, None, None).is_err());
        assert!(subtree_remote_url(&repo, "bad-fetch", false).is_err());
        assert!(subtree_remote_url(&repo, "bad-fetch", true).is_err());
        assert!(subtree_remote_url(&repo, "bad-push", true).is_err());
        let source = SubtreeSource {
            remote: "bad-push".into(),
            branch: "main".into(),
            token: None,
            token_url: None,
            expected_url: None,
        };
        assert!(push_commit(&repo, "vendor", source).is_err());
    }

    #[test]
    fn refuses_empty_push_url() {
        let target = TestRepo::with_initial_commit();
        let repo = target.repo();
        repo.config()
            .unwrap()
            .set_str("remote.empty.url", "")
            .unwrap();
        assert!(subtree_remote_url(&repo, "empty", false).is_err());
        assert!(subtree_remote_url(&repo, "empty", true).is_err());
        let source = SubtreeSource {
            remote: "empty".into(),
            branch: "main".into(),
            token: None,
            token_url: None,
            expected_url: None,
        };
        assert!(push_commit(&repo, "vendor", source).is_err());
    }

    #[test]
    fn refuses_rewritten_fetch_destinations_outside_network_policy() {
        let target = TestRepo::with_initial_commit();
        let repo = target.repo();
        repo.remote("source", "https://allowed.invalid/project")
            .unwrap();
        repo.config()
            .unwrap()
            .set_str(
                "url.https://blocked.invalid/.insteadOf",
                "https://allowed.invalid/",
            )
            .unwrap();
        let _policy = crate::services::security::test_support::allowlist(&["allowed.invalid"]);
        assert!(fetch_subtree_commit(&repo, "source", "main", None, None, None).is_err());
        assert_eq!(
            repo.references_glob("refs/gitnado/subtree/*")
                .unwrap()
                .count(),
            0
        );
    }

    #[test]
    fn refuses_invalid_subtree_commit_inputs() {
        let target = TestRepo::with_initial_commit();
        let repo = target.repo();
        let oid = target.head_oid().to_string();
        assert!(integrate_commit(&repo, "../outside", &oid, false, "add").is_err());
        assert!(integrate_commit(&repo, "vendor", "not-an-object", false, "add").is_err());
        let blob = repo.blob(b"not a commit").unwrap().to_string();
        assert!(integrate_commit(&repo, "vendor", &blob, false, "add").is_err());
        let directory = tempfile::tempdir().unwrap();
        let bare = git2::Repository::init_bare(directory.path()).unwrap();
        assert!(integrate_commit(&bare, "vendor", &oid, false, "add").is_err());
    }

    #[test]
    fn validates_split_requests_over_ipc() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("subtree", &[("vendor/file.txt", "content")]);
        repo.repo().remote("source", &repo.path_str()).unwrap();
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![
                add_subtree,
                pull_subtree,
                push_subtree,
                split_subtree,
                get_subtree_remote_url
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        for (command, body, success) in [
            ("split_subtree", serde_json::json!({}), false),
            (
                "split_subtree",
                serde_json::json!({"path": repo.path_str()}),
                false,
            ),
            (
                "split_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "../outside"}),
                false,
            ),
            (
                "split_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "vendor"}),
                require_subtree().is_ok(),
            ),
            ("add_subtree", serde_json::json!({}), false),
            ("pull_subtree", serde_json::json!({}), false),
            ("push_subtree", serde_json::json!({}), false),
            ("get_subtree_remote_url", serde_json::json!({}), false),
            (
                "add_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "vendor", "remote": "source", "branch": "main", "squash": false, "expectedUrl": 1}),
                false,
            ),
            (
                "pull_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "vendor", "remote": "source", "branch": "main", "squash": false, "expectedUrl": 1}),
                false,
            ),
            (
                "push_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "vendor", "remote": "source", "branch": "main", "expectedUrl": 1}),
                false,
            ),
            (
                "get_subtree_remote_url",
                serde_json::json!({"path": repo.path_str(), "remote": "source"}),
                false,
            ),
            (
                "add_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "vendor", "remote": "source", "branch": "main"}),
                false,
            ),
            (
                "pull_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "vendor", "remote": "source", "branch": "main"}),
                false,
            ),
            (
                "push_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "vendor", "remote": "source"}),
                false,
            ),
            (
                "get_subtree_remote_url",
                serde_json::json!({"path": repo.path_str(), "remote": "source", "push": false}),
                true,
            ),
            (
                "add_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "../invalid", "remote": "source", "branch": "main", "squash": false}),
                false,
            ),
            (
                "pull_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "../invalid", "remote": "source", "branch": "main", "squash": false}),
                false,
            ),
            (
                "push_subtree",
                serde_json::json!({"path": repo.path_str(), "prefix": "../invalid", "remote": "source", "branch": "main"}),
                false,
            ),
        ] {
            let invalid_prefix = body
                .get("prefix")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|prefix| prefix.starts_with("../"));
            #[cfg(any(windows, target_os = "android"))]
            let origin = "http://tauri.localhost";
            #[cfg(not(any(windows, target_os = "android")))]
            let origin = "tauri://localhost";
            let request = tauri::webview::InvokeRequest {
                cmd: command.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: origin.parse().unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            };
            let response = tauri::test::get_ipc_response(&webview, request);
            assert_eq!(response.is_ok(), success, "{command}: {response:?}");
            if invalid_prefix {
                assert!(
                    response.unwrap_err().to_string().contains("Subtree prefix"),
                    "{command} must reach prefix validation"
                );
            }
        }
    }

    #[tokio::test]
    async fn adds_and_pulls_subtrees_from_a_configured_remote() {
        if require_subtree().is_err() {
            return;
        }
        let source = TestRepo::with_initial_commit();
        source.create_commit("initial subtree", &[("lib.txt", "first")]);
        let target = TestRepo::with_initial_commit();
        let repo = target.repo();
        repo.remote("source", &source.path_str()).unwrap();
        let branch = source
            .repo()
            .head()
            .unwrap()
            .shorthand()
            .unwrap()
            .to_string();
        assert!(add_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "missing".into(),
            branch.clone(),
            true,
            None,
            None,
            None,
        )
        .await
        .is_err());
        assert!(add_subtree(
            target.path_str(),
            "../invalid".into(),
            "source".into(),
            branch.clone(),
            true,
            None,
            None,
            None,
        )
        .await
        .is_err());
        add_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "source".into(),
            branch.clone(),
            true,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        source.create_commit("update subtree", &[("lib.txt", "second")]);
        assert!(pull_subtree(
            target.path_str(),
            "missing".into(),
            "source".into(),
            branch.clone(),
            true,
            None,
            None,
            None,
        )
        .await
        .is_err());
        pull_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "source".into(),
            branch,
            true,
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(target.path.join("vendor/lib/lib.txt")).unwrap(),
            "second"
        );
        assert_eq!(
            repo.references_glob("refs/gitnado/subtree/*")
                .unwrap()
                .count(),
            0
        );
        let directory = tempfile::tempdir().unwrap();
        let bare = git2::Repository::init_bare(directory.path()).unwrap();
        assert!(add_subtree(
            bare.path().to_string_lossy().into_owned(),
            "vendor".into(),
            "source".into(),
            "main".into(),
            false,
            None,
            None,
            None,
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn pushes_split_history_to_a_configured_remote() {
        if require_subtree().is_err() {
            return;
        }
        let target = TestRepo::with_initial_commit();
        target.create_commit("subtree", &[("vendor/lib/file.txt", "content")]);
        let directory = tempfile::tempdir().unwrap();
        let bare = git2::Repository::init_bare(directory.path()).unwrap();
        let repo = target.repo();
        repo.remote("sink", directory.path().to_str().unwrap())
            .unwrap();
        let commit = push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            bare.refname_to_id("refs/heads/main").unwrap().to_string(),
            commit
        );
        assert!(push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            Some("token".into()),
            Some(directory.path().to_string_lossy().into_owned()),
            None,
        )
        .await
        .is_ok());
        assert!(push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "-bad".into(),
            None,
            None,
            None,
        )
        .await
        .is_err());
        assert!(push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            Some("token".into()),
            Some("https://other.invalid/repo".into()),
            None,
        )
        .await
        .is_err());
        let mut config = repo.config().unwrap();
        config
            .set_str("remote.sink.pushurl", directory.path().to_str().unwrap())
            .unwrap();
        config
            .set_multivar("remote.sink.pushurl", "^$", "/other/location")
            .unwrap();
        assert!(push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subtree_push_honors_the_pre_push_hook() {
        if require_subtree().is_err() {
            return;
        }
        let target = TestRepo::with_initial_commit();
        target.create_commit("subtree", &[("vendor/lib/file.txt", "content")]);
        let directory = tempfile::tempdir().unwrap();
        let bare = git2::Repository::init_bare(directory.path()).unwrap();
        target
            .repo()
            .remote("sink", directory.path().to_str().unwrap())
            .unwrap();
        target.install_hook("pre-push", "#!/bin/sh\nexit 1\n");
        assert!(push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .is_err());
        assert!(bare.find_reference("refs/heads/main").is_err());
    }

    #[test]
    fn subtree_push_reports_remote_ref_rejection() {
        assert!(check_push_ref_status("refs/heads/main", None).is_ok());
        let error = check_push_ref_status("refs/heads/main", Some("rejected")).unwrap_err();
        assert!(error.message().contains("refs/heads/main: rejected"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn subtree_push_reports_actual_updates_to_the_hook() {
        if require_subtree().is_err() {
            return;
        }
        let target = TestRepo::with_initial_commit();
        target.create_commit("subtree", &[("vendor/lib/file.txt", "first")]);
        let directory = tempfile::tempdir().unwrap();
        let repo = target.repo();
        repo.remote("sink", directory.path().to_str().unwrap())
            .unwrap();
        git2::Repository::init_bare(directory.path()).unwrap();
        target.install_hook(
            "pre-push",
            "#!/bin/sh\nprintf '%s\\n' \"$1\" \"$2\" > .git/push-args\ncat > .git/push-input\n",
        );
        let first = push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(target.path.join(".git/push-args")).unwrap(),
            format!("sink\n{}\n", directory.path().display())
        );
        assert_eq!(
            std::fs::read_to_string(target.path.join(".git/push-input")).unwrap(),
            format!("{first} {first} refs/heads/main {}\n", "0".repeat(40))
        );
        target.create_commit("update", &[("vendor/lib/file.txt", "second")]);
        let second = push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(target.path.join(".git/push-input")).unwrap(),
            format!("{second} {second} refs/heads/main {first}\n")
        );
    }

    #[tokio::test]
    async fn refuses_rewritten_push_destinations_outside_network_policy() {
        let target = TestRepo::with_initial_commit();
        target.create_commit("subtree", &[("vendor/lib/file.txt", "content")]);
        let repo = target.repo();
        repo.remote("sink", "https://allowed.invalid/project")
            .unwrap();
        repo.config()
            .unwrap()
            .set_str(
                "url.https://blocked.invalid/.pushInsteadOf",
                "https://allowed.invalid/",
            )
            .unwrap();
        let _policy = crate::services::security::test_support::allowlist(&["allowed.invalid"]);
        let error = push_subtree(
            target.path_str(),
            "vendor/lib".into(),
            "sink".into(),
            "main".into(),
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("blocked.invalid"));
    }

    #[tokio::test]
    async fn splits_subtree_history_without_changing_the_checkout() {
        if require_subtree().is_err() {
            return;
        }
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("subtree", &[("vendor/lib/file.txt", "content")]);
        let head = repo.head_oid();
        let split = split_subtree(repo.path_str(), "vendor/lib".into())
            .await
            .unwrap();
        let git = repo.repo();
        let commit = git
            .find_commit(git2::Oid::from_str(&split).unwrap())
            .unwrap();
        assert!(commit.tree().unwrap().get_name("file.txt").is_some());
        assert_eq!(repo.head_oid(), head);
        assert!(split_subtree(repo.path_str(), "missing".into())
            .await
            .is_err());
        assert!(split_subtree(repo.path_str(), "../outside".into())
            .await
            .is_err());
    }

    #[tokio::test]
    async fn refuses_missing_and_bare_repositories() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("bare");
        git2::Repository::init_bare(&path).unwrap();
        assert!(
            split_subtree(path.to_string_lossy().into_owned(), "vendor".into())
                .await
                .is_err()
        );
        assert!(split_subtree(
            directory
                .path()
                .join("missing")
                .to_string_lossy()
                .into_owned(),
            "vendor".into(),
        )
        .await
        .is_err());
    }
}
