//! Commit history of a line range or function.

use regex::Regex;
use serde::{Deserialize, Serialize};
use std::sync::LazyLock;
use tauri::command;

use crate::error::{GitnadoError, Result};

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct LineHistoryEntry {
    oid: String,
    author: String,
    date: String,
    subject: String,
    patch: String,
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LineSource {
    Commit,
    Index,
    Worktree,
}

static HUNK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@").expect("valid diff hunk header")
});

fn map_range_to_head(diff: &str, start: u32, end: u32) -> Result<(u32, u32)> {
    let mut offset = 0i64;
    for line in diff.lines() {
        let Some(hunk) = HUNK.captures(line) else {
            continue;
        };
        let number = |index: usize| -> Result<i64> {
            hunk[index]
                .parse()
                .map_err(|_| GitnadoError::OperationFailed("Invalid diff hunk".into()))
        };
        let old_count = hunk.get(2).map_or(Ok(1), |_| number(2))?;
        let new_start = number(3)?;
        let new_count = hunk.get(4).map_or(Ok(1), |_| number(4))?;
        let overlaps_changed_lines = new_count > 0
            && i64::from(start) < new_start + new_count
            && i64::from(end) >= new_start;
        let crosses_deletion =
            new_count == 0 && i64::from(start) <= new_start && i64::from(end) > new_start;
        if overlaps_changed_lines || crosses_deletion {
            return Err(GitnadoError::OperationFailed(
                "The selected range includes uncommitted changes with no exact committed history"
                    .into(),
            ));
        }
        // A zero-length hunk names the unchanged line before the deletion.
        if i64::from(start) > new_start + new_count.max(1) - 1 {
            offset += old_count - new_count;
        }
    }
    let map = |line: u32| -> Result<u32> {
        (i64::from(line) + offset)
            .try_into()
            .map_err(|_| GitnadoError::OperationFailed("Invalid mapped line".into()))
    };
    Ok((map(start)?, map(end)?))
}

fn map_worktree_range(
    path: &str,
    file_path: &str,
    head_file_path: &str,
    source: LineSource,
    start: u32,
    end: u32,
) -> Result<(u32, u32)> {
    let mut command = crate::utils::create_command("git");
    command.current_dir(path).env("LC_ALL", "C").args([
        "--no-pager",
        "--literal-pathspecs",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--unified=0",
    ]);
    // Compare just these two blobs, even when another file occupies the old path.
    command.arg(format!("HEAD:{head_file_path}"));
    if matches!(source, LineSource::Index) {
        command.arg(format!(":0:{file_path}"));
    } else {
        command.args(["--", file_path]);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(GitnadoError::OperationFailed(
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ));
    }
    map_range_to_head(&String::from_utf8_lossy(&output.stdout), start, end)
}

fn head_path(repo: &git2::Repository, file_path: &str) -> Result<String> {
    let tree = repo.head()?.peel_to_tree()?;
    let path = std::path::Path::new(file_path);
    if tree.get_path(path).is_ok() {
        return Ok(file_path.to_owned());
    }
    let mut diff = repo.diff_tree_to_index(Some(&tree), Some(&repo.index()?), None)?;
    diff.find_similar(Some(
        git2::DiffFindOptions::new()
            .renames(true)
            .renames_from_rewrites(true),
    ))?;
    for delta in diff.deltas() {
        if delta.status() == git2::Delta::Renamed && delta.new_file().path() == Some(path) {
            if let Some(old_path) = delta.old_file().path().and_then(|path| path.to_str()) {
                return Ok(old_path.to_owned());
            }
        }
    }
    Err(GitnadoError::OperationFailed(
        "The selected file has no committed history at HEAD".into(),
    ))
}

fn function_range(pattern: &str) -> String {
    // Git splits -L at the first unescaped colon, before compiling the regex.
    let mut range = String::from(":");
    let mut escaped = false;
    for ch in pattern.chars() {
        if ch == ':' && !escaped {
            range.push('\\');
        }
        range.push(ch);
        escaped = ch == '\\' && !escaped;
    }
    range
}

fn parse_line_history(output: &str) -> Result<Vec<LineHistoryEntry>> {
    if output.is_empty() {
        return Ok(Vec::new());
    }
    let mut fields = output.split('\0');
    if fields.next() != Some("") {
        return Err(GitnadoError::OperationFailed(
            "Unexpected line-history output".into(),
        ));
    }
    let mut entries = Vec::new();
    while let Some(oid) = fields.next() {
        let invalid = || GitnadoError::OperationFailed("Incomplete line-history output".into());
        entries.push(LineHistoryEntry {
            oid: oid.to_owned(),
            author: fields.next().ok_or_else(invalid)?.to_owned(),
            date: fields.next().ok_or_else(invalid)?.to_owned(),
            subject: fields.next().ok_or_else(invalid)?.to_owned(),
            patch: fields
                .next()
                .ok_or_else(invalid)?
                .trim_matches('\n')
                .to_owned(),
        });
    }
    Ok(entries)
}

#[command]
pub async fn get_line_history(
    path: String,
    file_path: String,
    start_line: Option<u32>,
    end_line: Option<u32>,
    function: Option<String>,
    revision: Option<String>,
    source: Option<LineSource>,
) -> Result<Vec<LineHistoryEntry>> {
    crate::utils::blocking_git(move || {
        if file_path.is_empty() || file_path.contains('\0') {
            return Err(GitnadoError::OperationFailed("Invalid file path".into()));
        }
        let source = source.unwrap_or(LineSource::Commit);
        if !matches!(source, LineSource::Commit) && revision.is_some() {
            return Err(GitnadoError::OperationFailed(
                "Uncommitted line positions can only be mapped to HEAD".into(),
            ));
        }
        let history_path = if matches!(source, LineSource::Commit) {
            file_path.clone()
        } else {
            let repo = git2::Repository::open(&path)?;
            if repo
                .index()?
                .get_path(std::path::Path::new(&file_path), 0)
                .is_none()
            {
                return Err(GitnadoError::OperationFailed(
                    "The selected file is not tracked in the index".into(),
                ));
            }
            head_path(&repo, &file_path)?
        };
        let range = match (start_line, end_line, function) {
            (Some(start), Some(end), None) if start > 0 && end >= start => {
                let (start, end) = match source {
                    LineSource::Commit => (start, end),
                    LineSource::Index | LineSource::Worktree => {
                        map_worktree_range(&path, &file_path, &history_path, source, start, end)?
                    }
                };
                format!("{start},{end}")
            }
            (None, None, Some(function))
                if !function.trim().is_empty() && !function.contains(['\n', '\r', '\0']) =>
            {
                function_range(&function)
            }
            _ => {
                return Err(GitnadoError::OperationFailed(
                    "Specify a valid line range or function".into(),
                ));
            }
        };
        let revision = revision.unwrap_or_else(|| "HEAD".into());
        crate::utils::reject_flag_like(&revision, "Revision")?;
        let output = crate::utils::create_command("git")
            .current_dir(path)
            .env("LC_ALL", "C")
            .args([
                "--no-pager",
                "log",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--format=%x00%H%x00%an%x00%aI%x00%s%x00",
                "-L",
                &format!("{range}:{history_path}"),
                &revision,
                "--",
            ])
            .output()?;
        if !output.status.success() {
            return Err(GitnadoError::OperationFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        parse_line_history(&String::from_utf8_lossy(&output.stdout))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    #[test]
    fn queries_line_history_over_ipc() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("original", &[("code.c", "first\nsecond\n")]);
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![get_line_history])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let response = tauri::test::get_ipc_response(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: "get_line_history".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(any(windows, target_os = "android")) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::Json(serde_json::json!({
                    "path": repo.path_str(),
                    "filePath": "code.c",
                    "startLine": 2,
                    "endLine": 2,
                    "function": null,
                    "revision": null,
                    "source": "worktree"
                })),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(response[0]["subject"], "original");
        assert!(response[0]["patch"].as_str().unwrap().contains("+second"));
    }

    #[test]
    fn parses_commit_fields_and_patches() {
        let output = "\0abc\0Ada\x002000-01-01\0first\0\n@@ -1 +1 @@\n-old\n+new\n\0def\0Ben\x002000-01-02\0second\0\n@@ -1 +1 @@\n";
        let entries = parse_line_history(output).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].oid, "abc");
        assert!(entries[0].patch.contains("-old\n+new"));
        assert_eq!(entries[1].subject, "second");
        assert!(parse_line_history("").unwrap().is_empty());
        assert!(parse_line_history("not framed").is_err());
        assert!(parse_line_history("\0incomplete\0author").is_err());
        assert!(parse_line_history("\0abc\0Ada\0date\0subject").is_err());
    }

    #[tokio::test]
    async fn follows_real_line_and_function_history() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "first function",
            &[("code.c", "int hello(void) {\n  return 1;\n}\n")],
        );
        repo.create_commit(
            "second function",
            &[("code.c", "int hello(void) {\n  return 2;\n}\n")],
        );
        let path = repo.path_str();
        let lines = get_line_history(
            path.clone(),
            "code.c".into(),
            Some(2),
            Some(2),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].subject, "second function");
        assert!(lines[0].patch.contains("+  return 2;"));
        let function = get_line_history(
            path.clone(),
            "code.c".into(),
            None,
            None,
            Some("hello".into()),
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(function.len(), 2);
        assert!(get_line_history(
            path.clone(),
            "code.c".into(),
            Some(0),
            Some(1),
            None,
            None,
            None
        )
        .await
        .is_err());
        assert!(get_line_history(
            path.clone(),
            "code.c".into(),
            Some(1),
            Some(1),
            None,
            Some("--help".into()),
            None,
        )
        .await
        .is_err());
        assert!(
            get_line_history(path, "missing".into(), Some(1), Some(1), None, None, None)
                .await
                .is_err()
        );
    }

    #[test]
    fn keeps_the_line_before_a_deletion_at_its_original_position() {
        let deletion = "@@ -4,2 +3,0 @@\n-old\n-old\n";
        assert_eq!(map_range_to_head(deletion, 3, 3).unwrap(), (3, 3));
        assert_eq!(map_range_to_head(deletion, 2, 3).unwrap(), (2, 3));
        assert_eq!(map_range_to_head(deletion, 4, 5).unwrap(), (6, 7));
        assert!(map_range_to_head(deletion, 3, 4).is_err());
    }

    #[tokio::test]
    async fn follows_qualified_function_patterns() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "method",
            &[("code.cpp", "int Widget::size() {\n  return 1;\n}\n")],
        );
        for pattern in ["Widget::size", r"Widget\:\:size"] {
            let entries = get_line_history(
                repo.path_str(),
                "code.cpp".into(),
                None,
                None,
                Some(pattern.into()),
                None,
                None,
            )
            .await
            .unwrap();
            assert_eq!(entries[0].subject, "method");
        }
        assert_eq!(function_range(r"foo\\:bar"), r":foo\\\:bar");
    }

    #[test]
    fn maps_unmodified_lines_around_insertions_and_deletions() {
        let insertion = "@@ -1,0 +2,2 @@\n+new\n+new\n";
        assert_eq!(map_range_to_head(insertion, 1, 1).unwrap(), (1, 1));
        assert_eq!(map_range_to_head(insertion, 4, 5).unwrap(), (2, 3));
        assert!(map_range_to_head(insertion, 2, 2).is_err());
        assert!(map_range_to_head(insertion, 1, 4).is_err());
        let deletion = "@@ -2,2 +1,0 @@\n-old\n-old\n";
        assert_eq!(map_range_to_head(deletion, 2, 2).unwrap(), (4, 4));
        assert!(map_range_to_head(deletion, 1, 2).is_err());
        assert!(map_range_to_head("@@ -1,99999999999999999999999 +1,0 @@", 1, 1).is_err());
        assert!(map_range_to_head("@@ -1,4294967295 +0,0 @@", 2, 2).is_err());
        assert_eq!(
            map_range_to_head("@@ -2 +2 @@\n-old\n+new\n", 1, 1).unwrap(),
            (1, 1)
        );
    }

    #[tokio::test]
    async fn rejects_invalid_requests_and_unborn_head() {
        let repo = TestRepo::new();
        let missing = repo.path.join("missing");
        let missing = missing.to_string_lossy().to_string();
        assert!(map_worktree_range(&missing, "file", "file", LineSource::Index, 1, 1).is_err());
        assert!(
            get_line_history(missing, "file".into(), Some(1), Some(1), None, None, None)
                .await
                .is_err()
        );
        repo.create_file("new.txt", "new\n");
        repo.stage_file("new.txt");
        let path = repo.path_str();
        assert!(map_worktree_range(&path, "new.txt", "new.txt", LineSource::Index, 1, 1).is_err());
        for file in ["", "invalid\0file"] {
            assert!(get_line_history(
                path.clone(),
                file.into(),
                Some(1),
                Some(1),
                None,
                None,
                None
            )
            .await
            .is_err());
        }
        assert!(get_line_history(
            path.clone(),
            "new.txt".into(),
            Some(2),
            Some(1),
            None,
            None,
            None
        )
        .await
        .is_err());
        for function in [" ", "bad\nname"] {
            assert!(get_line_history(
                path.clone(),
                "new.txt".into(),
                None,
                None,
                Some(function.into()),
                None,
                None
            )
            .await
            .is_err());
        }
        assert!(get_line_history(
            path.clone(),
            "new.txt".into(),
            Some(1),
            Some(1),
            None,
            Some("HEAD".into()),
            Some(LineSource::Index)
        )
        .await
        .is_err());
        assert!(get_line_history(
            path,
            "new.txt".into(),
            Some(1),
            Some(1),
            None,
            None,
            Some(LineSource::Index)
        )
        .await
        .is_err());
        std::fs::write(repo.path.join(".git/index"), b"invalid index").unwrap();
        assert!(get_line_history(
            repo.path_str(),
            "new.txt".into(),
            Some(1),
            Some(1),
            None,
            None,
            Some(LineSource::Index),
        )
        .await
        .is_err());
    }

    #[tokio::test]
    async fn maps_index_and_worktree_positions_before_querying_history() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("original", &[("code.c", "first\nsecond\nthird\n")]);
        repo.create_file("code.c", "new\nfirst\nsecond\nthird\n");
        let path = repo.path_str();
        let result = get_line_history(
            path.clone(),
            "code.c".into(),
            Some(3),
            Some(3),
            None,
            None,
            Some(LineSource::Worktree),
        )
        .await
        .unwrap();
        assert_eq!(result[0].subject, "original");
        assert!(result[0].patch.contains("+second"));
        assert!(get_line_history(
            path.clone(),
            "code.c".into(),
            Some(1),
            Some(1),
            None,
            None,
            Some(LineSource::Worktree)
        )
        .await
        .is_err());
        let opened = git2::Repository::open(&repo.path).unwrap();
        let mut index = opened.index().unwrap();
        index.add_path(std::path::Path::new("code.c")).unwrap();
        index.write().unwrap();
        let result = get_line_history(
            path.clone(),
            "code.c".into(),
            Some(3),
            Some(3),
            None,
            None,
            Some(LineSource::Index),
        )
        .await
        .unwrap();
        assert_eq!(result[0].subject, "original");
        index.remove_path(std::path::Path::new("code.c")).unwrap();
        index.write().unwrap();
        let error = get_line_history(
            path,
            "code.c".into(),
            Some(1),
            Some(1),
            None,
            None,
            Some(LineSource::Worktree),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("not tracked in the index"));
    }

    #[tokio::test]
    async fn follows_staged_renames_before_querying_history() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("original", &[("old name.c", "first\nsecond\nthird\n")]);
        std::fs::rename(repo.path.join("old name.c"), repo.path.join("new name.c")).unwrap();
        let opened = git2::Repository::open(&repo.path).unwrap();
        let mut index = opened.index().unwrap();
        index
            .remove_path(std::path::Path::new("old name.c"))
            .unwrap();
        index.add_path(std::path::Path::new("new name.c")).unwrap();
        index.write().unwrap();
        for source in [LineSource::Index, LineSource::Worktree] {
            let result = get_line_history(
                repo.path_str(),
                "new name.c".into(),
                Some(2),
                Some(2),
                None,
                None,
                Some(source),
            )
            .await
            .unwrap();
            assert_eq!(result[0].subject, "original");
            assert!(result[0].patch.contains("+second"));
        }
        repo.create_file("unrelated.c", "unrelated\n");
        repo.stage_file("unrelated.c");
        assert!(get_line_history(
            repo.path_str(),
            "unrelated.c".into(),
            Some(1),
            Some(1),
            None,
            None,
            Some(LineSource::Index),
        )
        .await
        .is_err());
        repo.create_file("new name.c", "new\nfirst\nsecond\nthird\n");
        let result = get_line_history(
            repo.path_str(),
            "new name.c".into(),
            Some(3),
            Some(3),
            None,
            None,
            Some(LineSource::Worktree),
        )
        .await
        .unwrap();
        assert!(result[0].patch.contains("+second"));
    }

    #[tokio::test]
    async fn follows_renames_when_the_old_path_is_reused() {
        let repo = TestRepo::with_initial_commit();
        let original = "first\nsecond\nthird\n";
        repo.create_commit("original", &[("old.c", original)]);
        repo.create_file("new.c", original);
        repo.stage_file("new.c");
        repo.create_file("old.c", "unrelated replacement\n");
        repo.stage_file("old.c");
        repo.create_file("new.c", &format!("inserted\n{original}"));
        for (source, line) in [(LineSource::Index, 2), (LineSource::Worktree, 3)] {
            let entries = get_line_history(
                repo.path_str(),
                "new.c".into(),
                Some(line),
                Some(line),
                None,
                None,
                Some(source),
            )
            .await
            .unwrap();
            assert!(entries[0].patch.contains("+second"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn refuses_renamed_paths_that_cannot_be_represented() {
        use std::os::unix::ffi::OsStrExt;
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("base file", &[("base.txt", "text\n")]);
        let old_path = std::path::Path::new(std::ffi::OsStr::from_bytes(b"old-\xff"));
        let opened = git2::Repository::open(&repo.path).unwrap();
        let mut index = opened.index().unwrap();
        let mut entry = index.get_path(std::path::Path::new("base.txt"), 0).unwrap();
        entry.path = b"old-\xff".to_vec();
        index.remove_path(std::path::Path::new("base.txt")).unwrap();
        index.add(&entry).unwrap();
        index.write().unwrap();
        let tree_oid = index.write_tree().unwrap();
        let tree = opened.find_tree(tree_oid).unwrap();
        let signature = opened.signature().unwrap();
        let parent = opened.head().unwrap().peel_to_commit().unwrap();
        opened
            .commit(
                Some("HEAD"),
                &signature,
                &signature,
                "non-utf8",
                &tree,
                &[&parent],
            )
            .unwrap();
        index.remove_path(old_path).unwrap();
        entry.path = b"new.txt".to_vec();
        index.add(&entry).unwrap();
        index.write().unwrap();
        assert!(head_path(&opened, "new.txt").is_err());
    }
}
