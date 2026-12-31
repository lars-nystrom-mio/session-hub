//! What the person has chosen for messages to Slack, and how that goes.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    #[default]
    Off,
    /// Only that something needs the person. No names and nothing of what it is.
    Notify,
    /// What it is too, with buttons to answer.
    Answer,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Slack {
    pub how: How,
    /// The person's member ID. Messages go to them, and nobody else's answers count.
    pub user: String,
}

/// The app's keys to Slack, on their way to the hub. Nothing sends them back, and nothing may print them.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Keys {
    /// `xoxb-`, to write messages with. `None` keeps the one there is, and an empty one removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot: Option<String>,
    /// `xapp-`, to hear what is pressed. The same as above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
}

impl std::fmt::Debug for Keys {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Keys")
    }
}

/// What the window shows about it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Going {
    /// Which keys the hub has.
    pub bot: bool,
    pub app: bool,
    /// How it goes, in words for the person. Empty when it is off.
    pub text: String,
    pub bad: bool,
}

/// Opens the form for a new Slack app with all it needs filled in: to write to the person, and to hear buttons without
/// an address on the internet.
pub const NEW_APP: &str = "https://api.slack.com/apps?new_app=1&manifest_json=%7B%22display_information%22%3A%7B%22name%22%3A%22Session%20hub%22%7D%2C%22features%22%3A%7B%22app_home%22%3A%7B%22messages_tab_enabled%22%3Atrue%2C%22messages_tab_read_only_enabled%22%3Atrue%7D%2C%22bot_user%22%3A%7B%22display_name%22%3A%22Session%20hub%22%7D%7D%2C%22oauth_config%22%3A%7B%22scopes%22%3A%7B%22bot%22%3A%5B%22chat%3Awrite%22%5D%7D%7D%2C%22settings%22%3A%7B%22interactivity%22%3A%7B%22is_enabled%22%3Atrue%7D%2C%22socket_mode_enabled%22%3Atrue%7D%7D";
