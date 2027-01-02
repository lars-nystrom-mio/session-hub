//! What the window and the hub say to each other: one JSON object per line, over a local socket.
//!
//! The window's first line is the token from `hub.json`. The hub answers `Hello`, then sends every session whole, says
//! that it was `All`, and sends every change after that. Each request gets a reply with its number.
//!
//! The two may be of different versions for a while. Each leaves out what it doesn't understand, so something new must
//! not be needed by the other end.
use crate::notes::Note;
use crate::sandbox::{Asks, Where};
use crate::session::{Role, Setup, Update};
use crate::settings::Settings;
use crate::slack::Keys;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// How to reach the running hub. A program needs to read the person's own files to know it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Address {
    pub port: u16,
    pub token: String,
}

/// The file with the `Address`, in the hub's own folder.
pub const ADDRESS_FILE: &str = "hub.json";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NewSession {
    pub name: String,
    pub role: Role,
    pub parent: Option<String>,
    pub folder: PathBuf,
    pub setup: Setup,
    /// Only for an orchestrator. Without it, its sessions get the same setup as itself.
    pub for_sessions: Option<Setup>,
    /// As in `Session`.
    #[serde(default, skip_serializing_if = "Where::is_this_pc")]
    pub deliveries_in: Where,
    /// Whether those in a sandbox ask for permission, or this one does.
    #[serde(default)]
    pub asks: Asks,
    /// What it was started to do. Empty for one that the person started.
    pub brief: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "ask", rename_all = "lowercase")]
pub enum Request {
    /// The reply has the new session's id.
    Create(NewSession),
    /// The reply means that the hub has the text, and shows it in the conversation.
    Send {
        session: String,
        text: String,
        /// Names of files in the folder for pictures, where the window has put them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pictures: Vec<String>,
    },
    /// Answer something in a session's `needs`.
    Answer {
        session: String,
        need: String,
        answer: Answer,
        /// As in `Send`. Only questions take them.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pictures: Vec<String>,
    },
    /// Change what a session runs with, also in the middle of a turn. Sessions that an orchestrator has started
    /// already keep theirs.
    Configure {
        session: String,
        setup: Setup,
        for_sessions: Option<Setup>,
    },
    /// Where an orchestrator's deliveries run from now on, or the one for this item in its plan.
    Place {
        session: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        item: Option<String>,
        place: Where,
    },
    /// Whether a session in a sandbox asks for permission, or the deliveries that an orchestrator starts there.
    Asks { session: String, asks: Asks },
    /// Ask sbx which sandbox goes with each of these folders. The reply is a list of `Found`, as JSON, and takes a
    /// moment.
    Sandboxes { folders: Vec<PathBuf> },
    /// An orchestrator's repositories besides its own folder. It can only start sessions in these.
    Repos {
        session: String,
        repos: Vec<PathBuf>,
    },
    /// Go ahead with an orchestrator's plan, with an answer to each of its questions.
    Go {
        session: String,
        answers: Vec<String>,
        /// As in `Send`.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        pictures: Vec<String>,
    },
    /// Start an item in an orchestrator's plan without waiting for the ones before it.
    Early { session: String, item: String },
    /// The person needs no reminder of what the session waits for them to decide.
    Seen { session: String },
    /// The person looks at what needs them, so ask now what has become of the pull requests.
    Look,
    /// Write, change or remove one of an orchestrator's notes. `n` 0 is a new one, and no text removes it.
    Note { session: String, note: Note },
    /// After `/clear` in an orchestrator: start afresh with the notes as they are, or keep going.
    Afresh { session: String, go: bool },
    /// Every window gets the conversation as an update, so that it comes in order with what continues it.
    Open { session: String },
    /// The reply is what was said in an earlier conversation, as JSON. Not `n`, which is the request's own number.
    Earlier { session: String, which: u32 },
    /// Search an orchestrator's earlier conversations. The reply is what was `Found`, as JSON.
    Search { session: String, words: String },
    /// Call an orchestrator something else.
    Rename { session: String, name: String },
    /// End an orchestrator with its sessions and set it aside, or take it back.
    #[serde(rename = "put away")]
    PutAway { session: String, away: bool },
    /// Move an orchestrator that is put away into a zip file, with its sessions. The reply only means that it has
    /// begun, since it can take a while.
    Archive { session: String },
    /// Take an orchestrator out of its file again. The same goes for the reply.
    #[serde(rename = "bring back")]
    BringBack { file: String },
    /// Stop what a session is doing, but keep it running.
    Interrupt { session: String },
    /// End a session's process. The next message starts it again.
    Stop { session: String },
    /// End a session's process and leave the conversation to a terminal. The reply is what to run there, as JSON, and
    /// it can be run once the session's state is `Terminal`.
    #[serde(rename = "to terminal")]
    ToTerminal { session: String },
    /// Take a conversation back from a terminal, once it has been closed there.
    #[serde(rename = "from terminal")]
    FromTerminal { session: String },
    /// Start an orchestrator's process without saying anything, to learn its commands. It costs no tokens. Other
    /// sessions have had their brief already.
    Wake { session: String },
    /// Replace the app's settings.
    Settings { settings: Settings },
    /// Change the keys to Slack.
    Slack { keys: Keys },
    /// Send a message to Slack to see that it arrives.
    #[serde(rename = "try slack")]
    TrySlack,
    /// Only to hear that the hub still listens.
    Ping,
    /// End every session and the hub.
    Quit,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// This once.
    Allow,
    /// Also for a question that the person doesn't want to answer.
    Refuse,
    /// The question's own text, and what was picked or written. Several choices are joined with a comma, which is
    /// how Claude Code wants them.
    Choose(BTreeMap<String, String>),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Numbered {
    pub n: u64,
    #[serde(flatten)]
    pub request: Request,
}

/// What came of a request: an id where there is one, or what went wrong in words for the person.
pub type Outcome = Result<Option<String>, String>;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
#[allow(clippy::large_enum_variant)] // each is written or read, and then gone
pub enum FromHub {
    /// The hub's version, which can be another than the window's after an update.
    Hello(String),
    Update(Update),
    Reply(u64, Outcome),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Mode;

    #[test]
    fn survives_the_trip() {
        for request in [
            Request::Ping,
            Request::Settings {
                settings: Settings::default(),
            },
            Request::Send {
                session: "s".into(),
                text: "två\nrader".into(),
                pictures: vec!["0a.png".into()],
            },
            Request::Answer {
                session: "s".into(),
                need: "n".into(),
                answer: Answer::Choose([("Which?".into(), "A, B".into())].into()),
                pictures: vec!["0a.png".into()],
            },
            Request::Open {
                session: "s".into(),
            },
            Request::Earlier {
                session: "s".into(),
                which: 1,
            },
            Request::Rename {
                session: "s".into(),
                name: "Beställningar".into(),
            },
            Request::Place {
                session: "s".into(),
                item: Some("shop#12".into()),
                place: Where::Sandbox,
            },
            Request::Asks {
                session: "s".into(),
                asks: Asks::AsChosen,
            },
            Request::Sandboxes {
                folders: vec!["C:\\a b".into()],
            },
            Request::Archive {
                session: "s".into(),
            },
            Request::BringBack {
                file: "å.zip".into(),
            },
            Request::Search {
                session: "s".into(),
                words: "två ord".into(),
            },
            Request::Create(NewSession {
                name: "n".into(),
                role: Role::Delivery,
                parent: None,
                folder: "C:\\a b".into(),
                setup: Setup {
                    model: "sonnet".into(),
                    mode: Mode::AcceptEdits,
                },
                for_sessions: None,
                deliveries_in: Where::Sandbox,
                asks: Asks::AsChosen,
                brief: String::new(),
            }),
        ] {
            let sent = Numbered { n: 7, request };
            let line = serde_json::to_string(&sent).unwrap();
            assert!(!line.contains('\n'));
            assert_eq!(serde_json::from_str::<Numbered>(&line).unwrap(), sent);
        }
        for reply in [
            FromHub::Hello("0.1.0".into()),
            FromHub::Update(Update::All),
            FromHub::Reply(1, Ok(None)),
            FromHub::Reply(2, Err("no".into())),
        ] {
            let line = serde_json::to_string(&reply).unwrap();
            assert_eq!(serde_json::from_str::<FromHub>(&line).unwrap(), reply);
        }
    }
}
