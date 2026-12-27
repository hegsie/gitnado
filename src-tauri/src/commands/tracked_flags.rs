use std::path::Path;

use serde::{Deserialize, Serialize};
use tauri::command;

use crate::error::{GitnadoError, Result};

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct TrackedFileFlags {
    path: String,
    skip_worktree: bool,
    assume_unchanged: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackedFlag {
    SkipWorktree,
    AssumeUnchanged,
}

fn parse_flags(output: &[u8]) -> Result<Vec<TrackedFileFlags>> {
    let mut files = Vec::new();
    for record in output
        .split(|byte| *byte == 0)
        .filter(|record| !record.is_empty())
    {
        if record.len() < 3 || record[1] != b' ' {
            return Err(GitnadoError::OperationFailed(
                "Invalid git ls-files output".into(),
            ));
        }
        let tag = record[0];
        let skip_worktree = tag.eq_ignore_ascii_case(&b'S');
        let assume_unchanged = tag.is_ascii_lowercase();
        if skip_worktree || assume_unchanged {
            let path = std::str::from_utf8(&record[2..]).map_err(|_| {
                GitnadoError::OperationFailed("A tracked path is not valid UTF-8".into())
            })?;
            files.push(TrackedFileFlags {
                path: path.into(),
                skip_worktree,
                assume_unchanged,
            });
        }
    }
    Ok(files)
}

fn git_index(repo: &git2::Repository, args: &[&str]) -> Result<Vec<u8>> {
    let root = repo.workdir().ok_or_else(|| {
        GitnadoError::OperationFailed("The repository has no working tree".into())
    })?;
    let output = crate::utils::create_command("git")
        .current_dir(root)
        .args(args)
        .output()?;
    if !output.status.success() {
        return Err(GitnadoError::OperationFailed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    Ok(output.stdout)
}

#[command]
pub async fn list_tracked_flags(path: String) -> Result<Vec<TrackedFileFlags>> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(path)?;
        parse_flags(&git_index(&repo, &["ls-files", "-v", "-z", "--full-name"])?)
    })
    .await
}

#[command]
pub async fn set_tracked_flag(
    path: String,
    file_path: String,
    flag: TrackedFlag,
    enabled: bool,
) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(path)?;
        if file_path.is_empty()
            || file_path.contains('\0')
            || repo.index()?.get_path(Path::new(&file_path), 0).is_none()
        {
            return Err(GitnadoError::OperationFailed(
                "Select a tracked file".into(),
            ));
        }
        let option = match (flag, enabled) {
            (TrackedFlag::SkipWorktree, true) => "--skip-worktree",
            (TrackedFlag::SkipWorktree, false) => "--no-skip-worktree",
            (TrackedFlag::AssumeUnchanged, true) => "--assume-unchanged",
            (TrackedFlag::AssumeUnchanged, false) => "--no-assume-unchanged",
        };
        git_index(&repo, &["update-index", option, "--", &file_path])?;
        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    #[test]
    fn parses_both_flags_and_unusual_paths() {
        assert_eq!(
            parse_flags(b"H normal\0S name with space\0h line\nbreak\0s both\0").unwrap(),
            vec![
                TrackedFileFlags {
                    path: "name with space".into(),
                    skip_worktree: true,
                    assume_unchanged: false
                },
                TrackedFileFlags {
                    path: "line\nbreak".into(),
                    skip_worktree: false,
                    assume_unchanged: true
                },
                TrackedFileFlags {
                    path: "both".into(),
                    skip_worktree: true,
                    assume_unchanged: true
                },
            ]
        );
        assert!(parse_flags(b"X\0").is_err());
        assert!(parse_flags(b"bad\0").is_err());
        assert!(parse_flags(b"S \xff\0").is_err());
    }

    #[tokio::test]
    async fn toggles_flags_independently_on_exact_tracked_paths() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("files", &[("-file name", "a"), ("other", "b")]);
        let path = repo.path_str();
        assert!(list_tracked_flags(path.clone()).await.unwrap().is_empty());
        set_tracked_flag(
            path.clone(),
            "-file name".into(),
            TrackedFlag::SkipWorktree,
            true,
        )
        .await
        .unwrap();
        set_tracked_flag(
            path.clone(),
            "-file name".into(),
            TrackedFlag::AssumeUnchanged,
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            list_tracked_flags(path.clone()).await.unwrap(),
            vec![TrackedFileFlags {
                path: "-file name".into(),
                skip_worktree: true,
                assume_unchanged: true
            }]
        );
        set_tracked_flag(
            path.clone(),
            "-file name".into(),
            TrackedFlag::SkipWorktree,
            false,
        )
        .await
        .unwrap();
        assert_eq!(
            list_tracked_flags(path.clone()).await.unwrap(),
            vec![TrackedFileFlags {
                path: "-file name".into(),
                skip_worktree: false,
                assume_unchanged: true
            }]
        );
        set_tracked_flag(
            path.clone(),
            "-file name".into(),
            TrackedFlag::AssumeUnchanged,
            false,
        )
        .await
        .unwrap();
        assert!(list_tracked_flags(path.clone()).await.unwrap().is_empty());
        for invalid in ["", "other\0x", "../other", "missing", "*"] {
            assert!(set_tracked_flag(
                path.clone(),
                invalid.into(),
                TrackedFlag::SkipWorktree,
                true
            )
            .await
            .is_err());
        }
        assert!(git_index(&repo.repo(), &["not-a-git-command"]).is_err());
        assert!(git_index(&repo.repo(), &["\0"]).is_err());
        assert!(
            list_tracked_flags(repo.path.join("missing").to_string_lossy().into())
                .await
                .is_err()
        );
    }

    #[test]
    fn refuses_a_bare_repository() {
        let directory = tempfile::tempdir().unwrap();
        let repo = git2::Repository::init_bare(directory.path()).unwrap();
        assert!(git_index(&repo, &["ls-files"]).is_err());
    }

    #[tokio::test]
    async fn reports_repository_and_index_failures() {
        let directory = tempfile::tempdir().unwrap();
        let bare = git2::Repository::init_bare(directory.path()).unwrap();
        let bare_path = directory.path().to_string_lossy().into_owned();
        assert!(list_tracked_flags(bare_path.clone()).await.is_err());
        assert!(
            set_tracked_flag(bare_path, "file".into(), TrackedFlag::SkipWorktree, true)
                .await
                .is_err()
        );
        drop(bare);

        let repo = TestRepo::with_initial_commit();
        repo.create_commit("file", &[("file", "content")]);
        let missing = repo.path.join("missing").to_string_lossy().into_owned();
        assert!(
            set_tracked_flag(missing, "file".into(), TrackedFlag::SkipWorktree, true)
                .await
                .is_err()
        );
        std::fs::write(repo.repo().path().join("index.lock"), "").unwrap();
        assert!(set_tracked_flag(
            repo.path_str(),
            "file".into(),
            TrackedFlag::SkipWorktree,
            true
        )
        .await
        .is_err());
        let corrupt = TestRepo::with_initial_commit();
        std::fs::write(corrupt.repo().path().join("index"), b"invalid index").unwrap();
        assert!(set_tracked_flag(
            corrupt.path_str(),
            "file".into(),
            TrackedFlag::SkipWorktree,
            true
        )
        .await
        .is_err());
    }

    #[test]
    fn manages_tracked_flags_over_ipc() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("file", &[("config.env", "value")]);
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![
                list_tracked_flags,
                set_tracked_flag
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let window = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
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
            tauri::test::get_ipc_response(&window, request(command, body))
                .unwrap()
                .deserialize::<serde_json::Value>()
                .unwrap()
        };
        let path = repo.path_str();
        invoke(
            "set_tracked_flag",
            serde_json::json!({"path": path, "filePath": "config.env", "flag": "skipWorktree", "enabled": true}),
        );
        let flags = invoke("list_tracked_flags", serde_json::json!({"path": path}));
        assert_eq!(flags[0]["path"], "config.env");
        assert_eq!(flags[0]["skipWorktree"], true);
        assert_eq!(flags[0]["assumeUnchanged"], false);
        for (command, body) in [
            ("list_tracked_flags", serde_json::json!({})),
            ("set_tracked_flag", serde_json::json!({})),
            ("set_tracked_flag", serde_json::json!({"path": path})),
            (
                "set_tracked_flag",
                serde_json::json!({"path": path, "filePath": "config.env"}),
            ),
            (
                "set_tracked_flag",
                serde_json::json!({"path": path, "filePath": "config.env", "flag": "skipWorktree"}),
            ),
            (
                "set_tracked_flag",
                serde_json::json!({"path": path, "filePath": "config.env", "flag": "unknown", "enabled": true}),
            ),
        ] {
            assert!(tauri::test::get_ipc_response(&window, request(command, body)).is_err());
        }
    }
}
