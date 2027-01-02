use std::path::PathBuf;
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
