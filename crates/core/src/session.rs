//! What the window needs to know about a session, apart from its conversation.
use crate::account::Account;
use crate::commands::Command;
use crate::conversation::Item;
use crate::notes::Note;
use crate::plan::Plan;
use crate::pull::{Pull, PullState};
use crate::question::Question;
use crate::sandbox::{Asks, Where};
use crate::settings::{Settings, Told};
use crate::slack::Going;
use crate::steps::Step;
use crate::used::Used;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    /// Talks to the person, plans, and starts the other two.
    Orchestrator,
    /// Builds one thing.
    Delivery,
    /// Finds something out and changes nothing.
    Exploration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// No process. The next message starts one.
    Stopped,
    /// Has something to do, but waits for its turn or for its worktree.
    Queued,
    Idle,
    Working,
    /// Something in `needs` waits for the person.
    Waiting,
    /// Open in a terminal, so the hub leaves it alone.
    Terminal,
}

/// Where a session runs.
///
/// Kept in a session's record. One that this hub doesn't know can't be read, and then the session is left out. It must
/// never be taken for this PC.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    #[default]
    ThisPc,
    /// In the Docker sandbox with this name, which the person has made.
    Sandbox(String),
    /// On this PC, but with the hub's tools as in a sandbox. Only for tests and `tools/real`, and never in a record.
    #[serde(skip)]
    AsInASandbox,
}

impl Place {
    pub fn is_this_pc(&self) -> bool {
        *self == Place::ThisPc
    }

    pub fn is_sandbox(&self) -> bool {
        matches!(self, Place::Sandbox(_))
    }
}

/// How much a session may do without asking, the strictest first. Claude Code's mode that asks for nothing at all is
/// left out on purpose.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    /// Reads and plans, and changes nothing.
    Plan,
    /// Asks before each change.
    Manual,
    AcceptEdits,
    /// Claude Code decides what is safe enough.
    Auto,
}

impl Mode {
    /// Claude Code's word for it.
    pub fn word(self) -> &'static str {
        match self {
            Mode::Plan => "plan",
            Mode::Manual => "manual",
            Mode::AcceptEdits => "acceptEdits",
            Mode::Auto => "auto",
        }
    }
}

/// What a session runs with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setup {
    /// `sonnet` and the like, or a model's full name.
    pub model: String,
    pub mode: Mode,
}

/// What Claude Code says that it runs with, in its own words.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Actual {
    pub model: String,
    pub mode: String,
    /// Where its API key comes from, if it runs on one instead of the subscription. That costs extra.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub name: String,
    pub role: Role,
    /// The orchestrator that started it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// Where it works.
    pub folder: PathBuf,
    /// Left out for this PC, which is all that an older hub or window knows.
    #[serde(default, skip_serializing_if = "Place::is_this_pc")]
    pub runs_in: Place,
    /// An orchestrator's other repositories, besides the one in `folder`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub repos: Vec<PathBuf>,
    /// What the person chose.
    pub setup: Setup,
    /// For the sessions that an orchestrator starts: what they get, and the freest mode it may give them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub for_sessions: Option<Setup>,
    /// Where the deliveries of an orchestrator run.
    #[serde(default, skip_serializing_if = "Where::is_this_pc")]
    pub deliveries_in: Where,
    /// Where the person has said that single items run instead, by their keys. It isn't in the plan, which the
    /// orchestrator writes anew each time and may leave an item out of for a while.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub items_in: BTreeMap<String, Where>,
    /// For a session in a sandbox. An orchestrator's is for the deliveries that it starts there from now on. Not to be
    /// read for a session on this PC.
    #[serde(default, skip_serializing_if = "Asks::never")]
    pub asks: Asks,
    /// Not known before the first turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub actual: Option<Actual>,
    pub state: State,
    /// It has a command in the background or a timer of its own, and goes on when that is over. Only the hub that has its
    /// process knows, so it is told to windows and not kept.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub under_way: bool,
    /// How much it has used, without the sessions that it has started. The hub adds it up from the record's figures, so
    /// it is told to windows and not kept.
    #[serde(default, skip_serializing_if = "Used::is_nothing")]
    pub used: Used,
    /// The last thing it reported to its orchestrator.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reported: Option<Reported>,
    /// The last pull request that it reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull: Option<Pull>,
    /// An orchestrator's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    /// The key of the item in its orchestrator's plan that it works on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// What it has done and has left, in its own words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<Step>,
    /// What an orchestrator remembers from one conversation to the next.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<Note>,
    /// The person has asked to start the conversation afresh. The orchestrator goes through its notes, and then the
    /// person has the last word.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh: bool,
    /// The conversations before this one, the oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier: Vec<Earlier>,
    /// The person is finished with this orchestrator. It is kept, and comes back if someone writes to it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub put_away: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<Need>,
    /// What an orchestrator has asked the person while it goes on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
}

impl Session {
    /// The orchestrator has gone through its notes, and the person can start afresh.
    pub fn can_start_afresh(&self) -> bool {
        self.fresh && matches!(self.state, State::Idle | State::Stopped)
    }

    /// Where an orchestrator's delivery for this item runs, or one for no item.
    pub fn delivers_in(&self, item: Option<&str>) -> Where {
        let own = item.and_then(|key| self.items_in.get(key));
        own.copied().unwrap_or(self.deliveries_in)
    }

    /// Choose where an orchestrator's deliveries run, or the one for this item.
    pub fn deliver_in(&mut self, item: Option<&str>, to: Where) {
        match item {
            None => {
                self.deliveries_in = to;
                // Or they would differ again after the next choice for all.
                self.items_in.retain(|_, own| *own != to);
            }
            Some(key) if to == self.deliveries_in => drop(self.items_in.remove(key)),
            Some(key) => drop(self.items_in.insert(key.into(), to)),
        }
    }
}

/// A conversation that was ended to start afresh.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Earlier {
    /// Names its file.
    pub n: u32,
    /// When it began and ended, in seconds since 1970. It began at 0 when nobody knows.
    pub from: u64,
    pub to: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reported {
    /// `DONE`, `QUESTION` and so on.
    pub kind: String,
    pub summary: String,
    /// The beginning of what it said besides that, when the person has to decide on it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub details: String,
    /// Seconds since 1970. 0 for what an earlier hub kept.
    #[serde(default)]
    pub at: u64,
    /// The person has taken it off the list of what needs them.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub seen: bool,
}

/// A permission request, or a question when the tool is `AskUserQuestion`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Need {
    /// Claude Code's id for the request. The answer carries it.
    pub id: String,
    pub tool: String,
    pub input: Value,
    /// When it was asked, in microseconds since 1970.
    #[serde(default)]
    pub asked: u64,
}

impl Need {
    pub fn is_question(&self) -> bool {
        self.tool == "AskUserQuestion"
    }
}

impl Session {
    /// What it was started for is there to build on: its pull request is merged, or it says that it is done and nothing
    /// is known of a pull request.
    pub fn is_finished(&self) -> bool {
        match self.pull.as_ref().and_then(|p| p.state) {
            Some(state) => state == PullState::Merged,
            None => self.reported.as_ref().is_some_and(|r| r.kind == "DONE"),
        }
    }

    /// Writing to it is better than starting another for the same work.
    pub fn can_go_on(&self) -> bool {
        let closed = self.pull.as_ref().is_some_and(Pull::is_over);
        let parked = self.reported.as_ref().is_some_and(|r| r.kind == "PARKED");
        !closed && !parked && !self.is_finished()
    }

    /// The report with which it waits for the person's decision, such as to merge its pull request.
    pub fn review(&self) -> Option<&Reported> {
        let resting = matches!(self.state, State::Idle | State::Stopped);
        let over = self.pull.as_ref().is_some_and(Pull::is_over);
        let waits = |r: &&Reported| r.kind == "IN_REVIEW" && !r.seen && resting && !over;
        self.reported.as_ref().filter(waits)
    }
}

/// Whether an item in a plan is finished, from the sessions that work on it. An exploration only tells when nothing is
/// being built.
pub fn is_finished<'a>(sessions: impl Iterator<Item = &'a Session>, item: &str) -> bool {
    let all: Vec<_> = sessions
        .filter(|s| s.item.as_deref() == Some(item))
        .collect();
    let built = all.iter().any(|s| s.role == Role::Delivery);
    let mut tell = all.iter().filter(|s| !built || s.role == Role::Delivery);
    tell.any(|s| s.is_finished())
}

/// Whether the next delivery for an item in a plan is still to be started, from the orchestrator's sessions with the
/// oldest first. Explorations don't count, nor does a delivery that came to nothing.
pub fn is_to_start<'a>(sessions: impl Iterator<Item = &'a Session>, item: &str) -> bool {
    let deliveries = sessions.filter(|s| s.role == Role::Delivery);
    let newest = deliveries
        .filter(|s| s.item.as_deref() == Some(item))
        .last();
    newest.is_none_or(|s| !s.can_go_on() && !s.is_finished())
}

/// An orchestrator in a zip file, with its sessions.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Archived {
    /// The file's name, which tells them apart.
    pub file: String,
    pub name: String,
    /// When, in seconds since 1970.
    pub at: u64,
    /// How many it had.
    pub sessions: usize,
    /// By all of them together.
    #[serde(default, skip_serializing_if = "Used::is_nothing")]
    pub used: Used,
    /// How large the file is.
    pub bytes: u64,
    /// It is being packed or brought back.
    pub busy: bool,
    /// Why it couldn't be brought back, in words for the person.
    pub problem: String,
}

/// What the hub tells a window. Applied in order they give the hub's own view.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "update", rename_all = "lowercase")]
pub enum Update {
    /// A session that the window hasn't heard of, or one that started afresh. Its conversation comes when it is asked
    /// for, since a window that held them all would need much memory.
    Whole {
        session: Session,
        /// The last thing in the conversation is an error.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        failed: bool,
    },
    /// A whole conversation, with the text that Claude is writing after it. What comes later continues it.
    Conversation {
        id: String,
        items: Vec<Item>,
        live: String,
    },
    /// That was every session. A window hears it once each time it connects, and any that comes later is new.
    All,
    /// These sessions aren't in the app any more. An orchestrator has been archived with its own.
    Removed { ids: Vec<String> },
    /// Every orchestrator that is archived, the newest first.
    Archived { all: Vec<Archived> },
    /// Something other than the conversation changed.
    Changed { session: Session },
    /// More of a conversation. The live text is part of it now, so it starts over from nothing.
    Items { id: String, items: Vec<Item> },
    /// More of the text that Claude is writing.
    Live { id: String, more: String },
    /// The same for all sessions. Not told before one has had a process since the hub started.
    Account { account: Account },
    /// The app's settings, and what each kind of session is told, which can only be read.
    Settings { settings: Settings, told: Vec<Told> },
    /// How it goes with messages to Slack.
    Slack { going: Going },
    /// Docker Sandboxes is on the PC, so deliveries can run in one. Not told when it isn't.
    Sandboxes,
    /// What can be written after a `/`. Not told before the session has had a process.
    Commands { id: String, all: Vec<Command> },
    /// The hub was asked to end. Windows close too, or they would start another.
    Ending,
}
