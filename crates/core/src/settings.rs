//! What the person has chosen for the app as a whole. The hub keeps it.
use crate::session::{Role, Setup};
use crate::slack::Slack;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// How long a session may do nothing before its process is ended to free the memory.
    pub idle_minutes: u64,
    /// How many sessions that orchestrators have started may have a process at once, over all of them.
    pub sessions: usize,
    /// What the form for a new orchestrator begins with. Without it, that is what the last one was started with.
    pub for_new: Option<ForNew>,
    /// Whether the window tells on the desktop of what needs the person while it isn't in front.
    pub notify: bool,
    /// Whether the person hears in Slack of what needs them.
    pub slack: Slack,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ForNew {
    pub own: Setup,
    pub for_sessions: Setup,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            // A process holds about 250 MB on Windows, and starting it again takes a few seconds.
            idle_minutes: 10,
            sessions: 4,
            for_new: None,
            notify: true,
            slack: Slack::default(),
        }
    }
}

/// What a kind of session is told about its place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Told {
    pub role: Role,
    /// Markdown.
    pub text: String,
}
