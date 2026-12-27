#[cfg(test)]
mod tests {
    use super::super::*;
    use crate::test_utils::TestRepo;

    #[tokio::test]
    async fn test_reset_is_allowed_mid_merge() {
        // `git reset` is the documented way to back out of a conflicted merge.
        // A blanket `state() != Clean` refused it here while the reflog
        // dialog's reset — same operation, same confirm copy — allowed it.
        let repo = TestRepo::with_initial_commit();
        let base = repo.head_oid().to_string();
        let main_branch = repo.current_branch();
        repo.create_branch("feature");
        repo.create_commit("on main", &[("f.txt", "main side")]);
        repo.checkout_branch("feature");
        repo.create_commit("on feature", &[("f.txt", "feature side")]);
        repo.checkout_branch(&main_branch);

        // Leave a conflicted merge in progress.
        let _ =
            crate::commands::merge::merge(repo.path_str(), "feature".to_string(), None, None, None)
                .await;
        assert_ne!(
            repo.repo().state(),
            git2::RepositoryState::Clean,
            "the merge must actually be in progress for this to mean anything"
        );

        reset(repo.path_str(), base, "hard".to_string())
            .await
            .expect("reset must back out of a conflicted merge");
    }

    #[tokio::test]
    async fn test_reset_is_still_refused_mid_rebase() {
        // The states ensure_resettable does refuse are the ones where libgit2's
        // state cleanup would silently destroy the in-progress operation.
        let repo = TestRepo::with_initial_commit();
        let base = repo.head_oid().to_string();
        std::fs::write(
            repo.path.join(".git").join("REBASE_HEAD"),
            format!("{}\n", base),
        )
        .unwrap();
        std::fs::create_dir_all(repo.path.join(".git").join("rebase-merge")).unwrap();

        let err = reset(repo.path_str(), base, "hard".to_string())
            .await
            .expect_err("a rebase in progress must still refuse");
        assert!(
            format!("{}", err).contains("rebase"),
            "and say which one: {}",
            err
        );
    }

    // ==================== Cherry-Pick Tests ====================

    #[tokio::test]
    async fn test_cherry_pick_success() {
        // Setup: Create repo with main branch, create feature branch with a commit,
        // then cherry-pick that commit to main
        let test_repo = TestRepo::with_initial_commit();
        let initial_main_head = test_repo.head_oid();

        // Create a feature branch and add a commit
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_commit_oid =
            test_repo.create_commit("Feature commit", &[("feature.txt", "feature content")]);

        // Switch back to main
        test_repo.checkout_branch("main");

        // Verify main is still at initial commit
        assert_eq!(test_repo.head_oid(), initial_main_head);

        // Verify feature.txt doesn't exist on main
        assert!(!test_repo.path.join("feature.txt").exists());

        // Cherry-pick the feature commit
        let result = cherry_pick(
            test_repo.path_str(),
            feature_commit_oid.to_string(),
            None,
            None,
        )
        .await;

        assert!(result.is_ok(), "Cherry-pick should succeed");
        let new_commit = result.unwrap();

        // Verify the commit message was preserved
        assert_eq!(new_commit.summary, "Feature commit");

        // Verify main HEAD has advanced (new commit was created)
        assert_ne!(test_repo.head_oid(), initial_main_head);

        // Verify the file now exists on main
        assert!(test_repo.path.join("feature.txt").exists());
        let content = std::fs::read_to_string(test_repo.path.join("feature.txt")).unwrap();
        assert_eq!(content, "feature content");

        // Verify we're still on main
        assert_eq!(test_repo.current_branch(), "main");

        // Verify repo state is clean
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
    }

    #[tokio::test]
    async fn test_cherry_pick_no_commit_option() {
        // Test cherry-pick with no_commit=true (stages changes without committing)
        let test_repo = TestRepo::with_initial_commit();
        let initial_head = test_repo.head_oid();

        // Create a feature branch and add a commit
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_commit_oid =
            test_repo.create_commit("Feature commit", &[("feature.txt", "feature content")]);

        // Switch back to main
        test_repo.checkout_branch("main");

        // Cherry-pick with no_commit=true
        let result = cherry_pick(
            test_repo.path_str(),
            feature_commit_oid.to_string(),
            Some(true),
            None,
        )
        .await;

        assert!(result.is_ok(), "Cherry-pick with no_commit should succeed");

        // Verify HEAD hasn't changed (no new commit created)
        assert_eq!(test_repo.head_oid(), initial_head);

        // Verify the file exists in working directory
        assert!(test_repo.path.join("feature.txt").exists());

        // Verify changes are staged
        let repo = test_repo.repo();
        let index = repo.index().unwrap();
        let entry = index.get_path(std::path::Path::new("feature.txt"), 0);
        assert!(entry.is_some(), "feature.txt should be staged");

        // Verify repo state is clean (no cherry-pick in progress)
        assert_eq!(repo.state(), git2::RepositoryState::Clean);
    }

    #[tokio::test]
    async fn test_cherry_pick_conflict() {
        // Test cherry-pick that results in a conflict
        let test_repo = TestRepo::with_initial_commit();

        // Create a file on main
        test_repo.create_commit("Add conflict file", &[("conflict.txt", "main content")]);

        // Create a feature branch from initial commit and modify same file
        test_repo.checkout_branch("main");
        let repo = test_repo.repo();
        let head = repo.head().unwrap();
        let head_commit = head.peel_to_commit().unwrap();
        let parent = head_commit.parent(0).unwrap();

        // Create branch from parent (before conflict.txt was added)
        repo.branch("feature", &parent, false).unwrap();
        test_repo.checkout_branch("feature");

        // Add the same file with different content
        let feature_commit_oid =
            test_repo.create_commit("Feature conflict", &[("conflict.txt", "feature content")]);

        // Switch back to main
        test_repo.checkout_branch("main");

        // Cherry-pick should result in conflict
        let result = cherry_pick(
            test_repo.path_str(),
            feature_commit_oid.to_string(),
            None,
            None,
        )
        .await;

        assert!(result.is_err(), "Cherry-pick should fail with conflict");
        let err = result.unwrap_err();
        assert!(
            matches!(err, GitnadoError::CherryPickConflict),
            "Error should be CherryPickConflict"
        );

        // Verify repo is in cherry-pick state
        let repo = test_repo.repo();
        assert_eq!(repo.state(), git2::RepositoryState::CherryPick);

        // Verify CHERRY_PICK_HEAD exists
        let cherry_pick_head = test_repo.path.join(".git/CHERRY_PICK_HEAD");
        assert!(cherry_pick_head.exists(), "CHERRY_PICK_HEAD should exist");
    }

    #[tokio::test]
    async fn test_cherry_pick_abort() {
        // Test aborting a cherry-pick in progress
        let test_repo = TestRepo::with_initial_commit();

        // Create a conflict scenario (same as above)
        test_repo.create_commit("Add conflict file", &[("conflict.txt", "main content")]);

        let repo = test_repo.repo();
        let head = repo.head().unwrap();
        let head_commit = head.peel_to_commit().unwrap();
        let parent = head_commit.parent(0).unwrap();

        repo.branch("feature", &parent, false).unwrap();
        test_repo.checkout_branch("feature");
        let feature_commit_oid =
            test_repo.create_commit("Feature conflict", &[("conflict.txt", "feature content")]);

        test_repo.checkout_branch("main");

        // Cherry-pick to create conflict
        let _ = cherry_pick(
            test_repo.path_str(),
            feature_commit_oid.to_string(),
            None,
            None,
        )
        .await;

        // Verify we're in cherry-pick state
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::CherryPick);

        // Abort the cherry-pick
        let abort_result = abort_cherry_pick(test_repo.path_str()).await;
        assert!(abort_result.is_ok(), "Abort should succeed");

        // Verify repo state is clean
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);

        // Verify CHERRY_PICK_HEAD is removed
        let cherry_pick_head = test_repo.path.join(".git/CHERRY_PICK_HEAD");
        assert!(
            !cherry_pick_head.exists(),
            "CHERRY_PICK_HEAD should be removed"
        );

        // Verify working directory is clean (conflict file has original content)
        let content = std::fs::read_to_string(test_repo.path.join("conflict.txt")).unwrap();
        assert_eq!(content, "main content");
    }

    #[tokio::test]
    async fn test_cherry_pick_continue_after_resolve() {
        // Test continuing cherry-pick after manually resolving conflicts
        let test_repo = TestRepo::with_initial_commit();

        // Create a conflict scenario
        test_repo.create_commit("Add conflict file", &[("conflict.txt", "main content")]);

        let repo = test_repo.repo();
        let head = repo.head().unwrap();
        let head_commit = head.peel_to_commit().unwrap();
        let parent = head_commit.parent(0).unwrap();

        repo.branch("feature", &parent, false).unwrap();
        test_repo.checkout_branch("feature");
        let feature_commit_oid =
            test_repo.create_commit("Feature conflict", &[("conflict.txt", "feature content")]);

        test_repo.checkout_branch("main");
        let main_head_before = test_repo.head_oid();

        // Cherry-pick to create conflict
        let _ = cherry_pick(
            test_repo.path_str(),
            feature_commit_oid.to_string(),
            None,
            None,
        )
        .await;

        // Manually resolve the conflict by writing resolved content
        std::fs::write(test_repo.path.join("conflict.txt"), "resolved content").unwrap();

        // Stage the resolved file
        let repo = test_repo.repo();
        let mut index = repo.index().unwrap();
        index
            .add_path(std::path::Path::new("conflict.txt"))
            .unwrap();
        index.write().unwrap();

        // Continue the cherry-pick
        let continue_result = continue_cherry_pick(test_repo.path_str()).await;
        assert!(continue_result.is_ok(), "Continue should succeed");

        let new_commit = continue_result.unwrap();
        assert_eq!(new_commit.summary, "Feature conflict");

        // Verify a new commit was created
        assert_ne!(test_repo.head_oid(), main_head_before);

        // Verify repo state is clean
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);

        // Verify CHERRY_PICK_HEAD is removed
        let cherry_pick_head = test_repo.path.join(".git/CHERRY_PICK_HEAD");
        assert!(!cherry_pick_head.exists());

        // Verify resolved content is in the commit
        let content = std::fs::read_to_string(test_repo.path.join("conflict.txt")).unwrap();
        assert_eq!(content, "resolved content");
    }

    #[tokio::test]
    async fn test_cherry_pick_cannot_pick_root_commit() {
        // Test that cherry-picking a root commit fails
        let test_repo = TestRepo::new();

        // Create a single commit (root commit)
        let root_oid = test_repo.create_commit("Root commit", &[("file.txt", "content")]);

        // Try to cherry-pick the root commit
        let result = cherry_pick(test_repo.path_str(), root_oid.to_string(), None, None).await;

        assert!(
            result.is_err(),
            "Should not be able to cherry-pick root commit"
        );
        let err = result.unwrap_err();
        assert!(matches!(err, GitnadoError::OperationFailed(_)));
    }

    #[tokio::test]
    async fn test_cherry_pick_fails_when_operation_in_progress() {
        // Test that cherry-pick fails if another operation is already in progress
        let test_repo = TestRepo::with_initial_commit();

        // Create a conflict scenario to get into cherry-pick state
        test_repo.create_commit("Add conflict file", &[("conflict.txt", "main content")]);

        let repo = test_repo.repo();
        let head = repo.head().unwrap();
        let head_commit = head.peel_to_commit().unwrap();
        let parent = head_commit.parent(0).unwrap();

        repo.branch("feature", &parent, false).unwrap();
        test_repo.checkout_branch("feature");
        let feature_commit_oid =
            test_repo.create_commit("Feature conflict", &[("conflict.txt", "feature content")]);

        // Create another commit on feature
        let another_commit_oid =
            test_repo.create_commit("Another commit", &[("another.txt", "content")]);

        test_repo.checkout_branch("main");

        // First cherry-pick creates conflict
        let _ = cherry_pick(
            test_repo.path_str(),
            feature_commit_oid.to_string(),
            None,
            None,
        )
        .await;

        // Verify we're in cherry-pick state
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::CherryPick);

        // Second cherry-pick should fail
        let result = cherry_pick(
            test_repo.path_str(),
            another_commit_oid.to_string(),
            None,
            None,
        )
        .await;

        assert!(
            result.is_err(),
            "Should fail when cherry-pick already in progress"
        );
        let err = result.unwrap_err();
        assert!(matches!(err, GitnadoError::CherryPickInProgress));
    }

    #[tokio::test]
    async fn test_cherry_pick_preserves_author() {
        // `git cherry-pick` keeps the ORIGINAL author and records the picker as
        // committer at pick time.
        //
        // The author must differ from the repo signature for this to mean
        // anything: TestRepo::create_commit passes repo.signature() as BOTH
        // author and committer, so a swap of the two is invisible against a
        // commit it creates and the assertion passes either way.
        let test_repo = TestRepo::with_initial_commit();
        let default_branch = test_repo.current_branch();

        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");

        const ORIGINAL_TIME: i64 = 1_000_000_000;
        let feature_commit_oid = {
            let repo = test_repo.repo();
            test_repo.create_file("feature.txt", "content");
            test_repo.stage_file("feature.txt");

            let mut index = repo.index().unwrap();
            let tree_oid = index.write_tree().unwrap();
            let tree = repo.find_tree(tree_oid).unwrap();

            let author = git2::Signature::new(
                "Original Author",
                "original@example.com",
                &git2::Time::new(ORIGINAL_TIME, 0),
            )
            .unwrap();
            let committer = repo.signature().unwrap();
            let parent = repo.head().unwrap().peel_to_commit().unwrap();

            repo.commit(
                Some("HEAD"),
                &author,
                &committer,
                "Feature commit",
                &tree,
                &[&parent],
            )
            .unwrap()
        };

        test_repo.checkout_branch(&default_branch);
        cherry_pick(
            test_repo.path_str(),
            feature_commit_oid.to_string(),
            None,
            None,
        )
        .await
        .unwrap();

        let repo = test_repo.repo();
        let picked = repo.head().unwrap().peel_to_commit().unwrap();
        let local = repo.signature().unwrap();

        // Author carried over from the original commit, timestamp included.
        assert_eq!(picked.author().name().unwrap(), "Original Author");
        assert_eq!(picked.author().email().unwrap(), "original@example.com");
        assert_eq!(picked.author().when().seconds(), ORIGINAL_TIME);

        // Committer is whoever performed the pick, stamped at pick time.
        assert_eq!(picked.committer().name().unwrap(), local.name().unwrap());
        assert_eq!(picked.committer().email().unwrap(), local.email().unwrap());
        assert!(
            picked.committer().when().seconds() > ORIGINAL_TIME,
            "committer time must be the cherry-pick time, not the original commit's; \
             back-dating it breaks max(author, committer) graph ordering"
        );
    }

    #[tokio::test]
    async fn test_cherry_pick_range() {
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        // Create commits on feature branch
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        let commit1 = repo.create_commit("Commit 1", &[("file1.txt", "content1")]);
        let commit2 = repo.create_commit("Commit 2", &[("file2.txt", "content2")]);

        // Go back to default branch
        repo.checkout_branch(&default_branch);

        // Cherry-pick range (oldest first)
        let result = cherry_pick_range(
            repo.path_str(),
            vec![commit1.to_string(), commit2.to_string()],
        )
        .await;

        assert!(result.is_ok());
        let commits = result.unwrap();
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].summary, "Commit 1");
        assert_eq!(commits[1].summary, "Commit 2");

        // Verify both files exist
        assert!(repo.path.join("file1.txt").exists());
        assert!(repo.path.join("file2.txt").exists());
    }

    #[tokio::test]
    async fn test_cherry_pick_range_empty_fails() {
        let repo = TestRepo::with_initial_commit();
        let result = cherry_pick_range(repo.path_str(), vec![]).await;
        assert!(result.is_err());
    }

    /// Record a merge commit on the current branch with `other_oid` as its
    /// second parent. The tree is HEAD's, because the only property the
    /// cherry-pick refusals care about is `parent_count() > 1`.
    fn commit_merge(repo: &TestRepo, message: &str, other_oid: git2::Oid) -> git2::Oid {
        let git = repo.repo();
        let head = git.head().unwrap().peel_to_commit().unwrap();
        let other = git.find_commit(other_oid).unwrap();
        let tree = head.tree().unwrap();
        let sig = git.signature().unwrap();
        git.commit(Some("HEAD"), &sig, &sig, message, &tree, &[&head, &other])
            .unwrap()
    }

    #[tokio::test]
    async fn test_cherry_pick_range_refuses_merge_before_applying_anything() {
        // Multi-selecting a range that happens to contain a merge commit is easy
        // in the graph. git checks the whole set first and refuses; applying the
        // earlier picks and only then discovering the merge leaves a half-applied
        // range the user never asked for.
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        repo.create_branch("side");
        repo.checkout_branch("side");
        let side_oid = repo.create_commit("Side work", &[("side.txt", "side")]);

        repo.checkout_branch(&default_branch);
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        let commit1 = repo.create_commit("Commit 1", &[("file1.txt", "content1")]);
        let merge_oid = commit_merge(&repo, "Merge side", side_oid);

        repo.checkout_branch(&default_branch);
        let head_before = repo.head_oid();

        let result = cherry_pick_range(
            repo.path_str(),
            vec![commit1.to_string(), merge_oid.to_string()],
        )
        .await;

        assert!(
            result.is_err(),
            "a range containing a merge must be refused"
        );
        assert_eq!(
            repo.head_oid(),
            head_before,
            "the refusal must leave the branch where it was; the leading pick \
             must not have been applied"
        );
        assert!(
            !repo.path.join("file1.txt").exists(),
            "no commit in the range may be applied when the range is refused"
        );
        assert!(
            !repo.repo().path().join(CHERRY_PICK_SEQUENCE_HEAD).exists(),
            "a refused range must not leave sequencer state behind"
        );
    }

    #[tokio::test]
    async fn test_refused_range_does_not_rewind_a_later_unrelated_abort() {
        // The damage the stale sidecar causes: nothing clears
        // CHERRY_PICK_SEQUENCE_HEAD on a hard error, so the next cherry-pick the
        // user aborts rewinds the branch to a HEAD from the earlier, unrelated
        // operation — silently discarding everything committed since.
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        repo.create_branch("side");
        repo.checkout_branch("side");
        let side_oid = repo.create_commit("Side work", &[("side.txt", "side")]);

        // A commit that will conflict with the later work on the default branch.
        repo.checkout_branch(&default_branch);
        repo.create_branch("other");
        repo.checkout_branch("other");
        let conflicting = repo.create_commit("Other README", &[("README.md", "theirs\n")]);

        repo.checkout_branch(&default_branch);
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        let commit1 = repo.create_commit("Commit 1", &[("file1.txt", "content1")]);
        let merge_oid = commit_merge(&repo, "Merge side", side_oid);

        // A range that stops on the merge.
        repo.checkout_branch(&default_branch);
        let _ = cherry_pick_range(
            repo.path_str(),
            vec![commit1.to_string(), merge_oid.to_string()],
        )
        .await;

        // Later, unrelated work the user commits and expects to keep.
        let later_work = repo.create_commit("Later work", &[("README.md", "ours\n")]);

        // An ordinary single cherry-pick that conflicts, which the user aborts.
        let conflict = cherry_pick(repo.path_str(), conflicting.to_string(), None, None).await;
        assert!(
            conflict.is_err(),
            "the pick must conflict for this to be an abort"
        );
        abort_cherry_pick(repo.path_str())
            .await
            .expect("aborting the conflicted pick must succeed");

        assert_eq!(
            repo.head_oid(),
            later_work,
            "aborting an unrelated cherry-pick must rewind only that pick; \
             sequencer state from the earlier refused range must not survive to \
             rewind the branch past committed work"
        );
    }

    #[tokio::test]
    async fn test_cherry_pick_range_conflict_still_records_sequencer_state() {
        // The counterpart to clearing on hard errors: a conflict stop DOES leave
        // a cherry-pick in progress, and abort needs the pre-sequence HEAD to
        // rewind the picks already applied.
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        repo.create_branch("feature");
        repo.checkout_branch("feature");
        let commit1 = repo.create_commit("Commit 1", &[("file1.txt", "content1")]);
        let commit2 = repo.create_commit("Conflicting", &[("README.md", "theirs\n")]);

        repo.checkout_branch(&default_branch);
        let pre_range_head = repo.create_commit("Ours", &[("README.md", "ours\n")]);

        let result = cherry_pick_range(
            repo.path_str(),
            vec![commit1.to_string(), commit2.to_string()],
        )
        .await;

        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));
        assert!(
            repo.repo().path().join(CHERRY_PICK_SEQUENCE_HEAD).exists(),
            "a conflict stop must keep the sequence head so abort can rewind"
        );

        abort_cherry_pick(repo.path_str())
            .await
            .expect("abort must succeed");
        assert_eq!(
            repo.head_oid(),
            pre_range_head,
            "abort must rewind the leading pick the range already applied"
        );
    }

    #[tokio::test]
    async fn test_empty_pick_mid_range_keeps_sequencer_state_for_abort() {
        // An empty pick returns Err but deliberately leaves CHERRY_PICK_HEAD in
        // place, so there IS something to abort and the sequence head must
        // survive to rewind the picks already applied.
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        repo.create_branch("feature");
        repo.checkout_branch("feature");
        let commit1 = repo.create_commit("Commit 1", &[("file1.txt", "content1")]);
        let commit2 = repo.create_commit("Commit 2", &[("file2.txt", "content2")]);

        repo.checkout_branch(&default_branch);
        // Apply commit2 first so the range's second pick has nothing left to do.
        cherry_pick(repo.path_str(), commit2.to_string(), None, None)
            .await
            .expect("the priming pick must succeed");

        let result = cherry_pick_range(
            repo.path_str(),
            vec![commit1.to_string(), commit2.to_string()],
        )
        .await;

        assert!(result.is_err(), "an already-applied pick is an empty stop");
        assert!(
            repo.repo().path().join(CHERRY_PICK_SEQUENCE_HEAD).exists(),
            "an empty stop leaves a cherry-pick in progress, so the sequence \
             head must survive for abort to rewind the applied picks"
        );
    }

    #[tokio::test]
    async fn test_abort_cherry_pick_no_operation() {
        // Canonical git: `git cherry-pick --abort` with no cherry-pick in
        // progress fails ("no cherry-pick or revert in progress") and touches
        // nothing. A blanket force-reset here would destroy uncommitted work.
        let repo = TestRepo::with_initial_commit();

        // Make an uncommitted edit to a tracked file.
        std::fs::write(repo.path.join("README.md"), "uncommitted precious work").unwrap();

        let result = abort_cherry_pick(repo.path_str()).await;
        assert!(
            result.is_err(),
            "Abort with no cherry-pick in progress must fail like git"
        );

        // The uncommitted edit must survive (nothing was force-reset).
        let content = std::fs::read_to_string(repo.path.join("README.md")).unwrap();
        assert_eq!(content, "uncommitted precious work");
    }

    #[tokio::test]
    async fn test_continue_cherry_pick_no_operation() {
        let repo = TestRepo::with_initial_commit();
        // Continuing when no cherry-pick in progress should fail
        let result = continue_cherry_pick(repo.path_str()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_continue_revert_no_operation() {
        let repo = TestRepo::with_initial_commit();
        // Continuing when no revert in progress should fail
        let result = continue_revert(repo.path_str()).await;
        assert!(result.is_err());
    }

    // ==================== Revert Tests ====================

    #[tokio::test]
    async fn test_revert_success() {
        let test_repo = TestRepo::with_initial_commit();

        // Create a commit to revert
        let commit_to_revert =
            test_repo.create_commit("Add file to revert", &[("revert-me.txt", "content")]);

        // Verify file exists
        assert!(test_repo.path.join("revert-me.txt").exists());

        // Revert the commit
        let result = revert(test_repo.path_str(), commit_to_revert.to_string(), None).await;
        assert!(result.is_ok(), "Revert should succeed");

        let revert_commit = result.unwrap();
        assert!(revert_commit.summary.contains("Revert"));

        // Verify the file no longer exists
        assert!(!test_repo.path.join("revert-me.txt").exists());

        // Verify repo state is clean
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
    }

    #[tokio::test]
    async fn test_revert_conflict() {
        let test_repo = TestRepo::with_initial_commit();

        // Create a commit that adds a file
        let commit_to_revert =
            test_repo.create_commit("Add file", &[("file.txt", "original content")]);

        // Modify the file in another commit
        test_repo.create_commit("Modify file", &[("file.txt", "modified content")]);

        // Revert the original commit - this should conflict
        let result = revert(test_repo.path_str(), commit_to_revert.to_string(), None).await;

        assert!(result.is_err(), "Revert should fail with conflict");
        let err = result.unwrap_err();
        assert!(matches!(err, GitnadoError::RevertConflict));
    }

    #[tokio::test]
    async fn test_abort_revert() {
        let test_repo = TestRepo::with_initial_commit();

        // Create conflict scenario
        let commit_to_revert =
            test_repo.create_commit("Add file", &[("file.txt", "original content")]);
        test_repo.create_commit("Modify file", &[("file.txt", "modified content")]);

        // Revert to create conflict
        let _ = revert(test_repo.path_str(), commit_to_revert.to_string(), None).await;

        // Abort
        let abort_result = abort_revert(test_repo.path_str()).await;
        assert!(abort_result.is_ok());

        // Verify state is clean
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
    }

    #[tokio::test]
    async fn test_revert_invalid_commit() {
        let repo = TestRepo::with_initial_commit();
        let result = revert(
            repo.path_str(),
            "0000000000000000000000000000000000000000".to_string(),
            None,
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_abort_revert_no_operation() {
        // Canonical git: `git revert --abort` with no revert in progress fails
        // and touches nothing.
        let repo = TestRepo::with_initial_commit();

        std::fs::write(repo.path.join("README.md"), "uncommitted precious work").unwrap();

        let result = abort_revert(repo.path_str()).await;
        assert!(
            result.is_err(),
            "Abort with no revert in progress must fail like git"
        );

        let content = std::fs::read_to_string(repo.path.join("README.md")).unwrap();
        assert_eq!(content, "uncommitted precious work");
    }

    #[tokio::test]
    async fn test_revert_message_format() {
        let repo = TestRepo::with_initial_commit();

        let commit_oid = repo.create_commit("Original message", &[("file.txt", "content")]);

        let result = revert(repo.path_str(), commit_oid.to_string(), None).await;
        assert!(result.is_ok());
        let revert_commit = result.unwrap();

        // Check revert message format
        assert!(revert_commit.summary.contains("Original message"));
        assert!(revert_commit.message.contains(&commit_oid.to_string()));
    }

    // ==================== Reset Tests ====================

    #[tokio::test]
    async fn test_reset_soft() {
        let test_repo = TestRepo::with_initial_commit();
        let initial_head = test_repo.head_oid();

        // Create another commit
        test_repo.create_commit("Second commit", &[("file2.txt", "content")]);

        // Soft reset to initial commit
        let result = reset(
            test_repo.path_str(),
            initial_head.to_string(),
            "soft".to_string(),
        )
        .await;

        assert!(result.is_ok());

        // HEAD should point to initial commit
        assert_eq!(test_repo.head_oid(), initial_head);

        // File should still exist (soft reset keeps working directory)
        assert!(test_repo.path.join("file2.txt").exists());

        // Changes should be staged
        let repo = test_repo.repo();
        let index = repo.index().unwrap();
        assert!(index
            .get_path(std::path::Path::new("file2.txt"), 0)
            .is_some());
    }

    #[tokio::test]
    async fn test_reset_hard() {
        let test_repo = TestRepo::with_initial_commit();
        let initial_head = test_repo.head_oid();

        // Create another commit
        test_repo.create_commit("Second commit", &[("file2.txt", "content")]);

        // Hard reset to initial commit
        let result = reset(
            test_repo.path_str(),
            initial_head.to_string(),
            "hard".to_string(),
        )
        .await;

        assert!(result.is_ok());

        // HEAD should point to initial commit
        assert_eq!(test_repo.head_oid(), initial_head);

        // File should NOT exist (hard reset discards working directory)
        assert!(!test_repo.path.join("file2.txt").exists());
    }

    #[tokio::test]
    async fn test_reset_mixed() {
        let test_repo = TestRepo::with_initial_commit();
        let initial_head = test_repo.head_oid();

        // Create another commit
        test_repo.create_commit("Second commit", &[("file2.txt", "content")]);

        // Mixed reset to initial commit
        let result = reset(
            test_repo.path_str(),
            initial_head.to_string(),
            "mixed".to_string(),
        )
        .await;

        assert!(result.is_ok());

        // HEAD should point to initial commit
        assert_eq!(test_repo.head_oid(), initial_head);

        // File should still exist
        assert!(test_repo.path.join("file2.txt").exists());

        // Changes should NOT be staged (mixed reset unstages)
        let repo = test_repo.repo();
        let index = repo.index().unwrap();
        assert!(index
            .get_path(std::path::Path::new("file2.txt"), 0)
            .is_none());
    }

    #[tokio::test]
    async fn test_reset_invalid_mode() {
        let test_repo = TestRepo::with_initial_commit();

        let result = reset(
            test_repo.path_str(),
            test_repo.head_oid().to_string(),
            "invalid".to_string(),
        )
        .await;

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(matches!(err, GitnadoError::OperationFailed(_)));
    }

    #[tokio::test]
    async fn test_reset_invalid_target() {
        let repo = TestRepo::with_initial_commit();

        let result = reset(
            repo.path_str(),
            "nonexistent-ref".to_string(),
            "soft".to_string(),
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_reset_to_branch_name() {
        let repo = TestRepo::with_initial_commit();
        let initial_oid = repo.head_oid();

        // Create a branch at current position
        repo.create_branch("marker");

        // Create more commits
        repo.create_commit("Commit 2", &[("file2.txt", "content2")]);
        repo.create_commit("Commit 3", &[("file3.txt", "content3")]);

        // Reset to branch name
        let result = reset(repo.path_str(), "marker".to_string(), "hard".to_string()).await;
        assert!(result.is_ok());
        assert_eq!(repo.head_oid(), initial_oid);
    }

    #[tokio::test]
    async fn test_reset_head_tilde() {
        let repo = TestRepo::with_initial_commit();
        let initial_oid = repo.head_oid();

        // Create more commits
        repo.create_commit("Commit 2", &[("file2.txt", "content2")]);
        repo.create_commit("Commit 3", &[("file3.txt", "content3")]);

        // Reset to HEAD~2 (2 commits back)
        let result = reset(repo.path_str(), "HEAD~2".to_string(), "hard".to_string()).await;
        assert!(result.is_ok());
        assert_eq!(repo.head_oid(), initial_oid);
    }

    // ==================== Rebase Tests ====================

    #[tokio::test]
    async fn test_get_rebase_state_no_rebase() {
        let repo = TestRepo::with_initial_commit();

        let result = get_rebase_state(repo.path_str()).await;
        assert!(result.is_ok());

        let state = result.unwrap();
        assert!(!state.in_progress);
        assert!(state.head_name.is_none());
        assert!(state.onto.is_none());
        assert!(state.current_commit.is_none());
        assert_eq!(state.done_count, 0);
        assert_eq!(state.total_count, 0);
        assert!(!state.has_conflicts);
    }

    #[tokio::test]
    async fn test_get_rebase_state_serialization() {
        let state = RebaseState {
            in_progress: true,
            head_name: Some("feature".to_string()),
            onto: Some("abc123".to_string()),
            current_commit: Some("def456".to_string()),
            done_count: 2,
            total_count: 5,
            has_conflicts: false,
        };

        let json = serde_json::to_string(&state);
        assert!(json.is_ok());
        let json_str = json.unwrap();
        assert!(json_str.contains("\"inProgress\":true"));
        assert!(json_str.contains("\"headName\":\"feature\""));
        assert!(json_str.contains("\"onto\":\"abc123\""));
        assert!(json_str.contains("\"currentCommit\":\"def456\""));
        assert!(json_str.contains("\"doneCount\":2"));
        assert!(json_str.contains("\"totalCount\":5"));
        assert!(json_str.contains("\"hasConflicts\":false"));
    }

    #[tokio::test]
    async fn test_rebase_todo_entry_serialization() {
        let entry = RebaseTodoEntry {
            action: "pick".to_string(),
            commit_oid: "abc123def456".to_string(),
            commit_short: "abc123d".to_string(),
            message: "Test commit message".to_string(),
        };

        let json = serde_json::to_string(&entry);
        assert!(json.is_ok());
        let json_str = json.unwrap();
        assert!(json_str.contains("\"action\":\"pick\""));
        assert!(json_str.contains("\"commitOid\":\"abc123def456\""));
        assert!(json_str.contains("\"commitShort\":\"abc123d\""));
        assert!(json_str.contains("\"message\":\"Test commit message\""));
    }

    #[tokio::test]
    async fn test_rebase_todo_serialization() {
        let todo = RebaseTodo {
            entries: vec![
                RebaseTodoEntry {
                    action: "pick".to_string(),
                    commit_oid: "abc".to_string(),
                    commit_short: "abc".to_string(),
                    message: "First".to_string(),
                },
                RebaseTodoEntry {
                    action: "squash".to_string(),
                    commit_oid: "def".to_string(),
                    commit_short: "def".to_string(),
                    message: "Second".to_string(),
                },
            ],
            done: vec![RebaseTodoEntry {
                action: "pick".to_string(),
                commit_oid: "ghi".to_string(),
                commit_short: "ghi".to_string(),
                message: "Done".to_string(),
            }],
        };

        let json = serde_json::to_string(&todo);
        assert!(json.is_ok());
        let json_str = json.unwrap();
        assert!(json_str.contains("\"entries\":"));
        assert!(json_str.contains("\"done\":"));
        assert!(json_str.contains("\"action\":\"squash\""));
    }

    #[tokio::test]
    async fn test_get_rebase_todo_no_rebase() {
        let repo = TestRepo::with_initial_commit();

        // Should fail when no rebase in progress
        let result = get_rebase_todo(repo.path_str()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_update_rebase_todo_no_rebase() {
        let repo = TestRepo::with_initial_commit();

        // Should fail when no rebase in progress
        let result = update_rebase_todo(repo.path_str(), vec![]).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_update_rebase_todo_preserves_dependent_branch_updates() {
        let repo = TestRepo::with_initial_commit();
        let base = repo.current_branch();
        repo.create_commit("shared", &[("shared.txt", "original")]);
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        repo.create_commit("conflict", &[("shared.txt", "feature")]);
        repo.create_commit("second", &[("second.txt", "second")]);
        repo.create_branch("dependent");
        let original = repo.head_oid();
        repo.create_commit("third", &[("third.txt", "third")]);
        repo.checkout_branch(&base);
        repo.create_commit("upstream", &[("shared.txt", "upstream")]);
        repo.checkout_branch("feature");

        assert!(matches!(
            crate::commands::merge::rebase(repo.path_str(), base, Some(true)).await,
            Err(GitnadoError::RebaseConflict)
        ));
        let mut todo = get_rebase_todo(repo.path_str()).await.unwrap().entries;
        assert_eq!(todo.len(), 2, "{todo:?}");
        todo.reverse();
        update_rebase_todo(repo.path_str(), todo).await.unwrap();
        crate::commands::merge::resolve_conflict(
            repo.path_str(),
            "shared.txt".to_string(),
            "resolved".to_string(),
            None,
        )
        .await
        .unwrap();
        crate::commands::merge::continue_rebase(repo.path_str())
            .await
            .unwrap();
        let git_repo = repo.repo();
        let dependent = git_repo
            .find_reference("refs/heads/dependent")
            .unwrap()
            .target()
            .unwrap();
        assert_ne!(dependent, original);
        assert_eq!(dependent, git_repo.head().unwrap().target().unwrap());
    }

    #[tokio::test]
    async fn test_rebase_todo_detects_inline_updates_without_state_file() {
        let repo = TestRepo::with_initial_commit();
        repo.repo()
            .config()
            .unwrap()
            .set_str("core.commentChar", ";")
            .unwrap();
        let oid = repo.head_oid();
        let rebase_dir = repo.repo().path().join("rebase-merge");
        std::fs::create_dir(&rebase_dir).unwrap();
        let todo_path = rebase_dir.join("git-rebase-todo");

        for directive in ["update-ref", "u"] {
            std::fs::write(
                &todo_path,
                format!("; comment\npick {oid} initial\n{directive} refs/heads/dependent\n"),
            )
            .unwrap();
            let entries = get_rebase_todo(repo.path_str()).await.unwrap().entries;
            assert_eq!(entries.len(), 1);
            update_rebase_todo(repo.path_str(), entries).await.unwrap();
            assert!(std::fs::read_to_string(&todo_path)
                .unwrap()
                .contains(&format!("{directive} refs/heads/dependent")));
        }

        std::fs::write(&todo_path, format!("; comment\n\npick {oid} initial\n")).unwrap();
        std::fs::write(rebase_dir.join("done"), format!("pick {oid} done\n")).unwrap();
        assert_eq!(
            get_rebase_state(repo.path_str()).await.unwrap().total_count,
            2
        );
        let entries = get_rebase_todo(repo.path_str()).await.unwrap().entries;
        assert_eq!(entries.len(), 1);
        update_rebase_todo(repo.path_str(), entries).await.unwrap();
        assert!(!std::fs::read_to_string(&todo_path)
            .unwrap()
            .contains("update-ref"));
    }

    #[tokio::test]
    async fn test_skip_rebase_commit_no_rebase() {
        let repo = TestRepo::with_initial_commit();

        // Should fail when no rebase in progress
        let result = skip_rebase_commit(repo.path_str()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_rebase_todo_entry_deserialization() {
        let json = r#"{"action":"pick","commitOid":"abc123","commitShort":"abc","message":"Test"}"#;
        let entry: RebaseTodoEntry = serde_json::from_str(json).unwrap();

        assert_eq!(entry.action, "pick");
        assert_eq!(entry.commit_oid, "abc123");
        assert_eq!(entry.commit_short, "abc");
        assert_eq!(entry.message, "Test");
    }

    // ==================== Drop Commit Tests ====================

    #[tokio::test]
    async fn test_drop_commit_head() {
        let repo = TestRepo::with_initial_commit();
        let initial_oid = repo.head_oid();

        // Create a commit that we will drop
        let drop_oid = repo.create_commit("Commit to drop", &[("drop.txt", "drop content")]);

        // Verify the file exists before drop
        assert!(repo.path.join("drop.txt").exists());

        // Drop the HEAD commit
        let result = drop_commit(repo.path_str(), drop_oid.to_string()).await;

        assert!(result.is_ok());
        let drop_result = result.unwrap();
        assert!(drop_result.success);
        assert!(!drop_result.has_conflicts);
        assert_eq!(drop_result.new_tip, initial_oid.to_string());
        assert_eq!(drop_result.dropped_message, "Commit to drop");

        // HEAD should be at initial commit
        assert_eq!(repo.head_oid(), initial_oid);

        // File should be gone
        assert!(!repo.path.join("drop.txt").exists());
    }

    #[tokio::test]
    async fn test_drop_commit_middle() {
        let repo = TestRepo::with_initial_commit();

        // Create three commits: keep1 -> drop -> keep2
        repo.create_commit("Keep 1", &[("keep1.txt", "keep1")]);
        let drop_oid = repo.create_commit("Drop this", &[("drop.txt", "drop content")]);
        repo.create_commit("Keep 2", &[("keep2.txt", "keep2")]);

        // Drop the middle commit
        let result = drop_commit(repo.path_str(), drop_oid.to_string()).await;

        assert!(result.is_ok());
        let drop_result = result.unwrap();
        assert!(drop_result.success);
        assert!(!drop_result.has_conflicts);
        assert_eq!(drop_result.dropped_message, "Drop this");

        // Verify the kept files exist
        assert!(repo.path.join("keep1.txt").exists());
        assert!(repo.path.join("keep2.txt").exists());

        // Verify the dropped file no longer exists
        assert!(!repo.path.join("drop.txt").exists());

        // Verify the commit history no longer contains the dropped commit
        let git_repo = repo.repo();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.summary().unwrap(), Some("Keep 2"));
        let parent = head.parent(0).unwrap();
        assert_eq!(parent.summary().unwrap(), Some("Keep 1"));
    }

    #[tokio::test]
    async fn test_drop_commit_invalid_oid() {
        let repo = TestRepo::with_initial_commit();
        let result = drop_commit(repo.path_str(), "invalid-oid".to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_drop_commit_nonexistent() {
        let repo = TestRepo::with_initial_commit();
        let result = drop_commit(
            repo.path_str(),
            "0000000000000000000000000000000000000000".to_string(),
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_drop_commit_root_fails() {
        let repo = TestRepo::with_initial_commit();
        let root_oid = repo.head_oid();

        // Dropping the root commit should fail
        let result = drop_commit(repo.path_str(), root_oid.to_string()).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().contains("Cannot drop root commit"));
    }

    #[tokio::test]
    async fn test_drop_commit_not_ancestor_of_head() {
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        // Create a commit on a feature branch
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        let feature_oid = repo.create_commit("Feature commit", &[("feature.txt", "content")]);

        // Go back to default branch and create a different commit
        repo.checkout_branch(&default_branch);
        repo.create_commit("Main commit", &[("main.txt", "content")]);

        // Trying to drop the feature commit from default branch should fail
        let result = drop_commit(repo.path_str(), feature_oid.to_string()).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_drop_commit_result_serialization() {
        let result = DropCommitResult {
            success: true,
            new_tip: "abc123def456".to_string(),
            has_conflicts: false,
            dropped_message: "Dropped commit message".to_string(),
        };

        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"success\":true"));
        assert!(json.contains("\"newTip\":\"abc123def456\""));
        assert!(json.contains("\"hasConflicts\":false"));
        assert!(json.contains("\"droppedMessage\":\"Dropped commit message\""));
    }

    #[tokio::test]
    async fn test_drop_commit_preserves_subsequent_commits() {
        let repo = TestRepo::with_initial_commit();

        // Create a chain: initial -> A -> B (drop) -> C -> D
        repo.create_commit("Commit A", &[("a.txt", "a")]);
        let drop_oid = repo.create_commit("Commit B", &[("b.txt", "b")]);
        repo.create_commit("Commit C", &[("c.txt", "c")]);
        repo.create_commit("Commit D", &[("d.txt", "d")]);

        let result = drop_commit(repo.path_str(), drop_oid.to_string()).await;

        assert!(result.is_ok());
        let drop_result = result.unwrap();
        assert!(drop_result.success);

        // Files from non-dropped commits should exist
        assert!(repo.path.join("a.txt").exists());
        assert!(repo.path.join("c.txt").exists());
        assert!(repo.path.join("d.txt").exists());

        // File from dropped commit should not exist
        assert!(!repo.path.join("b.txt").exists());

        // Verify the commit chain: D -> C -> A -> initial
        let git_repo = repo.repo();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.summary().unwrap(), Some("Commit D"));
        let c = head.parent(0).unwrap();
        assert_eq!(c.summary().unwrap(), Some("Commit C"));
        let a = c.parent(0).unwrap();
        assert_eq!(a.summary().unwrap(), Some("Commit A"));
    }

    #[tokio::test]
    async fn test_drop_commit_conflict_returns_result_instead_of_err() {
        let repo = TestRepo::with_initial_commit();

        // Commit to drop creates file.txt = "line1"
        let drop_oid = repo.create_commit("Drop this", &[("file.txt", "line1\n")]);
        // Descendant modifies file.txt to "line2" (depends on drop_oid's change)
        let tip_oid = repo.create_commit("Modify file", &[("file.txt", "line2\n")]);

        let result = drop_commit(repo.path_str(), drop_oid.to_string()).await;
        assert!(
            result.is_ok(),
            "conflicting drop_commit should return Ok(DropCommitResult), got {:?}",
            result.err()
        );
        let drop_result = result.unwrap();
        assert!(!drop_result.success);
        assert!(drop_result.has_conflicts);
        assert_eq!(drop_result.dropped_message, "Drop this");
        assert_eq!(repo.head_oid(), tip_oid);
    }

    #[tokio::test]
    async fn test_drop_commit_rejects_merge_commit_and_dropping_across_merge() {
        let repo = TestRepo::with_initial_commit();
        let main = repo.current_branch();

        let before_merge = repo.create_commit("Before merge", &[("before.txt", "before")]);

        repo.create_branch("side");
        repo.checkout_branch("side");
        let side_oid = repo.create_commit("Side work", &[("side.txt", "side")]);

        repo.checkout_branch(&main);
        repo.create_commit("Main work", &[("main.txt", "main")]);

        // Create a real 2-parent merge commit
        let merge_oid = {
            let git = repo.repo();
            let head = git.head().unwrap().peel_to_commit().unwrap();
            let other = git.find_commit(side_oid).unwrap();
            let mut merged = git.merge_commits(&head, &other, None).unwrap();
            let tree_oid = merged.write_tree_to(&git).unwrap();
            let tree = git.find_tree(tree_oid).unwrap();
            let sig = git.signature().unwrap();
            let oid = git
                .commit(
                    Some("HEAD"),
                    &sig,
                    &sig,
                    "Merge branch 'side'",
                    &tree,
                    &[&head, &other],
                )
                .unwrap();
            let obj = git.find_object(oid, None).unwrap();
            git.reset(&obj, git2::ResetType::Hard, None).unwrap();
            oid
        };

        // 1. Directly dropping the merge commit must be rejected
        let direct_err = drop_commit(repo.path_str(), merge_oid.to_string()).await;
        assert!(direct_err.is_err(), "dropping a merge commit must fail");
        assert_eq!(repo.head_oid(), merge_oid);

        // 2. Dropping an ancestor commit across the merge commit must be rejected
        let across_err = drop_commit(repo.path_str(), before_merge.to_string()).await;
        assert!(
            across_err.is_err(),
            "dropping an ancestor across a merge commit must fail"
        );
        assert_eq!(repo.head_oid(), merge_oid);
    }

    // ==================== Reorder Commits Tests ====================

    #[tokio::test]
    async fn test_reorder_commits_reverse_two() {
        let repo = TestRepo::with_initial_commit();
        let base_oid = repo.head_oid();

        // Create two commits: A -> B
        let commit_a = repo.create_commit("Commit A", &[("a.txt", "a content")]);
        let commit_b = repo.create_commit("Commit B", &[("b.txt", "b content")]);

        // Reorder to: B -> A (reversed)
        let result = reorder_commits(
            repo.path_str(),
            base_oid.to_string(),
            vec![commit_b.to_string(), commit_a.to_string()],
        )
        .await;

        assert!(result.is_ok());
        let reorder_result = result.unwrap();
        assert!(reorder_result.success);
        assert_eq!(reorder_result.reordered_count, 2);
        assert!(!reorder_result.has_conflicts);

        // Verify both files still exist
        assert!(repo.path.join("a.txt").exists());
        assert!(repo.path.join("b.txt").exists());

        // Verify the commit order is now reversed: A on top, B below
        let git_repo = repo.repo();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.summary().unwrap(), Some("Commit A"));
        let parent = head.parent(0).unwrap();
        assert_eq!(parent.summary().unwrap(), Some("Commit B"));
    }

    #[tokio::test]
    async fn test_reorder_commits_three_commits() {
        let repo = TestRepo::with_initial_commit();
        let base_oid = repo.head_oid();

        // Create three commits: A -> B -> C
        let commit_a = repo.create_commit("Commit A", &[("a.txt", "a")]);
        let commit_b = repo.create_commit("Commit B", &[("b.txt", "b")]);
        let commit_c = repo.create_commit("Commit C", &[("c.txt", "c")]);

        // Reorder to: C -> A -> B
        let result = reorder_commits(
            repo.path_str(),
            base_oid.to_string(),
            vec![
                commit_c.to_string(),
                commit_a.to_string(),
                commit_b.to_string(),
            ],
        )
        .await;

        assert!(result.is_ok());
        let reorder_result = result.unwrap();
        assert!(reorder_result.success);
        assert_eq!(reorder_result.reordered_count, 3);

        // Verify all files exist
        assert!(repo.path.join("a.txt").exists());
        assert!(repo.path.join("b.txt").exists());
        assert!(repo.path.join("c.txt").exists());

        // Verify the commit order: B -> A -> C -> base
        let git_repo = repo.repo();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.summary().unwrap(), Some("Commit B"));
        let second = head.parent(0).unwrap();
        assert_eq!(second.summary().unwrap(), Some("Commit A"));
        let third = second.parent(0).unwrap();
        assert_eq!(third.summary().unwrap(), Some("Commit C"));
    }

    #[tokio::test]
    async fn test_reorder_commits_empty_list_fails() {
        let repo = TestRepo::with_initial_commit();
        let base_oid = repo.head_oid();

        let result = reorder_commits(repo.path_str(), base_oid.to_string(), vec![]).await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().contains("No commits specified"));
    }

    #[tokio::test]
    async fn test_reorder_commits_invalid_base_oid() {
        let repo = TestRepo::with_initial_commit();
        let commit_a = repo.create_commit("Commit A", &[("a.txt", "a")]);

        let result = reorder_commits(
            repo.path_str(),
            "invalid-oid".to_string(),
            vec![commit_a.to_string()],
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_reorder_commits_invalid_commit_oid() {
        let repo = TestRepo::with_initial_commit();
        let base_oid = repo.head_oid();

        let result = reorder_commits(
            repo.path_str(),
            base_oid.to_string(),
            vec!["invalid-oid".to_string()],
        )
        .await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_reorder_commits_mismatched_commits_fails() {
        let repo = TestRepo::with_initial_commit();
        let base_oid = repo.head_oid();

        // Create two commits
        let commit_a = repo.create_commit("Commit A", &[("a.txt", "a")]);
        let _commit_b = repo.create_commit("Commit B", &[("b.txt", "b")]);

        // Try to reorder with only one of the two commits - should fail
        let result = reorder_commits(
            repo.path_str(),
            base_oid.to_string(),
            vec![commit_a.to_string()],
        )
        .await;
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().contains("exactly the same commits"));
    }

    #[tokio::test]
    async fn test_reorder_commits_preserves_messages() {
        let repo = TestRepo::with_initial_commit();
        let base_oid = repo.head_oid();

        let commit_a = repo.create_commit("Message for A", &[("a.txt", "a")]);
        let commit_b = repo.create_commit("Message for B", &[("b.txt", "b")]);

        // Reverse the order
        let result = reorder_commits(
            repo.path_str(),
            base_oid.to_string(),
            vec![commit_b.to_string(), commit_a.to_string()],
        )
        .await;

        assert!(result.is_ok());

        // Verify commit messages are preserved
        let git_repo = repo.repo();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.summary().unwrap(), Some("Message for A"));
        let parent = head.parent(0).unwrap();
        assert_eq!(parent.summary().unwrap(), Some("Message for B"));
    }

    #[tokio::test]
    async fn test_reorder_commits_same_order() {
        let repo = TestRepo::with_initial_commit();
        let base_oid = repo.head_oid();

        // Create commits
        let commit_a = repo.create_commit("Commit A", &[("a.txt", "a")]);
        let commit_b = repo.create_commit("Commit B", &[("b.txt", "b")]);

        // Reorder in the same order (no-op reorder)
        let result = reorder_commits(
            repo.path_str(),
            base_oid.to_string(),
            vec![commit_a.to_string(), commit_b.to_string()],
        )
        .await;

        assert!(result.is_ok());
        let reorder_result = result.unwrap();
        assert!(reorder_result.success);
        assert_eq!(reorder_result.reordered_count, 2);

        // Verify commit order is still A -> B
        let git_repo = repo.repo();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        assert_eq!(head.summary().unwrap(), Some("Commit B"));
        let parent = head.parent(0).unwrap();
        assert_eq!(parent.summary().unwrap(), Some("Commit A"));
    }

    #[tokio::test]
    async fn test_reorder_result_serialization() {
        let result = ReorderResult {
            success: true,
            new_tip: "abc123def456".to_string(),
            reordered_count: 3,
            has_conflicts: false,
        };

        let json = serde_json::to_string(&result).unwrap();
        assert!(json.contains("\"success\":true"));
        assert!(json.contains("\"newTip\":\"abc123def456\""));
        assert!(json.contains("\"reorderedCount\":3"));
        assert!(json.contains("\"hasConflicts\":false"));
    }

    // ==================== Cherry-Pick From Branch Tests ====================

    #[tokio::test]
    async fn test_cherry_pick_from_branch_single_commit() {
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        // Create a feature branch with a commit
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        repo.create_commit("Feature commit", &[("feature.txt", "feature content")]);

        // Go back to default branch
        repo.checkout_branch(&default_branch);

        // Cherry-pick from the feature branch (default count = 1)
        let result = cherry_pick_from_branch(repo.path_str(), "feature".to_string(), None).await;

        assert!(result.is_ok());
        let commits = result.unwrap();
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].summary, "Feature commit");

        // Verify the file exists
        let content = std::fs::read_to_string(repo.path.join("feature.txt")).unwrap();
        assert_eq!(content, "feature content");
    }

    #[tokio::test]
    async fn test_cherry_pick_from_branch_multiple_commits() {
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        // Create a feature branch with multiple commits
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        repo.create_commit("Feature commit 1", &[("file1.txt", "content1")]);
        repo.create_commit("Feature commit 2", &[("file2.txt", "content2")]);
        repo.create_commit("Feature commit 3", &[("file3.txt", "content3")]);

        // Go back to default branch
        repo.checkout_branch(&default_branch);

        // Cherry-pick 2 commits from the tip
        let result = cherry_pick_from_branch(repo.path_str(), "feature".to_string(), Some(2)).await;

        assert!(result.is_ok());
        let commits = result.unwrap();
        assert_eq!(commits.len(), 2);
        // Oldest first: commit 2, then commit 3
        assert_eq!(commits[0].summary, "Feature commit 2");
        assert_eq!(commits[1].summary, "Feature commit 3");

        // Verify both files exist
        assert!(repo.path.join("file2.txt").exists());
        assert!(repo.path.join("file3.txt").exists());
        // file1.txt should NOT exist since we only picked the last 2
        assert!(!repo.path.join("file1.txt").exists());
    }

    #[tokio::test]
    async fn test_cherry_pick_from_branch_not_found() {
        let repo = TestRepo::with_initial_commit();

        let result =
            cherry_pick_from_branch(repo.path_str(), "nonexistent".to_string(), None).await;

        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_cherry_pick_from_branch_zero_count_fails() {
        let repo = TestRepo::with_initial_commit();
        repo.create_branch("feature");

        let result = cherry_pick_from_branch(repo.path_str(), "feature".to_string(), Some(0)).await;

        assert!(result.is_err());
        let err = result.unwrap_err();
        assert!(err.to_string().contains("Count must be at least 1"));
    }

    #[tokio::test]
    async fn test_cherry_pick_from_branch_count_exceeds_history() {
        let repo = TestRepo::with_initial_commit();
        let default_branch = repo.current_branch();

        // Create feature branch with 1 commit (plus the initial commit)
        repo.create_branch("feature");
        repo.checkout_branch("feature");
        repo.create_commit("Feature commit", &[("feature.txt", "content")]);

        repo.checkout_branch(&default_branch);

        // Request 100 commits but branch only has 2 total (initial + feature)
        let result =
            cherry_pick_from_branch(repo.path_str(), "feature".to_string(), Some(100)).await;

        // Should succeed, cherry-picking all available commits
        // The initial commit is a root commit so it will fail on root commit check
        // Actually, it will try to cherry-pick root commit which should fail
        assert!(result.is_err());
    }

    // ==================== Regression tests: canonical git parity ====================

    /// Build a merge commit on the current HEAD merging in `other`, returning its
    /// oid. The merge's tree is just HEAD's tree (content is irrelevant for these
    /// tests, which only exercise the merge-parent handling).
    fn make_merge_commit(repo: &TestRepo, other: git2::Oid) -> git2::Oid {
        let git_repo = repo.repo();
        let sig = git_repo.signature().unwrap();
        let head = git_repo.head().unwrap().peel_to_commit().unwrap();
        let other_commit = git_repo.find_commit(other).unwrap();
        let tree = head.tree().unwrap();
        git_repo
            .commit(
                Some("HEAD"),
                &sig,
                &sig,
                "Merge commit",
                &tree,
                &[&head, &other_commit],
            )
            .unwrap()
    }

    // ---- Finding 42: empty cherry-pick / revert must stop, not commit ----

    #[tokio::test]
    async fn test_cherry_pick_already_applied_stops() {
        let test_repo = TestRepo::with_initial_commit();

        // Commit a change on feature, then make the identical change on main.
        test_repo.create_commit("Base", &[("f.txt", "x")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Change to y", &[("f.txt", "y")]);

        test_repo.checkout_branch("main");
        test_repo.create_commit("Same change to y", &[("f.txt", "y")]);
        let head_before = test_repo.head_oid();

        // Cherry-picking the already-applied change must stop with an empty error
        // and create NO commit (matching `git cherry-pick`'s default --empty=stop).
        let result = cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None).await;
        assert!(result.is_err(), "empty cherry-pick must not succeed");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .to_lowercase()
                .contains("empty"),
            "error should explain the pick is empty"
        );

        // HEAD must not have advanced (no empty commit was created).
        assert_eq!(test_repo.head_oid(), head_before);
        // git leaves CHERRY_PICK_HEAD in place so the user can skip/abort.
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::CherryPick);
    }

    #[tokio::test]
    async fn test_revert_already_undone_stops() {
        let test_repo = TestRepo::with_initial_commit();

        // f.txt starts at x, A changes it to y, B changes it back to x (the exact
        // inverse). Reverting A is then a no-op → empty.
        test_repo.create_commit("Setup", &[("f.txt", "x")]);
        let add_oid = test_repo.create_commit("A: x->y", &[("f.txt", "y")]);
        test_repo.create_commit("B: y->x", &[("f.txt", "x")]);
        let head_before = test_repo.head_oid();

        // Reverting the already-undone commit is empty; git stops.
        let result = revert(test_repo.path_str(), add_oid.to_string(), None).await;
        assert!(result.is_err(), "empty revert must not succeed");
        assert!(
            result
                .unwrap_err()
                .to_string()
                .to_lowercase()
                .contains("empty"),
            "error should explain the revert is empty"
        );
        assert_eq!(test_repo.head_oid(), head_before);
    }

    // ---- Finding 43: merge commits require an explicit mainline ----

    #[tokio::test]
    async fn test_cherry_pick_merge_without_mainline_refuses() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feat = test_repo.create_commit("Feature", &[("feat.txt", "f")]);
        test_repo.checkout_branch("main");
        test_repo.create_commit("Main", &[("main.txt", "m")]);
        let merge_oid = make_merge_commit(&test_repo, feat);

        // Without a mainline, git refuses to cherry-pick a merge commit.
        let result = cherry_pick(test_repo.path_str(), merge_oid.to_string(), None, None).await;
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .to_lowercase()
                .contains("mainline"),
            "error should mention the missing mainline"
        );

        // An out-of-range mainline is rejected too.
        let result = cherry_pick(test_repo.path_str(), merge_oid.to_string(), None, Some(5)).await;
        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .to_lowercase()
            .contains("out of range"));
    }

    #[tokio::test]
    async fn test_revert_merge_without_mainline_refuses() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feat = test_repo.create_commit("Feature", &[("feat.txt", "f")]);
        test_repo.checkout_branch("main");
        test_repo.create_commit("Main", &[("main.txt", "m")]);
        let merge_oid = make_merge_commit(&test_repo, feat);

        let result = revert(test_repo.path_str(), merge_oid.to_string(), None).await;
        assert!(result.is_err());
        assert!(
            result
                .unwrap_err()
                .to_string()
                .to_lowercase()
                .contains("mainline"),
            "error should mention the missing mainline"
        );
    }

    #[tokio::test]
    async fn test_cherry_pick_merge_with_mainline_is_accepted() {
        // With an explicit, in-range mainline the merge-commit guard must NOT
        // block the operation — the frontend now always supplies one for merge
        // commits, so this contract must hold (any later empty/conflict outcome
        // is fine; what must not happen is the "no mainline" refusal).
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feat = test_repo.create_commit("Feature", &[("feat.txt", "f")]);
        test_repo.checkout_branch("main");
        test_repo.create_commit("Main", &[("main.txt", "m")]);
        let merge_oid = make_merge_commit(&test_repo, feat);

        let result = cherry_pick(test_repo.path_str(), merge_oid.to_string(), None, Some(1)).await;
        if let Err(e) = &result {
            assert!(
                !e.to_string()
                    .to_lowercase()
                    .contains("no mainline parent was given"),
                "an explicit mainline must satisfy the merge-commit guard, got: {e}"
            );
        }
    }

    #[tokio::test]
    async fn test_revert_merge_with_mainline_is_accepted() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feat = test_repo.create_commit("Feature", &[("feat.txt", "f")]);
        test_repo.checkout_branch("main");
        test_repo.create_commit("Main", &[("main.txt", "m")]);
        let merge_oid = make_merge_commit(&test_repo, feat);

        let result = revert(test_repo.path_str(), merge_oid.to_string(), Some(1)).await;
        if let Err(e) = &result {
            assert!(
                !e.to_string()
                    .to_lowercase()
                    .contains("no mainline parent was given"),
                "an explicit mainline must satisfy the merge-commit guard, got: {e}"
            );
        }
    }

    // ---- Finding 40: aborting must preserve unrelated uncommitted work ----

    fn stage_file(test_repo: &TestRepo, path: &str, content: &str) -> git2::Oid {
        std::fs::write(test_repo.path.join(path), content).unwrap();
        let repo = test_repo.repo();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new(path)).unwrap();
        index.write().unwrap();
        index.get_path(std::path::Path::new(path), 0).unwrap().id
    }

    #[tokio::test]
    async fn test_cherry_pick_refuses_preexisting_staged_changes() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Add unrelated", &[("unrelated.txt", "original")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Feature commit", &[("feature.txt", "feature")]);
        test_repo.checkout_branch("main");

        let staged_oid = stage_file(&test_repo, "unrelated.txt", "STAGED WORK");
        let result = cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None).await;

        assert!(result
            .unwrap_err()
            .to_string()
            .contains("index has staged changes"));
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert_eq!(
            test_repo
                .repo()
                .index()
                .unwrap()
                .get_path(std::path::Path::new("unrelated.txt"), 0)
                .unwrap()
                .id,
            staged_oid
        );
    }

    #[tokio::test]
    async fn test_revert_refuses_preexisting_staged_changes() {
        let test_repo = TestRepo::with_initial_commit();
        let revert_oid = test_repo.create_commit("Add file", &[("file.txt", "content")]);
        test_repo.create_commit("Add unrelated", &[("unrelated.txt", "original")]);

        let staged_oid = stage_file(&test_repo, "unrelated.txt", "STAGED WORK");
        let result = revert(test_repo.path_str(), revert_oid.to_string(), None).await;

        assert!(result
            .unwrap_err()
            .to_string()
            .contains("index has staged changes"));
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert_eq!(
            test_repo
                .repo()
                .index()
                .unwrap()
                .get_path(std::path::Path::new("unrelated.txt"), 0)
                .unwrap()
                .id,
            staged_oid
        );
    }

    #[tokio::test]
    async fn test_cherry_pick_range_refuses_preexisting_staged_changes() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Add unrelated", &[("unrelated.txt", "original")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Feature commit", &[("feature.txt", "feature")]);
        test_repo.checkout_branch("main");

        let staged_oid = stage_file(&test_repo, "unrelated.txt", "STAGED WORK");
        let result = cherry_pick_range(test_repo.path_str(), vec![feature_oid.to_string()]).await;

        assert!(result
            .unwrap_err()
            .to_string()
            .contains("index has staged changes"));
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert_eq!(
            test_repo
                .repo()
                .index()
                .unwrap()
                .get_path(std::path::Path::new("unrelated.txt"), 0)
                .unwrap()
                .id,
            staged_oid
        );
    }

    #[tokio::test]
    async fn test_cherry_pick_from_branch_refuses_preexisting_staged_changes() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Add unrelated", &[("unrelated.txt", "original")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        test_repo.create_commit("Feature commit", &[("feature.txt", "feature")]);
        test_repo.checkout_branch("main");

        let staged_oid = stage_file(&test_repo, "unrelated.txt", "STAGED WORK");
        let result =
            cherry_pick_from_branch(test_repo.path_str(), "feature".to_string(), None).await;

        assert!(result
            .unwrap_err()
            .to_string()
            .contains("index has staged changes"));
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert_eq!(
            test_repo
                .repo()
                .index()
                .unwrap()
                .get_path(std::path::Path::new("unrelated.txt"), 0)
                .unwrap()
                .id,
            staged_oid
        );
    }

    #[tokio::test]
    async fn test_no_commit_cherry_pick_refuses_preexisting_staged_changes() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit(
            "Add files",
            &[("conflict.txt", "base"), ("unrelated.txt", "original")],
        );
        let repo = test_repo.repo();
        let head_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let parent = head_commit.parent(0).unwrap();
        repo.branch("feature", &parent, false).unwrap();
        test_repo.checkout_branch("feature");
        let feature_oid =
            test_repo.create_commit("Feature conflict", &[("conflict.txt", "feature")]);
        test_repo.checkout_branch("main");
        test_repo.create_commit("Main conflict", &[("conflict.txt", "main")]);

        let staged_oid = stage_file(&test_repo, "unrelated.txt", "PRECIOUS STAGED WORK");
        let result = cherry_pick(
            test_repo.path_str(),
            feature_oid.to_string(),
            Some(true),
            None,
        )
        .await;
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("index has staged changes"));

        let repo = test_repo.repo();
        assert_eq!(repo.state(), git2::RepositoryState::Clean);
        assert_eq!(
            std::fs::read_to_string(test_repo.path.join("unrelated.txt")).unwrap(),
            "PRECIOUS STAGED WORK"
        );
        assert_eq!(
            repo.index()
                .unwrap()
                .get_path(std::path::Path::new("unrelated.txt"), 0)
                .unwrap()
                .id,
            staged_oid
        );
    }

    /// A `no_commit` pick leaves its work staged with `state()` back to Clean,
    /// so the next pick meets the guard. libgit2's merge preflight refuses that
    /// index regardless (it rejects any index that differs from HEAD, even a
    /// pure addition), so the guard is not what makes chaining impossible — it
    /// only replaces libgit2's "uncommitted changes would be overwritten by
    /// merge" with something the user can act on. The first pick's work must
    /// survive intact either way.
    #[tokio::test]
    async fn test_no_commit_cherry_pick_chain_reports_actionable_error() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let first = test_repo.create_commit("First", &[("first.txt", "first")]);
        let second = test_repo.create_commit("Second", &[("second.txt", "second")]);
        test_repo.checkout_branch("main");

        cherry_pick(test_repo.path_str(), first.to_string(), Some(true), None)
            .await
            .expect("first no_commit pick should succeed");

        let err = cherry_pick(test_repo.path_str(), second.to_string(), Some(true), None)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("index has staged changes"),
            "expected an actionable message, got: {err}"
        );

        let repo = test_repo.repo();
        assert_eq!(repo.state(), git2::RepositoryState::Clean);
        assert!(repo
            .index()
            .unwrap()
            .get_path(std::path::Path::new("first.txt"), 0)
            .is_some());
    }

    /// A staged deletion of a path HEAD tracks is work the operation could
    /// destroy just as surely as a staged edit, so it must still be refused.
    #[tokio::test]
    async fn test_cherry_pick_refuses_staged_deletion() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Add unrelated", &[("unrelated.txt", "original")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Feature commit", &[("feature.txt", "feature")]);
        test_repo.checkout_branch("main");

        let repo = test_repo.repo();
        let mut index = repo.index().unwrap();
        index
            .remove_path(std::path::Path::new("unrelated.txt"))
            .unwrap();
        index.write().unwrap();

        let result = cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None).await;
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("index has staged changes"));
    }

    /// A conflicted stash apply leaves unmerged entries in the index while
    /// `state()` stays Clean. Diffing (or writing) a tree fails outright there,
    /// so the guard must recognise it rather than leak a raw libgit2 error.
    fn leave_conflicted_index(test_repo: &TestRepo) {
        test_repo.create_commit("Base", &[("conflict.txt", "base")]);
        {
            let mut repo = test_repo.repo();
            std::fs::write(test_repo.path.join("conflict.txt"), "stashed").unwrap();
            let signature = repo.signature().unwrap();
            repo.stash_save(&signature, "wip", None).unwrap();
        }
        test_repo.create_commit("Diverge", &[("conflict.txt", "other")]);

        // Re-open: a Repository handle caches its index, so the one that saved
        // the stash would apply against a stale snapshot.
        let mut repo = test_repo.repo();
        repo.stash_apply(0, None).unwrap();
        assert!(repo.index().unwrap().has_conflicts());
        assert_eq!(repo.state(), git2::RepositoryState::Clean);
    }

    #[tokio::test]
    async fn test_revert_refuses_unmerged_index() {
        let test_repo = TestRepo::with_initial_commit();
        let revert_oid = test_repo.create_commit("Add file", &[("file.txt", "content")]);
        leave_conflicted_index(&test_repo);

        let err = revert(test_repo.path_str(), revert_oid.to_string(), None)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("index has unmerged files"),
            "expected an actionable message, got: {err}"
        );
    }

    #[tokio::test]
    async fn test_cherry_pick_refuses_unmerged_index() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Feature commit", &[("feature.txt", "feature")]);
        test_repo.checkout_branch("main");
        leave_conflicted_index(&test_repo);

        let err = cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("index has unmerged files"),
            "expected an actionable message, got: {err}"
        );
    }

    #[tokio::test]
    async fn test_abort_cherry_pick_preserves_unrelated_changes() {
        let test_repo = TestRepo::with_initial_commit();

        // Commit conflict.txt and unrelated.txt on main.
        test_repo.create_commit(
            "Add files",
            &[("conflict.txt", "base"), ("unrelated.txt", "orig")],
        );
        let repo = test_repo.repo();
        let head_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let parent = head_commit.parent(0).unwrap();
        repo.branch("feature", &parent, false).unwrap();
        test_repo.checkout_branch("feature");
        let feature_oid =
            test_repo.create_commit("Feature conflict", &[("conflict.txt", "feature")]);
        test_repo.checkout_branch("main");
        // Re-add conflict.txt on main so the pick conflicts.
        test_repo.create_commit("Main conflict", &[("conflict.txt", "main")]);

        // Uncommitted edit to an unrelated tracked file.
        std::fs::write(test_repo.path.join("unrelated.txt"), "PRECIOUS WORK").unwrap();

        // Cherry-pick conflicts on conflict.txt.
        let result = cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None).await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));

        // Abort must restore conflict.txt but preserve the unrelated edit.
        abort_cherry_pick(test_repo.path_str()).await.unwrap();

        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        let unrelated = std::fs::read_to_string(test_repo.path.join("unrelated.txt")).unwrap();
        assert_eq!(
            unrelated, "PRECIOUS WORK",
            "unrelated uncommitted work must survive the abort"
        );
        let conflict = std::fs::read_to_string(test_repo.path.join("conflict.txt")).unwrap();
        assert_eq!(conflict, "main", "conflicted file restored to HEAD");
    }

    #[tokio::test]
    async fn test_abort_revert_preserves_unrelated_changes() {
        let test_repo = TestRepo::with_initial_commit();

        test_repo.create_commit("Add unrelated", &[("unrelated.txt", "orig")]);
        let add_oid = test_repo.create_commit("Add file", &[("file.txt", "original")]);
        test_repo.create_commit("Modify file", &[("file.txt", "modified")]);

        std::fs::write(test_repo.path.join("unrelated.txt"), "PRECIOUS WORK").unwrap();

        // Reverting the add conflicts on file.txt (later modified).
        let result = revert(test_repo.path_str(), add_oid.to_string(), None).await;
        assert!(matches!(result, Err(GitnadoError::RevertConflict)));

        abort_revert(test_repo.path_str()).await.unwrap();

        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        let unrelated = std::fs::read_to_string(test_repo.path.join("unrelated.txt")).unwrap();
        assert_eq!(unrelated, "PRECIOUS WORK");
    }

    /// A cherry-pick that ADDS a file whose name is not valid UTF-8 must still
    /// have that file removed on abort.
    ///
    /// git paths are bytes; on unix a non-UTF-8 filename is ordinary. Decoding
    /// it with `from_utf8(..).unwrap_or("")` collapsed the path to the workdir
    /// root, so the explicit removal — the step that handles files ADDED by the
    /// operation, which a path-scoped checkout_head cannot restore because they
    /// are absent from HEAD — silently did nothing and left the file behind.
    ///
    /// Not macOS: APFS and HFS+ validate file names as UTF-8 and refuse to
    /// create this one at all, so the situation the test describes cannot
    /// arise there. Running it anyway only produced a failed `fs::write`.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[tokio::test]
    async fn test_abort_cherry_pick_removes_added_non_utf8_path() {
        use std::os::unix::ffi::OsStrExt;

        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Base", &[("shared.txt", "base")]);

        let odd_name = std::ffi::OsStr::from_bytes(b"added-\xff.txt");
        let odd_rel = std::path::Path::new(odd_name);

        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        // Commit the odd-named file alongside a conflicting edit, so the pick
        // both adds it and fails.
        std::fs::write(test_repo.path.join(odd_rel), "picked").unwrap();
        std::fs::write(test_repo.path.join("shared.txt"), "feature").unwrap();
        let feature_oid = {
            let repo = test_repo.repo();
            let mut index = repo.index().unwrap();
            index.add_path(odd_rel).unwrap();
            index.add_path(std::path::Path::new("shared.txt")).unwrap();
            index.write().unwrap();
            let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
            let sig = repo.signature().unwrap();
            let parent = repo.head().unwrap().peel_to_commit().unwrap();
            repo.commit(Some("HEAD"), &sig, &sig, "Feature", &tree, &[&parent])
                .unwrap()
        };

        test_repo.checkout_branch("main");
        test_repo.create_commit("Main edits shared", &[("shared.txt", "main")]);

        let result = cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None).await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));
        assert!(
            test_repo.path.join(odd_rel).exists(),
            "the conflicting pick writes the added file into the working tree"
        );

        abort_cherry_pick(test_repo.path_str()).await.unwrap();

        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert!(
            !test_repo.path.join(odd_rel).exists(),
            "abort must remove a file the pick added, whatever its name encodes to"
        );
    }

    // ---- Finding 44: multi-commit sequencer abort rewinds & continue resumes ----

    /// Set up main at M with a feature branch [A (clean), B (conflicts), C (clean)]
    /// branched before M. Returns (pre_sequence_head = M, [A, B, C]).
    fn setup_range(test_repo: &TestRepo) -> (git2::Oid, git2::Oid, git2::Oid, git2::Oid) {
        // Base commit adds shared.txt.
        test_repo.create_commit("Base", &[("shared.txt", "base")]);
        // Feature branch from base.
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let a = test_repo.create_commit("A adds a.txt", &[("a.txt", "a")]);
        let b = test_repo.create_commit("B edits shared", &[("shared.txt", "feature")]);
        let c = test_repo.create_commit("C adds c.txt", &[("c.txt", "c")]);
        // Main diverges: edit shared.txt so B will conflict.
        test_repo.checkout_branch("main");
        test_repo.create_commit("Main edits shared", &[("shared.txt", "main")]);
        let m = test_repo.head_oid();
        (m, a, b, c)
    }

    #[tokio::test]
    async fn test_cherry_pick_range_abort_rewinds_applied_picks() {
        let test_repo = TestRepo::with_initial_commit();
        let (m, a, b, _c) = setup_range(&test_repo);

        // Range [A, B]: A applies cleanly, B conflicts.
        let result =
            cherry_pick_range(test_repo.path_str(), vec![a.to_string(), b.to_string()]).await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));

        // A was applied on top of M, so HEAD advanced and a.txt exists.
        assert_ne!(test_repo.head_oid(), m);
        assert!(test_repo.path.join("a.txt").exists());

        // Abort must rewind HEAD all the way back to the pre-sequence commit M,
        // removing the already-applied A (git's return-to-pre-sequence-HEAD).
        abort_cherry_pick(test_repo.path_str()).await.unwrap();

        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert_eq!(
            test_repo.head_oid(),
            m,
            "abort must rewind to pre-sequence HEAD"
        );
        assert!(
            !test_repo.path.join("a.txt").exists(),
            "applied pick removed"
        );
        // Sequencer sidecar files must be cleaned up.
        let git_dir = test_repo.repo().path().to_path_buf();
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE).exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE_HEAD).exists());
    }

    #[tokio::test]
    async fn test_cherry_pick_range_abort_rewinds_on_empty_mid_pick() {
        // A mid-range pick that is already present in HEAD stops the sequence
        // with an "empty" error (not a conflict). Abort must still rewind the
        // whole range to the pre-sequence HEAD, removing earlier applied picks —
        // this only works if the sequence head was persisted before the loop.
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Base", &[("shared.txt", "base")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let a = test_repo.create_commit("A adds a.txt", &[("a.txt", "a")]);
        let d = test_repo.create_commit("D adds d.txt", &[("d.txt", "d")]);
        let e = test_repo.create_commit("E adds e.txt", &[("e.txt", "e")]);

        // Pre-apply D onto main so the mid-range pick of D becomes empty.
        test_repo.checkout_branch("main");
        cherry_pick(test_repo.path_str(), d.to_string(), None, None)
            .await
            .unwrap();
        let pre_seq = test_repo.head_oid();

        // Range [A, D, E]: A applies, D is empty -> Err; repo left mid-sequence.
        let result = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), d.to_string(), e.to_string()],
        )
        .await;
        assert!(
            result.is_err(),
            "an already-applied mid-range pick must error"
        );
        assert_ne!(test_repo.head_oid(), pre_seq, "A was applied");

        // Abort must rewind to the pre-sequence HEAD, removing the applied A.
        abort_cherry_pick(test_repo.path_str()).await.unwrap();
        assert_eq!(
            test_repo.head_oid(),
            pre_seq,
            "abort must rewind to pre-sequence HEAD even after an empty pick"
        );
        assert!(
            !test_repo.path.join("a.txt").exists(),
            "applied pick A must be removed on abort"
        );
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
    }

    #[tokio::test]
    async fn test_cherry_pick_range_continue_resumes_remaining() {
        let test_repo = TestRepo::with_initial_commit();
        let (_m, a, b, c) = setup_range(&test_repo);

        // Range [A, B, C]: A clean, B conflicts, C still pending.
        let result = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), b.to_string(), c.to_string()],
        )
        .await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));

        // Resolve B's conflict and stage it.
        std::fs::write(test_repo.path.join("shared.txt"), "resolved").unwrap();
        let repo = test_repo.repo();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("shared.txt")).unwrap();
        index.write().unwrap();

        // Continue must commit B AND resume the remaining pick C.
        let last = continue_cherry_pick(test_repo.path_str()).await.unwrap();
        assert_eq!(last.summary, "C adds c.txt", "the last resumed pick is C");

        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert!(test_repo.path.join("a.txt").exists());
        assert!(test_repo.path.join("c.txt").exists());
        assert_eq!(
            std::fs::read_to_string(test_repo.path.join("shared.txt")).unwrap(),
            "resolved"
        );
        // Sequencer sidecar files must be gone.
        let git_dir = test_repo.repo().path().to_path_buf();
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE).exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE_HEAD).exists());
    }

    // ---- Empty/conflicted picks are skippable, and a stop keeps the remainder ----

    /// main with [A, D, E] on feature and D already applied to main, so a range
    /// of [A, D, E] stops on D with an "empty" error. Returns (pre_seq, a, d, e).
    async fn setup_empty_mid_range(
        test_repo: &TestRepo,
    ) -> (git2::Oid, git2::Oid, git2::Oid, git2::Oid) {
        test_repo.create_commit("Base", &[("shared.txt", "base")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let a = test_repo.create_commit("A adds a.txt", &[("a.txt", "a")]);
        let d = test_repo.create_commit("D adds d.txt", &[("d.txt", "d")]);
        let e = test_repo.create_commit("E adds e.txt", &[("e.txt", "e")]);

        // Pre-apply D onto main so the mid-range pick of D becomes empty.
        test_repo.checkout_branch("main");
        cherry_pick(test_repo.path_str(), d.to_string(), None, None)
            .await
            .unwrap();
        (test_repo.head_oid(), a, d, e)
    }

    #[tokio::test]
    async fn test_cherry_pick_range_empty_mid_pick_queues_remaining() {
        // An already-applied mid-range pick stops the sequence. git keeps the
        // REST of the range queued so `--skip` can resume it; signalling the
        // empty stop through Err used to return before the sequencer state was
        // written, silently dropping every commit after it.
        let test_repo = TestRepo::with_initial_commit();
        let (_pre_seq, a, d, e) = setup_empty_mid_range(&test_repo).await;

        let result = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), d.to_string(), e.to_string()],
        )
        .await;
        assert!(
            result
                .unwrap_err()
                .to_string()
                .to_lowercase()
                .contains("empty"),
            "the mid-range stop must report the pick as empty"
        );

        let seq_path = test_repo.repo().path().join(CHERRY_PICK_SEQUENCE);
        assert!(
            seq_path.exists(),
            "the commits after the empty pick must stay queued"
        );
        assert_eq!(
            std::fs::read_to_string(&seq_path).unwrap().trim(),
            e.to_string(),
            "only E is still pending — D itself must not be re-queued"
        );
    }

    #[tokio::test]
    async fn test_skip_cherry_pick_resumes_after_empty_stop() {
        let test_repo = TestRepo::with_initial_commit();
        let (pre_seq, a, d, e) = setup_empty_mid_range(&test_repo).await;

        let _ = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), d.to_string(), e.to_string()],
        )
        .await;

        // Skip drops the already-applied D and resumes with E, keeping A.
        let last = skip_cherry_pick(test_repo.path_str())
            .await
            .expect("skip must succeed")
            .expect("the resumed sequence applied E");
        assert_eq!(last.summary, "E adds e.txt");

        assert!(test_repo.path.join("a.txt").exists(), "A stays applied");
        assert!(test_repo.path.join("e.txt").exists(), "E was resumed");
        assert_ne!(
            test_repo.head_oid(),
            pre_seq,
            "skip must not rewind already-applied picks"
        );
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);

        let git_dir = test_repo.repo().path().to_path_buf();
        assert!(!git_dir.join("CHERRY_PICK_HEAD").exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE).exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE_HEAD).exists());
    }

    #[tokio::test]
    async fn test_skip_cherry_pick_drops_conflicted_pick_and_resumes() {
        let test_repo = TestRepo::with_initial_commit();
        let (m, a, b, c) = setup_range(&test_repo);

        let result = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), b.to_string(), c.to_string()],
        )
        .await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));

        // Skip abandons the conflicted B and applies the pending C.
        let last = skip_cherry_pick(test_repo.path_str())
            .await
            .expect("skip must succeed")
            .expect("the resumed sequence applied C");
        assert_eq!(last.summary, "C adds c.txt");

        assert!(test_repo.path.join("a.txt").exists(), "A stays applied");
        assert!(test_repo.path.join("c.txt").exists(), "C was resumed");
        let shared = std::fs::read_to_string(test_repo.path.join("shared.txt")).unwrap();
        assert_eq!(shared, "main", "the skipped pick's changes are dropped");
        assert!(!shared.contains("<<<<<<<"), "no conflict markers survive");
        assert!(!test_repo.repo().index().unwrap().has_conflicts());
        assert_ne!(test_repo.head_oid(), m, "skip is not an abort — A survives");
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);

        let git_dir = test_repo.repo().path().to_path_buf();
        assert!(!git_dir.join("CHERRY_PICK_HEAD").exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE).exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE_HEAD).exists());
    }

    #[tokio::test]
    async fn test_skip_cherry_pick_single_pick_returns_none() {
        // A lone cherry-pick that stopped as empty has no queued remainder, so
        // the skip simply ends the operation.
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Base", &[("f.txt", "x")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Change to y", &[("f.txt", "y")]);
        test_repo.checkout_branch("main");
        test_repo.create_commit("Same change to y", &[("f.txt", "y")]);
        let head_before = test_repo.head_oid();

        let result = cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None).await;
        assert!(result.is_err());

        let last = skip_cherry_pick(test_repo.path_str()).await.unwrap();
        assert!(last.is_none(), "nothing was left to apply");
        assert_eq!(test_repo.head_oid(), head_before, "no commit is created");
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert!(!test_repo.repo().path().join("CHERRY_PICK_HEAD").exists());
    }

    #[tokio::test]
    async fn test_skip_cherry_pick_with_nothing_in_progress_errors() {
        let test_repo = TestRepo::with_initial_commit();
        let head_before = test_repo.head_oid();
        test_repo.create_file("dirty.txt", "uncommitted");

        let err = skip_cherry_pick(test_repo.path_str())
            .await
            .expect_err("skipping with no cherry-pick in progress must fail");
        assert!(
            err.to_string()
                .contains("no cherry-pick in progress to skip"),
            "unexpected error: {}",
            err
        );

        // Refusing must leave the repository entirely untouched.
        assert_eq!(test_repo.head_oid(), head_before);
        assert_eq!(
            std::fs::read_to_string(test_repo.path.join("dirty.txt")).unwrap(),
            "uncommitted"
        );
    }

    #[tokio::test]
    async fn test_skip_cherry_pick_reports_an_unreadable_sequence_file() {
        // An unreadable CHERRY_PICK_SEQUENCE is not the same as an absent one:
        // it still names commits the user queued. Reporting success and
        // dropping them would end the range silently, with no error and no
        // in-progress state left to tell the user anything went wrong.
        let test_repo = TestRepo::with_initial_commit();
        let (_m, a, b, c) = setup_range(&test_repo);

        let result = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), b.to_string(), c.to_string()],
        )
        .await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));

        // C is still queued; corrupt the file so read_to_string fails with
        // something other than NotFound (invalid UTF-8 -> InvalidData).
        let seq_path = test_repo.repo().path().join(CHERRY_PICK_SEQUENCE);
        assert_eq!(
            std::fs::read_to_string(&seq_path).unwrap().trim(),
            c.to_string()
        );
        std::fs::write(&seq_path, [0xff, 0xfe, 0xfd]).unwrap();

        let err = skip_cherry_pick(test_repo.path_str())
            .await
            .expect_err("an unreadable sequence must not report success");
        assert!(
            err.to_string()
                .contains("Could not read the queued cherry-pick sequence"),
            "unexpected error: {}",
            err
        );

        // The queued C was never applied, and nothing pretended it was.
        assert!(!test_repo.path.join("c.txt").exists());

        // No cherry-pick is left in progress, so the sidecars must be gone —
        // a stale CHERRY_PICK_SEQUENCE_HEAD would let a later, unrelated
        // abort rewind past commits it never touched.
        let git_dir = test_repo.repo().path().to_path_buf();
        assert!(!git_dir.join("CHERRY_PICK_HEAD").exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE).exists());
        assert!(!git_dir.join(CHERRY_PICK_SEQUENCE_HEAD).exists());
    }

    #[tokio::test]
    async fn test_skip_cherry_pick_preserves_unrelated_dirty_file() {
        // Skip restores only the paths the stopped pick touched (reset --merge
        // semantics). A blanket force checkout here would destroy unrelated
        // uncommitted work.
        let test_repo = TestRepo::with_initial_commit();
        let (_m, a, b, c) = setup_range(&test_repo);

        let _ = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), b.to_string(), c.to_string()],
        )
        .await;

        // README.md is tracked and unrelated to any pick in the range.
        std::fs::write(test_repo.path.join("README.md"), "local edit").unwrap();

        skip_cherry_pick(test_repo.path_str()).await.unwrap();

        assert_eq!(
            std::fs::read_to_string(test_repo.path.join("README.md")).unwrap(),
            "local edit",
            "skip must not discard unrelated uncommitted work"
        );
    }

    #[tokio::test]
    async fn test_continue_cherry_pick_empty_mid_sequence_queues_remaining() {
        // Resuming a range can itself hit an already-applied pick. The stop must
        // strip that commit from the sequence file, otherwise the next
        // continue/skip re-attempts it and loops forever.
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Base", &[("shared.txt", "base")]);
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let a = test_repo.create_commit("A adds a.txt", &[("a.txt", "a")]);
        let b = test_repo.create_commit("B edits shared", &[("shared.txt", "feature")]);
        let d = test_repo.create_commit("D adds d.txt", &[("d.txt", "d")]);
        let e = test_repo.create_commit("E adds e.txt", &[("e.txt", "e")]);

        test_repo.checkout_branch("main");
        test_repo.create_commit("Main edits shared", &[("shared.txt", "main")]);
        // Pre-apply D so the resumed sequence stops on it as empty.
        cherry_pick(test_repo.path_str(), d.to_string(), None, None)
            .await
            .unwrap();

        // Range [A, B, D, E]: A applies, B conflicts.
        let result = cherry_pick_range(
            test_repo.path_str(),
            vec![a.to_string(), b.to_string(), d.to_string(), e.to_string()],
        )
        .await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));

        // Resolve B and stage it.
        std::fs::write(test_repo.path.join("shared.txt"), "resolved").unwrap();
        let repo = test_repo.repo();
        let mut index = repo.index().unwrap();
        index.add_path(std::path::Path::new("shared.txt")).unwrap();
        index.write().unwrap();

        let err = continue_cherry_pick(test_repo.path_str())
            .await
            .expect_err("the resumed sequence stops on the already-applied D");
        assert!(
            err.to_string().to_lowercase().contains("empty"),
            "unexpected error: {}",
            err
        );

        let seq_path = test_repo.repo().path().join(CHERRY_PICK_SEQUENCE);
        assert!(seq_path.exists(), "E must stay queued behind the stop");
        assert_eq!(
            std::fs::read_to_string(&seq_path).unwrap().trim(),
            e.to_string(),
            "D must be dropped from the sequence so a skip does not re-hit it"
        );
    }

    #[tokio::test]
    async fn test_skip_revert_after_empty_revert() {
        let test_repo = TestRepo::with_initial_commit();
        test_repo.create_commit("Setup", &[("f.txt", "x")]);
        let add_oid = test_repo.create_commit("A: x->y", &[("f.txt", "y")]);
        test_repo.create_commit("B: y->x", &[("f.txt", "x")]);
        let head_before = test_repo.head_oid();

        let result = revert(test_repo.path_str(), add_oid.to_string(), None).await;
        assert!(result.is_err(), "the revert is empty and must stop");

        skip_revert(test_repo.path_str())
            .await
            .expect("skip must end the stopped revert");
        assert_eq!(test_repo.head_oid(), head_before, "no commit is created");
        assert_eq!(test_repo.repo().state(), git2::RepositoryState::Clean);
        assert!(!test_repo.repo().path().join("REVERT_HEAD").exists());
    }

    #[tokio::test]
    async fn test_skip_revert_with_nothing_in_progress_errors() {
        let test_repo = TestRepo::with_initial_commit();
        let head_before = test_repo.head_oid();

        let err = skip_revert(test_repo.path_str())
            .await
            .expect_err("skipping with no revert in progress must fail");
        assert!(
            err.to_string().contains("no revert in progress to skip"),
            "unexpected error: {}",
            err
        );
        assert_eq!(test_repo.head_oid(), head_before);
    }

    // ---- Finding 45: state files resolved via repo.path() for linked worktrees ----

    #[tokio::test]
    async fn test_continue_cherry_pick_in_linked_worktree() {
        let test_repo = TestRepo::with_initial_commit();

        // Build a conflict scenario on main.
        test_repo.create_commit("Add", &[("conflict.txt", "base")]);
        let repo = test_repo.repo();
        let head_commit = repo.head().unwrap().peel_to_commit().unwrap();
        let parent = head_commit.parent(0).unwrap();
        repo.branch("feature", &parent, false).unwrap();
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Feature", &[("conflict.txt", "feature")]);
        test_repo.checkout_branch("main");
        test_repo.create_commit("Main", &[("conflict.txt", "main")]);

        // Create a linked worktree (checked out on a new branch "wt").
        let wt_path = test_repo
            .path
            .parent()
            .unwrap()
            .join(format!("wt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&wt_path);
        {
            let git_repo = test_repo.repo();
            git_repo.worktree("wt", &wt_path, None).unwrap();
        }
        let wt_path_str = wt_path.to_string_lossy().to_string();

        // Cherry-pick in the worktree conflicts.
        let result = cherry_pick(wt_path_str.clone(), feature_oid.to_string(), None, None).await;
        assert!(matches!(result, Err(GitnadoError::CherryPickConflict)));

        // Resolve the conflict inside the worktree and stage it.
        std::fs::write(wt_path.join("conflict.txt"), "resolved in wt").unwrap();
        {
            let wt_repo = git2::Repository::open(&wt_path).unwrap();
            let mut index = wt_repo.index().unwrap();
            index
                .add_path(std::path::Path::new("conflict.txt"))
                .unwrap();
            index.write().unwrap();
        }

        // Continue must find CHERRY_PICK_HEAD via repo.path() (the per-worktree
        // gitdir) rather than <wt>/.git/CHERRY_PICK_HEAD, which does not exist.
        let cont = continue_cherry_pick(wt_path_str.clone()).await;
        assert!(
            cont.is_ok(),
            "continue must succeed in a linked worktree, got: {:?}",
            cont.err()
        );

        let _ = std::fs::remove_dir_all(&wt_path);
    }

    // ---- Finding 46: post-commit hook runs for cherry-pick / revert ----

    #[cfg(unix)]
    #[tokio::test]
    async fn test_cherry_pick_runs_post_commit_hook() {
        let test_repo = TestRepo::with_initial_commit();

        let marker = test_repo.path.join("post-commit-ran");
        test_repo.install_hook(
            "post-commit",
            &format!("#!/bin/sh\ntouch \"{}\"\n", marker.display()),
        );

        // A clean cherry-pick.
        test_repo.create_branch("feature");
        test_repo.checkout_branch("feature");
        let feature_oid = test_repo.create_commit("Feature", &[("feature.txt", "content")]);
        test_repo.checkout_branch("main");

        cherry_pick(test_repo.path_str(), feature_oid.to_string(), None, None)
            .await
            .unwrap();

        assert!(
            marker.exists(),
            "post-commit hook must run for a cherry-pick commit"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_revert_runs_post_commit_hook() {
        let test_repo = TestRepo::with_initial_commit();

        let marker = test_repo.path.join("post-commit-ran");
        test_repo.install_hook(
            "post-commit",
            &format!("#!/bin/sh\ntouch \"{}\"\n", marker.display()),
        );

        let commit = test_repo.create_commit("Add file", &[("f.txt", "content")]);
        revert(test_repo.path_str(), commit.to_string(), None)
            .await
            .unwrap();

        assert!(
            marker.exists(),
            "post-commit hook must run for a revert commit"
        );
    }
}
