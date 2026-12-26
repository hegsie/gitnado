use super::*;
use crate::test_utils::TestRepo;
use serde_json::json;

#[tokio::test]
#[ignore = "requires the Gitnado history from issue #723"]
async fn gitnado_history_oracle() {
    let repo = Repository::discover(env!("CARGO_MANIFEST_DIR")).unwrap();
    let path = repo.workdir().unwrap().to_str().unwrap().to_owned();
    let resolve = |name: &str| repo.revparse_single(name).unwrap().id().to_string();
    let copies = ["5272724", "fab9281", "75d2b6c"].map(resolve);
    let rows = get_history_insights(path.clone(), copies.to_vec(), true)
        .await
        .unwrap();
    assert_eq!(rows.len(), 3);
    for (row, oid) in rows.iter().zip(copies) {
        assert_eq!(row.oid, oid);
        assert_eq!(row.paths, ["src-tauri/.cargo/audit.toml"]);
        assert_eq!(
            row.patch_id.as_deref(),
            Some("0d7bb38199f27dbfd7ef58b4241f8d9afd03dcc1")
        );
    }
    for (parent, count) in [("34d0eb1^1", 26), ("34d0eb1^2", 141)] {
        let files = crate::commands::diff::comparison::get_commit_files(
            path.clone(),
            resolve("34d0eb1"),
            Some(resolve(parent)),
        )
        .await
        .unwrap();
        assert_eq!(files.len(), count);
    }
}

#[tokio::test]
async fn returns_first_parent_paths_and_both_sides_of_moves() {
    let fixture = TestRepo::with_initial_commit();
    let root = fixture.head_oid();
    let repo = fixture.repo();
    let mut index = repo.index().unwrap();
    index.remove_path("README.md".as_ref()).unwrap();
    index.write().unwrap();
    let moved = fixture.create_commit("Move", &[("docs/README.md", "# Test Repo")]);
    let other = fixture.create_commit("Edit", &[("src/README.md", "source")]);
    let first = repo.find_commit(moved).unwrap();
    let second = repo.find_commit(other).unwrap();
    let sig = repo.signature().unwrap();
    let merge = repo
        .commit(
            None,
            &sig,
            &sig,
            "Merge",
            &second.tree().unwrap(),
            &[&first, &second],
        )
        .unwrap();
    let ids = [root, moved, merge].map(|id| id.to_string());
    let rows = get_history_insights(fixture.path_str(), ids.to_vec(), false)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(rows).unwrap(),
        json!([
            {"oid": ids[0], "paths": ["README.md"], "truncated": false, "patchId": null},
            {"oid": ids[1], "paths": ["README.md", "docs/README.md"], "truncated": false, "patchId": null},
            {"oid": ids[2], "paths": ["src/README.md"], "truncated": false, "patchId": null}
        ])
    );
    let rows = get_history_insights(fixture.path_str(), ids.to_vec(), true)
        .await
        .unwrap();
    assert!(rows[0].patch_id.is_some());
    assert!(rows[2].patch_id.is_none());
}

#[tokio::test]
async fn matches_cherry_picks_by_stable_git_patch_id_not_identity() {
    let fixture = TestRepo::with_initial_commit();
    fixture.create_branch("topic");
    fixture.checkout_branch("topic");
    let original = fixture.create_commit("Greet", &[("sub/greeting.txt", "hello\n")]);
    fixture.checkout_branch("main");
    let different = fixture.create_commit("Unrelated", &[("other", "world\n")]);
    let copy = fixture.cherry_pick_onto_head(original);
    let rows = get_history_insights(
        fixture.path_str(),
        vec![
            original.to_string(),
            copy.to_string(),
            different.to_string(),
        ],
        true,
    )
    .await
    .unwrap();
    assert_ne!(rows[0].oid, rows[1].oid);
    // git show --format= <original> | git patch-id --stable
    assert_eq!(
        rows[0].patch_id.as_deref(),
        Some("1f1136d314ca149d782fdcce0f2516114125dea9")
    );
    assert_eq!(rows[0].patch_id, rows[1].patch_id);
    assert_ne!(rows[0].patch_id, rows[2].patch_id);
}

#[tokio::test]
async fn omits_unavailable_rows_including_shallow_boundaries() {
    let fixture = TestRepo::with_initial_commit();
    let root = fixture.head_oid();
    let boundary = fixture.create_commit("Boundary", &[("hidden", "content")]);
    let tip = fixture.create_commit("Visible", &[("visible", "ok")]);
    let repo = fixture.repo();
    std::fs::write(repo.path().join("shallow"), format!("{boundary}\n")).unwrap();
    let missing = Oid::from_str(&"1".repeat(40)).unwrap();
    let tree = repo.find_commit(root).unwrap().tree_id();
    let odb = repo.odb().unwrap();
    let incomplete = |tree: Oid, parent: Oid| {
        let raw = format!(
            "tree {tree}\nparent {parent}\nauthor A <a@b.c> 1 +0000\ncommitter A <a@b.c> 1 +0000\n\npartial\n"
        );
        odb.write(ObjectType::Commit, raw.as_bytes()).unwrap()
    };
    let missing_tree = incomplete(missing, root);
    let partial_tree = |entry: &[u8]| {
        let bytes = [entry, missing.as_bytes()].concat();
        incomplete(odb.write(ObjectType::Tree, &bytes).unwrap(), root)
    };
    let missing_blob = partial_tree(b"100644 missing.txt\0");
    let rows = get_history_insights(
        fixture.path_str(),
        vec![
            "HEAD".into(),
            "x".repeat(40),
            missing.to_string(),
            boundary.to_string(),
            incomplete(tree, missing).to_string(),
            missing_tree.to_string(),
            incomplete(tree, missing_tree).to_string(),
            partial_tree(b"40000 missing-dir\0").to_string(),
            partial_tree(b"100644 non-utf8-\xff\0").to_string(),
            tip.to_string(),
            missing_blob.to_string(),
        ],
        true,
    )
    .await
    .unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].oid, tip.to_string());
    assert_eq!(rows[0].paths, ["visible"]);
    // A missing blob prevents patch comparison but not a complete path list.
    assert_eq!(rows[1].oid, missing_blob.to_string());
    assert_eq!(rows[1].paths, ["README.md", "missing.txt"]);
    assert!(rows[1].patch_id.is_none());
}

#[tokio::test]
async fn enforces_batch_limit_and_propagates_repository_errors() {
    let fixture = TestRepo::with_initial_commit();
    let oid = fixture.head_oid().to_string();
    let ids = vec![oid.clone(); 100];
    assert_eq!(
        get_history_insights(fixture.path_str(), ids, false)
            .await
            .unwrap()
            .len(),
        100
    );
    assert!(matches!(
        get_history_insights(fixture.path_str(), vec![oid; 101], false).await,
        Err(GitnadoError::OperationFailed(_))
    ));
    assert!(
        get_history_insights(format!("{}/missing", fixture.path_str()), vec![], false)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn reports_only_real_truncation_and_skips_wide_patches() {
    let fixture = TestRepo::new();
    let repo = fixture.repo();
    let sig = repo.signature().unwrap();
    let blob = repo.blob(b"x\n").unwrap();
    let mut builder = repo.treebuilder(None).unwrap();
    let mut ids = vec![];
    for i in 1..=129 {
        builder
            .insert(format!("item-{i:03}"), blob, 0o100644)
            .unwrap();
        if matches!(i, 32 | 33 | 128 | 129) {
            let tree = repo.find_tree(builder.write().unwrap()).unwrap();
            ids.push(
                repo.commit(None, &sig, &sig, "Root", &tree, &[])
                    .unwrap()
                    .to_string(),
            );
        }
    }
    let rows = get_history_insights(fixture.path_str(), ids, true)
        .await
        .unwrap();
    assert!(rows[0].patch_id.is_some());
    assert!(rows[1].patch_id.is_none());
    assert!(!rows[2].truncated);
    assert_eq!(rows[2].paths.len(), 128);
    assert!(rows[3].truncated);
    assert_eq!(rows[3].paths, rows[2].paths);
    assert!(rows[3].patch_id.is_none());
}

#[tokio::test]
async fn keeps_paths_but_no_patch_for_empty_binary_large_or_gitlink_changes() {
    let fixture = TestRepo::with_initial_commit();
    let empty = fixture.create_commit("Empty", &[]);
    let binary = fixture.create_commit("Binary", &[("image.bin", "a\0b")]);
    let content = "x".repeat(MAX_PATCH_BYTES / 2 + 1);
    fixture.create_commit("Big", &[("big", &content)]);
    let large = fixture.create_commit("Modify", &[("big", &format!("{content}y"))]);
    let repo = fixture.repo();
    let mut builder = repo.treebuilder(None).unwrap();
    builder.insert("nested", large, 0o160000).unwrap();
    let tree = repo.find_tree(builder.write().unwrap()).unwrap();
    let sig = repo.signature().unwrap();
    let gitlink = repo.commit(None, &sig, &sig, "Link", &tree, &[]).unwrap();
    let ids = [empty, binary, large, gitlink].map(|id| id.to_string());
    let rows = get_history_insights(fixture.path_str(), ids.to_vec(), true)
        .await
        .unwrap();
    assert!(rows[0].paths.is_empty());
    assert_eq!(rows[1].paths, ["image.bin"]);
    assert_eq!(rows[2].paths, ["big"]);
    assert_eq!(rows[3].paths, ["nested"]);
    assert!(rows.iter().all(|row| row.patch_id.is_none()));
}
