//! Operation timeline (roadmap 4.6): one read-only view over the places Git
//! and Gitnado record what happened to a repository.
//!
//! Every source is read on its own and in pages, so a broken one cannot hide
//! the others and a long history does not have to be loaded at once. Nothing
//! here writes: in particular `Repository::reflog` creates an empty log file
//! when there is none, so it is only called for refs that have one.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use git2::{Oid, Repository, Tree};
use serde::{Deserialize, Serialize};
use tauri::command;

use super::checkpoint::{trailer, CHECKPOINT_REF_PREFIX};
use super::diff::{tree_files, tree_patch, CommitFileEntry};
use super::undo::parse_reflog_action;
use crate::error::{GitnadoError, Result};
use crate::models::DiffFile;

const DEFAULT_PAGE: usize = 50;
const MAX_PAGE: usize = 200;
/// A checkout between distant branches can touch most of the repository
const MAX_FILES: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TimelineSource {
    /// HEAD movements of this worktree: what Undo and Redo step through
    Undo,
    /// Movements of branches, and of HEAD in other worktrees, that are not
    /// already part of [`TimelineSource::Undo`]
    Reflog,
    Stash,
    Checkpoint,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEntry {
    /// Stable while the timeline is open, also when new entries are recorded
    pub id: String,
    pub source: TimelineSource,
    pub title: String,
    /// Unix timestamp (seconds), or `None` when it could not be read
    pub timestamp: Option<i64>,
    pub author: Option<String>,
    /// The ref the entry belongs to: `HEAD`, a branch, or `stash@{n}`
    pub ref_name: Option<String>,
    /// Name of the worktree the entry was recorded in, when it has one
    pub worktree: Option<String>,
    /// Agent session a checkpoint was taken for
    pub session_id: Option<String>,
    /// State after the entry
    pub oid: String,
    /// State before it. `None` when the entry created the ref, or when the
    /// commit itself names what to compare with (stashes, checkpoints)
    pub base_oid: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePage {
    pub entries: Vec<TimelineEntry>,
    pub has_more: bool,
    /// Opaque single-use continuation for this repository and source.
    pub next_cursor: Option<String>,
    /// Set when parts of this source could not be read
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePreview {
    pub files: Vec<CommitFileEntry>,
    pub total_files: usize,
    /// Why there is nothing to compare. `None` means `files` is the answer,
    /// even if it is empty
    pub unavailable: Option<String>,
}

/// Entries of one source, newest first, with what could not be read.
type Listing = (Vec<TimelineEntry>, Vec<String>);

fn open(path: &str) -> Result<Repository> {
    Ok(Repository::open(Path::new(path))?)
}

fn worktree_name(repo: &Repository) -> Option<String> {
    let dir = repo.workdir()?;
    Some(dir.file_name()?.to_string_lossy().into_owned())
}

fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

/// One ref's reflog as timeline entries, in log order.
fn log_entries(
    repo: &Repository,
    ref_name: &str,
    label: &str,
    source: TimelineSource,
    scope: &str,
) -> Result<Vec<TimelineEntry>> {
    if !repo.reference_has_log(ref_name)? {
        return Ok(Vec::new());
    }
    let reflog = repo.reflog(ref_name)?;
    let len = reflog.len();
    let worktree = worktree_name(repo).filter(|_| ref_name == "HEAD");
    Ok(reflog
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let message = entry.message().ok().flatten().unwrap_or("").to_string();
            let new = entry.id_new().to_string();
            let title = if message.is_empty() {
                format!("Moved to {}", short(&new))
            } else {
                parse_reflog_action(&message).1
            };
            let committer = entry.committer();
            TimelineEntry {
                // Counted from the oldest entry: new ones are added at the top
                id: format!("{scope}{ref_name}@{}", len - index),
                source,
                title,
                timestamp: Some(committer.when().seconds()),
                author: committer.name().ok().map(str::to_string),
                ref_name: Some(label.to_string()),
                worktree: worktree.clone(),
                session_id: None,
                oid: new,
                base_oid: Some(entry.id_old())
                    .filter(|oid| !oid.is_zero())
                    .map(|oid| oid.to_string()),
            }
        })
        .collect())
}

fn undo_entries(repo: &Repository) -> Result<Listing> {
    let mut entries = log_entries(repo, "HEAD", "HEAD", TimelineSource::Undo, "")?;
    // Stable sort ensures newest-first order for source merging even if the
    // system clock moved backward between reflog writes, preserving reflog
    // order for ties.
    entries.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
    Ok((entries, Vec::new()))
}

/// The same movement recorded in two logs: Git writes one line to HEAD's log
/// and one to the branch's when it moves the branch that is checked out.
type Movement = (String, Option<String>, Option<i64>, String);
type BranchMovement = (String, Movement);

fn movement(entry: &TimelineEntry) -> Movement {
    (
        entry.oid.clone(),
        entry.base_oid.clone(),
        entry.timestamp,
        entry.title.clone(),
    )
}

fn looks_like_full_oid(value: &str) -> bool {
    value.len() == 40 && value.bytes().all(|b| b.is_ascii_hexdigit())
}

struct NameInterval {
    id: usize,
    start_ts: i64,
    end_ts: i64,
    /// Present when this interval began via a silent libgit2 `branch: renamed`
    /// (lowercase) record that `HEAD`'s reflog does not contain.
    silent_rename: Option<(i64, Oid, String)>,
}

/// Single-pass index of local-branch rename intervals so `head_branch_movements`
/// never re-parses branch reflogs per checkout, handles subsequent renames after
/// `HEAD` switches away, preserves mixed libgit2 + CLI chains, and declines to
/// apply silent rewinds when same-second branch-name reuse makes ownership ambiguous.
struct RenameIndex {
    by_name: HashMap<String, Vec<NameInterval>>,
}

impl RenameIndex {
    fn build(repo: &Repository, ref_names: &[String]) -> Self {
        let mut by_name: HashMap<String, Vec<NameInterval>> = HashMap::new();
        let mut next_id = 0usize;
        for name in ref_names {
            let Some(label) = name.strip_prefix("refs/heads/") else {
                continue;
            };
            let Ok(true) = repo.reference_has_log(name) else {
                continue;
            };
            let Ok(reflog) = repo.reflog(name) else {
                continue;
            };
            let mut current = label.to_string();
            let mut end_ts = i64::MAX;
            for entry in reflog.iter() {
                let message = entry.message().ok().flatten().unwrap_or("");
                if let Some(prev) = renamed_from_branch(message, &current) {
                    let ts = entry.committer().when().seconds();
                    let silent_rename = message
                        .starts_with("branch: renamed refs/heads/")
                        .then(|| (ts, entry.id_new(), prev.clone()));
                    by_name.entry(current).or_default().push(NameInterval {
                        id: next_id,
                        start_ts: ts,
                        end_ts,
                        silent_rename,
                    });
                    next_id += 1;
                    current = prev;
                    end_ts = ts;
                }
            }
            by_name.entry(current).or_default().push(NameInterval {
                id: next_id,
                start_ts: i64::MIN,
                end_ts,
                silent_rename: None,
            });
            next_id += 1;
        }
        Self { by_name }
    }

    /// Return the unique silent libgit2 rename for `branch` at `session_end_ts`,
    /// or `None` if no silent rename applies or if multiple branches held
    /// `branch` at `session_end_ts` (ambiguous same-second name reuse).
    fn silent_rename_for(
        &self,
        branch: &str,
        session_end_ts: i64,
    ) -> Option<(usize, i64, Oid, &str)> {
        let intervals = self.by_name.get(branch)?;
        let mut matched: Option<&NameInterval> = None;
        for iv in intervals {
            if iv.start_ts <= session_end_ts && session_end_ts <= iv.end_ts {
                if matched.is_some() {
                    return None;
                }
                matched = Some(iv);
            }
        }
        let iv = matched?;
        let (ts, oid, prev) = iv.silent_rename.as_ref()?;
        Some((iv.id, *ts, *oid, prev.as_str()))
    }
}

/// Walk a worktree's HEAD reflog from newest to oldest, tracking which local
/// branch HEAD was attached to at each entry so branch reflog deduplication
/// only suppresses the checked-out branch's mirror line.
fn head_branch_movements(repo: &Repository, renames: &RenameIndex) -> HashSet<BranchMovement> {
    let mut found = HashSet::new();
    let Ok(true) = repo.reference_has_log("HEAD") else {
        return found;
    };
    let Ok(reflog) = repo.reflog("HEAD") else {
        return found;
    };
    let mut active_branch = repo
        .find_reference("HEAD")
        .ok()
        .and_then(|r| r.symbolic_target().ok().flatten().map(str::to_string))
        .and_then(|t| t.strip_prefix("refs/heads/").map(str::to_string));
    let mut session_end_ts: i64 = i64::MAX;

    for entry in reflog.iter() {
        let message = entry.message().ok().flatten().unwrap_or("");
        let entry_ts = entry.committer().when().seconds();
        let entry_new_oid = entry.id_new();
        let mut used_intervals = Vec::new();
        while let Some(branch) = active_branch.as_deref() {
            let Some((iv_id, rename_ts, rename_oid, prev)) =
                renames.silent_rename_for(branch, session_end_ts)
            else {
                break;
            };
            if used_intervals.contains(&iv_id) {
                break;
            }
            if entry_ts < rename_ts || (entry_ts == rename_ts && entry_new_oid == rename_oid) {
                used_intervals.push(iv_id);
                active_branch = Some(prev.to_string());
                session_end_ts = rename_ts;
            } else {
                break;
            }
        }
        let new = entry_new_oid.to_string();
        let title = if message.is_empty() {
            format!("Moved to {}", short(&new))
        } else {
            parse_reflog_action(message).1
        };
        let mv: Movement = (
            new,
            Some(entry.id_old())
                .filter(|oid| !oid.is_zero())
                .map(|oid| oid.to_string()),
            Some(entry_ts),
            title,
        );
        if let Some(branch) = &active_branch {
            found.insert((branch.clone(), mv));
        }
        if let Some(rest) = message.strip_prefix("checkout: moving from ") {
            if let Some((from, _to)) = rest.split_once(" to ") {
                active_branch = if looks_like_full_oid(from) {
                    None
                } else {
                    Some(from.to_string())
                };
                session_end_ts = entry_ts;
            }
        } else if let Some(branch) = active_branch.as_deref() {
            if let Some(prev) = renamed_from_branch(message, branch) {
                active_branch = Some(prev);
                session_end_ts = entry_ts;
            }
        }
    }
    found
}

/// Every other worktree of this repository, the main one included.
fn other_worktrees(repo: &Repository, failed: &mut Vec<String>) -> Vec<Repository> {
    let mut found = Vec::new();
    if repo.is_worktree() {
        match Repository::open(repo.commondir()) {
            Ok(main) => found.push(main),
            Err(e) => failed.push(format!("main worktree ({})", e.message())),
        }
    }
    let names = match repo.worktrees() {
        Ok(names) => names,
        Err(e) => {
            failed.push(format!("worktrees ({})", e.message()));
            return found;
        }
    };
    for name in names.iter().flatten().flatten() {
        // Opened through its administrative directory, so that a worktree
        // whose folder was deleted still shows its log
        let Ok(other) = Repository::open(repo.commondir().join("worktrees").join(name)) else {
            failed.push(format!("worktree {name}"));
            continue;
        };
        if other.path() != repo.path() {
            found.push(other);
        }
    }
    found
}

fn reflog_entries(repo: &Repository) -> Result<Listing> {
    let mut failed = Vec::new();
    let mut entries = Vec::new();

    // By name rather than by reference: a branch pointing at a missing object
    // still has a log worth showing
    let mut names = Vec::new();
    for reference in repo.references()?.flatten() {
        if let Ok(name) = reference.name() {
            names.push(name.to_string());
        }
    }
    let renames = RenameIndex::build(repo, &names);

    // Deduplicate a local branch's log only against HEAD movements recorded
    // while that exact branch was checked out, so sibling branches and remote
    // tracking refs making the same movement in the same second are kept.
    let mut head_movements: HashSet<BranchMovement> = head_branch_movements(repo, &renames);

    for other in other_worktrees(repo, &mut failed) {
        let name = worktree_name(&other).unwrap_or_else(|| "worktree".to_string());
        // Folder names can repeat, administrative directories cannot
        let scope = format!("{}:", other.path().display());
        match log_entries(&other, "HEAD", "HEAD", TimelineSource::Reflog, &scope) {
            Ok(found) => {
                head_movements.extend(head_branch_movements(&other, &renames));
                entries.extend(found);
            }
            Err(e) => failed.push(format!("{name} ({e})")),
        }
    }
    for name in &names {
        let (label, is_local_branch) = if let Some(b) = name.strip_prefix("refs/heads/") {
            (b, true)
        } else if let Some(r) = name.strip_prefix("refs/remotes/") {
            (r, false)
        } else {
            continue;
        };
        match log_entries(repo, name, label, TimelineSource::Reflog, "") {
            Ok(found) => {
                // Git moves a branch's reflog on rename without rewriting older
                // HEAD checkout messages. Walk newest-to-oldest, rewinding
                // `historical_name` across `Branch: renamed ...` / `branch: renamed ...`
                // records so each entry is matched strictly under the name this
                // branch held at that point in time.
                let mut historical_name = label.to_string();
                for entry in found {
                    let old_name = if is_local_branch {
                        renamed_from_branch(&entry.title, &historical_name)
                    } else {
                        None
                    };
                    if !is_local_branch
                        || !head_movements.contains(&(historical_name.clone(), movement(&entry)))
                    {
                        entries.push(entry);
                    }
                    if let Some(prev) = old_name {
                        historical_name = prev;
                    }
                }
            }
            Err(e) => failed.push(format!("{label} ({e})")),
        }
    }

    // Stable: entries of one log that share a second keep the log's order
    entries.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
    Ok((entries, failed))
}

fn renamed_from_branch(title: &str, current_name: &str) -> Option<String> {
    let rest = title
        .strip_prefix("Branch: renamed refs/heads/")
        .or_else(|| title.strip_prefix("branch: renamed refs/heads/"))?;
    let suffix = format!(" to refs/heads/{current_name}");
    rest.strip_suffix(&suffix).map(str::to_string)
}

fn stash_entries(repo: &Repository) -> Result<Listing> {
    // The stash list is a reflog, which names the entries even when their
    // commits are gone. Read it once so OIDs, positions, and titles stay paired
    // even if a stash is pushed or dropped concurrently.
    if !repo.reference_has_log("refs/stash")? {
        return Ok((Vec::new(), Vec::new()));
    }
    let reflog = repo.reflog("refs/stash")?;
    let mut entries: Vec<TimelineEntry> = reflog
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let new = line.id_new().to_string();
            let title = line
                .message()
                .ok()
                .flatten()
                .filter(|m| !m.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| format!("Moved to {}", short(&new)));
            let committer = line.committer();
            TimelineEntry {
                id: String::new(),
                source: TimelineSource::Stash,
                title,
                timestamp: Some(committer.when().seconds()),
                author: committer.name().ok().map(str::to_string),
                ref_name: Some(format!("stash@{{{index}}}")),
                worktree: None,
                session_id: None,
                oid: new,
                base_oid: None,
            }
        })
        .collect();
    // Count duplicate (oid, timestamp) occurrences from oldest to newest so
    // every entry has a unique cursor ID that stays stable as new stashes are
    // pushed onto the top of the reflog.
    let mut seen: std::collections::HashMap<(String, i64), usize> =
        std::collections::HashMap::new();
    for entry in entries.iter_mut().rev() {
        let ts = entry.timestamp.unwrap_or(0);
        let occ = seen.entry((entry.oid.clone(), ts)).or_insert(0);
        entry.id = format!("stash:{}:{ts}:{occ}", entry.oid);
        *occ += 1;
    }
    // Stable sort after assigning stash@{n} labels so labels match Git's
    // stash positions while pages remain strictly newest-first.
    entries.sort_by_key(|e| std::cmp::Reverse(e.timestamp));
    Ok((entries, Vec::new()))
}

fn checkpoint_entries(repo: &Repository) -> Result<Listing> {
    let mut entries = Vec::new();
    for reference in repo
        .references_glob(&format!("{CHECKPOINT_REF_PREFIX}*"))?
        .flatten()
    {
        let (Ok(name), Some(oid)) = (reference.name(), reference.target()) else {
            continue;
        };
        let id = name.trim_start_matches(CHECKPOINT_REF_PREFIX).to_string();
        let commit = repo.find_commit(oid).ok();
        let message = commit
            .as_ref()
            .and_then(|c| c.message().ok())
            .unwrap_or("")
            .to_string();
        // The id starts with the time it was taken, in milliseconds
        let from_id = id
            .split('-')
            .next()
            .and_then(|ms| ms.parse::<i64>().ok())
            .map(|ms| ms / 1000);
        entries.push(TimelineEntry {
            source: TimelineSource::Checkpoint,
            title: message
                .lines()
                .next()
                .filter(|l| !l.is_empty())
                .unwrap_or("Checkpoint")
                .to_string(),
            timestamp: commit.as_ref().map(|c| c.time().seconds()).or(from_id),
            author: None,
            ref_name: trailer(&message, "Branch").map(str::to_string),
            worktree: None,
            session_id: trailer(&message, "Session").map(str::to_string),
            oid: oid.to_string(),
            base_oid: None,
            id: format!("checkpoint:{id}"),
        });
    }
    entries.sort_by(|a, b| b.timestamp.cmp(&a.timestamp).then(b.id.cmp(&a.id)));
    Ok((entries, Vec::new()))
}

/// A feed takes a snapshot on its first page. Consume and release entries
/// as they are sent, without re-reading every reflog and sorting on each page.
/// Bound abandoned readers (closed dialogs, repository changes) and never
/// hold the lock during git operations.
struct PendingPages {
    path: String,
    source: TimelineSource,
    cursor: String,
    remaining: VecDeque<TimelineEntry>,
    touched: Instant,
}

static PAGES: Mutex<VecDeque<PendingPages>> = Mutex::new(VecDeque::new());

fn page_of(
    path: String,
    source: TimelineSource,
    after: Option<String>,
    limit: usize,
) -> Result<TimelinePage> {
    let mut warning = None;
    let mut remaining = if let Some(cursor) = after {
        let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
        let page = pages
            .iter()
            .position(|p| p.path == path && p.source == source && p.cursor == cursor)
            .and_then(|index| pages.remove(index))
            .ok_or_else(|| {
                GitnadoError::OperationFailed(
                    "This page is no longer available. Reload the timeline.".to_string(),
                )
            })?;
        page.remaining
    } else {
        let repo = open(&path)?;
        let (entries, failed) = match source {
            TimelineSource::Undo => undo_entries(&repo)?,
            TimelineSource::Reflog => reflog_entries(&repo)?,
            TimelineSource::Stash => stash_entries(&repo)?,
            TimelineSource::Checkpoint => checkpoint_entries(&repo)?,
        };
        warning = (!failed.is_empty()).then(|| format!("Could not read {}", failed.join(", ")));
        entries.into()
    };
    let entries = remaining.drain(..limit.min(remaining.len())).collect();
    let next_cursor = (!remaining.is_empty()).then(|| {
        let cursor = uuid::Uuid::new_v4().to_string();
        let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
        pages.retain(|page| page.touched.elapsed() < Duration::from_secs(1800));
        // Four sources per dialog, with room for concurrent windows.
        while pages.len() >= 12 {
            pages.pop_front();
        }
        pages.push_back(PendingPages {
            path,
            source,
            cursor: cursor.clone(),
            remaining,
            touched: Instant::now(),
        });
        cursor
    });
    Ok(TimelinePage {
        entries,
        has_more: next_cursor.is_some(),
        next_cursor,
        warning,
    })
}

/// The first page starts a fresh snapshot. Pass its nextCursor to continue.
#[command]
pub async fn get_timeline_page(
    path: String,
    source: TimelineSource,
    after: Option<String>,
    limit: Option<usize>,
) -> Result<TimelinePage> {
    crate::utils::blocking_git(move || {
        let limit = limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
        page_of(path, source, after, limit)
    })
    .await
}

/// Release unread entries when a dialog closes, reloads or changes repository.
#[command]
pub async fn release_timeline_pages(path: String, cursors: Vec<String>) {
    let mut pages = PAGES.lock().unwrap_or_else(|e| e.into_inner());
    pages.retain(|page| page.path != path || !cursors.contains(&page.cursor));
}

/// The trees an entry compares: one pair, or two for a stash with untracked
/// files, which Git keeps in a commit of their own.
type TreePairs<'r> = Vec<(Option<Tree<'r>>, Tree<'r>)>;

/// Resolve the comparison of an entry, or say why there is none.
fn trees_of<'r>(
    repo: &'r Repository,
    source: TimelineSource,
    oid: &str,
    base_oid: Option<&str>,
) -> Result<std::result::Result<TreePairs<'r>, String>> {
    let parse = |oid: &str| -> Result<Oid> { Ok(crate::utils::parse_oid(repo, oid)?) };
    let gone = |oid: &str| {
        format!(
            "Commit {} is no longer in this repository. Git removes commits nothing refers to after a while.",
            short(oid)
        )
    };
    let tree_of = |oid: Oid| -> Option<Tree<'r>> { repo.find_commit(oid).ok()?.tree().ok() };

    let Ok(commit) = repo.find_commit(parse(oid)?) else {
        return Ok(Err(gone(oid)));
    };
    let Ok(tree) = commit.tree() else {
        return Ok(Err(gone(oid)));
    };

    match source {
        TimelineSource::Undo | TimelineSource::Reflog => match base_oid {
            Some(base) if base == oid => {
                Ok(Err("This entry did not move to another commit.".to_string()))
            }
            Some(base) => match tree_of(parse(base)?) {
                Some(before) => Ok(Ok(vec![(Some(before), tree)])),
                None => Ok(Err(gone(base))),
            },
            // The first commit of a repository is the one creation that does
            // have an earlier state: nothing (only on HEAD/Undo, not when
            // another ref is created pointing at that root commit)
            None if source == TimelineSource::Undo && super::diff::comparison::is_root(&commit) => {
                Ok(Ok(vec![(None, tree)]))
            }
            None => Ok(Err(
                "This is the first record of this ref, so there is no earlier state to compare with."
                    .to_string(),
            )),
        },
        TimelineSource::Stash => {
            let base = commit.parent_id(0).ok();
            let Some(before) = base.and_then(tree_of) else {
                return Ok(Err(base.map_or_else(
                    || "This stash does not say which commit it was made on.".to_string(),
                    |oid| gone(&oid.to_string()),
                )));
            };
            let mut pairs = vec![(Some(before), tree)];
            if let Ok(untracked) = commit.parent_id(2) {
                match tree_of(untracked) {
                    Some(tree) => pairs.push((None, tree)),
                    None => return Ok(Err(gone(&untracked.to_string()))),
                }
            }
            Ok(Ok(pairs))
        }
        TimelineSource::Checkpoint => {
            let message = commit.message().unwrap_or("").to_string();
            match trailer(&message, "Head") {
                None => Ok(Ok(vec![(None, tree)])),
                Some(head) => match parse(head).ok().and_then(tree_of) {
                    Some(before) => Ok(Ok(vec![(Some(before), tree)])),
                    None => Ok(Err(gone(head))),
                },
            }
        }
    }
}

/// The files an entry changed, compared with the state before it.
#[command]
pub async fn get_timeline_preview(
    path: String,
    source: TimelineSource,
    oid: String,
    base_oid: Option<String>,
) -> Result<TimelinePreview> {
    crate::utils::blocking_git(move || {
        let repo = open(&path)?;
        let pairs = match trees_of(&repo, source, &oid, base_oid.as_deref())? {
            Ok(pairs) => pairs,
            Err(reason) => {
                return Ok(TimelinePreview {
                    files: Vec::new(),
                    total_files: 0,
                    unavailable: Some(reason),
                })
            }
        };
        let mut files = Vec::new();
        let mut paths = HashSet::new();
        for (before, after) in &pairs {
            for file in tree_files(&repo, before.as_ref(), after)? {
                if paths.insert(file.path.clone()) && files.len() < MAX_FILES {
                    files.push(file);
                }
            }
        }
        let total_files = paths.len();
        Ok(TimelinePreview {
            files,
            total_files,
            unavailable: None,
        })
    })
    .await
}

/// The patch of one file of an entry. `None` when the entry has no such file.
#[command]
pub async fn get_timeline_file_diff(
    path: String,
    source: TimelineSource,
    oid: String,
    base_oid: Option<String>,
    file_path: String,
    max_lines: Option<u32>,
) -> Result<Option<DiffFile>> {
    crate::utils::blocking_git(move || {
        let repo = open(&path)?;
        let pairs = trees_of(&repo, source, &oid, base_oid.as_deref())?
            .map_err(GitnadoError::OperationFailed)?;
        let mut fallback = None;
        for (before, after) in &pairs {
            let found = tree_patch(
                &repo,
                before.as_ref(),
                after,
                &file_path,
                max_lines,
                None,
                None,
            )?;
            if let Some(diff) = found {
                if diff.path == file_path {
                    return Ok(Some(diff));
                }
                if fallback.is_none() {
                    fallback = Some(diff);
                }
            }
        }
        Ok(fallback)
    })
    .await
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
