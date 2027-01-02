//! What a role is told, without what differs between its sessions: the folders, the notes, and the parts that only some
//! of them get. So a version of it stands for the text alone, and a conversation can keep the one it began with.
use hub_core::session::{Role, Session};
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

/// Where the folders go in `own`, one per line.
pub const FOLDERS: &str = "{folders}";

/// Kept in files, and the version is made from what is in them. So a new part has to be left out when it is empty, like
/// the others here, or every text gets a new version without having changed.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Wording {
    pub own: String,
    /// For a session with a worktree that the hub made.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub worktree: String,
    /// For one in a sandbox.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub sandbox: String,
    /// What comes before the notes.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// For one that has been started afresh.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub afresh: String,
}

impl Wording {
    pub fn for_session(&self, session: &Session, own_worktree: bool) -> String {
        let folders = std::iter::once(&session.folder).chain(&session.repos);
        let folders = folders.map(|f| f.display().to_string());
        let notes = hub_core::notes::as_text(&session.notes);
        let afresh = session.role == Role::Orchestrator && !session.earlier.is_empty();
        let mut text = self.fill(folders, own_worktree, &notes, afresh);
        if session.runs_in.is_sandbox() && !self.sandbox.is_empty() {
            text += &format!("\n\n{}", self.sandbox);
        }
        text
    }

    pub fn fill(
        &self,
        folders: impl Iterator<Item = String>,
        own_worktree: bool,
        notes: &str,
        afresh: bool,
    ) -> String {
        let folders: String = folders.map(|f| format!("- {f}\n")).collect();
        let mut text = self.own.replacen(FOLDERS, &folders, 1);
        if own_worktree && !self.worktree.is_empty() {
            text += &format!("\n\n{}", self.worktree);
        }
        if !self.notes.is_empty() {
            text += &format!("\n\n{}\n\n{notes}", self.notes);
        }
        if afresh && !self.afresh.is_empty() {
            text += &format!("\n\n{}", self.afresh);
        }
        text
    }
}

/// The same for the same content, whatever the hub was built with.
pub fn version_of(what: &impl Serialize) -> String {
    let bytes = serde_json::to_vec(what).unwrap_or_default();
    // FNV-1a. The standard library's own may change with the compiler.
    let hash = bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h: u64, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{:08x}", (hash >> 32) ^ (hash & 0xffff_ffff))
}

/// A file for each version that has been used, so that it can be given again and looked up.
pub struct Versions(PathBuf);

impl Versions {
    pub fn new(data: &Path) -> Self {
        Versions(data.join("instructions"))
    }

    fn file(&self, version: &str) -> PathBuf {
        self.0.join(format!("{version}.json"))
    }

    /// Gives its version.
    pub fn keep(&self, what: &impl Serialize) -> io::Result<String> {
        let version = version_of(what);
        let file = self.file(&version);
        if !file.exists() {
            std::fs::create_dir_all(&self.0)?;
            crate::store::replace(&file, what)?;
        }
        Ok(version)
    }

    pub fn wording(&self, version: &str) -> Option<Wording> {
        let file = std::fs::read(self.file(version)).ok()?;
        serde_json::from_slice(&file).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_of_the_content() {
        // Written down, since records and files have it.
        assert_eq!(version_of(&"a"), "03e05afd");
        assert_ne!(version_of(&"a"), version_of(&"b"));
    }

    #[test]
    fn what_differs_between_sessions_is_filled_in() {
        let w = Wording {
            own: "In:\n{folders}End".into(),
            notes: "Notes:".into(),
            afresh: "Afresh".into(),
            ..Wording::default()
        };
        let folders = || ["a", "b"].map(String::from).into_iter();
        // A note that looks like a place to fill in stays as it is.
        let text = w.fill(folders(), true, "{folders}", true);
        assert_eq!(text, "In:\n- a\n- b\nEnd\n\nNotes:\n\n{folders}\n\nAfresh");
    }

    #[test]
    fn an_old_version_can_be_read() {
        let data = std::env::temp_dir().join(format!("wording-{}", uuid::Uuid::new_v4()));
        let all = Versions::new(&data);
        let w = Wording {
            own: "x".into(),
            ..Wording::default()
        };
        let version = all.keep(&w).unwrap();
        assert_eq!(all.keep(&w).unwrap(), version);
        assert_eq!(all.wording(&version), Some(w));
        assert_eq!(all.wording(""), None);
        std::fs::write(all.file(&version), "{").unwrap();
        assert_eq!(all.wording(&version), None);
        std::fs::remove_dir_all(data).unwrap();
    }
}
