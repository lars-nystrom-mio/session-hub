// Each file of tests has a copy of this, and needs only some of it.
#![allow(dead_code)]
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

pub const STAND_IN: &str = env!("CARGO_BIN_EXE_claude-stand-in");

/// How long to wait for something that is sure to come. Only a test that fails waits this long. On a busy PC the hub has
/// been quiet for 27 seconds while git made a worktree.
pub const LONG: Duration = Duration::from_secs(60);

/// A folder of its own for each test, with a space and Swedish letters in its name.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        let p = std::env::temp_dir().join(format!("hub test åäö {}", Uuid::new_v4()));
        std::fs::create_dir_all(&p).unwrap();
        Folder(p)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub const SBX: &str = env!("CARGO_BIN_EXE_sbx-stand-in");

/// A sandbox of the stand-in's, as if the person had made it. See `stand-in-sbx/main.rs` for what is in the folder.
pub struct Made {
    pub name: String,
    pub folder: PathBuf,
}

impl Made {
    pub fn new() -> Self {
        let name = Uuid::new_v4().to_string();
        let folder = std::env::temp_dir().join("sbx-stand-in").join(&name);
        std::fs::create_dir_all(&folder).unwrap();
        Made { name, folder }
    }

    /// As if it was made with a clone of this checkout of the person's. There is none until the test makes it, in the
    /// folder `clone`.
    pub fn has_clone_of(&self, repo: &Path) {
        self.mounts(&[&format!("{}:/run/sandbox/source:ro", repo.display())]);
    }

    /// What sbx says is mounted there.
    pub fn mounts(&self, all: &[&str]) {
        std::fs::write(self.folder.join("mounts"), all.join("\n")).unwrap();
    }

    /// What goes wrong there.
    pub fn does(&self, word: &str) {
        std::fs::write(self.folder.join("does"), word).unwrap();
    }

    /// What it is signed in with: what sbx says, and what Claude Code there says. See the stand-in.
    pub fn signed_in(&self, auth_mode: &str, inside: &str) {
        std::fs::write(self.folder.join("auth-mode"), auth_mode).unwrap();
        std::fs::write(self.folder.join("sign-in"), inside).unwrap();
    }

    pub fn stop(&self) {
        std::fs::write(self.folder.join("stopped"), "").unwrap();
    }

    pub fn has_stopped(&self) -> bool {
        self.folder.join("stopped").exists()
    }

    /// What was done there, in order.
    pub fn calls(&self) -> Vec<String> {
        let calls = std::fs::read_to_string(self.folder.join("calls")).unwrap_or_default();
        calls.lines().map(String::from).collect()
    }

    /// Whether Claude Code is, for this conversation.
    pub fn is_running(&self, conversation: &str) -> bool {
        self.folder.join("locks").join(conversation).exists()
    }

    pub fn transcript(&self, conversation: impl ToString) -> Option<PathBuf> {
        let projects = self.folder.join("claude").join("projects");
        hub_core::claude::transcript_in(&projects, &conversation.to_string())
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}
