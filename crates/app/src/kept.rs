//! What the window remembers until the next time it is opened.
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    /// The plan is shown beside the conversation.
    pub plan: bool,
}

impl Default for Kept {
    fn default() -> Self {
        Kept { plan: true }
    }
}

impl Kept {
    /// Nothing here is worth an error, so what can't be read is as if it wasn't there.
    pub fn read(file: &Path) -> Kept {
        let text = std::fs::read(file).unwrap_or_default();
        let v: Value = serde_json::from_slice(&text).unwrap_or_default();
        Kept {
            plan: v["plan"] != false,
        }
    }

    pub fn save(&self, file: &Path) {
        let _ = std::fs::write(file, json!({"plan":self.plan}).to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_hidden_stays_hidden() {
        let name = format!("session-hub-kept-{}", std::process::id());
        let file = std::env::temp_dir().join(name);
        assert!(Kept::read(&file).plan);
        Kept { plan: false }.save(&file);
        assert!(!Kept::read(&file).plan);
        std::fs::write(&file, "{").unwrap();
        assert!(Kept::read(&file).plan);
        std::fs::remove_file(&file).unwrap();
    }
}
