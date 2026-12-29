use super::*;
use crate::commands::checkpoint::create_checkpoint_in;
use crate::test_utils::TestRepo;
use std::collections::BTreeMap;
use std::path::PathBuf;

const ALL: [TimelineSource; 4] = [
    TimelineSource::Undo,
    TimelineSource::Reflog,
    TimelineSource::Stash,
    TimelineSource::Checkpoint,
];

async fn all_of(path: String, source: TimelineSource) -> Vec<TimelineEntry> {
    let page = get_timeline_page(path, source, None, Some(200))
        .await
        .unwrap();
    assert_eq!(page.warning, None);
    page.entries
}

async fn preview(t: &TestRepo, entry: &TimelineEntry) -> TimelinePreview {
    get_timeline_preview(
        t.path_str(),
        entry.source,
        entry.oid.clone(),
        entry.base_oid.clone(),
    )
    .await
    .unwrap()
}

fn paths(preview: &TimelinePreview) -> Vec<&str> {
    preview.files.iter().map(|f| f.path.as_str()).collect()
}

fn stash(t: &TestRepo, message: &str) -> git2::Oid {
    let mut repo = t.repo();
    let sig = repo.signature().unwrap();
    repo.stash_save(&sig, message, Some(git2::StashFlags::INCLUDE_UNTRACKED))
        .unwrap()
}

/// Everything under the repository, the .git directory included, by content.
fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                files.insert(path.clone(), Vec::new());
                pending.push(path);
            } else {
                files.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    files
}

/// Commits on two branches, a stash with an untracked file and a checkpoint.
fn busy_repo() -> TestRepo {
    let t = TestRepo::with_initial_commit();
    t.create_branch("feature");
    t.checkout_branch("feature");
    t.create_commit("feature work", &[("feature.txt", "one\n")]);
    t.checkout_branch("main");
    t.create_commit("main work", &[("main.txt", "m\n")]);
    std::fs::write(t.path.join("main.txt"), "stashed\n").unwrap();
    std::fs::write(t.path.join("new.txt"), "untracked\n").unwrap();
    stash(&t, "half done");
    std::fs::write(t.path.join("main.txt"), "agent\n").unwrap();
    create_checkpoint_in(&t.repo(), Some("Before turn 1"), Some("s1")).unwrap();
    t
}

#[tokio::test]
async fn an_empty_repository_has_an_empty_timeline() {
    let t = TestRepo::new();
    let before = snapshot(&t.path);
    for source in ALL {
        let page = get_timeline_page(t.path_str(), source, None, None)
            .await
            .unwrap();
        assert!(page.entries.is_empty() && !page.has_more, "{source:?}");
        assert_eq!(page.warning, None);
    }
    assert_eq!(snapshot(&t.path), before, "no log files were created");
}

#[tokio::test]
async fn reading_everything_leaves_the_repository_untouched() {
    let t = busy_repo();
    // A branch without a log: opening it through libgit2 would create one
    std::fs::remove_file(t.path.join(".git/logs/refs/heads/feature")).unwrap();
    let before = snapshot(&t.path);
    for source in ALL {
        for entry in all_of(t.path_str(), source).await {
            for file in preview(&t, &entry).await.files {
                get_timeline_file_diff(
                    t.path_str(),
                    entry.source,
                    entry.oid.clone(),
                    entry.base_oid.clone(),
                    file.path,
                    None,
                )
                .await
                .unwrap()
                .expect("a listed file has a patch");
            }
        }
    }
    assert_eq!(snapshot(&t.path), before);
}

#[tokio::test]
async fn head_movements_are_listed_once_with_what_they_changed() {
    let t = busy_repo();
    let undo = all_of(t.path_str(), TimelineSource::Undo).await;
    let work = undo
        .iter()
        .find(|e| e.title.contains("main work"))
        .expect("the commit is listed");
    assert_eq!(work.ref_name.as_deref(), Some("HEAD"));
    assert!(work.worktree.is_some());
    assert_eq!(paths(&preview(&t, work).await), ["main.txt"]);

    // The branch's log has the same line. It must not show up a second time
    let reflog = all_of(t.path_str(), TimelineSource::Reflog).await;
    assert!(!reflog.iter().any(|e| e.oid == work.oid), "{reflog:?}");
    // while a branch created without checking it out is only there
    assert!(reflog
        .iter()
        .any(|e| e.ref_name.as_deref() == Some("feature")));
}

#[tokio::test]
async fn a_stash_previews_tracked_and_untracked_files() {
    let t = busy_repo();
    let stashes = all_of(t.path_str(), TimelineSource::Stash).await;
    assert_eq!(stashes.len(), 1);
    assert!(stashes[0].title.contains("half done"));
    assert_eq!(stashes[0].ref_name.as_deref(), Some("stash@{0}"));
    let mut files = paths(&preview(&t, &stashes[0]).await)
        .iter()
        .map(|p| p.to_string())
        .collect::<Vec<_>>();
    files.sort();
    assert_eq!(files, ["main.txt", "new.txt"]);
    let diff = get_timeline_file_diff(
        t.path_str(),
        TimelineSource::Stash,
        stashes[0].oid.clone(),
        None,
        "new.txt".into(),
        None,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(diff.additions, 1);
}

#[tokio::test]
async fn a_checkpoint_carries_its_session_and_branch() {
    let t = busy_repo();
    let checkpoints = all_of(t.path_str(), TimelineSource::Checkpoint).await;
    assert_eq!(checkpoints.len(), 1);
    assert_eq!(checkpoints[0].title, "Before turn 1");
    assert_eq!(checkpoints[0].session_id.as_deref(), Some("s1"));
    assert_eq!(checkpoints[0].ref_name.as_deref(), Some("main"));
    assert_eq!(paths(&preview(&t, &checkpoints[0]).await), ["main.txt"]);
}

#[tokio::test]
async fn pages_join_up_even_when_history_grows_in_between() {
    let t = TestRepo::with_initial_commit();
    for i in 0..6 {
        t.create_commit(&format!("c{i}"), &[("f.txt", &format!("{i}\n"))]);
    }
    let whole: Vec<String> = all_of(t.path_str(), TimelineSource::Undo)
        .await
        .into_iter()
        .map(|e| e.id)
        .collect();
    let first = get_timeline_page(t.path_str(), TimelineSource::Undo, None, Some(3))
        .await
        .unwrap();
    assert!(first.has_more);
    t.create_commit("newer", &[("g.txt", "g\n")]);

    let mut cursor = first.next_cursor;
    let mut ids: Vec<String> = first.entries.into_iter().map(|e| e.id).collect();
    loop {
        let page = get_timeline_page(t.path_str(), TimelineSource::Undo, cursor.take(), Some(3))
            .await
            .unwrap();
        cursor = page.next_cursor;
        ids.extend(page.entries.into_iter().map(|e| e.id));
        if !page.has_more {
            break;
        }
    }
    assert_eq!(ids, whole, "no entry is skipped or repeated");

    let err = get_timeline_page(
        t.path_str(),
        TimelineSource::Undo,
        Some("HEAD@999".into()),
        None,
    )
    .await
    .unwrap_err();
    assert!(err.to_string().contains("Reload"), "{err}");
}

#[tokio::test]
async fn entries_without_a_diff_say_why() {
    let t = busy_repo();
    let undo = all_of(t.path_str(), TimelineSource::Undo).await;
    // Switching to a branch at the same commit
    let same = undo
        .iter()
        .find(|e| e.base_oid.as_deref() == Some(e.oid.as_str()));
    if let Some(same) = same {
        let reason = preview(&t, same).await.unavailable.unwrap();
        assert!(reason.contains("did not move"), "{reason}");
    }
    // The first commit compares with nothing at all
    let repo = t.repo();
    let head = repo.head().unwrap().peel_to_commit().unwrap();
    let root = head.parent(0).unwrap();
    let first = get_timeline_preview(
        t.path_str(),
        TimelineSource::Undo,
        root.id().to_string(),
        None,
    )
    .await
    .unwrap();
    assert_eq!(first.unavailable, None);
    assert!(!first.files.is_empty());
    // A branch created later has no earlier state of its own
    let created = get_timeline_preview(
        t.path_str(),
        TimelineSource::Reflog,
        head.id().to_string(),
        None,
    )
    .await
    .unwrap();
    assert!(created.unavailable.unwrap().contains("first record"));
}

#[tokio::test]
async fn missing_objects_are_explained_and_do_not_hide_other_entries() {
    let t = busy_repo();
    let stashes = all_of(t.path_str(), TimelineSource::Stash).await;
    let checkpoints = all_of(t.path_str(), TimelineSource::Checkpoint).await;
    let undo = all_of(t.path_str(), TimelineSource::Undo).await;
    let lost = undo
        .iter()
        .find(|e| e.title.contains("feature work"))
        .unwrap()
        .clone();
    for oid in [&stashes[0].oid, &checkpoints[0].oid, &lost.oid] {
        let file = t.path.join(".git/objects").join(&oid[..2]).join(&oid[2..]);
        std::fs::remove_file(file).unwrap();
    }

    assert_eq!(
        all_of(t.path_str(), TimelineSource::Undo).await.len(),
        undo.len()
    );
    let reflog = all_of(t.path_str(), TimelineSource::Reflog).await;
    assert!(
        reflog
            .iter()
            .any(|e| e.ref_name.as_deref() == Some("feature")),
        "a branch pointing at a missing commit keeps its log"
    );
    for source in [TimelineSource::Stash, TimelineSource::Checkpoint] {
        let entries = all_of(t.path_str(), source).await;
        assert_eq!(entries.len(), 1, "{source:?} is still listed");
        assert!(entries[0].timestamp.is_some());
        let reason = preview(&t, &entries[0]).await.unavailable.unwrap();
        assert!(reason.contains("no longer in this repository"), "{reason}");
    }
    let result = preview(&t, &lost).await;
    assert!(result.unavailable.unwrap().contains(&lost.oid[..7]));
    // and the entry that starts from the missing commit names it too
    let after = undo
        .iter()
        .find(|e| e.base_oid.as_deref() == Some(lost.oid.as_str()))
        .unwrap();
    assert!(preview(&t, after)
        .await
        .unavailable
        .unwrap()
        .contains(&lost.oid[..7]));
}

#[tokio::test]
async fn an_unreadable_worktree_is_reported_without_losing_the_rest() {
    let t = busy_repo();
    let admin = t.path.join(".git/worktrees/broken");
    std::fs::create_dir_all(&admin).unwrap();
    std::fs::write(admin.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(admin.join("commondir"), "/nowhere/at/all\n").unwrap();
    std::fs::write(admin.join("gitdir"), "/nowhere/wt/.git\n").unwrap();
    let page = get_timeline_page(t.path_str(), TimelineSource::Reflog, None, None)
        .await
        .unwrap();
    assert!(page.warning.unwrap().contains("broken"));
    assert!(page
        .entries
        .iter()
        .any(|e| e.ref_name.as_deref() == Some("feature")));
}

#[tokio::test]
async fn entries_in_the_same_second_keep_the_order_of_their_log() {
    let t = TestRepo::with_initial_commit();
    let repo = t.repo();
    let head = repo.head().unwrap().target().unwrap();
    let sig = git2::Signature::new("T", "t@example.com", &git2::Time::new(1_000, 0)).unwrap();
    t.create_branch("side");
    let mut log = repo.reflog("refs/heads/side").unwrap();
    for name in ["first", "second", "third"] {
        log.append(head, &sig, Some(name)).unwrap();
    }
    log.write().unwrap();
    let titles: Vec<String> = all_of(t.path_str(), TimelineSource::Reflog)
        .await
        .into_iter()
        .filter(|e| e.timestamp == Some(1_000))
        .map(|e| e.title)
        .collect();
    assert_eq!(titles, ["third", "second", "first"]);
}

#[tokio::test]
async fn undo_entries_sort_newest_first_even_when_clock_moves_backward() {
    let t = TestRepo::with_initial_commit();
    let repo = t.repo();
    let head = repo.head().unwrap().target().unwrap();
    let later = git2::Signature::new("T", "t@example.com", &git2::Time::new(2_000, 0)).unwrap();
    let earlier = git2::Signature::new("T", "t@example.com", &git2::Time::new(1_500, 0)).unwrap();
    let mut log = repo.reflog("HEAD").unwrap();
    log.append(head, &later, Some("clock-ahead")).unwrap();
    log.append(head, &earlier, Some("clock-behind")).unwrap();
    log.write().unwrap();

    let undo = all_of(t.path_str(), TimelineSource::Undo).await;
    let timestamps: Vec<i64> = undo.iter().filter_map(|e| e.timestamp).collect();
    assert!(
        timestamps.windows(2).all(|w| w[0] >= w[1]),
        "{timestamps:?}"
    );
}

#[tokio::test]
async fn duplicate_same_second_stash_entries_paginate_without_looping() {
    let t = TestRepo::with_initial_commit();
    let repo = t.repo();
    let head = repo.head().unwrap().target().unwrap();
    let sig = git2::Signature::new("T", "t@example.com", &git2::Time::new(3_000, 0)).unwrap();
    let mut log = repo.reflog("refs/stash").unwrap();
    for i in 0..6 {
        log.append(head, &sig, Some(&format!("dup stash {i}")))
            .unwrap();
    }
    log.write().unwrap();

    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = get_timeline_page(t.path_str(), TimelineSource::Stash, after, Some(2))
            .await
            .unwrap();
        assert!(!page.entries.is_empty());
        after = page.next_cursor;
        seen.extend(page.entries);
        if !page.has_more {
            break;
        }
        assert!(seen.len() <= 6, "pagination looped on duplicate stash IDs");
    }
    assert_eq!(seen.len(), 6);
    let unique_ids: std::collections::HashSet<&str> = seen.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(unique_ids.len(), 6);
}

#[tokio::test]
async fn work_in_another_worktree_is_named_after_it() {
    let t = TestRepo::with_initial_commit();
    let repo = t.repo();
    let holder = tempfile::tempdir().unwrap();
    let dir = holder.path().join("wt-feature");
    repo.worktree("wt-feature", &dir, None).unwrap();
    let linked = Repository::open(&dir).unwrap();
    let sig = linked.signature().unwrap();
    let parent = linked.head().unwrap().peel_to_commit().unwrap();
    linked
        .commit(
            Some("HEAD"),
            &sig,
            &sig,
            "from the worktree",
            &parent.tree().unwrap(),
            &[&parent],
        )
        .unwrap();

    let seen = |entries: &[TimelineEntry]| -> Vec<Option<String>> {
        entries
            .iter()
            .filter(|e| e.title.contains("from the worktree"))
            .map(|e| e.worktree.clone())
            .collect()
    };
    let main = all_of(t.path_str(), TimelineSource::Reflog).await;
    assert_eq!(seen(&main), [Some("wt-feature".to_string())]);

    // Seen from the linked worktree it is that worktree's own undo history,
    // and the main worktree's movements are the other ones
    let path = dir.to_string_lossy().into_owned();
    let own = all_of(path.clone(), TimelineSource::Undo).await;
    assert_eq!(seen(&own).len(), 1);
    let others = all_of(path, TimelineSource::Reflog).await;
    assert!(seen(&others).is_empty());
    assert!(others
        .iter()
        .any(|e| e.ref_name.as_deref() == Some("HEAD")
            && e.worktree.as_deref() != Some("wt-feature")));
}

#[tokio::test]
async fn a_file_the_entry_does_not_touch_has_no_patch() {
    let t = busy_repo();
    let stashes = all_of(t.path_str(), TimelineSource::Stash).await;
    let diff = get_timeline_file_diff(
        t.path_str(),
        TimelineSource::Stash,
        stashes[0].oid.clone(),
        None,
        "nope.txt".into(),
        None,
    )
    .await
    .unwrap();
    assert!(diff.is_none());
}

#[tokio::test]
async fn stash_untracked_file_at_renamed_old_path_returns_untracked_patch() {
    let t = TestRepo::with_initial_commit();
    t.create_commit("add a", &[("a.txt", "original tracked content\n")]);

    // Stage rename a.txt -> b.txt and create a brand-new untracked a.txt
    std::fs::rename(t.path.join("a.txt"), t.path.join("b.txt")).unwrap();
    {
        let repo = t.repo();
        let mut idx = repo.index().unwrap();
        idx.remove_path(std::path::Path::new("a.txt")).unwrap();
        idx.add_path(std::path::Path::new("b.txt")).unwrap();
        idx.write().unwrap();
    }
    t.create_file("a.txt", "brand new untracked content\n");
    {
        let mut repo = t.repo();
        let sig = repo.signature().unwrap();
        repo.stash_save(
            &sig,
            "rename plus untracked",
            Some(git2::StashFlags::INCLUDE_UNTRACKED),
        )
        .unwrap();
    }

    let stashes = all_of(t.path_str(), TimelineSource::Stash).await;
    let diff = get_timeline_file_diff(
        t.path_str(),
        TimelineSource::Stash,
        stashes[0].oid.clone(),
        None,
        "a.txt".into(),
        None,
    )
    .await
    .unwrap()
    .expect("untracked a.txt diff");
    assert_eq!(diff.path, "a.txt");
    let text: String = diff
        .hunks
        .iter()
        .flat_map(|h| h.lines.iter().map(|l| l.content.as_str()))
        .collect();
    assert!(text.contains("brand new untracked content"), "got: {text}");
}

#[tokio::test]
async fn branch_created_at_root_commit_has_no_diff() {
    let t = TestRepo::with_initial_commit();
    let repo = t.repo();
    let root = repo.head().unwrap().peel_to_commit().unwrap();
    repo.branch("feature", &root, false).unwrap();

    let reflog = all_of(t.path_str(), TimelineSource::Reflog).await;
    let entry = reflog
        .iter()
        .find(|e| e.ref_name.as_deref() == Some("feature"))
        .expect("feature branch creation reflog entry");
    assert!(entry.base_oid.is_none());

    let preview = get_timeline_preview(
        t.path_str(),
        TimelineSource::Reflog,
        entry.oid.clone(),
        entry.base_oid.clone(),
    )
    .await
    .unwrap();
    assert!(preview.files.is_empty());
    assert!(preview
        .unavailable
        .as_deref()
        .is_some_and(|m| m.contains("first record of this ref")));
}

#[tokio::test]
async fn renamed_branch_does_not_duplicate_pre_rename_head_commits() {
    // Case 1: commit on old-name, switch away to main, then rename via libgit2
    // (which writes lowercase `branch: renamed ...` to the branch reflog).
    let t = TestRepo::with_initial_commit();
    let default_branch = t.repo().head().unwrap().shorthand().unwrap().to_string();
    t.create_branch("old-name");
    t.checkout_branch("old-name");
    t.create_commit("pre-rename switched", &[("file.txt", "before rename\n")]);
    t.checkout_branch(&default_branch);
    {
        let repo = t.repo();
        let mut branch = repo
            .find_branch("old-name", git2::BranchType::Local)
            .unwrap();
        branch.rename("new-name", false).unwrap();
    }
    let reflog = all_of(t.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog
            .iter()
            .any(|e| e.title.contains("pre-rename switched")),
        "pre-rename commit after switching away should be deduplicated against HEAD: {reflog:?}"
    );

    // Case 2: commit on old-cli, then rename in-place with Git CLI (`Branch: renamed ...`
    // in both HEAD and branch reflogs).
    let t2 = TestRepo::with_initial_commit();
    t2.create_branch("old-cli");
    t2.checkout_branch("old-cli");
    t2.create_commit("pre-rename cli", &[("file.txt", "before cli rename\n")]);
    let status = crate::utils::create_command("git")
        .args(["branch", "-m", "old-cli", "new-cli"])
        .current_dir(&t2.path)
        .status()
        .unwrap();
    assert!(status.success(), "git branch -m failed");
    let reflog2 = all_of(t2.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog2.iter().any(|e| e.title.contains("pre-rename cli")),
        "pre-rename commit after in-place git branch -m should be deduplicated against HEAD: {reflog2:?}"
    );

    // Case 3: branch-name reuse must not hide an independent move on `old`
    // that happened while a different branch held the name `new`.
    let t3 = TestRepo::with_initial_commit();
    let default3 = t3.repo().head().unwrap().shorthand().unwrap().to_string();
    let c1 = t3.create_commit("base commit", &[("f.txt", "1\n")]);
    let c2 = t3.create_commit("tip commit", &[("f.txt", "2\n")]);
    t3.create_branch("old");
    t3.create_branch("new");
    t3.checkout_branch("new");
    {
        let repo = t3.repo();
        let sig_early =
            git2::Signature::new("T", "t@example.com", &git2::Time::new(100, 0)).unwrap();
        let sig_checkout =
            git2::Signature::new("T", "t@example.com", &git2::Time::new(150, 0)).unwrap();
        // Record identical reset at t=100 on checked-out `new` (HEAD + refs/heads/new)
        // and independently on unchecked-out `old`.
        let mut head_log = repo.reflog("HEAD").unwrap();
        head_log
            .append(c1, &sig_early, Some("reset: moving to HEAD~1"))
            .unwrap();
        head_log
            .append(
                c2,
                &sig_checkout,
                Some(&format!("checkout: moving from new to {default3}")),
            )
            .unwrap();
        head_log.write().unwrap();

        let mut old_log = repo.reflog("refs/heads/old").unwrap();
        old_log
            .append(c1, &sig_early, Some("reset: moving to HEAD~1"))
            .unwrap();
        old_log.write().unwrap();

        repo.set_head(&format!("refs/heads/{default3}")).unwrap();
        repo.find_branch("new", git2::BranchType::Local)
            .unwrap()
            .rename("archived", false)
            .unwrap();
        repo.find_branch("old", git2::BranchType::Local)
            .unwrap()
            .rename("new", false)
            .unwrap();
    }
    let reflog3 = all_of(t3.path_str(), TimelineSource::Reflog).await;
    assert!(
        reflog3
            .iter()
            .any(|e| e.ref_name.as_deref() == Some("new") && e.title.contains("moving to HEAD~1")),
        "independent move on renamed `old` must not be hidden by prior `new` branch HEAD entry: {reflog3:?}"
    );

    // Case 4: in-place libgit2 rename while checked out, then switch away, then
    // rename again (`old -> mid -> final-name`), AND later recreate `mid`, still
    // deduplicates the pre-rename commit without false ambiguity.
    let t4 = TestRepo::with_initial_commit();
    let default4 = t4.repo().head().unwrap().shorthand().unwrap().to_string();
    t4.create_branch("old");
    t4.checkout_branch("old");
    let c4 = t4.create_commit("double-renamed commit", &[("f.txt", "dbl\n")]);
    {
        let repo = t4.repo();
        repo.find_branch("old", git2::BranchType::Local)
            .unwrap()
            .rename("mid", false)
            .unwrap();
    }
    t4.checkout_branch(&default4);
    {
        let repo = t4.repo();
        repo.find_branch("mid", git2::BranchType::Local)
            .unwrap()
            .rename("final-name", false)
            .unwrap();
        // Recreate `mid` at a clearly later timestamp
        let future_ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 3600;
        let sig_future =
            git2::Signature::new("T", "t@example.com", &git2::Time::new(future_ts, 0)).unwrap();
        repo.reference("refs/heads/mid", c4, true, "recreate mid")
            .unwrap();
        let mut mid_log = repo.reflog("refs/heads/mid").unwrap();
        mid_log.remove(0, false).ok();
        mid_log
            .append(c4, &sig_future, Some("branch: Created from HEAD"))
            .unwrap();
        mid_log.write().unwrap();
    }
    let reflog4 = all_of(t4.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog4
            .iter()
            .any(|e| e.title.contains("double-renamed commit")),
        "pre-rename commit after libgit2 in-place rename + second rename + recreating mid should be deduplicated: {reflog4:?}"
    );

    // Case 5: mixed libgit2 `a -> b` followed by CLI `git branch -m b c` in the
    // same checkout session preserves the earlier libgit2 rename.
    let t5 = TestRepo::with_initial_commit();
    t5.create_branch("a");
    t5.checkout_branch("a");
    t5.create_commit("mixed-chain commit", &[("f.txt", "mix\n")]);
    {
        let repo = t5.repo();
        repo.find_branch("a", git2::BranchType::Local)
            .unwrap()
            .rename("b", false)
            .unwrap();
    }
    let status5 = crate::utils::create_command("git")
        .args(["branch", "-m", "b", "c"])
        .current_dir(&t5.path)
        .status()
        .unwrap();
    assert!(status5.success(), "git branch -m b c failed");
    let reflog5 = all_of(t5.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog5
            .iter()
            .any(|e| e.title.contains("mixed-chain commit")),
        "pre-rename commit across libgit2 + CLI rename chain should be deduplicated: {reflog5:?}"
    );

    // Case 6: same-second branch-name reuse must not hide an independent reset on `old`.
    let t6 = TestRepo::with_initial_commit();
    let default6 = t6.repo().head().unwrap().shorthand().unwrap().to_string();
    let s1 = t6.create_commit("same-sec base", &[("f.txt", "1\n")]);
    let s2 = t6.create_commit("same-sec tip", &[("f.txt", "2\n")]);
    t6.create_branch("old");
    t6.create_branch("new");
    t6.checkout_branch("new");
    {
        let repo = t6.repo();
        let sig = git2::Signature::new("T", "t@example.com", &git2::Time::new(500, 0)).unwrap();
        let mut head_log = repo.reflog("HEAD").unwrap();
        head_log
            .append(s1, &sig, Some("reset: moving to HEAD~1"))
            .unwrap();
        head_log
            .append(
                s2,
                &sig,
                Some(&format!("checkout: moving from new to {default6}")),
            )
            .unwrap();
        head_log.write().unwrap();

        let mut old_log = repo.reflog("refs/heads/old").unwrap();
        old_log
            .append(s1, &sig, Some("reset: moving to HEAD~1"))
            .unwrap();
        old_log
            .append(
                s1,
                &sig,
                Some("branch: renamed refs/heads/old to refs/heads/new"),
            )
            .unwrap();
        old_log.write().unwrap();

        let mut archived_log = repo.reflog("refs/heads/new").unwrap();
        archived_log
            .append(
                s1,
                &sig,
                Some("branch: renamed refs/heads/new to refs/heads/archived"),
            )
            .unwrap();
        archived_log.write().unwrap();

        repo.set_head(&format!("refs/heads/{default6}")).unwrap();
        // Move reflogs by creating archived and moving old -> new via refs directly
        repo.reference("refs/heads/archived", s1, true, "test")
            .unwrap();
        std::fs::rename(
            repo.path().join("logs/refs/heads/new"),
            repo.path().join("logs/refs/heads/archived"),
        )
        .unwrap();
        std::fs::rename(
            repo.path().join("logs/refs/heads/old"),
            repo.path().join("logs/refs/heads/new"),
        )
        .unwrap();
        repo.find_reference("refs/heads/old")
            .unwrap()
            .delete()
            .unwrap();
    }
    let reflog6 = all_of(t6.path_str(), TimelineSource::Reflog).await;
    assert!(
        reflog6
            .iter()
            .any(|e| e.ref_name.as_deref() == Some("new") && e.title.contains("moving to HEAD~1")),
        "same-second branch-name reuse must not hide independent move on `old`: {reflog6:?}"
    );

    // Case 7: same-second libgit2 rename + commit + reset back to rename OID
    // deduplicates all three entries without rewinding too early.
    let t7 = TestRepo::with_initial_commit();
    t7.create_branch("old7");
    t7.checkout_branch("old7");
    let a7 = t7.create_commit("commit A7", &[("f.txt", "a\n")]);
    {
        let repo = t7.repo();
        repo.find_branch("old7", git2::BranchType::Local)
            .unwrap()
            .rename("new7", false)
            .unwrap();
    }
    t7.create_commit("commit B7", &[("f.txt", "b\n")]);
    {
        let repo = t7.repo();
        let target = repo.find_object(a7, None).unwrap();
        repo.reset(&target, git2::ResetType::Hard, None).unwrap();
    }
    let reflog7 = all_of(t7.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog7.iter().any(|e| e.title.contains("commit B7")),
        "post-rename commit before same-second reset to rename OID should be deduplicated: {reflog7:?}"
    );

    // Case 8: same-second branch-name reuse where checkout old_oid uniquely
    // identifies `archive` (not the newly recreated `feature` from default).
    let t8 = TestRepo::with_initial_commit();
    let default8 = t8.repo().head().unwrap().shorthand().unwrap().to_string();
    t8.create_branch("feature8");
    t8.checkout_branch("feature8");
    t8.create_commit("archived feature commit", &[("f.txt", "f8\n")]);
    t8.checkout_branch(&default8);
    {
        let repo = t8.repo();
        repo.find_branch("feature8", git2::BranchType::Local)
            .unwrap()
            .rename("archive8", false)
            .unwrap();
    }
    t8.create_branch("feature8");
    let reflog8 = all_of(t8.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog8
            .iter()
            .any(|e| e.title.contains("archived feature commit")),
        "same-second reuse with distinct tips should still deduplicate archive8's commit: {reflog8:?}"
    );

    // Case 9: backward clock jump (checkout timestamp earlier than branch's
    // oldest reflog timestamp) still deduplicates via OID fallback.
    let t9 = TestRepo::with_initial_commit();
    let default9 = t9.repo().head().unwrap().shorthand().unwrap().to_string();
    let base9 = t9.repo().head().unwrap().peel_to_commit().unwrap().id();
    t9.create_branch("skew9");
    t9.checkout_branch("skew9");
    let c9 = t9.create_commit("skewed commit", &[("f.txt", "s9\n")]);
    {
        let repo = t9.repo();
        let sig100 = git2::Signature::new("T", "t@example.com", &git2::Time::new(100, 0)).unwrap();
        let sig101 = git2::Signature::new("T", "t@example.com", &git2::Time::new(101, 0)).unwrap();
        let sig99 = git2::Signature::new("T", "t@example.com", &git2::Time::new(99, 0)).unwrap();

        let mut b_log = repo.reflog("refs/heads/skew9").unwrap();
        while !b_log.is_empty() {
            b_log.remove(0, false).unwrap();
        }
        b_log
            .append(base9, &sig100, Some("branch: Created from HEAD"))
            .unwrap();
        b_log
            .append(c9, &sig101, Some("commit: skewed commit"))
            .unwrap();
        b_log.write().unwrap();

        let mut h_log = repo.reflog("HEAD").unwrap();
        while !h_log.is_empty() {
            h_log.remove(0, false).unwrap();
        }
        h_log
            .append(base9, &sig100, Some("checkout: moving to skew9"))
            .unwrap();
        h_log
            .append(c9, &sig101, Some("commit: skewed commit"))
            .unwrap();
        let msg = format!("checkout: moving from skew9 to {default9}");
        h_log.append(base9, &sig99, Some(&msg)).unwrap();
        h_log.write().unwrap();

        repo.set_head(&format!("refs/heads/{default9}")).unwrap();
    }
    let reflog9 = all_of(t9.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog9.iter().any(|e| e.title.contains("skewed commit")),
        "backward clock jump on checkout should still deduplicate via OID fallback: {reflog9:?}"
    );

    // Case 10: backward clock jump landing inside a prior name-holder's
    // interval still resolves to the recreated branch via unique OID match.
    let t10 = TestRepo::with_initial_commit();
    let default10 = t10.repo().head().unwrap().shorthand().unwrap().to_string();
    let base10 = t10.repo().head().unwrap().peel_to_commit().unwrap().id();
    t10.create_branch("reuse10");
    t10.checkout_branch("reuse10");
    let old_tip10 = t10.create_commit("old holder commit", &[("a.txt", "1\n")]);
    t10.checkout_branch(&default10);
    {
        let repo = t10.repo();
        repo.find_branch("reuse10", git2::BranchType::Local)
            .unwrap()
            .rename("archive10", false)
            .unwrap();
    }
    t10.create_branch("reuse10");
    t10.checkout_branch("reuse10");
    let new_tip10 = t10.create_commit("recreated commit", &[("b.txt", "2\n")]);
    {
        let repo = t10.repo();
        let sig =
            |s: i64| git2::Signature::new("T", "t@example.com", &git2::Time::new(s, 0)).unwrap();

        // `archive10` held `reuse10` on [100, 102] with old_tip10.
        let mut a_log = repo.reflog("refs/heads/archive10").unwrap();
        while !a_log.is_empty() {
            a_log.remove(0, false).unwrap();
        }
        a_log
            .append(old_tip10, &sig(100), Some("commit: old holder commit"))
            .unwrap();
        a_log
            .append(
                old_tip10,
                &sig(102),
                Some("branch: renamed refs/heads/reuse10 to refs/heads/archive10"),
            )
            .unwrap();
        a_log.write().unwrap();

        // Recreated `reuse10` lives on [103, 104] with new_tip10.
        let mut r_log = repo.reflog("refs/heads/reuse10").unwrap();
        while !r_log.is_empty() {
            r_log.remove(0, false).unwrap();
        }
        r_log
            .append(base10, &sig(103), Some("branch: Created from HEAD"))
            .unwrap();
        r_log
            .append(new_tip10, &sig(104), Some("commit: recreated commit"))
            .unwrap();
        r_log.write().unwrap();

        // Checkout away from recreated `reuse10` recorded at t=101 (inside
        // archive10's [100, 102] interval!) with old_oid = new_tip10.
        let mut h_log = repo.reflog("HEAD").unwrap();
        while !h_log.is_empty() {
            h_log.remove(0, false).unwrap();
        }
        h_log
            .append(base10, &sig(103), Some("checkout: moving to reuse10"))
            .unwrap();
        h_log
            .append(new_tip10, &sig(104), Some("commit: recreated commit"))
            .unwrap();
        let msg = format!("checkout: moving from reuse10 to {default10}");
        h_log.append(base10, &sig(101), Some(&msg)).unwrap();
        h_log.write().unwrap();

        repo.set_head(&format!("refs/heads/{default10}")).unwrap();
    }
    let reflog10 = all_of(t10.path_str(), TimelineSource::Reflog).await;
    assert!(
        !reflog10.iter().any(|e| e.title.contains("recreated commit")),
        "clock skew landing inside prior holder's interval should still resolve via unique OID: {reflog10:?}"
    );
}

#[tokio::test]
async fn distinct_branches_with_same_movement_are_both_kept() {
    let t = TestRepo::with_initial_commit();
    let c1 = t.repo().head().unwrap().peel_to_commit().unwrap().id();
    t.create_commit("second", &[("b.txt", "two")]);
    let c2 = t.repo().head().unwrap().peel_to_commit().unwrap().id();
    let repo = t.repo();
    let sig = repo.signature().unwrap();
    let commit1 = repo.find_commit(c1).unwrap();
    let commit2 = repo.find_commit(c2).unwrap();

    // Check out branch-a so its movement is recorded on HEAD (Undo) AND branch-a,
    // while branch-b independently makes the exact same movement in the same second.
    repo.branch("branch-a", &commit2, false).unwrap();
    repo.branch("branch-b", &commit2, false).unwrap();
    repo.set_head("refs/heads/branch-a").unwrap();
    repo.reference("refs/heads/branch-a", c1, true, "reset: moving to c1")
        .unwrap();
    repo.reference("refs/heads/branch-b", c1, true, "reset: moving to c1")
        .unwrap();
    // Mirror the checked-out branch move onto HEAD as git reset does
    repo.reflog("HEAD")
        .unwrap()
        .append(c1, &sig, Some("reset: moving to c1"))
        .unwrap();
    let _ = (&sig, &commit1);

    let reflog = all_of(t.path_str(), TimelineSource::Reflog).await;
    let c1_hex = c1.to_string();
    let c2_hex = c2.to_string();
    let resets: Vec<_> = reflog
        .iter()
        .filter(|e| e.base_oid.as_deref() == Some(c2_hex.as_str()) && e.oid == c1_hex)
        .filter_map(|e| e.ref_name.as_deref())
        .collect();
    // branch-a's move is already in Undo (HEAD); branch-b's identical move must stay!
    assert!(
        !resets.contains(&"branch-a"),
        "checked-out branch-a should be deduped against HEAD: {resets:?}"
    );
    assert!(
        resets.contains(&"branch-b"),
        "sibling branch-b must not be dropped when HEAD made the same move: {resets:?}"
    );
}

#[tokio::test]
async fn a_cursor_is_single_use_and_bound_to_the_snapshot() {
    let t = busy_repo();
    let first = page_of(t.path_str(), TimelineSource::Undo, None, 1).unwrap();
    let cursor = first.next_cursor.unwrap();
    assert!(page_of(t.path_str(), TimelineSource::Stash, Some(cursor.clone()), 2).is_err());
    assert!(page_of(
        "other".into(),
        TimelineSource::Undo,
        Some(cursor.clone()),
        2
    )
    .is_err());
    // The next page still comes from the original snapshot after reflog expiry.
    std::fs::remove_file(t.path.join(".git/logs/HEAD")).unwrap();
    assert!(
        !page_of(t.path_str(), TimelineSource::Undo, Some(cursor.clone()), 2)
            .unwrap()
            .entries
            .is_empty()
    );
    assert!(page_of(t.path_str(), TimelineSource::Undo, Some(cursor), 2).is_err());
}

#[tokio::test]
async fn closed_readers_release_their_remaining_history() {
    let t = busy_repo();
    let first = page_of(t.path_str(), TimelineSource::Undo, None, 1).unwrap();
    let cursor = first.next_cursor.unwrap();
    release_timeline_pages(t.path_str(), vec![cursor.clone()]).await;
    assert!(page_of(t.path_str(), TimelineSource::Undo, Some(cursor), 1).is_err());
}
