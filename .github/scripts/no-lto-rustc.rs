// Cargo RUSTC_WORKSPACE_WRAPPER for unsigned package builds: links our own
// binary without LTO. Turning LTO off in the profile instead would change the
// hash of every dependency, and releases could not reuse main's Rust cache.
use std::{env, process::{exit, Command}};

fn main() {
    let mut args = env::args_os().skip(1);
    let rustc = args.next().expect("cargo passes the rustc path first");
    let mut args: Vec<_> = args.collect();
    if args.iter().any(|arg| arg == "lto") {
        args.push("-Clto=off".into());
    }
    let status = Command::new(rustc).args(args).status().expect("failed to run rustc");
    exit(status.code().unwrap_or(1));
}
