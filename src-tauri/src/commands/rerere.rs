//! Recorded conflict resolution inspection and management.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};
use tauri::command;

use crate::error::{GitnadoError, Result};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecordedResolution {
    id: String,
    resolved: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RerereState {
    common_dir: String,
    enabled: bool,
    auto_update: bool,
    paths: Vec<String>,
    resolutions: Vec<RecordedResolution>,
    diff: String,
}

static RERERE_CLAIMS: LazyLock<Mutex<HashSet<PathBuf>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

struct RerereClaim(PathBuf);

impl RerereClaim {
    fn acquire(repo: &git2::Repository) -> Result<Self> {
        let key = repo.commondir().canonicalize()?;
        let mut claims = RERERE_CLAIMS.lock().map_err(|_| {
            GitnadoError::OperationFailed("Recorded resolution lock is unavailable".into())
        })?;
        if !claims.insert(key.clone()) {
            return Err(GitnadoError::OperationFailed(
                "Another recorded resolution operation is running".into(),
            ));
        }
        Ok(Self(key))
    }
}

impl Drop for RerereClaim {
    fn drop(&mut self) {
        RERERE_CLAIMS
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .remove(&self.0);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RerereAction {
    Forget,
    Clear,
    Gc,
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn config_bool(config: &git2::Config, key: &str, default: bool) -> Result<bool> {
    match config.get_bool(key) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(default),
        Err(error) => Err(error.into()),
    }
}

fn active_paths(data: &[u8]) -> Result<Vec<String>> {
    let mut paths = Vec::new();
    for record in data
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        let separator = record
            .iter()
            .position(|byte| *byte == b'\t')
            .ok_or_else(|| {
                GitnadoError::OperationFailed("Invalid recorded resolution state".into())
            })?;
        let path = &record[separator + 1..];
        let path = std::str::from_utf8(path).map_err(|_| {
            GitnadoError::OperationFailed("A recorded conflict path is not UTF-8".into())
        })?;
        paths.push(path.to_owned());
    }
    Ok(paths)
}

fn resolution_id(name: &OsStr) -> Option<&str> {
    let id = name.to_str()?;
    ((id.len() == 40 || id.len() == 64) && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .then_some(id)
}

fn is_postimage(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        name == "postimage"
            || name.strip_prefix("postimage.").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
            })
    })
}

fn recorded_resolutions(cache: &Path) -> Result<Vec<RecordedResolution>> {
    let entries = match std::fs::read_dir(cache) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut resolutions = Vec::new();
    for entry in entries {
        let entry = entry?;
        let name = entry.file_name();
        let Some(id) = resolution_id(&name) else {
            continue;
        };
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let mut resolved = false;
        for variant in std::fs::read_dir(entry.path())? {
            let variant = variant?;
            let name = variant.file_name();
            if is_postimage(&name) && variant.file_type()?.is_file() {
                resolved = true;
                break;
            }
        }
        resolutions.push(RecordedResolution {
            id: id.into(),
            resolved,
        });
    }
    resolutions.sort_by(|left, right| left.id.cmp(&right.id));
    Ok(resolutions)
}

fn conflict_paths(repo: &git2::Repository, path: &str, auto_update: bool) -> Result<Vec<String>> {
    let mut paths =
        active_paths(&read_optional(&repo.path().join("MERGE_RR"))?.unwrap_or_default())?;
    // Git removes a reused resolution from MERGE_RR. Its conflict stages
    // remain in the index, or in resolve-undo after automatic staging.
    let mut command = crate::utils::create_command("git");
    command
        .current_dir(path)
        .args(["ls-files", "--full-name", "-z", "--unmerged"]);
    if auto_update && repo.state() != git2::RepositoryState::Clean {
        command.arg("--resolve-undo");
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(GitnadoError::OperationFailed(
            String::from_utf8_lossy(&output.stderr).into_owned(),
        ));
    }
    paths.extend(active_paths(&output.stdout)?);
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn git_rerere(path: &str, args: &[&str]) -> Result<String> {
    let output = crate::utils::create_command("git")
        .current_dir(path)
        .env("LC_ALL", "C")
        .args(["--no-pager", "--literal-pathspecs", "rerere"])
        .args(args)
        .output()?;
    // `rerere forget` can report "no remembered resolution" and exit zero.
    if !output.status.success() || output.stderr.starts_with(b"error:") {
        return Err(GitnadoError::OperationFailed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[command]
pub async fn get_rerere_state(path: String) -> Result<RerereState> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(&path)?;
        let claim = RerereClaim::acquire(&repo)?;
        let cache = repo.commondir().join("rr-cache");
        let config = repo.config()?;
        let enabled = config_bool(&config, "rerere.enabled", cache.is_dir())?;
        let auto_update = config_bool(&config, "rerere.autoupdate", false)?;
        let paths = conflict_paths(&repo, &path, auto_update)?;
        let resolutions = recorded_resolutions(&cache)?;
        let diff = if paths.is_empty() {
            String::new()
        } else {
            git_rerere(&path, &["diff"])?
        };
        Ok(RerereState {
            common_dir: claim.0.to_string_lossy().into_owned(),
            enabled,
            auto_update,
            paths,
            resolutions,
            diff,
        })
    })
    .await
}

#[command]
pub async fn set_rerere_setting(path: String, auto_update: bool, enabled: bool) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(path)?;
        let _claim = RerereClaim::acquire(&repo)?;
        let config = repo.config()?;
        let mut local = config.open_level(git2::ConfigLevel::Local)?;
        local.set_bool(
            if auto_update {
                "rerere.autoupdate"
            } else {
                "rerere.enabled"
            },
            enabled,
        )?;
        Ok(())
    })
    .await
}

#[command]
pub async fn run_rerere_action(
    path: String,
    action: RerereAction,
    file_path: Option<String>,
) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(&path)?;
        let _claim = RerereClaim::acquire(&repo)?;
        let args = match action {
            RerereAction::Forget => {
                let file = file_path
                    .as_deref()
                    .filter(|file| !file.is_empty() && !file.contains('\0'))
                    .ok_or_else(|| {
                        GitnadoError::OperationFailed("Select a conflict path to forget".into())
                    })?;
                let paths = conflict_paths(
                    &repo,
                    &path,
                    config_bool(&repo.config()?, "rerere.autoupdate", false)?,
                )?;
                if !paths.iter().any(|candidate| candidate == file) {
                    return Err(GitnadoError::OperationFailed(
                        "The selected conflict is no longer recorded".into(),
                    ));
                }
                vec!["forget", "--", file]
            }
            RerereAction::Clear => vec!["clear"],
            RerereAction::Gc => vec!["gc"],
        };
        git_rerere(&path, &args)?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    #[test]
    fn reports_a_poisoned_claim_and_releases_existing_claims() {
        const CHILD: &str = "GITNADO_TEST_RERERE_POISON";
        if std::env::var_os(CHILD).is_some() {
            let repo = TestRepo::with_initial_commit();
            let git_repo = repo.repo();
            let claim = RerereClaim::acquire(&git_repo).unwrap();
            let _ = std::thread::spawn(|| {
                let _guard = RERERE_CLAIMS.lock().unwrap();
                panic!("poison test lock");
            })
            .join();
            assert!(RerereClaim::acquire(&git_repo).is_err());
            drop(claim);
            assert!(RERERE_CLAIMS.lock().unwrap_err().into_inner().is_empty());
        } else {
            let result = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "commands::rerere::tests::reports_a_poisoned_claim_and_releases_existing_claims",
                ])
                .env(CHILD, "1")
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        }
    }

    #[test]
    fn manages_resolutions_over_ipc() {
        let repo = TestRepo::with_initial_commit();
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![
                get_rerere_state,
                set_rerere_setting,
                run_rerere_action
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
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
        let invoke = |command: &str, body: serde_json::Value| {
            tauri::test::get_ipc_response(&webview, request(command, body))
                .unwrap()
                .deserialize::<serde_json::Value>()
                .unwrap()
        };
        let path = repo.path_str();
        invoke(
            "set_rerere_setting",
            serde_json::json!({"path": path, "autoUpdate": false, "enabled": true}),
        );
        let state = invoke("get_rerere_state", serde_json::json!({"path": path}));
        assert_eq!(state["enabled"], true);
        assert!(state["commonDir"].as_str().is_some());
        invoke(
            "run_rerere_action",
            serde_json::json!({"path": path, "action": "gc", "filePath": null}),
        );
        for (command, body) in [
            ("get_rerere_state", serde_json::json!({})),
            ("set_rerere_setting", serde_json::json!({})),
            ("set_rerere_setting", serde_json::json!({"path": path})),
            (
                "set_rerere_setting",
                serde_json::json!({"path": path, "autoUpdate": false}),
            ),
            ("run_rerere_action", serde_json::json!({})),
            ("run_rerere_action", serde_json::json!({"path": path})),
            (
                "run_rerere_action",
                serde_json::json!({"path": path, "action": "invalid"}),
            ),
        ] {
            assert!(tauri::test::get_ipc_response(&webview, request(command, body)).is_err());
        }
    }

    #[test]
    fn parses_zero_delimited_paths_without_losing_tabs_or_newlines() {
        assert_eq!(
            active_paths(b"hash\tname\twith\nnewline\0hash2\tplain\0").unwrap(),
            vec!["name\twith\nnewline", "plain"],
        );
        assert!(active_paths(b"missing-separator\0").is_err());
        assert!(active_paths(b"hash\t\xff\0").is_err());
    }

    #[test]
    fn recognizes_numbered_resolution_variants() {
        let repo = TestRepo::with_initial_commit();
        let cache = repo.repo().commondir().join("rr-cache");
        let entry = cache.join("a".repeat(40));
        std::fs::create_dir_all(&entry).unwrap();
        std::fs::write(entry.join("postimage.1"), "resolution").unwrap();
        std::fs::create_dir(cache.join("not-a-hash")).unwrap();
        let entries = recorded_resolutions(&cache).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(entries[0].resolved);
    }

    #[test]
    fn ignores_invalid_cache_entries_and_postimage_names() {
        let repo = TestRepo::with_initial_commit();
        let cache = repo.repo().commondir().join("rr-cache");
        std::fs::create_dir(&cache).unwrap();
        std::fs::write(cache.join("b".repeat(40)), "").unwrap();
        std::fs::create_dir(cache.join("g".repeat(40))).unwrap();
        let entry = cache.join("c".repeat(64));
        std::fs::create_dir(&entry).unwrap();
        #[cfg(not(windows))]
        std::fs::write(entry.join("postimage."), "").unwrap();
        std::fs::write(entry.join("postimage.invalid"), "").unwrap();
        std::fs::create_dir(entry.join("postimage")).unwrap();
        let entries = recorded_resolutions(&cache).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, "c".repeat(64));
        assert!(!entries[0].resolved);
        std::fs::write(entry.join("postimage.2"), "resolved").unwrap();
        assert!(recorded_resolutions(&cache).unwrap()[0].resolved);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_non_utf8_resolution_names() {
        use std::os::unix::ffi::OsStringExt;

        let invalid = std::ffi::OsString::from_vec(vec![0xff]);
        assert!(resolution_id(&invalid).is_none());
        assert!(!is_postimage(&invalid));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn ignores_non_utf8_cache_names() {
        use std::os::unix::ffi::OsStringExt;

        let repo = TestRepo::with_initial_commit();
        let cache = repo.repo().commondir().join("rr-cache");
        let entry = cache.join("d".repeat(40));
        std::fs::create_dir_all(&entry).unwrap();
        let invalid = std::ffi::OsString::from_vec(vec![0xff]);
        std::fs::create_dir(cache.join(&invalid)).unwrap();
        std::fs::write(entry.join(&invalid), "").unwrap();
        let entries = recorded_resolutions(&cache).unwrap();
        assert_eq!(entries.len(), 1);
        assert!(!entries[0].resolved);
    }

    #[test]
    fn propagates_invalid_config_and_filesystem_errors() {
        let repo = TestRepo::with_initial_commit();
        let git = repo.repo();
        let mut config = git
            .config()
            .unwrap()
            .open_level(git2::ConfigLevel::Local)
            .unwrap();
        config.set_str("rerere.enabled", "not-a-boolean").unwrap();
        assert!(config_bool(&config, "rerere.enabled", false).is_err());
        assert!(read_optional(&repo.path).is_err());
        assert!(recorded_resolutions(&repo.path.join("missing"))
            .unwrap()
            .is_empty());
        assert!(recorded_resolutions(&repo.path.join("README.md")).is_err());
        assert!(git_rerere(&repo.path_str(), &["not-a-command"]).is_err());
        assert!(git_rerere(&repo.path.join("missing").to_string_lossy(), &["gc"]).is_err());
    }

    #[tokio::test]
    async fn serializes_commands_across_linked_worktrees() {
        let repo = TestRepo::with_initial_commit();
        let linked_path = repo.path.join("linked-worktree");
        let result = crate::utils::create_command("git")
            .current_dir(&repo.path)
            .args(["worktree", "add", "--detach"])
            .arg(&linked_path)
            .output()
            .unwrap();
        assert!(result.status.success());
        let original = repo.repo();
        let linked = git2::Repository::open(&linked_path).unwrap();
        let claim = RerereClaim::acquire(&original).unwrap();
        let path = linked_path.to_string_lossy().to_string();
        assert!(get_rerere_state(path.clone()).await.is_err());
        assert!(set_rerere_setting(path.clone(), false, true).await.is_err());
        assert!(run_rerere_action(path.clone(), RerereAction::Gc, None)
            .await
            .is_err());
        let other = TestRepo::with_initial_commit();
        let other_repo = other.repo();
        let other_claim = RerereClaim::acquire(&other_repo).unwrap();
        drop(other_claim);
        drop(claim);
        assert!(RerereClaim::acquire(&linked).is_ok());
        assert!(get_rerere_state(path).await.is_ok());
    }

    #[tokio::test]
    async fn config_and_maintenance_are_repository_local() {
        let repo = TestRepo::with_initial_commit();
        let path = repo.path_str();
        let state = get_rerere_state(path.clone()).await.unwrap();
        assert!(!state.enabled);
        assert!(!state.auto_update);
        assert!(state.paths.is_empty() && state.resolutions.is_empty() && state.diff.is_empty());
        set_rerere_setting(path.clone(), false, true).await.unwrap();
        set_rerere_setting(path.clone(), true, true).await.unwrap();
        let state = get_rerere_state(path.clone()).await.unwrap();
        assert!(state.enabled && state.auto_update);
        let config_lock = repo.repo().commondir().join("config.lock");
        std::fs::write(&config_lock, "").unwrap();
        assert!(set_rerere_setting(path.clone(), false, false)
            .await
            .is_err());
        std::fs::remove_file(config_lock).unwrap();
        assert!(run_rerere_action(path.clone(), RerereAction::Forget, None)
            .await
            .is_err());
        assert!(
            run_rerere_action(path.clone(), RerereAction::Forget, Some(String::new()))
                .await
                .is_err()
        );
        assert!(
            run_rerere_action(path.clone(), RerereAction::Forget, Some("bad\0path".into()))
                .await
                .is_err()
        );
        assert!(
            run_rerere_action(path.clone(), RerereAction::Forget, Some("unrelated".into()))
                .await
                .is_err()
        );
        let merge_rr = repo.repo().path().join("MERGE_RR");
        std::fs::write(&merge_rr, b"invalid-record\0").unwrap();
        assert!(
            run_rerere_action(path.clone(), RerereAction::Forget, Some("selected".into()))
                .await
                .is_err()
        );
        std::fs::write(&merge_rr, b"hash\tselected\0").unwrap();
        assert!(
            run_rerere_action(path.clone(), RerereAction::Forget, Some("unrelated".into()))
                .await
                .is_err()
        );
        assert!(
            run_rerere_action(path.clone(), RerereAction::Forget, Some("selected".into()))
                .await
                .is_err()
        );
        std::fs::remove_file(merge_rr).unwrap();
        run_rerere_action(path.clone(), RerereAction::Clear, None)
            .await
            .unwrap();
        run_rerere_action(path.clone(), RerereAction::Gc, None)
            .await
            .unwrap();
        set_rerere_setting(path.clone(), false, false)
            .await
            .unwrap();
        set_rerere_setting(path.clone(), true, false).await.unwrap();
        let state = get_rerere_state(path).await.unwrap();
        assert!(!state.enabled && !state.auto_update);
    }

    #[tokio::test]
    async fn discovers_real_conflict_preimages_and_recorded_resolutions() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("base", &[("conflict.txt", "base\n")]);
        let main = repo.current_branch();
        repo.create_branch("other");
        repo.create_commit("ours", &[("conflict.txt", "ours\n")]);
        repo.checkout_branch("other");
        repo.create_commit("theirs", &[("conflict.txt", "theirs\n")]);
        repo.checkout_branch(&main);
        let path = repo.path_str();
        set_rerere_setting(path.clone(), false, true).await.unwrap();
        let merge = crate::utils::create_command("git")
            .current_dir(&path)
            .args(["merge", "other"])
            .output()
            .unwrap();
        assert!(!merge.status.success());
        let state = get_rerere_state(path.clone()).await.unwrap();
        assert_eq!(state.paths, vec!["conflict.txt"]);
        assert_eq!(state.resolutions.len(), 1);
        assert!(!state.resolutions[0].resolved);
        assert!(state.diff.contains("conflict.txt"));
        repo.create_file("conflict.txt", "resolved\n");
        repo.stage_file("conflict.txt");
        git_rerere(&path, &[]).unwrap();
        let state = get_rerere_state(path.clone()).await.unwrap();
        assert!(state.paths.is_empty());
        assert!(state.resolutions[0].resolved);
        for auto_update in [false, true] {
            set_rerere_setting(path.clone(), true, auto_update)
                .await
                .unwrap();
            let git = |args: &[&str]| {
                crate::utils::create_command("git")
                    .current_dir(&path)
                    .args(args)
                    .output()
                    .unwrap()
            };
            assert!(git(&["merge", "--abort"]).status.success());
            assert!(!git(&["merge", "other"]).status.success());
            assert_eq!(
                std::fs::read_to_string(repo.path.join("conflict.txt")).unwrap(),
                "resolved\n"
            );
            assert!(std::fs::read(repo.repo().path().join("MERGE_RR"))
                .unwrap()
                .is_empty());
            assert_eq!(
                get_rerere_state(path.clone()).await.unwrap().paths,
                ["conflict.txt"]
            );
            let forget = || {
                run_rerere_action(
                    path.clone(),
                    RerereAction::Forget,
                    Some("conflict.txt".into()),
                )
            };
            forget().await.unwrap();
            assert!(!get_rerere_state(path.clone()).await.unwrap().resolutions[0].resolved);
            assert!(forget().await.is_err());
            repo.stage_file("conflict.txt");
            git_rerere(&path, &[]).unwrap();
        }
        assert!(conflict_paths(&repo.repo(), "missing", false).is_err());
        std::fs::write(repo.repo().path().join("index"), b"invalid index").unwrap();
        assert!(get_rerere_state(path).await.is_err());
    }
}
