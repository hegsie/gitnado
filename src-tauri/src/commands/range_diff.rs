//! Compare two iterations of a commit series.

use regex::Regex;
use serde::Serialize;
use std::sync::LazyLock;
use tauri::command;

use crate::error::{GitnadoError, Result};

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RangeDiffSide {
    position: u32,
    oid: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct RangeDiffEntry {
    old: Option<RangeDiffSide>,
    new: Option<RangeDiffSide>,
    change: String,
    subject: String,
    meta_diff: String,
}

static HEADER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^ *(\d+|-):\s+([0-9a-f]+|-+)\s+([=!<>])\s+(\d+|-):\s+([0-9a-f]+|-+)\s?(.*)$")
        .expect("valid range-diff header")
});

fn side(position: &str, oid: &str) -> Result<Option<RangeDiffSide>> {
    if position == "-" {
        return Ok(None);
    }
    let position = position
        .parse()
        .map_err(|_| GitnadoError::OperationFailed("Invalid range-diff position".into()))?;
    Ok(Some(RangeDiffSide {
        position,
        oid: oid.to_owned(),
    }))
}

fn parse_range_diff(output: &str) -> Result<Vec<RangeDiffEntry>> {
    let mut entries: Vec<RangeDiffEntry> = Vec::new();
    for line in output.lines() {
        if let Some(header) = HEADER.captures(line) {
            entries.push(RangeDiffEntry {
                old: side(&header[1], &header[2])?,
                new: side(&header[4], &header[5])?,
                change: header[3].to_owned(),
                subject: header[6].to_owned(),
                meta_diff: String::new(),
            });
        } else if let Some(entry) = entries.last_mut() {
            entry.meta_diff.push_str(line);
            entry.meta_diff.push('\n');
        } else {
            return Err(GitnadoError::OperationFailed(
                "Unexpected range-diff output".into(),
            ));
        }
    }
    Ok(entries)
}

#[command]
pub async fn compare_ranges(
    path: String,
    old_range: String,
    new_range: String,
) -> Result<Vec<RangeDiffEntry>> {
    crate::utils::blocking_git(move || {
        for range in [&old_range, &new_range] {
            crate::utils::reject_flag_like(range, "Commit range")?;
            if !range.contains("..") {
                return Err(GitnadoError::OperationFailed(
                    "Each commit range must contain '..'".into(),
                ));
            }
        }
        let output = crate::utils::create_command("git")
            .current_dir(path)
            .env("LC_ALL", "C")
            .args([
                "--no-pager",
                "range-diff",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                &old_range,
                &new_range,
            ])
            .output()?;
        if !output.status.success() {
            return Err(GitnadoError::OperationFailed(
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        parse_range_diff(&String::from_utf8_lossy(&output.stdout))
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    #[test]
    fn compares_ranges_over_ipc() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("second", &[("a.txt", "a")]);
        let app = tauri::test::mock_builder()
            .invoke_handler(tauri::generate_handler![compare_ranges])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", Default::default())
            .build()
            .unwrap();
        let response = tauri::test::get_ipc_response(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: "compare_ranges".into(),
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
                    "oldRange": "HEAD~1..HEAD",
                    "newRange": "HEAD~1..HEAD"
                })),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .unwrap()
        .deserialize::<serde_json::Value>()
        .unwrap();
        assert_eq!(response[0]["change"], "=");
        assert_eq!(response[0]["old"]["position"], 1);
        assert_eq!(response[0]["metaDiff"], "");
        assert!(tauri::test::get_ipc_response(
            &webview,
            tauri::webview::InvokeRequest {
                cmd: "compare_ranges".into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(any(windows, target_os = "android")) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::Json(serde_json::json!({ "path": repo.path_str() })),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.to_string(),
            },
        )
        .is_err());
    }

    #[test]
    fn parses_right_aligned_positions_in_long_series() {
        let entries = parse_range_diff(concat!(
            " 1:  abc !  1:  def updated\n",
            "    @@ patch @@\n",
            " -:  --- >  2:  fed added\n",
            "10:  cab <  -:  --- removed\n",
        ))
        .unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].old.as_ref().unwrap().position, 1);
        assert_eq!(entries[0].meta_diff, "    @@ patch @@\n");
        assert_eq!(entries[1].old, None);
        assert_eq!(entries[2].new, None);
    }

    #[test]
    fn parses_correspondence_and_meta_diffs() {
        let entries = parse_range_diff(
            "1:  abcdef1 = 1:  abcdef2 unchanged\n\
             2:  abcdef3 ! 2:  abcdef4 changed\n\
             @@ -1 +1 @@\n\
             -old\n\
             +new\n\
             3:  abcdef5 < -:  ------- removed\n\
             -:  ------- > 3:  abcdef6 added\n",
        )
        .unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].change, "=");
        assert_eq!(entries[1].meta_diff, "@@ -1 +1 @@\n-old\n+new\n");
        assert_eq!(entries[2].new, None);
        assert_eq!(entries[3].old, None);
        assert_eq!(entries[3].subject, "added");
        assert!(parse_range_diff("").unwrap().is_empty());
        assert!(parse_range_diff("unexpected\n").is_err());
        assert!(side("99999999999999999999", "abc").is_err());
        assert!(parse_range_diff("99999999999999999999: abc = 1: def title\n").is_err());
        assert!(parse_range_diff("1: abc = 99999999999999999999: def title\n").is_err());
    }

    #[tokio::test]
    async fn runs_git_and_rejects_bad_ranges() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("second", &[("a.txt", "a")]);
        let path = repo.path.to_string_lossy().to_string();
        let entries = compare_ranges(path.clone(), "HEAD~1..HEAD".into(), "HEAD~1..HEAD".into())
            .await
            .unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].change, "=");
        assert!(
            compare_ranges(path.clone(), "--help".into(), "HEAD~1..HEAD".into())
                .await
                .is_err()
        );
        assert!(
            compare_ranges(path.clone(), "HEAD".into(), "HEAD~1..HEAD".into())
                .await
                .is_err()
        );
        assert!(
            compare_ranges(path, "missing..HEAD".into(), "HEAD~1..HEAD".into())
                .await
                .is_err()
        );
        assert!(
            compare_ranges("\0".into(), "HEAD~1..HEAD".into(), "HEAD~1..HEAD".into())
                .await
                .is_err()
        );
    }
}
