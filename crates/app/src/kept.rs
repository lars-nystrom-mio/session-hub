//! What the window remembers until the next time it is opened.
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Kept {
    /// The plan is shown beside the conversation.
    pub plan: bool,
    /// Messages that are written but not sent, by session.
    pub drafts: HashMap<String, String>,
    /// The names of the pictures that go along with them. Also those pasted elsewhere, so that they can be removed
    /// the next time.
    pub pictures: HashMap<String, Vec<String>>,
}

impl Default for Kept {
    fn default() -> Self {
        Kept {
            plan: true,
            drafts: HashMap::new(),
            pictures: HashMap::new(),
        }
    }
}

impl Kept {
    /// Nothing here is worth an error, so what can't be read is as if it wasn't there.
    pub fn read(file: &Path) -> Kept {
        let text = std::fs::read(file).unwrap_or_default();
        let v: Value = serde_json::from_slice(&text).unwrap_or_default();
        Kept {
            plan: v["plan"] != false,
            drafts: serde_json::from_value(v["drafts"].clone()).unwrap_or_default(),
            pictures: serde_json::from_value(v["pictures"].clone()).unwrap_or_default(),
        }
    }

    pub fn save(&self, file: &Path) {
        let all = json!({"plan":self.plan,"drafts":self.drafts,"pictures":self.pictures});
        let _ = std::fs::write(file, all.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_the_same_the_next_time() {
        let name = format!("session-hub-kept-{}", std::process::id());
        let file = std::env::temp_dir().join(name);
        assert_eq!(Kept::read(&file), Kept::default());
        let kept = Kept {
            plan: false,
            drafts: HashMap::from([("id".into(), "half a mess".into())]),
            pictures: HashMap::from([("id".into(), vec!["0a.png".into()])]),
        };
        kept.save(&file);
        assert_eq!(Kept::read(&file), kept);
        std::fs::write(&file, "{").unwrap();
        assert_eq!(Kept::read(&file), Kept::default());
        std::fs::remove_file(&file).unwrap();
    }
}
