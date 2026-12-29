//! Staging command handlers

use std::io::Write;
use std::path::Path;
use tauri::command;

use super::path_utils::{literal_git_pathspec, validate_path_within_repo};
use crate::error::Result;
use crate::models::{
    FileHunks, FileStatus, HunkDiffLine, IndexedDiffHunk, SortedFileStatus, SortedStatusEntry,
    StatusEntry,
};
use crate::utils::create_command;

/// Get repository status
#[command]
pub async fn get_status(path: String) -> Result<Vec<StatusEntry>> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(Path::new(&path))?;

        let mut opts = git2::StatusOptions::new();
        // update_index(true): refresh racy-git entries so files whose content
        // matches the index drop out of status. Without it, a rewrite with
        // identical content (common after checkout/rebase) shows as "M" in the
        // UI but produces an empty content-diff — the user then hits
        // "File not found in diff" when they click it.
        opts.include_untracked(true)
            .recurse_untracked_dirs(true)
            .include_ignored(false)
            .include_unmodified(false)
            .update_index(true);

        let statuses = repo.statuses(Some(&mut opts))?;
        let mut entries = Vec::new();

        for entry in statuses.iter() {
            let path = entry.path().unwrap_or("").to_string();
            let status = entry.status();

            // A file can have both staged AND unstaged changes
            // We need to return separate entries for each
            let staged_entry = get_staged_status(status, &path);
            let unstaged_entry = get_unstaged_status(status, &path);

            if let Some(entry) = staged_entry {
                entries.push(entry);
            }
            if let Some(entry) = unstaged_entry {
                entries.push(entry);
            }
        }

        Ok(entries)
    })
    .await
}

/// Get sorted file status with enriched metadata for file tree display
///
/// Supports sorting by name, status, path (directory), or extension,
/// with optional grouping by directory.
#[command]
pub async fn get_sorted_file_status(
    path: String,
    sort_by: String,
    sort_direction: Option<String>,
    group_by_directory: bool,
) -> Result<SortedFileStatus> {
    let entries = get_status(path).await?;

    let direction = sort_direction.unwrap_or_else(|| "asc".to_string());
    let ascending = direction != "desc";

    // Convert StatusEntry to SortedStatusEntry with enriched metadata
    let mut sorted_entries: Vec<SortedStatusEntry> = entries
        .iter()
        .map(|entry| {
            let file_path = std::path::Path::new(&entry.path);
            let filename = file_path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_else(|| entry.path.clone());
            let directory = file_path
                .parent()
                .map(|p| p.to_string_lossy().to_string())
                .unwrap_or_default();
            let extension = file_path
                .extension()
                .map(|e| e.to_string_lossy().to_string());
            let status = format!("{:?}", entry.status).to_lowercase();

            SortedStatusEntry {
                path: entry.path.clone(),
                filename,
                directory,
                extension,
                status,
                is_staged: entry.is_staged,
                is_conflicted: entry.is_conflicted,
            }
        })
        .collect();

    // Sort based on the requested criteria
    match sort_by.as_str() {
        "name" => {
            sorted_entries.sort_by(|a, b| {
                let cmp = a.filename.to_lowercase().cmp(&b.filename.to_lowercase());
                if ascending {
                    cmp
                } else {
                    cmp.reverse()
                }
            });
        }
        "status" => {
            sorted_entries.sort_by(|a, b| {
                let status_order = |s: &str| -> u8 {
                    match s {
                        "conflicted" => 0,
                        "modified" => 1,
                        "new" => 2,
                        "deleted" => 3,
                        "renamed" => 4,
                        "untracked" => 5,
                        "typechange" => 6,
                        "copied" => 7,
                        "ignored" => 8,
                        _ => 9,
                    }
                };
                let cmp = status_order(&a.status)
                    .cmp(&status_order(&b.status))
                    .then_with(|| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
                if ascending {
                    cmp
                } else {
                    cmp.reverse()
                }
            });
        }
        "path" => {
            sorted_entries.sort_by(|a, b| {
                let cmp = a
                    .directory
                    .to_lowercase()
                    .cmp(&b.directory.to_lowercase())
                    .then_with(|| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
                if ascending {
                    cmp
                } else {
                    cmp.reverse()
                }
            });
        }
        "extension" => {
            sorted_entries.sort_by(|a, b| {
                let ext_a = a.extension.as_deref().unwrap_or("");
                let ext_b = b.extension.as_deref().unwrap_or("");
                let cmp = ext_a
                    .to_lowercase()
                    .cmp(&ext_b.to_lowercase())
                    .then_with(|| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
                if ascending {
                    cmp
                } else {
                    cmp.reverse()
                }
            });
        }
        _ => {
            // Default: sort by name ascending
            sorted_entries.sort_by_key(|a| a.filename.to_lowercase());
        }
    }

    // If group_by_directory is enabled, ensure files are grouped by directory
    // while maintaining the sort order within each group
    if group_by_directory {
        sorted_entries.sort_by(|a, b| {
            let dir_cmp = a.directory.to_lowercase().cmp(&b.directory.to_lowercase());
            if dir_cmp != std::cmp::Ordering::Equal {
                return if ascending {
                    dir_cmp
                } else {
                    dir_cmp.reverse()
                };
            }
            // Within the same directory, maintain the existing sort order
            // by re-applying the sort_by criterion
            match sort_by.as_str() {
                "name" | "path" => {
                    let cmp = a.filename.to_lowercase().cmp(&b.filename.to_lowercase());
                    if ascending {
                        cmp
                    } else {
                        cmp.reverse()
                    }
                }
                "status" => {
                    let status_order = |s: &str| -> u8 {
                        match s {
                            "conflicted" => 0,
                            "modified" => 1,
                            "new" => 2,
                            "deleted" => 3,
                            "renamed" => 4,
                            "untracked" => 5,
                            "typechange" => 6,
                            "copied" => 7,
                            "ignored" => 8,
                            _ => 9,
                        }
                    };
                    let cmp = status_order(&a.status)
                        .cmp(&status_order(&b.status))
                        .then_with(|| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
                    if ascending {
                        cmp
                    } else {
                        cmp.reverse()
                    }
                }
                "extension" => {
                    let ext_a = a.extension.as_deref().unwrap_or("");
                    let ext_b = b.extension.as_deref().unwrap_or("");
                    let cmp = ext_a
                        .to_lowercase()
                        .cmp(&ext_b.to_lowercase())
                        .then_with(|| a.filename.to_lowercase().cmp(&b.filename.to_lowercase()));
                    if ascending {
                        cmp
                    } else {
                        cmp.reverse()
                    }
                }
                _ => {
                    let cmp = a.filename.to_lowercase().cmp(&b.filename.to_lowercase());
                    if ascending {
                        cmp
                    } else {
                        cmp.reverse()
                    }
                }
            }
        });
    }

    // Compute summary counts from the original entries
    let total_count = entries.len() as u32;
    let staged_count = entries.iter().filter(|e| e.is_staged).count() as u32;
    let unstaged_count = entries
        .iter()
        .filter(|e| !e.is_staged && !e.is_conflicted && e.status != FileStatus::Untracked)
        .count() as u32;
    let untracked_count = entries
        .iter()
        .filter(|e| e.status == FileStatus::Untracked)
        .count() as u32;
    let conflicted_count = entries.iter().filter(|e| e.is_conflicted).count() as u32;

    Ok(SortedFileStatus {
        files: sorted_entries,
        total_count,
        staged_count,
        unstaged_count,
        untracked_count,
        conflicted_count,
    })
}

/// Get the staged (index) status for a file, if any
fn get_staged_status(status: git2::Status, path: &str) -> Option<StatusEntry> {
    if status.is_conflicted() {
        return Some(StatusEntry {
            path: path.to_string(),
            status: FileStatus::Conflicted,
            is_staged: false,
            is_conflicted: true,
        });
    }

    let file_status = if status.is_index_new() {
        Some(FileStatus::New)
    } else if status.is_index_modified() {
        Some(FileStatus::Modified)
    } else if status.is_index_deleted() {
        Some(FileStatus::Deleted)
    } else if status.is_index_renamed() {
        Some(FileStatus::Renamed)
    } else if status.is_index_typechange() {
        Some(FileStatus::Typechange)
    } else {
        None
    };

    file_status.map(|s| StatusEntry {
        path: path.to_string(),
        status: s,
        is_staged: true,
        is_conflicted: false,
    })
}

/// Get the unstaged (worktree) status for a file, if any
fn get_unstaged_status(status: git2::Status, path: &str) -> Option<StatusEntry> {
    if status.is_conflicted() {
        return None; // Already handled in staged
    }

    let file_status = if status.is_wt_new() {
        Some(FileStatus::Untracked)
    } else if status.is_wt_modified() {
        Some(FileStatus::Modified)
    } else if status.is_wt_deleted() {
        Some(FileStatus::Deleted)
    } else if status.is_wt_renamed() {
        Some(FileStatus::Renamed)
    } else if status.is_wt_typechange() {
        Some(FileStatus::Typechange)
    } else if status.is_ignored() {
        Some(FileStatus::Ignored)
    } else {
        None
    };

    file_status.map(|s| StatusEntry {
        path: path.to_string(),
        status: s,
        is_staged: false,
        is_conflicted: false,
    })
}

/// Stage files
#[command]
pub async fn stage_files(path: String, paths: Vec<String>) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(Path::new(&path))?;
        let mut index = repo.index()?;

        for file_path in paths {
            let full_path = validate_path_within_repo(Path::new(&path), &file_path)?;
            // Use symlink_metadata (does NOT follow symlinks) rather than
            // Path::exists (which follows them). A dangling symlink — one whose
            // target does not exist — must still be staged as a 120000 blob
            // containing the link target, exactly as `git add` does; treating it
            // as a deletion would silently stage the symlink's removal.
            if std::fs::symlink_metadata(&full_path).is_ok() {
                index.add_path(Path::new(&file_path))?;
            } else {
                index.remove_path(Path::new(&file_path))?;
            }
        }

        index.write()?;
        Ok(())
    })
    .await
}

/// Unstage files
#[command]
pub async fn unstage_files(path: String, paths: Vec<String>) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(Path::new(&path))?;

        // Resolve the HEAD commit. On an unborn branch (a freshly initialized
        // repository with no commits yet) there is no HEAD, and `git reset --
        // <paths>` resolves against the empty tree — equivalent to removing the
        // requested paths from the index. Propagating repo.head()'s error here
        // would wrongly make unstaging impossible until the first commit exists.
        let head_commit = repo.head().ok().and_then(|h| h.peel_to_commit().ok());

        let mut index = repo.index()?;

        for file_path in paths {
            let path_obj = Path::new(&file_path);

            match &head_commit {
                Some(commit) => {
                    let head_tree = commit.tree()?;
                    if head_tree.get_path(path_obj).is_ok() {
                        // Reset to HEAD version
                        let literal_path = literal_git_pathspec(&file_path);
                        repo.reset_default(Some(commit.as_object()), [Path::new(&literal_path)])?;
                        index = repo.index()?;
                    } else {
                        // Remove from index (was newly added)
                        index.remove_path(path_obj)?;
                        index.write()?;
                        index = repo.index()?;
                    }
                }
                None => {
                    // Unborn HEAD: reset against the empty tree == drop from index.
                    index.remove_path(path_obj)?;
                    index.write()?;
                    index = repo.index()?;
                }
            }
        }

        index.write()?;
        Ok(())
    })
    .await
}

fn discard_path(root: &Path, path: &str) -> Result<std::path::PathBuf> {
    // git2's index lookup panics on empty and dot-prefixed path components.
    if !matches!(
        Path::new(path).components().next(),
        Some(std::path::Component::Normal(_))
    ) {
        return Err(crate::error::GitnadoError::InvalidPath(path.into()));
    }
    validate_path_within_repo(root, path)
}

fn review_stamp(root: &Path, index: &git2::Index, path: &str) -> Result<String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let file = discard_path(root, path)?;
    let mut hash = Sha256::new();
    let tracked = index.get_path(Path::new(path), 0);
    if let Some(entry) = &tracked {
        hash.update(entry.id.as_bytes());
        hash.update(entry.mode.to_le_bytes());
    }
    match std::fs::symlink_metadata(&file) {
        Ok(meta) if meta.is_file() => {
            hash.update(b"file");
            #[cfg(unix)]
            hash.update(std::os::unix::fs::PermissionsExt::mode(&meta.permissions()).to_le_bytes());
            let mut input = std::fs::File::open(file)?;
            let mut buffer = [0; 16384];
            loop {
                let n = input.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                hash.update(&buffer[..n]);
            }
        }
        Ok(meta) if meta.is_symlink() => {
            hash.update(b"link");
            hash.update(std::fs::read_link(file)?.as_os_str().as_encoded_bytes());
        }
        Ok(_) => return Err(crate::error::GitnadoError::InvalidPath(path.into())),
        // Only a tracked deletion has a reviewable missing state. Windows also
        // reports NotFound for a path whose parent is a regular file.
        Err(e) if tracked.is_some() && e.kind() == std::io::ErrorKind::NotFound => {
            hash.update(b"missing")
        }
        Err(e) => return Err(e.into()),
    }
    Ok(STANDARD.encode(hash.finalize()))
}

#[command]
pub async fn review_stamps(path: String, paths: Vec<String>) -> Result<Vec<Option<String>>> {
    crate::utils::blocking_git(move || {
        let root = Path::new(&path);
        let index = git2::Repository::open(root)?.index()?;
        Ok(paths
            .iter()
            .map(|p| review_stamp(root, &index, p).ok())
            .collect())
    })
    .await
}

#[command]
pub async fn discard_reviewed_changes(
    path: String,
    paths: Vec<String>,
    stamps: Vec<String>,
) -> Result<()> {
    discard_files(path, paths, Some(stamps)).await
}

/// Discard changes in working directory
#[command]
pub async fn discard_changes(path: String, paths: Vec<String>) -> Result<()> {
    discard_files(path, paths, None).await
}

async fn discard_files(
    path: String,
    paths: Vec<String>,
    stamps: Option<Vec<String>>,
) -> Result<()> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(Path::new(&path))?;
        let repo_path = Path::new(&path);

        // Get HEAD tree (may not exist for initial commit)
        let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
        let mut index = repo.index()?;

        // "Discard changes" mirrors `git checkout -- <pathspec>`, which restores
        // the working tree from the INDEX — never from HEAD. Restoring from HEAD
        // would silently overwrite staged content (e.g. a file with staged edits
        // plus later unstaged edits would lose the staged version, which is never
        // committed and has no reflog: unrecoverable data loss). So:
        //   1. Tracked (present in the index): restore the worktree from the index.
        //   2. Untracked (not in the index and not in HEAD): delete it.
        // A path in HEAD but absent from the index is a staged deletion; there is
        // no worktree change to discard, so it is left untouched.
        let mut index_paths: Vec<&str> = Vec::new();
        let mut untracked_paths: Vec<std::path::PathBuf> = Vec::new();
        let mut recreated_staged_deletions: Vec<(&str, std::path::PathBuf)> = Vec::new();

        for file_path in &paths {
            // Validate BEFORE any git2 lookup. git2's Index::get_path panics
            // outright on a path beginning with `..`, so an unvalidated traversal
            // crashes this command across the IPC boundary rather than returning an
            // error. It also guards the untracked branch below, which is the only
            // place in this file that deletes recursively.
            let full_path = discard_path(repo_path, file_path)?;

            let path_obj = Path::new(file_path);

            // Check if file exists in HEAD
            let in_head = head_tree
                .as_ref()
                .map(|t| t.get_path(path_obj).is_ok())
                .unwrap_or(false);

            // Check if file exists in index
            let in_index = index.get_path(path_obj, 0).is_some();

            if in_index {
                // Tracked - restore the worktree from the staged (index) version.
                index_paths.push(file_path);
            } else if !in_head {
                // Pure untracked entry - delete it.
                untracked_paths.push(full_path);
            } else if let Ok(meta) = std::fs::symlink_metadata(&full_path) {
                // File was deleted in the index (staged deletion) and recreated on disk.
                // Never recursively delete a directory that replaced a staged file deletion.
                if meta.file_type().is_dir() {
                    return Err(crate::error::GitnadoError::OperationFailed(format!(
                        "'{}' is now a directory replacing a staged file deletion — refusing to recursively delete it",
                        file_path
                    )));
                }
                recreated_staged_deletions.push((file_path, full_path));
            }
            // in_head && !in_index && absent on disk: staged deletion, nothing to discard.
        }

        // An untracked ENTRY can be an entire repository: libgit2 does not descend
        // into a directory holding .git, so a nested repo surfaces in the file list
        // as one ordinary row. Discarding it would remove its objects, refs and
        // unpushed commits with nothing recoverable — and unlike Clean, which is a
        // deliberate confirmed dialog, discarding a row in the sidebar reads as
        // "throw away my edit".
        //
        // Scanned for ALL selected paths BEFORE anything is deleted, the same
        // all-or-nothing shape clean_files uses for its containment validation.
        // The check used to live inside the deletion loop, so a ten-file
        // "Discard all selected" whose fifth entry was a nested repo deleted the
        // first four — untracked, so no object, no reflog, no trash — and then
        // returned the error, while the user read "would destroy its history" and
        // reasonably concluded nothing had happened.
        for full_path in &untracked_paths {
            // symlink_metadata, not is_dir(): a symlink to a directory must never
            // be descended into, only unlinked.
            let is_dir = std::fs::symlink_metadata(full_path)
                .map(|m| m.file_type().is_dir())
                .unwrap_or(false);
            if is_dir && crate::utils::contains_nested_repo(full_path) {
                return Err(crate::error::GitnadoError::OperationFailed(format!(
                    "'{}' contains a git repository — discarding it would destroy its history. \
                     Nothing was discarded. Use the Clean Working Directory dialog, which asks \
                     for confirmation before removing a nested repository.",
                    full_path.display()
                )));
            }
        }

        // Validate the entire reviewed batch before the first checkout or deletion.
        if let Some(expected) = stamps {
            if expected.len() != paths.len() || paths.iter().zip(expected).any(|(p, stamp)| {
                review_stamp(repo_path, &index, p).ok().as_ref() != Some(&stamp)
            }) {
                return Err(crate::error::GitnadoError::OperationFailed(
                    "Files changed since review or could not be verified. Nothing was reverted. Review the refreshed changes.".into(),
                ));
            }
        }

        // Restore tracked files from the index (matches `git checkout -- <path>`).
        if !index_paths.is_empty() {
            let mut checkout_opts = git2::build::CheckoutBuilder::new();
            checkout_opts.force();
            checkout_opts.remove_untracked(false);
            // CheckoutBuilder::path() adds a PATHSPEC, not a literal path: without
            // this, a filename containing a glob metacharacter (`*`, `?`, `[`, `\`)
            // also matches its neighbours. Discarding `report[1].md` would then
            // force-restore `report1.md` too, silently destroying uncommitted work
            // in a file the confirm never named.
            checkout_opts.disable_pathspec_match(true);

            for file_path in &index_paths {
                checkout_opts.path(file_path);
            }

            repo.checkout_index(Some(&mut index), Some(&mut checkout_opts))?;
        }

        // Delete untracked files. symlink_metadata, not exists()/is_dir(): both
        // FOLLOW symlinks, so a dangling link would be skipped (left on disk)
        // and a link to a directory would be reported as a directory. The
        // symlink itself is what must go — never its target.
        // Paths were containment-checked during classification above, and
        // nested-repo-checked immediately above.
        for full_path in untracked_paths {
            if let Ok(meta) = std::fs::symlink_metadata(&full_path) {
                if meta.file_type().is_dir() {
                    std::fs::remove_dir_all(&full_path)?;
                } else {
                    std::fs::remove_file(&full_path)?;
                }
            }
        }

        // File-only deletion for recreated staged deletions: never call remove_dir_all
        // even if another process swapped the file for a directory after classification.
        for (file_path, full_path) in recreated_staged_deletions {
            if let Ok(meta) = std::fs::symlink_metadata(&full_path) {
                if meta.file_type().is_dir() {
                    return Err(crate::error::GitnadoError::OperationFailed(format!(
                        "'{}' is now a directory replacing a staged file deletion — refusing to recursively delete it",
                        file_path
                    )));
                }
                std::fs::remove_file(&full_path)?;
            }
        }

        Ok(())
    })
    .await
}

/// Apply a patch to the index. Internal helper shared by stage_hunk /
/// unstage_hunk; uses a unique temp file per call so concurrent invocations
/// don't clobber each other's patch on disk.
fn apply_patch_to_index(repo_path: &str, patch: &str, reverse: bool) -> Result<()> {
    // NamedTempFile produces a unique name (random suffix) and removes
    // the file on drop, so concurrent calls cannot collide.
    let mut tmp = tempfile::Builder::new()
        .prefix("gitnado_hunk_")
        .suffix(".patch")
        .tempfile()?;
    tmp.write_all(patch.as_bytes())?;
    tmp.flush()?;

    let mut cmd = create_command("git");
    if reverse {
        cmd.args(["apply", "--cached", "--reverse", "--unidiff-zero"]);
    } else {
        cmd.args(["apply", "--cached", "--unidiff-zero"]);
    }
    let output = cmd.arg(tmp.path()).current_dir(repo_path).output()?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let label = if reverse { "unstage" } else { "stage" };
        return Err(crate::error::GitnadoError::OperationFailed(format!(
            "Failed to {} hunk: {}",
            label, stderr
        )));
    }

    Ok(())
}

/// Stage a specific hunk from a diff
///
/// Takes a patch string containing just the hunk to stage (with proper headers)
/// and applies it to the index using git apply --cached
#[command]
pub async fn stage_hunk(repo_path: String, patch: String) -> Result<()> {
    crate::utils::blocking_git(move || apply_patch_to_index(&repo_path, &patch, false)).await
}

/// Unstage a specific hunk from the index
///
/// Takes a patch string and applies it in reverse to unstage
#[command]
pub async fn unstage_hunk(repo_path: String, patch: String) -> Result<()> {
    crate::utils::blocking_git(move || apply_patch_to_index(&repo_path, &patch, true)).await
}

/// Discard a specific unstaged hunk from the working tree using an explicit unified patch.
///
/// Unlike `discard_hunk_by_index`, this reverse-applies the exact displayed patch
/// atomically so custom context lines, whitespace options, or concurrent disk edits
/// can never silently revert a different hunk.
#[command]
pub async fn discard_hunk(repo_path: String, patch: String) -> Result<()> {
    crate::utils::blocking_git(move || reverse_apply_to_worktree(&repo_path, &patch)).await
}

/// Write content to a file and optionally stage it
/// Used for inline editing in the diff view
#[command]
pub async fn write_file_content(
    repo_path: String,
    file_path: String,
    content: String,
    stage_after: Option<bool>,
) -> Result<()> {
    crate::utils::blocking_git(move || {
        let full_path = validate_path_within_repo(Path::new(&repo_path), &file_path)?;

        // Ensure parent directory exists
        if let Some(parent) = full_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        // Write content to file
        std::fs::write(&full_path, content)?;

        // Optionally stage the file
        if stage_after.unwrap_or(false) {
            let repo = git2::Repository::open(Path::new(&repo_path))?;
            let mut index = repo.index()?;
            index.add_path(Path::new(&file_path))?;
            index.write()?;
        }

        Ok(())
    })
    .await
}

/// Read file content from working directory or index
#[command]
pub async fn read_file_content(
    repo_path: String,
    file_path: String,
    from_index: Option<bool>,
) -> Result<String> {
    crate::utils::blocking_git(move || {
        if from_index.unwrap_or(false) {
            // Read from index
            let repo = git2::Repository::open(Path::new(&repo_path))?;
            let index = repo.index()?;

            if let Some(entry) = index.get_path(Path::new(&file_path), 0) {
                let blob = repo.find_blob(entry.id)?;
                let content = String::from_utf8_lossy(blob.content()).to_string();
                return Ok(content);
            }

            Err(crate::error::GitnadoError::OperationFailed(
                "File not found in index".to_string(),
            ))
        } else {
            // Read from working directory. A MISSING file gets its own error
            // code — callers must be able to tell "the file is gone" (e.g. a
            // staged deletion) from "the file exists but could not be decoded"
            // (legacy encoding), which are presented very differently.
            let full_path = validate_path_within_repo(Path::new(&repo_path), &file_path)?;
            if !full_path.exists() {
                return Err(crate::error::GitnadoError::FileNotFound(file_path));
            }
            let content = std::fs::read_to_string(&full_path)?;
            Ok(content)
        }
    })
    .await
}

/// Get hunks for a file diff (staged or unstaged)
///
/// Returns structured hunk information for partial staging UI.
#[command]
pub async fn get_file_hunks(path: String, file_path: String, staged: bool) -> Result<FileHunks> {
    crate::utils::blocking_git(move || {
        let repo = git2::Repository::open(Path::new(&path))?;

        let diff = if staged {
            // Staged: diff between HEAD and index
            let head_tree = repo.head().ok().and_then(|h| h.peel_to_tree().ok());
            let mut opts = git2::DiffOptions::new();
            opts.disable_pathspec_match(true);
            opts.pathspec(&file_path);
            repo.diff_tree_to_index(head_tree.as_ref(), None, Some(&mut opts))?
        } else {
            // Unstaged: diff between index and working directory
            let mut opts = git2::DiffOptions::new();
            opts.disable_pathspec_match(true);
            opts.pathspec(&file_path);
            repo.diff_index_to_workdir(None, Some(&mut opts))?
        };

        let mut hunks: Vec<IndexedDiffHunk> = Vec::new();
        let mut total_additions: u32 = 0;
        let mut total_deletions: u32 = 0;

        // Iterate through patches for each delta
        let num_deltas = diff.deltas().len();
        for delta_idx in 0..num_deltas {
            if let Ok(Some(patch)) = git2::Patch::from_diff(&diff, delta_idx) {
                let num_hunks = patch.num_hunks();
                for hunk_idx in 0..num_hunks {
                    if let Ok((hunk, num_lines)) = patch.hunk(hunk_idx) {
                        let header = String::from_utf8_lossy(hunk.header()).trim().to_string();
                        let mut lines = Vec::new();

                        for line_idx in 0..num_lines {
                            if let Ok(diff_line) = patch.line_in_hunk(hunk_idx, line_idx) {
                                let origin = diff_line.origin();
                                let content =
                                    String::from_utf8_lossy(diff_line.content()).to_string();

                                let line_type = match origin {
                                    '+' => {
                                        total_additions += 1;
                                        "addition"
                                    }
                                    '-' => {
                                        total_deletions += 1;
                                        "deletion"
                                    }
                                    ' ' => "context",
                                    _ => continue,
                                };

                                lines.push(HunkDiffLine {
                                    line_type: line_type.to_string(),
                                    content,
                                    old_line_number: diff_line.old_lineno(),
                                    new_line_number: diff_line.new_lineno(),
                                });
                            }
                        }

                        hunks.push(IndexedDiffHunk {
                            index: hunks.len() as u32,
                            old_start: hunk.old_start(),
                            old_lines: hunk.old_lines(),
                            new_start: hunk.new_start(),
                            new_lines: hunk.new_lines(),
                            header,
                            lines,
                            is_staged: staged,
                        });
                    }
                }
            }
        }

        Ok(FileHunks {
            file_path,
            hunks,
            total_additions,
            total_deletions,
        })
    })
    .await
}

/// Append one unified-diff line (`prefix` + `content`) to `patch`.
///
/// When `content` has no trailing newline the line is the file's final line
/// with no end-of-file newline, so a `\ No newline at end of file` marker is
/// emitted immediately after it — exactly as git's own patches do. Without
/// this marker `git apply --cached` either rejects the patch ("patch does not
/// apply", when the pre-image lacks the newline) or stages a blob with a
/// spurious trailing newline.
fn push_diff_line(patch: &mut String, prefix: char, content: &str) {
    patch.push(prefix);
    patch.push_str(content);
    if content.ends_with('\n') {
        return;
    }
    patch.push('\n');
    patch.push_str("\\ No newline at end of file\n");
}

/// Build a unified diff patch string from a single hunk
fn build_hunk_patch(file_path: &str, hunk: &IndexedDiffHunk) -> String {
    let mut patch = String::new();

    // Diff header
    patch.push_str(&format!("--- a/{}\n", file_path));
    patch.push_str(&format!("+++ b/{}\n", file_path));

    // Hunk header
    patch.push_str(&format!(
        "@@ -{},{} +{},{} @@\n",
        hunk.old_start, hunk.old_lines, hunk.new_start, hunk.new_lines
    ));

    // Lines
    for line in &hunk.lines {
        let prefix = match line.line_type.as_str() {
            "addition" => '+',
            "deletion" => '-',
            _ => ' ',
        };
        push_diff_line(&mut patch, prefix, &line.content);
    }

    patch
}

/// Stage a specific hunk by index
///
/// Gets the hunks for a file, finds the one at the given index,
/// builds a patch, and applies it to the index.
#[command]
pub async fn stage_hunk_by_index(path: String, file_path: String, hunk_index: u32) -> Result<()> {
    // Get the unstaged hunks
    let file_hunks = get_file_hunks(path.clone(), file_path.clone(), false).await?;

    crate::utils::blocking_git(move || {
        let hunk = file_hunks
            .hunks
            .iter()
            .find(|h| h.index == hunk_index)
            .ok_or_else(|| {
                crate::error::GitnadoError::OperationFailed(format!(
                    "Hunk index {} not found for file {}",
                    hunk_index, file_path
                ))
            })?;

        let patch = build_hunk_patch(&file_path, hunk);
        apply_patch_to_index(&path, &patch, false)
    })
    .await
}

/// Parse `-start[,count]` or `+start[,count]` from a unified-diff hunk header.
fn parse_hunk_range(token: &str, prefix: char) -> Result<(usize, usize)> {
    let rest = token.strip_prefix(prefix).ok_or_else(|| {
        crate::error::GitnadoError::OperationFailed(format!(
            "Malformed hunk header: missing {} range",
            prefix
        ))
    })?;
    match rest.split_once(',') {
        Some((s, c)) => {
            let start = s.parse::<usize>().map_err(|_| {
                crate::error::GitnadoError::OperationFailed(format!(
                    "Malformed hunk header: invalid {} start '{}'",
                    prefix, s
                ))
            })?;
            let count = c.parse::<usize>().map_err(|_| {
                crate::error::GitnadoError::OperationFailed(format!(
                    "Malformed hunk header: invalid {} count '{}'",
                    prefix, c
                ))
            })?;
            Ok((start, count))
        }
        None => {
            let start = rest.parse::<usize>().map_err(|_| {
                crate::error::GitnadoError::OperationFailed(format!(
                    "Malformed hunk header: invalid {} start '{}'",
                    prefix, rest
                ))
            })?;
            Ok((start, 1))
        }
    }
}

/// Split raw file bytes into lines (without trailing `\n`), supporting arbitrary encodings.
fn split_bytes_into_lines(bytes: &[u8]) -> Vec<&[u8]> {
    if bytes.is_empty() {
        return Vec::new();
    }
    let mut parts: Vec<&[u8]> = bytes.split(|&b| b == b'\n').collect();
    if bytes.ends_with(b"\n") {
        parts.pop();
    }
    parts
}

fn trim_trailing_cr(line: &[u8]) -> &[u8] {
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn line_matches_expected(actual: &[u8], expected: &str, allow_cr_norm: bool) -> bool {
    if !allow_cr_norm {
        return actual == expected.as_bytes()
            || String::from_utf8_lossy(actual).as_ref() == expected;
    }
    let actual_norm = trim_trailing_cr(actual);
    let exp_str = expected.strip_suffix('\r').unwrap_or(expected);
    actual_norm == exp_str.as_bytes() || String::from_utf8_lossy(actual_norm).as_ref() == exp_str
}

fn parse_header_path(rest: &str, prefix: &str) -> Option<String> {
    if rest == "/dev/null" {
        None
    } else {
        Some(rest.strip_prefix(prefix).unwrap_or(rest).to_string())
    }
}

fn anchor_matches(a: &[u8], b: &[u8]) -> bool {
    if trim_trailing_cr(a) == trim_trailing_cr(b) {
        return true;
    }
    let strip_ws = |s: &[u8]| -> Vec<u8> {
        s.iter()
            .copied()
            .filter(|c| !c.is_ascii_whitespace())
            .collect()
    };
    strip_ws(a) == strip_ws(b)
}

struct ParsedWorktreeHunk<'a> {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    expected_old: Vec<&'a str>,
    expected_new: Vec<&'a str>,
    /// For each entry in `expected_old`, `Some(new_idx)` when the line is an
    /// unchanged context line (so we preserve exact worktree bytes), or `None`
    /// when it is a removed (`-`) line restored from the index blob.
    old_context_new_idx: Vec<Option<usize>>,
    /// For each entry in `expected_new`, `true` when the line is an added (`+`)
    /// line and `false` when it is an unchanged context (` `) line.
    new_is_addition: Vec<bool>,
    /// Maximal contiguous change runs (`-`/`+` blocks separated by `' '` context
    /// lines) in 1-based unified-diff `(old_start, old_count, new_start, new_count)`
    /// coordinates, matching `git diff -U0` hunk headers.
    change_runs: Vec<(usize, usize, usize, usize)>,
    old_no_trailing_newline: bool,
    new_no_trailing_newline: bool,
}

struct ParsedFilePatch<'a> {
    old_rel: Option<String>,
    new_rel: Option<String>,
    hunks: Vec<ParsedWorktreeHunk<'a>>,
}

fn parse_unified_patch(patch: &str) -> Result<Vec<ParsedFilePatch<'_>>> {
    let trimmed_patch = patch.strip_suffix('\n').unwrap_or(patch);
    let mut lines = trimmed_patch.split('\n').peekable();
    let mut files: Vec<ParsedFilePatch<'_>> = Vec::new();
    let mut cur_old_rel: Option<String> = None;
    let mut cur_new_rel: Option<String> = None;
    let mut cur_hunks: Vec<ParsedWorktreeHunk<'_>> = Vec::new();

    fn flush<'a>(
        files: &mut Vec<ParsedFilePatch<'a>>,
        old_rel: &mut Option<String>,
        new_rel: &mut Option<String>,
        hunks: &mut Vec<ParsedWorktreeHunk<'a>>,
    ) {
        if !hunks.is_empty() {
            files.push(ParsedFilePatch {
                old_rel: old_rel.take(),
                new_rel: new_rel.take(),
                hunks: std::mem::take(hunks),
            });
        } else {
            *old_rel = None;
            *new_rel = None;
        }
    }

    while let Some(line) = lines.next() {
        if line.starts_with("diff --git ") {
            flush(
                &mut files,
                &mut cur_old_rel,
                &mut cur_new_rel,
                &mut cur_hunks,
            );
            continue;
        }
        if let Some(rest) = line.strip_prefix("--- ") {
            if !cur_hunks.is_empty() {
                flush(
                    &mut files,
                    &mut cur_old_rel,
                    &mut cur_new_rel,
                    &mut cur_hunks,
                );
            }
            cur_old_rel = parse_header_path(rest, "a/");
            continue;
        }
        if let Some(rest) = line.strip_prefix("+++ ") {
            cur_new_rel = parse_header_path(rest, "b/");
            continue;
        }

        if let Some(header_rest) = line.strip_prefix("@@ ") {
            let mut tokens = header_rest.split_whitespace();
            let old_token = tokens.next().ok_or_else(|| {
                crate::error::GitnadoError::OperationFailed(
                    "Malformed hunk header: missing -old range".to_string(),
                )
            })?;
            let new_token = tokens.next().ok_or_else(|| {
                crate::error::GitnadoError::OperationFailed(
                    "Malformed hunk header: missing +new range".to_string(),
                )
            })?;
            let (old_start, old_count) = parse_hunk_range(old_token, '-')?;
            let (new_start, new_count) = parse_hunk_range(new_token, '+')?;
            let max_patch_lines = patch.len().saturating_add(1);
            if old_count > max_patch_lines || new_count > max_patch_lines {
                return Err(crate::error::GitnadoError::OperationFailed(
                    "Malformed patch: hunk line count exceeds patch length".to_string(),
                ));
            }
            if old_start.checked_add(old_count).is_none()
                || new_start.checked_add(new_count).is_none()
            {
                return Err(crate::error::GitnadoError::OperationFailed(
                    "Malformed hunk header: line range overflow".to_string(),
                ));
            }

            // Consume exact old_count / new_count hunk body lines so body lines
            // starting with "--- " or "+++ " are never mistaken for file headers.
            let mut expected_old: Vec<&str> = Vec::with_capacity(old_count.min(1024));
            let mut expected_new: Vec<&str> = Vec::with_capacity(new_count.min(1024));
            let mut old_context_new_idx: Vec<Option<usize>> =
                Vec::with_capacity(old_count.min(1024));
            let mut new_is_addition: Vec<bool> = Vec::with_capacity(new_count.min(1024));
            let mut change_runs: Vec<(usize, usize, usize, usize)> = Vec::new();
            let mut active_run: Option<(usize, usize, usize, usize)> = None;
            let mut old_seen = 0usize;
            let mut new_seen = 0usize;
            let mut last_kind: Option<char> = None;
            let mut old_no_trailing_newline = false;
            let mut new_no_trailing_newline = false;

            let flush_run =
                |active: &mut Option<(usize, usize, usize, usize)>,
                 runs: &mut Vec<(usize, usize, usize, usize)>| {
                    if let Some((old_pos, r_old_count, new_pos, r_new_count)) = active.take() {
                        let r_old_start = if r_old_count > 0 {
                            old_start + old_pos
                        } else if old_count == 0 {
                            old_start
                        } else {
                            old_start.saturating_sub(1) + old_pos
                        };
                        let r_new_start = if r_new_count > 0 {
                            new_start + new_pos
                        } else if new_count == 0 {
                            new_start
                        } else {
                            new_start.saturating_sub(1) + new_pos
                        };
                        runs.push((r_old_start, r_old_count, r_new_start, r_new_count));
                    }
                };

            while old_seen < old_count || new_seen < new_count {
                let hunk_line = lines.next().ok_or_else(|| {
                    crate::error::GitnadoError::OperationFailed(
                        "Malformed patch: hunk truncated before expected line count".to_string(),
                    )
                })?;
                if hunk_line.starts_with("\\ ") {
                    match last_kind {
                        Some('-') => old_no_trailing_newline = true,
                        Some('+') => new_no_trailing_newline = true,
                        Some(' ') => {
                            if old_seen == old_count {
                                old_no_trailing_newline = true;
                            }
                            if new_seen == new_count {
                                new_no_trailing_newline = true;
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                if let Some(body) = hunk_line.strip_prefix(' ') {
                    flush_run(&mut active_run, &mut change_runs);
                    old_context_new_idx.push(Some(new_seen));
                    new_is_addition.push(false);
                    old_seen += 1;
                    new_seen += 1;
                    expected_old.push(body);
                    expected_new.push(body);
                    last_kind = Some(' ');
                } else if let Some(body) = hunk_line.strip_prefix('-') {
                    let run = active_run.get_or_insert((old_seen, 0, new_seen, 0));
                    run.1 += 1;
                    old_context_new_idx.push(None);
                    old_seen += 1;
                    expected_old.push(body);
                    last_kind = Some('-');
                } else if let Some(body) = hunk_line.strip_prefix('+') {
                    let run = active_run.get_or_insert((old_seen, 0, new_seen, 0));
                    run.3 += 1;
                    new_is_addition.push(true);
                    new_seen += 1;
                    expected_new.push(body);
                    last_kind = Some('+');
                } else {
                    return Err(crate::error::GitnadoError::OperationFailed(
                        "Malformed patch: unexpected line inside hunk body".to_string(),
                    ));
                }
            }
            flush_run(&mut active_run, &mut change_runs);
            while lines.peek().is_some_and(|l| l.starts_with("\\ ")) {
                lines.next();
                match last_kind {
                    Some('-') => old_no_trailing_newline = true,
                    Some('+') => new_no_trailing_newline = true,
                    Some(' ') => {
                        old_no_trailing_newline = true;
                        new_no_trailing_newline = true;
                    }
                    _ => {}
                }
            }

            if old_seen != old_count || new_seen != new_count || expected_new.len() != new_count {
                return Err(crate::error::GitnadoError::OperationFailed(
                    "Malformed patch: hunk line count mismatch".to_string(),
                ));
            }

            cur_hunks.push(ParsedWorktreeHunk {
                old_start,
                old_count,
                new_start,
                new_count,
                expected_old,
                expected_new,
                old_context_new_idx,
                new_is_addition,
                change_runs,
                old_no_trailing_newline,
                new_no_trailing_newline,
            });
        }
    }

    flush(
        &mut files,
        &mut cur_old_rel,
        &mut cur_new_rel,
        &mut cur_hunks,
    );

    if files.is_empty() {
        return Err(crate::error::GitnadoError::OperationFailed(
            "Malformed patch: no hunk headers found".to_string(),
        ));
    }

    Ok(files)
}

/// Revert a working-tree hunk directly at its verified exact line offsets,
/// verifying BOTH the working-tree (`+new`) and index (`-old`) sides and
/// restoring raw bytes from the index blob so:
/// 1. Preceding unstaged shifts can never cause `git apply --reverse` to
///    offset-match identical lines at `old_start` instead of `new_start`.
/// 2. Non-UTF-8 files are restored byte-for-byte without lossy U+FFFD corruption.
/// 3. Stale patches whose index side has since changed are rejected.
fn reverse_apply_to_worktree(repo_path: &str, patch: &str) -> Result<()> {
    let mismatch_err = || {
        crate::error::GitnadoError::OperationFailed(
            "Hunk no longer matches working tree at expected line — refresh diff and retry"
                .to_string(),
        )
    };

    let file_patches = parse_unified_patch(patch)?;
    let repo = git2::Repository::open(repo_path)?;
    let index = repo.index()?;

    for fp in file_patches {
        // Case 1: Deleted file (`+++ /dev/null`) — verify path is absent AND still
        // present in the index with matching content, then restore exact raw blob bytes.
        if fp.new_rel.is_none() {
            let rel = fp.old_rel.as_deref().ok_or_else(|| {
                crate::error::GitnadoError::OperationFailed(
                    "Malformed patch: hunk header appeared before file path headers".to_string(),
                )
            })?;
            let full_path = validate_path_within_repo(Path::new(repo_path), rel)?;
            match std::fs::symlink_metadata(&full_path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                _ => return Err(mismatch_err()),
            }
            let entry = index.get_path(Path::new(rel), 0).ok_or_else(mismatch_err)?;
            let blob = repo.find_blob(entry.id)?;
            let index_lines = split_bytes_into_lines(blob.content());

            let mut covered_until = 0usize;
            for hunk in &fp.hunks {
                if hunk.new_count != 0 {
                    return Err(crate::error::GitnadoError::OperationFailed(
                        "Malformed patch: /dev/null target cannot have new lines".to_string(),
                    ));
                }
                if index_lines.is_empty() {
                    if hunk.old_count != 0 {
                        return Err(mismatch_err());
                    }
                    continue;
                }
                if hunk.old_count == 0
                    || hunk.old_start != covered_until + 1
                    || covered_until + hunk.old_count > index_lines.len()
                {
                    return Err(mismatch_err());
                }
                for (i, exp) in hunk.expected_old.iter().enumerate() {
                    let idx = hunk.old_start - 1 + i;
                    if !line_matches_expected(index_lines[idx], exp, false) {
                        return Err(mismatch_err());
                    }
                }
                covered_until += hunk.old_count;
            }
            if covered_until != index_lines.len() {
                return Err(mismatch_err());
            }
            if !index_lines.is_empty() {
                let last_hunk = fp.hunks.last().ok_or_else(mismatch_err)?;
                if last_hunk.old_no_trailing_newline == blob.content().ends_with(b"\n") {
                    return Err(mismatch_err());
                }
            }

            // Restore via `git checkout-index -- <rel>` (without `-f`) so Git
            // restores file modes (100755), symlinks (120000), core.autocrlf,
            // and smudge filters (LFS), while refusing to overwrite a recreated
            // file, dangling symlink, or conflicting untracked parent path.
            let output = create_command("git")
                .current_dir(repo_path)
                .args(["checkout-index", "--", rel])
                .output()
                .map_err(|e| {
                    crate::error::GitnadoError::OperationFailed(format!(
                        "Failed to run git checkout-index for '{}': {}",
                        rel, e
                    ))
                })?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(crate::error::GitnadoError::OperationFailed(format!(
                    "Failed to restore deleted file '{}': {}",
                    rel,
                    stderr.trim()
                )));
            }
            continue;
        }

        // Case 2: Existing working-tree file (`+++ b/<path>`)
        let rel = fp.new_rel.as_deref().unwrap();
        let index_rel = fp.old_rel.as_deref().unwrap_or(rel);
        if rel != index_rel {
            return Err(mismatch_err());
        }
        let full_path = validate_path_within_repo(Path::new(repo_path), rel)?;
        let sym_meta = std::fs::symlink_metadata(&full_path).map_err(|e| {
            crate::error::GitnadoError::OperationFailed(format!(
                "Failed to stat '{}' for hunk verification: {}",
                rel, e
            ))
        })?;

        let entry = index
            .get_path(Path::new(index_rel), 0)
            .ok_or_else(mismatch_err)?;
        let blob = repo.find_blob(entry.id)?;

        // Handle symlinks separately using `read_link` so we never follow
        // symlinks into their target or replace a symlink with a regular file.
        if sym_meta.file_type().is_symlink() || entry.mode == 0o120000 {
            if !sym_meta.file_type().is_symlink() || entry.mode != 0o120000 {
                return Err(mismatch_err());
            }
            let current_target = std::fs::read_link(&full_path).map_err(|e| {
                crate::error::GitnadoError::OperationFailed(format!(
                    "Failed to read symlink '{}' for hunk verification: {}",
                    rel, e
                ))
            })?;
            let current_target_str = current_target.to_string_lossy();
            let index_lines = split_bytes_into_lines(blob.content());
            let wt_lines = split_bytes_into_lines(current_target_str.as_bytes());
            for hunk in &fp.hunks {
                if hunk.old_count != index_lines.len() || hunk.new_count != wt_lines.len() {
                    return Err(mismatch_err());
                }
                if (!index_lines.is_empty()
                    && hunk.old_no_trailing_newline == blob.content().ends_with(b"\n"))
                    || (!wt_lines.is_empty()
                        && hunk.new_no_trailing_newline == current_target_str.ends_with('\n'))
                {
                    return Err(mismatch_err());
                }
                for (i, exp) in hunk.expected_old.iter().enumerate() {
                    if !line_matches_expected(index_lines[i], exp, false) {
                        return Err(mismatch_err());
                    }
                }
                for (i, exp) in hunk.expected_new.iter().enumerate() {
                    if !line_matches_expected(wt_lines[i], exp, false) {
                        return Err(mismatch_err());
                    }
                }
            }
            // Re-verify the symlink target immediately before replacing it.
            let latest_target = std::fs::read_link(&full_path).map_err(|_| mismatch_err())?;
            if latest_target != current_target {
                return Err(mismatch_err());
            }
            let output = create_command("git")
                .current_dir(repo_path)
                .args(["checkout-index", "-f", "--", rel])
                .output()
                .map_err(|e| {
                    crate::error::GitnadoError::OperationFailed(format!(
                        "Failed to restore symlink '{}': {}",
                        rel, e
                    ))
                })?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(crate::error::GitnadoError::OperationFailed(format!(
                    "Failed to restore symlink '{}': {}",
                    rel,
                    stderr.trim()
                )));
            }
            continue;
        }

        let orig_perms = sym_meta.permissions();
        let bytes = std::fs::read(&full_path).map_err(|e| {
            crate::error::GitnadoError::OperationFailed(format!(
                "Failed to read '{}' for hunk verification: {}",
                rel, e
            ))
        })?;
        let orig_trailing_newline = bytes.ends_with(b"\n");
        let mut file_lines: Vec<Vec<u8>> = split_bytes_into_lines(&bytes)
            .into_iter()
            .map(|l| l.to_vec())
            .collect();
        let orig_line_count = file_lines.len();
        let index_lines = split_bytes_into_lines(blob.content());

        // Collect live unstaged zero-context hunk headers per Git whitespace
        // mode (default, -w, -b, eol) so every change run in a hunk must match
        // an exact live change block within a single whitespace mode. This
        // rejects already-staged, realigned, and cross-hunk stale patches while
        // accepting patches from any UI whitespace setting.
        let mut live_mode_hunks: Vec<std::collections::HashSet<(usize, usize, usize, usize)>> =
            Vec::with_capacity(4);
        let mut default_diff_strips_cr = false;
        for (mode_idx, (ignore_ws, ignore_ws_change, ignore_ws_eol)) in [
            (false, false, false),
            (true, false, false),
            (false, true, false),
            (false, false, true),
        ]
        .into_iter()
        .enumerate()
        {
            let mut mode_hunks: std::collections::HashSet<(usize, usize, usize, usize)> =
                std::collections::HashSet::new();
            let mut diff_opts = git2::DiffOptions::new();
            diff_opts
                .pathspec(rel)
                .disable_pathspec_match(true)
                .context_lines(0)
                .interhunk_lines(0)
                .ignore_whitespace(ignore_ws)
                .ignore_whitespace_change(ignore_ws_change)
                .ignore_whitespace_eol(ignore_ws_eol);
            let live_diff = repo.diff_index_to_workdir(None, Some(&mut diff_opts))?;
            let mut line_cb = |_delta: git2::DiffDelta<'_>,
                               _hunk: Option<git2::DiffHunk<'_>>,
                               line: git2::DiffLine<'_>| {
                if mode_idx == 0 && line.origin() == '+' {
                    if let Some(new_lineno) = line.new_lineno() {
                        let idx = (new_lineno as usize).saturating_sub(1);
                        let terminated = idx + 1 < orig_line_count || orig_trailing_newline;
                        let filtered = line.content().strip_suffix(b"\n").unwrap_or(line.content());
                        if terminated
                            && idx < file_lines.len()
                            && file_lines[idx].ends_with(b"\r")
                            && !filtered.ends_with(b"\r")
                        {
                            default_diff_strips_cr = true;
                        }
                    }
                }
                true
            };
            let _ = live_diff.foreach(
                &mut |_, _| true,
                None,
                Some(&mut |_, live_hunk| {
                    mode_hunks.insert((
                        live_hunk.old_start() as usize,
                        live_hunk.old_lines() as usize,
                        live_hunk.new_start() as usize,
                        live_hunk.new_lines() as usize,
                    ));
                    true
                }),
                Some(&mut line_cb),
            );
            live_mode_hunks.push(mode_hunks);
        }

        // Detect when the working tree uses CRLF while the index stores LF
        // (e.g. core.autocrlf=true or eol=crlf) so restored `-old` lines keep
        // the working tree's EOL convention instead of introducing mixed EOLs.
        let non_final_wt_lines = if orig_trailing_newline {
            &file_lines[..]
        } else if !file_lines.is_empty() {
            &file_lines[..file_lines.len() - 1]
        } else {
            &[]
        };
        let non_final_index_lines = if blob.content().ends_with(b"\n") {
            &index_lines[..]
        } else if !index_lines.is_empty() {
            &index_lines[..index_lines.len() - 1]
        } else {
            &[]
        };
        let index_is_lf = if !non_final_index_lines.is_empty() {
            non_final_index_lines.iter().all(|l| !l.ends_with(b"\r"))
        } else {
            !index_lines.is_empty() && index_lines.iter().all(|l| !l.ends_with(b"\r"))
        };
        let worktree_uses_crlf = !non_final_wt_lines.is_empty()
            && non_final_wt_lines.iter().all(|l| l.ends_with(b"\r"))
            && index_is_lf;
        let wt_converts_crlf_to_lf = !non_final_wt_lines.is_empty()
            && non_final_wt_lines.iter().all(|l| !l.ends_with(b"\r"))
            && !non_final_index_lines.is_empty()
            && non_final_index_lines.iter().all(|l| l.ends_with(b"\r"));

        // Validate every hunk against BOTH the index (`-old`), the working tree
        // (`+new`), and the live unstaged diff in a single whitespace mode.
        let mut default_diff_new_ranges: Vec<(usize, usize)> = live_mode_hunks[0]
            .iter()
            .filter_map(|&(_, _, ns, nc)| (nc > 0).then_some((ns, ns + nc)))
            .collect();
        default_diff_new_ranges.sort_unstable();
        let mut seen_change_runs: std::collections::HashSet<(usize, usize, usize, usize)> =
            std::collections::HashSet::new();
        for hunk in &fp.hunks {
            for run in &hunk.change_runs {
                if !seen_change_runs.insert(*run) {
                    return Err(crate::error::GitnadoError::OperationFailed(
                        "Malformed patch: overlapping hunk ranges".to_string(),
                    ));
                }
            }
            if !hunk.change_runs.is_empty()
                && !live_mode_hunks
                    .iter()
                    .any(|mode_hunks| hunk.change_runs.iter().all(|run| mode_hunks.contains(run)))
            {
                return Err(mismatch_err());
            }

            if hunk.old_count > 0 {
                if hunk.old_start == 0 || (hunk.old_start - 1) + hunk.old_count > index_lines.len()
                {
                    return Err(mismatch_err());
                }
                let last_old_is_context = matches!(hunk.old_context_new_idx.last(), Some(Some(_)));
                if !last_old_is_context
                    && (hunk.old_start - 1) + hunk.old_count == index_lines.len()
                    && hunk.old_no_trailing_newline == blob.content().ends_with(b"\n")
                {
                    return Err(mismatch_err());
                }
                for (i, exp) in hunk.expected_old.iter().enumerate() {
                    let idx = hunk.old_start - 1 + i;
                    let idx_line = index_lines[idx];
                    if hunk.old_context_new_idx[i].is_some() {
                        // In ignoreWhitespace diffs, context lines are emitted
                        // from the worktree side and may differ from the index
                        // only in whitespace.
                        if !line_matches_expected(idx_line, exp, false)
                            && !anchor_matches(idx_line, exp.as_bytes())
                        {
                            return Err(mismatch_err());
                        }
                    } else if !line_matches_expected(idx_line, exp, false) {
                        return Err(mismatch_err());
                    }
                }
            } else if hunk.old_start > index_lines.len() {
                return Err(mismatch_err());
            }

            if hunk.new_count == 0 {
                if hunk.new_start > orig_line_count {
                    return Err(mismatch_err());
                }
                if hunk.new_start == 0 {
                    if file_lines.is_empty() {
                        if hunk.old_start != 1 || hunk.old_count != index_lines.len() {
                            return Err(mismatch_err());
                        }
                    } else {
                        if hunk.old_start != 1 || hunk.old_count >= index_lines.len() {
                            return Err(mismatch_err());
                        }
                        if !anchor_matches(&file_lines[0], index_lines[hunk.old_count]) {
                            return Err(mismatch_err());
                        }
                    }
                } else {
                    if hunk.old_start < 2 || hunk.old_start - 2 >= index_lines.len() {
                        return Err(mismatch_err());
                    }
                    if !anchor_matches(
                        &file_lines[hunk.new_start - 1],
                        index_lines[hunk.old_start - 2],
                    ) {
                        return Err(mismatch_err());
                    }
                    if hunk.new_start < orig_line_count {
                        let after_idx = hunk.old_start - 1 + hunk.old_count;
                        if after_idx >= index_lines.len()
                            || !anchor_matches(&file_lines[hunk.new_start], index_lines[after_idx])
                        {
                            return Err(mismatch_err());
                        }
                    }
                }
            } else {
                if hunk.new_start == 0 {
                    return Err(crate::error::GitnadoError::OperationFailed(
                        "Malformed hunk header: invalid +new_start".to_string(),
                    ));
                }
                let start_idx = hunk.new_start - 1;
                let end_idx = start_idx + hunk.expected_new.len();
                if end_idx > orig_line_count {
                    return Err(mismatch_err());
                }
                if end_idx == orig_line_count
                    && hunk.new_no_trailing_newline == orig_trailing_newline
                {
                    return Err(mismatch_err());
                }
                if !default_diff_strips_cr && hunk.old_count > 0 {
                    for (old_off, maybe_new_off) in hunk.old_context_new_idx.iter().enumerate() {
                        if let Some(new_off) = *maybe_new_off {
                            let old_idx = hunk.old_start - 1 + old_off;
                            let wt_idx = start_idx + new_off;
                            let wt_terminated =
                                wt_idx + 1 < orig_line_count || orig_trailing_newline;
                            if wt_terminated
                                && file_lines[wt_idx].ends_with(b"\r")
                                && !index_lines[old_idx].ends_with(b"\r")
                            {
                                let wt_lineno = wt_idx + 1;
                                let pos = default_diff_new_ranges
                                    .partition_point(|&(ns, _)| ns <= wt_lineno);
                                let in_default_diff =
                                    pos > 0 && wt_lineno < default_diff_new_ranges[pos - 1].1;
                                if !in_default_diff {
                                    default_diff_strips_cr = true;
                                    break;
                                }
                            }
                        }
                    }
                }
                for (i, exp) in hunk.expected_new.iter().enumerate() {
                    let wt_idx = start_idx + i;
                    let wt_terminated = wt_idx + 1 < orig_line_count || orig_trailing_newline;
                    if !line_matches_expected(
                        &file_lines[wt_idx],
                        exp,
                        wt_terminated && (worktree_uses_crlf || default_diff_strips_cr),
                    ) {
                        return Err(mismatch_err());
                    }
                }
            }
        }

        // Reject overlapping old-side (index) ranges across hunks in the same file.
        let mut old_ranges: Vec<(usize, usize)> = fp
            .hunks
            .iter()
            .map(|h| {
                if h.old_count == 0 {
                    (h.old_start, h.old_start)
                } else {
                    let s = h.old_start - 1;
                    (s, s + h.old_count)
                }
            })
            .collect();
        old_ranges.sort_unstable();
        let mut prev_old_end = 0usize;
        let mut prev_old_was_zero = false;
        for (old_start, old_end) in old_ranges {
            let is_zero = old_start == old_end;
            if old_start < prev_old_end
                || (is_zero && prev_old_was_zero && old_start == prev_old_end)
            {
                return Err(crate::error::GitnadoError::OperationFailed(
                    "Malformed patch: overlapping hunk ranges".to_string(),
                ));
            }
            prev_old_end = old_end;
            prev_old_was_zero = is_zero;
        }

        // Apply verified hunks directly in descending working-tree offset order
        // so earlier indices stay valid and no offset-matching can ever occur.
        let mut sorted_hunks: Vec<(&ParsedWorktreeHunk<'_>, usize, usize)> = fp
            .hunks
            .iter()
            .map(|h| {
                let (splice_start, splice_end) = if h.new_count == 0 {
                    (h.new_start, h.new_start)
                } else {
                    let s = h.new_start - 1;
                    (s, s + h.new_count)
                };
                (h, splice_start, splice_end)
            })
            .collect();
        sorted_hunks.sort_by_key(|&(_, splice_start, splice_end)| {
            std::cmp::Reverse((splice_start, splice_end))
        });

        let mut last_start = usize::MAX;
        let mut last_was_zero_len = false;
        let mut trailing_newline = orig_trailing_newline;

        for (hunk, splice_start, splice_end) in sorted_hunks {
            let is_zero_len = splice_start == splice_end;
            if splice_end > last_start
                || (is_zero_len && last_was_zero_len && splice_start == last_start)
            {
                return Err(crate::error::GitnadoError::OperationFailed(
                    "Malformed patch: overlapping hunk ranges".to_string(),
                ));
            }
            last_start = splice_start;
            last_was_zero_len = is_zero_len;

            let touches_eof = splice_end == orig_line_count;
            let last_line_is_context = matches!(
                hunk.old_context_new_idx.last(),
                Some(Some(n)) if *n + 1 == hunk.new_count
            );
            let restored_reaches_index_eof =
                hunk.old_count > 0 && (hunk.old_start - 1 + hunk.old_count) == index_lines.len();
            let next_trailing_newline = if touches_eof {
                if last_line_is_context {
                    trailing_newline
                } else if matches!(hunk.old_context_new_idx.last(), Some(Some(_))) {
                    // Final old line is a context line followed by trailing `+`
                    // additions, so that context line was newline-terminated in
                    // the worktree (and its exact bytes, including any `\r`,
                    // are preserved).
                    true
                } else if hunk.old_no_trailing_newline {
                    false
                } else if hunk.new_no_trailing_newline {
                    true
                } else if restored_reaches_index_eof && !blob.content().is_empty() {
                    blob.content().ends_with(b"\n")
                } else {
                    trailing_newline
                }
            } else {
                trailing_newline
            };

            // Only skip re-appending `\r` when the hunk exact-matched the
            // default (non-whitespace-ignoring) diff, has no CRLF context
            // lines, and carries `\r` on `+` lines while `-` lines have none
            // (i.e. an explicit LF->CRLF conversion, optionally combined with
            // content edits, with autocrlf off). Ignore-whitespace content
            // edits and autocrlf diffs keep the worktree's CRLF convention.
            let matched_default_diff = !hunk.change_runs.is_empty()
                && hunk
                    .change_runs
                    .iter()
                    .all(|run| live_mode_hunks[0].contains(run));
            let new_line_terminated =
                |i: usize| splice_start + i + 1 < orig_line_count || orig_trailing_newline;
            let old_line_terminated = |i: usize| {
                (hunk.old_start - 1 + i) + 1 < index_lines.len() || blob.content().ends_with(b"\n")
            };
            let has_crlf_context = hunk.expected_new.iter().enumerate().any(|(i, l)| {
                !hunk.new_is_addition[i] && new_line_terminated(i) && l.ends_with('\r')
            });
            let patch_converts_lf_to_crlf = matched_default_diff
                && !has_crlf_context
                && hunk.expected_new.iter().enumerate().any(|(i, l)| {
                    hunk.new_is_addition[i] && new_line_terminated(i) && l.ends_with('\r')
                })
                && !hunk.expected_old.iter().enumerate().any(|(i, l)| {
                    hunk.old_context_new_idx[i].is_none()
                        && old_line_terminated(i)
                        && l.ends_with('\r')
                });

            let restored: Vec<Vec<u8>> = if hunk.old_count == 0 {
                Vec::new()
            } else {
                (0..hunk.old_count)
                    .map(|i| {
                        if let Some(new_offset) = hunk.old_context_new_idx[i] {
                            // Preserve unchanged context line's exact working-tree bytes.
                            // If this line was previously the unterminated EOF line of
                            // the working tree and restoring deleted lines below it
                            // makes it an interior line again, restore `\r` when the
                            // index line or CRLF worktree convention expects CRLF.
                            let mut line = file_lines[splice_start + new_offset].clone();
                            let was_unterminated_eof = touches_eof
                                && !orig_trailing_newline
                                && splice_start + new_offset + 1 == orig_line_count;
                            if was_unterminated_eof
                                && i + 1 < hunk.old_count
                                && !line.ends_with(b"\r")
                                && ((!wt_converts_crlf_to_lf
                                    && index_lines[hunk.old_start - 1 + i].ends_with(b"\r"))
                                    || (worktree_uses_crlf && !patch_converts_lf_to_crlf))
                            {
                                line.push(b'\r');
                            }
                            line
                        } else {
                            let mut line = index_lines[hunk.old_start - 1 + i].to_vec();
                            let is_final_without_nl =
                                touches_eof && i + 1 == hunk.old_count && !next_trailing_newline;
                            if worktree_uses_crlf
                                && !patch_converts_lf_to_crlf
                                && !is_final_without_nl
                                && !line.ends_with(b"\r")
                            {
                                line.push(b'\r');
                            }
                            line
                        }
                    })
                    .collect()
            };

            if hunk.new_count == 0
                && touches_eof
                && !orig_trailing_newline
                && splice_start > 0
                && hunk.old_count > 0
                && !file_lines[splice_start - 1].ends_with(b"\r")
                && ((!wt_converts_crlf_to_lf && index_lines[hunk.old_start - 2].ends_with(b"\r"))
                    || (worktree_uses_crlf && !patch_converts_lf_to_crlf))
            {
                file_lines[splice_start - 1].push(b'\r');
            }

            file_lines.splice(splice_start..splice_end, restored);
            trailing_newline = next_trailing_newline;
        }

        let mut out = Vec::with_capacity(bytes.len());
        for (i, line) in file_lines.iter().enumerate() {
            if i > 0 {
                out.push(b'\n');
            }
            out.extend_from_slice(line);
        }
        if !file_lines.is_empty() && trailing_newline {
            out.push(b'\n');
        }

        // Write atomically via a same-directory temp file, preserving original
        // permissions and re-verifying the file has not changed concurrently.
        let parent_dir = full_path.parent().ok_or_else(|| {
            crate::error::GitnadoError::OperationFailed(format!(
                "Cannot determine parent directory for '{}'",
                rel
            ))
        })?;
        let mut tmp = tempfile::NamedTempFile::new_in(parent_dir).map_err(|e| {
            crate::error::GitnadoError::OperationFailed(format!(
                "Failed to create temp file for '{}': {}",
                rel, e
            ))
        })?;
        std::io::Write::write_all(&mut tmp, &out)?;
        std::fs::set_permissions(tmp.path(), orig_perms)?;
        let current_bytes = std::fs::read(&full_path).map_err(|e| {
            crate::error::GitnadoError::OperationFailed(format!(
                "Failed to re-verify '{}' before replacing: {}",
                rel, e
            ))
        })?;
        if current_bytes != bytes {
            return Err(mismatch_err());
        }
        tmp.persist(&full_path).map_err(|e| {
            crate::error::GitnadoError::OperationFailed(format!(
                "Failed to atomically replace '{}': {}",
                rel, e.error
            ))
        })?;
    }

    Ok(())
}

/// Revert one unstaged hunk of a file in the working tree, by index.
///
/// The working-tree counterpart of `stage_hunk_by_index`: the hunk is the
/// unstaged change (index -> working tree), so reverse-applying it to the
/// working tree puts that part of the file back to what the index has.
#[command]
pub async fn discard_hunk_by_index(path: String, file_path: String, hunk_index: u32) -> Result<()> {
    let file_hunks = get_file_hunks(path.clone(), file_path.clone(), false).await?;

    crate::utils::blocking_git(move || {
        let hunk = file_hunks
            .hunks
            .iter()
            .find(|h| h.index == hunk_index)
            .ok_or_else(|| {
                crate::error::GitnadoError::OperationFailed(format!(
                    "Hunk index {} not found for file {}",
                    hunk_index, file_path
                ))
            })?;
        reverse_apply_to_worktree(&path, &build_hunk_patch(&file_path, hunk))
    })
    .await
}

/// Unstage a specific hunk by index
///
/// Gets the staged hunks for a file, finds the one at the given index,
/// builds a patch, and applies it in reverse to unstage.
#[command]
pub async fn unstage_hunk_by_index(path: String, file_path: String, hunk_index: u32) -> Result<()> {
    // Get the staged hunks
    let file_hunks = get_file_hunks(path.clone(), file_path.clone(), true).await?;

    crate::utils::blocking_git(move || {
        let hunk = file_hunks
            .hunks
            .iter()
            .find(|h| h.index == hunk_index)
            .ok_or_else(|| {
                crate::error::GitnadoError::OperationFailed(format!(
                    "Hunk index {} not found for file {}",
                    hunk_index, file_path
                ))
            })?;

        let patch = build_hunk_patch(&file_path, hunk);
        apply_patch_to_index(&path, &patch, true)
    })
    .await
}

/// Stage specific lines from a diff
///
/// Takes a range of diff line numbers (0-indexed within the file's diff output)
/// and creates a patch containing only those lines.
#[command]
pub async fn stage_lines(
    path: String,
    file_path: String,
    start_line: u32,
    end_line: u32,
) -> Result<()> {
    // Get the unstaged hunks to find lines
    let file_hunks = get_file_hunks(path.clone(), file_path.clone(), false).await?;

    crate::utils::blocking_git(move || {
        // Collect all lines across all hunks with a global index
        let mut global_line_idx: u32 = 0;
        let mut selected_hunks: Vec<(IndexedDiffHunk, Vec<usize>)> = Vec::new();

        for hunk in &file_hunks.hunks {
            let mut selected_line_indices = Vec::new();
            for (local_idx, _line) in hunk.lines.iter().enumerate() {
                if global_line_idx >= start_line && global_line_idx <= end_line {
                    selected_line_indices.push(local_idx);
                }
                global_line_idx += 1;
            }
            if !selected_line_indices.is_empty() {
                selected_hunks.push((hunk.clone(), selected_line_indices));
            }
        }

        if selected_hunks.is_empty() {
            return Err(crate::error::GitnadoError::OperationFailed(
                "No lines found in the specified range".to_string(),
            ));
        }

        // Build a patch that includes only the selected lines
        // For lines not selected, we convert additions to nothing (skip them)
        // and deletions to context lines
        let mut patch = String::new();
        patch.push_str(&format!("--- a/{}\n", file_path));
        patch.push_str(&format!("+++ b/{}\n", file_path));

        for (hunk, selected_indices) in &selected_hunks {
            // Rebuild the hunk with only selected changes
            let mut hunk_body = String::new();
            let mut old_count: u32 = 0;
            let mut new_count: u32 = 0;

            for (idx, line) in hunk.lines.iter().enumerate() {
                let is_selected = selected_indices.contains(&idx);

                match line.line_type.as_str() {
                    "context" => {
                        push_diff_line(&mut hunk_body, ' ', &line.content);
                        old_count += 1;
                        new_count += 1;
                    }
                    "addition" if is_selected => {
                        push_diff_line(&mut hunk_body, '+', &line.content);
                        new_count += 1;
                    }
                    // Not-selected additions fall through to _ => {} (omitted)
                    "deletion" => {
                        if is_selected {
                            push_diff_line(&mut hunk_body, '-', &line.content);
                            old_count += 1;
                        } else {
                            // Not selected deletions become context lines
                            push_diff_line(&mut hunk_body, ' ', &line.content);
                            old_count += 1;
                            new_count += 1;
                        }
                    }
                    _ => {}
                }
            }

            // Write hunk header
            patch.push_str(&format!(
                "@@ -{},{} +{},{} @@\n",
                hunk.old_start, old_count, hunk.new_start, new_count
            ));

            patch.push_str(&hunk_body);
        }

        // Apply the patch
        let temp_dir = std::env::temp_dir();
        let patch_file = temp_dir.join(format!("gitnado_stage_lines_{}.patch", std::process::id()));

        let mut file = std::fs::File::create(&patch_file)?;
        file.write_all(patch.as_bytes())?;
        file.flush()?;
        drop(file);

        let output = create_command("git")
            .args(["apply", "--cached", "--unidiff-zero"])
            .arg(&patch_file)
            .current_dir(&path)
            .output()?;

        let _ = std::fs::remove_file(&patch_file);

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(crate::error::GitnadoError::OperationFailed(format!(
                "Failed to stage lines: {}",
                stderr
            )));
        }

        Ok(())
    })
    .await
}

#[cfg(test)]
mod tests {

    /// Discarding an untracked directory that IS (or holds) a repository must
    /// be refused. libgit2 does not descend into a directory holding .git, so
    /// a nested repo surfaces in the file list as one ordinary row — and
    /// discarding a row reads as "throw away my edit", not "destroy a repo".
    #[tokio::test]
    async fn test_discard_refuses_an_untracked_nested_repo() {
        let test_repo = TestRepo::with_initial_commit();
        let nested = test_repo.path.join("vendor/lib");
        std::fs::create_dir_all(&nested).unwrap();
        git2::Repository::init(&nested).unwrap();
        std::fs::write(nested.join("code.rs").as_path(), "fn main() {}").unwrap();

        let result = discard_changes(test_repo.path_str(), vec!["vendor/lib/".to_string()]).await;

        assert!(
            result.is_err(),
            "must refuse to discard a nested repository"
        );
        let msg = result.unwrap_err().to_string();
        assert!(
            msg.contains("git repository"),
            "the message must say why: {msg}"
        );
        assert!(
            nested.join(".git").exists(),
            "the nested repository must survive"
        );
    }
    /// The nested-repo refusal must be ALL-OR-NOTHING.
    ///
    /// The guard used to sit inside the deletion loop, so "Discard all
    /// selected" over ten rows deleted every entry up to the nested repo and
    /// then returned the error. Those entries were untracked — no object, no
    /// reflog, no trash — while the message the user read ("would destroy its
    /// history") says nothing happened, and the frontend's error branch does
    /// not reload the list, so rows for deleted files stayed on screen.
    #[tokio::test]
    async fn test_discard_refusing_a_nested_repo_deletes_nothing_at_all() {
        let test_repo = TestRepo::with_initial_commit();

        // A tracked file with an unstaged edit, selected FIRST — the tracked
        // restore also runs before the deletion loop, and it is just as
        // destructive (the edit exists in no git object).
        test_repo.create_file("README.md", "my unsaved edit");

        // Untracked entries, one of them before the nested repo and one after.
        test_repo.create_file("first.txt", "first");
        test_repo.create_file("second.txt", "second");
        let nested = test_repo.path.join("vendor/lib");
        std::fs::create_dir_all(&nested).unwrap();
        git2::Repository::init(&nested).unwrap();
        test_repo.create_file("last.txt", "last");

        let result = discard_changes(
            test_repo.path_str(),
            vec![
                "README.md".to_string(),
                "first.txt".to_string(),
                "second.txt".to_string(),
                "vendor/lib".to_string(),
                "last.txt".to_string(),
            ],
        )
        .await;

        let err = result.expect_err("must refuse the whole batch");
        let msg = err.to_string();
        assert!(
            msg.contains("git repository"),
            "the message must say why: {msg}"
        );
        assert!(
            msg.contains("Nothing was discarded"),
            "the message must state that the batch was refused whole: {msg}"
        );
        assert!(
            msg.contains("Clean Working Directory"),
            "the message must point at the in-app dialog that can do this, \
             not at a terminal: {msg}"
        );

        // Every selected entry survives, in its pre-call state.
        assert_eq!(
            std::fs::read_to_string(test_repo.path.join("README.md")).unwrap(),
            "my unsaved edit",
            "the tracked file must not be restored either"
        );
        for name in ["first.txt", "second.txt", "last.txt"] {
            assert!(
                test_repo.path.join(name).exists(),
                "{name} was deleted before the refusal — untracked, so unrecoverable"
            );
        }
        assert!(
            nested.join(".git").exists(),
            "the nested repository must survive"
        );
    }

    /// A nested repo anywhere in the selection blocks it, even when every
    /// entry before it is a plain file the loop would have removed happily.
    #[tokio::test]
    async fn test_discard_refuses_when_the_nested_repo_is_nested_deeper() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_file("a.txt", "a");
        let deep = test_repo.path.join("build/vendor/lib");
        std::fs::create_dir_all(&deep).unwrap();
        git2::Repository::init(&deep).unwrap();

        let err = discard_changes(
            test_repo.path_str(),
            vec!["a.txt".to_string(), "build".to_string()],
        )
        .await
        .expect_err("a repo at any depth must block the batch");
        assert!(err.to_string().contains("git repository"));
        assert!(
            test_repo.path.join("a.txt").exists(),
            "the earlier entry must not have been deleted"
        );
        assert!(deep.join(".git").exists());
    }

    use super::*;
    use crate::test_utils::TestRepo;

    #[tokio::test]
    async fn reviewed_discard_checks_every_path_before_writing() {
        let repo = TestRepo::with_initial_commit();
        std::fs::create_dir(repo.path.join("dir")).unwrap();
        assert_eq!(
            review_stamps(
                repo.path_str(),
                vec!["dir".into(), "README.md/child".into()]
            )
            .await
            .unwrap(),
            vec![None, None]
        );
        assert!(
            discard_reviewed_changes(repo.path_str(), vec!["dir".into()], vec!["old".into()])
                .await
                .is_err()
        );
        repo.create_file("README.md", "edited");
        repo.create_file("new", "first");
        let paths = vec!["README.md".to_string(), "new".to_string()];
        let stamps: Vec<_> = review_stamps(repo.path_str(), paths.clone())
            .await
            .unwrap()
            .into_iter()
            .map(Option::unwrap)
            .collect();
        repo.create_file("new", "later");
        for expected in [vec![], stamps.clone()] {
            assert!(
                discard_reviewed_changes(repo.path_str(), paths.clone(), expected)
                    .await
                    .is_err()
            );
            assert_eq!(
                std::fs::read_to_string(repo.path.join("README.md")).unwrap(),
                "edited"
            );
            assert_eq!(
                std::fs::read_to_string(repo.path.join("new")).unwrap(),
                "later"
            );
        }
        repo.create_file("new", "first");
        discard_reviewed_changes(repo.path_str(), paths, stamps)
            .await
            .unwrap();
        assert!(!repo.path.join("new").exists());
        assert_eq!(
            std::fs::read_to_string(repo.path.join("README.md")).unwrap(),
            "# Test Repo"
        );
    }

    #[tokio::test]
    async fn reviewed_discard_detects_index_changes_and_recreated_files() {
        let repo = TestRepo::with_initial_commit();
        let paths = vec!["README.md".to_string()];
        let stamp = || review_stamps(repo.path_str(), paths.clone());
        repo.create_file("README.md", "edited");
        let before = stamp().await.unwrap();
        stage_files(repo.path_str(), paths.clone()).await.unwrap();
        assert_ne!(before, stamp().await.unwrap());
        std::fs::remove_file(repo.path.join("README.md")).unwrap();
        let missing = stamp().await.unwrap()[0].clone().unwrap();
        repo.create_file("README.md", "restored");
        assert!(
            discard_reviewed_changes(repo.path_str(), paths.clone(), vec![missing])
                .await
                .is_err()
        );
        assert_eq!(
            review_stamps(
                repo.path_str(),
                vec![".".into(), "../outside".into(), "absent".into()]
            )
            .await
            .unwrap(),
            vec![None, None, None]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn reviewed_discard_detects_retargeted_links() {
        let repo = TestRepo::with_initial_commit();
        let link = repo.path.join("link");
        let paths = vec!["link".to_string()];
        std::os::unix::fs::symlink("README.md", &link).unwrap();
        let stamp = review_stamps(repo.path_str(), paths.clone()).await.unwrap()[0]
            .clone()
            .unwrap();
        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("other", &link).unwrap();
        assert!(
            discard_reviewed_changes(repo.path_str(), paths, vec![stamp])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn test_discard_changes_modified_tracked_file() {
        let repo = TestRepo::with_initial_commit();

        // Modify an existing tracked file
        repo.create_file("README.md", "Modified content");

        // Verify file is modified
        let content = std::fs::read_to_string(repo.path.join("README.md")).unwrap();
        assert_eq!(content, "Modified content");

        // Discard changes
        let result = discard_changes(repo.path_str(), vec!["README.md".to_string()]).await;

        assert!(result.is_ok());

        // File should be restored to original content
        let content = std::fs::read_to_string(repo.path.join("README.md")).unwrap();
        assert_eq!(content, "# Test Repo");
    }

    #[tokio::test]
    async fn test_discard_changes_untracked_file() {
        let repo = TestRepo::with_initial_commit();

        // Create an untracked file
        repo.create_file("untracked.txt", "Untracked content");

        // Verify file exists
        assert!(repo.path.join("untracked.txt").exists());

        // Discard changes (should delete the file)
        let result = discard_changes(repo.path_str(), vec!["untracked.txt".to_string()]).await;

        assert!(result.is_ok());

        // File should be deleted
        assert!(!repo.path.join("untracked.txt").exists());
    }

    #[tokio::test]
    async fn test_discard_changes_staged_new_file() {
        let repo = TestRepo::with_initial_commit();

        // Create and stage a new file (not yet committed)
        repo.create_file("newfile.txt", "New file content");
        repo.stage_file("newfile.txt");

        // Verify file is staged
        let git_repo = repo.repo();
        let index = git_repo.index().unwrap();
        assert!(index.get_path(Path::new("newfile.txt"), 0).is_some());

        // Discard changes - this should restore from index since file is staged
        // but the working tree file should match the staged version
        let result = discard_changes(repo.path_str(), vec!["newfile.txt".to_string()]).await;

        assert!(result.is_ok());

        // File should still exist (it's in the index)
        assert!(repo.path.join("newfile.txt").exists());
    }

    #[tokio::test]
    async fn test_discard_changes_deleted_tracked_file() {
        let repo = TestRepo::with_initial_commit();

        // Delete a tracked file
        std::fs::remove_file(repo.path.join("README.md")).unwrap();

        // Verify file is deleted
        assert!(!repo.path.join("README.md").exists());

        // Discard changes (should restore the file)
        let result = discard_changes(repo.path_str(), vec!["README.md".to_string()]).await;

        assert!(result.is_ok());

        // File should be restored
        assert!(repo.path.join("README.md").exists());
        let content = std::fs::read_to_string(repo.path.join("README.md")).unwrap();
        assert_eq!(content, "# Test Repo");
    }

    #[tokio::test]
    async fn test_discard_changes_untracked_directory() {
        let repo = TestRepo::with_initial_commit();

        // Create an untracked directory with files
        repo.create_file("untracked_dir/file1.txt", "Content 1");
        repo.create_file("untracked_dir/file2.txt", "Content 2");

        // Verify directory exists
        assert!(repo.path.join("untracked_dir").exists());
        assert!(repo.path.join("untracked_dir").is_dir());

        // Discard changes (should delete the directory)
        let result = discard_changes(repo.path_str(), vec!["untracked_dir".to_string()]).await;

        assert!(result.is_ok());

        // Directory should be deleted
        assert!(!repo.path.join("untracked_dir").exists());
    }

    #[tokio::test]
    async fn test_discard_changes_multiple_files() {
        let repo = TestRepo::with_initial_commit();

        // Create various changes
        repo.create_file("README.md", "Modified readme");
        repo.create_file("untracked.txt", "Untracked");
        repo.create_file("another.txt", "Another file");
        repo.stage_file("another.txt");

        // Discard all changes
        let result = discard_changes(
            repo.path_str(),
            vec!["README.md".to_string(), "untracked.txt".to_string()],
        )
        .await;

        assert!(result.is_ok());

        // README should be restored
        let content = std::fs::read_to_string(repo.path.join("README.md")).unwrap();
        assert_eq!(content, "# Test Repo");

        // Untracked file should be deleted
        assert!(!repo.path.join("untracked.txt").exists());

        // Staged file should still exist (wasn't in discard list)
        assert!(repo.path.join("another.txt").exists());
    }

    #[tokio::test]
    async fn test_discard_changes_rejects_path_outside_repo() {
        let repo = TestRepo::with_initial_commit();

        // A path that is in neither the index nor HEAD is classified untracked,
        // which is the branch that DELETES. Without containment validation the
        // traversal would escape the repo and remove an unrelated directory.
        let outside = repo.path.parent().unwrap().join("outside-victim.txt");
        std::fs::write(&outside, "must survive").unwrap();

        let result =
            discard_changes(repo.path_str(), vec!["../outside-victim.txt".to_string()]).await;

        assert!(result.is_err(), "traversing path must be rejected");
        assert!(
            outside.exists(),
            "file outside the repository must not be deleted"
        );

        std::fs::remove_file(&outside).ok();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_write_file_content_refuses_dangling_symlink_escape() {
        let repo = TestRepo::with_initial_commit();
        let outside = tempfile::tempdir().unwrap();
        let victim = outside.path().join("created-by-write.txt");
        std::os::unix::fs::symlink(&victim, repo.path.join("link.txt")).unwrap();

        let result = write_file_content(
            repo.path_str(),
            "link.txt".to_string(),
            "escaped".to_string(),
            None,
        )
        .await;

        assert!(
            result.is_err(),
            "write through a dangling symlink must fail"
        );
        assert!(
            !victim.exists(),
            "no file may be created outside the repository"
        );
    }

    #[tokio::test]
    async fn test_get_file_hunks_does_not_glob_match_sibling() {
        let repo = TestRepo::with_initial_commit();
        repo.create_file("a[1].txt", "original bracket");
        repo.create_file("a1.txt", "original plain");
        repo.stage_file("a[1].txt");
        repo.stage_file("a1.txt");
        repo.create_commit("add both", &[]);

        repo.create_file("a[1].txt", "modified bracket");
        repo.create_file("a1.txt", "UNSAVED WORK");

        let hunks = get_file_hunks(repo.path_str(), "a[1].txt".to_string(), false)
            .await
            .unwrap();
        assert_eq!(
            (hunks.total_additions, hunks.total_deletions),
            (1, 1),
            "the hunks for a[1].txt must not include the changes to a1.txt"
        );
    }

    #[tokio::test]
    async fn test_discard_changes_does_not_glob_match_sibling() {
        let repo = TestRepo::with_initial_commit();

        // `a[1].txt` is a legitimate filename, but it is also a pathspec that
        // matches `a1.txt`. Discarding the former must not restore the latter.
        repo.create_file("a[1].txt", "original bracket");
        repo.create_file("a1.txt", "original plain");
        repo.stage_file("a[1].txt");
        repo.stage_file("a1.txt");
        repo.create_commit("add both", &[]);

        repo.create_file("a[1].txt", "modified bracket");
        repo.create_file("a1.txt", "UNSAVED WORK");

        let result = discard_changes(repo.path_str(), vec!["a[1].txt".to_string()]).await;
        assert!(result.is_ok());

        assert_eq!(
            std::fs::read_to_string(repo.path.join("a[1].txt")).unwrap(),
            "original bracket",
            "the named file should be restored"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("a1.txt")).unwrap(),
            "UNSAVED WORK",
            "a file that merely glob-matches must be left untouched"
        );
    }

    #[tokio::test]
    async fn test_get_status_shows_untracked() {
        let repo = TestRepo::with_initial_commit();

        // Create an untracked file
        repo.create_file("untracked.txt", "Content");

        let result = get_status(repo.path_str()).await;
        assert!(result.is_ok());

        let entries = result.unwrap();
        let untracked = entries.iter().find(|e| e.path == "untracked.txt");
        assert!(untracked.is_some());
        assert_eq!(untracked.unwrap().status, FileStatus::Untracked);
        assert!(!untracked.unwrap().is_staged);
    }

    #[tokio::test]
    async fn test_get_status_shows_modified() {
        let repo = TestRepo::with_initial_commit();

        // Modify a tracked file
        repo.create_file("README.md", "Modified");

        let result = get_status(repo.path_str()).await;
        assert!(result.is_ok());

        let entries = result.unwrap();
        let modified = entries.iter().find(|e| e.path == "README.md");
        assert!(modified.is_some());
        assert_eq!(modified.unwrap().status, FileStatus::Modified);
        assert!(!modified.unwrap().is_staged);
    }

    // Regression test for "File 'X' not found in diff" error.
    //
    // Sequence: a file is rewritten with identical content (common after
    // checkout/rebase/merge or build steps that touch files). libgit2's
    // status then flags it "racy-modified" on stat alone. Previously
    // get_status returned the entry, the UI rendered it as "M", and
    // clicking it triggered get_file_diff — which found nothing in the
    // content-diff and errored out.
    //
    // With update_index(true) on StatusOptions, libgit2 refreshes the
    // stat info and the entry drops out of status. The UI never sees it.
    #[tokio::test]
    async fn test_get_status_drops_stat_stale_entries() {
        let repo = TestRepo::with_initial_commit();

        // Rewrite README.md with the exact content committed by
        // with_initial_commit(). This bumps mtime without changing content.
        repo.create_file("README.md", "# Test Repo");

        let entries = get_status(repo.path_str()).await.unwrap();
        let entry = entries.iter().find(|e| e.path == "README.md");

        assert!(
            entry.is_none(),
            "Stat-stale entry should not appear in status (content matches index); got {:?}",
            entry
        );
    }

    // Companion test: if the status layer misbehaves and a stat-stale
    // entry ever leaks through, get_file_diff must not panic. It may
    // return an "not found in diff" error (the frontend handles that
    // explicitly for the "fully-staged hunk" case), but it must not
    // surface as an unhandled exception.
    #[tokio::test]
    async fn test_get_file_diff_stat_stale_is_handled() {
        use crate::commands::diff::get_file_diff;

        let repo = TestRepo::with_initial_commit();
        repo.create_file("README.md", "# Test Repo");

        let result = get_file_diff(
            repo.path_str(),
            "README.md".to_string(),
            Some(false),
            None,
            None,
            None,
        )
        .await;

        // Either Ok (file has no real changes, returned as empty diff via
        // fallback) or Err (the explicit "not found in diff" path). Must
        // not panic or produce a non-Gitnado error.
        match result {
            Ok(_) => {}
            Err(crate::error::GitnadoError::OperationFailed(msg)) => {
                assert!(
                    msg.contains("not found in diff"),
                    "Unexpected error message: {}",
                    msg
                );
            }
            Err(e) => panic!("Unexpected error variant: {:?}", e),
        }
    }

    #[tokio::test]
    async fn test_stage_and_unstage_files() {
        let repo = TestRepo::with_initial_commit();

        // Create and stage a file
        repo.create_file("new.txt", "Content");

        let result = stage_files(repo.path_str(), vec!["new.txt".to_string()]).await;
        assert!(result.is_ok());

        // Verify file is staged
        let status = get_status(repo.path_str()).await.unwrap();
        let staged = status.iter().find(|e| e.path == "new.txt" && e.is_staged);
        assert!(staged.is_some());

        // Unstage the file
        let result = unstage_files(repo.path_str(), vec!["new.txt".to_string()]).await;
        assert!(result.is_ok());

        // Verify file is no longer staged
        let status = get_status(repo.path_str()).await.unwrap();
        let staged = status.iter().find(|e| e.path == "new.txt" && e.is_staged);
        assert!(staged.is_none());
    }

    #[tokio::test]
    async fn test_unstage_files_does_not_glob_match_sibling() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "add metacharacter paths",
            &[
                ("a[1].txt", "original bracket\n"),
                ("a1.txt", "original sibling\n"),
            ],
        );
        repo.create_file("a[1].txt", "modified bracket\n");
        repo.create_file("a1.txt", "modified sibling\n");
        repo.stage_file("a[1].txt");
        repo.stage_file("a1.txt");

        unstage_files(repo.path_str(), vec!["a[1].txt".to_string()])
            .await
            .unwrap();

        let git_repo = repo.repo();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        let head_tree = head.tree().unwrap();
        let index = git_repo.index().unwrap();
        assert_eq!(
            index.get_path(Path::new("a[1].txt"), 0).unwrap().id,
            head_tree.get_path(Path::new("a[1].txt")).unwrap().id()
        );
        assert_ne!(
            index.get_path(Path::new("a1.txt"), 0).unwrap().id,
            head_tree.get_path(Path::new("a1.txt")).unwrap().id(),
            "unstaging a[1].txt must leave a1.txt staged"
        );
    }

    #[tokio::test]
    async fn test_get_file_hunks_unstaged() {
        let repo = TestRepo::with_initial_commit();

        // Modify the tracked file to create a diff
        repo.create_file("README.md", "# Test Repo\nNew line added\n");

        let result = get_file_hunks(repo.path_str(), "README.md".to_string(), false).await;
        assert!(result.is_ok());

        let file_hunks = result.unwrap();
        assert_eq!(file_hunks.file_path, "README.md");
        assert!(!file_hunks.hunks.is_empty());
        assert_eq!(file_hunks.hunks[0].index, 0);
        assert!(!file_hunks.hunks[0].is_staged);
        assert!(file_hunks.total_additions > 0 || file_hunks.total_deletions > 0);
    }

    #[tokio::test]
    async fn test_get_file_hunks_staged() {
        let repo = TestRepo::with_initial_commit();

        // Modify and stage the file
        repo.create_file("README.md", "# Modified Repo\n");
        repo.stage_file("README.md");

        let result = get_file_hunks(repo.path_str(), "README.md".to_string(), true).await;
        assert!(result.is_ok());

        let file_hunks = result.unwrap();
        assert_eq!(file_hunks.file_path, "README.md");
        assert!(!file_hunks.hunks.is_empty());
        assert!(file_hunks.hunks[0].is_staged);
    }

    #[tokio::test]
    async fn test_get_file_hunks_multiple_hunks() {
        let repo = TestRepo::with_initial_commit();

        // Create a file with multiple lines
        let original_content = (1..=20)
            .map(|i| format!("line {}", i))
            .collect::<Vec<_>>()
            .join("\n");
        repo.create_commit("Add multiline file", &[("multi.txt", &original_content)]);

        // Modify lines at the beginning and end to create multiple hunks
        let mut lines: Vec<String> = (1..=20).map(|i| format!("line {}", i)).collect();
        lines[0] = "modified line 1".to_string();
        lines[19] = "modified line 20".to_string();
        let modified_content = lines.join("\n");
        repo.create_file("multi.txt", &modified_content);

        let result = get_file_hunks(repo.path_str(), "multi.txt".to_string(), false).await;
        assert!(result.is_ok());

        let file_hunks = result.unwrap();
        // Should have at least one hunk (may be 1 or 2 depending on context overlap)
        assert!(!file_hunks.hunks.is_empty());

        // Verify hunk indices are sequential
        for (i, hunk) in file_hunks.hunks.iter().enumerate() {
            assert_eq!(hunk.index, i as u32);
        }
    }

    #[tokio::test]
    async fn test_get_file_hunks_no_changes() {
        let repo = TestRepo::with_initial_commit();

        // No modifications - should return empty hunks
        let result = get_file_hunks(repo.path_str(), "README.md".to_string(), false).await;
        assert!(result.is_ok());

        let file_hunks = result.unwrap();
        assert!(file_hunks.hunks.is_empty());
        assert_eq!(file_hunks.total_additions, 0);
        assert_eq!(file_hunks.total_deletions, 0);
    }

    #[tokio::test]
    async fn test_get_file_hunks_line_types() {
        let repo = TestRepo::with_initial_commit();

        // Create a file with known content
        repo.create_commit("Add test file", &[("test.txt", "line1\nline2\nline3\n")]);

        // Modify to have additions and deletions
        repo.create_file("test.txt", "line1\nmodified_line2\nline3\nnew_line4\n");

        let result = get_file_hunks(repo.path_str(), "test.txt".to_string(), false).await;
        assert!(result.is_ok());

        let file_hunks = result.unwrap();
        assert!(!file_hunks.hunks.is_empty());

        // Check that lines have proper types
        let hunk = &file_hunks.hunks[0];
        let has_addition = hunk.lines.iter().any(|l| l.line_type == "addition");
        let has_deletion = hunk.lines.iter().any(|l| l.line_type == "deletion");
        let has_context = hunk.lines.iter().any(|l| l.line_type == "context");

        assert!(has_addition, "Should have additions");
        assert!(has_deletion, "Should have deletions");
        assert!(has_context, "Should have context lines");
    }

    #[tokio::test]
    async fn test_stage_hunk_by_index() {
        let repo = TestRepo::with_initial_commit();

        // Create a file and commit it
        repo.create_commit("Add test file", &[("test.txt", "line1\nline2\nline3\n")]);

        // Modify the file
        repo.create_file("test.txt", "modified_line1\nline2\nline3\n");

        // Get the hunks first
        let hunks = get_file_hunks(repo.path_str(), "test.txt".to_string(), false)
            .await
            .unwrap();
        assert!(!hunks.hunks.is_empty());

        // Stage the first hunk by index
        let result = stage_hunk_by_index(repo.path_str(), "test.txt".to_string(), 0).await;
        assert!(result.is_ok(), "Failed to stage hunk: {:?}", result.err());

        // Verify the file is now partially staged - check staged hunks
        let staged_hunks = get_file_hunks(repo.path_str(), "test.txt".to_string(), true)
            .await
            .unwrap();
        assert!(
            !staged_hunks.hunks.is_empty(),
            "Should have staged hunks after staging"
        );
    }

    #[tokio::test]
    async fn test_unstage_hunk_by_index() {
        let repo = TestRepo::with_initial_commit();

        // Create a file and commit it
        repo.create_commit("Add test file", &[("test.txt", "line1\nline2\nline3\n")]);

        // Modify and stage the file completely
        repo.create_file("test.txt", "modified_line1\nline2\nline3\n");
        repo.stage_file("test.txt");

        // Get staged hunks
        let staged_hunks = get_file_hunks(repo.path_str(), "test.txt".to_string(), true)
            .await
            .unwrap();
        assert!(!staged_hunks.hunks.is_empty());

        // Unstage the first hunk
        let result = unstage_hunk_by_index(repo.path_str(), "test.txt".to_string(), 0).await;
        assert!(result.is_ok(), "Failed to unstage hunk: {:?}", result.err());

        // Verify no staged hunks remain
        let remaining_staged = get_file_hunks(repo.path_str(), "test.txt".to_string(), true)
            .await
            .unwrap();
        assert!(
            remaining_staged.hunks.is_empty(),
            "Should have no staged hunks after unstaging"
        );
    }

    #[tokio::test]
    async fn test_stage_hunk_by_index_invalid_index() {
        let repo = TestRepo::with_initial_commit();

        // Modify a file
        repo.create_file("README.md", "Modified content\n");

        // Try to stage with an invalid index
        let result = stage_hunk_by_index(repo.path_str(), "README.md".to_string(), 999).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_stage_lines_basic() {
        let repo = TestRepo::with_initial_commit();

        // Create a file with known content
        repo.create_commit(
            "Add test file",
            &[("test.txt", "line1\nline2\nline3\nline4\n")],
        );

        // Modify multiple lines
        repo.create_file("test.txt", "modified_line1\nline2\nmodified_line3\nline4\n");

        // Get hunks to find the line range
        let hunks = get_file_hunks(repo.path_str(), "test.txt".to_string(), false)
            .await
            .unwrap();
        assert!(!hunks.hunks.is_empty());

        // Stage all lines in the first hunk
        let total_lines: u32 = hunks.hunks.iter().map(|h| h.lines.len() as u32).sum();
        let result = stage_lines(
            repo.path_str(),
            "test.txt".to_string(),
            0,
            total_lines.saturating_sub(1),
        )
        .await;
        assert!(result.is_ok(), "Failed to stage lines: {:?}", result.err());
    }

    #[tokio::test]
    async fn test_stage_lines_invalid_range() {
        let repo = TestRepo::with_initial_commit();

        // No modifications
        let result = stage_lines(repo.path_str(), "README.md".to_string(), 1000, 2000).await;

        // Should fail since there are no hunks/lines to select
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_build_hunk_patch() {
        let hunk = IndexedDiffHunk {
            index: 0,
            old_start: 1,
            old_lines: 3,
            new_start: 1,
            new_lines: 3,
            header: "@@ -1,3 +1,3 @@".to_string(),
            lines: vec![
                HunkDiffLine {
                    line_type: "deletion".to_string(),
                    content: "old line\n".to_string(),
                    old_line_number: Some(1),
                    new_line_number: None,
                },
                HunkDiffLine {
                    line_type: "addition".to_string(),
                    content: "new line\n".to_string(),
                    old_line_number: None,
                    new_line_number: Some(1),
                },
                HunkDiffLine {
                    line_type: "context".to_string(),
                    content: "unchanged\n".to_string(),
                    old_line_number: Some(2),
                    new_line_number: Some(2),
                },
            ],
            is_staged: false,
        };

        let patch = build_hunk_patch("test.txt", &hunk);
        assert!(patch.contains("--- a/test.txt"));
        assert!(patch.contains("+++ b/test.txt"));
        assert!(patch.contains("@@ -1,3 +1,3 @@"));
        assert!(patch.contains("-old line"));
        assert!(patch.contains("+new line"));
        assert!(patch.contains(" unchanged"));
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_sort_by_name() {
        let repo = TestRepo::with_initial_commit();

        // Create files with different names
        repo.create_file("charlie.txt", "C");
        repo.create_file("alpha.txt", "A");
        repo.create_file("bravo.txt", "B");

        let result = get_sorted_file_status(repo.path_str(), "name".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.files.len(), 3);
        assert_eq!(sorted.total_count, 3);
        assert_eq!(sorted.untracked_count, 3);

        // Files should be sorted alphabetically
        assert_eq!(sorted.files[0].filename, "alpha.txt");
        assert_eq!(sorted.files[1].filename, "bravo.txt");
        assert_eq!(sorted.files[2].filename, "charlie.txt");
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_sort_by_name_desc() {
        let repo = TestRepo::with_initial_commit();

        repo.create_file("alpha.txt", "A");
        repo.create_file("bravo.txt", "B");
        repo.create_file("charlie.txt", "C");

        let result = get_sorted_file_status(
            repo.path_str(),
            "name".to_string(),
            Some("desc".to_string()),
            false,
        )
        .await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.files[0].filename, "charlie.txt");
        assert_eq!(sorted.files[1].filename, "bravo.txt");
        assert_eq!(sorted.files[2].filename, "alpha.txt");
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_sort_by_extension() {
        let repo = TestRepo::with_initial_commit();

        repo.create_file("file.rs", "rust");
        repo.create_file("file.js", "javascript");
        repo.create_file("file.ts", "typescript");

        let result =
            get_sorted_file_status(repo.path_str(), "extension".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.files.len(), 3);

        // Should be sorted by extension: js, rs, ts
        assert_eq!(sorted.files[0].extension, Some("js".to_string()));
        assert_eq!(sorted.files[1].extension, Some("rs".to_string()));
        assert_eq!(sorted.files[2].extension, Some("ts".to_string()));
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_sort_by_status() {
        let repo = TestRepo::with_initial_commit();

        // Create an untracked file (status: untracked)
        repo.create_file("new_file.txt", "new");

        // Modify a tracked file (status: modified)
        repo.create_file("README.md", "Modified");

        let result =
            get_sorted_file_status(repo.path_str(), "status".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.total_count, 2);

        // Modified should come before untracked in status sort
        assert_eq!(sorted.files[0].status, "modified");
        assert_eq!(sorted.files[1].status, "untracked");
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_sort_by_path() {
        let repo = TestRepo::with_initial_commit();

        repo.create_file("src/main.rs", "main");
        repo.create_file("docs/readme.md", "docs");
        repo.create_file("test.txt", "test");

        let result = get_sorted_file_status(repo.path_str(), "path".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.files.len(), 3);

        // Empty directory (root) comes first, then "docs", then "src"
        assert_eq!(sorted.files[0].directory, "");
        assert_eq!(sorted.files[1].directory, "docs");
        assert_eq!(sorted.files[2].directory, "src");
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_group_by_directory() {
        let repo = TestRepo::with_initial_commit();

        repo.create_file("src/b.rs", "b");
        repo.create_file("src/a.rs", "a");
        repo.create_file("docs/z.md", "z");
        repo.create_file("docs/a.md", "a");

        let result = get_sorted_file_status(repo.path_str(), "name".to_string(), None, true).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.files.len(), 4);

        // Should be grouped by directory, then sorted by name within each group
        assert_eq!(sorted.files[0].directory, "docs");
        assert_eq!(sorted.files[0].filename, "a.md");
        assert_eq!(sorted.files[1].directory, "docs");
        assert_eq!(sorted.files[1].filename, "z.md");
        assert_eq!(sorted.files[2].directory, "src");
        assert_eq!(sorted.files[2].filename, "a.rs");
        assert_eq!(sorted.files[3].directory, "src");
        assert_eq!(sorted.files[3].filename, "b.rs");
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_counts() {
        let repo = TestRepo::with_initial_commit();

        // Create and stage a new file
        repo.create_file("staged.txt", "staged content");
        repo.stage_file("staged.txt");

        // Modify a tracked file (unstaged)
        repo.create_file("README.md", "modified");

        // Create an untracked file
        repo.create_file("untracked.txt", "untracked");

        let result = get_sorted_file_status(repo.path_str(), "name".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert!(sorted.staged_count >= 1);
        assert!(sorted.unstaged_count >= 1);
        assert!(sorted.untracked_count >= 1);
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_enriched_metadata() {
        let repo = TestRepo::with_initial_commit();

        repo.create_file("src/utils/helper.rs", "helper content");

        let result = get_sorted_file_status(repo.path_str(), "name".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.files.len(), 1);

        let entry = &sorted.files[0];
        assert_eq!(entry.path, "src/utils/helper.rs");
        assert_eq!(entry.filename, "helper.rs");
        assert_eq!(entry.directory, "src/utils");
        assert_eq!(entry.extension, Some("rs".to_string()));
        assert!(!entry.is_staged);
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_no_extension() {
        let repo = TestRepo::with_initial_commit();

        repo.create_file("Makefile", "all:");

        let result = get_sorted_file_status(repo.path_str(), "name".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        let makefile = sorted.files.iter().find(|f| f.filename == "Makefile");
        assert!(makefile.is_some());
        assert_eq!(makefile.unwrap().extension, None);
    }

    #[tokio::test]
    async fn test_get_sorted_file_status_empty_repo() {
        let repo = TestRepo::with_initial_commit();

        let result = get_sorted_file_status(repo.path_str(), "name".to_string(), None, false).await;
        assert!(result.is_ok());

        let sorted = result.unwrap();
        assert_eq!(sorted.files.len(), 0);
        assert_eq!(sorted.total_count, 0);
        assert_eq!(sorted.staged_count, 0);
        assert_eq!(sorted.unstaged_count, 0);
        assert_eq!(sorted.untracked_count, 0);
        assert_eq!(sorted.conflicted_count, 0);
    }

    // Finding 21 (data-loss): `discard_changes` on a file with both staged and
    // later unstaged edits must restore the worktree from the INDEX (like
    // `git checkout -- <path>`), NOT from HEAD. Restoring from HEAD destroys
    // the staged version, which is never committed and has no reflog.
    #[tokio::test]
    async fn test_discard_changes_preserves_staged_content() {
        let repo = TestRepo::with_initial_commit();

        // v1 committed
        repo.create_commit("add f", &[("f.txt", "v1\n")]);
        // v2 staged
        repo.create_file("f.txt", "v2-staged\n");
        repo.stage_file("f.txt");
        // v3 unstaged on top
        repo.create_file("f.txt", "v3-worktree\n");

        let result = discard_changes(repo.path_str(), vec!["f.txt".to_string()]).await;
        assert!(result.is_ok(), "discard failed: {:?}", result.err());

        // Worktree must be restored to the STAGED version (v2), not HEAD (v1).
        let content = std::fs::read_to_string(repo.path.join("f.txt")).unwrap();
        assert_eq!(
            content, "v2-staged\n",
            "worktree must be restored from the index (staged v2), not HEAD"
        );

        // The staged index blob must remain v2 — the staged change survives.
        let git_repo = repo.repo();
        let index = git_repo.index().unwrap();
        let entry = index
            .get_path(Path::new("f.txt"), 0)
            .expect("f.txt should still be tracked in the index");
        let blob = git_repo.find_blob(entry.id).unwrap();
        assert_eq!(
            blob.content(),
            b"v2-staged\n",
            "staged content must not be discarded"
        );
    }

    // Finding 25 (wrong-result): staging a dangling symlink (target missing)
    // must stage it as a 120000 blob containing the link target, exactly like
    // `git add`. Deciding via Path::exists() (which follows the link) wrongly
    // treats it as a deletion.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_stage_dangling_symlink() {
        let repo = TestRepo::with_initial_commit();
        std::fs::create_dir_all(repo.path.join("sub")).unwrap();

        std::os::unix::fs::symlink("../build/out.txt", repo.path.join("sub/broken"))
            .expect("failed to create symlink");

        let result = stage_files(repo.path_str(), vec!["sub/broken".to_string()]).await;
        assert!(result.is_ok(), "staging failed: {:?}", result.err());

        let git_repo = repo.repo();
        let index = git_repo.index().unwrap();
        let entry = index
            .get_path(Path::new("sub/broken"), 0)
            .expect("dangling symlink should be staged, not treated as a deletion");
        assert_eq!(
            entry.mode, 0o120000,
            "should be staged as a symlink (120000)"
        );
        let blob = git_repo.find_blob(entry.id).unwrap();
        assert_eq!(
            blob.content(),
            b"../build/out.txt",
            "symlink blob must contain the link target"
        );
    }

    // Finding 26 (wrong-error): unstaging must work in a repository with no
    // commits (unborn HEAD). `git reset -- <paths>` resolves against the empty
    // tree there, dropping the paths from the index.
    #[tokio::test]
    async fn test_unstage_files_unborn_head() {
        let repo = TestRepo::new(); // freshly initialized, no commits

        repo.create_file("new.txt", "content\n");
        repo.stage_file("new.txt");

        // Sanity: it is staged.
        {
            let git_repo = repo.repo();
            let index = git_repo.index().unwrap();
            assert!(index.get_path(Path::new("new.txt"), 0).is_some());
        }

        let result = unstage_files(repo.path_str(), vec!["new.txt".to_string()]).await;
        assert!(
            result.is_ok(),
            "unstage on unborn HEAD should succeed: {:?}",
            result.err()
        );

        // The file is no longer staged...
        let git_repo = repo.repo();
        let index = git_repo.index().unwrap();
        assert!(
            index.get_path(Path::new("new.txt"), 0).is_none(),
            "file should be removed from the index after unstage"
        );
        // ...but still present in the worktree (now untracked).
        assert!(repo.path.join("new.txt").exists());
    }

    // Finding 30 (wrong-result): staging the last hunk of a file whose final
    // line has no trailing newline must succeed and stage the exact worktree
    // bytes. Without the "\ No newline at end of file" marker the generated
    // patch is rejected by `git apply --cached` ("patch does not apply").
    #[tokio::test]
    async fn test_stage_hunk_by_index_no_trailing_newline() {
        let repo = TestRepo::with_initial_commit();

        // Commit a file whose final line has NO trailing newline.
        repo.create_commit("add nonl", &[("nonl.txt", "line1\nline2")]);

        // Modify the final (no-newline) line, still without a trailing newline.
        repo.create_file("nonl.txt", "line1\nCHANGED");

        let hunks = get_file_hunks(repo.path_str(), "nonl.txt".to_string(), false)
            .await
            .unwrap();
        assert!(!hunks.hunks.is_empty());

        let result = stage_hunk_by_index(repo.path_str(), "nonl.txt".to_string(), 0).await;
        assert!(
            result.is_ok(),
            "staging a no-trailing-newline hunk should succeed: {:?}",
            result.err()
        );

        // The staged blob must be the exact worktree bytes (no spurious \n).
        let git_repo = repo.repo();
        let index = git_repo.index().unwrap();
        let entry = index.get_path(Path::new("nonl.txt"), 0).unwrap();
        let blob = git_repo.find_blob(entry.id).unwrap();
        assert_eq!(
            blob.content(),
            b"line1\nCHANGED",
            "staged content must match the worktree bytes exactly"
        );

        // And the file should now be fully staged (no remaining unstaged hunks).
        let remaining = get_file_hunks(repo.path_str(), "nonl.txt".to_string(), false)
            .await
            .unwrap();
        assert!(
            remaining.hunks.is_empty(),
            "file should be fully staged after staging its only hunk"
        );
    }

    #[tokio::test]
    async fn discard_hunk_by_index_reverts_only_that_hunk_in_the_working_tree() {
        let repo = TestRepo::with_initial_commit();
        let original: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        repo.create_commit("lines", &[("f.txt", &original)]);
        let edited = original
            .replace("line 2\n", "line 2 (agent)\n")
            .replace("line 28\n", "line 28 (agent)\n");
        std::fs::write(repo.path.join("f.txt"), &edited).unwrap();

        let hunks = get_file_hunks(repo.path_str(), "f.txt".into(), false)
            .await
            .unwrap();
        assert_eq!(hunks.hunks.len(), 2);

        discard_hunk_by_index(repo.path_str(), "f.txt".into(), 0)
            .await
            .unwrap();
        let now = std::fs::read_to_string(repo.path.join("f.txt")).unwrap();
        assert!(now.contains("line 2\n") && !now.contains("line 2 (agent)"));
        assert!(now.contains("line 28 (agent)"), "the other hunk is kept");
        // Nothing was staged by it.
        let staged = get_file_hunks(repo.path_str(), "f.txt".into(), true)
            .await
            .unwrap();
        assert!(staged.hunks.is_empty());
    }

    #[tokio::test]
    async fn discard_hunk_by_index_leaves_staged_changes_alone_and_rejects_bad_indexes() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("one", &[("g.txt", "a\nb\nc\n")]);
        std::fs::write(repo.path.join("g.txt"), "a\nB\nc\n").unwrap();
        stage_files(repo.path_str(), vec!["g.txt".into()])
            .await
            .unwrap();
        std::fs::write(repo.path.join("g.txt"), "a\nB\nc\nd\n").unwrap();

        discard_hunk_by_index(repo.path_str(), "g.txt".into(), 0)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("g.txt")).unwrap(),
            "a\nB\nc\n",
            "only the unstaged addition is reverted"
        );
        assert!(discard_hunk_by_index(repo.path_str(), "g.txt".into(), 5)
            .await
            .is_err());
    }

    #[tokio::test]
    async fn test_discard_changes_removes_recreated_untracked_file_over_staged_deletion() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("add tracked file", &[("recreated.txt", "original\n")]);

        // Delete tracked file and stage the deletion
        std::fs::remove_file(repo.path.join("recreated.txt")).unwrap();
        stage_files(repo.path_str(), vec!["recreated.txt".to_string()])
            .await
            .unwrap();

        // Recreate a new untracked file at the same path
        std::fs::write(repo.path.join("recreated.txt"), "brand new untracked\n").unwrap();

        // Discarding the working-tree change should remove the recreated file
        // while keeping the staged deletion in the index.
        discard_changes(repo.path_str(), vec!["recreated.txt".to_string()])
            .await
            .unwrap();

        assert!(
            !repo.path.join("recreated.txt").exists(),
            "recreated untracked file must be removed by discard_changes"
        );
        let status = get_status(repo.path_str()).await.unwrap();
        assert_eq!(status.len(), 1);
        assert_eq!(status[0].path, "recreated.txt");
        assert!(status[0].is_staged, "staged deletion must remain staged");
    }

    #[tokio::test]
    async fn test_discard_changes_refuses_directory_replacing_staged_deletion() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("add tracked file", &[("replaced", "original\n")]);

        // Stage deletion of the tracked file, then create a directory at the same path
        std::fs::remove_file(repo.path.join("replaced")).unwrap();
        stage_files(repo.path_str(), vec!["replaced".to_string()])
            .await
            .unwrap();
        std::fs::create_dir(repo.path.join("replaced")).unwrap();
        std::fs::write(repo.path.join("replaced/keep.txt"), "important\n").unwrap();

        let err = discard_changes(repo.path_str(), vec!["replaced".to_string()])
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("directory"),
            "expected directory refusal error, got: {}",
            err
        );
        assert!(
            repo.path.join("replaced/keep.txt").exists(),
            "directory contents must not be deleted"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_reverts_exact_patch_and_rejects_stale_patch() {
        let repo = TestRepo::with_initial_commit();
        let initial = (1..=20)
            .map(|i| format!("line {}", i))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        repo.create_commit("seed", &[("multi.txt", &initial)]);

        let modified = initial
            .replace("line 2\n", "line 2 edited\n")
            .replace("line 18\n", "line 18 edited\n");
        std::fs::write(repo.path.join("multi.txt"), &modified).unwrap();

        // Build patch for only the second hunk (line 18) and discard via patch
        let hunks = get_file_hunks(repo.path_str(), "multi.txt".to_string(), false)
            .await
            .unwrap();
        assert_eq!(hunks.hunks.len(), 2);
        let second_patch = build_hunk_patch("multi.txt", &hunks.hunks[1]);

        discard_hunk(repo.path_str(), second_patch.clone())
            .await
            .unwrap();

        let after = std::fs::read_to_string(repo.path.join("multi.txt")).unwrap();
        assert!(
            after.contains("line 2 edited\n"),
            "first hunk must remain untouched"
        );
        assert!(
            after.contains("line 18\n") && !after.contains("line 18 edited"),
            "second hunk must be reverted"
        );

        // Re-applying the now-stale patch must fail instead of reverting hunk 0
        assert!(discard_hunk(repo.path_str(), second_patch).await.is_err());
        let after_stale = std::fs::read_to_string(repo.path.join("multi.txt")).unwrap();
        assert!(
            after_stale.contains("line 2 edited\n"),
            "stale patch must never revert another hunk"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_offset_match_on_identical_lines() {
        let repo = TestRepo::with_initial_commit();
        let initial = (1..=16)
            .map(|i| format!("row {}", i))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        repo.create_commit("seed", &[("dup.txt", &initial)]);

        // Identical addition exists at line 13, while line 5 has already been reverted
        let current = initial.replace("row 13\n", "row 13\ndup_added\n");
        std::fs::write(repo.path.join("dup.txt"), &current).unwrap();

        // A stale 0-context patch targeting line 5 must NOT offset-match line 14
        let stale_zero_ctx = "--- a/dup.txt\n+++ b/dup.txt\n@@ -5,0 +6,1 @@\n+dup_added\n";
        let err = discard_hunk(repo.path_str(), stale_zero_ctx.to_string())
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("expected line"),
            "expected exact-line mismatch error, got: {}",
            err
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("dup.txt")).unwrap(),
            current,
            "identical content at another line must not be modified"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_handles_triple_dash_and_plus_body_lines() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[("sql.txt", "SELECT 1;\n-- old comment\nSELECT 2;\n")],
        );
        std::fs::write(
            repo.path.join("sql.txt"),
            "SELECT 1;\n++ new line\nSELECT 2;\n",
        )
        .unwrap();

        let hunks = get_file_hunks(repo.path_str(), "sql.txt".to_string(), false)
            .await
            .unwrap();
        let patch = build_hunk_patch("sql.txt", &hunks.hunks[0]);
        assert!(patch.contains("--- old comment"));
        assert!(patch.contains("+++ new line"));

        discard_hunk(repo.path_str(), patch).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("sql.txt")).unwrap(),
            "SELECT 1;\n-- old comment\nSELECT 2;\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_handles_non_utf8_file() {
        let repo = TestRepo::with_initial_commit();
        // Latin-1 bytes: 0xe9 = 'é' (invalid UTF-8)
        let original = b"caf\xe9\nline2\nline3\n";
        std::fs::write(repo.path.join("latin1.txt"), original).unwrap();
        repo.stage_file("latin1.txt");
        repo.create_commit("add latin1", &[]);

        let modified = b"caf\xe9\nline2\nadded\nline3\n";
        std::fs::write(repo.path.join("latin1.txt"), modified).unwrap();

        let patch = "--- a/latin1.txt\n+++ b/latin1.txt\n@@ -2,2 +2,3 @@\n line2\n+added\n line3\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("latin1.txt")).unwrap(),
            original
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_restores_deleted_file_and_rejects_if_recreated() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("gone.txt", "alpha\nbeta\n")]);
        std::fs::remove_file(repo.path.join("gone.txt")).unwrap();

        let patch = "diff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-alpha\n-beta\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("gone.txt")).unwrap(),
            "alpha\nbeta\n"
        );

        // If the file already exists on disk, re-applying the deletion patch must be rejected
        let err = discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("expected line"));
    }

    #[tokio::test]
    async fn test_discard_hunk_zero_context_deletion_verifies_index_anchors() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("del.txt", "a\nb\nc\n")]);

        // 1. Stale +0,0 patch against non-empty file containing NEW must fail
        std::fs::write(repo.path.join("del.txt"), "NEW\n").unwrap();
        let full_del = "--- a/del.txt\n+++ b/del.txt\n@@ -1,3 +0,0 @@\n-a\n-b\n-c\n";
        assert!(discard_hunk(repo.path_str(), full_del.to_string())
            .await
            .is_err());
        assert_eq!(
            std::fs::read_to_string(repo.path.join("del.txt")).unwrap(),
            "NEW\n"
        );

        // 2. Mis-offset 0-context deletion (`@@ -3,1 +2,0 @@` / `-b` against `a\nc\n`) must fail
        std::fs::write(repo.path.join("del.txt"), "a\nc\n").unwrap();
        let bad_offset = "--- a/del.txt\n+++ b/del.txt\n@@ -3,1 +2,0 @@\n-b\n";
        assert!(discard_hunk(repo.path_str(), bad_offset.to_string())
            .await
            .is_err());
        assert_eq!(
            std::fs::read_to_string(repo.path.join("del.txt")).unwrap(),
            "a\nc\n"
        );

        // 3. Exact 0-context deletion (`@@ -2,1 +1,0 @@` / `-b` against `a\nc\n`) succeeds
        let exact_del = "--- a/del.txt\n+++ b/del.txt\n@@ -2,1 +1,0 @@\n-b\n";
        discard_hunk(repo.path_str(), exact_del.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("del.txt")).unwrap(),
            "a\nb\nc\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_with_preceding_shift_modifies_new_start_not_old_start() {
        let repo = TestRepo::with_initial_commit();
        // Index: line 2 is `orig`, and earlier lines are shifted by 6 inserted lines in worktree
        repo.create_commit("seed", &[("shift.txt", "top\norig\nmid\n")]);
        // Worktree has an identical `changed` line at line 2 AND the actual hunk at line 8
        std::fs::write(
            repo.path.join("shift.txt"),
            "p1\nchanged\np3\np4\np5\np6\ntop\nchanged\nmid\n",
        )
        .unwrap();

        let patch = "--- a/shift.txt\n+++ b/shift.txt\n@@ -2,1 +8,1 @@\n-orig\n+changed\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("shift.txt")).unwrap(),
            "p1\nchanged\np3\np4\np5\np6\ntop\norig\nmid\n",
            "must revert line 8 (new_start), leaving identical line 2 (old_start) untouched"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_zero_context_deletion_with_preceding_shift() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("zshift.txt", "a\nb\nc\n")]);
        // Preceding insertion shifts `b` to line 3; `c` was deleted after line 3
        std::fs::write(repo.path.join("zshift.txt"), "NEW\na\nb\n").unwrap();

        let patch = "--- a/zshift.txt\n+++ b/zshift.txt\n@@ -3,1 +3,0 @@\n-c\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("zshift.txt")).unwrap(),
            "NEW\na\nb\nc\n",
            "must insert `c` after new_start (line 3), not before `b`"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_preserves_non_utf8_bytes_inside_restored_hunk() {
        let repo = TestRepo::with_initial_commit();
        let original = b"header\ncaf\xe9\nfooter\n";
        std::fs::write(repo.path.join("latin1_in_hunk.txt"), original).unwrap();
        repo.stage_file("latin1_in_hunk.txt");
        repo.create_commit("add latin1 in hunk", &[]);

        // Replace the non-UTF-8 line in worktree; simulate lossy UTF-8 patch from diff producer
        std::fs::write(
            repo.path.join("latin1_in_hunk.txt"),
            b"header\ncafe_ascii\nfooter\n",
        )
        .unwrap();
        let lossy_patch = "--- a/latin1_in_hunk.txt\n+++ b/latin1_in_hunk.txt\n@@ -1,3 +1,3 @@\n header\n-caf\u{FFFD}\n+cafe_ascii\n footer\n";
        discard_hunk(repo.path_str(), lossy_patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("latin1_in_hunk.txt")).unwrap(),
            original,
            "must restore exact raw index bytes without writing U+FFFD"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_when_index_already_staged_change() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("staged.txt", "line1\nold\nline3\n")]);
        std::fs::write(repo.path.join("staged.txt"), "line1\nnew\nline3\n").unwrap();

        let patch =
            "--- a/staged.txt\n+++ b/staged.txt\n@@ -1,3 +1,3 @@\n line1\n-old\n+new\n line3\n";
        // Simulate staging the change while a confirmation dialog was open
        repo.stage_file("staged.txt");

        let err = discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("expected line"));
        assert_eq!(
            std::fs::read_to_string(repo.path.join("staged.txt")).unwrap(),
            "line1\nnew\nline3\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_preserves_crlf_line_endings_in_worktree() {
        let repo = TestRepo::with_initial_commit();
        // Index stores LF, working tree has CRLF (e.g. core.autocrlf=true / eol=crlf).
        repo.create_commit("seed", &[("crlf.txt", "line1\nold\nline3\n")]);
        std::fs::write(repo.path.join("crlf.txt"), "line1\r\nnew\r\nline3\r\n").unwrap();

        let patch = "--- a/crlf.txt\n+++ b/crlf.txt\n@@ -1,3 +1,3 @@\n line1\n-old\n+new\n line3\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("crlf.txt")).unwrap(),
            b"line1\r\nold\r\nline3\r\n",
            "restored lines and context must preserve CRLF endings"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_restores_deleted_executable_and_symlink() {
        use std::os::unix::fs::{symlink, PermissionsExt};

        let repo = TestRepo::with_initial_commit();
        let script_path = repo.path.join("run.sh");
        std::fs::write(&script_path, "#!/bin/sh\necho hi\n").unwrap();
        std::fs::set_permissions(&script_path, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link_path = repo.path.join("alias.sh");
        symlink("run.sh", &link_path).unwrap();

        repo.stage_file("run.sh");
        repo.stage_file("alias.sh");
        // Commit both entries with their Git modes (100755 and 120000)
        let status = create_command("git")
            .current_dir(&repo.path)
            .args(["commit", "-m", "add exec and symlink"])
            .status()
            .unwrap();
        assert!(status.success());

        std::fs::remove_file(&script_path).unwrap();
        std::fs::remove_file(&link_path).unwrap();

        let exec_patch = "--- a/run.sh\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-#!/bin/sh\n-echo hi\n";
        discard_hunk(repo.path_str(), exec_patch.to_string())
            .await
            .unwrap();
        let restored_mode = std::fs::metadata(&script_path)
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(
            restored_mode & 0o111,
            0,
            "restored 100755 file must retain executable bit"
        );

        let link_patch =
            "--- a/alias.sh\n+++ /dev/null\n@@ -1 +0,0 @@\n-run.sh\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), link_patch.to_string())
            .await
            .unwrap();
        let meta = std::fs::symlink_metadata(&link_path).unwrap();
        assert!(
            meta.file_type().is_symlink(),
            "restored 120000 entry must be recreated as a symlink"
        );
        assert_eq!(
            std::fs::read_link(&link_path).unwrap(),
            std::path::PathBuf::from("run.sh")
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_zero_context_insertion_rejects_when_already_staged() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("ins.txt", "line1\nline2\n")]);
        std::fs::write(repo.path.join("ins.txt"), "line1\ninserted\nline2\n").unwrap();

        let patch = "--- a/ins.txt\n+++ b/ins.txt\n@@ -1,0 +2,1 @@\n+inserted\n";
        // Stage the insertion before discarding
        repo.stage_file("ins.txt");

        let err = discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("expected line"));
        assert_eq!(
            std::fs::read_to_string(repo.path.join("ins.txt")).unwrap(),
            "line1\ninserted\nline2\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_eof_hunk_keeps_newline_when_index_eof_was_deleted_later() {
        let repo = TestRepo::with_initial_commit();
        // Index ends without trailing newline on line 3 ("c").
        repo.create_commit("seed", &[("eof.txt", "a\nb\nc")]);
        // Working tree modified line 2 and deleted line 3, ending with newline after "B".
        // The live diff is a single hunk `@@ -2,2 +2,1 @@` touching both worktree and index EOF.
        std::fs::write(repo.path.join("eof.txt"), "a\nB\n").unwrap();

        let patch = "--- a/eof.txt\n+++ b/eof.txt\n@@ -2,2 +2,1 @@\n-b\n-c\n\\ No newline at end of file\n+B\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("eof.txt")).unwrap(),
            b"a\nb\nc",
            "discarding the full EOF hunk must restore exact index content and no-trailing-newline state"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_preserves_trailing_space_in_filename() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("report", "orig\n"), ("report ", "orig\n")]);
        std::fs::write(repo.path.join("report"), "edited\n").unwrap();
        std::fs::write(repo.path.join("report "), "edited\n").unwrap();

        let patch = "--- a/report \n+++ b/report \n@@ -1 +1 @@\n-orig\n+edited\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("report ")).unwrap(),
            "orig\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("report")).unwrap(),
            "edited\n",
            "sibling file without trailing space must not be modified"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_deleted_file_refuses_untracked_parent_and_dangling_symlink() {
        use std::os::unix::fs::symlink;

        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[("config/app.yml", "key: val\n"), ("gone.txt", "hello\n")],
        );

        // Replace config/ directory with an untracked regular file named `config`
        std::fs::remove_dir_all(repo.path.join("config")).unwrap();
        std::fs::write(repo.path.join("config"), "precious untracked data\n").unwrap();
        let parent_conflict_patch =
            "--- a/config/app.yml\n+++ /dev/null\n@@ -1 +0,0 @@\n-key: val\n";
        assert!(
            discard_hunk(repo.path_str(), parent_conflict_patch.to_string())
                .await
                .is_err(),
            "must refuse to unlink an untracked file blocking parent directory"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("config")).unwrap(),
            "precious untracked data\n"
        );

        // Replace deleted file with a dangling symlink
        std::fs::remove_file(repo.path.join("gone.txt")).unwrap();
        symlink("nonexistent_target", repo.path.join("gone.txt")).unwrap();
        let dangling_patch = "--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-hello\n";
        assert!(
            discard_hunk(repo.path_str(), dangling_patch.to_string())
                .await
                .is_err(),
            "must reject restoring over a recreated dangling symlink"
        );
        assert!(std::fs::symlink_metadata(repo.path.join("gone.txt"))
            .unwrap()
            .file_type()
            .is_symlink());
    }

    #[tokio::test]
    async fn test_discard_hunk_context_bearing_insertion_rejects_when_already_staged() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("dup.txt", "a\n")]);
        std::fs::write(repo.path.join("dup.txt"), "a\na\n").unwrap();

        let patch = "--- a/dup.txt\n+++ b/dup.txt\n@@ -1,1 +1,2 @@\n a\n+a\n";
        repo.stage_file("dup.txt");

        let err = discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap_err();
        assert!(err.to_string().contains("expected line"));
        assert_eq!(
            std::fs::read_to_string(repo.path.join("dup.txt")).unwrap(),
            "a\na\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_zero_context_insertion_adjacent_to_whitespace_change() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("ws.txt", "foo \n")]);
        std::fs::write(repo.path.join("ws.txt"), "foo\ninserted\n").unwrap();

        // Patch produced with ignoreWhitespace + contextLines=0
        let patch = "--- a/ws.txt\n+++ b/ws.txt\n@@ -1,0 +2,1 @@\n+inserted\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("ws.txt")).unwrap(),
            "foo\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_preserves_tab_in_filename() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("report", "orig\n"), ("report\tcopy", "orig\n")]);
        std::fs::write(repo.path.join("report"), "edited\n").unwrap();
        std::fs::write(repo.path.join("report\tcopy"), "edited\n").unwrap();

        let patch = "--- a/report\tcopy\n+++ b/report\tcopy\n@@ -1 +1 @@\n-orig\n+edited\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("report\tcopy")).unwrap(),
            "orig\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("report")).unwrap(),
            "edited\n",
            "sibling file before tab must not be modified"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_restores_modified_symlink() {
        use std::os::unix::fs::symlink;

        let repo = TestRepo::with_initial_commit();
        let link_path = repo.path.join("alias.sh");
        symlink("old.sh", &link_path).unwrap();
        repo.stage_file("alias.sh");
        let status = create_command("git")
            .current_dir(&repo.path)
            .args(["commit", "-m", "add symlink"])
            .status()
            .unwrap();
        assert!(status.success());

        std::fs::remove_file(&link_path).unwrap();
        symlink("new.sh", &link_path).unwrap();

        let patch = "--- a/alias.sh\n+++ b/alias.sh\n@@ -1 +1 @@\n-old.sh\n\\ No newline at end of file\n+new.sh\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert!(std::fs::symlink_metadata(&link_path)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_link(&link_path).unwrap(),
            std::path::PathBuf::from("old.sh")
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_ignore_whitespace_insertion_and_deletion() {
        let repo = TestRepo::with_initial_commit();
        // Moonshot case: index `a\n`, worktree `a \na\n`, ignoreWhitespace diff `@@ -1,0 +2,1 @@\n+a\n`
        repo.create_commit(
            "seed",
            &[("ws_ins.txt", "a\n"), ("ws_del.txt", "foo \ndeleted\n")],
        );
        std::fs::write(repo.path.join("ws_ins.txt"), "a \na\n").unwrap();
        let ins_patch = "--- a/ws_ins.txt\n+++ b/ws_ins.txt\n@@ -1,0 +2,1 @@\n+a\n";
        discard_hunk(repo.path_str(), ins_patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("ws_ins.txt")).unwrap(),
            "a \n"
        );

        // OpenAI case: index `foo \ndeleted\n`, worktree `foo\n`, ignoreWhitespace diff `@@ -2,1 +1,0 @@\n-deleted\n`
        std::fs::write(repo.path.join("ws_del.txt"), "foo\n").unwrap();
        let del_patch = "--- a/ws_del.txt\n+++ b/ws_del.txt\n@@ -2,1 +1,0 @@\n-deleted\n";
        discard_hunk(repo.path_str(), del_patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("ws_del.txt")).unwrap(),
            "foo\ndeleted\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_rejects_mismatched_symlink_paths() {
        use std::os::unix::fs::symlink;

        let repo = TestRepo::with_initial_commit();
        symlink("target_a", repo.path.join("link_a")).unwrap();
        symlink("target_b", repo.path.join("link_b")).unwrap();
        repo.stage_file("link_a");
        repo.stage_file("link_b");
        let status = create_command("git")
            .current_dir(&repo.path)
            .args(["commit", "-m", "add two symlinks"])
            .status()
            .unwrap();
        assert!(status.success());

        std::fs::remove_file(repo.path.join("link_b")).unwrap();
        symlink("edited_b", repo.path.join("link_b")).unwrap();

        let mismatched_patch = "--- a/link_a\n+++ b/link_b\n@@ -1 +1 @@\n-target_a\n+edited_b\n";
        assert!(
            discard_hunk(repo.path_str(), mismatched_patch.to_string())
                .await
                .is_err(),
            "must reject symlink patch when old_rel != new_rel"
        );
        assert_eq!(
            std::fs::read_link(repo.path.join("link_b")).unwrap(),
            std::path::PathBuf::from("edited_b")
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_preserves_cr_in_filename() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("report", "orig\n"), ("report\r", "orig\n")]);
        std::fs::write(repo.path.join("report"), "edited\n").unwrap();
        std::fs::write(repo.path.join("report\r"), "edited\n").unwrap();

        let patch = "--- a/report\r\n+++ b/report\r\n@@ -1 +1 @@\n-orig\n+edited\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("report\r")).unwrap(),
            "orig\n"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("report")).unwrap(),
            "edited\n",
            "sibling file without trailing CR must not be modified"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_ignore_whitespace_with_context_lines() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("ctx.txt", "foo \nold\n")]);
        std::fs::write(repo.path.join("ctx.txt"), "foo\nnew\n").unwrap();

        // Patch produced with ignoreWhitespace + context lines (context emitted from worktree side)
        let patch = "--- a/ctx.txt\n+++ b/ctx.txt\n@@ -1,2 +1,2 @@\n foo\n-old\n+new\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("ctx.txt")).unwrap(),
            "foo\nold\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_ignore_whitespace_change_mode() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("wsb.txt", "a\na \n")]);
        std::fs::write(repo.path.join("wsb.txt"), "a \n a\n").unwrap();

        // Patch produced with `git diff -b -U0` (ignore_whitespace_change)
        let patch = "--- a/wsb.txt\n+++ b/wsb.txt\n@@ -2 +2 @@\n-a \n+ a\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(repo.path.join("wsb.txt")).unwrap(),
            "a \na \n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_realigned_stale_deletion_and_insertion() {
        let repo = TestRepo::with_initial_commit();
        // OpenAI case: stale zero-context deletion realigned by new prefix lines
        repo.create_commit("seed", &[("del.txt", "head\nA\nD\nB\nC\n")]);
        std::fs::write(repo.path.join("del.txt"), "X\nA \nB \nhead\nA\nB\nC\n").unwrap();
        let stale_del = "--- a/del.txt\n+++ b/del.txt\n@@ -3,1 +2,0 @@\n-D\n";
        assert!(
            discard_hunk(repo.path_str(), stale_del.to_string())
                .await
                .is_err(),
            "must reject stale deletion whose live offset moved"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("del.txt")).unwrap(),
            "X\nA \nB \nhead\nA\nB\nC\n"
        );

        // Moonshot case: staged insertion realigned by subsequent unstaged edits
        repo.create_commit("seed2", &[("ins.txt", "A\nA\nX\n")]);
        std::fs::write(repo.path.join("ins.txt"), "B\nB\nX\nA\nA\n").unwrap();
        let stale_ins = "--- a/ins.txt\n+++ b/ins.txt\n@@ -2,0 +3,1 @@\n+X\n";
        assert!(
            discard_hunk(repo.path_str(), stale_ins.to_string())
                .await
                .is_err(),
            "must reject stale insertion whose content is already staged"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("ins.txt")).unwrap(),
            "B\nB\nX\nA\nA\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_mismatched_regular_file_paths() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("other.txt", "old\n"), ("target.txt", "base\n")]);
        std::fs::write(repo.path.join("target.txt"), "edited\n").unwrap();

        let mismatched = "--- a/other.txt\n+++ b/target.txt\n@@ -1 +1 @@\n-old\n+edited\n";
        assert!(
            discard_hunk(repo.path_str(), mismatched.to_string())
                .await
                .is_err(),
            "must reject patch whose --- and +++ paths disagree"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("target.txt")).unwrap(),
            "edited\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_reverts_lf_to_crlf_conversion_hunk() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("eol.txt", "a\nb\n")]);
        std::fs::write(repo.path.join("eol.txt"), "a\r\nb\r\n").unwrap();

        let patch = "--- a/eol.txt\n+++ b/eol.txt\n@@ -1,2 +1,2 @@\n-a\n-b\n+a\r\n+b\r\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("eol.txt")).unwrap(),
            b"a\nb\n",
            "discarding an LF->CRLF conversion hunk must restore LF endings"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_cross_hunk_stale_replacement() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("cross.txt", "A\nB\nC\n")]);
        // Live diff has two separate hunks: insertion (0,0,1,2) for Z/X and
        // replacement (2,1,4,1) for B->Y.
        std::fs::write(repo.path.join("cross.txt"), "Z\nX\nA\nY\nC\n").unwrap();

        let stale = "--- a/cross.txt\n+++ b/cross.txt\n@@ -2 +2 @@\n-B\n+X\n";
        assert!(
            discard_hunk(repo.path_str(), stale.to_string())
                .await
                .is_err(),
            "must reject stale replacement combining old/new lines from separate live hunks"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("cross.txt")).unwrap(),
            "Z\nX\nA\nY\nC\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_deleted_file_rejects_partial_and_eof_mismatch() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("del.txt", "A\nB\n"), ("noeol.txt", "A\nB")]);
        std::fs::remove_file(repo.path.join("del.txt")).unwrap();
        std::fs::remove_file(repo.path.join("noeol.txt")).unwrap();

        // Partial deletion patch covering only line 1 of a 2-line index blob must fail.
        let partial = "--- a/del.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-A\n";
        assert!(
            discard_hunk(repo.path_str(), partial.to_string())
                .await
                .is_err(),
            "must reject partial deletion patch that does not cover full index blob"
        );
        assert!(!repo.path.join("del.txt").exists());

        // Missing `\ No newline at end of file` on a blob without trailing newline must fail.
        let bad_eof = "--- a/noeol.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-A\n-B\n";
        assert!(
            discard_hunk(repo.path_str(), bad_eof.to_string())
                .await
                .is_err(),
            "must reject deletion patch whose EOF newline state disagrees with index blob"
        );
        assert!(!repo.path.join("noeol.txt").exists());

        // Full deletion patch with matching `\ No newline at end of file` succeeds.
        let good_eof = "--- a/noeol.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-A\n-B\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), good_eof.to_string())
            .await
            .unwrap();
        assert_eq!(std::fs::read(repo.path.join("noeol.txt")).unwrap(), b"A\nB");
    }

    #[tokio::test]
    async fn test_discard_hunk_ignore_whitespace_preserves_crlf_on_ordinary_content_edit() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("edit_crlf.txt", "a\nold\nc\n")]);
        // Worktree uses CRLF and edits line 2; under -w/-b/--ignore-space-at-eol,
        // context lines carry `\r` and only line 2 differs in content.
        std::fs::write(repo.path.join("edit_crlf.txt"), "a\r\nnew\r\nc\r\n").unwrap();

        let patch =
            "--- a/edit_crlf.txt\n+++ b/edit_crlf.txt\n@@ -1,3 +1,3 @@\n a\r\n-old\n+new\r\n c\r\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("edit_crlf.txt")).unwrap(),
            b"a\r\nold\r\nc\r\n",
            "discarding an ordinary content edit under ignore-whitespace must preserve CRLF endings"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_reverts_combined_content_and_lf_to_crlf_conversion() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("mixed_crlf.txt", "a\nold\nc\n")]);
        std::fs::write(repo.path.join("mixed_crlf.txt"), "a\r\nnew\r\nc\r\n").unwrap();

        let patch = "--- a/mixed_crlf.txt\n+++ b/mixed_crlf.txt\n@@ -1,3 +1,3 @@\n-a\n-old\n-c\n+a\r\n+new\r\n+c\r\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("mixed_crlf.txt")).unwrap(),
            b"a\nold\nc\n",
            "discarding a default-diff hunk with both content edit and LF->CRLF conversion must restore LF"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_stale_eof_newline_mismatch() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("eof_stale.txt", "old\n")]);
        // Worktree no longer has a trailing newline, while the stale patch expects one.
        std::fs::write(repo.path.join("eof_stale.txt"), "new").unwrap();

        let stale = "--- a/eof_stale.txt\n+++ b/eof_stale.txt\n@@ -1 +1 @@\n-old\n+new\n";
        assert!(
            discard_hunk(repo.path_str(), stale.to_string())
                .await
                .is_err(),
            "must reject stale patch whose EOF newline marker disagrees with the current worktree"
        );
        assert_eq!(
            std::fs::read(repo.path.join("eof_stale.txt")).unwrap(),
            b"new"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_intra_hunk_stale_replacement_pairing() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("intra.txt", "A\nB\nC\nD\n")]);
        // Default diff is one hunk (2,3,2,3); -w diff is (1,0,2,1) and (3,2,4,1).
        // Neither mode has (2,1,2,1).
        std::fs::write(repo.path.join("intra.txt"), "A\nX\nB \nY\n").unwrap();

        let stale = "--- a/intra.txt\n+++ b/intra.txt\n@@ -2 +2 @@\n-B\n+X\n";
        assert!(
            discard_hunk(repo.path_str(), stale.to_string())
                .await
                .is_err(),
            "must reject stale intra-hunk replacement pairing not matching any exact live hunk"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("intra.txt")).unwrap(),
            "A\nX\nB \nY\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_mixed_eol_index_restores_exact_index_bytes() {
        let repo = TestRepo::with_initial_commit();
        // Index itself contains mixed EOLs (`a\r\n`, `old\n`, `c\r\n`).
        repo.create_commit("seed", &[("mixed_idx.txt", "a\r\nold\nc\r\n")]);
        std::fs::write(repo.path.join("mixed_idx.txt"), "a\r\nnew\r\nc\r\n").unwrap();

        let patch =
            "--- a/mixed_idx.txt\n+++ b/mixed_idx.txt\n@@ -1,3 +1,3 @@\n a\r\n-old\n+new\r\n c\r\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("mixed_idx.txt")).unwrap(),
            b"a\r\nold\nc\r\n",
            "mixed-EOL index must restore exact raw index bytes without forcing CRLF"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_ignore_whitespace_context_line_at_eof_with_newline_diff() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[("rm_nl.txt", "a\nb\nc\nd\n"), ("add_nl.txt", "a\nb\nc\nd")],
        );
        // Case 1: index has trailing newline, worktree removed it; -w hunk has `d` as context.
        std::fs::write(repo.path.join("rm_nl.txt"), "a\nB\nc\nd").unwrap();
        let patch1 = "--- a/rm_nl.txt\n+++ b/rm_nl.txt\n@@ -1,4 +1,4 @@\n a\n-b\n+B\n c\n d\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), patch1.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("rm_nl.txt")).unwrap(),
            b"a\nb\nc\nd",
            "must discard content edit while preserving worktree's no-trailing-newline on context EOF"
        );

        // Case 2: index lacks trailing newline, worktree added it; -w hunk has `d` as context.
        std::fs::write(repo.path.join("add_nl.txt"), "a\nB\nc\nd\n").unwrap();
        let patch2 = "--- a/add_nl.txt\n+++ b/add_nl.txt\n@@ -1,4 +1,4 @@\n a\n-b\n+B\n c\n d\n";
        discard_hunk(repo.path_str(), patch2.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("add_nl.txt")).unwrap(),
            b"a\nb\nc\nd\n",
            "must discard content edit while preserving worktree's trailing newline on context EOF"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_unterminated_eof_append_preserves_preceding_newline() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[
                ("append_lf.txt", "a\nd\n"),
                ("append_crlf.txt", "a\r\nd\r\n"),
            ],
        );

        // LF case: appending unterminated `e` after `d\n`
        std::fs::write(repo.path.join("append_lf.txt"), "a\nd\ne").unwrap();
        let patch_lf =
            "--- a/append_lf.txt\n+++ b/append_lf.txt\n@@ -1,2 +1,3 @@\n a\n d\n+e\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), patch_lf.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("append_lf.txt")).unwrap(),
            b"a\nd\n",
            "discarding unterminated EOF append must keep original trailing newline"
        );

        // CRLF case: appending unterminated `e` after `d\r\n` must not leave a bare `\r`
        std::fs::write(repo.path.join("append_crlf.txt"), "a\r\nd\r\ne").unwrap();
        let patch_crlf = "--- a/append_crlf.txt\n+++ b/append_crlf.txt\n@@ -1,2 +1,3 @@\n a\r\n d\r\n+e\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), patch_crlf.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("append_crlf.txt")).unwrap(),
            b"a\r\nd\r\n",
            "discarding unterminated EOF append on CRLF file must keep trailing CRLF"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_ignore_whitespace_eof_deletion_after_unterminated_context() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[
                ("del_eof.txt", "a\nb\n"),
                ("del_eof_crlf.txt", "p\r\na\r\nb\r\n"),
                ("del_eof_lf_idx.txt", "x\na\nb\n"),
                ("del_eof_mixed.txt", "p\na\r\nb\r\n"),
            ],
        );
        // LF case: worktree deleted `b\n` and removed the trailing newline on `a`;
        // `git diff -w` emits `\ No newline at end of file` right after ` a`
        // while `-b` still follows.
        std::fs::write(repo.path.join("del_eof.txt"), "a").unwrap();
        let patch = "--- a/del_eof.txt\n+++ b/del_eof.txt\n@@ -1,2 +1 @@\n a\n\\ No newline at end of file\n-b\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof.txt")).unwrap(),
            b"a\nb\n",
            "must accept and restore -w EOF deletion where no-newline marker follows context before -b"
        );

        // CRLF index + CRLF worktree case: `a` becomes an interior line again and must regain `\r`.
        std::fs::write(repo.path.join("del_eof_crlf.txt"), "p\r\na").unwrap();
        let patch_crlf = "--- a/del_eof_crlf.txt\n+++ b/del_eof_crlf.txt\n@@ -1,3 +1,2 @@\n p\r\n a\n\\ No newline at end of file\n-b\r\n";
        discard_hunk(repo.path_str(), patch_crlf.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof_crlf.txt")).unwrap(),
            b"p\r\na\r\nb\r\n",
            "must restore CRLF separator on unterminated EOF context line when CRLF index line follows"
        );

        // LF index + CRLF worktree case: `a` becomes an interior line again and must regain `\r`.
        std::fs::write(repo.path.join("del_eof_lf_idx.txt"), "x\r\na").unwrap();
        let patch_lf_idx = "--- a/del_eof_lf_idx.txt\n+++ b/del_eof_lf_idx.txt\n@@ -1,3 +1,2 @@\n x\r\n a\n\\ No newline at end of file\n-b\n";
        discard_hunk(repo.path_str(), patch_lf_idx.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof_lf_idx.txt")).unwrap(),
            b"x\r\na\r\nb\r\n",
            "must restore CRLF separator on unterminated EOF context line in CRLF worktree over LF index"
        );

        // Zero-context (-U0) counterparts for both CRLF index and LF-index/CRLF-worktree.
        std::fs::write(repo.path.join("del_eof_crlf.txt"), "p\r\na").unwrap();
        let patch_crlf_u0 = "--- a/del_eof_crlf.txt\n+++ b/del_eof_crlf.txt\n@@ -3 +2,0 @@\n-b\r\n";
        discard_hunk(repo.path_str(), patch_crlf_u0.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof_crlf.txt")).unwrap(),
            b"p\r\na\r\nb\r\n",
            "zero-context EOF deletion must restore CRLF separator on surviving predecessor"
        );

        std::fs::write(repo.path.join("del_eof_lf_idx.txt"), "x\r\na").unwrap();
        let patch_lf_idx_u0 =
            "--- a/del_eof_lf_idx.txt\n+++ b/del_eof_lf_idx.txt\n@@ -3 +2,0 @@\n-b\n";
        discard_hunk(repo.path_str(), patch_lf_idx_u0.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof_lf_idx.txt")).unwrap(),
            b"x\r\na\r\nb\r\n",
            "zero-context EOF deletion must restore CRLF separator in CRLF worktree over LF index"
        );

        // CRLF index + LF worktree case: must NOT inject `\r` onto surviving LF predecessor `a`.
        std::fs::write(repo.path.join("del_eof_crlf.txt"), "p\na").unwrap();
        discard_hunk(repo.path_str(), patch_crlf_u0.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof_crlf.txt")).unwrap(),
            b"p\na\nb\r\n",
            "must not inject CR onto an LF worktree predecessor when non-final worktree lines are LF"
        );

        // Mixed-EOL index (`p\na\r\nb\r\n`) + worktree `p\na`: `p` was already LF in the index,
        // so `a` must regain its original `\r` in both context-bearing and -U0 diffs.
        std::fs::write(repo.path.join("del_eof_mixed.txt"), "p\na").unwrap();
        let patch_mixed_ctx = "--- a/del_eof_mixed.txt\n+++ b/del_eof_mixed.txt\n@@ -1,3 +1,2 @@\n p\n a\n\\ No newline at end of file\n-b\r\n";
        discard_hunk(repo.path_str(), patch_mixed_ctx.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof_mixed.txt")).unwrap(),
            b"p\na\r\nb\r\n",
            "mixed-EOL index must restore predecessor CRLF separator on context-bearing EOF deletion"
        );

        std::fs::write(repo.path.join("del_eof_mixed.txt"), "p\na").unwrap();
        let patch_mixed_u0 =
            "--- a/del_eof_mixed.txt\n+++ b/del_eof_mixed.txt\n@@ -3 +2,0 @@\n-b\r\n";
        discard_hunk(repo.path_str(), patch_mixed_u0.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("del_eof_mixed.txt")).unwrap(),
            b"p\na\r\nb\r\n",
            "mixed-EOL index must restore predecessor CRLF separator on zero-context EOF deletion"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_duplicate_zero_context_hunks_and_huge_counts() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("dup.txt", "a\nb\nc\n")]);
        std::fs::write(repo.path.join("dup.txt"), "a\nc\n").unwrap();

        let dup_patch = "--- a/dup.txt\n+++ b/dup.txt\n@@ -2 +1,0 @@\n-b\n@@ -2 +1,0 @@\n-b\n";
        assert!(
            discard_hunk(repo.path_str(), dup_patch.to_string())
                .await
                .is_err(),
            "must reject duplicate zero-context deletion hunks at the same splice position"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("dup.txt")).unwrap(),
            "a\nc\n"
        );

        let huge_count_patch = format!(
            "--- a/dup.txt\n+++ b/dup.txt\n@@ -1,{} +1,1 @@\n-a\n+a\n",
            usize::MAX
        );
        assert!(
            discard_hunk(repo.path_str(), huge_count_patch)
                .await
                .is_err(),
            "must cleanly reject huge hunk counts without panicking"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_crlf_worktree_with_terminal_cr_in_unterminated_lf_index() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("term_cr.txt", "a\nb\nc\r")]);
        std::fs::write(repo.path.join("term_cr.txt"), "a\r\nB\r\nc\r").unwrap();

        let patch = "--- a/term_cr.txt\n+++ b/term_cr.txt\n@@ -1,3 +1,3 @@\n a\r\n-b\n+B\r\n c\r\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("term_cr.txt")).unwrap(),
            b"a\r\nb\r\nc\r",
            "literal trailing CR on unterminated final index line must not disable CRLF worktree detection"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_unterminated_terminal_cr_reversal_and_staleness() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[("conv_cr.txt", "a\nb\r"), ("stale_cr.txt", "old")],
        );

        // Case 1: LF->CRLF conversion on line 1 with unterminated `b\r` context must revert to LF.
        std::fs::write(repo.path.join("conv_cr.txt"), "A\r\nb\r").unwrap();
        let conv_patch = "--- a/conv_cr.txt\n+++ b/conv_cr.txt\n@@ -1,2 +1,2 @@\n-a\n+A\r\n b\r\n\\ No newline at end of file\n";
        discard_hunk(repo.path_str(), conv_patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("conv_cr.txt")).unwrap(),
            b"a\nb\r",
            "unterminated context line ending in literal CR must not block LF-to-CRLF reversal"
        );

        // Case 2: stale patch expecting unterminated `new` must reject worktree edited to `new\r`.
        std::fs::write(repo.path.join("stale_cr.txt"), "new\r").unwrap();
        let stale_patch = "--- a/stale_cr.txt\n+++ b/stale_cr.txt\n@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n";
        assert!(
            discard_hunk(repo.path_str(), stale_patch.to_string())
                .await
                .is_err(),
            "must reject stale patch when unterminated EOF line gained a literal trailing CR"
        );
        assert_eq!(
            std::fs::read(repo.path.join("stale_cr.txt")).unwrap(),
            b"new\r"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_stale_crlf_edit_in_mixed_eol_worktree() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit("seed", &[("mixed_stale.txt", "old\nother\n")]);
        // Patch was generated for LF `new\n`, then worktree was edited to mixed-EOL `new\r\nother\n`.
        std::fs::write(repo.path.join("mixed_stale.txt"), "new\r\nother\n").unwrap();

        let stale_patch =
            "--- a/mixed_stale.txt\n+++ b/mixed_stale.txt\n@@ -1,2 +1,2 @@\n-old\n+new\n other\n";
        assert!(
            discard_hunk(repo.path_str(), stale_patch.to_string())
                .await
                .is_err(),
            "must reject stale LF patch after line gained CRLF in a mixed-EOL worktree"
        );
        assert_eq!(
            std::fs::read(repo.path.join("mixed_stale.txt")).unwrap(),
            b"new\r\nother\n"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_discard_hunk_symlink_rejects_eof_newline_mismatch() {
        use std::os::unix::fs::symlink;

        let repo = TestRepo::with_initial_commit();
        let link = repo.path.join("nl_link");
        symlink("old", &link).unwrap();
        let _ = std::process::Command::new("git")
            .current_dir(&repo.path)
            .args(["add", "nl_link"])
            .output()
            .unwrap();
        let _ = std::process::Command::new("git")
            .current_dir(&repo.path)
            .args(["commit", "-m", "add symlink"])
            .output()
            .unwrap();

        // Retarget symlink to `new\n` (with trailing LF) while patch expects `new` without LF.
        std::fs::remove_file(&link).unwrap();
        symlink("new\n", &link).unwrap();
        let stale_patch = "--- a/nl_link\n+++ b/nl_link\n@@ -1 +1 @@\n-old\n\\ No newline at end of file\n+new\n\\ No newline at end of file\n";
        assert!(
            discard_hunk(repo.path_str(), stale_patch.to_string())
                .await
                .is_err(),
            "must reject stale symlink patch when target EOF newline state differs"
        );
        assert_eq!(std::fs::read_link(&link).unwrap().to_str(), Some("new\n"));
    }

    #[tokio::test]
    async fn test_discard_hunk_mixed_eol_with_git_text_normalization() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[
                (".gitattributes", "*.txt text\n"),
                ("attr_mixed.txt", "old\nother\n"),
                ("autocrlf_mixed.txt", "a\nold\nc\n"),
            ],
        );

        // Case 1: `.gitattributes` `*.txt text` strips CR on `+new\r\n` in mixed-EOL worktree.
        std::fs::write(repo.path.join("attr_mixed.txt"), "new\r\nother\n").unwrap();
        let attr_patch =
            "--- a/attr_mixed.txt\n+++ b/attr_mixed.txt\n@@ -1,2 +1,2 @@\n-old\n+new\n other\n";
        discard_hunk(repo.path_str(), attr_patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("attr_mixed.txt")).unwrap(),
            b"old\nother\n"
        );

        // Case 2: `core.autocrlf=true` strips CR on context lines (`a\r\n`, `c\r\n`) while `+new\n` is LF.
        let _ = std::process::Command::new("git")
            .current_dir(&repo.path)
            .args(["config", "core.autocrlf", "true"])
            .output()
            .unwrap();
        std::fs::write(repo.path.join("autocrlf_mixed.txt"), "a\r\nnew\nc\r\n").unwrap();
        let ac_patch =
            "--- a/autocrlf_mixed.txt\n+++ b/autocrlf_mixed.txt\n@@ -1,3 +1,3 @@\n a\n-old\n+new\n c\n";
        discard_hunk(repo.path_str(), ac_patch.to_string())
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(repo.path.join("autocrlf_mixed.txt")).unwrap(),
            b"a\r\nold\nc\r\n"
        );
    }

    #[tokio::test]
    async fn test_discard_hunk_rejects_mixed_context_and_zero_context_duplicate_deletions() {
        let repo = TestRepo::with_initial_commit();
        repo.create_commit(
            "seed",
            &[("dup_ctx1.txt", "a\nb\n"), ("dup_ctx2.txt", "a\nb\nc\n")],
        );

        std::fs::write(repo.path.join("dup_ctx1.txt"), "b\n").unwrap();
        let patch1 =
            "--- a/dup_ctx1.txt\n+++ b/dup_ctx1.txt\n@@ -1,2 +1 @@\n-a\n b\n@@ -1 +0,0 @@\n-a\n";
        assert!(
            discard_hunk(repo.path_str(), patch1.to_string())
                .await
                .is_err(),
            "must reject duplicate deletion across context-bearing and zero-context hunks at start"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("dup_ctx1.txt")).unwrap(),
            "b\n"
        );

        std::fs::write(repo.path.join("dup_ctx2.txt"), "a\nc\n").unwrap();
        let patch2 =
            "--- a/dup_ctx2.txt\n+++ b/dup_ctx2.txt\n@@ -1,2 +1,1 @@\n a\n-b\n@@ -2 +1,0 @@\n-b\n";
        assert!(
            discard_hunk(repo.path_str(), patch2.to_string())
                .await
                .is_err(),
            "must reject duplicate deletion across context-bearing and zero-context hunks in middle"
        );
        assert_eq!(
            std::fs::read_to_string(repo.path.join("dup_ctx2.txt")).unwrap(),
            "a\nc\n"
        );
    }
}
