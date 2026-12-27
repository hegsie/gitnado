//! Push a SHA-256 branch through Git's smart transport without letting the
//! child re-resolve a named remote after the network policy check.

use super::{create_command, run_push_command, GitnadoError, Path, Result, TransferMonitor};

fn destination(root: &Path, name: &str) -> Result<String> {
    let output = create_command("git")
        .current_dir(root)
        .args(["remote", "get-url", "--push", "--all", "--", name])
        .output()?;
    checked_url(output.status.success(), &output.stdout)
}

fn checked_url(success: bool, stdout: &[u8]) -> Result<String> {
    let invalid = || {
        GitnadoError::OperationFailed("SHA-256 push requires one valid push URL per remote".into())
    };
    let urls = std::str::from_utf8(stdout).map_err(|_| invalid())?;
    let url = urls.strip_suffix('\n').ok_or_else(invalid)?;
    if !success || url.is_empty() || url.contains(['\r', '\n']) {
        return Err(invalid());
    }
    crate::services::security::guard_remote_url(url)?;
    Ok(url.to_owned())
}

fn transport_settings(
    root: &Path,
    cmd: &mut crate::utils::GitCommand,
    url: &str,
    token: Option<&str>,
) -> Result<()> {
    // Preserve Git's protocol restrictions, SSH settings and credential
    // helpers, but not includes, URL rewrites, or remote helper selectors.
    let output = create_command("git")
        .current_dir(root)
        .args(["config", "--null", "--list"])
        .output()?;
    if !output.status.success() {
        return Err(GitnadoError::OperationFailed(
            "Cannot read Git transport settings".into(),
        ));
    }
    apply_settings(&output.stdout, cmd, url, token)
}

fn apply_settings(
    settings: &[u8],
    cmd: &mut crate::utils::GitCommand,
    url: &str,
    token: Option<&str>,
) -> Result<()> {
    let invalid = |_| GitnadoError::OperationFailed("Invalid Git transport settings".into());
    let mut count = 0;
    for entry in settings.split(|byte| *byte == 0) {
        let mut parts = entry.splitn(2, |byte| *byte == b'\n');
        let key = std::str::from_utf8(parts.next().unwrap_or_default()).map_err(invalid)?;
        let preserve = matches!(key, "core.sshcommand" | "core.askpass" | "ssh.variant")
            || key.starts_with("protocol.")
            || key.starts_with("credential.")
            || (key.starts_with("http.") && !key.ends_with(".followredirects"));
        if !preserve {
            continue;
        }
        let value = std::str::from_utf8(parts.next().unwrap_or(b"true")).map_err(invalid)?;
        cmd.env(format!("GIT_CONFIG_KEY_{count}"), key)
            .env(format!("GIT_CONFIG_VALUE_{count}"), value);
        count += 1;
    }
    cmd.env("GIT_CONFIG_COUNT", count.to_string());
    if let Some(token) = token.filter(|_| url.starts_with("https://")) {
        crate::utils::append_token_credential_helper(cmd, token, url, count);
    }
    Ok(())
}

// Let Git supply the negotiated ref updates on stdin. A tracking ref can be
// stale or absent, especially when the push URL differs from the fetch URL.
fn forward_pre_push(
    repo: &git2::Repository,
    isolated: &git2::Repository,
    cmd: &mut crate::utils::GitCommand,
    name: &str,
) -> Result<()> {
    let hook = crate::commands::hooks::resolve_hooks_dir(repo).join("pre-push");
    if !hook.is_file() {
        return Ok(());
    }
    let hooks = isolated.path().join("hooks");
    std::fs::create_dir_all(&hooks)?;
    let bridge = hooks.join("pre-push");
    std::fs::write(
        &bridge,
        r#"#!/bin/sh
unset GIT_DIR GIT_WORK_TREE GIT_OBJECT_DIRECTORY GIT_INDEX_FILE GIT_COMMON_DIR
unset GIT_CONFIG_PARAMETERS GIT_CONFIG_COUNT GIT_CONFIG_NOSYSTEM GIT_CONFIG_GLOBAL GITNADO_GIT_TOKEN GITNADO_GIT_USERNAME
cd "$GITNADO_PUSH_ROOT" || exit 1
test -x "$GITNADO_PUSH_HOOK" || exit 0
exec "$GITNADO_PUSH_HOOK" "$GITNADO_PUSH_REMOTE" "$2"
"#,
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&bridge, std::fs::Permissions::from_mode(0o700))?;
    }
    cmd.env("GITNADO_PUSH_ROOT", repo.workdir().unwrap_or(repo.path()))
        .env("GITNADO_PUSH_HOOK", hook)
        .env("GITNADO_PUSH_REMOTE", name);
    Ok(())
}

pub(super) fn publish(
    repo: &git2::Repository,
    name: &str,
    branch: &str,
    force: bool,
    credential: Option<super::PushCredential>,
    monitor: &TransferMonitor,
) -> Result<()> {
    // Older Git silently ignores GIT_CONFIG_GLOBAL and could rewrite the URL.
    super::super::require_transport_git(32, "Pushing SHA-256 branches")?;
    let root = repo.workdir().unwrap_or(repo.path());
    let remote = repo.find_remote(name)?;
    let reference = format!("refs/heads/{branch}");
    let oid = repo.refname_to_id(&reference)?;
    let url = destination(root, name)?;
    let mut fetch_specs = remote
        .refspecs()
        .filter(|spec| spec.direction() == git2::Direction::Fetch);
    let tracking = match fetch_specs.find(|spec| spec.src_matches(&reference)) {
        Some(spec) => Some(spec.transform(&reference)?),
        None => None,
    };
    let tracked = tracking
        .as_ref()
        .map(git2::Buf::as_str)
        .transpose()?
        .filter(|key| key.starts_with("refs/remotes/"));
    let previous = tracked.and_then(|key| repo.refname_to_id(key).ok());

    let temporary = tempfile::tempdir()?;
    let mut options = git2::RepositoryInitOptions::new();
    options
        .bare(true)
        .external_template(false)
        .object_format(git2::ObjectFormat::Sha256);
    let isolated = git2::Repository::init_opts(temporary.path(), &options)?;
    isolated.set_odb(&repo.odb()?)?;
    isolated.reference(&reference, oid, false, "snapshot local push ref")?;
    if repo.is_shallow() {
        std::fs::copy(
            repo.commondir().join("shallow"),
            isolated.path().join("shallow"),
        )?;
    }
    let mut cmd = create_command("git");
    cmd.current_dir(root)
        .env("GIT_DIR", isolated.path())
        .env("GIT_OBJECT_DIRECTORY", repo.commondir().join("objects"))
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            temporary.path().join("no-global-config"),
        )
        .args(["-c", "http.followRedirects=false", "push"]);
    let token = credential.and_then(|c| c.for_destination(&url));
    transport_settings(root, &mut cmd, &url, token.as_deref())?;
    // Keep the URL out of argv and the output log. Only the temporary
    // repository contains this destination; the source config is untouched.
    isolated.config()?.set_str("remote.destination.url", &url)?;
    if force {
        cmd.arg("--force");
    }
    cmd.args(["--", "destination", &format!("{reference}:{reference}")]);
    crate::commands::lfs::guard_lfs_upload(
        root.to_str().ok_or(GitnadoError::RepositoryNotOpen)?,
        Some(name),
    )?;
    forward_pre_push(repo, &isolated, &mut cmd, name)?;
    let output = run_push_command(cmd, monitor)?;
    if !output.status.success() {
        return Err(GitnadoError::OperationFailed(format!(
            "git push failed: {}",
            crate::commands::credentials::redact_credentials_in_text(
                String::from_utf8_lossy(&output.stderr).trim()
            )
        )));
    }
    // A concurrent fetch may already have moved this tracking ref.
    if let Some(key) = tracked {
        if let Some(old) = previous {
            let _ = repo.reference_matching(key, oid, true, old, "update by push");
        } else {
            let _ = repo.reference(key, oid, false, "update by push");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::remote::PushCredential;
    use std::io::Write;
    use std::process::Stdio;

    #[test]
    fn credentials_stay_on_the_selected_https_origin() {
        let token = |url: Option<&str>| PushCredential {
            token: "fixture".into(),
            url: url.map(String::from),
        };
        let target = "https://example.test/project";
        assert!(token(None).for_destination(target).is_some());
        assert!(token(Some(target)).for_destination(target).is_some());
        for source in [
            "git@Example.test:org/project",
            "ssh://git@example.test:2222/project",
        ] {
            assert_eq!(
                token(Some(source)).for_destination(target).as_deref(),
                Some("fixture")
            );
            assert!(token(Some(source))
                .for_destination("https://example.test:444/project")
                .is_none());
        }
        for source in [
            "http://example.test",
            "https://other.test",
            "https://example.test:444",
            "invalid",
        ] {
            assert!(token(Some(source)).for_destination(target).is_none());
        }
        assert!(token(Some(target)).for_destination("local").is_none());
    }

    #[test]
    fn scoped_helper_preserves_other_hosts_and_transport_policy() {
        let settings = b"credential.helper\n!f() { echo username=other; echo password=other; }; f\0protocol.file.allow\nnever\0core.askpass\nask\0http.sslverify\0http.followredirects\ntrue\0remote.destination.url\nignored\0";
        let directory = tempfile::tempdir().unwrap();
        for (destination, host, token, user, expected) in [
            ("example.test", "example.test", "fixture", "git", "fixture"),
            ("example.test", "other.test", "fixture", "other", "other"),
            (
                "bitbucket.org",
                "bitbucket.org",
                "oauth",
                "x-token-auth",
                "oauth",
            ),
            (
                "bitbucket.org",
                "bitbucket.org",
                "bbapp:alice:app:pass",
                "alice",
                "app:pass",
            ),
        ] {
            let mut cmd = create_command("git");
            cmd.env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .current_dir(directory.path())
                .args(["credential", "fill"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped());
            apply_settings(
                settings,
                &mut cmd,
                &format!("https://{destination}/project"),
                Some(token),
            )
            .unwrap();
            let mut child = cmd.spawn().unwrap();
            writeln!(child.stdin.take().unwrap(), "protocol=https\nhost={host}\n").unwrap();
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success());
            assert!(String::from_utf8_lossy(&out.stdout).contains(&format!("username={user}")));
            assert!(String::from_utf8_lossy(&out.stdout).contains(&format!("password={expected}")));
        }
        let mut cmd = create_command("git");
        apply_settings(settings, &mut cmd, "ssh://example.test", Some("fixture")).unwrap();
        let env: std::collections::HashMap<_, _> = cmd.get_envs().collect();
        assert!(!env.contains_key(std::ffi::OsStr::new("GITNADO_GIT_TOKEN")));
        assert_eq!(env[std::ffi::OsStr::new("GIT_CONFIG_COUNT")].unwrap(), "4");
        assert_eq!(
            env[std::ffi::OsStr::new("GIT_CONFIG_VALUE_2")].unwrap(),
            "ask"
        );
        assert!(apply_settings(b"\xff", &mut cmd, "", None).is_err());
        assert!(apply_settings(b"core.askpass\n\xff", &mut cmd, "", None).is_err());
    }

    #[test]
    fn rejects_ambiguous_destinations_and_unreadable_settings() {
        let _policy = crate::services::security::test_support::no_policy();
        for raw in [b"\xff".as_slice(), b"\n", b"one\ntwo\n", b"no newline"] {
            assert!(checked_url(true, raw).is_err());
        }
        assert!(checked_url(false, b"one\n").is_err());
        let root = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(root.path()).unwrap();
        assert!(destination(root.path(), "missing").is_err());
        repo.remote("origin", "one").unwrap();
        repo.config()
            .unwrap()
            .set_multivar("remote.origin.url", "^$", "two")
            .unwrap();
        assert!(destination(root.path(), "origin").is_err());
        std::fs::write(repo.path().join("config"), "[broken").unwrap();
        assert!(transport_settings(root.path(), &mut create_command("git"), "", None).is_err());
    }

    #[test]
    fn applies_policy_to_git_resolved_push_url() {
        let _policy = crate::services::security::test_support::offline();
        let root = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init(root.path()).unwrap();
        repo.remote("origin", "local-alias/project").unwrap();
        repo.config()
            .unwrap()
            .set_str("url.https://example.test/.pushInsteadOf", "local-alias/")
            .unwrap();
        assert!(matches!(
            destination(root.path(), "origin"),
            Err(GitnadoError::NetworkBlocked(_))
        ));
    }
}
