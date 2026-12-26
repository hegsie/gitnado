//! Agent guardrails (roadmap 4.1, issue #609): scan what a push is about to
//! publish before it leaves the machine.
//!
//! "Outgoing" is every commit reachable from the branch that no remote-tracking
//! ref has yet (`git log <branch> --not --remotes`), so a brand-new branch with
//! no upstream is covered as well as one that is simply ahead. Only lines those
//! commits ADD are scanned: a commit that removes a leaked key is the fix, not
//! the leak.
//!
//! The scan is the Vibe Check's local secret scan — regex only, no model and
//! no network — so it is fast and deterministic enough to sit in front of
//! every push.

use std::path::Path;

use serde::Serialize;
use tauri::command;

use crate::commands::ai::detect_secrets;
use crate::error::{GitnadoError, Result};
use crate::services::ai::{AnalysisFinding, RiskLevel, Severity};
use crate::utils::create_command;

/// Diff text beyond this is not scanned; the result says so.
const MAX_SCAN_BYTES: usize = 20 * 1024 * 1024;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutgoingScan {
    /// The branch that was scanned.
    pub branch: String,
    /// Commits the push would publish.
    pub commits: usize,
    pub findings: Vec<AnalysisFinding>,
    pub risk_level: RiskLevel,
    /// The outgoing diff was larger than the scan limit; the tail was skipped.
    pub truncated: bool,
}

fn git(repo: &str, args: &[&str]) -> Result<std::process::Output> {
    create_command("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()
        .map_err(|e| GitnadoError::OperationFailed(format!("Failed to run git: {e}")))
}

fn parse_hunk_prefix_cols(line: &str) -> Option<usize> {
    let at_count = line.bytes().take_while(|&b| b == b'@').count();
    if at_count >= 2 && line.as_bytes().get(at_count) == Some(&b' ') {
        Some(at_count - 1)
    } else {
        None
    }
}

const COMMIT_MARKER_PREFIX: &str = "__GITNADO_COMMIT__ ";

struct ParsedOutgoingDiff {
    added: String,
    unscanned_merge_files: Vec<(String, Vec<String>, String)>,
    had_unscanned_binary: bool,
}

fn unquote_git_path(raw: &str) -> Option<String> {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let bytes = &raw.as_bytes()[1..raw.len() - 1];
        let mut out = Vec::with_capacity(bytes.len());
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 1;
                if i >= bytes.len() {
                    return None;
                }
                match bytes[i] {
                    b'\\' => out.push(b'\\'),
                    b'"' => out.push(b'"'),
                    b'a' => out.push(0x07),
                    b'b' => out.push(0x08),
                    b'f' => out.push(0x0c),
                    b'n' => out.push(b'\n'),
                    b'r' => out.push(b'\r'),
                    b't' => out.push(b'\t'),
                    b'v' => out.push(0x0b),
                    b'0'..=b'7' => {
                        if i + 2 >= bytes.len() {
                            return None;
                        }
                        let (d0, d1, d2) = (bytes[i], bytes[i + 1], bytes[i + 2]);
                        if !(b'0'..=b'7').contains(&d1) || !(b'0'..=b'7').contains(&d2) {
                            return None;
                        }
                        let val = ((d0 - b'0') as u16) * 64
                            + ((d1 - b'0') as u16) * 8
                            + ((d2 - b'0') as u16);
                        if val > 255 {
                            return None;
                        }
                        out.push(val as u8);
                        i += 2;
                    }
                    _ => return None,
                }
                i += 1;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).ok()
    } else {
        Some(raw.to_string())
    }
}

fn push_attributed_line(out: &mut String, content: &str) {
    // Separate any content starting with `++` from the leading `+` so
    // committed lines like `++ b/fake` can never spoof a `\n+++ b/`
    // file header while remaining fully visible to secret regexes.
    if content.starts_with("++") {
        out.push_str("\n+ ");
    } else {
        out.push_str("\n+");
    }
    out.push_str(content);
}

/// Only file headers and added lines, in a shape `detect_secrets` can attribute
/// to a file (it looks back for the nearest `\n+++ b/` header).
///
/// Tracking hunk state distinguishes real outside-hunk `+++ b/...` file headers
/// from added content lines that begin with `++` (which unified diffs emit as
/// `+++...`) and combined `--cc` merge hunks (`@@@ ... @@@`) where only lines
/// whose entire parent-column prefix consists of `+` are newly added by the
/// merge commit itself. Also records any `diff --cc` sections where git ignored
/// `--text` and emitted `Binary files differ` so the caller can fall back to
/// per-parent two-way `--text` diffs.
fn parse_outgoing_diff(patch: &str) -> ParsedOutgoingDiff {
    let mut out = String::with_capacity(patch.len() / 2);
    let mut in_hunk = false;
    let mut prefix_cols = 1usize;
    let mut current_commit: Option<(String, Vec<String>)> = None;
    let mut current_cc_path: Option<String> = None;
    let mut unscanned_merge_files = Vec::new();
    let mut had_unscanned_binary = false;

    for line in patch.lines() {
        // Hunk lines always begin with ' ', '+', '-', or '\', never '_', so the
        // commit marker is unambiguous even right after a commit's final hunk.
        if let Some(rest) = line.strip_prefix(COMMIT_MARKER_PREFIX) {
            in_hunk = false;
            prefix_cols = 1;
            current_cc_path = None;
            let mut parts = rest.split_whitespace();
            if let Some(oid) = parts.next() {
                let parents: Vec<String> = parts.map(|p| p.to_string()).collect();
                current_commit = Some((oid.to_string(), parents));
            }
            continue;
        }

        if line.starts_with("diff --git ") {
            in_hunk = false;
            prefix_cols = 1;
            current_cc_path = None;
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("diff --cc ")
            .or_else(|| line.strip_prefix("diff --combined "))
        {
            in_hunk = false;
            prefix_cols = 1;
            current_cc_path = unquote_git_path(rest);
            continue;
        }

        if let Some(cols) = parse_hunk_prefix_cols(line) {
            in_hunk = true;
            prefix_cols = cols;
            continue;
        }

        if !in_hunk {
            if line.starts_with("+++ ") {
                out.push('\n');
                out.push_str(line);
            } else if line == "Binary files differ"
                || (line.starts_with("Binary files ") && line.ends_with(" differ"))
            {
                if let (Some((oid, parents)), Some(path)) =
                    (current_commit.as_ref(), current_cc_path.as_ref())
                {
                    if parents.len() >= 2 {
                        unscanned_merge_files.push((oid.clone(), parents.clone(), path.clone()));
                        continue;
                    }
                }
                had_unscanned_binary = true;
            }
            continue;
        }

        let bytes = line.as_bytes();
        if bytes.len() >= prefix_cols && bytes[..prefix_cols].iter().all(|&b| b == b'+') {
            push_attributed_line(&mut out, &line[prefix_cols..]);
        }
    }
    out.push('\n');
    ParsedOutgoingDiff {
        added: out,
        unscanned_merge_files,
        had_unscanned_binary,
    }
}

/// Extract the raw added content lines from a two-way unified diff, returning
/// `None` if git still reported `Binary files differ` outside any hunk.
fn extract_two_way_added_lines(patch: &str) -> Option<Vec<String>> {
    let mut lines = Vec::new();
    let mut in_hunk = false;
    for line in patch.lines() {
        if line.starts_with("diff --git ") {
            in_hunk = false;
            continue;
        }
        if parse_hunk_prefix_cols(line).is_some() {
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            if line == "Binary files differ"
                || (line.starts_with("Binary files ") && line.ends_with(" differ"))
            {
                return None;
            }
            continue;
        }
        if let Some(content) = line.strip_prefix('+') {
            lines.push(content.to_string());
        }
    }
    Some(lines)
}

/// For a path inside a merge commit whose `--cc` section emitted `Binary files
/// differ` (because git ignores `--text` on combined diffs when `-diff` is set
/// or the file contains a NUL byte), run two-way `git diff --text` against each
/// parent and return only the lines added relative to EVERY parent.
///
/// Returns `Ok(Some(added_lines))` when every parent diff succeeded within the
/// remaining byte budget, or `Ok(None)` when the path could not be scanned
/// completely (caller must set `truncated = true`).
fn scan_merge_binary_fallback(
    repo: &str,
    merge_oid: &str,
    parents: &[String],
    file_path: &str,
    remaining_budget: &mut usize,
) -> Result<Option<Vec<String>>> {
    let mut per_parent: Vec<Vec<String>> = Vec::with_capacity(parents.len());
    for parent in parents {
        if *remaining_budget == 0 {
            return Ok(None);
        }
        let diff = git(
            repo,
            &[
                "-c",
                "core.quotePath=false",
                "--literal-pathspecs",
                "diff",
                "--text",
                "--no-textconv",
                "--no-ext-diff",
                "--no-color",
                parent,
                merge_oid,
                "--",
                file_path,
            ],
        )?;
        // Git only emitted `diff --cc <file_path> ... Binary files differ` because
        // `file_path` differs from every parent; empty output means the pathspec
        // did not match or the wrong commit was diffed, so fail closed.
        if !diff.status.success() || diff.stdout.is_empty() || diff.stdout.len() > *remaining_budget
        {
            return Ok(None);
        }
        *remaining_budget = remaining_budget.saturating_sub(diff.stdout.len());
        let text = String::from_utf8_lossy(&diff.stdout);
        let Some(added) = extract_two_way_added_lines(&text) else {
            return Ok(None);
        };
        per_parent.push(added);
    }

    let Some((first, rest)) = per_parent.split_first() else {
        return Ok(Some(Vec::new()));
    };
    let mut other_counts: Vec<std::collections::HashMap<&str, usize>> = rest
        .iter()
        .map(|lines| {
            let mut map = std::collections::HashMap::new();
            for l in lines {
                *map.entry(l.as_str()).or_insert(0) += 1;
            }
            map
        })
        .collect();

    let mut common = Vec::new();
    for line in first {
        if other_counts
            .iter()
            .all(|counts| counts.get(line.as_str()).copied().unwrap_or(0) > 0)
        {
            for counts in &mut other_counts {
                if let Some(c) = counts.get_mut(line.as_str()) {
                    *c -= 1;
                }
            }
            common.push(line.clone());
        }
    }
    Ok(Some(common))
}

fn risk_of(findings: &[AnalysisFinding]) -> RiskLevel {
    if findings
        .iter()
        .any(|f| matches!(f.severity, Severity::Error))
    {
        RiskLevel::High
    } else if findings
        .iter()
        .any(|f| matches!(f.severity, Severity::Warning))
    {
        RiskLevel::Medium
    } else {
        RiskLevel::Low
    }
}

pub fn scan_outgoing_in(repo: &str, branch: &str) -> Result<OutgoingScan> {
    if branch.starts_with('-') {
        return Err(GitnadoError::OperationFailed(
            "Branch name must not start with '-'".into(),
        ));
    }
    if !Path::new(repo).exists() {
        return Err(GitnadoError::RepositoryNotFound(repo.to_string()));
    }
    let refname = format!("refs/heads/{branch}");

    let count = git(
        repo,
        &["rev-list", "--count", &refname, "--not", "--remotes"],
    )?;
    if !count.status.success() {
        return Err(GitnadoError::OperationFailed(format!(
            "Could not list the commits to push: {}",
            String::from_utf8_lossy(&count.stderr).trim()
        )));
    }
    let commits: usize = String::from_utf8_lossy(&count.stdout)
        .trim()
        .parse()
        .unwrap_or(0);
    if commits == 0 {
        return Ok(OutgoingScan {
            branch: branch.to_string(),
            commits: 0,
            findings: vec![],
            risk_level: RiskLevel::Low,
            truncated: false,
        });
    }

    let log = git(
        repo,
        &[
            "-c",
            "core.quotePath=false",
            "log",
            "-p",
            "--text",
            "--no-textconv",
            "--cc",
            "--no-color",
            "--no-ext-diff",
            "--format=__GITNADO_COMMIT__ %H %P",
            &refname,
            "--not",
            "--remotes",
        ],
    )?;
    if !log.status.success() {
        return Err(GitnadoError::OperationFailed(format!(
            "Could not read the commits to push: {}",
            String::from_utf8_lossy(&log.stderr).trim()
        )));
    }
    let mut truncated = log.stdout.len() > MAX_SCAN_BYTES;
    let bytes = &log.stdout[..log.stdout.len().min(MAX_SCAN_BYTES)];
    let mut remaining_budget = MAX_SCAN_BYTES.saturating_sub(bytes.len());
    let parsed = parse_outgoing_diff(&String::from_utf8_lossy(bytes));
    let mut added = parsed.added;
    if parsed.had_unscanned_binary {
        truncated = true;
    }

    for (merge_oid, parents, file_path) in parsed.unscanned_merge_files {
        match scan_merge_binary_fallback(
            repo,
            &merge_oid,
            &parents,
            &file_path,
            &mut remaining_budget,
        )? {
            Some(lines) if !lines.is_empty() => {
                added.push_str("\n+++ b/");
                added.push_str(&file_path);
                for line in lines {
                    push_attributed_line(&mut added, &line);
                }
                added.push('\n');
            }
            Some(_) => {}
            None => {
                truncated = true;
            }
        }
    }

    let mut findings = detect_secrets(&added);
    // One finding per (file, message): the same key repeated across several
    // commits of one push is one problem to fix.
    let mut seen = std::collections::HashSet::new();
    findings.retain(|f| seen.insert((f.file_path.clone(), f.message.clone())));

    Ok(OutgoingScan {
        branch: branch.to_string(),
        commits,
        risk_level: risk_of(&findings),
        findings,
        truncated,
    })
}

/// Scan the commits a push of `branch` would publish for secrets.
#[command]
pub async fn scan_outgoing_changes(path: String, branch: String) -> Result<OutgoingScan> {
    crate::utils::blocking_git(move || scan_outgoing_in(&path, &branch)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_utils::TestRepo;

    const AWS: &str = "aws_key = AKIAABCDEFGHIJKLMNOP\n";

    /// A repo whose main is "pushed" (a remote-tracking ref points at it).
    fn pushed_repo() -> TestRepo {
        let t = TestRepo::with_initial_commit();
        let head = t.repo().head().unwrap().target().unwrap();
        t.repo()
            .reference("refs/remotes/origin/main", head, true, "test")
            .unwrap();
        t
    }

    #[tokio::test]
    async fn gitattributes_minus_diff_cannot_hide_a_secret() {
        let t = pushed_repo();
        t.create_commit(
            "try to hide secret via gitattributes",
            &[(".gitattributes", "* -diff\n"), ("secret.env", AWS)],
        );
        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert_eq!(scan.findings.len(), 1);
        assert_eq!(scan.findings[0].file_path.as_deref(), Some("secret.env"));
    }

    #[tokio::test]
    async fn a_secret_introduced_in_a_merge_commit_is_found() {
        let t = pushed_repo();
        t.create_branch("side");
        t.checkout_branch("side");
        t.create_commit("side change", &[("side.txt", "ok\n")]);
        t.checkout_branch("main");
        t.create_commit("main change", &[("main.txt", "ok\n")]);

        // Create a merge commit that also introduces a secret during resolution
        let repo = t.repo();
        let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let side_commit = repo
            .revparse_single("side")
            .unwrap()
            .peel_to_commit()
            .unwrap();
        std::fs::write(t.path.join("merged.env"), AWS).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("merged.env")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "merge side with secret",
            &tree,
            &[&main_commit, &side_commit],
        )
        .unwrap();

        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("merged.env")),
            "expected merge commit secret to be detected, got {:?}",
            scan.findings
        );
    }

    #[tokio::test]
    async fn lines_starting_with_double_plus_cannot_bypass_secret_scan() {
        let t = pushed_repo();
        t.create_commit(
            "add lines starting with ++",
            &[
                ("double_plus.txt", "++AKIAABCDEFGHIJKLMNOP\n"),
                ("double_plus_pw.txt", "++password = \"supersecret123\"\n"),
                (
                    "header_spoof.txt",
                    "++ b/fake.env\n++AKIA1234567890ABCDEF\n",
                ),
            ],
        );
        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("double_plus.txt")),
            "expected ++AKIA line to be detected, got {:?}",
            scan.findings
        );
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("double_plus_pw.txt")),
            "expected ++password line to be detected, got {:?}",
            scan.findings
        );
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("header_spoof.txt")),
            "expected header_spoof.txt attribution to stay intact, got {:?}",
            scan.findings
        );
        assert!(
            !scan
                .findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("fake.env")),
            "committed ++ b/ line must not spoof file attribution: {:?}",
            scan.findings
        );
    }

    #[tokio::test]
    async fn clean_merge_of_already_pushed_remote_history_does_not_rescan_remote_secrets() {
        let t = pushed_repo();
        // Advance origin/main with a commit that already exists on the remote
        t.create_branch("remote_work");
        t.checkout_branch("remote_work");
        let remote_oid = t.create_commit("already pushed remote commit", &[("remote.env", AWS)]);
        t.repo()
            .reference(
                "refs/remotes/origin/main",
                remote_oid,
                true,
                "update remote",
            )
            .unwrap();

        // Local main has an unrelated commit and cleanly merges origin/main
        t.checkout_branch("main");
        t.create_commit("local work", &[("local.txt", "clean\n")]);
        let repo = t.repo();
        let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let remote_commit = repo.find_commit(remote_oid).unwrap();
        std::fs::write(t.path.join("remote.env"), AWS).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("remote.env")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "Merge remote-tracking branch 'origin/main'",
            &tree,
            &[&main_commit, &remote_commit],
        )
        .unwrap();

        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings.is_empty(),
            "clean merge of already-pushed origin/main must not rescan remote.env, got {:?}",
            scan.findings
        );
    }

    #[tokio::test]
    async fn merge_commit_secret_under_gitattributes_minus_diff_is_found() {
        let t = pushed_repo();
        t.create_branch("side");
        t.checkout_branch("side");
        t.create_commit("side change", &[("side.txt", "ok\n")]);
        t.checkout_branch("main");
        t.create_commit(
            "add minus-diff gitattributes",
            &[(".gitattributes", "* -diff\n"), ("main.txt", "ok\n")],
        );

        let repo = t.repo();
        let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let side_commit = repo
            .revparse_single("side")
            .unwrap()
            .peel_to_commit()
            .unwrap();
        std::fs::write(t.path.join("secret.env"), AWS).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("secret.env")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "merge side with -diff secret",
            &tree,
            &[&main_commit, &side_commit],
        )
        .unwrap();

        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("secret.env")),
            "expected merge secret under * -diff to be detected, got {:?}",
            scan.findings
        );
    }

    #[tokio::test]
    async fn merge_commit_secret_in_nul_byte_file_is_found() {
        let t = pushed_repo();
        t.create_branch("side");
        t.checkout_branch("side");
        t.create_commit("side change", &[("side.txt", "ok\n")]);
        t.checkout_branch("main");
        t.create_commit("main change", &[("main.txt", "ok\n")]);

        let repo = t.repo();
        let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let side_commit = repo
            .revparse_single("side")
            .unwrap()
            .peel_to_commit()
            .unwrap();
        let mut payload = b"header\0binary\n".to_vec();
        payload.extend_from_slice(AWS.as_bytes());
        std::fs::write(t.path.join("blob.dat"), &payload).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("blob.dat")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "merge side with NUL-byte secret file",
            &tree,
            &[&main_commit, &side_commit],
        )
        .unwrap();

        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("blob.dat")),
            "expected merge secret in NUL-byte file to be detected, got {:?}",
            scan.findings
        );
    }

    #[tokio::test]
    async fn older_merge_with_binary_secret_after_newer_merge_text_hunk_is_still_caught() {
        let t = pushed_repo();
        // First (older) merge introduces a -diff secret file
        t.create_branch("side1");
        t.checkout_branch("side1");
        t.create_commit("side1", &[("side1.txt", "clean\n")]);
        t.checkout_branch("main");
        t.create_commit("main1", &[(".gitattributes", "*.dat -diff\n")]);

        {
            let repo = t.repo();
            let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
            let side_commit = repo
                .revparse_single("side1")
                .unwrap()
                .peel_to_commit()
                .unwrap();
            std::fs::write(t.path.join("secret.dat"), AWS).unwrap();
            let mut index = repo.index().unwrap();
            index.add_path(std::path::Path::new("secret.dat")).unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            repo.commit(
                Some("HEAD"),
                &sig,
                &sig,
                "older merge with -diff secret",
                &tree,
                &[&main_commit, &side_commit],
            )
            .unwrap();
        }

        // Second (newer) merge adds a normal text hunk so git log emits its hunk BEFORE the older merge's COMMIT_MARKER
        t.create_branch("side2");
        t.checkout_branch("side2");
        t.create_commit("side2", &[("side2.txt", "branch2\n")]);
        t.checkout_branch("main");
        t.create_commit("main2", &[("shared.txt", "main2\n")]);
        {
            let repo = t.repo();
            let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
            let side_commit = repo
                .revparse_single("side2")
                .unwrap()
                .peel_to_commit()
                .unwrap();
            std::fs::write(t.path.join("shared.txt"), "main2\nmerged-text-hunk\n").unwrap();
            let mut index = repo.index().unwrap();
            index.add_path(std::path::Path::new("shared.txt")).unwrap();
            index.write().unwrap();
            let tree_id = index.write_tree().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            repo.commit(
                Some("HEAD"),
                &sig,
                &sig,
                "newer merge with text hunk",
                &tree,
                &[&main_commit, &side_commit],
            )
            .unwrap();
        }

        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some("secret.dat")),
            "expected older merge -diff secret after newer merge text hunk to be caught, got {:?}",
            scan.findings
        );
    }

    #[test]
    fn unquote_git_path_preserves_whitespace_decodes_escapes_and_fails_closed() {
        assert_eq!(
            unquote_git_path("trailing space "),
            Some("trailing space ".to_string())
        );
        assert_eq!(
            unquote_git_path(r#""a\tb\nc\"d\\e\303\251""#),
            Some("a\tb\nc\"d\\eé".to_string())
        );
        assert_eq!(
            unquote_git_path(r#""\a\b\f\r\v""#),
            Some("\x07\x08\x0c\r\x0b".to_string())
        );
        // Invalid octal (>255), invalid escape, truncated escape, and non-UTF-8 fail closed
        assert_eq!(unquote_git_path(r#""\400""#), None);
        assert_eq!(unquote_git_path(r#""\x""#), None);
        assert_eq!(unquote_git_path(r#""\377""#), None);
    }

    #[tokio::test]
    async fn merge_binary_secret_with_pathspec_magic_filename_is_caught() {
        let t = pushed_repo();
        t.create_branch("side");
        t.checkout_branch("side");
        t.create_commit("side work", &[("side.txt", "clean\n")]);
        t.checkout_branch("main");
        t.create_commit("main attr", &[(".gitattributes", "* -diff\n")]);

        let weird_name = ":(top)secret .dat ";
        {
            let repo = t.repo();
            let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
            let side_commit = repo
                .revparse_single("side")
                .unwrap()
                .peel_to_commit()
                .unwrap();
            // Build the merge tree directly via git2's TreeBuilder so filenames
            // containing `:` and trailing spaces work on Windows NTFS as well.
            let blob_id = repo.blob(AWS.as_bytes()).unwrap();
            let main_tree = main_commit.tree().unwrap();
            let mut builder = repo.treebuilder(Some(&main_tree)).unwrap();
            builder.insert(weird_name, blob_id, 0o100644).unwrap();
            let tree_id = builder.write().unwrap();
            let tree = repo.find_tree(tree_id).unwrap();
            let sig = git2::Signature::now("Test", "test@example.com").unwrap();
            repo.commit(
                Some("HEAD"),
                &sig,
                &sig,
                "merge with pathspec-magic trailing-space filename",
                &tree,
                &[&main_commit, &side_commit],
            )
            .unwrap();
        }

        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings
                .iter()
                .any(|f| f.file_path.as_deref() == Some(weird_name)),
            "expected secret in pathspec-magic/trailing-space file to be caught, got {:?}",
            scan.findings
        );
    }

    #[tokio::test]
    async fn clean_merge_with_minus_diff_remote_secret_does_not_rescan_remote_history() {
        let t = pushed_repo();
        t.create_branch("remote_work");
        t.checkout_branch("remote_work");
        let remote_oid = t.create_commit(
            "remote commit with -diff secret",
            &[(".gitattributes", "* -diff\n"), ("remote.env", AWS)],
        );
        t.repo()
            .reference(
                "refs/remotes/origin/main",
                remote_oid,
                true,
                "update remote",
            )
            .unwrap();

        t.checkout_branch("main");
        t.create_commit("local work", &[("local.txt", "clean\n")]);
        let repo = t.repo();
        let main_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let remote_commit = repo.find_commit(remote_oid).unwrap();
        std::fs::write(t.path.join(".gitattributes"), "* -diff\n").unwrap();
        std::fs::write(t.path.join("remote.env"), AWS).unwrap();
        let mut index = repo.index().unwrap();
        index
            .add_path(std::path::Path::new(".gitattributes"))
            .unwrap();
        index.add_path(std::path::Path::new("remote.env")).unwrap();
        index.write().unwrap();
        let tree_id = index.write_tree().unwrap();
        let tree = repo.find_tree(tree_id).unwrap();
        let sig = git2::Signature::now("Test", "test@example.com").unwrap();
        repo.commit(
            Some("HEAD"),
            &sig,
            &sig,
            "Merge remote-tracking branch 'origin/main'",
            &tree,
            &[&main_commit, &remote_commit],
        )
        .unwrap();

        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert!(
            scan.findings.is_empty(),
            "clean merge of already-pushed -diff remote secret must not rescan remote.env, got {:?}",
            scan.findings
        );
    }

    #[tokio::test]
    async fn nothing_outgoing_is_clean() {
        let t = pushed_repo();
        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert_eq!(scan.commits, 0);
        assert!(scan.findings.is_empty());
    }

    #[tokio::test]
    async fn a_secret_added_in_an_unpushed_commit_is_found_with_its_file() {
        let t = pushed_repo();
        t.create_commit("add config", &[("config/aws.env", AWS)]);
        t.create_commit("unrelated", &[("notes.txt", "hello")]);
        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert_eq!(scan.commits, 2);
        assert_eq!(scan.findings.len(), 1);
        assert_eq!(
            scan.findings[0].file_path.as_deref(),
            Some("config/aws.env")
        );
        assert!(matches!(scan.risk_level, RiskLevel::High));
    }

    #[tokio::test]
    async fn a_new_branch_without_upstream_is_scanned_from_where_it_left_the_remote() {
        let t = pushed_repo();
        t.create_branch("agent/task");
        t.checkout_branch("agent/task");
        t.create_commit(
            "leak",
            &[("k.pem", "-----BEGIN RSA PRIVATE KEY-----\nabc\n")],
        );
        let scan = scan_outgoing_changes(t.path_str(), "agent/task".into())
            .await
            .unwrap();
        assert_eq!(scan.commits, 1);
        assert_eq!(scan.findings[0].message, "Private key detected in diff");
    }

    #[tokio::test]
    async fn removing_a_secret_is_not_flagged_and_already_pushed_secrets_are_not_rescanned() {
        let t = TestRepo::with_initial_commit();
        t.create_commit("old leak", &[("aws.env", AWS)]);
        let head = t.repo().head().unwrap().target().unwrap();
        t.repo()
            .reference("refs/remotes/origin/main", head, true, "test")
            .unwrap();
        t.create_commit("remove leak", &[("aws.env", "aws_key = from-vault\n")]);
        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        assert_eq!(scan.commits, 1);
        assert!(scan.findings.is_empty(), "{:?}", scan.findings);
    }

    #[tokio::test]
    async fn the_same_secret_in_several_commits_is_reported_once() {
        let t = pushed_repo();
        t.create_commit("one", &[("a.env", AWS)]);
        t.create_commit("two", &[("a.env", format!("{AWS}x = 1\n").as_str())]);
        t.create_commit("three", &[("b.env", AWS)]);
        let scan = scan_outgoing_changes(t.path_str(), "main".into())
            .await
            .unwrap();
        let mut files: Vec<String> = scan
            .findings
            .iter()
            .map(|f| f.file_path.clone().unwrap())
            .collect();
        files.sort();
        assert_eq!(files, vec!["a.env".to_string(), "b.env".to_string()]);
    }

    #[tokio::test]
    async fn flag_like_and_unknown_branches_are_errors() {
        let t = pushed_repo();
        assert!(scan_outgoing_changes(t.path_str(), "--all".into())
            .await
            .is_err());
        assert!(scan_outgoing_changes(t.path_str(), "nope".into())
            .await
            .is_err());
    }

    #[test]
    fn only_added_lines_and_headers_are_kept() {
        let patch =
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old secret\n+new line\n context\n";
        let parsed = parse_outgoing_diff(patch);
        assert_eq!(parsed.added, "\n+++ b/x\n+new line\n");
        assert!(parsed.unscanned_merge_files.is_empty());
        assert!(!parsed.had_unscanned_binary);
    }
}
