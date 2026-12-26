//! Local history evidence, independent of the revwalk and full commit diffs.

use crate::error::{GitnadoError, Result};
use git2::{Diff, DiffFlags, DiffOptions, ObjectType, Oid, Repository};
use serde::Serialize;
use tauri::command;

const MAX_COMMITS: usize = 100;
const MAX_PATHS: usize = 128;
const MAX_PATCH_FILES: usize = 32;
const MAX_PATCH_BYTES: usize = 1024 * 1024;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryInsight {
    oid: String,
    paths: Vec<String>,
    truncated: bool,
    patch_id: Option<String>,
}

/// Missing commits, trees or first parents leave a gap, not an empty change.
#[command]
pub async fn get_history_insights(
    path: String,
    commit_oids: Vec<String>,
    patch_ids: bool,
) -> Result<Vec<HistoryInsight>> {
    if commit_oids.len() > MAX_COMMITS {
        return Err(GitnadoError::OperationFailed(format!(
            "History insights accept at most {MAX_COMMITS} commits per batch"
        )));
    }
    crate::utils::blocking_git(move || {
        let repo = Repository::open(path)?;
        let expected_len = crate::utils::full_oid_hex_len(&repo);
        Ok(commit_oids
            .iter()
            .filter(|oid| oid.len() == expected_len)
            .filter_map(|oid| crate::utils::parse_oid(&repo, oid).ok())
            .filter_map(|oid| insight(&repo, oid, patch_ids))
            .collect())
    })
    .await
}

fn insight(repo: &Repository, oid: Oid, patch_ids: bool) -> Option<HistoryInsight> {
    let commit = repo.find_commit(oid).ok()?;
    let parent = if commit.parent_count() == 0 {
        // libgit2 hides parents at shallow boundaries, but the raw header
        // distinguishes them from true roots (which diff against an empty tree).
        if commit
            .raw_header_bytes()
            .split(|&b| b == b'\n')
            .any(|line| line.starts_with(b"parent "))
        {
            return None;
        }
        None
    } else {
        Some(commit.parent(0).ok()?.tree().ok()?)
    };
    let tree = commit.tree().ok()?;
    // No similarity scan: a rename naturally supplies both paths as a
    // delete/add pair. Keep type changes at one entry per path.
    let diff = repo
        .diff_tree_to_tree(
            parent.as_ref(),
            Some(&tree),
            Some(DiffOptions::new().include_typechange(true)),
        )
        .ok()?;
    let paths = diff
        .deltas()
        .take(MAX_PATHS)
        .map(|delta| {
            let path = delta.new_file().path_bytes()?;
            Some(std::str::from_utf8(path).ok()?.to_owned())
        })
        .collect::<Option<Vec<_>>>()?;
    let patch_id = if patch_ids && commit.parent_count() < 2 {
        stable_patch_id(repo, &diff)
    } else {
        None
    };
    Some(HistoryInsight {
        oid: oid.to_string(),
        paths,
        truncated: diff.deltas().len() > MAX_PATHS,
        patch_id,
    })
}

fn stable_patch_id(repo: &Repository, diff: &Diff<'_>) -> Option<String> {
    if !(1..=MAX_PATCH_FILES).contains(&diff.deltas().len()) {
        return None;
    }
    // Budget both sides from object headers before asking for any hunks.
    let odb = repo.odb().ok()?;
    let mut remaining = MAX_PATCH_BYTES;
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if !file.id().is_zero() {
                let (size, kind) = odb.read_header(file.id()).ok()?;
                if kind != ObjectType::Blob {
                    return None;
                }
                remaining = remaining.checked_sub(size)?;
            }
        }
    }
    // libgit2's patchid is stable; rendering also resolves binary flags.
    // Binary placeholders alone are not reliable evidence of equal content.
    let id = diff.patchid(None).ok()?;
    if diff.deltas().any(|d| d.flags().contains(DiffFlags::BINARY)) {
        return None;
    }
    Some(id.to_string())
}

#[cfg(test)]
#[path = "history_insights_tests.rs"]
mod tests;
