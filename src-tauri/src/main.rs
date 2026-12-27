#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(not(test))]
use gitnado_lib::run as run_gui;
#[cfg(test)]
use tests::run_gui;

fn main() {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    #[cfg(test)]
    let arguments = tests::replace_args(arguments);
    let mut args = arguments.iter();
    if args.next().map(|arg| arg.as_os_str())
        == Some(std::ffi::OsStr::new("--internal-update-refs-editor"))
    {
        let (Some(repo), Some(plan), Some(todo), None) =
            (args.next(), args.next(), args.next(), args.next())
        else {
            std::process::exit(2);
        };
        if let Err(error) = gitnado_lib::commands::merge::run_update_refs_editor(
            std::path::Path::new(repo),
            std::path::Path::new(plan),
            std::path::Path::new(todo),
        ) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    // `gitnado --mcp-stdio`: run as an MCP stdio bridge to the running app's
    // MCP server instead of opening a window (for MCP clients that only
    // speak stdio).
    if arguments.iter().any(|a| a == "--mcp-stdio") {
        std::process::exit(gitnado_lib::run_mcp_stdio_bridge());
    }
    run_gui()
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::ffi::OsString;
    use std::process::Command;

    thread_local! {
        static ARGUMENTS: RefCell<Option<Vec<OsString>>> = const { RefCell::new(None) };
        static GUI_STARTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    pub(super) fn replace_args(actual: Vec<OsString>) -> Vec<OsString> {
        ARGUMENTS
            .with(|args| args.borrow_mut().take())
            .unwrap_or(actual)
    }

    pub(super) fn run_gui() {
        GUI_STARTED.with(|started| started.set(true));
    }

    #[test]
    fn entrypoint_child() {
        let Ok(serialized) = std::env::var("GITNADO_TEST_ENTRY_ARGS") else {
            return;
        };
        let arguments: Vec<String> = serde_json::from_str(&serialized).unwrap();
        let expects_gui = arguments == ["other"];
        ARGUMENTS.with(|args| {
            *args.borrow_mut() = Some(arguments.into_iter().map(OsString::from).collect())
        });
        super::main();
        GUI_STARTED.with(|started| assert_eq!(started.get(), expects_gui));
    }

    #[test]
    fn entrypoint_dispatches_internal_editor_and_mcp() {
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
        let expected = format!("pick {commit} initial\nupdate-ref refs/heads/dependent\n");
        std::fs::write(&todo, &expected).unwrap();
        let editor = "--internal-update-refs-editor";
        let repo_path = repo.workdir().unwrap().to_str().unwrap();
        let plan_path = plan.to_str().unwrap();
        let todo_path = todo.to_str().unwrap();
        let missing = directory.path().join("missing");
        let cases = [
            (vec![editor], 2),
            (vec![editor, repo_path, plan_path, todo_path, "extra"], 2),
            (
                vec![editor, missing.to_str().unwrap(), plan_path, todo_path],
                1,
            ),
            (vec![editor, repo_path, plan_path, todo_path], 0),
            (vec!["--mcp-stdio"], 2),
            (vec!["other"], 0),
        ];
        for (arguments, expected_code) in cases {
            let status = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "tests::entrypoint_child", "--nocapture"])
                .env(
                    "GITNADO_TEST_ENTRY_ARGS",
                    serde_json::to_string(&arguments).unwrap(),
                )
                .env_remove("GITNADO_MCP_TOKEN")
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(expected_code), "{arguments:?}");
        }
        assert_eq!(std::fs::read_to_string(todo).unwrap(), expected);
    }
}
