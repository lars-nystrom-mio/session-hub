//! A crate of its own, so that a new commit doesn't have the window's layout compiled again.
use std::path::Path;
use std::process::Command;

fn main() {
    // An edit anywhere in the program may be a change that isn't committed.
    for part in PARTS {
        println!("cargo:rerun-if-changed=../../{part}");
    }
    println!("cargo:rustc-env=SESSION_HUB_VERSION={}", version());
}

const PARTS: [&str; 3] = ["crates", "Cargo.toml", "Cargo.lock"];

/// `c3f822c 1798683259`, the commit and when it was made, and ` changed` if there is more than that in the build.
/// Without git, or outside a clone, it is only the program's number.
fn version() -> String {
    let number = env!("CARGO_PKG_VERSION").to_string();
    // It is empty at the top of a clone, and not when the source was unpacked inside something else.
    if git(&["rev-parse", "--show-prefix"]).as_deref() != Some("") {
        return number;
    }
    // Both change with a commit, a pull or another branch. In a worktree they are somewhere else.
    for file in ["HEAD", "logs/HEAD"] {
        let path = git(&["rev-parse", "--git-path", file]).map(|p| Path::new(TOP).join(p));
        // Cargo would build each time if it waited for a file that isn't there.
        if let Some(path) = path.filter(|p| p.exists()) {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    let Some(commit) = git(&["log", "-1", "--format=%h %ct"]) else {
        return number;
    };
    let mut status = vec!["status", "--porcelain", "--"];
    status.extend(PARTS);
    match git(&status).as_deref() {
        Some("") => commit,
        _ => commit + " changed",
    }
}

const TOP: &str = "../..";

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        // Looking must not write to the clone.
        .arg("--no-optional-locks")
        .args(["-C", TOP])
        .args(args)
        .output()
        .ok()?;
    let said = String::from_utf8(out.stdout).ok()?;
    out.status.success().then(|| said.trim().to_string())
}
