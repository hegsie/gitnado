//! Repository command handlers

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use tauri::{command, AppHandle, Emitter};

use crate::error::{GitnadoError, Result};
use crate::models::{Repository, RepositoryState};
use crate::utils::create_command;

/// Progress event payload for clone operations
#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneProgress {
    pub stage: String,
    pub received_objects: usize,
    pub total_objects: usize,
    pub indexed_objects: usize,
    pub received_bytes: usize,
    pub percent: u8,
}

/// Information about a partial clone's filter configuration
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CloneFilterInfo {
    pub is_partial_clone: bool,
    pub filter: Option<String>,
    pub promisor_remote: Option<String>,
}

fn has_reftable_refs(path: &Path) -> bool {
    // Git before 2.45 rejects the extension even for `git config --local`.
    // Read only this repository's config, without opening the repository.
    let dot_git = path.join(".git");
    let git_dir = if dot_git.is_file() {
        let Ok(pointer) = std::fs::read_to_string(&dot_git) else {
            return false;
        };
        let Some(target) = pointer.trim_end().strip_prefix("gitdir: ") else {
            return false;
        };
        path.join(target)
    } else if dot_git.is_dir() {
        dot_git
    } else {
        path.to_path_buf()
    };
    let common = std::fs::read_to_string(git_dir.join("commondir"))
        .map(|target| git_dir.join(target.trim_end()))
        .unwrap_or(git_dir);
    common.join("objects").is_dir()
        && git2::Config::open(&common.join("config"))
            .and_then(|config| config.get_string("extensions.refStorage"))
            .is_ok_and(|storage| storage.eq_ignore_ascii_case("reftable"))
}

/// Open an existing repository
#[command]
pub async fn open_repository(path: String) -> Result<Repository> {
    crate::utils::blocking_git(move || {
        let path = Path::new(&path);

        if !path.exists() {
            return Err(GitnadoError::RepositoryNotFound(path.display().to_string()));
        }

        let repo = match git2::Repository::open(path) {
            Ok(repo) => repo,
            Err(_) if has_reftable_refs(path) => {
                return Err(GitnadoError::OperationFailed(
                    "This repository uses reftable reference storage, which this version of Gitnado cannot open. Use Git 2.45 or newer to work with it, or consult Git's reference migration documentation before converting it to the files format.".into(),
                ));
            }
            Err(error) => return Err(error.into()),
        };
        // Hooks run without Gitnado; opening the repo is when a fixed hook
        // script can reach an existing install.
        crate::commands::agent_hooks::upgrade_managed_script_quietly(&repo);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Unknown".to_string());

        let head = repo.head().ok();
        let head_ref = head.as_ref().map(|h| {
            h.shorthand()
                .ok()
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    h.target()
                        .map(|t| t.to_string()[..7].to_string())
                        .unwrap_or_default()
                })
        });
        let detached_head_oid = detached_head_oid(&repo, head.as_ref())?;

        // Detect shallow and partial clone status
        let is_shallow = repo.is_shallow();
        let (is_partial_clone, clone_filter) = detect_partial_clone_status(&repo);

        Ok(Repository {
            path: path.display().to_string(),
            name,
            is_valid: true,
            is_bare: repo.is_bare(),
            head_ref,
            detached_head_oid,
            state: RepositoryState::from(repo.state()),
            is_shallow,
            is_partial_clone,
            clone_filter,
        })
    })
    .await
}

/// Validate a clone URL: reject values that could be parsed as a CLI flag, and
/// require a recognizable scheme. This is critical defense against
/// `--upload-pack=`/`--config=` style argument injection when the URL is
/// passed to `git clone`.
fn validate_clone_url(url: &str) -> Result<()> {
    if url.is_empty() {
        return Err(GitnadoError::Custom("Clone URL is empty".into()));
    }
    // Leading-`-` and CR/LF are the universal CLI-safety rejections. Reuse
    // the shared helper so this stays consistent with every other git-CLI
    // entrypoint in the codebase.
    crate::utils::reject_flag_like(url, "Clone URL")?;
    let lower = url.to_ascii_lowercase();
    let has_scheme = lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("ssh://")
        || lower.starts_with("git://")
        || lower.starts_with("file://");
    // Accept SCP-style refs of the form `[user@]host:path`. The standard form
    // is `user@host:path` but git also allows the `@` to be omitted
    // (`host:path`). To stay unambiguous on Windows, we explicitly reject
    // values that look like a drive-letter path (`C:/...`, `C:\...`).
    let looks_like_scp = !has_scheme && {
        let first_colon = url.find(':');
        let first_slash = url.find('/');
        match first_colon {
            None => false,
            Some(colon_idx) => {
                // Reject Windows drive-letter paths: single ASCII letter then ':'
                // optionally followed by '/' or '\\'. Treat as a local path,
                // not an SCP URL.
                let drive_letter = colon_idx == 1
                    && url
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_alphabetic())
                        .unwrap_or(false);
                if drive_letter {
                    false
                } else {
                    // host part (before ':') must be non-empty and not contain '/'
                    let host = &url[..colon_idx];
                    // Reject `scheme://` patterns where the char after ':' is
                    // also '/' — that's a URI scheme, not SCP form.
                    let after_colon = url.as_bytes().get(colon_idx + 1).copied();
                    !host.is_empty()
                        && !host.contains('/')
                        && after_colon != Some(b'/')
                        && first_slash.map(|s| s > colon_idx).unwrap_or(true)
                }
            }
        }
    };
    if !has_scheme && !looks_like_scp {
        return Err(GitnadoError::Custom(format!(
            "Unsupported clone URL scheme: {}",
            url
        )));
    }
    Ok(())
}

/// Build the `git clone` invocation used by the CLI fallback path.
///
/// The token is deliberately NOT spliced into the URL. An argv is world
/// readable in the process list for the whole life of the clone, and git
/// echoes the URL back in its own error text, which the clone dialog renders.
/// It is handed to git out of band instead, through a one-shot credential
/// helper that reads it from the child's environment — the same mechanism the
/// force-push path in remote.rs uses. As a side effect the token no longer has
/// to survive URL syntax, so one containing `/`, `@` or `:` works.
#[allow(clippy::too_many_arguments)]
fn build_clone_command(
    url: &str,
    dest: &Path,
    bare: bool,
    branch: Option<&str>,
    depth: Option<u32>,
    filter: Option<&str>,
    single_branch: bool,
    recurse_submodules: bool,
    token: Option<&str>,
) -> crate::utils::GitCommand {
    // `create_command` is what pins `LC_ALL=C`. That is not cosmetic here:
    // `parse_cli_clone_progress` matches git's English stage names
    // ("Receiving objects", "Resolving deltas"). Under a localized git those
    // strings are translated, every stderr line parses as `None`, and a
    // shallow, partial or single-branch clone sits at 0% until it finishes.
    // It also suppresses the Windows console window and the credential prompt,
    // the way every other git shell-out in the app does.
    let mut cmd = create_command("git");
    cmd.arg("clone");

    // `--progress` is not cosmetic either: git only writes transfer progress to
    // stderr when stderr is a terminal, and here it is a pipe — without the
    // flag the clone reports nothing at all until it exits.
    cmd.arg("--progress");

    if let Some(depth_val) = depth {
        cmd.arg("--depth").arg(depth_val.to_string());
    }

    if let Some(filter_spec) = filter {
        cmd.arg("--filter").arg(filter_spec);
    }

    if single_branch {
        cmd.arg("--single-branch");
    }

    if recurse_submodules {
        cmd.arg("--recurse-submodules");
    }

    if bare {
        cmd.arg("--bare");
    }

    if let Some(branch) = branch {
        cmd.arg("--branch").arg(branch);
    }

    // `--` prevents URL/path from being parsed as a flag
    // (defense against `--upload-pack=` style injection).
    cmd.arg("--");
    cmd.arg(url);
    cmd.arg(dest);

    // Only HTTPS can consume a token; the previous in-URL form was gated the
    // same way, so an ssh:// or git:// clone keeps using the user's own
    // credentials exactly as before.
    if let (Some(token_value), true) = (token, url.starts_with("https://")) {
        // The same username rules as the git2 path: `git` for every provider
        // that ignores the username, and Bitbucket's app-password split or
        // `x-token-auth` where it does not.
        let (username, password) =
            crate::services::credentials_service::token_credential_for(url, None, token_value);
        cmd.env("GITNADO_CLONE_USERNAME", username);
        cmd.env("GITNADO_CLONE_TOKEN", password);
        // Two entries: the empty helper resets the list, so the token the
        // caller gave us wins outright the way in-URL credentials did. Without
        // the reset, a system helper holding a stale credential for the same
        // host would answer first and the clone would fail where it used to
        // succeed. Nothing is set when we have no token, so the user's own
        // helper is untouched on every other clone.
        cmd.env("GIT_CONFIG_COUNT", "2");
        cmd.env("GIT_CONFIG_KEY_0", "credential.helper");
        cmd.env("GIT_CONFIG_VALUE_0", "");
        cmd.env("GIT_CONFIG_KEY_1", "credential.helper");
        // Both halves come from the environment, never from argv: a
        // username can be a real account name (Bitbucket app passwords) and
        // is as private as the password beside it.
        cmd.env(
            "GIT_CONFIG_VALUE_1",
            "!f() { echo \"username=$GITNADO_CLONE_USERNAME\"; echo \"password=$GITNADO_CLONE_TOKEN\"; }; f",
        );
    }

    cmd
}

/// Wrap git's stderr in the error the clone dialog displays, with any
/// credentials embedded in a URL stripped first.
fn clone_failed(stderr: &str) -> GitnadoError {
    GitnadoError::Custom(format!(
        "git clone failed: {}",
        crate::commands::credentials::redact_credentials_in_text(stderr.trim())
    ))
}

/// Detect if a repository is a partial clone and extract the filter
fn detect_partial_clone_status(repo: &git2::Repository) -> (bool, Option<String>) {
    let config = match repo.config() {
        Ok(c) => c,
        Err(_) => return (false, None),
    };

    // Check extensions.partialClone
    let has_partial = config.get_bool("extensions.partialClone").unwrap_or(false);

    // Check remote.origin.promisor
    let has_promisor = config.get_bool("remote.origin.promisor").unwrap_or(false);

    if has_partial || has_promisor {
        let filter = config.get_string("remote.origin.partialclonefilter").ok();
        (true, filter)
    } else {
        (false, None)
    }
}

/// The commit a detached HEAD points at — a tag or commit checkout, or an
/// interrupted rebase/bisect. Takes the already-resolved HEAD instead of
/// re-reading it: an unborn HEAD does not resolve, so asking for it again would
/// turn opening a freshly initialised repository into an error.
fn detached_head_oid(
    repo: &git2::Repository,
    head: Option<&git2::Reference<'_>>,
) -> Result<Option<String>> {
    match head {
        Some(head) if repo.head_detached()? => Ok(head.target().map(|oid| oid.to_string())),
        _ => Ok(None),
    }
}

/// Set when the user cancels an in-flight clone.
///
/// A single flag is sufficient: the clone dialog runs one clone at a time and
/// blocks further input while it is in flight. Cleared at the start of every
/// clone so a stale cancellation cannot kill the next one.
static CLONE_CANCELLED: AtomicBool = AtomicBool::new(false);

/// Request cancellation of the in-flight clone.
///
/// Without this a clone against an unreachable host, a hung connection, or an
/// SSH remote waiting on interactive auth left the modal permanently locked —
/// Cancel was disabled and Escape/overlay dismissal was refused, so restarting
/// the app was the only way out.
#[command]
pub async fn cancel_clone() -> Result<()> {
    CLONE_CANCELLED.store(true, Ordering::SeqCst);
    Ok(())
}

/// Parse the `(received/total)` group of a `git clone --progress` line.
fn parse_progress_counts(rest: &str) -> Option<(usize, usize)> {
    let open = rest.find('(')?;
    let close = rest[open..].find(')')? + open;
    let (a, b) = rest[open + 1..close].split_once('/')?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// Parse the transferred size that follows the count group, e.g. the
/// `1.50 MiB` of `Receiving objects:  50% (500/1000), 1.50 MiB | 3.00 MiB/s`.
/// Returns 0 when the line carries no size (git omits it before the first
/// bytes arrive, and always for `Resolving deltas`).
fn parse_progress_bytes(rest: &str) -> usize {
    let Some(idx) = rest.find("), ") else {
        return 0;
    };
    let mut tokens = rest[idx + 3..].split_whitespace();
    let Some(value) = tokens.next().and_then(|v| v.parse::<f64>().ok()) else {
        return 0;
    };
    let unit = tokens.next().unwrap_or("bytes");
    let multiplier = match unit.trim_end_matches(',') {
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "KiB" => 1024.0,
        // `bytes` and the bare `B` git uses in some locales
        _ => 1.0,
    };
    (value * multiplier) as usize
}

/// Turn one `git clone --progress` stderr line into a `CloneProgress`.
///
/// Percentages are mapped onto the same 0-80 (receiving) / 80-100 (indexing)
/// bands the git2 clone path uses, so the dialog's bar behaves identically
/// whichever path performed the clone. Lines that are not progress reports —
/// `Cloning into 'x'...`, `fatal: ...` — yield `None`.
fn parse_cli_clone_progress(line: &str) -> Option<CloneProgress> {
    let line = line.trim();
    let line = line.strip_prefix("remote: ").unwrap_or(line);
    let (name, rest) = line.split_once(':')?;
    let name = name.trim();
    let rest = rest.trim();

    let percent_in_phase = rest
        .split('%')
        .next()
        .and_then(|p| p.trim().parse::<u32>().ok());
    let (count, total) = parse_progress_counts(rest).unwrap_or((0, 0));

    match name {
        "Receiving objects" => {
            let pct = percent_in_phase?.min(100);
            Some(CloneProgress {
                stage: "Receiving objects".to_string(),
                received_objects: count,
                total_objects: total,
                indexed_objects: 0,
                received_bytes: parse_progress_bytes(rest),
                percent: (pct * 80 / 100) as u8,
            })
        }
        "Resolving deltas" => {
            let pct = percent_in_phase?.min(100);
            Some(CloneProgress {
                stage: "Resolving deltas".to_string(),
                received_objects: count,
                total_objects: total,
                indexed_objects: count,
                received_bytes: 0,
                percent: (80 + pct * 20 / 100) as u8,
            })
        }
        // Remote-side work: there is nothing local to count yet, so these move
        // the label rather than the bar.
        "Counting objects" | "Compressing objects" => Some(CloneProgress {
            stage: name.to_string(),
            received_objects: 0,
            total_objects: 0,
            indexed_objects: 0,
            received_bytes: 0,
            percent: 0,
        }),
        _ => None,
    }
}

/// Drain `git clone`'s stderr, emitting a `CloneProgress` for every progress
/// update it reports, and return the full text for the failure message.
///
/// Draining is mandatory (an unread pipe deadlocks the child once its buffer
/// fills); parsing while draining is what gives shallow/partial/single-branch
/// clones the progress the git2 path already has.
pub(super) fn drain_clone_stderr<R: std::io::Read>(
    mut pipe: R,
    mut emit: impl FnMut(CloneProgress),
) -> String {
    // Bytes, not read_to_string: git may emit a non-UTF-8 path or remote
    // message, and read_to_string aborts on the first invalid sequence —
    // leaving the pipe undrained (the very deadlock this exists to prevent)
    // and the error lost.
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    // Offset of the first not-yet-parsed byte. `buf` is never drained, so the
    // complete text survives for `git clone failed: {stderr}`.
    let mut parsed_from = 0usize;
    let mut last_emitted: Option<(String, u8)> = None;
    let mut max_bytes = 0usize;

    loop {
        let read = match pipe.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            // A signal can interrupt a blocking read on a pipe. The
            // `read_to_end` this loop replaced retried in that case; breaking
            // instead would silently freeze the progress bar for the rest of
            // the clone and truncate the text `git clone failed: {stderr}` is
            // built from.
            Err(ref e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        buf.extend_from_slice(&chunk[..read]);

        // git overwrites an in-place progress update with `\r` and terminates a
        // finished phase with `\n`; a trailing partial segment stays buffered
        // until its terminator arrives with a later chunk.
        let mut segment_start = parsed_from;
        for i in parsed_from..buf.len() {
            if buf[i] != b'\r' && buf[i] != b'\n' {
                continue;
            }
            let segment = String::from_utf8_lossy(&buf[segment_start..i]).into_owned();
            segment_start = i + 1;

            let Some(mut progress) = parse_cli_clone_progress(&segment) else {
                continue;
            };
            // Carry the transferred size forward so later phases report what
            // was downloaded instead of `0 B`.
            max_bytes = max_bytes.max(progress.received_bytes);
            progress.received_bytes = max_bytes;

            // Same "only emit when it changed" discipline as the git2 callback,
            // so a percent repeated across refreshes is not re-broadcast.
            let key = (progress.stage.clone(), progress.percent);
            if last_emitted.as_ref() == Some(&key) {
                continue;
            }
            last_emitted = Some(key);
            emit(progress);
        }
        parsed_from = segment_start;
    }

    String::from_utf8_lossy(&buf).into_owned()
}

/// How polling a spawned `git clone` ended.
enum CloneOutcome {
    Finished(std::process::ExitStatus),
    Cancelled,
    TimedOut,
    WaitFailed(String),
}

/// Poll a spawned `git clone` to completion, honouring a cancellation or a
/// deadline only for as long as the child is genuinely still running.
///
/// The reap comes FIRST, before the cancel flag and before the deadline, and
/// the sleep comes last. This poll sleeps 100ms between iterations, so a clone
/// that exited during a sleep — followed by a Cancel click, or a deadline that
/// lapsed, before the loop woke — was reported as cancelled or timed out on
/// the next iteration even though it had finished: `kill` was a no-op on the
/// exited child, the real exit status was thrown away, and
/// [`finish_clone_poll`] then DELETED the completed checkout as if it were a
/// partial one. `remote::poll_push_child` polls the same way.
///
/// `cancelled` is `CLONE_CANCELLED` in production; it is a parameter so the
/// ordering can be tested without touching global state.
fn poll_clone_child(
    child: &mut std::process::Child,
    cancelled: &AtomicBool,
    deadline: Option<std::time::Instant>,
) -> CloneOutcome {
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return CloneOutcome::Finished(status),
            Ok(None) => {}
            Err(e) => return CloneOutcome::WaitFailed(e.to_string()),
        }

        if cancelled.load(Ordering::Relaxed) {
            return CloneOutcome::Cancelled;
        }

        if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
            return CloneOutcome::TimedOut;
        }

        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// The exit status to carry on with, or the error for an abnormal outcome.
///
/// Single exit path for every abnormal outcome: kill and reap the child, then
/// clear the PARTIAL destination — returning early without killing would leave
/// an orphaned git process still writing into that directory. A finished clone
/// keeps its checkout: that directory is the user's clone, and deleting it is
/// the harm the old poll ordering caused when a clone that had already
/// succeeded was misreported as cancelled or timed out.
fn finish_clone_poll(
    child: &mut std::process::Child,
    dest_path: &Path,
    outcome: CloneOutcome,
) -> Result<std::process::ExitStatus> {
    let abnormal = match outcome {
        CloneOutcome::Finished(status) => return Ok(status),
        abnormal => abnormal,
    };

    let _ = child.kill();
    // The poll reads the cancel flag and the clock AFTER `try_wait` says the
    // child is still running, so a clone that exits between those two reads
    // is killed here to no effect and reaped as what it really was. Reaping
    // first shrank that window from the 100ms sleep to a few instructions;
    // it did not close it. The status the reap returns is the truth: a
    // `success()` is a clone that completed, and its checkout is the user's
    // — not a partial one to clear.
    if let Ok(status) = child.wait() {
        if status.success() {
            return Ok(status);
        }
    }
    let _ = std::fs::remove_dir_all(dest_path);

    Err(match abnormal {
        // The variant every other cancellable operation returns: the frontend
        // recognises its code (`isOperationCancelled`) as the user's own click
        // rather than a failure to paint red. `Custom("Clone cancelled")`
        // reached the dialog as `CUSTOM_ERROR`, which is a failure.
        CloneOutcome::Cancelled => GitnadoError::OperationCancelled,
        CloneOutcome::TimedOut => {
            GitnadoError::OperationTimeout("Clone operation timed out".to_string())
        }
        CloneOutcome::WaitFailed(e) => {
            GitnadoError::Custom(format!("Failed to wait for git: {}", e))
        }
        CloneOutcome::Finished(_) => unreachable!("handled above"),
    })
}

/// Run a prepared CLI `git clone` to completion, killing it on a cancel or a
/// lapsed deadline, and report the run to the Output panel.
///
/// The child is spawned rather than run through `GitCommand::output()` so a
/// cancellation can kill it — which means `output()` never reports it. Without
/// the explicit `report_run` here the `--depth`/`--filter`/`--single-branch`
/// clone, the one shell-out whose exact argv matters most when it fails, was
/// the one that never reached the panel: the user got `git clone failed:
/// <stderr>` and never saw the invocation. Reported on both the success and
/// the failure path; stdout is discarded (git clone writes its progress and
/// its failure reason to stderr), so the entry carries stderr only.
///
/// stderr is drained on its own thread: leaving a piped stream unread
/// deadlocks the child once the pipe buffer fills on a large clone.
///
/// `cancelled` is `CLONE_CANCELLED` in production; it is a parameter so the
/// run can be tested without touching global state.
fn run_clone_command(
    mut cmd: crate::utils::GitCommand,
    dest_path: &Path,
    cancelled: &AtomicBool,
    deadline: Option<std::time::Instant>,
    emit_progress: impl Fn(CloneProgress) + Send + 'static,
) -> Result<()> {
    let started = std::time::Instant::now();

    cmd.stdout(std::process::Stdio::null());
    cmd.stderr(std::process::Stdio::piped());

    let mut child = cmd
        .spawn()
        .map_err(|e| GitnadoError::Custom(format!("Failed to execute git command: {}", e)))?;

    let stderr_pipe = child.stderr.take();
    let stderr_reader = std::thread::spawn(move || {
        if let Some(pipe) = stderr_pipe {
            drain_clone_stderr(pipe, emit_progress)
        } else {
            String::new()
        }
    });

    let outcome = poll_clone_child(&mut child, cancelled, deadline);

    // The drain thread is joined on BOTH paths: `finish_clone_poll` has
    // already killed and reaped the child on an abnormal one, so the pipe is
    // at EOF and this returns straight away.
    let status = match finish_clone_poll(&mut child, dest_path, outcome) {
        Ok(status) => status,
        Err(e) => {
            let _ = stderr_reader.join();
            return Err(e);
        }
    };

    let stderr = stderr_reader.join().unwrap_or_default();

    cmd.report_run(
        started,
        &std::process::Output {
            status,
            stdout: Vec::new(),
            stderr: stderr.clone().into_bytes(),
        },
    );

    if !status.success() {
        return Err(clone_failed(&stderr));
    }
    Ok(())
}

/// Clone a repository with progress reporting
#[allow(clippy::too_many_arguments)]
#[command]
pub async fn clone_repository(
    app: AppHandle,
    url: String,
    path: String,
    bare: Option<bool>,
    branch: Option<String>,
    token: Option<String>,
    depth: Option<u32>,
    filter: Option<String>,
    single_branch: Option<bool>,
    recurse_submodules: Option<bool>,
    timeout_secs: Option<u64>,
) -> Result<Repository> {
    // A cancellation requested against a previous clone must not kill this one.
    CLONE_CANCELLED.store(false, Ordering::SeqCst);

    validate_clone_url(&url)?;
    // Offline mode / remote allowlist, enforced backend-side as well as in the
    // frontend gate so a call site that forgets it still cannot reach out.
    crate::services::security::guard_remote_url(&url)?;
    // `--branch` and `--filter` consume the next argv as their value, so a
    // value starting with `-` is not a flag injection today. We reject them
    // anyway as defense in depth: a future refactor toward
    // `--branch=<value>` style would otherwise re-introduce flag injection.
    if let Some(ref b) = branch {
        if b.starts_with('-') || b.contains('\n') || b.contains('\r') {
            return Err(GitnadoError::Custom(
                "Branch name must not start with '-' or contain newlines".into(),
            ));
        }
    }
    if let Some(ref f) = filter {
        if f.starts_with('-') || f.contains('\n') || f.contains('\r') {
            return Err(GitnadoError::Custom(
                "Filter spec must not start with '-' or contain newlines".into(),
            ));
        }
    }
    let do_clone = async {
        let dest_path = std::path::PathBuf::from(&path);
        let url_clone = url.clone();
        let bare = bare.unwrap_or(false);
        let app_for_progress = app.clone();
        let token_clone = token.clone();

        // Use git CLI when features unsupported by git2 are requested
        let single_branch = single_branch.unwrap_or(false);
        let recurse_submodules = recurse_submodules.unwrap_or(false);
        let needs_cli = depth.is_some() || filter.is_some() || single_branch || recurse_submodules;

        if needs_cli {
            // git2 doesn't support --depth, --filter, --single-branch, or --recurse-submodules, so fall back to git CLI
            let result = tokio::task::spawn_blocking(move || {
                let cmd = build_clone_command(
                    &url_clone,
                    &dest_path,
                    bare,
                    branch.as_deref(),
                    depth,
                    filter.as_deref(),
                    single_branch,
                    recurse_submodules,
                    token_clone.as_deref(),
                );

                // The timeout is enforced HERE as well as by the outer
                // tokio::time::timeout. That one only drops the future — this
                // blocking task, and the git process it spawned, would keep
                // running unattended after the caller gave up.
                let deadline = timeout_secs
                    .filter(|secs| *secs > 0)
                    .map(|secs| std::time::Instant::now() + std::time::Duration::from_secs(secs));

                run_clone_command(
                    cmd,
                    &dest_path,
                    &CLONE_CANCELLED,
                    deadline,
                    move |progress| {
                        let _ = app_for_progress.emit("clone-progress", progress);
                    },
                )?;

                git2::Repository::open(&dest_path)
                    .map_err(|e| GitnadoError::Custom(format!("Failed to open cloned repo: {}", e)))
            })
            .await
            .map_err(|e| GitnadoError::Custom(format!("Clone task failed: {}", e)))?;

            let repo = result?;
            let path = Path::new(&path);

            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Unknown".to_string());

            let head = repo.head().ok();
            let head_ref = head.as_ref().map(|h| {
                h.shorthand()
                    .ok()
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            });
            let detached_head_oid = detached_head_oid(&repo, head.as_ref())?;

            // Emit completion
            let _ = app.emit(
                "clone-progress",
                CloneProgress {
                    stage: "Complete".to_string(),
                    received_objects: 0,
                    total_objects: 0,
                    indexed_objects: 0,
                    received_bytes: 0,
                    percent: 100,
                },
            );

            let is_shallow = repo.is_shallow();
            let (is_partial_clone, clone_filter) = detect_partial_clone_status(&repo);

            Ok(Repository {
                path: path.display().to_string(),
                name,
                is_valid: true,
                is_bare: repo.is_bare(),
                head_ref,
                detached_head_oid,
                state: RepositoryState::from(repo.state()),
                is_shallow,
                is_partial_clone,
                clone_filter,
            })
        } else {
            // Full clone: use git2 RepoBuilder with progress callbacks
            //
            // Declared out here, not inside the blocking closure: the error arm
            // below needs it, and libgit2 reports a deadline abort as the same
            // generic error a user cancellation produces.
            let timed_out = Arc::new(AtomicBool::new(false));
            let timed_out_cb = Arc::clone(&timed_out);
            let result = tokio::task::spawn_blocking(move || {
                let mut builder = git2::build::RepoBuilder::new();

                if bare {
                    builder.bare(true);
                }

                if let Some(ref branch) = branch {
                    builder.branch(branch);
                }

                // Set up fetch options with credentials and progress callbacks
                let mut fetch_opts = git2::FetchOptions::new();

                // Use CredentialsHelper to get callbacks with authentication support
                let mut callbacks =
                    crate::services::CredentialsHelper::new_with_token(token_clone).get_callbacks();

                // Track last emitted percent to avoid spamming events
                let last_percent = Arc::new(AtomicUsize::new(0));
                let last_percent_clone = Arc::clone(&last_percent);
                let app_clone = app_for_progress;

                let deadline = timeout_secs
                    .filter(|secs| *secs > 0)
                    .map(|secs| std::time::Instant::now() + std::time::Duration::from_secs(secs));

                callbacks.transfer_progress(move |stats| {
                    // Returning false aborts the transfer — the only cancellation
                    // point libgit2 offers.
                    if CLONE_CANCELLED.load(Ordering::Relaxed) {
                        return false;
                    }

                    // Same reason the CLI path polls its own deadline: the outer
                    // tokio::time::timeout only drops the future, so without this
                    // the transfer keeps running after the caller gave up.
                    if deadline.is_some_and(|d| std::time::Instant::now() >= d) {
                        timed_out_cb.store(true, Ordering::Relaxed);
                        return false;
                    }

                    let total = stats.total_objects();
                    let received = stats.received_objects();
                    let indexed = stats.indexed_objects();

                    // Calculate percent (receiving is 0-80%, indexing is 80-100%)
                    let percent = if total == 0 {
                        0
                    } else if received < total {
                        // Receiving phase: 0-80%
                        (received * 80 / total) as u8
                    } else {
                        // Indexing phase: 80-100%
                        80 + (indexed * 20 / total) as u8
                    };

                    // Only emit if percent changed
                    let prev = last_percent_clone.swap(percent as usize, Ordering::Relaxed);
                    if prev != percent as usize {
                        let stage = if received < total {
                            "Receiving objects"
                        } else {
                            "Indexing objects"
                        };

                        let progress = CloneProgress {
                            stage: stage.to_string(),
                            received_objects: received,
                            total_objects: total,
                            indexed_objects: indexed,
                            received_bytes: stats.received_bytes(),
                            percent,
                        };

                        let _ = app_clone.emit("clone-progress", progress);
                    }

                    true
                });

                fetch_opts.remote_callbacks(callbacks);
                builder.fetch_options(fetch_opts);

                builder.clone(&url_clone, &dest_path)
            })
            .await
            .map_err(|e| GitnadoError::Custom(format!("Clone task failed: {}", e)))?;

            let repo = match result {
                Ok(repo) => repo,
                Err(e) => {
                    // libgit2 surfaces a cancelled transfer as a generic error;
                    // report it as the cancellation it was and clear the partial
                    // checkout so a retry does not hit an occupied destination.
                    if CLONE_CANCELLED.load(Ordering::Relaxed) {
                        let _ = std::fs::remove_dir_all(Path::new(&path));
                        return Err(GitnadoError::OperationCancelled);
                    }
                    // A deadline abort leaves exactly the same partial checkout
                    // a cancellation does, and reported it as a bare libgit2
                    // error with the directory still on disk — so the retry the
                    // message invites failed at "destination already exists",
                    // with nothing saying the first attempt had timed out.
                    if timed_out.load(Ordering::Relaxed) {
                        let _ = std::fs::remove_dir_all(Path::new(&path));
                        return Err(GitnadoError::OperationTimeout(
                            "Clone operation timed out".to_string(),
                        ));
                    }
                    return Err(e.into());
                }
            };

            // git runs post-checkout after a clone checks out the initial
            // working tree (old-ref = all-zeros, flag = 1). The shallow/CLI
            // clone path above runs it natively via `git clone`; the git2 path
            // does not, so run it here. Non-blocking.
            if !bare {
                let new_head = crate::commands::hooks::head_oid_string(&repo);
                crate::commands::hooks::run_post_checkout(
                    &repo,
                    crate::utils::zero_oid_str(&repo),
                    &new_head,
                    true,
                );
            }

            let path = Path::new(&path);

            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "Unknown".to_string());

            let head = repo.head().ok();
            let head_ref = head.as_ref().map(|h| {
                h.shorthand()
                    .ok()
                    .map(|s| s.to_string())
                    .unwrap_or_default()
            });
            let detached_head_oid = detached_head_oid(&repo, head.as_ref())?;

            // Emit completion
            let _ = app.emit(
                "clone-progress",
                CloneProgress {
                    stage: "Complete".to_string(),
                    received_objects: 0,
                    total_objects: 0,
                    indexed_objects: 0,
                    received_bytes: 0,
                    percent: 100,
                },
            );

            Ok(Repository {
                path: path.display().to_string(),
                name,
                is_valid: true,
                is_bare: repo.is_bare(),
                head_ref,
                detached_head_oid,
                state: RepositoryState::from(repo.state()),
                is_shallow: false, // Full clone via git2 is never shallow
                is_partial_clone: false,
                clone_filter: None,
            })
        }
    };

    if let Some(secs) = timeout_secs {
        if secs > 0 {
            match tokio::time::timeout(std::time::Duration::from_secs(secs), do_clone).await {
                Ok(result) => result,
                Err(_) => Err(GitnadoError::OperationTimeout(
                    "Clone operation timed out".to_string(),
                )),
            }
        } else {
            do_clone.await
        }
    } else {
        do_clone.await
    }
}

/// Get clone filter info for a repository (partial clone detection)
#[command]
pub async fn get_clone_filter_info(path: String) -> Result<CloneFilterInfo> {
    let path_clone = path.clone();
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(&path_clone).map_err(|e| {
            GitnadoError::RepositoryNotFound(format!("Failed to open repository: {}", e))
        })?;

        let config = repo.config().map_err(|e| {
            GitnadoError::Custom(format!("Failed to read repository config: {}", e))
        })?;

        // Check for remote.<name>.promisor = true and remote.<name>.partialclonefilter
        // Git stores partial clone info in the config as:
        //   remote.<name>.promisor = true
        //   remote.<name>.partialclonefilter = <filter-spec>
        // Also check extensions.partialClone for the promisor remote name

        let promisor_remote = config
            .get_string("extensions.partialClone")
            .ok()
            .or_else(|| {
                // Fall back to checking if origin is a promisor remote
                config
                    .get_bool("remote.origin.promisor")
                    .ok()
                    .and_then(|is_promisor| {
                        if is_promisor {
                            Some("origin".to_string())
                        } else {
                            None
                        }
                    })
            });

        let filter = if let Some(ref remote_name) = promisor_remote {
            let key = format!("remote.{}.partialclonefilter", remote_name);
            config.get_string(&key).ok()
        } else {
            None
        };

        let is_partial_clone = promisor_remote.is_some();

        Ok(CloneFilterInfo {
            is_partial_clone,
            filter,
            promisor_remote,
        })
    })
    .await
}

/// List all tracked files in the repository
#[command]
pub async fn list_tracked_files(path: String) -> Result<Vec<String>> {
    let path_clone = path.clone();
    crate::utils::blocking_git(move || {
        let output = crate::utils::hide_console_window(&mut std::process::Command::new("git"))
            .arg("-C")
            .arg(&path_clone)
            .arg("ls-files")
            .output()
            .map_err(|e| GitnadoError::Custom(format!("Failed to execute git ls-files: {}", e)))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(GitnadoError::Custom(format!(
                "git ls-files failed: {}",
                stderr.trim()
            )));
        }

        let files = String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(String::from)
            .collect();
        Ok(files)
    })
    .await
}

pub(super) fn git_at_least_2(version: &str, required_minor: u32) -> bool {
    let Some(version) = version.strip_prefix("git version ") else {
        return false;
    };
    let mut parts = version.split('.');
    let major = parts.next().and_then(|part| part.parse::<u32>().ok());
    let minor = parts.next().and_then(|part| part.parse::<u32>().ok());
    matches!((major, minor), (Some(major), Some(minor)) if major > 2 || (major == 2 && minor >= required_minor))
}

fn require_sha256_git(version: std::io::Result<std::process::Output>) -> Result<()> {
    let unavailable = || {
        GitnadoError::Custom(
            "SHA-256 repositories require Git 2.29 or newer. Install or update Git first.".into(),
        )
    };
    let version = version.map_err(|_| unavailable())?;
    if !version.status.success() || !git_at_least_2(&String::from_utf8_lossy(&version.stdout), 29) {
        return Err(unavailable());
    }
    Ok(())
}

fn claim_initialization(path: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    let name = path.join(".gitnado-init.lock");
    let file = match std::fs::File::create_new(&name) {
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => std::fs::File::options()
            .read(true)
            .write(true)
            .open(&name)?,
        result => result?,
    };
    lock_initializer(file, &name)
}

fn lock_initializer(file: std::fs::File, name: &Path) -> std::io::Result<tempfile::NamedTempFile> {
    // The OS releases this lock on exit, even if a crash leaves the file behind.
    file.try_lock()?;
    // A previous owner may have unlinked the file between open and try_lock.
    // Never claim a replaced path, symlink or nonempty user file.
    if !name.symlink_metadata()?.is_file()
        || file.metadata()?.len() != 0
        || same_file::Handle::from_file(file.try_clone()?)? != same_file::Handle::from_path(name)?
    {
        return Err(std::io::Error::other("Cannot claim .gitnado-init.lock"));
    }
    Ok(tempfile::NamedTempFile::from_parts(
        file,
        tempfile::TempPath::try_from_path(name)?,
    ))
}

/// Initialize a new repository
#[command]
pub async fn init_repository(
    path: String,
    bare: Option<bool>,
    initial_branch: Option<String>,
    object_format: Option<String>,
) -> Result<Repository> {
    crate::utils::blocking_git(move || {
        let path = Path::new(&path);

        let mut opts = git2::RepositoryInitOptions::new();
        opts.bare(bare.unwrap_or(false));
        let selected = if let Some(format) = object_format.as_deref() {
            let selected = match format {
                "sha1" => git2::ObjectFormat::Sha1,
                "sha256" => git2::ObjectFormat::Sha256,
                _ => {
                    return Err(GitnadoError::Custom(format!(
                        "Unsupported object format: {format}"
                    )))
                }
            };
            if selected == git2::ObjectFormat::Sha256 {
                require_sha256_git(create_command("git").arg("--version").output())?;
            }
            opts.object_format(selected);
            Some(selected)
        } else {
            None
        };

        // libgit2 writes the initial_head into HEAD verbatim and validates nothing,
        // so a bad name here would produce a repository git itself cannot use.
        // Reject it before anything is created on disk. An absent or blank value
        // leaves initial_head unset so libgit2 keeps honouring the user's
        // `init.defaultBranch` git config.
        if let Some(branch) = initial_branch
            .as_deref()
            .map(str::trim)
            .filter(|b| !b.is_empty())
        {
            // libgit2 only prefixes `refs/heads/` when the name does NOT already
            // start with `refs/` — otherwise it uses it verbatim. Validating
            // `refs/heads/{branch}` unconditionally would therefore check a
            // different ref than the one written: `refs/tags/v1` would pass and
            // then point HEAD outside the branch namespace. Build the exact ref
            // libgit2 will use, require it to be a branch, and pass that.
            let full_ref = if branch.starts_with("refs/") {
                branch.to_string()
            } else {
                format!("refs/heads/{}", branch)
            };
            if !full_ref.starts_with("refs/heads/") || !git2::Reference::is_valid_name(&full_ref) {
                return Err(GitnadoError::Custom(format!(
                    "Invalid initial branch name: {}",
                    branch
                )));
            }
            opts.initial_head(&full_ref);
        }

        // Serialize Gitnado initializers across processes, including callers
        // that omit the format. Never remove a lock owned by another caller.
        std::fs::create_dir_all(path)?;
        let _claim = claim_initialization(path)?;
        let repo = match git2::Repository::open(path) {
            Ok(repo) if selected.is_some_and(|format| repo.object_format() != format) => {
                return Err(GitnadoError::Custom(
                    "Cannot change the object format of an existing repository".into(),
                ));
            }
            Ok(repo) => repo,
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                opts.no_reinit(true);
                git2::Repository::init_opts(path, &opts)?
            }
            Err(error) => return Err(error.into()),
        };

        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Unknown".to_string());

        Ok(Repository {
            path: path.display().to_string(),
            name,
            is_valid: true,
            is_bare: repo.is_bare(),
            head_ref: None,
            // A fresh repository's HEAD is unborn, which is not detached.
            detached_head_oid: None,
            state: RepositoryState::Clean,
            is_shallow: false,
            is_partial_clone: false,
            clone_filter: None,
        })
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;
    use tempfile::TempDir;

    #[tokio::test]
    async fn reftable_diagnosis_does_not_require_git_to_open_the_repository() {
        let parent = TempDir::new().unwrap();
        let bare = parent.path().join("bare");
        let repo = git2::Repository::init_bare(&bare).unwrap();
        let mut config = repo.config().unwrap();
        config.set_i32("core.repositoryformatversion", 1).unwrap();
        config.set_str("extensions.refStorage", "RefTable").unwrap();
        let error = open_repository(bare.display().to_string())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("Git 2.45"));

        let linked = parent.path().join("linked");
        let admin = bare.join("worktrees/linked");
        std::fs::create_dir_all(&admin).unwrap();
        std::fs::create_dir(&linked).unwrap();
        std::fs::write(admin.join("commondir"), "../..\n").unwrap();
        let pointer = linked.join(".git");
        std::fs::write(&pointer, "gitdir: ../bare/worktrees/linked\n").unwrap();
        assert!(has_reftable_refs(&linked));
        for invalid in [&b"bad pointer"[..], &[0xff]] {
            std::fs::write(&pointer, invalid).unwrap();
            assert!(!has_reftable_refs(&linked));
        }
        config.set_str("extensions.refStorage", "files").unwrap();
        assert!(!has_reftable_refs(&bare));
    }

    #[tokio::test]
    async fn reftable_repositories_get_an_actionable_diagnostic() {
        let parent = TempDir::new().unwrap();
        let root = parent.path().join("repo");
        let init = create_command("git")
            .args(["init", "--ref-format=reftable"])
            .arg(&root)
            .output()
            .unwrap();
        if !init.status.success() {
            let error = String::from_utf8_lossy(&init.stderr);
            assert!(
                error.contains("unknown option") || error.contains("unknown ref storage format"),
                "{error}"
            );
            return;
        }
        assert!(has_reftable_refs(&root));
        let commit = create_command("git")
            .current_dir(&root)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "commit",
                "--allow-empty",
                "-m",
                "initial",
            ])
            .output()
            .unwrap();
        assert!(commit.status.success());
        let branch = create_command("git")
            .current_dir(&root)
            .args(["branch", "feature"])
            .output()
            .unwrap();
        assert!(branch.status.success());
        let refs = create_command("git")
            .current_dir(&root)
            .args(["branch", "--list", "feature"])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&refs.stdout).contains("feature"));
        let error = open_repository(root.to_string_lossy().into_owned())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("reftable reference storage"));
        assert!(error.to_string().contains("Git"));

        let worktree = parent.path().join("linked");
        let result = create_command("git")
            .current_dir(&root)
            .arg("worktree")
            .arg("add")
            .arg(&worktree)
            .arg("feature")
            .output()
            .unwrap();
        assert!(result.status.success());
        assert!(has_reftable_refs(&worktree));
        let error = open_repository(worktree.to_string_lossy().into_owned())
            .await
            .unwrap_err();
        assert!(error.to_string().contains("reftable reference storage"));
        assert!(!has_reftable_refs(parent.path()));
        assert!(open_repository(parent.path().display().to_string())
            .await
            .is_err());
        let ordinary = TestRepo::with_initial_commit();
        assert!(!has_reftable_refs(&ordinary.path));
        assert!(open_repository(ordinary.path_str()).await.is_ok());
        assert!(!has_reftable_refs(Path::new("invalid\0path")));
    }

    #[test]
    fn recognizes_git_versions_with_sha256_support() {
        for version in [
            "git version 2.29.0",
            "git version 2.50.1.windows.1",
            "git version 3.0.0",
        ] {
            assert!(git_at_least_2(version, 29));
        }
        for version in [
            "git version 2.28.0",
            "git version 1.99.0",
            "git version 2.bad",
            "git version 2",
            "git version bad.1",
            "unknown",
        ] {
            assert!(!git_at_least_2(version, 29));
        }
    }

    #[test]
    fn validates_sha256_git_availability() {
        #[cfg(unix)]
        use std::os::unix::process::ExitStatusExt;
        #[cfg(windows)]
        use std::os::windows::process::ExitStatusExt;

        let output = |success: bool, version: &str| std::process::Output {
            #[cfg(unix)]
            status: std::process::ExitStatus::from_raw(if success { 0 } else { 1 << 8 }),
            #[cfg(windows)]
            status: std::process::ExitStatus::from_raw(if success { 0 } else { 1 }),
            stdout: version.as_bytes().to_vec(),
            stderr: Vec::new(),
        };
        assert!(require_sha256_git(Ok(output(true, "git version 2.29.0"))).is_ok());
        assert!(require_sha256_git(Err(std::io::Error::other("missing"))).is_err());
        assert!(require_sha256_git(Ok(output(true, "git version 2.28.0"))).is_err());
        assert!(require_sha256_git(Ok(output(false, "git version 2.29.0"))).is_err());
    }

    /// Feeds a canned transcript in small pieces so `drain_clone_stderr` has to
    /// cope with reads that split a progress update mid-line, exactly as a real
    /// pipe does.
    struct ChunkedReader {
        data: Vec<u8>,
        pos: usize,
        chunk: usize,
    }

    impl std::io::Read for ChunkedReader {
        fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
            let remaining = self.data.len() - self.pos;
            let n = remaining.min(self.chunk).min(out.len());
            out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
            self.pos += n;
            Ok(n)
        }
    }

    fn drain(transcript: &[u8], chunk: usize) -> (String, Vec<CloneProgress>) {
        let reader = ChunkedReader {
            data: transcript.to_vec(),
            pos: 0,
            chunk,
        };
        let mut events = Vec::new();
        let text = drain_clone_stderr(reader, |p| events.push(p));
        (text, events)
    }

    // ---- the CLI clone reaches the Output panel ----
    //
    // `run_clone_command` spawns the child by hand so a cancel can kill it,
    // which bypasses the automatic report in `GitCommand::output()`. Without
    // an explicit `report_run` the shallow/partial clone never emitted
    // `git-command-executed` at all.

    /// Every git run reported to the panel since the sink was installed.
    ///
    /// The sink is process-wide and installed once, so this captures the runs
    /// of every test in the binary; a test picks its own out by destination.
    /// The reporting sink is a process-wide `OnceLock`, so a test module that
    /// installs its OWN recorder races every other module that does: whichever
    /// installs first owns the sink and the losers observe nothing. That is not
    /// hypothetical — a positive test here silently recorded zero runs while a
    /// negative test elsewhere passed for the wrong reason. Both sides now
    /// share the one recorder in `utils::command::test_sink`.
    fn captured_git_runs() {
        crate::utils::test_sink::install();
    }

    /// The runs whose command line names `needle` — a per-test temp path, so
    /// concurrent tests sharing the recorder do not see each other's runs.
    fn runs_naming(needle: &str) -> Vec<crate::utils::GitCommandLog> {
        crate::utils::test_sink::recorded()
            .into_iter()
            // The panel renders a command line the way a user would type it, so
            // an argument containing a backslash is quoted with its backslashes
            // doubled. A Windows path is therefore recorded as `C:\\Users\\…`
            // and never contains the needle it was built from — both clone
            // tests saw an empty list. Undo that one escaping before matching,
            // so the needle can stay the real path.
            .filter(|entry| entry.command.replace(r"\\", r"\").contains(needle))
            .collect()
    }

    #[test]
    fn a_successful_cli_clone_is_reported_to_the_panel_once() {
        captured_git_runs();
        let source = TestRepo::with_initial_commit();
        let dest = TempDir::new().expect("temp dir");
        let checkout = dest.path().join("shallow");
        // `file://` rather than a bare path: git ignores `--depth` on a local
        // path clone, and this pins the argv the panel shows for a real one.
        let url = crate::test_utils::file_url("", &source.path);

        let cmd = build_clone_command(
            &url,
            &checkout,
            false,
            None,
            Some(1),
            None,
            true,
            false,
            None,
        );
        run_clone_command(cmd, &checkout, &AtomicBool::new(false), None, |_| {})
            .expect("a local shallow clone succeeds");

        let runs = runs_naming(&checkout.to_string_lossy());
        assert_eq!(
            runs.len(),
            1,
            "exactly one panel entry for the clone, got {:?}",
            runs
        );
        let run = &runs[0];
        assert!(run.success, "the entry must carry the real exit status");
        assert!(
            run.command.contains("--depth 1") && run.command.contains("--single-branch"),
            "the entry must show the flags the clone really ran with: {}",
            run.command
        );
        assert!(checkout.join("README.md").exists());
    }

    #[test]
    fn a_failed_cli_clone_is_reported_to_the_panel_with_its_argv_and_stderr() {
        captured_git_runs();
        let dest = TempDir::new().expect("temp dir");
        let checkout = dest.path().join("missing");
        let url = crate::test_utils::file_url("", &dest.path().join("no-such-source"));

        let cmd = build_clone_command(
            &url,
            &checkout,
            false,
            None,
            Some(1),
            Some("blob:none"),
            false,
            false,
            None,
        );
        let err = run_clone_command(cmd, &checkout, &AtomicBool::new(false), None, |_| {})
            .expect_err("cloning a source that does not exist fails");
        assert!(
            err.to_string().contains("git clone failed"),
            "unexpected error: {}",
            err
        );

        let runs = runs_naming(&checkout.to_string_lossy());
        assert_eq!(
            runs.len(),
            1,
            "exactly one panel entry for the failed clone, got {:?}",
            runs
        );
        let run = &runs[0];
        assert!(!run.success);
        assert!(
            run.command.contains("--depth 1") && run.command.contains("--filter blob:none"),
            "the failure entry is the one place the user sees the argv: {}",
            run.command
        );
        assert!(
            !run.output.trim().is_empty(),
            "git's reason from stderr must reach the panel"
        );
    }

    #[test]
    fn a_cancelled_cli_clone_is_the_cancellation_every_other_operation_reports() {
        let source = TestRepo::with_initial_commit();
        let dest = TempDir::new().expect("temp dir");
        let checkout = dest.path().join("cancelled");
        let url = crate::test_utils::file_url("", &source.path);

        let cmd = build_clone_command(&url, &checkout, false, None, None, None, false, false, None);
        // Cancelled before the child is polled; whether the clone finished
        // first decides which outcome wins, and both are legitimate here.
        let cancelled = AtomicBool::new(true);
        match run_clone_command(cmd, &checkout, &cancelled, None, |_| {}) {
            Ok(()) => assert!(checkout.join("README.md").exists()),
            Err(GitnadoError::OperationCancelled) => assert!(!checkout.exists()),
            Err(other) => panic!("a cancelled clone must not be a plain failure: {:?}", other),
        }
    }

    // ---- the clone poll: reap first, abort only what is still running ----
    //
    // The CLI clone drives its `git clone` child by hand so a Cancel or a
    // deadline can kill it. Which of the three things the loop looks at first
    // — the exit status, the cancel flag or the clock — decides whether a
    // clone that already finished is reported as the success it was, and
    // whether the finished checkout survives.

    /// A child that has already exited, with the status it exited with.
    fn already_exited_child(repo: &TestRepo) -> (std::process::Child, std::process::ExitStatus) {
        // Exits 128 without touching the network or the working tree.
        let mut child = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path_str())
            .arg("rev-parse")
            .arg("--verify")
            .arg("refs/heads/gitnado-no-such-branch")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("git must be on PATH");
        let status = child.wait().expect("the child must exit");
        (child, status)
    }

    /// A child that is still running, and stays running until it is killed.
    fn still_running_child() -> std::process::Child {
        // Reads stdin until EOF; the pipe is held open here, so EOF never
        // comes and the child is reliably alive when the abort lands.
        std::process::Command::new("git")
            .arg("hash-object")
            .arg("--stdin")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("git must be on PATH")
    }

    /// A deadline that has already lapsed by the time the poll reads it.
    fn expired_deadline() -> Option<std::time::Instant> {
        Some(std::time::Instant::now())
    }

    /// The regression. The poll sleeps 100ms between iterations, so a clone
    /// can finish during a sleep and the user can click Cancel before the loop
    /// wakes. Reading the flag first turned that into "Clone cancelled" for a
    /// clone that had completed — and cost the user the checkout.
    #[test]
    fn a_clone_that_already_exited_is_reported_with_its_real_status() {
        let repo = TestRepo::with_initial_commit();
        let (mut child, real) = already_exited_child(&repo);
        let cancelled = AtomicBool::new(true);

        match poll_clone_child(&mut child, &cancelled, None) {
            CloneOutcome::Finished(status) => assert_eq!(
                status.code(),
                real.code(),
                "the status the clone really exited with must survive"
            ),
            CloneOutcome::Cancelled => {
                panic!("a clone that had already finished was reported as cancelled")
            }
            CloneOutcome::TimedOut => panic!("unexpected timeout"),
            CloneOutcome::WaitFailed(e) => panic!("unexpected wait failure: {}", e),
        }
    }

    /// The same failure mode via the clock rather than the user: the deadline
    /// was also read before the reap, so a clone that finished just before it
    /// lapsed was reported as a timeout.
    #[test]
    fn a_clone_that_already_exited_past_its_deadline_keeps_its_real_status() {
        let repo = TestRepo::with_initial_commit();
        let (mut child, real) = already_exited_child(&repo);
        let cancelled = AtomicBool::new(false);

        match poll_clone_child(&mut child, &cancelled, expired_deadline()) {
            CloneOutcome::Finished(status) => {
                assert_eq!(status.code(), real.code());
            }
            CloneOutcome::TimedOut => {
                panic!("a clone that had already finished was reported as timed out")
            }
            CloneOutcome::Cancelled => panic!("nothing cancelled this clone"),
            CloneOutcome::WaitFailed(e) => panic!("unexpected wait failure: {}", e),
        }
    }

    /// The other direction, which the fix must not break: a Cancel that
    /// arrives while the clone is genuinely still running still stops it.
    #[test]
    fn a_clone_still_running_when_the_cancel_arrives_is_cancelled() {
        let mut child = still_running_child();
        let cancelled = AtomicBool::new(true);

        let outcome = poll_clone_child(&mut child, &cancelled, None);

        // Clean up before asserting, so a failure does not leak the child.
        let _ = child.kill();
        let _ = child.wait();

        assert!(
            matches!(outcome, CloneOutcome::Cancelled),
            "a clone still in flight must be stoppable"
        );
    }

    /// And the deadline still fires on a clone that really is still running.
    #[test]
    fn a_clone_still_running_past_its_deadline_times_out() {
        let mut child = still_running_child();
        let cancelled = AtomicBool::new(false);

        let outcome = poll_clone_child(&mut child, &cancelled, expired_deadline());

        let _ = child.kill();
        let _ = child.wait();

        assert!(
            matches!(outcome, CloneOutcome::TimedOut),
            "a clone still in flight past its deadline must time out"
        );
    }

    /// The consequence that made the clone instance worse than the push one,
    /// pinned end to end through both halves the command runs: a clone that
    /// finished during a poll sleep, with a Cancel already in the flag, must
    /// keep its checkout. Reading the flag before the reap made the poll say
    /// "cancelled", and the abnormal-outcome path then deleted the completed
    /// destination as if it were a partial clone — the working copy the user
    /// had just cloned, gone.
    #[test]
    fn a_finished_clone_keeps_its_checkout_even_if_cancel_arrives_late() {
        let repo = TestRepo::with_initial_commit();
        let (mut child, real) = already_exited_child(&repo);
        let cancelled = AtomicBool::new(true);

        let dest = TempDir::new().expect("temp dir");
        let checkout = dest.path().join("clone");
        std::fs::create_dir_all(&checkout).expect("create checkout");
        let marker = checkout.join("cloned.txt");
        std::fs::write(&marker, "the user's clone").expect("write marker");

        let outcome = poll_clone_child(&mut child, &cancelled, None);
        let status = finish_clone_poll(&mut child, &checkout, outcome)
            .expect("a finished clone must not be reported as an error");

        assert_eq!(status.code(), real.code());
        assert!(
            marker.exists(),
            "a finished clone's checkout must never be deleted"
        );
    }

    /// A child that exited successfully, already reaped.
    fn exited_successfully_child(repo: &TestRepo) -> std::process::Child {
        let mut child = std::process::Command::new("git")
            .arg("-C")
            .arg(repo.path_str())
            .arg("rev-parse")
            .arg("HEAD")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("git must be on PATH");
        assert!(child.wait().expect("the child must exit").success());
        child
    }

    /// The residual window the reap-first ordering left open: the poll reads
    /// the cancel flag AFTER `try_wait` reports the child still running, and
    /// a clone that exits between those two reads is handed over as
    /// `Cancelled`. That interleaving is a few instructions wide and cannot
    /// be driven deterministically from outside the loop, so the property is
    /// pinned at the point of decision: a child handed over as cancelled that
    /// `wait` then reports as a success is a finished clone, and its checkout
    /// stays. Before this, `finish_clone_poll` deleted the completed working
    /// copy and reported "Clone cancelled".
    #[test]
    fn a_clone_that_exited_successfully_before_the_kill_keeps_its_checkout() {
        let repo = TestRepo::with_initial_commit();
        let mut child = exited_successfully_child(&repo);

        let dest = TempDir::new().expect("temp dir");
        let checkout = dest.path().join("clone");
        std::fs::create_dir_all(&checkout).expect("create checkout");
        let marker = checkout.join("cloned.txt");
        std::fs::write(&marker, "the user's clone").expect("write marker");

        for abnormal in [CloneOutcome::Cancelled, CloneOutcome::TimedOut] {
            let status = finish_clone_poll(&mut child, &checkout, abnormal)
                .expect("a clone that exited 0 must be reported as finished, not aborted");
            assert!(status.success());
            assert!(
                marker.exists(),
                "a finished clone's checkout was deleted as if it were partial"
            );
        }
    }

    /// The balancing half: a genuinely aborted clone still has its PARTIAL
    /// destination cleared, so a retry does not hit "destination already
    /// exists".
    #[test]
    fn an_aborted_clone_clears_its_partial_checkout() {
        let mut child = still_running_child();

        let dest = TempDir::new().expect("temp dir");
        let partial = dest.path().join("partial");
        std::fs::create_dir_all(&partial).expect("create partial checkout");

        let err = finish_clone_poll(&mut child, &partial, CloneOutcome::Cancelled)
            .expect_err("a cancelled clone must be an error");

        assert!(
            matches!(&err, GitnadoError::OperationCancelled),
            "a cancelled clone must carry the code every other cancellation does, got {:?}",
            err
        );
        assert!(
            !partial.exists(),
            "the partial checkout must be cleared for a retry"
        );

        let _ = child.wait();
    }

    /// Regression: the CLI clone path only reports progress if git is asked
    /// for it AND speaks the language the parser reads.
    #[test]
    fn test_build_clone_command_requests_progress_and_pins_the_locale() {
        let cmd = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            None,
        );

        // git suppresses transfer progress entirely when stderr is a pipe, so
        // `--progress` must be present even in the minimal invocation.
        assert!(
            args_of(&cmd).contains(&"--progress".to_string()),
            "without --progress git reports nothing until the clone exits: {:?}",
            args_of(&cmd)
        );
        // `parse_cli_clone_progress` matches git's English stage names; under a
        // localized git they are translated, every line parses as `None`, and
        // the dialog sits at 0% for the whole clone.
        assert_eq!(
            env_of(&cmd, "LC_ALL").as_deref(),
            Some("C"),
            "LC_ALL must be pinned, or a localized git yields no progress at all"
        );
    }
    #[test]
    fn test_parse_cli_clone_progress_maps_receiving_to_first_80_percent() {
        let p =
            parse_cli_clone_progress("Receiving objects:  50% (500/1000), 1.50 MiB | 3.00 MiB/s")
                .expect("receiving line is progress");
        assert_eq!(p.stage, "Receiving objects");
        assert_eq!(p.percent, 40);
        assert_eq!(p.received_objects, 500);
        assert_eq!(p.total_objects, 1000);
        assert_eq!(p.received_bytes, 1_572_864);
    }

    #[test]
    fn test_parse_cli_clone_progress_maps_resolving_deltas_to_last_20_percent() {
        let p = parse_cli_clone_progress("Resolving deltas:  50% (250/500)")
            .expect("resolving line is progress");
        assert_eq!(p.stage, "Resolving deltas");
        assert_eq!(p.percent, 90);
        assert_eq!(p.indexed_objects, 250);
        assert_eq!(p.total_objects, 500);

        let done = parse_cli_clone_progress("Resolving deltas: 100% (500/500), done.")
            .expect("resolving line is progress");
        assert_eq!(done.percent, 100);
    }

    #[test]
    fn test_parse_cli_clone_progress_reports_remote_phases_without_moving_the_bar() {
        let p = parse_cli_clone_progress("remote: Compressing objects:  40% (4/10)")
            .expect("compressing line is progress");
        assert_eq!(p.stage, "Compressing objects");
        assert_eq!(p.percent, 0);
        assert_eq!(p.total_objects, 0);

        assert!(parse_cli_clone_progress("Cloning into 'foo'...").is_none());
        assert!(parse_cli_clone_progress("remote: Enumerating objects: 40, done.").is_none());
        // An error line must never be mistaken for a progress update.
        assert!(parse_cli_clone_progress("fatal: repository 'x' not found").is_none());
    }

    #[test]
    fn test_parse_cli_clone_progress_parses_byte_units() {
        let bytes = |line: &str| {
            parse_cli_clone_progress(line)
                .expect("receiving line is progress")
                .received_bytes
        };
        assert_eq!(
            bytes("Receiving objects: 100% (3/3), 226 bytes | 226.00 KiB/s, done."),
            226
        );
        assert_eq!(
            bytes("Receiving objects:   5% (50/1000), 12.50 KiB | 1.00 MiB/s"),
            12_800
        );
        assert_eq!(
            bytes("Receiving objects: 100% (1000/1000), 4.19 MiB | 3.00 MiB/s, done."),
            4_393_533
        );
        assert_eq!(
            bytes("Receiving objects: 100% (9/9), 2.00 GiB | 3.00 MiB/s, done."),
            2_147_483_648
        );
        // No size field yet — report 0 rather than inventing a number.
        assert_eq!(bytes("Receiving objects:  10% (100/1000)"), 0);
    }

    #[test]
    fn test_drain_clone_stderr_emits_progress_across_carriage_returns_and_chunk_boundaries() {
        let transcript = concat!(
            "Cloning into 'r'...\n",
            "remote: Compressing objects:  40% (4/10)\r",
            "Receiving objects:   5% (50/1000), 12.50 KiB | 1.00 MiB/s\r",
            "Receiving objects:  50% (500/1000), 1.50 MiB | 3.00 MiB/s\r",
            "Receiving objects: 100% (1000/1000), 4.19 MiB | 3.00 MiB/s, done.\r",
            "Resolving deltas:  50% (250/500)\r",
            "Resolving deltas: 100% (500/500), done.\n",
        );
        // 7-byte reads guarantee updates are split mid-line.
        let (text, events) = drain(transcript.as_bytes(), 7);

        assert_eq!(text, transcript);
        assert!(
            events.len() >= 5,
            "expected a stream of updates, got {:?}",
            events
                .iter()
                .map(|e| (&e.stage, e.percent))
                .collect::<Vec<_>>()
        );
        assert_eq!(events[0].stage, "Compressing objects");
        assert!(events[1..events.len() - 2]
            .iter()
            .all(|e| e.stage == "Receiving objects"));
        assert_eq!(events.last().unwrap().stage, "Resolving deltas");
        assert_eq!(events.last().unwrap().percent, 100);
        assert!(
            events.windows(2).all(|w| w[0].percent <= w[1].percent),
            "percent must never go backwards"
        );
        // Every `\r`-separated update is emitted exactly once despite the splits.
        let receiving: Vec<u8> = events
            .iter()
            .filter(|e| e.stage == "Receiving objects")
            .map(|e| e.percent)
            .collect();
        assert_eq!(receiving, vec![4, 40, 80]);
    }

    /// A signal interrupting the blocking pipe read must not end the drain:
    /// `read_to_end`, which this loop replaced, retried on `Interrupted`.
    #[test]
    fn test_drain_clone_stderr_survives_an_interrupted_read() {
        struct InterruptOnce {
            data: Vec<u8>,
            pos: usize,
            interrupted: bool,
        }

        impl std::io::Read for InterruptOnce {
            fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
                // Interrupt exactly once, after the first update has been read.
                if self.pos > 0 && !self.interrupted {
                    self.interrupted = true;
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::Interrupted,
                        "signal",
                    ));
                }
                let n = (self.data.len() - self.pos).min(32).min(out.len());
                out[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }

        let transcript = concat!(
            "Receiving objects:  25% (250/1000), 1.00 MiB | 3.00 MiB/s\r",
            "Receiving objects: 100% (1000/1000), 4.00 MiB | 3.00 MiB/s\r",
            "fatal: the remote end hung up unexpectedly\n",
        );
        let mut events = Vec::new();
        let text = drain_clone_stderr(
            InterruptOnce {
                data: transcript.as_bytes().to_vec(),
                pos: 0,
                interrupted: false,
            },
            |p| events.push(p),
        );

        // Everything after the interruption must still arrive.
        assert_eq!(text, transcript, "stderr truncated at the interruption");
        assert_eq!(
            events.iter().map(|e| e.percent).collect::<Vec<_>>(),
            vec![20, 80],
            "progress stopped at the interruption"
        );
    }

    #[test]
    fn test_drain_clone_stderr_dedupes_repeated_percentages_and_carries_received_bytes() {
        let transcript = concat!(
            "Receiving objects:  50% (500/1000), 1.50 MiB | 3.00 MiB/s\r",
            "Receiving objects:  50% (500/1000), 1.50 MiB | 3.00 MiB/s\r",
            "Receiving objects:  50% (500/1000), 1.50 MiB | 3.00 MiB/s\r",
            "Resolving deltas:  50% (250/500)\n",
        );
        let (_, events) = drain(transcript.as_bytes(), 4096);

        assert_eq!(
            events.len(),
            2,
            "the repeated percent must not be re-emitted"
        );
        assert_eq!(events[0].stage, "Receiving objects");
        assert_eq!(events[0].percent, 40);
        assert_eq!(events[1].stage, "Resolving deltas");
        // Carried forward, so the dialog keeps showing the downloaded size.
        assert_eq!(events[1].received_bytes, 1_572_864);
    }

    /// The parser reads real `git clone --progress` output, so pin it against
    /// the git binary on this machine rather than only against canned text:
    /// clone a local repository over the git transport (`--no-local` forces the
    /// pack path that reports progress) and drain the process's own stderr.
    #[test]
    fn test_drain_clone_stderr_emits_progress_for_a_real_shallow_clone() {
        let source = TestRepo::with_initial_commit();
        for i in 0..20 {
            source.create_commit(
                &format!("commit {}", i),
                &[(&format!("file{}.txt", i), &"x".repeat(4096))],
            );
        }
        let dest = TempDir::new().expect("temp dir");
        let dest_path = dest.path().join("clone");

        // The production builder, not a hand-rolled argv: this is what pins
        // `--progress` and the locale the parser depends on. A `file://` URL
        // takes git's pack transport rather than the local hardlink shortcut,
        // which is the path that reports progress.
        let mut child = build_clone_command(
            &crate::test_utils::file_url("", &source.path),
            &dest_path,
            false,
            None,
            Some(1),
            None,
            false,
            false,
            None,
        )
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .expect("git clone spawns");

        let pipe = child.stderr.take().expect("stderr is piped");
        let mut events = Vec::new();
        let text = drain_clone_stderr(pipe, |p| events.push(p));
        let status = child.wait().expect("git clone finishes");

        assert!(status.success(), "clone failed: {}", text);
        assert!(
            !events.is_empty(),
            "no progress parsed from real git output: {:?}",
            text
        );
        assert!(
            events.iter().any(|e| e.stage == "Receiving objects"),
            "expected a receiving update, got {:?}",
            events.iter().map(|e| &e.stage).collect::<Vec<_>>()
        );
        assert!(
            events.windows(2).all(|w| w[0].percent <= w[1].percent),
            "percent must never go backwards: {:?}",
            events
                .iter()
                .map(|e| (&e.stage, e.percent))
                .collect::<Vec<_>>()
        );
        let last = events.last().expect("at least one event");
        assert!(
            last.percent >= 80,
            "the final update should reach the end of the receiving band, got {}",
            last.percent
        );
        assert!(dest_path.join(".git").exists());
    }

    #[test]
    fn test_drain_clone_stderr_keeps_full_text_and_never_reads_progress_from_an_error() {
        // A clone that dies mid-transfer: the updates it managed to report are
        // real progress, the failure lines are not, and the whole text must
        // survive for `git clone failed: {stderr}`. The invalid UTF-8 byte is
        // what forced this drain to be byte-based in the first place.
        let transcript = b"Receiving objects:  30% (300/1000), 1.50 MiB | 3.00 MiB/s\rfatal: could not read Username for 'https://host': \xff\nfatal: the remote end hung up unexpectedly\n";
        let (text, events) = drain(transcript, 5);

        assert!(
            text.contains("fatal: could not read Username"),
            "stderr text lost: {}",
            text
        );
        assert!(text.contains("fatal: the remote end hung up unexpectedly"));
        assert_eq!(
            events.len(),
            1,
            "only the transfer update is progress, got {:?}",
            events
                .iter()
                .map(|e| (&e.stage, e.percent))
                .collect::<Vec<_>>()
        );
        assert_eq!(events[0].stage, "Receiving objects");
        assert_eq!(events[0].percent, 24);
    }

    #[test]
    fn test_validate_clone_url_accepts_https_and_ssh_schemes() {
        assert!(validate_clone_url("https://github.com/foo/bar.git").is_ok());
        assert!(validate_clone_url("http://example.com/foo.git").is_ok());
        assert!(validate_clone_url("ssh://git@host/foo.git").is_ok());
        assert!(validate_clone_url("git://host/foo.git").is_ok());
        assert!(validate_clone_url("file:///tmp/repo").is_ok());
    }

    #[test]
    fn test_validate_clone_url_accepts_scp_style() {
        // user@host:path is the canonical SCP form
        assert!(validate_clone_url("git@github.com:foo/bar.git").is_ok());
        // host:path (no user) is also valid git syntax
        assert!(validate_clone_url("server.example.com:repo.git").is_ok());
    }

    #[test]
    fn test_validate_clone_url_rejects_flag_like() {
        assert!(validate_clone_url("--upload-pack=/tmp/evil").is_err());
        assert!(validate_clone_url("-foo").is_err());
    }

    #[test]
    fn test_validate_clone_url_rejects_crlf() {
        assert!(validate_clone_url("https://example.com/\nfoo").is_err());
        assert!(validate_clone_url("https://example.com/\rfoo").is_err());
    }

    #[test]
    fn test_validate_clone_url_rejects_windows_drive_letter() {
        // C:\path is a local Windows path, NOT an SCP URL — must be rejected
        // so we don't accidentally pass it to git as `git clone host:path`.
        assert!(validate_clone_url("C:/Users/me/repo").is_err());
        assert!(validate_clone_url("D:\\repo").is_err());
    }

    #[test]
    fn test_validate_clone_url_rejects_empty_and_unknown_scheme() {
        assert!(validate_clone_url("").is_err());
        assert!(validate_clone_url("ftp://host/foo").is_err());
        // No colon at all → not a recognizable URL form
        assert!(validate_clone_url("plainstring").is_err());
    }

    // ========================================================================
    // build_clone_command / clone_failed: the token must never reach argv
    // ========================================================================

    fn args_of(cmd: &std::process::Command) -> Vec<String> {
        cmd.get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn env_of(cmd: &std::process::Command, key: &str) -> Option<String> {
        cmd.get_envs()
            .find(|(k, _)| *k == std::ffi::OsStr::new(key))
            .and_then(|(_, v)| v)
            .map(|v| v.to_string_lossy().into_owned())
    }

    /// The command line of a running process is readable by every other
    /// process on the machine, so a token spliced into the clone URL is a
    /// plaintext credential leak for the whole life of the clone.
    #[test]
    fn test_build_clone_command_keeps_the_token_out_of_argv() {
        let cmd = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            Some("ghp_s3cret"),
        );

        let args = args_of(&cmd);
        assert!(
            args.iter().all(|a| !a.contains("ghp_s3cret")),
            "token must not appear in argv: {:?}",
            args
        );
        assert!(
            args.iter().all(|a| !a.contains("x-access-token")),
            "userinfo must not appear in argv: {:?}",
            args
        );
        assert!(
            args.contains(&"https://github.com/o/r.git".to_string()),
            "the plain URL must still be passed to git: {:?}",
            args
        );
    }

    /// Keeping the token out of argv is only a fix if the clone still
    /// authenticates: git must receive it out of band, through a credential
    /// helper reading it from the child's environment.
    #[test]
    fn test_build_clone_command_hands_the_token_to_git_through_a_credential_helper() {
        let cmd = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            Some("ghp_s3cret"),
        );

        assert_eq!(
            env_of(&cmd, "GITNADO_CLONE_TOKEN"),
            Some("ghp_s3cret".to_string())
        );
        assert_eq!(env_of(&cmd, "GIT_CONFIG_COUNT"), Some("2".to_string()));
        assert_eq!(
            env_of(&cmd, "GIT_CONFIG_KEY_0"),
            Some("credential.helper".to_string())
        );
        // The empty helper resets the list so a stale system helper cannot
        // answer ahead of the token the caller handed us.
        assert_eq!(env_of(&cmd, "GIT_CONFIG_VALUE_0"), Some(String::new()));
        assert_eq!(
            env_of(&cmd, "GIT_CONFIG_KEY_1"),
            Some("credential.helper".to_string())
        );
        let helper = env_of(&cmd, "GIT_CONFIG_VALUE_1").expect("helper must be configured");
        assert!(
            helper.contains("$GITNADO_CLONE_TOKEN"),
            "helper must read the token from the environment: {}",
            helper
        );
        assert!(
            helper.contains("username=$GITNADO_CLONE_USERNAME"),
            "helper must read the username from the environment: {}",
            helper
        );
        assert_eq!(
            env_of(&cmd, "GITNADO_CLONE_USERNAME"),
            Some("git".to_string()),
            "a plain token authenticates as `git`"
        );
    }

    /// A Bitbucket app password is a username/password pair carried in the
    /// one token slot: the clone must hand git BOTH halves, not `git` and the
    /// prefixed blob.
    #[test]
    fn test_build_clone_command_splits_a_bitbucket_app_password() {
        let cmd = build_clone_command(
            "https://bitbucket.org/ws/repo.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            Some("bbapp:alice:app-pass"),
        );

        assert_eq!(
            env_of(&cmd, "GITNADO_CLONE_USERNAME"),
            Some("alice".to_string())
        );
        assert_eq!(
            env_of(&cmd, "GITNADO_CLONE_TOKEN"),
            Some("app-pass".to_string())
        );
        let args = args_of(&cmd);
        assert!(
            args.iter()
                .all(|a| !a.contains("alice") && !a.contains("app-pass")),
            "neither half may reach argv: {:?}",
            args
        );
    }

    /// A Bitbucket OAuth access token authenticates only as `x-token-auth`.
    #[test]
    fn test_build_clone_command_sends_a_bitbucket_token_as_x_token_auth() {
        let cmd = build_clone_command(
            "https://alice@bitbucket.org/ws/repo.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            Some("oauth-tok"),
        );

        assert_eq!(
            env_of(&cmd, "GITNADO_CLONE_USERNAME"),
            Some("x-token-auth".to_string())
        );
        assert_eq!(
            env_of(&cmd, "GITNADO_CLONE_TOKEN"),
            Some("oauth-tok".to_string())
        );
    }

    /// A token containing URL syntax characters could not survive the splice
    /// into the URL; handing it over out of band means it no longer has to.
    #[test]
    fn test_build_clone_command_handles_a_token_with_url_special_characters() {
        let cmd = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            Some("to/ken@we:ird"),
        );

        let args = args_of(&cmd);
        assert!(
            args.contains(&"https://github.com/o/r.git".to_string()),
            "URL must be passed byte-for-byte: {:?}",
            args
        );
        assert_eq!(
            env_of(&cmd, "GITNADO_CLONE_TOKEN"),
            Some("to/ken@we:ird".to_string())
        );
    }

    /// Guard (passes before and after the fix): the credential.helper reset
    /// must never be set on a clone we have no token for, or it would disable
    /// the user's own helper on an ordinary clone.
    #[test]
    fn test_build_clone_command_sets_no_credential_env_without_a_token() {
        let no_token = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            None,
        );
        // Asserted per-key rather than by counting: `create_command` now
        // contributes the locale pin and the terminal-prompt guard to every
        // git shell-out, so a zero count would fail for a reason that has
        // nothing to do with credentials. The guard's subject is the
        // credential.helper override, and that must still be absent.
        for key in [
            "GITNADO_CLONE_TOKEN",
            "GITNADO_CLONE_USERNAME",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_KEY_0",
            "GIT_CONFIG_VALUE_0",
            "GIT_CONFIG_KEY_1",
            "GIT_CONFIG_VALUE_1",
        ] {
            assert_eq!(
                env_of(&no_token, key),
                None,
                "{} must not be set on a clone with no token",
                key
            );
        }
        assert!(args_of(&no_token).contains(&"https://github.com/o/r.git".to_string()));

        // ssh:// cannot consume an HTTPS token — same gate as the old in-URL form.
        let ssh = build_clone_command(
            "ssh://git@host/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            Some(1),
            None,
            false,
            false,
            Some("ghp_s3cret"),
        );
        assert_eq!(env_of(&ssh, "GITNADO_CLONE_TOKEN"), None);
        assert_eq!(env_of(&ssh, "GITNADO_CLONE_USERNAME"), None);
        assert_eq!(env_of(&ssh, "GIT_CONFIG_COUNT"), None);
        assert!(args_of(&ssh).contains(&"ssh://git@host/o/r.git".to_string()));
    }

    /// Guard for the extraction: the flags the CLI path exists for, and the
    /// `--` that stops a URL from being read as a flag, must all survive.
    #[test]
    fn test_build_clone_command_still_passes_the_shallow_and_filter_flags() {
        let cmd = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            true,
            Some("dev"),
            Some(5),
            Some("blob:none"),
            true,
            false,
            None,
        );

        assert_eq!(
            args_of(&cmd),
            vec![
                "clone",
                "--progress",
                "--depth",
                "5",
                "--filter",
                "blob:none",
                "--single-branch",
                "--bare",
                "--branch",
                "dev",
                "--",
                "https://github.com/o/r.git",
                "/tmp/x",
            ]
        );
    }

    #[test]
    fn test_build_clone_command_recurse_submodules_flag() {
        let cmd_with = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            None,
            None,
            false,
            true,
            None,
        );
        let args_with = args_of(&cmd_with);
        let recurse_idx = args_with
            .iter()
            .position(|a| a == "--recurse-submodules")
            .expect("--recurse-submodules should be present when enabled");
        let dash_dash_idx = args_with
            .iter()
            .position(|a| a == "--")
            .expect("-- separator should be present");
        assert!(
            recurse_idx < dash_dash_idx,
            "--recurse-submodules must appear before `--`: {:?}",
            args_with
        );

        let cmd_without = build_clone_command(
            "https://github.com/o/r.git",
            Path::new("/tmp/x"),
            false,
            None,
            None,
            None,
            false,
            false,
            None,
        );
        let args_without = args_of(&cmd_without);
        assert!(
            !args_without.iter().any(|a| a == "--recurse-submodules"),
            "--recurse-submodules must be omitted when false: {:?}",
            args_without
        );
    }

    #[test]
    fn test_cli_clone_with_recurse_submodules_populates_submodule_worktree() {
        let sub_repo = TestRepo::with_initial_commit();
        sub_repo.create_commit("sub commit", &[("subfile.txt", "from submodule")]);
        let sub_url = crate::test_utils::file_url("", &sub_repo.path);

        let parent_repo = TestRepo::with_initial_commit();
        let add_sub = std::process::Command::new("git")
            .arg("-C")
            .arg(parent_repo.path_str())
            .arg("-c")
            .arg("protocol.file.allow=always")
            .arg("submodule")
            .arg("add")
            .arg(&sub_url)
            .arg("libs/sub")
            .output()
            .expect("git submodule add");
        assert!(
            add_sub.status.success(),
            "submodule add failed: {}",
            String::from_utf8_lossy(&add_sub.stderr)
        );
        let commit_sub = std::process::Command::new("git")
            .arg("-C")
            .arg(parent_repo.path_str())
            .arg("commit")
            .arg("-m")
            .arg("Add submodule")
            .output()
            .expect("git commit submodule");
        assert!(
            commit_sub.status.success(),
            "commit submodule failed: {}",
            String::from_utf8_lossy(&commit_sub.stderr)
        );

        let dest = TempDir::new().expect("temp dir");
        let checkout = dest.path().join("cloned-with-sub");
        let parent_url = crate::test_utils::file_url("", &parent_repo.path);

        let mut cmd = build_clone_command(
            &parent_url,
            &checkout,
            false,
            None,
            None,
            None,
            false,
            true,
            None,
        );
        cmd.env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "protocol.file.allow")
            .env("GIT_CONFIG_VALUE_0", "always");

        run_clone_command(cmd, &checkout, &AtomicBool::new(false), None, |_| {})
            .expect("recursive submodule clone should succeed");

        assert!(
            checkout.join("libs/sub/subfile.txt").exists(),
            "submodule working tree should be populated when --recurse-submodules is enabled"
        );
    }

    /// git's stderr is rendered verbatim by the clone dialog, so a URL
    /// carrying credentials — one git did not anonymize, or one the user typed
    /// with a password in it — would be displayed on screen.
    #[test]
    fn test_clone_failed_redacts_credentials_from_git_stderr() {
        let err = clone_failed(
            "fatal: unable to access 'https://x-access-token:ghp_s3cret@github.com/o/r.git/': The requested URL returned error: 404",
        );
        let msg = err.to_string();

        assert!(
            msg.contains("git clone failed:"),
            "message must keep its prefix: {}",
            msg
        );
        assert!(!msg.contains("ghp_s3cret"), "token leaked: {}", msg);
        assert!(!msg.contains("x-access-token"), "userinfo leaked: {}", msg);
        assert!(
            msg.contains("github.com/o/r.git"),
            "message must stay diagnostically useful: {}",
            msg
        );
        assert!(
            msg.contains("404"),
            "git's own diagnosis must survive: {}",
            msg
        );
    }

    #[tokio::test]
    async fn test_open_repository_valid() {
        let repo = TestRepo::with_initial_commit();
        let result = open_repository(repo.path_str()).await;
        assert!(result.is_ok());
        let repo_info = result.unwrap();
        assert!(repo_info.is_valid);
        assert!(!repo_info.is_bare);
    }

    #[tokio::test]
    async fn test_open_and_query_sha256_repository() {
        let dir = TempDir::new().expect("temp dir");
        let path = dir.path().to_string_lossy().to_string();

        let init = std::process::Command::new("git")
            .args(["init", "--object-format=sha256", &path])
            .output()
            .expect("git init --object-format=sha256");
        assert!(
            init.status.success(),
            "git init sha256 failed: {}",
            String::from_utf8_lossy(&init.stderr)
        );

        std::fs::write(dir.path().join("hello.txt"), "line 1\n").unwrap();
        for args in [
            vec!["-C", &path, "config", "user.name", "Test User"],
            vec!["-C", &path, "config", "user.email", "test@example.com"],
            vec!["-C", &path, "add", "hello.txt"],
            vec!["-C", &path, "commit", "-m", "Initial SHA-256 commit"],
        ] {
            let out = std::process::Command::new("git")
                .args(&args)
                .output()
                .expect("git command");
            assert!(
                out.status.success(),
                "git {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        }

        let repo_info = open_repository(path.clone())
            .await
            .expect("opening a SHA-256 repository must succeed");
        assert!(repo_info.is_valid);
        assert!(!repo_info.is_bare);
        assert!(repo_info.head_ref.is_some());

        let commits =
            crate::commands::commit::get_commit_history(path.clone(), None, Some(10), None, None)
                .await
                .expect("get_commit_history on SHA-256 repo");
        assert_eq!(commits.len(), 1);
        let oid = &commits[0].oid;
        assert_eq!(oid.len(), 64, "SHA-256 commit OID must be 64 hex chars");

        let single = crate::commands::commit::get_commit(path.clone(), oid.clone())
            .await
            .expect("get_commit with 64-char SHA-256 OID");
        assert_eq!(single.oid, *oid);

        let insights =
            crate::commands::commit::get_history_insights(path.clone(), vec![oid.clone()], false)
                .await
                .expect("get_history_insights with 64-char SHA-256 OID");
        assert_eq!(insights.len(), 1);

        let files = crate::commands::diff::get_commit_files(path.clone(), oid.clone())
            .await
            .expect("get_commit_files with 64-char SHA-256 OID");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "hello.txt");
    }

    #[tokio::test]
    async fn test_open_repository_gets_name() {
        let repo = TestRepo::with_initial_commit();
        let result = open_repository(repo.path_str()).await.unwrap();
        // The name should be the directory name
        assert!(!result.name.is_empty());
        assert_ne!(result.name, "Unknown");
    }

    #[tokio::test]
    async fn test_open_repository_gets_head_ref() {
        let repo = TestRepo::with_initial_commit();
        let result = open_repository(repo.path_str()).await.unwrap();
        // Should have a head ref after initial commit
        assert!(result.head_ref.is_some());
    }

    #[tokio::test]
    async fn test_open_repository_reports_a_detached_head() {
        let repo = TestRepo::with_initial_commit();
        let target = repo.create_commit("Second", &[("a.txt", "a")]);
        repo.repo().set_head_detached(target).unwrap();

        let result = open_repository(repo.path_str()).await.unwrap();

        assert_eq!(result.detached_head_oid, Some(target.to_string()));
        // Why the OID has to be its own field: a detached HEAD's shorthand is
        // the literal "HEAD", which names no commit the UI could show.
        assert_eq!(result.head_ref.as_deref(), Some("HEAD"));
    }

    #[tokio::test]
    async fn test_open_repository_reports_no_detached_head_on_a_branch() {
        let repo = TestRepo::with_initial_commit();

        let result = open_repository(repo.path_str()).await.unwrap();

        assert!(result.detached_head_oid.is_none());
        assert!(result.head_ref.is_some());
    }

    #[tokio::test]
    async fn test_open_repository_unborn_head_is_not_detached() {
        // An unborn HEAD still resolves as a symbolic ref, so it must not be
        // reported as detached — an empty repository is not a tag checkout.
        let repo = TestRepo::new();

        let result = open_repository(repo.path_str()).await.unwrap();

        assert!(result.head_ref.is_none());
        assert!(result.detached_head_oid.is_none());
    }

    #[tokio::test]
    async fn test_open_repository_nonexistent() {
        let result = open_repository("/nonexistent/path/to/repo".to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_open_repository_not_a_repo() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let result = open_repository(dir.path().to_string_lossy().to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_init_repository() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("new-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        let result = init_repository(path.to_string_lossy().to_string(), None, None, None).await;
        assert!(result.is_ok());
        let repo_info = result.unwrap();
        assert!(repo_info.is_valid);
        assert!(!repo_info.is_bare);
        assert_eq!(repo_info.name, "new-repo");

        // Verify .git directory exists
        assert!(path.join(".git").exists());
    }

    #[tokio::test]
    async fn test_init_repository_bare() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("bare-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        let result =
            init_repository(path.to_string_lossy().to_string(), Some(true), None, None).await;
        assert!(result.is_ok());
        let repo_info = result.unwrap();
        assert!(repo_info.is_valid);
        assert!(repo_info.is_bare);

        // Bare repos have HEAD directly in the path, no .git directory
        assert!(path.join("HEAD").exists());
    }

    #[tokio::test]
    async fn init_respects_another_initializers_claim() {
        let directory = TempDir::new().unwrap();
        let path = directory.path().display().to_string();
        let claim = directory.path().join(".gitnado-init.lock");
        std::fs::write(&claim, b"owned").unwrap();
        assert!(
            init_repository(path.clone(), None, None, Some("sha256".into()))
                .await
                .is_err()
        );
        assert_eq!(std::fs::read(&claim).unwrap(), b"owned");
        assert!(!directory.path().join(".git").exists());
        let live = std::fs::File::create(&claim).unwrap();
        live.try_lock().unwrap();
        assert!(init_repository(path.clone(), None, None, None)
            .await
            .is_err());
        assert!(!directory.path().join(".git").exists());
        drop(live); // Simulate an initializer exiting without unlinking the marker.
        assert!(claim.exists());
        init_repository(path.clone(), None, None, None)
            .await
            .unwrap();
        assert!(!claim.exists());
        init_repository(path, None, None, None).await.unwrap();
        assert!(!claim.exists());
    }

    #[cfg(unix)]
    #[test]
    fn init_preserves_a_symlink_at_the_lock_path() {
        let directory = TempDir::new().unwrap();
        let claim = directory.path().join(".gitnado-init.lock");
        let user_file = directory.path().join("user-file");
        std::fs::write(&user_file, []).unwrap();
        std::os::unix::fs::symlink(&user_file, &claim).unwrap();
        assert!(claim_initialization(directory.path()).is_err());
        assert!(claim.is_symlink());
        assert!(user_file.exists());
    }

    #[test]
    fn init_cannot_claim_a_replaced_lock_file() {
        let directory = TempDir::new().unwrap();
        let claim = directory.path().join(".gitnado-init.lock");
        let original = std::fs::File::create_new(&claim).unwrap();
        std::fs::rename(&claim, directory.path().join("original")).unwrap();
        std::fs::write(&claim, []).unwrap();
        assert!(lock_initializer(original, &claim).is_err());
        assert!(claim.exists());
        assert!(claim_initialization(&directory.path().join("missing")).is_err());
    }

    #[tokio::test]
    async fn init_refuses_to_rewrite_an_unreadable_repository() {
        let target = TestRepo::with_initial_commit();
        let config = target.path.join(".git/config");
        let contents =
            b"[core]\nrepositoryformatversion = 1\n[extensions]\nunknownExtension = true\n";
        std::fs::write(&config, contents).unwrap();
        let error = init_repository(target.path_str(), None, None, Some("sha256".into()))
            .await
            .unwrap_err();
        assert!(matches!(error, GitnadoError::Git(_)));
        assert_eq!(std::fs::read(config).unwrap(), contents);
    }

    #[tokio::test]
    async fn init_repository_selects_object_format_and_preserves_existing_repositories() {
        let dir = TempDir::new().unwrap();
        for (format, expected) in [
            ("sha1", git2::ObjectFormat::Sha1),
            ("sha256", git2::ObjectFormat::Sha256),
        ] {
            for bare in [false, true] {
                let path = dir.path().join(format!("{format}-{bare}"));
                init_repository(
                    path.display().to_string(),
                    Some(bare),
                    Some("trunk".into()),
                    Some(format.into()),
                )
                .await
                .unwrap();
                let repo = git2::Repository::open(&path).unwrap();
                assert_eq!(repo.object_format(), expected);
                assert_eq!(head_symbolic_target(&path), "refs/heads/trunk");
                let git_dir = if bare {
                    path.clone()
                } else {
                    path.join(".git")
                };
                let git_format = create_command("git")
                    .arg("--git-dir")
                    .arg(git_dir)
                    .args(["rev-parse", "--show-object-format"])
                    .output()
                    .unwrap();
                assert!(
                    git_format.status.success(),
                    "{format}, bare={bare}: {}",
                    String::from_utf8_lossy(&git_format.stderr)
                );
                assert_eq!(String::from_utf8_lossy(&git_format.stdout).trim(), format);
                init_repository(
                    path.display().to_string(),
                    Some(bare),
                    None,
                    Some(format.into()),
                )
                .await
                .unwrap();
                assert_eq!(head_symbolic_target(&path), "refs/heads/trunk");
                let other = if format == "sha1" { "sha256" } else { "sha1" };
                assert!(init_repository(
                    path.display().to_string(),
                    Some(bare),
                    None,
                    Some(other.into())
                )
                .await
                .is_err());
                assert_eq!(
                    git2::Repository::open(&path).unwrap().object_format(),
                    expected
                );
            }
        }
        let invalid = dir.path().join("invalid");
        assert!(init_repository(
            invalid.display().to_string(),
            None,
            None,
            Some("bad".into())
        )
        .await
        .is_err());
        assert!(!invalid.exists());
    }

    /// Resolve the symbolic target of HEAD (`refs/heads/<name>`) for an
    /// unborn-HEAD repository.
    fn head_symbolic_target(path: &Path) -> String {
        let repo = git2::Repository::open(path).expect("Failed to open repo");
        let head = repo.find_reference("HEAD").expect("HEAD missing");
        head.symbolic_target()
            .expect("HEAD target is not valid UTF-8")
            .expect("HEAD is not symbolic")
            .to_string()
    }

    #[tokio::test]
    async fn test_init_repository_uses_initial_branch() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("new-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        init_repository(
            path.to_string_lossy().to_string(),
            None,
            Some("trunk".to_string()),
            None,
        )
        .await
        .expect("init should succeed");

        assert_eq!(head_symbolic_target(&path), "refs/heads/trunk");
    }

    #[tokio::test]
    async fn test_init_repository_bare_uses_initial_branch() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("bare-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        let repo_info = init_repository(
            path.to_string_lossy().to_string(),
            Some(true),
            Some("trunk".to_string()),
            None,
        )
        .await
        .expect("init should succeed");

        assert!(repo_info.is_bare);
        assert_eq!(head_symbolic_target(&path), "refs/heads/trunk");
    }

    #[tokio::test]
    async fn test_init_repository_rejects_invalid_initial_branch() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("bad-branch-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        let result = init_repository(
            path.to_string_lossy().to_string(),
            None,
            Some("bad name".to_string()),
            None,
        )
        .await;

        let err = result.expect_err("invalid branch name must be rejected");
        assert!(
            err.to_string().contains("Invalid initial branch name"),
            "unexpected error: {}",
            err
        );
        // Validation runs before anything is created on disk.
        assert!(!path.join(".git").exists());
    }

    #[tokio::test]
    async fn test_init_repository_blank_initial_branch_falls_back_to_git_default() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("blank-branch-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        init_repository(
            path.to_string_lossy().to_string(),
            None,
            Some("   ".to_string()),
            None,
        )
        .await
        .expect("blank branch name should fall back to git's default");

        // A naive implementation would forward the blank string and write
        // `ref: refs/heads/   ` into HEAD.
        let target = head_symbolic_target(&path);
        assert!(
            target.starts_with("refs/heads/"),
            "unexpected HEAD target: {}",
            target
        );
        let name = &target["refs/heads/".len()..];
        assert!(
            !name.is_empty() && name.trim() == name,
            "bad branch: {name:?}"
        );
    }

    #[tokio::test]
    async fn test_init_repository_rejects_non_branch_ref_as_initial_branch() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("tag-ref-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        // libgit2 uses a `refs/`-prefixed initial_head verbatim, so this would
        // otherwise write `ref: refs/tags/v1` into HEAD and point the new
        // repository at the tag namespace.
        let result = init_repository(
            path.to_string_lossy().to_string(),
            None,
            Some("refs/tags/v1".to_string()),
            None,
        )
        .await;

        let err = result.expect_err("a non-branch ref must be rejected");
        assert!(
            err.to_string().contains("Invalid initial branch name"),
            "unexpected error: {}",
            err
        );
        // Validation runs before anything is created on disk.
        assert!(!path.join(".git").exists());
    }

    #[tokio::test]
    async fn test_init_repository_accepts_fully_qualified_branch_ref() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("qualified-branch-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        // A fully qualified branch ref must not be double-prefixed into
        // `refs/heads/refs/heads/trunk`.
        init_repository(
            path.to_string_lossy().to_string(),
            None,
            Some("refs/heads/trunk".to_string()),
            None,
        )
        .await
        .expect("a fully qualified branch ref should be accepted");

        assert_eq!(head_symbolic_target(&path), "refs/heads/trunk");
    }

    #[tokio::test]
    async fn test_init_repository_state_is_clean() {
        let dir = TempDir::new().expect("Failed to create temp dir");
        let path = dir.path().join("clean-repo");
        std::fs::create_dir(&path).expect("Failed to create dir");

        let result = init_repository(path.to_string_lossy().to_string(), None, None, None)
            .await
            .unwrap();
        assert!(matches!(result.state, RepositoryState::Clean));
    }

    #[tokio::test]
    async fn test_open_repository_state_clean() {
        let repo = TestRepo::with_initial_commit();
        let result = open_repository(repo.path_str()).await.unwrap();
        assert!(matches!(result.state, RepositoryState::Clean));
    }

    #[tokio::test]
    async fn test_open_empty_repository() {
        let repo = TestRepo::new(); // No initial commit
        let result = open_repository(repo.path_str()).await;
        assert!(result.is_ok());
        let repo_info = result.unwrap();
        assert!(repo_info.is_valid);
        // Empty repo has no head_ref
        assert!(repo_info.head_ref.is_none());
    }

    #[tokio::test]
    async fn test_get_clone_filter_info_normal_repo() {
        let repo = TestRepo::with_initial_commit();
        let result = get_clone_filter_info(repo.path_str()).await;
        assert!(result.is_ok());
        let info = result.unwrap();
        // A normal repo is not a partial clone
        assert!(!info.is_partial_clone);
        assert!(info.filter.is_none());
        assert!(info.promisor_remote.is_none());
    }

    #[tokio::test]
    async fn test_get_clone_filter_info_with_promisor_config() {
        let test_repo = TestRepo::with_initial_commit();
        let repo = test_repo.repo();

        // Add a remote first
        repo.remote("origin", "https://example.com/repo.git")
            .expect("Failed to add remote");

        // Simulate partial clone config
        let mut config = repo.config().expect("Failed to get config");
        config
            .set_bool("remote.origin.promisor", true)
            .expect("Failed to set promisor");
        config
            .set_str("remote.origin.partialclonefilter", "blob:none")
            .expect("Failed to set partialclonefilter");

        let result = get_clone_filter_info(test_repo.path_str()).await;
        assert!(result.is_ok());
        let info = result.unwrap();
        assert!(info.is_partial_clone);
        assert_eq!(info.filter, Some("blob:none".to_string()));
        assert_eq!(info.promisor_remote, Some("origin".to_string()));
    }

    #[tokio::test]
    async fn test_get_clone_filter_info_with_extensions_partial_clone() {
        let test_repo = TestRepo::with_initial_commit();
        let repo = test_repo.repo();

        // Add a remote first
        repo.remote("origin", "https://example.com/repo.git")
            .expect("Failed to add remote");

        // Simulate partial clone via extensions.partialClone
        let mut config = repo.config().expect("Failed to get config");
        config
            .set_str("extensions.partialClone", "origin")
            .expect("Failed to set extensions.partialClone");
        config
            .set_str("remote.origin.partialclonefilter", "tree:0")
            .expect("Failed to set partialclonefilter");

        let result = get_clone_filter_info(test_repo.path_str()).await;
        assert!(result.is_ok());
        let info = result.unwrap();
        assert!(info.is_partial_clone);
        assert_eq!(info.filter, Some("tree:0".to_string()));
        assert_eq!(info.promisor_remote, Some("origin".to_string()));
    }

    #[tokio::test]
    async fn test_get_clone_filter_info_nonexistent_repo() {
        let result = get_clone_filter_info("/nonexistent/path/to/repo".to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_clone_filter_info_struct_serialization() {
        let info = CloneFilterInfo {
            is_partial_clone: true,
            filter: Some("blob:none".to_string()),
            promisor_remote: Some("origin".to_string()),
        };
        let json = serde_json::to_string(&info).expect("Failed to serialize");
        assert!(json.contains("isPartialClone"));
        assert!(json.contains("blob:none"));
        assert!(json.contains("promisorRemote"));
    }
}
