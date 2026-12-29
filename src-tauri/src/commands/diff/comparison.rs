//! Keep parent selection consistent across file lists, patches and diff tools.

use super::{CommitFileEntry, DiffFile, ImageVersions};
use crate::commands::difftool::{self, DiffToolResult};
use crate::error::{GitnadoError, Result};
use tauri::command;

pub(crate) struct CommitComparison {
    oid: String,
    parent_oid: Option<String>,
}

impl From<String> for CommitComparison {
    fn from(oid: String) -> Self {
        Self {
            oid,
            parent_oid: None,
        }
    }
}

/// Whether a commit really has no parents. libgit2 also reports none for the
/// commits at the boundary of a shallow clone.
pub(crate) fn is_root(commit: &git2::Commit<'_>) -> bool {
    !commit
        .raw_header_bytes()
        .split(|&b| b == b'\n')
        .any(|line| line.starts_with(b"parent "))
}

impl CommitComparison {
    pub(crate) fn resolve<'repo>(
        &self,
        repo: &'repo git2::Repository,
    ) -> Result<(git2::Commit<'repo>, Option<git2::Commit<'repo>>)> {
        let commit = repo.find_commit(crate::utils::parse_oid(repo, &self.oid)?)?;
        let parent = match &self.parent_oid {
            Some(oid) => {
                let oid = crate::utils::parse_oid(repo, oid)?;
                if !commit.parent_ids().any(|id| id == oid) {
                    return Err(GitnadoError::OperationFailed(
                        "Comparison base is not a parent of this commit".into(),
                    ));
                }
                Some(repo.find_commit(oid)?)
            }
            // libgit2 may hide parents at a shallow boundary. Only a true
            // root can be compared to the empty tree.
            None if commit.parent_count() == 0 => {
                if !is_root(&commit) {
                    return Err(GitnadoError::OperationFailed(
                        "Parent unavailable at shallow history boundary".into(),
                    ));
                }
                None
            }
            None => Some(commit.parent(0)?),
        };
        Ok((commit, parent))
    }
}

#[command]
pub async fn get_commit_files(
    path: String,
    commit_oid: String,
    parent_oid: Option<String>,
) -> Result<Vec<CommitFileEntry>> {
    super::get_commit_files(
        path,
        CommitComparison {
            oid: commit_oid,
            parent_oid,
        },
    )
    .await
}

#[command]
pub async fn get_commit_file_diff(
    path: String,
    commit_oid: String,
    file_path: String,
    max_lines: Option<u32>,
    context_lines: Option<u32>,
    ignore_whitespace: Option<String>,
    parent_oid: Option<String>,
) -> Result<Option<DiffFile>> {
    if parent_oid.is_none() {
        return super::get_commit_file_diff(
            path,
            commit_oid,
            file_path,
            max_lines,
            context_lines,
            ignore_whitespace,
        )
        .await
        .map(Some);
    }
    // Switching the base of an open patch can legitimately remove the
    // selected path from the diff. Return no patch, not a missing-file error.
    super::commit_patch(
        path,
        CommitComparison {
            oid: commit_oid,
            parent_oid,
        },
        file_path,
        max_lines,
        context_lines,
        ignore_whitespace,
    )
    .await
}

/// A working-tree or staged diff has no commit at either endpoint.
pub(crate) struct DiffSource {
    pub commit: Option<CommitComparison>,
    pub old_path: Option<String>,
}

impl From<Option<String>> for DiffSource {
    fn from(oid: Option<String>) -> Self {
        Self {
            commit: oid.map(Into::into),
            old_path: None,
        }
    }
}

#[command]
pub async fn get_image_versions(
    path: String,
    file_path: String,
    staged: Option<bool>,
    commit_oid: Option<String>,
    parent_oid: Option<String>,
    old_path: Option<String>,
) -> Result<ImageVersions> {
    let source = DiffSource {
        commit: commit_oid.map(|oid| CommitComparison { oid, parent_oid }),
        old_path,
    };
    super::get_image_versions(path, file_path, staged, source).await
}

#[command]
pub async fn launch_diff_tool(
    path: String,
    file_path: String,
    staged: Option<bool>,
    commit: Option<String>,
    parent_oid: Option<String>,
    old_path: Option<String>,
) -> Result<DiffToolResult> {
    let source = DiffSource {
        commit: commit.map(|oid| CommitComparison { oid, parent_oid }),
        old_path,
    };
    difftool::launch_diff_tool(path, file_path, staged, source).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;
    use base64::{engine::general_purpose::STANDARD, Engine};

    #[tokio::test]
    async fn ordered_parents_drive_the_file_list_patch_and_image_blobs() {
        let fixture = TestRepo::new();
        let repo = fixture.repo();
        let sig = repo.signature().unwrap();
        let make_tree = |content: &str, image: &str| {
            let mut tree = repo.treebuilder(None).unwrap();
            let blob = repo.blob(content.as_bytes()).unwrap();
            tree.insert("readme.txt", blob, 0o100644).unwrap();
            tree.insert(image, blob, 0o100644).unwrap();
            repo.find_tree(tree.write().unwrap()).unwrap()
        };
        let parents = ["first\n", "second\n", "third\n"].map(|name| {
            let tree = make_tree(name, "old.png");
            let oid = repo.commit(None, &sig, &sig, name, &tree, &[]).unwrap();
            repo.find_commit(oid).unwrap()
        });
        let merge = repo
            .commit(
                Some("HEAD"),
                &sig,
                &sig,
                "merge",
                &make_tree("first\n", "new.png"),
                &[&parents[0], &parents[1], &parents[2]],
            )
            .unwrap()
            .to_string();
        let files = get_commit_files(fixture.path_str(), merge.clone(), None)
            .await
            .unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].old_path.as_deref(), Some("old.png"));
        let unchanged = get_commit_file_diff(
            fixture.path_str(),
            merge.clone(),
            "readme.txt".into(),
            None,
            None,
            None,
            Some(parents[0].id().to_string()),
        )
        .await
        .unwrap();
        assert!(unchanged.is_none());
        let rename = get_commit_file_diff(
            fixture.path_str(),
            merge.clone(),
            "new.png".into(),
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(rename.old_path.as_deref(), Some("old.png"));
        let root = get_image_versions(
            fixture.path_str(),
            "old.png".into(),
            None,
            Some(parents[0].id().to_string()),
            None,
            None,
        )
        .await
        .unwrap();
        assert!(root.old_data.is_none());
        assert_eq!(root.new_data.unwrap(), STANDARD.encode("first\n"));
        for parent in &parents[1..] {
            let base = Some(parent.id().to_string());
            let files = get_commit_files(fixture.path_str(), merge.clone(), base.clone())
                .await
                .unwrap();
            assert!(files.iter().any(|entry| entry.path == "readme.txt"));
            let diff = get_commit_file_diff(
                fixture.path_str(),
                merge.clone(),
                "readme.txt".into(),
                None,
                None,
                None,
                base.clone(),
            )
            .await
            .unwrap()
            .unwrap();
            let deletion = diff.hunks[0]
                .lines
                .iter()
                .find(|line| matches!(line.origin, crate::models::DiffLineOrigin::Deletion))
                .unwrap();
            assert_eq!(
                deletion.content.trim(),
                String::from_utf8_lossy(parent.message_bytes()).trim()
            );
            let images = get_image_versions(
                fixture.path_str(),
                "new.png".into(),
                None,
                Some(merge.clone()),
                base,
                Some("old.png".into()),
            )
            .await
            .unwrap();
            assert_eq!(
                images.old_data.unwrap(),
                STANDARD.encode(parent.message_bytes())
            );
            assert_eq!(images.new_data.unwrap(), STANDARD.encode("first\n"));
        }
        #[cfg(unix)]
        {
            let mut config = repo.config().unwrap();
            config.set_str("diff.tool", "mock").unwrap();
            config
                .set_str("difftool.mock.cmd", r#"cat "$LOCAL" "$REMOTE""#)
                .unwrap();
            let tool = launch_diff_tool(
                fixture.path_str(),
                "readme.txt".into(),
                None,
                Some(merge.clone()),
                Some(parents[2].id().to_string()),
                None,
            )
            .await
            .unwrap();
            assert!(tool.success, "{}", tool.message);
            assert_eq!(tool.message, "third\nfirst");
        }
        let err = get_commit_files(fixture.path_str(), merge.clone(), Some(merge))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("not a parent"));
    }

    #[tokio::test]
    async fn shallow_boundary_is_not_an_empty_tree() {
        let fixture = TestRepo::with_initial_commit();
        let tip = fixture.create_commit("boundary", &[("tip.txt", "tip")]);
        let repo = fixture.repo();
        let commit = repo.find_commit(tip).unwrap();
        let parent = commit.parent(0).unwrap();
        assert!(crate::models::Commit::from_git2(&parent)
            .shallow_parent_ids
            .is_empty());
        assert!(crate::models::Commit::from_git2(&commit)
            .shallow_parent_ids
            .is_empty());
        std::fs::write(fixture.repo().path().join("shallow"), format!("{tip}\n")).unwrap();
        let shallow = git2::Repository::open(fixture.path_str()).unwrap();
        let boundary = crate::models::Commit::from_git2(&shallow.find_commit(tip).unwrap());
        assert!(boundary.parent_ids.is_empty());
        assert_eq!(boundary.shallow_parent_ids, vec![parent.id().to_string()]);
        let err = get_commit_files(fixture.path_str(), tip.to_string(), None)
            .await
            .unwrap_err();
        assert!(err.to_string().contains("shallow"));
    }
}
