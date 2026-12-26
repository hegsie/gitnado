//! Commit models

use serde::{Deserialize, Serialize};

/// Commit information
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub oid: String,
    pub short_id: String,
    pub message: String,
    pub summary: String,
    pub body: Option<String>,
    pub author: Signature,
    pub committer: Signature,
    pub parent_ids: Vec<String>,
    /// Recorded parents that Git's shallow boundary excludes from traversal.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shallow_parent_ids: Vec<String>,
    pub timestamp: i64,
    /// The path the subject file had AT this commit, set only by the
    /// path-scoped walks (get_file_history). Following a rename means the
    /// commits before it hold the file under its OLD name, so a caller acting
    /// on one — restoring it, diffing it — has to use this rather than the
    /// file's current name. `None` on every non-path-scoped commit list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// One entry of a file's history: the commit, plus the path the file had in
/// that commit.
///
/// Following a rename backwards rewrites the path being tracked, so an entry
/// older than the rename must carry its own path. Diffing or blaming such a
/// commit under the file's CURRENT name fails — the file did not exist under
/// that name yet — which turns every pre-rename row in the UI into a dead end.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHistoryEntry {
    pub commit: Commit,
    pub path_at_commit: String,
}

/// Git signature (author/committer)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Signature {
    pub name: String,
    pub email: String,
    pub timestamp: i64,
}

impl From<git2::Signature<'_>> for Signature {
    fn from(sig: git2::Signature) -> Self {
        Signature {
            name: sig.name().ok().unwrap_or("Unknown").to_string(),
            email: sig.email().ok().unwrap_or("").to_string(),
            timestamp: sig.when().seconds(),
        }
    }
}

/// Convert a git2 Commit to our Commit model
impl Commit {
    pub fn from_git2(commit: &git2::Commit) -> Self {
        let message = commit.message().ok().unwrap_or("").to_string();
        let summary = commit.summary().ok().flatten().unwrap_or("").to_string();
        let body = message
            .lines()
            .skip(1)
            .collect::<Vec<_>>()
            .join("\n")
            .trim()
            .to_string();

        Commit {
            oid: commit.id().to_string(),
            short_id: commit.id().to_string()[..7].to_string(),
            message: message.clone(),
            summary,
            body: if body.is_empty() { None } else { Some(body) },
            author: Signature::from(commit.author()),
            committer: Signature::from(commit.committer()),
            parent_ids: commit.parent_ids().map(|id| id.to_string()).collect(),
            shallow_parent_ids: if commit.parent_count() == 0 {
                commit
                    .raw_header_bytes()
                    .split(|&b| b == b'\n')
                    .filter_map(|line| line.strip_prefix(b"parent "))
                    .map(|id| String::from_utf8_lossy(id).into_owned())
                    .collect()
            } else {
                Vec::new()
            },
            // Use the maximum of author/committer timestamps for sorting.
            // For cherry-picks/reverts, one timestamp may be from the original commit
            // while the other is from when the operation was performed. Using the max
            // ensures the commit sorts correctly relative to its parent.
            timestamp: commit
                .author()
                .when()
                .seconds()
                .max(commit.committer().when().seconds()),
            path: None,
        }
    }
}
