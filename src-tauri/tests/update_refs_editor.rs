use std::process::Command;

#[test]
fn internal_editor_validates_arguments_and_preserves_updates() {
    let directory = tempfile::tempdir().unwrap();
    let repo = git2::Repository::init(directory.path().join("repo")).unwrap();
    let signature = git2::Signature::now("Test", "test@example.invalid").unwrap();
    let tree_id = repo.index().unwrap().write_tree().unwrap();
    let tree = repo.find_tree(tree_id).unwrap();
    let commit = repo
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .unwrap();
    let plan = directory.path().join("plan");
    let todo = directory.path().join("todo");
    std::fs::write(&plan, format!("pick {commit} initial\n")).unwrap();
    std::fs::write(
        &todo,
        format!("pick {commit} initial\nupdate-ref refs/heads/dependent\n"),
    )
    .unwrap();
    let executable = env!("CARGO_BIN_EXE_gitnado");
    assert_eq!(
        Command::new(executable)
            .arg("--mcp-stdio")
            .env_remove("GITNADO_MCP_TOKEN")
            .status()
            .unwrap()
            .code(),
        Some(2)
    );
    assert_eq!(
        Command::new(executable)
            .arg("--internal-update-refs-editor")
            .status()
            .unwrap()
            .code(),
        Some(2)
    );
    assert_eq!(
        Command::new(executable)
            .arg("--internal-update-refs-editor")
            .arg(directory.path().join("missing"))
            .arg(&plan)
            .arg(&todo)
            .status()
            .unwrap()
            .code(),
        Some(1)
    );
    assert!(Command::new(executable)
        .arg("--internal-update-refs-editor")
        .arg(repo.workdir().unwrap())
        .arg(&plan)
        .arg(&todo)
        .status()
        .unwrap()
        .success());
    assert_eq!(
        std::fs::read_to_string(todo).unwrap(),
        format!("pick {commit} initial\nupdate-ref refs/heads/dependent\n")
    );
}
