#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() == Some(std::ffi::OsStr::new("--internal-update-refs-editor")) {
        let (Some(repo), Some(plan), Some(todo), None) =
            (args.next(), args.next(), args.next(), args.next())
        else {
            std::process::exit(2);
        };
        if let Err(error) = gitnado_lib::commands::merge::run_update_refs_editor(
            std::path::Path::new(&repo),
            std::path::Path::new(&plan),
            std::path::Path::new(&todo),
        ) {
            eprintln!("{error}");
            std::process::exit(1);
        }
        return;
    }

    // `gitnado --mcp-stdio`: run as an MCP stdio bridge to the running app's
    // MCP server instead of opening a window (for MCP clients that only
    // speak stdio).
    if std::env::args().skip(1).any(|a| a == "--mcp-stdio") {
        std::process::exit(gitnado_lib::run_mcp_stdio_bridge());
    }
    gitnado_lib::run()
}
