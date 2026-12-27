//! Remote command handlers

mod fetch_pull;
#[path = "remote/push.rs"]
mod push_ops;
#[cfg(test)]
#[path = "remote/remote_tests.rs"]
mod test_suite;

pub(crate) use fetch_pull::resolve_fetch_remote;
pub use fetch_pull::*;
#[cfg(test)]
use fetch_pull::{
    fast_forward_to, fetch_internal, fetch_single_remote, merge_fetched_commit, pull_branch,
    pull_should_rebase,
};

#[cfg(test)]
use push_ops::push_branch;
pub(crate) use push_ops::resolve_push_remote;
pub use push_ops::*;
#[cfg(test)]
use push_ops::{
    poll_push_child, push_remote_url, push_single_remote, push_via_cli, reap_abandoned_push,
    run_push_command, PushOutcome,
};

use std::path::Path;
use tauri::{command, AppHandle, Emitter, Manager};

use crate::error::{GitnadoError, Result};
use crate::models::{Remote, RemoteOperationResult};
use crate::services::cancellation::CancellationRegistry;
use crate::services::credentials_service::TransferAbort;
use crate::services::remote_ops::{self, RemoteOp, RemoteOpRegistry};
use crate::services::transfer_monitor::{OperationProgress, ProgressSink, TransferMonitor};
#[cfg(test)]
use crate::utils::create_command;

/// The sink that turns a transfer snapshot into the `operation-progress` event
/// `src/services/progress.service.ts` listens for.
fn progress_sink<R: tauri::Runtime>(app_handle: &AppHandle<R>) -> ProgressSink {
    let app = app_handle.clone();
    std::sync::Arc::new(move |progress: OperationProgress| {
        let _ = app.emit("operation-progress", progress);
    })
}

/// The monitor a user-initiated remote operation runs under: cancellable via
/// `operation_id`, and reporting progress to the row that id belongs to.
fn operation_monitor<R: tauri::Runtime>(
    app_handle: &AppHandle<R>,
    operation_id: Option<String>,
    message: impl Into<String>,
    token: crate::services::cancellation::CancellationToken,
) -> TransferMonitor {
    TransferMonitor::new(operation_id, message, token, progress_sink(app_handle))
}

/// Name the reason a git2 transfer stopped.
///
/// A cancelled and a timed-out transfer both surface from libgit2 as a
/// generic error, and the two flags are the only way to tell either of them
/// from a real failure that merely happened to land at the same moment — see
/// `credentials_service::TransferAbort`.
fn transfer_failure(
    abort: &TransferAbort,
    error: git2::Error,
    timeout_message: &str,
) -> GitnadoError {
    if abort.cancelled() {
        GitnadoError::OperationCancelled
    } else if abort.timed_out() {
        GitnadoError::OperationTimeout(timeout_message.to_string())
    } else {
        error.into()
    }
}

/// Add a new remote
#[command]
pub async fn add_remote(path: String, name: String, url: String) -> Result<Remote> {
    let repo = git2::Repository::open(Path::new(&path))?;

    // Check if remote already exists
    if repo.find_remote(&name).is_ok() {
        return Err(GitnadoError::OperationFailed(format!(
            "Remote '{}' already exists",
            name
        )));
    }

    let remote = repo.remote(&name, &url)?;

    Ok(Remote {
        name,
        url: remote.url().unwrap_or("").to_string(),
        push_url: remote.pushurl().ok().flatten().map(|s| s.to_string()),
    })
}

/// Remove a remote
#[command]
pub async fn remove_remote(path: String, name: String) -> Result<()> {
    let repo = git2::Repository::open(Path::new(&path))?;

    // Check if remote exists
    repo.find_remote(&name)
        .map_err(|_| GitnadoError::RemoteNotFound(name.clone()))?;

    repo.remote_delete(&name)?;

    Ok(())
}

/// Rename a remote
#[command]
pub async fn rename_remote(path: String, old_name: String, new_name: String) -> Result<Remote> {
    let repo = git2::Repository::open(Path::new(&path))?;

    // Check if old remote exists
    let old_remote = repo
        .find_remote(&old_name)
        .map_err(|_| GitnadoError::RemoteNotFound(old_name.clone()))?;

    let url = old_remote.url().unwrap_or("").to_string();
    let push_url = old_remote.pushurl().ok().flatten().map(|s| s.to_string());

    // Check if new name already exists
    if repo.find_remote(&new_name).is_ok() {
        return Err(GitnadoError::OperationFailed(format!(
            "Remote '{}' already exists",
            new_name
        )));
    }

    // git2 remote_rename returns problems as a string array
    let problems = repo.remote_rename(&old_name, &new_name)?;

    if !problems.is_empty() {
        let problem_list: Vec<&str> = problems.iter().filter_map(|s| s.ok().flatten()).collect();
        if !problem_list.is_empty() {
            tracing::warn!("Remote rename had issues: {:?}", problem_list);
        }
    }

    Ok(Remote {
        name: new_name,
        url,
        push_url,
    })
}

/// Set the URL of a remote
///
/// An empty `url` with `push` set clears the push URL so pushes fall back to
/// the fetch URL — that is the only way to undo a divergent push destination.
/// An empty fetch URL is refused: a remote without one is unusable.
#[command]
pub async fn set_remote_url(
    path: String,
    name: String,
    url: String,
    push: Option<bool>,
) -> Result<Remote> {
    let repo = git2::Repository::open(Path::new(&path))?;

    // Check if remote exists
    repo.find_remote(&name)
        .map_err(|_| GitnadoError::RemoteNotFound(name.clone()))?;

    let url = url.trim();

    if push.unwrap_or(false) {
        match repo.remote_set_pushurl(&name, if url.is_empty() { None } else { Some(url) }) {
            // Deleting an absent pushurl reports NotFound; the remote is
            // already in the state the caller asked for.
            Err(e) if url.is_empty() && e.code() == git2::ErrorCode::NotFound => {}
            other => other?,
        }
    } else {
        if url.is_empty() {
            return Err(GitnadoError::OperationFailed(
                "Remote URL cannot be empty".to_string(),
            ));
        }
        repo.remote_set_url(&name, url)?;
    }

    // Get updated remote info
    let remote = repo.find_remote(&name)?;

    Ok(Remote {
        name,
        url: remote.url().unwrap_or("").to_string(),
        push_url: remote.pushurl().ok().flatten().map(|s| s.to_string()),
    })
}

/// Get all remotes
#[command]
pub async fn get_remotes(path: String) -> Result<Vec<Remote>> {
    let repo = git2::Repository::open(Path::new(&path))?;
    let remotes = repo.remotes()?;

    let mut result = Vec::new();

    for name in remotes.iter().filter_map(|s| s.ok().flatten()) {
        if let Ok(remote) = repo.find_remote(name) {
            result.push(Remote {
                name: name.to_string(),
                url: remote.url().unwrap_or("").to_string(),
                push_url: remote.pushurl().ok().flatten().map(|s| s.to_string()),
            });
        }
    }

    Ok(result)
}

/// Backend half of the offline/allowlist gate for a remote operation.
///
/// The frontend gate (`checkNetworkAllowed`) still runs first and is the half
/// that can explain the refusal before any work starts; this is the backstop
/// for a call site that forgets it. `resolve` names the remote the operation
/// will ACTUALLY contact — assuming "origin" evaluates the allowlist against
/// the wrong host in the ordinary fork layout, which is the same reason
/// `get_pull_remote` and `get_push_remote` exist. `for_push` judges the
/// remote's `pushurl` when it has one, which is where a push really goes.
///
/// Offline mode used to short-circuit here to `guard_remote(path, None)`, on
/// the belief that it "refuses everything" so naming the remote was wasted
/// work. It does not: `check` permits a target that never leaves the machine.
/// That fast path threw away both the remote `resolve` had just named and the
/// push/fetch distinction, and judged the CURRENT BRANCH's tracking remote and
/// its FETCH url instead — so with a branch tracking a local `/mnt/usb` remote
/// it let a `fetch` from `origin` on github.com through (the backstop failing
/// OPEN, with nothing behind it to re-check), and with a branch tracking
/// `origin` it refused a push to `/mnt/usb`. Nothing is paid for on the hot
/// path regardless: `guard_remote`/`guard_push_remote` return immediately when
/// no policy is in force, and the repository is only opened past this point.
fn guard_remote_op(
    path: &str,
    for_push: bool,
    resolve: impl FnOnce(&git2::Repository) -> Option<String>,
) -> Result<()> {
    let settings = crate::services::security::global().snapshot();
    if !settings.offline_mode && settings.remote_allowlist.is_empty() {
        return Ok(());
    }
    let repo = git2::Repository::open(Path::new(path)).ok();
    let remote = repo.as_ref().and_then(resolve);
    if for_push {
        crate::services::security::guard_push_remote(path, remote.as_deref())
    } else {
        crate::services::security::guard_remote(path, remote.as_deref())
    }
}

/// The gate for a push to SEVERAL remotes: every destination is checked
/// before any is contacted, so one disallowed remote refuses the whole
/// gesture rather than half-pushing. Judged on each remote's push URL.
fn guard_push_destinations(path: &str, remotes: &[String]) -> Result<()> {
    for r in remotes {
        crate::services::security::guard_push_remote(path, Some(r))?;
        // ...and the LFS endpoint its pre-push upload would reach.
        crate::commands::lfs::guard_lfs_upload(path, Some(r))?;
    }
    Ok(())
}

/// The message and IPC error code for a failure reported through an EVENT
/// rather than as a command result.
///
/// The code is what the frontend already switches on (MERGE_CONFLICT,
/// REBASE_CONFLICT, ...); a late completion that carried only prose lost it.
fn late_failure(prefix: &str, error: GitnadoError) -> (String, Option<String>) {
    let message = format!("{}: {}", prefix, error);
    (message, Some(crate::error::ErrorResponse::from(error).code))
}

/// The event a fetch that landed after its reported timeout should emit, if
/// any.
///
/// A free function rather than a closure body so both branches are testable:
/// whether a background fetch stays silent, and what a user-initiated one says
/// when it lands late, are user-visible decisions.
fn fetch_late_event(
    quiet: bool,
    late: Result<()>,
    remote: String,
    repo_path: String,
) -> Option<RemoteOperationResult> {
    // A fetch the user did not ask for must not announce itself, late or not.
    if quiet {
        return None;
    }
    let (success, message, error_code) = match late {
        Ok(()) => (
            true,
            "Fetch finished after it was reported as timed out".to_string(),
            None,
        ),
        Err(e) => {
            let (message, code) =
                late_failure("Fetch failed after it was reported as timed out", e);
            (false, message, code)
        }
    };
    Some(RemoteOperationResult {
        operation: "fetch".to_string(),
        remote,
        repo_path,
        success,
        message,
        error_code,
        late: true,
    })
}

/// Refuse a pull while another operation is unresolved, the way merge() does.
fn ensure_pullable(repo_path: &Path) -> Result<()> {
    let repo = git2::Repository::open(repo_path)?;
    match repo.state() {
        git2::RepositoryState::Clean => Ok(()),
        git2::RepositoryState::Merge => Err(GitnadoError::OperationFailed(
            "You have not concluded your merge (MERGE_HEAD exists). Resolve the \
             conflicts and commit, or abort the merge, before pulling."
                .to_string(),
        )),
        state => Err(GitnadoError::OperationFailed(format!(
            "Cannot pull: another operation is in progress ({:?}). \
             Complete or abort it first.",
            state
        ))),
    }
}

/// The timeout a `timeout_secs` argument asks for. `None`/`0` means none.
fn network_timeout(timeout_secs: Option<u64>) -> Option<std::time::Duration> {
    timeout_secs
        .filter(|secs| *secs > 0)
        .map(std::time::Duration::from_secs)
}

/// The wall-clock deadline that timeout implies, for enforcement INSIDE the
/// blocking task — the same thing `clone_repository` computes for its own.
fn network_deadline(timeout_secs: Option<u64>) -> Option<std::time::Instant> {
    network_timeout(timeout_secs).map(|d| std::time::Instant::now() + d)
}

/// Await a spawned remote operation under `timeout`, without abandoning it.
///
/// `tokio::time::timeout` drops the future it wraps; it does NOT cancel a
/// `tokio::task::spawn_blocking` task. The merge, the rebase, the push kept
/// running on its thread and landed minutes after the user was told the
/// operation had timed out: refs and the working tree changed with no event,
/// no refresh and no toast, and the retry hit `ensure_pullable`'s "another
/// operation is in progress" or produced a second merge nobody asked for. The
/// in-task deadline usually stops the transfer first, but work already past
/// the network phase cannot be stopped — so the still-running handle is handed
/// to a detached reporter that announces the real outcome when it lands.
///
/// `on_late` is skipped when the abandoned task ends in `OperationTimeout`:
/// that is the in-task deadline stopping the work cleanly, before anything was
/// written — the very outcome the caller was already told about — so there is
/// nothing new to report. `OperationTimeoutAfterChange` is deliberately NOT
/// suppressed: it means the work had already changed the repository.
async fn await_remote_task<T: Send + 'static>(
    timeout: Option<std::time::Duration>,
    label: &str,
    mut handle: tokio::task::JoinHandle<Result<T>>,
    on_late: impl FnOnce(Result<T>) + Send + 'static,
) -> Result<T> {
    let label_owned = label.to_string();
    let late_label = label.to_string();
    let join_failed = move |e: tokio::task::JoinError| {
        GitnadoError::Custom(format!("{} task failed: {}", label_owned, e))
    };

    let Some(timeout) = timeout else {
        return handle.await.map_err(join_failed)?;
    };

    // `&mut JoinHandle` is itself a Future (JoinHandle is Unpin), so the task
    // survives the timeout and can still be moved into the reporter below.
    match tokio::time::timeout(timeout, &mut handle).await {
        Ok(joined) => joined.map_err(join_failed)?,
        Err(_) => {
            tokio::spawn(async move {
                match handle.await {
                    Ok(Err(GitnadoError::OperationTimeout(_))) => {}
                    Ok(result) => on_late(result),
                    // A panic AFTER the task moved refs or rewrote the working
                    // tree is exactly the silent mutation this reporter exists
                    // to prevent, so a log line is not enough: report it like
                    // any other late failure so the frontend refreshes.
                    Err(e) => {
                        tracing::warn!("abandoned remote task failed to join: {}", e);
                        on_late(Err(GitnadoError::Custom(format!(
                            "{} task failed: {}",
                            late_label, e
                        ))));
                    }
                }
            });
            Err(GitnadoError::OperationTimeout(format!(
                "{} operation timed out",
                label
            )))
        }
    }
}

/// Cancel an ongoing remote operation
#[command]
pub async fn cancel_operation(
    registry: tauri::State<'_, CancellationRegistry>,
    operation_id: String,
) -> Result<bool> {
    Ok(registry.cancel(&operation_id))
}

// Shallow/Partial Clone Operations
// ========================================================================

/// Deepen a shallow repository by fetching more history
#[command]
pub async fn deepen_repository<R: tauri::Runtime>(
    app: AppHandle<R>,
    path: String,
    depth: u32,
    remote: Option<String>,
    remote_url: Option<String>,
    token: Option<String>,
    timeout_secs: Option<u64>,
) -> Result<()> {
    let fetch = HistoryFetch {
        remote,
        remote_url,
        token,
        timeout_secs,
    };
    shallow_fetch(&app, path, Some(depth), fetch, None).await
}

/// Convert a shallow repository to a full clone by fetching all history
#[command]
pub async fn unshallow_repository<R: tauri::Runtime>(
    app: AppHandle<R>,
    path: String,
    remote: Option<String>,
    remote_url: Option<String>,
    token: Option<String>,
    timeout_secs: Option<u64>,
) -> Result<()> {
    let fetch = HistoryFetch {
        remote,
        remote_url,
        token,
        timeout_secs,
    };
    shallow_fetch(&app, path, None, fetch, None).await
}

#[allow(clippy::too_many_arguments)]
#[command]
pub async fn deepen_repository_with_progress<R: tauri::Runtime>(
    app: AppHandle<R>,
    path: String,
    depth: u32,
    operation_id: String,
    remote: Option<String>,
    remote_url: Option<String>,
    token: Option<String>,
    timeout_secs: Option<u64>,
) -> Result<()> {
    let fetch = HistoryFetch {
        remote,
        remote_url,
        token,
        timeout_secs,
    };
    shallow_fetch(
        &app,
        path,
        Some(depth),
        fetch,
        Some((operation_id, progress_sink(&app))),
    )
    .await
}

#[command]
pub async fn unshallow_repository_with_progress<R: tauri::Runtime>(
    app: AppHandle<R>,
    path: String,
    operation_id: String,
    remote: Option<String>,
    remote_url: Option<String>,
    token: Option<String>,
    timeout_secs: Option<u64>,
) -> Result<()> {
    let fetch = HistoryFetch {
        remote,
        remote_url,
        token,
        timeout_secs,
    };
    shallow_fetch(
        &app,
        path,
        None,
        fetch,
        Some((operation_id, progress_sink(&app))),
    )
    .await
}

#[derive(Default)]
struct HistoryFetch {
    remote: Option<String>,
    remote_url: Option<String>,
    token: Option<String>,
    timeout_secs: Option<u64>,
}

#[command]
pub async fn get_history_fetch_target(path: String) -> Result<Remote> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(&path)?;
        let name = resolve_fetch_remote(&repo, None);
        let url = history_fetch_url(&path, &name)?;
        Ok(Remote {
            name,
            url,
            push_url: None,
        })
    })
    .await
}

// Use Git's first effective URL for both confirmation and execution. libgit2
// can return the last URL when a remote has more than one.
fn history_fetch_url(path: &str, name: &str) -> Result<String> {
    let destination = crate::utils::create_command("git")
        .args(["-C", path, "remote", "get-url", "--", name])
        .output()?;
    let url = std::str::from_utf8(&destination.stdout)
        .ok()
        .map(|s| s.trim_end_matches(['\r', '\n']))
        .filter(|s| destination.status.success() && !s.is_empty())
        .ok_or_else(|| GitnadoError::RemoteNotFound(name.into()))?;
    crate::utils::reject_flag_like(url, "Fetch URL")?;
    Ok(url.into())
}

async fn shallow_fetch<R: tauri::Runtime>(
    app: &AppHandle<R>,
    path: String,
    depth: Option<u32>,
    fetch: HistoryFetch,
    progress: Option<(String, ProgressSink)>,
) -> Result<()> {
    let slot = app
        .state::<RemoteOpRegistry>()
        .acquire(Path::new(&path), RemoteOp::Fetch)?;
    let guard = app
        .state::<CancellationRegistry>()
        .guard(progress.as_ref().map(|(id, _)| id.clone()));
    let deadline = network_deadline(fetch.timeout_secs);
    remote_ops::run_holding(Some(slot), RemoteOp::Fetch, move || {
        let command = shallow_command(&path, depth, fetch)?;
        execute_shallow_command(command, progress, &guard, deadline)
            .map_err(|error| history_fetch_failure(&path, error))
    })
    .await
}

fn history_fetch_failure(path: &str, error: GitnadoError) -> GitnadoError {
    if !matches!(
        error,
        GitnadoError::OperationCancelled | GitnadoError::OperationTimeout(_)
    ) {
        return error;
    }
    // Forced termination (notably taskkill on Windows) can bypass Git's
    // lock rollback. The common directory is shared by all linked worktrees.
    let Some(lock) = git2::Repository::open(path)
        .ok()
        .map(|repo| repo.commondir().join("shallow.lock"))
        .filter(|lock| lock.exists())
    else {
        return error;
    };
    let advice = format!(
        "{} still exists. Wait for Git operations in all worktrees to finish. \
         Only if you confirm the lock is stale, move that lock file aside and retry. \
         Do not remove the shallow file.",
        lock.display()
    );
    if let GitnadoError::OperationTimeout(message) = error {
        return GitnadoError::OperationTimeout(format!("{message}. {advice}"));
    }
    // A normal cancellation is a quiet acknowledgement in the UI. This one
    // needs to show the recovery instructions instead.
    GitnadoError::OperationFailed(format!("History fetch cancelled. {advice}"))
}

fn history_config_value<'a>(entry: &'a git2::ConfigEntry<'_>, field: &str) -> Result<&'a str> {
    if entry.has_value() {
        Ok(entry.value()?)
    } else if matches!(field, "prune" | "pruneTags" | "promisor") {
        Ok("true")
    } else {
        Err(GitnadoError::OperationFailed(format!(
            "Missing value for {}",
            entry.name()?
        )))
    }
}

fn require_transport_git(minor: u32, operation: &str) -> Result<()> {
    let output = crate::utils::create_command("git")
        .arg("--version")
        .output()?;
    check_transport_git(
        output.status.success(),
        &String::from_utf8_lossy(&output.stdout),
        minor,
        operation,
    )
}

fn check_transport_git(success: bool, version: &str, minor: u32, operation: &str) -> Result<()> {
    if success && super::repository::git_at_least_2(version, minor) {
        return Ok(());
    }
    Err(GitnadoError::OperationFailed(format!(
        "{operation} requires Git 2.{minor} or newer. Update Git and retry."
    )))
}

fn shallow_command(
    path: &str,
    depth: Option<u32>,
    fetch: HistoryFetch,
) -> Result<crate::utils::GitCommand> {
    if depth == Some(0) {
        return Err(GitnadoError::OperationFailed(
            "Depth must be greater than zero".to_string(),
        ));
    }
    let repo = git2::Repository::open(path)?;
    let name = resolve_fetch_remote(&repo, fetch.remote);
    let url = history_fetch_url(path, &name)?;
    crate::services::security::guard_remote_url(&url)?;
    if fetch
        .remote_url
        .as_deref()
        .is_some_and(|expected| expected != url)
    {
        return Err(GitnadoError::OperationFailed(
            "Fetch URL changed; retry the history fetch".into(),
        ));
    }
    if !repo.is_shallow() {
        return Err(GitnadoError::OperationFailed(
            "Repository is already unshallow".to_string(),
        ));
    }
    // Git 2.31 introduced the command-scoped GIT_CONFIG_COUNT entries below.
    require_transport_git(31, "Fetching shallow history")?;
    let flag = depth.map_or_else(|| "--unshallow".to_string(), |n| format!("--deepen={n}"));
    let mut command = crate::utils::create_command("git");
    if let (Some(token), Some(_)) = (fetch.token, fetch.remote_url) {
        crate::utils::apply_token_credential_helper(&mut command, &token, &url);
    }

    // A name would re-read remote.<name>.url, and passing the effective URL
    // directly would apply insteadOf a second time. Git rewrites only once:
    // give it a unique, exact match whose replacement is the checked URL.
    // Keep the URL out of argv and append after the scoped credential helper.
    let target = format!("gitnado-history-{}", uuid::Uuid::new_v4());
    let mut index = command
        .get_envs()
        .find(|(key, _)| *key == "GIT_CONFIG_COUNT")
        .and_then(|(_, value)| value?.to_str()?.parse::<usize>().ok())
        .unwrap_or_default();
    let mut append_config = |key: String, value: &str| {
        command
            .env(format!("GIT_CONFIG_KEY_{index}"), key)
            .env(format!("GIT_CONFIG_VALUE_{index}"), value);
        index += 1;
    };
    append_config(format!("url.{url}.insteadOf"), &target);
    append_config(format!("remote.{target}.url"), &target);

    // A command-local remote lets Git apply the normal remote-over-global
    // precedence without ever looking up the original remote's URL again.
    let config = repo.config()?;
    // Supply the promisor filter as remote configuration, not --filter:
    // registering a new partial clone would persist the disposable name.
    for field in [
        "fetch",
        "prune",
        "pruneTags",
        "tagOpt",
        "promisor",
        "partialclonefilter",
        "proxy",
        "proxyAuthMethod",
        "uploadpack",
    ] {
        let mut entries = config.multivar(&format!("remote.{name}.{field}"), None)?;
        while let Some(entry) = entries.next() {
            let entry = entry?;
            let value = history_config_value(entry, field)?;
            append_config(format!("remote.{target}.{field}"), value);
        }
    }
    command
        .env("GIT_CONFIG_COUNT", index.to_string())
        .args([
            "-C",
            path,
            "fetch",
            "--progress",
            "--no-recurse-submodules",
            &flag,
            "--",
            &target,
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped());
    Ok(command)
}

fn stop_history_fetch(
    child: &mut std::process::Child,
    reader: &std::thread::JoinHandle<String>,
) -> std::io::Result<std::process::ExitStatus> {
    // Give Git's signal handler a chance to roll back its own shallow.lock.
    // Never unlink it here: it might belong to another process.
    #[cfg(unix)]
    use rustix::process::{kill_process_group, Pid, Signal};
    #[cfg(unix)]
    let group = Pid::from_child(child);
    #[cfg(unix)]
    let _ = kill_process_group(group, Signal::TERM);
    #[cfg(windows)]
    let _ = crate::utils::create_command("taskkill")
        .args(["/T", "/PID", &child.id().to_string()])
        .output();
    for _ in 0..25 {
        std::thread::sleep(std::time::Duration::from_millis(20));
        // A still-running transport may own the pipe even if Git has exited.
        if !reader.is_finished() {
            continue;
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Ok(status);
        }
    }
    #[cfg(unix)]
    let _ = kill_process_group(group, Signal::KILL);
    #[cfg(windows)]
    let _ = crate::utils::create_command("taskkill")
        .args(["/F", "/T", "/PID", &child.id().to_string()])
        .output();
    let _ = child.kill();
    child.wait()
}

fn execute_shallow_command(
    mut command: crate::utils::GitCommand,
    progress: Option<(String, ProgressSink)>,
    guard: &crate::services::cancellation::OperationGuard,
    deadline: Option<std::time::Instant>,
) -> Result<()> {
    use std::time::Instant;
    let check = || {
        if guard.is_cancelled() {
            return Err(GitnadoError::OperationCancelled);
        }
        if deadline.is_some_and(|end| Instant::now() >= end) {
            return Err(GitnadoError::OperationTimeout(
                "History fetch timed out".into(),
            ));
        }
        Ok(())
    };
    check()?;
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut *command, 0);
    let started = Instant::now();
    let mut child = command.spawn().map_err(|e| {
        GitnadoError::OperationFailed(format!("Failed to start history fetch: {e}"))
    })?;
    let pipe = child.stderr.take().unwrap();
    let reader = std::thread::spawn(move || {
        super::repository::drain_clone_stderr(pipe, |update| {
            if let Some((operation_id, sink)) = &progress {
                sink(OperationProgress {
                    operation_id: operation_id.clone(),
                    message: update.stage,
                    progress: (update.total_objects > 0).then_some(update.percent),
                    received_objects: update.received_objects,
                    total_objects: update.total_objects,
                    received_bytes: update.received_bytes,
                });
            }
        })
    });
    let (status, interrupted) = loop {
        // A fetch that finished between polls wins over a late cancellation.
        let result = child
            .try_wait()
            .map_err(GitnadoError::from)
            .and_then(|status| {
                if status.is_none() {
                    check()?;
                }
                Ok(status)
            });
        match result {
            Ok(Some(status)) => break (status, None),
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(error) => break (stop_history_fetch(&mut child, &reader)?, Some(error)),
        }
    };
    let stderr = reader.join().unwrap_or_default();
    let output = std::process::Output {
        status,
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    };
    command.report_run(started, &output);
    if !status.success() {
        if let Some(error) = interrupted {
            return Err(error);
        }
        return Err(GitnadoError::OperationFailed(
            crate::commands::credentials::redact_credentials_in_text(stderr.trim()),
        ));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) use tests::history_app;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;
    use std::sync::{Arc, Mutex};

    pub(crate) fn history_app() -> tauri::App<tauri::test::MockRuntime> {
        tauri::test::mock_builder()
            .manage(RemoteOpRegistry::default())
            .manage(CancellationRegistry::default())
            .invoke_handler(tauri::generate_handler![
                get_history_fetch_target,
                deepen_repository,
                unshallow_repository,
                deepen_repository_with_progress,
                unshallow_repository_with_progress
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap()
    }

    fn shallow_clone() -> (TestRepo, tempfile::TempDir, String) {
        shallow_clone_with_options(&[])
    }

    fn shallow_clone_with_options(options: &[&str]) -> (TestRepo, tempfile::TempDir, String) {
        let source = TestRepo::with_initial_commit();
        source
            .repo()
            .config()
            .unwrap()
            .set_bool("uploadpack.allowFilter", true)
            .unwrap();
        source.create_commit("Second", &[("README.md", "second")]);
        source.create_commit("Third", &[("README.md", "third")]);
        source.create_commit("Fourth", &[("README.md", "fourth")]);
        let destination = tempfile::tempdir().unwrap();
        let clone = destination.path().join("clone");
        let url = url::Url::from_directory_path(&source.path).unwrap();
        let output = create_command("git")
            .args(["clone", "--depth=1"])
            .args(options)
            .arg(url.as_str())
            .arg(&clone)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        (source, destination, clone.to_string_lossy().into_owned())
    }

    #[tokio::test]
    async fn unshallow_preserves_missing_blobs_without_registering_the_pinned_remote() {
        let (_source, _destination, path) = shallow_clone_with_options(&["--filter=blob:none"]);
        let repo = git2::Repository::open(&path).unwrap();
        let config = repo.commondir().join("config");
        let before = std::fs::read(&config).unwrap();
        assert_eq!(reachable_commits(&path), 1);
        let target = get_history_fetch_target(path.clone()).await.unwrap();
        let app = history_app();
        unshallow_repository(
            app.handle().clone(),
            path.clone(),
            Some(target.name),
            Some(target.url),
            None,
            Some(10),
        )
        .await
        .unwrap();
        assert_eq!(reachable_commits(&path), 4);
        assert!(!git2::Repository::open(&path).unwrap().is_shallow());
        let missing = create_command("git")
            .args([
                "-C",
                &path,
                "rev-list",
                "--objects",
                "--missing=print",
                "HEAD",
            ])
            .env("GIT_NO_LAZY_FETCH", "1")
            .output()
            .unwrap();
        assert!(missing.status.success());
        assert_eq!(
            String::from_utf8(missing.stdout)
                .unwrap()
                .lines()
                .filter(|line| line.starts_with('?'))
                .count(),
            3
        );
        assert_eq!(std::fs::read(config).unwrap(), before);
    }

    fn reachable_commits(path: &str) -> usize {
        let output = std::process::Command::new("git")
            .args(["-C", path, "rev-list", "--count", "HEAD"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output);
        String::from_utf8(output.stdout)
            .unwrap()
            .trim()
            .parse()
            .unwrap()
    }

    #[tokio::test]
    async fn deepens_and_unshallows_with_progress() {
        let (_source, _destination, path) = shallow_clone();
        let app = history_app();
        let repo = git2::Repository::open(&path).unwrap();
        repo.remote_rename("origin", "backup").unwrap();
        repo.set_head_detached(repo.head().unwrap().target().unwrap())
            .unwrap();
        assert_eq!(reachable_commits(&path), 1);
        deepen_repository(
            app.handle().clone(),
            path.clone(),
            1,
            None,
            None,
            None,
            Some(30),
        )
        .await
        .unwrap();
        assert_eq!(reachable_commits(&path), 2);
        assert!(git2::Repository::open(&path).unwrap().is_shallow());

        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded = events.clone();
        let sink: ProgressSink = Arc::new(move |event| recorded.lock().unwrap().push(event));
        shallow_fetch(
            app.handle(),
            path.clone(),
            None,
            HistoryFetch::default(),
            Some(("history-1".to_string(), sink)),
        )
        .await
        .unwrap();
        assert_eq!(reachable_commits(&path), 4);
        assert!(!git2::Repository::open(&path).unwrap().is_shallow());
        let events = events.lock().unwrap();
        assert!(!events.is_empty());
        assert!(events.iter().all(|event| event.operation_id == "history-1"));
    }

    #[tokio::test]
    async fn validates_depth_and_shallow_state_and_reports_git_errors() {
        let (source, _destination, path) = shallow_clone();
        let app = history_app();
        source.add_remote("origin", "/local/repo");
        assert!(shallow_command(
            "/nonexistent/gitnado-repository",
            None,
            HistoryFetch::default()
        )
        .is_err());
        let err = deepen_repository(
            app.handle().clone(),
            path.clone(),
            0,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("Depth must be greater than zero"));
        let err = unshallow_repository(
            app.handle().clone(),
            source.path_str(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("already unshallow"));
        git2::Repository::open(&path)
            .unwrap()
            .remote_set_url("origin", "/nonexistent/gitnado-remote")
            .unwrap();
        assert!(
            unshallow_repository(app.handle().clone(), path, None, None, None, None)
                .await
                .is_err()
        );
    }

    #[test]
    fn reports_a_failure_to_start_git() {
        let command = crate::utils::create_command("/nonexistent/gitnado-git");
        let guard = CancellationRegistry::default().guard(None);
        let error = execute_shallow_command(command, None, &guard, None).unwrap_err();
        assert!(error.to_string().contains("Failed to start history fetch"));
    }

    #[test]
    fn scopes_history_credentials_to_the_pinned_fetch_url() {
        let (_source, _destination, path) = shallow_clone();
        let repo = git2::Repository::open(&path).unwrap();
        let url = "https://fetch.example.test:8443/org/project";
        repo.remote("backup", url).unwrap();
        repo.remote_set_pushurl("backup", Some("https://push.example.test/org/project"))
            .unwrap();
        let mut config = repo.config().unwrap();
        config
            .set_str("remote.backup.proxy", "https://proxy.example.test")
            .unwrap();
        config
            .set_str("remote.backup.proxyAuthMethod", "negotiate")
            .unwrap();
        config
            .set_str("remote.backup.uploadpack", "project-upload-pack")
            .unwrap();
        let fetch = |name: &str, expected: Option<&str>| HistoryFetch {
            remote: Some(name.into()),
            remote_url: expected.map(str::to_owned),
            token: Some("history-test-token".into()),
            timeout_secs: None,
        };
        let cmd = shallow_command(&path, Some(2), fetch("backup", Some(url))).unwrap();
        assert!(!cmd.get_args().any(|arg| arg == "backup"));
        assert!(!cmd.get_args().any(|arg| arg == url));
        assert!(!cmd
            .get_args()
            .any(|arg| arg.to_string_lossy().contains("history-test-token")));
        let env: std::collections::HashMap<_, _> = cmd
            .get_envs()
            .filter_map(|(k, v)| Some((k.to_str()?, v?.to_str()?)))
            .collect();
        assert_eq!(
            env["GIT_CONFIG_KEY_1"],
            "credential.https://fetch.example.test:8443.helper"
        );
        assert_eq!(env["GITNADO_GIT_TOKEN"], "history-test-token");
        assert_eq!(env["GIT_CONFIG_KEY_2"], format!("url.{url}.insteadOf"));
        let target = cmd.get_args().last().unwrap().to_str().unwrap();
        let settings: std::collections::HashMap<_, _> =
            (0..env["GIT_CONFIG_COUNT"].parse::<usize>().unwrap())
                .map(|i| {
                    (
                        env[format!("GIT_CONFIG_KEY_{i}").as_str()],
                        env[format!("GIT_CONFIG_VALUE_{i}").as_str()],
                    )
                })
                .collect();
        for (field, value) in [
            ("proxy", "https://proxy.example.test"),
            ("proxyAuthMethod", "negotiate"),
            ("uploadpack", "project-upload-pack"),
        ] {
            assert_eq!(settings[format!("remote.{target}.{field}").as_str()], value);
        }
        let unpinned = shallow_command(&path, None, fetch("backup", None)).unwrap();
        assert!(!unpinned.get_envs().any(|(k, _)| k == "GITNADO_GIT_TOKEN"));
        assert!(matches!(
            shallow_command(&path, None, fetch("missing", None)),
            Err(GitnadoError::RemoteNotFound(_))
        ));
        assert!(matches!(
            shallow_command(&path, None, fetch("origin", Some(url))),
            Err(GitnadoError::OperationFailed(_))
        ));
        repo.config()
            .unwrap()
            .set_str("remote.blank.url", "\n")
            .unwrap();
        assert!(matches!(
            shallow_command(&path, None, fetch("blank", None)),
            Err(GitnadoError::RemoteNotFound(_))
        ));
    }

    #[tokio::test]
    async fn pins_first_effective_url_and_tracking_refspec_across_config_changes() {
        let (source, _destination, path) = shallow_clone();
        let latest = source.create_commit("Fifth", &[("README.md", "five")]);
        let repo = git2::Repository::open(&path).unwrap();
        let mut config = repo.config().unwrap();
        let url = config.get_string("remote.origin.url").unwrap();
        config.set_str("remote.origin.url", "local-source").unwrap();
        config
            .set_str(&format!("url.{url}.insteadOf"), "local-source")
            .unwrap();
        config
            .set_multivar("remote.origin.url", "^$", "/missing/secondary")
            .unwrap();
        let target = get_history_fetch_target(path.clone()).await.unwrap();
        assert_eq!(target.url, url);
        let command = shallow_command(
            &path,
            None,
            HistoryFetch {
                remote: Some(target.name),
                remote_url: Some(target.url),
                ..Default::default()
            },
        )
        .unwrap();
        config.remove_multivar("remote.origin.url", ".*").unwrap();
        config
            .set_str("remote.origin.url", "/missing/changed")
            .unwrap();
        config
            .set_str("url./missing/rewrite.insteadOf", &url)
            .unwrap();
        config
            .set_str(
                "remote.origin.fetch",
                "+refs/heads/*:refs/remotes/unexpected/*",
            )
            .unwrap();
        execute_shallow_command(
            command,
            None,
            &CancellationRegistry::default().guard(None),
            None,
        )
        .unwrap();
        assert_eq!(reachable_commits(&path), 4);
        let tracking = format!("refs/remotes/origin/{}", source.current_branch());
        assert_eq!(repo.refname_to_id(&tracking).unwrap(), latest);
    }

    #[test]
    fn pinned_fetch_preserves_remote_prune_and_tag_overrides() {
        let (source, _destination, path) = shallow_clone();
        let repo = git2::Repository::open(&path).unwrap();
        let tip = repo.head().unwrap().target().unwrap();
        let stale = "refs/remotes/backup/stale";
        let local = "refs/tags/local-only";
        let upstream = "refs/tags/upstream-only";
        repo.reference(stale, tip, false, "stale tracking branch")
            .unwrap();
        repo.reference(local, tip, false, "local tag").unwrap();
        source
            .repo()
            .reference(upstream, tip, false, "upstream tag")
            .unwrap();

        let mut config = repo.config().unwrap();
        let url = config.get_string("remote.origin.url").unwrap();
        repo.remote("backup", &url).unwrap();
        config.set_bool("fetch.prune", true).unwrap();
        config.set_bool("fetch.pruneTags", true).unwrap();
        config.set_bool("remote.backup.prune", false).unwrap();
        config.set_bool("remote.backup.pruneTags", false).unwrap();
        config.set_str("remote.backup.tagOpt", "--no-tags").unwrap();

        let fetch = |depth| {
            let command = shallow_command(
                &path,
                depth,
                HistoryFetch {
                    remote: Some("backup".into()),
                    remote_url: Some(url.clone()),
                    ..Default::default()
                },
            )
            .unwrap();
            execute_shallow_command(
                command,
                None,
                &CancellationRegistry::default().guard(None),
                None,
            )
            .unwrap();
        };
        fetch(Some(1));
        assert_eq!(repo.refname_to_id(stale).unwrap(), tip);
        assert_eq!(repo.refname_to_id(local).unwrap(), tip);
        assert!(repo.find_reference(upstream).is_err());

        use std::io::Write;
        config.remove("remote.backup.prune").unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(repo.path().join("config"))
            .unwrap();
        writeln!(file, "\n[remote \"backup\"]\n\tprune").unwrap();
        drop(file); // Windows needs the writer closed before libgit2 replaces config.
        fetch(Some(1));
        assert!(repo.find_reference(stale).is_err());
        assert_eq!(repo.refname_to_id(local).unwrap(), tip);
        assert!(repo.find_reference(upstream).is_err());

        config.set_str("remote.backup.tagOpt", "--tags").unwrap();
        fetch(None);
        assert_eq!(repo.refname_to_id(upstream).unwrap(), tip);
        assert_eq!(repo.refname_to_id(local).unwrap(), tip);
    }

    #[test]
    fn transport_versions_gate_command_config_and_global_isolation() {
        for minor in [31, 32] {
            let old = format!("git version 2.{}.0", minor - 1);
            let current = format!("git version 2.{minor}.0.windows.1");
            assert!(check_transport_git(true, &old, minor, "Operation").is_err());
            assert!(check_transport_git(false, &current, minor, "Operation").is_err());
            check_transport_git(true, &current, minor, "Operation").unwrap();
        }
    }

    #[test]
    fn rejects_missing_non_boolean_transport_values() {
        use std::io::Write;
        let (_source, _destination, path) = shallow_clone();
        let repo = git2::Repository::open(&path).unwrap();
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(repo.path().join("config"))
            .unwrap();
        writeln!(file, "\n[remote \"origin\"]\n\tproxy").unwrap();
        let config = repo.config().unwrap();
        let entry = config.get_entry("remote.origin.proxy").unwrap();
        assert_eq!(
            history_config_value(&entry, "proxy")
                .unwrap_err()
                .to_string(),
            "Operation failed: Missing value for remote.origin.proxy"
        );
    }

    #[cfg(unix)]
    #[test]
    fn escalates_when_the_transport_ignores_termination() {
        for script in [
            "trap '' TERM; read line",
            "trap '' TERM; exec 2>&-; read line",
        ] {
            let mut blocked = create_command("/bin/sh");
            blocked
                .args(["-c", script])
                .stdin(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
            assert!(matches!(
                execute_shallow_command(
                    blocked,
                    None,
                    &CancellationRegistry::default().guard(None),
                    Some(deadline)
                ),
                Err(GitnadoError::OperationTimeout(_))
            ));
        }
    }

    #[test]
    fn timeout_leaves_an_unrelated_shallow_lock_alone() {
        let (_source, _destination, path) = shallow_clone();
        let lock = Path::new(&path).join(".git/shallow.lock");
        std::fs::write(&lock, b"other writer").unwrap();
        let mut blocked = create_command("git");
        blocked
            .args(["-C", &path, "hash-object", "--stdin"])
            .stdin(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(150);
        let error = execute_shallow_command(
            blocked,
            None,
            &CancellationRegistry::default().guard(None),
            Some(deadline),
        )
        .unwrap_err();
        let failure = history_fetch_failure(&path, error);
        assert!(matches!(failure, GitnadoError::OperationTimeout(_)));
        assert!(failure.to_string().contains("shallow.lock"));
        assert!(failure.to_string().contains("confirm the lock is stale"));
        assert_eq!(std::fs::read(&lock).unwrap(), b"other writer");
    }

    #[tokio::test]
    async fn cancelled_fetch_reports_a_remaining_lock_without_removing_it() {
        let (_source, _destination, path) = shallow_clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("git://{}/project", listener.local_addr().unwrap());
        let repo = git2::Repository::open(&path).unwrap();
        repo.remote("stalled", &url).unwrap();
        let lock = repo.commondir().join("shallow.lock");
        let app = history_app();
        let fetch = unshallow_repository_with_progress(
            app.handle().clone(),
            path.clone(),
            "interrupted".into(),
            Some("stalled".into()),
            Some(url),
            None,
            Some(10),
        );
        let cancel = async {
            let (stream, _) =
                tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            std::fs::write(&lock, b"unknown owner").unwrap();
            assert!(app.state::<CancellationRegistry>().cancel("interrupted"));
            stream
        };
        let (result, _) = tokio::join!(fetch, cancel);
        let failure = result.unwrap_err();
        assert!(matches!(failure, GitnadoError::OperationFailed(_)));
        let message = failure.to_string();
        assert!(message.contains("cancelled"));
        assert!(message.contains(&lock.display().to_string()));
        assert!(message.contains("all worktrees"));
        assert!(message.contains("confirm the lock is stale"));
        assert_eq!(std::fs::read(lock).unwrap(), b"unknown owner");
    }

    #[test]
    fn cancelled_before_spawn_does_not_start_git() {
        let registry = CancellationRegistry::default();
        let guard = registry.guard(Some("history".into()));
        assert!(registry.cancel("history"));
        let missing = create_command("/nonexistent/gitnado-git");
        assert!(matches!(
            execute_shallow_command(missing, None, &guard, None),
            Err(GitnadoError::OperationCancelled)
        ));
    }

    #[tokio::test]
    async fn cancellation_stops_a_stalled_fetch_and_releases_both_registries() {
        let (source, _destination, path) = shallow_clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("git://{}/project", listener.local_addr().unwrap());
        git2::Repository::open(&path)
            .unwrap()
            .remote("stalled", &url)
            .unwrap();
        let app = history_app();
        let registry = app.state::<CancellationRegistry>();
        let slots = app.state::<RemoteOpRegistry>();
        let fetch = unshallow_repository_with_progress(
            app.handle().clone(),
            path.clone(),
            "stalled-fetch".into(),
            Some("stalled".into()),
            Some(url),
            None,
            Some(10),
        );
        let cancel = async {
            let (stream, _) =
                tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
                    .await
                    .unwrap()
                    .unwrap();
            #[cfg(unix)]
            let mut stream = stream;
            #[cfg(unix)]
            {
                use tokio::io::AsyncWriteExt;
                // Advertise the tip and acknowledge the unshallow request, then
                // stall before the pack while Git holds its real shallow.lock.
                let oid = source.head_oid();
                let packet = |line: String| format!("{:04x}{line}", line.len() + 4);
                let tip = packet(format!("{oid} refs/heads/{}\0multi_ack_detailed side-band-64k shallow deepen-relative\n", source.current_branch()));
                let update = packet(format!("unshallow {oid}\n"));
                stream
                    .write_all(format!("{tip}0000{update}00000008NAK\n").as_bytes())
                    .await
                    .unwrap();
                let lock = Path::new(&path).join(".git/shallow.lock");
                tokio::time::timeout(std::time::Duration::from_secs(3), async {
                    while !lock.exists() {
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
            }
            assert_eq!(slots.running(Path::new(&path)), Some(RemoteOp::Fetch));
            assert!(matches!(
                deepen_repository(
                    app.handle().clone(),
                    path.clone(),
                    1,
                    None,
                    None,
                    None,
                    None
                )
                .await,
                Err(GitnadoError::RemoteOperationInFlight(_))
            ));
            assert!(registry.cancel("stalled-fetch"));
            stream
        };
        let (result, _) = tokio::join!(fetch, cancel);
        assert!(matches!(result, Err(GitnadoError::OperationCancelled)));
        assert!(registry.is_empty());
        assert_eq!(slots.running(Path::new(&path)), None);
        assert!(!Path::new(&path).join(".git/shallow.lock").exists());
        assert_eq!(
            git2::Repository::open(&path)
                .unwrap()
                .head()
                .unwrap()
                .target(),
            Some(source.head_oid())
        );
        assert_eq!(reachable_commits(&path), 1);
    }

    #[tokio::test]
    async fn refuses_remote_history_fetch_when_offline() {
        let (_source, _destination, path) = shallow_clone();
        let app = history_app();
        let repo = git2::Repository::open(&path).unwrap();
        repo.remote("other", "local/repo.git").unwrap();
        let mut config = repo.config().unwrap();
        config
            .set_multivar("remote.other.url", "^$", "/second")
            .unwrap();
        config
            .set_str("url.https://github.com/example/.insteadOf", "local/")
            .unwrap();
        let _policy = crate::services::security::test_support::offline();
        assert!(matches!(
            unshallow_repository(
                app.handle().clone(),
                path,
                Some("other".into()),
                Some("https://github.com/example/repo.git".into()),
                None,
                None
            )
            .await,
            Err(GitnadoError::NetworkBlocked(_))
        ));
    }

    #[test]
    fn history_commands_accept_progress_ids_over_ipc() {
        let (_source, _destination, path) = shallow_clone();
        let app = history_app();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let request = |command: &str, body: serde_json::Value| tauri::webview::InvokeRequest {
            cmd: command.into(),
            callback: tauri::ipc::CallbackFn(0),
            error: tauri::ipc::CallbackFn(1),
            url: if cfg!(any(windows, target_os = "android")) {
                "http://tauri.localhost"
            } else {
                "tauri://localhost"
            }
            .parse()
            .unwrap(),
            body: tauri::ipc::InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: tauri::test::INVOKE_KEY.to_string(),
        };
        let repo = git2::Repository::open(&path).unwrap();
        let mut config = repo.config().unwrap();
        let url = config.get_string("remote.origin.url").unwrap();
        config.set_str("remote.origin.url", "source-alias").unwrap();
        config
            .set_str(&format!("url.{url}.insteadOf"), "source-alias")
            .unwrap();
        config
            .set_multivar("remote.origin.url", "^$", "/missing/secondary")
            .unwrap();
        let target = tauri::test::get_ipc_response(
            &webview,
            request(
                "get_history_fetch_target",
                serde_json::json!({ "path": path }),
            ),
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(target["url"], url);
        assert_eq!(target["name"], "origin");
        assert!(tauri::test::get_ipc_response(
            &webview,
            request(
                "deepen_repository_with_progress",
                serde_json::json!({ "path": path, "depth": 1, "operationId": "deep", "remote": target["name"], "remoteUrl": target["url"] }),
            ),
        )
        .is_ok());
        assert_eq!(reachable_commits(&path), 2);
        assert!(tauri::test::get_ipc_response(
            &webview,
            request(
                "unshallow_repository_with_progress",
                serde_json::json!({ "path": path, "operationId": "full", "remote": target["name"], "remoteUrl": target["url"] }),
            ),
        )
        .is_ok());
        assert_eq!(reachable_commits(&path), 4);
        for command in [
            "get_history_fetch_target",
            "deepen_repository",
            "unshallow_repository",
            "deepen_repository_with_progress",
            "unshallow_repository_with_progress",
        ] {
            assert!(tauri::test::get_ipc_response(
                &webview,
                request(command, serde_json::json!({}))
            )
            .is_err());
        }
        for (command, body) in [
            ("deepen_repository", serde_json::json!({ "path": path })),
            (
                "deepen_repository_with_progress",
                serde_json::json!({ "path": path, "depth": 1 }),
            ),
            (
                "unshallow_repository_with_progress",
                serde_json::json!({ "path": path }),
            ),
        ] {
            assert!(tauri::test::get_ipc_response(&webview, request(command, body)).is_err());
        }
    }
}
