//! The hub itself: one thread that owns every session and handles one message at a time.
//!
//! Requests from windows, lines from Claude Code and the ends of processes all arrive in the same queue, so nothing
//! is shared and nothing polls. Whatever takes time, such as waiting for a process to end, happens on other threads.
use crate::archive::Archive;
use crate::figures::note_hindrance;
use crate::known::{Known, Telling};
use crate::log::Log;
use crate::not_there::{WHAT_IT_HAS, in_plan, not_there, which_item};
use crate::place::{
    NEVER_ASKS, NO_TERMINAL, NotSettled, NotStarted, Ready, Settled, Site, Starts, Transcript,
    are_there, is_inside,
};
use crate::process::{Ids, Output, Process};
use crate::pulls::{Asker, pause};
use crate::reach::{self, Reach};
use crate::roles::{MARK, TIDY, after_compact, along_the_way, for_the_person, wording};
use crate::sandbox::that_fit;
use crate::slack;
use crate::store::{KINDS, Message as Said, Record, Report, Store, version_for};
use crate::terminal::Went;
use crate::timers::Running;
use crate::tools::{Call, Desk, Tools};
use crate::wording::{Versions, version_of};
use crate::worktree::{FOR_ITS_ORCHESTRATOR, Worktree, is_half, name_for};
use base64::prelude::*;
use hub_core::account::{Account, api_key};
use hub_core::claude::made_of;
use hub_core::commands::{Command, commands_of, is_clear, is_command, is_for_the_terminal};
use hub_core::conversation::{CUT_OFF, Item, Kind, LOST, items_of};
use hub_core::failure::Failure;
use hub_core::figures::{Figures, Refusal, UNKNOWN};
use hub_core::notes::{self, as_text};
use hub_core::passed;
use hub_core::pictures;
use hub_core::plan::{self, Plan, Start};
use hub_core::pull::{self, Pull, PullState, Status};
use hub_core::question::{self, Question};
use hub_core::sandbox::{Asks, Fits, Found, Where};
use hub_core::search::{Most, before_compact, search};
use hub_core::session::{
    self, Archived, Earlier, Mode, Need, Place, Reported, Role, Session, Setup, State, Update,
};
use hub_core::settings::Settings;
use hub_core::slack::Going;
pub use hub_core::steps;
use hub_core::used::millionths;
use hub_core::wire::NewSession;
use hub_core::wire::{Answer as Chosen, Outcome, Request};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::fs::File;
use std::ops::RangeInclusive;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// When the hooks in a terminal didn't tell it all, or nothing.
const NOT_TOLD: &str = "Claude Code didn't tell the app all that happened in the terminal. If the conversation was \
                        cleared there, what came after isn't here. `claude --resume` in the same folder lists it.";
/// How long a session gets to end by itself. Claude Code saves its transcript meanwhile.
const TIME_TO_END: Duration = Duration::from_secs(8);

const NO_SBX: &str = "Docker Sandboxes (sbx) isn't on this computer.";

/// What the person may choose. The window offers less, but the file can be written by hand.
const IDLE_MINUTES: RangeInclusive<u64> = 1..=24 * 60;
const SESSIONS: RangeInclusive<usize> = 1..=32;

/// After this many tries a turn that never finishes is left to the person.
const TRIES: u32 = 3;

#[derive(Clone)]
pub struct Config {
    /// The hub's own files.
    pub data: PathBuf,
    /// Another program than the `claude` on PATH, for tests.
    pub claude: Option<PathBuf>,
    /// Another folder than `~/.claude`, for tests.
    pub claude_config: Option<PathBuf>,
    /// Another program than this one for Claude Code to tell what happens in a terminal, for tests.
    pub program: Option<PathBuf>,
    /// Another time than in the settings before an idle session's process is ended, for tests.
    pub idle: Option<Duration>,
    /// How to learn what has become of a pull request.
    pub ask_pull: Asker,
    /// `None` refuses every session in a sandbox, and no window offers one. The app gives none until the hub checks what
    /// a sandbox is signed in with (#174), and starts deliveries where the person has chosen (#175).
    pub sandboxes: Option<Sandboxes>,
    pub slack: slack::Place,
}

#[derive(Clone)]
pub struct Sandboxes {
    /// The program `sbx`. It is never looked for, so that no test can reach the person's own sandboxes.
    pub sbx: PathBuf,
    /// As in `Sandbox`.
    pub patience: Duration,
    /// The one that orchestrators' sessions run in, for tests.
    pub for_sessions: Option<String>,
}

#[derive(Debug)]
pub enum StartError {
    /// Two hubs would write the same conversations.
    AlreadyRunning,
    Io(std::io::Error),
}

impl std::fmt::Display for StartError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            StartError::AlreadyRunning => write!(f, "A hub is running already."),
            StartError::Io(e) => write!(f, "The hub could not open its folder: {e}"),
        }
    }
}

impl std::error::Error for StartError {}

/// The kind of a report that the hub makes itself, about what became of a session's pull request.
const PULL: &str = "PULL";
/// For how many seconds after a report the hub asks about its pull request by itself.
const PULL_AGE: u64 = 14 * 24 * 3600;
/// How often the person can have the hub ask about pull requests by looking at what needs them.
const LOOK_AGE: Duration = Duration::from_secs(15);

/// The id of the request that every process begins with.
const INIT: &str = "init";
/// The id of the hook that Claude Code calls when it has shortened a conversation.
const COMPACTED: &str = "compacted";
/// The id of a request for how much of the subscription is used.
const USAGE: &str = "usage";
/// How often to ask for that. It only happens when a session has done something.
const USAGE_AGE: Duration = Duration::from_secs(5 * 60);

/// What an orchestrator is told when a session has stopped with messages that Claude never got.
const KEPT: &str = " Messages that it hadn't got to are kept and go along with the next one, so don't repeat them.";

/// What went wrong, in words for the person.
type Answer<T> = Result<T, String>;

/// It isn't known what Claude has of the conversation, which is in a sandbox. Never to be taken for that it has nothing.
struct NotKnown;

/// Why a session can't start: what is counted, and what its orchestrator is told.
struct No(Refusal, String);

/// What has become of a start that an orchestrator asked for.
enum Begun {
    /// With what to tell it.
    Yes(String),
    /// It has to be known first which sandbox goes with this folder.
    Look(PathBuf),
}

fn refuse<T>(why: Refusal, text: impl Into<String>) -> Result<T, No> {
    Err(No(why, text.into()))
}

enum Message {
    Ask(Request, Sender<Outcome>),
    /// How it goes with Slack.
    Slack(Going),
    Subscribe(Window),
    /// Whose token is this?
    Role(String, Sender<Option<Role>>),
    /// From the session with this token.
    Tool(String, Call, Sender<Answer<String>>),
    /// The same, when it is known which sandbox goes with the folder that it is about. The number is the session's `ends`
    /// when it called.
    Fits(String, Call, Found, u64, Sender<Answer<String>>),
    /// From the process with this number.
    Output(String, u64, Output),
    /// A worktree for this session is ready. `None` when its folder isn't in a repository.
    Made(String, Answer<Option<Worktree>>),
    /// Whether this session can start with this conversation in its sandbox.
    Settled(String, String, Result<Settled, NotSettled>),
    /// Whether this session's worktree was removed.
    Removed(String, Answer<bool>),
    /// The orchestrator with this id is in a file, or could not be put in this one.
    Packed(String, String, Answer<Archived>),
    /// These sessions have come out of this file.
    Unpacked(String, Answer<Vec<String>>),
    /// What has become of these sessions' pull requests.
    Pulls(Vec<(String, String, Answer<Status>)>),
    /// Whether this session is still open in a terminal, for the window that wants it back.
    Looked(String, Answer<Vec<String>>, Sender<Outcome>),
}

/// The conversation that a session goes on with when the one before it is put aside.
struct Afresh {
    conversation: String,
    /// It began in a terminal, where things have been said in it.
    begun_there: bool,
    /// The session's steps were written in it already.
    keeps_steps: bool,
}

impl Default for Afresh {
    fn default() -> Self {
        Afresh {
            conversation: Uuid::new_v4().to_string(),
            begun_there: false,
            keeps_steps: false,
        }
    }
}

/// Takes updates until it says no.
type Window = Box<dyn FnMut(&Update) -> bool + Send>;

/// Passes the sessions' tool calls to the hub's thread.
#[derive(Clone)]
struct ToolDesk(Sender<Message>);

impl Desk for ToolDesk {
    fn role_of(&self, token: &str) -> Option<Role> {
        let (tx, rx) = channel();
        let _ = self.0.send(Message::Role(token.into(), tx));
        rx.recv().ok().flatten()
    }

    fn call(&self, token: &str, call: Call) -> Answer<String> {
        let (tx, rx) = channel();
        let _ = self.0.send(Message::Tool(token.into(), call, tx));
        rx.recv().unwrap_or(Err("The hub has stopped.".into()))
    }
}

/// A running hub.
pub struct Hub {
    queue: Sender<Message>,
    thread: Mutex<Option<JoinHandle<()>>>,
    /// Until someone has waited for the end.
    lock: Mutex<Option<Arc<Lock>>>,
}

impl Hub {
    pub fn start(config: Config) -> Result<Self, StartError> {
        Self::start_in(config, false)
    }

    /// With every session's tools as they are in a sandbox, for tests and `tools/real`. An organization's lists of MCP
    /// servers don't count for those, so the app must not use this for sessions on this computer.
    pub fn start_as_in_a_sandbox(config: Config) -> Result<Self, StartError> {
        Self::start_in(config, true)
    }

    fn start_in(config: Config, as_in_a_sandbox: bool) -> Result<Self, StartError> {
        std::fs::create_dir_all(&config.data).map_err(StartError::Io)?;
        let lock = File::create(config.data.join("hub.lock")).map_err(StartError::Io)?;
        lock.try_lock().map_err(|e| match e {
            std::fs::TryLockError::WouldBlock => StartError::AlreadyRunning,
            std::fs::TryLockError::Error(e) => StartError::Io(e),
        })?;
        let (queue, messages) = channel();
        let tools = Tools::listen().map_err(StartError::Io)?;
        tools.serve(&ToolDesk(queue.clone()));
        let (asks, tells) = (queue.clone(), queue.clone());
        let desk = slack::Desk {
            place: config.slack.clone(),
            data: config.data.clone(),
            ask: Box::new(move |request| ask(&asks, request)),
            tell: Box::new(move |going| drop(tells.send(Message::Slack(going)))),
        };
        let lock = Arc::new(Lock(lock));
        let mut inner = Inner {
            log: Log::open(&config.data),
            store: Store::new(&config.data),
            versions: Versions::new(&config.data),
            archive: Archive::new(&config.data),
            archived: vec![],
            packing: vec![],
            settings: Settings::default(),
            config,
            queue: queue.clone(),
            sessions: vec![],
            windows: vec![],
            processes: 0,
            quitting: false,
            account: Account::default(),
            usage_asked: None,
            asks_pulls: false,
            looked: None,
            tools,
            as_in_a_sandbox,
            slack: slack::start(desk),
            going: Going::default(),
            lock: lock.clone(),
        };
        inner.log.note("hub started");
        inner.load();
        let follow = slack::follower(&inner.slack);
        let _ = queue.send(Message::Subscribe(Box::new(follow)));
        let thread = std::thread::spawn(move || {
            inner.go_on();
            inner.tidy();
            inner.run(&messages);
        });
        Ok(Hub {
            queue,
            thread: Mutex::new(Some(thread)),
            lock: Mutex::new(Some(lock)),
        })
    }

    /// Wait for what comes of a request. For `Quit` that is when the hub begins to end.
    pub fn ask(&self, request: Request) -> Outcome {
        ask(&self.queue, request)
    }

    /// Everything there is, and then every change, until `window` gives false.
    pub fn subscribe(&self, window: impl FnMut(&Update) -> bool + Send + 'static) {
        let _ = self.queue.send(Message::Subscribe(Box::new(window)));
    }

    /// Returns when the hub has ended.
    pub fn wait(&self) {
        drop(self.ended());
    }

    /// Like `wait`, but no other hub starts before what this gives is dropped.
    pub(crate) fn ended(&self) -> Option<Arc<Lock>> {
        let thread = self.thread.lock().unwrap().take();
        if let Some(t) = thread {
            let _ = t.join();
        }
        self.lock.lock().unwrap().take()
    }
}

fn ask(queue: &Sender<Message>, request: Request) -> Outcome {
    let (tx, rx) = channel();
    let _ = queue.send(Message::Ask(request, tx));
    rx.recv().unwrap_or(Err("The hub has stopped.".into()))
}

struct Inner {
    slack: Sender<slack::News>,
    /// How it goes with Slack.
    going: Going,
    log: Log,
    store: Store,
    /// Of what sessions are told.
    versions: Versions,
    archive: Archive,
    /// What is told of it. The files themselves are only opened when the hub starts and when one is brought back.
    archived: Vec<Archived>,
    /// Sessions that are being archived. Nobody can reach them meanwhile, so nothing changes behind its back.
    packing: Vec<Run>,
    config: Config,
    settings: Settings,
    queue: Sender<Message>,
    sessions: Vec<Run>,
    windows: Vec<Window>,
    /// How many processes have been started, to tell them apart.
    processes: u64,
    quitting: bool,
    account: Account,
    usage_asked: Option<Instant>,
    /// Another thread is asking about pull requests.
    asks_pulls: bool,
    /// When the person last looked at what needs them.
    looked: Option<Instant>,
    tools: Tools,
    /// See `Hub::start_as_in_a_sandbox`.
    as_in_a_sandbox: bool,
    /// Whoever works on an archive has it too, so that the next hub can't begin on the same one before that is done.
    lock: Arc<Lock>,
}

/// Says that a hub runs here, until the last who has it is done or the process ends.
pub(crate) struct Lock(File);

impl Drop for Lock {
    fn drop(&mut self) {
        // Closing the file isn't enough where a process that is just being started has a copy of it.
        let _ = self.0.unlock();
    }
}

/// What one setting was. Others may have been chosen after it.
enum Before {
    Model(String),
    Mode(Mode, Asks),
}

struct Run {
    record: Record,
    /// Says who is calling when the session uses the hub's tools. A new one each time the hub starts.
    token: String,
    /// What the conversation ends with, or `None` when nothing has been said. The rest is only in its file.
    last: Option<Kind>,
    /// How many times it was interrupted or stopped, or its process ended, since the hub started. What it waited for
    /// before that is cut off.
    ends: u64,
    /// From the last process that told them.
    commands: Vec<Command>,
    /// What Claude is writing. It becomes an item when it is whole.
    live: String,
    process: Option<Process>,
    /// Since when the process has had nothing to do.
    quiet_since: Instant,
    /// Settings that Claude Code hasn't agreed to yet: the request's id, and what to go back to if it refuses.
    unsettled: Vec<(String, Before)>,
    /// Its process was started without permission prompts, which only happens in a sandbox.
    never_asks: bool,
    /// Its process has said what it runs with.
    has_said: bool,
    /// The number of the last process.
    number: u64,
    /// What Claude Code says that the conversation has cost, in millionths of a dollar. `None` when a process went on
    /// from something that couldn't be read.
    spent: Option<u64>,
    /// Messages for the next process. They are the last of the record's `unanswered`.
    waiting: Vec<Said>,
    /// The process tells what becomes of each message. Older versions of Claude Code don't.
    follows: bool,
    /// The ids of the messages that the process has begun with and not finished a turn with.
    begun: Vec<String>,
    /// Those of them that Claude Code ended by itself with the last time, before they were in the transcript.
    tried: Vec<String>,
    /// A turn has begun and not ended.
    at_work: bool,
    /// What Claude Code has said of why the API refused a request in this turn. `Resume` from when it has said that it
    /// can't go on with the conversation until its process ends, which is part of the same error.
    failure: Option<Failure>,
    /// The process hasn't been given anything yet, also when it was started only for its commands. Says whether Claude
    /// has the conversation from before.
    untouched: Option<bool>,
    /// The last hub ended in the middle of a turn, and the next process goes on with it. Until then none is under way,
    /// though the record says so. Also when its messages were only in line, which the record says.
    cut_off: bool,
    /// Starts whatever the limit says: the person wrote to it, or it is an orchestrator.
    urgent: bool,
    /// Another thread is at work for it: git on its worktree, or its sandbox before a start.
    busy: bool,
    /// Its folder isn't in a repository, so there is no worktree to make.
    plain: bool,
    /// Its process was started with settings that have changed since, and that a running one can't take. Or its worktree
    /// is only half there.
    outdated: bool,
    /// The folders that its process was started with, besides its own.
    began_with: Vec<PathBuf>,
    /// The conversation whose transcript was fetched from the sandbox, and hasn't grown since. Without it nothing is known
    /// of what Claude has. With the ids of the messages in it.
    copied: Option<(String, Ids)>,
    /// Nothing is left in the sandbox of its last process, so the next can start. Only until then.
    settled: bool,
    /// How its process ended by itself, while its sandbox is seen to: why, and whether the app ended it.
    left: Option<(String, bool)>,
    /// What the conversation had cost when its process ended and the transcript wasn't fetched from the sandbox. Claude
    /// Code may have used more, which is counted when it has been.
    uncounted: Option<(String, u64)>,
    /// Starts afresh when the sandbox has said what Claude has.
    clears: bool,
    /// See `WorksIn::by_proxy`.
    by_proxy: bool,
    /// Its process is asked to end, since it ran on an API key in its sandbox. With the messages that it wasn't known to be
    /// done with.
    on_key: Option<Vec<Said>>,
    /// The conversation that its process was started with.
    started_with: String,
    /// Goes to a terminal as soon as its process has ended.
    to_terminal: bool,
    /// When its pull request was asked about, and whether that failed. `None` to ask at once.
    pull_asked: Option<(Instant, bool)>,
}

impl Inner {
    fn run(&mut self, messages: &Receiver<Message>) {
        loop {
            self.fill_slots();
            self.ask_pulls();
            let next = self.next_sleep().into_iter().chain(self.next_pull()).min();
            let message = match next {
                None => messages.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(at) => messages.recv_timeout(at.saturating_duration_since(Instant::now())),
            };
            match message {
                Ok(m) => self.handle(m),
                Err(RecvTimeoutError::Timeout) => self.put_to_sleep(),
                Err(RecvTimeoutError::Disconnected) => break,
            }
            // The next hub sees to the sandbox too, so nobody waits for that.
            let gone = |r: &Run| r.process.as_ref().is_none_or(|p| p.left);
            if self.quitting && self.sessions.iter().all(gone) {
                break;
            }
        }
        if let Some(used) = crate::used::line() {
            self.log.note(&used);
        }
        self.log.note("hub ended");
    }

    /// When the next idle session is due to have its process ended.
    fn next_sleep(&self) -> Option<Instant> {
        let due = self.sessions.iter().filter_map(|r| self.sleeps_at(r));
        due.min()
    }

    fn sleeps_at(&self, r: &Run) -> Option<Instant> {
        let patience = if r.outdated {
            Duration::ZERO
        } else {
            let chosen = Duration::from_secs(self.settings.idle_minutes * 60);
            self.config.idle.unwrap_or(chosen)
        };
        r.idle_since().map(|s| s + patience)
    }

    fn put_to_sleep(&mut self) {
        for at in 0..self.sessions.len() {
            let due = self.sleeps_at(&self.sessions[at]);
            if due.is_some_and(|d| d <= Instant::now()) {
                self.sleep(at, "has been idle, so its process ends");
            }
        }
    }

    /// When session `at`'s pull request is to be asked about, if anything waits for the answer. While the session is
    /// at work it knows best itself.
    fn pull_due(&self, at: usize) -> Option<Instant> {
        let r = &self.sessions[at];
        let s = &r.record.session;
        let resting = matches!(s.state, State::Idle | State::Stopped);
        if !resting || s.pull.as_ref().is_none_or(Pull::is_over) {
            return None;
        }
        let parent = self.find(s.parent.as_ref()?).ok()?;
        if self.sessions[parent].record.session.put_away {
            return None;
        }
        let reported = s.reported.as_ref().map_or(0, |r| r.at);
        let age = (now() / 1_000_000).saturating_sub(reported);
        Some(match r.pull_asked {
            None => Instant::now(),
            // Only when the person looks, from then on.
            Some(_) if age > PULL_AGE => return None,
            Some((asked, failed)) => asked + pause(age, failed),
        })
    }

    fn next_pull(&self) -> Option<Instant> {
        if self.asks_pulls || self.quitting {
            return None;
        }
        let due = (0..self.sessions.len()).filter_map(|at| self.pull_due(at));
        due.min()
    }

    fn ask_pulls(&mut self) {
        if self.next_pull().is_none_or(|d| d > Instant::now()) {
            return;
        }
        let mut all = vec![];
        for at in 0..self.sessions.len() {
            if self.pull_due(at).is_none_or(|d| d > Instant::now()) {
                continue;
            }
            let r = &mut self.sessions[at];
            r.pull_asked = Some((Instant::now(), false));
            let s = &r.record.session;
            all.extend(s.pull.as_ref().map(|p| (s.id.clone(), p.url.clone())));
        }
        self.asks_pulls = true;
        let (ask, queue) = (self.config.ask_pull, self.queue.clone());
        std::thread::spawn(move || {
            // One after the other, since each is a program of its own.
            let one = |(id, url): (String, String)| {
                let state = ask(&url);
                (id, url, state)
            };
            let _ = queue.send(Message::Pulls(all.into_iter().map(one).collect()));
        });
    }

    fn pull_is(&mut self, id: &str, url: &str, status: Answer<Status>) {
        let Ok(at) = self.find(id) else { return };
        let r = &mut self.sessions[at];
        // It may have reported another meanwhile.
        let Some(pull) = r.record.session.pull.as_mut().filter(|p| p.url == url) else {
            return;
        };
        let Ok(Status { state, review }) = status else {
            // What the program says can have the person's own words in it.
            self.note(at, "has a pull request that could not be asked about");
            // `None` if the person has looked meanwhile, and then it is asked again.
            if let Some((_, failed)) = &mut self.sessions[at].pull_asked {
                *failed = true;
            }
            self.follow_items(at);
            return self.done_without_answer(at, url);
        };
        let before = pull.state.replace(state);
        let reviewed = std::mem::replace(&mut pull.review, review) != review;
        if before == Some(state) {
            // Only the window shows it. To the orchestrator it could look like a go to merge.
            if reviewed {
                self.changed(at);
            }
            return;
        }
        let what = match state {
            PullState::Open => "",
            PullState::Merged => "is merged",
            PullState::Closed => "was closed without being merged",
        };
        // One that says that it is done has told the orchestrator what came of it.
        let done = r.record.session.reported.as_ref();
        let told = before.is_none() && done.is_some_and(|r| r.kind == "DONE");
        let parent = r.record.session.parent.clone().unwrap_or_default();
        let parent = self.find(&parent).ok();
        // Unless something waited for the answer.
        let told = told && parent.is_some_and(|p| self.ready_after(p, at).is_empty());
        let r = &mut self.sessions[at];
        if !what.is_empty() && !told {
            r.record.owes = false;
            r.record.reports.push(Report {
                kind: PULL.into(),
                summary: what.into(),
                details: url.into(),
                at: now() / 1_000_000,
                delivered: false,
            });
        }
        self.changed(at);
        if !what.is_empty() {
            self.note(at, &format!("has a pull request that {what}"));
        }
        if let Some(parent) = parent {
            self.pass_on_reports(parent);
        }
        if self.sessions[at].is_done() {
            self.tidy();
        }
    }

    /// Session `at` says that it is done, and nobody can tell what became of its pull request. Then its word counts, and
    /// the orchestrator is told once if something waited for it.
    fn done_without_answer(&mut self, at: usize, url: &str) {
        let r = &self.sessions[at].record;
        let done = r.reports.last().is_some_and(|l| l.kind == "DONE");
        let parent = r.session.parent.as_ref().and_then(|p| self.find(p).ok());
        let Some(parent) = parent.filter(|&p| done && !self.ready_after(p, at).is_empty()) else {
            return;
        };
        self.sessions[at].record.reports.push(Report {
            kind: PULL.into(),
            summary: "could not be looked up, so what the session says counts".into(),
            details: url.into(),
            at: now() / 1_000_000,
            delivered: false,
        });
        self.save(at);
        self.pass_on_reports(parent);
    }

    /// The conversation goes on in a new process at the next message.
    fn sleep(&mut self, at: usize, why: &str) {
        self.note(at, why);
        if let Some(p) = &mut self.sessions[at].process {
            p.stop(TIME_TO_END);
        }
    }

    /// Start the sessions that wait for their turn, as far as the limit allows.
    fn fill_slots(&mut self) {
        let mut queued: Vec<usize> = (0..self.sessions.len())
            .filter(|&at| self.sessions[at].can_start())
            .collect();
        if queued.is_empty() || self.quitting {
            return;
        }
        queued.sort_by_key(|&at| {
            let r = &self.sessions[at];
            (!r.settled, !r.urgent, r.quiet_since)
        });
        let mut taken = self.sessions.iter().filter(|r| r.takes_slot()).count();
        let mut left = 0;
        for at in queued {
            let r = &self.sessions[at];
            // What the sandbox has said is only true now, so it keeps the place that it had.
            if !r.urgent && !r.settled && taken >= self.settings.sessions {
                left += 1;
                if self.sessions[at].record.figures.waits_for_place(now()) {
                    self.save(at);
                }
                continue;
            }
            taken += usize::from(r.is_child());
            if let Err(e) = self.begin(at) {
                self.could_not_start(at, &e);
            }
        }
        if left == 0 {
            return;
        }
        // Sessions that have nothing to do make room, the one that has been idle the longest first.
        let mine = |r: &&Run| r.is_child();
        let ending = |r: &Run| r.process.as_ref().is_some_and(Process::is_stopping);
        let ending = self.sessions.iter().filter(mine).filter(|r| ending(r));
        let wanted = (taken + left).saturating_sub(self.settings.sessions + ending.count());
        let mut idle: Vec<(Instant, usize)> = (0..self.sessions.len())
            .filter(|&at| self.sessions[at].is_child())
            .filter_map(|at| Some((self.sessions[at].idle_since()?, at)))
            .collect();
        idle.sort();
        for (_, at) in idle.into_iter().take(wanted) {
            self.sleep(at, "is idle and makes room for another");
        }
    }

    /// It's a queued session's turn.
    fn begin(&mut self, at: usize) -> Answer<()> {
        if self.needs_worktree(at) {
            let s = &self.sessions[at].record.session;
            let (id, name) = (s.id.clone(), name_for(&s.name, &s.id));
            let folder = self.original_folder(at);
            let (site, queue) = (self.site(at), self.queue.clone());
            self.sessions[at].record.figures.got_place(now());
            self.sessions[at].busy = true;
            std::thread::spawn(move || {
                let made = site.make_worktree(&folder, &name);
                let _ = queue.send(Message::Made(id, made));
            });
            return Ok(());
        }
        if self.needs_settling(at) {
            let known = self.site(at).can_start(&self.sessions[at].record);
            known.map_err(|NotStarted(why, text)| {
                self.had_an_error(at, why);
                text
            })?;
            self.sessions[at].record.figures.got_place(now());
            self.settle(at);
            return Ok(());
        }
        self.launch(at)?;
        self.hand_over(at);
        Ok(())
    }

    /// Before every start in a sandbox, also after an end that went well: another hub may have been here since.
    fn needs_settling(&self, at: usize) -> bool {
        let r = &self.sessions[at];
        r.record.session.runs_in.is_sandbox() && !r.settled
    }

    fn settle(&mut self, at: usize) {
        let (site, queue) = (self.site(at), self.queue.clone());
        let r = &mut self.sessions[at];
        r.busy = true;
        let id = r.record.session.id.clone();
        let conversation = r.record.conversation().to_string();
        let session = &r.record.session;
        let is_delivery = session.role == Role::Delivery;
        let worktree = is_delivery.then(|| name_for(&session.name, &session.id));
        // Nothing is started for a `/clear`. If a message comes meanwhile, it is asked again.
        let starts = (!r.clears).then(|| Starts {
            folder: self.original_folder(at),
            worktree,
            made: self.sessions[at].record.made().cloned(),
        });
        std::thread::spawn(move || {
            let settled = site.settle(&conversation, starts);
            let _ = queue.send(Message::Settled(id, conversation, settled));
        });
    }

    fn settled(&mut self, at: usize, conversation: &str, settled: Result<Settled, NotSettled>) {
        let r = &mut self.sessions[at];
        r.busy = false;
        r.copied = None;
        let clears = std::mem::take(&mut r.clears);
        let queued = r.record.session.state == State::Queued;
        if r.record.conversation() != conversation {
            return;
        }
        match settled {
            Ok(Settled { ids, works_in }) => {
                r.copied = Some((conversation.into(), ids));
                if let Some((of, before)) = r.uncounted.take()
                    && of == conversation
                {
                    self.count_since(at, before);
                }
                let r = &mut self.sessions[at];
                match works_in {
                    Some(Ok(works)) => {
                        let (folder, worktree) = (works.folder, works.worktree);
                        r.by_proxy = works.by_proxy;
                        r.record.session.folder = folder;
                        let is_new = worktree.is_some()
                            && (r.record.worktree != worktree || r.record.worktree_removed);
                        r.record.worktree = worktree;
                        r.record.worktree_removed = false;
                        // It starts next. One that was stopped meanwhile asks again when it is to start.
                        r.settled = queued;
                        if is_new {
                            self.note(at, "has a worktree");
                            self.changed(at);
                        }
                    }
                    Some(Err(not)) => self.not_settled(at, not, queued, clears),
                    None => {}
                }
                if clears && queued {
                    let why = "Something was said to it before that, so the conversation goes on.";
                    self.add(at, vec![Item::new(Kind::Error, NOT_CLEARED, why)]);
                } else if clears && let Err(e) = self.start_afresh(at, Afresh::default()) {
                    self.note(at, "could not be cleared");
                    self.add(at, vec![Item::new(Kind::Error, NOT_CLEARED, e)]);
                }
            }
            Err(not) if clears && !queued && not.is_gone => {
                // It may never be known what Claude got, and the person wants to get on.
                if let Err(e) = self.start_afresh(at, Afresh::default()) {
                    self.add(at, vec![Item::new(Kind::Error, NOT_CLEARED, e)]);
                }
            }
            Err(not) => self.not_settled(at, not, queued, clears),
        }
    }

    fn not_settled(&mut self, at: usize, not: NotSettled, queued: bool, clears: bool) {
        self.note(at, "can't start in its sandbox");
        if !queued && !clears {
            return;
        }
        let help = Some(not.help).filter(|h| !h.is_empty());
        let help = help.map(|h| Item::new(Kind::Note, HELP, h));
        let said = from_sandbox(&not.said).into_iter();
        self.add(at, said.chain(help).collect());
        if clears {
            self.add(at, vec![Item::new(Kind::Error, NOT_CLEARED, &not.why)]);
        }
        if queued {
            self.had_an_error(at, not.failure);
            self.could_not_start(at, &not.why);
        }
    }

    /// Its messages are kept, and go along with the next one.
    fn could_not_start(&mut self, at: usize, why: &str) {
        let r = &mut self.sessions[at];
        r.urgent = false;
        // They are in the record, and no longer new when the next one comes.
        r.waiting.clear();
        // No turn began. One that the last hub's end cut off is still there for the next hub to go on with.
        r.cut_off &= !std::mem::take(&mut r.record.in_line);
        r.record.in_turn = r.cut_off;
        // Going through the notes has to be asked for again, and the person isn't offered to say go before that.
        r.record.session.fresh = false;
        r.record.unanswered.retain(|m| !is_of_the_moment(&m.text));
        self.set_state(at, State::Stopped);
        let mut kept = self.sessions[at].record.unanswered.clone();
        self.leave_out_given(at, &mut kept);
        let error = Item::new(Kind::Error, "The session could not start", why);
        let known = self.transcript(at).is_ok();
        let items = told_of_kept(kept.len(), known).into_iter().chain([error]);
        self.add(at, items.collect());
        let why = if is_half(why) {
            &format!("its {FOR_ITS_ORCHESTRATOR}")
        } else {
            why
        };
        self.tell_parent(at, &format!("could not start: {why}"), !kept.is_empty());
    }

    fn needs_worktree(&self, at: usize) -> bool {
        let r = &self.sessions[at];
        let made = r.record.worktree.as_ref();
        r.record.session.role == Role::Delivery
            && !r.plain
            // There it is seen to before each start: see `settle`.
            && !r.record.session.runs_in.is_sandbox()
            && made.is_none_or(|w| !self.site(at).has_worktree(w))
    }

    /// The folder that was asked for, which a delivery's worktree is made from.
    fn original_folder(&self, at: usize) -> PathBuf {
        let record = &self.sessions[at].record;
        let made = record.worktree.as_ref();
        made.map_or(record.session.folder.clone(), Worktree::original)
    }

    fn worktree_made(&mut self, at: usize, made: Answer<Option<Worktree>>) {
        let r = &mut self.sessions[at];
        r.busy = false;
        match made {
            Ok(Some(w)) => {
                r.record.session.folder = w.folder.clone();
                r.record.worktree = Some(w);
                self.note(at, "has a worktree");
                self.changed(at);
            }
            Ok(None) => r.plain = true,
            Err(e) => {
                self.note(at, "got no worktree");
                if self.sessions[at].record.session.state == State::Queued {
                    self.had_an_error(at, Failure::Worktree);
                    self.could_not_start(at, &e);
                }
            }
        }
    }

    /// Remove the worktrees of deliveries that are done, if their work is merged. One that isn't merged yet is tried
    /// again the next time a delivery ends. In a sandbox it also takes a pull request that is merged, as this PC heard it.
    fn tidy(&mut self) {
        for at in 0..self.sessions.len() {
            let site = self.site(at);
            let r = &mut self.sessions[at];
            let made = r.record.worktree.as_ref().filter(|_| r.is_done());
            let made = made.filter(|w| !site.is_removed(&r.record, w));
            let pull = r.record.session.pull.as_ref();
            let merged = pull.is_some_and(|p| p.state == Some(PullState::Merged));
            let may = merged || !r.record.session.runs_in.is_sandbox();
            let Some(w) = made.filter(|_| may).cloned() else {
                continue;
            };
            r.busy = true;
            let (id, queue) = (r.record.session.id.clone(), self.queue.clone());
            std::thread::spawn(move || {
                let _ = queue.send(Message::Removed(id, site.remove_if_merged(&w)));
            });
        }
    }

    fn handle(&mut self, message: Message) {
        match message {
            Message::Ask(Request::FromTerminal { session }, reply) => {
                if let Err(e) = self.look(&session, &reply) {
                    let _ = reply.send(Err(e));
                }
            }
            Message::Looked(id, open, reply) => {
                let back = self
                    .find(&id)
                    .and_then(|at| self.take_from_terminal(at, open));
                let _ = reply.send(back.map(|()| None));
            }
            Message::Ask(Request::Sandboxes { folders }, reply) => match &self.config.sandboxes {
                Some(s) => {
                    let sbx = s.sbx.clone();
                    std::thread::spawn(move || {
                        let found = serde_json::to_string(&that_fit(&sbx, folders));
                        let _ = reply.send(found.map(Some).map_err(|e| e.to_string()));
                    });
                }
                None => drop(reply.send(Err(NO_SBX.into()))),
            },
            // Slack may take its time, so its own thread answers.
            Message::Ask(Request::Slack { keys }, reply) => {
                let _ = self.slack.send(slack::News::Keys(keys, reply));
            }
            Message::Ask(Request::TrySlack, reply) => {
                let _ = self.slack.send(slack::News::Try(reply));
            }
            Message::Slack(going) => {
                if going.bad && going != self.going {
                    self.log.note(&format!("Slack: {}", going.text));
                }
                self.going = going.clone();
                self.tell(&Update::Slack { going });
            }
            Message::Ask(request, reply) => {
                let outcome = self.ask(request);
                // Nobody may be waiting for it any more, which is fine.
                let _ = reply.send(outcome);
            }
            Message::Subscribe(mut window) => {
                let commands = self.sessions.iter().filter(|r| !r.commands.is_empty());
                let mut commands = commands.map(Run::told_commands);
                let account = self.account.clone();
                if (account == Account::default() || window(&Update::Account { account }))
                    && window(&self.told_settings())
                    && (self.config.sandboxes.is_none() || window(&Update::Sandboxes))
                    && window(&Update::Slack {
                        going: self.going.clone(),
                    })
                    && self.sessions.iter().all(|r| window(&r.whole()))
                    && (self.archived.is_empty() || window(&self.told_archived()))
                    && window(&Update::All)
                    && commands.all(|c| window(&c))
                    && (!self.quitting || window(&Update::Ending))
                {
                    self.windows.push(window);
                }
            }
            Message::Role(token, reply) => {
                let at = self.with_token(&token);
                let _ = reply.send(at.map(|at| self.sessions[at].record.session.role));
            }
            Message::Tool(token, call, reply) => self.called(token, call, None, reply),
            Message::Fits(token, call, found, ends, reply) => {
                let me = self.with_token(&token).map(|me| &self.sessions[me]);
                // It may also have called after it was asked to stop.
                let stops = |r: &Run| r.process.as_ref().is_some_and(Process::is_stopping);
                if me.is_some_and(|r| r.ends == ends && !stops(r)) && !self.quitting {
                    self.called(token, call, Some(found), reply);
                } else {
                    // The person may have ended the turn to stop just this.
                    let text = "The call was cut off, so nothing has started.";
                    let _ = reply.send(Err(text.into()));
                }
            }
            Message::Made(id, made) => {
                if let Ok(at) = self.find(&id) {
                    self.worktree_made(at, made);
                }
            }
            Message::Settled(id, conversation, settled) => {
                if let Ok(at) = self.find(&id) {
                    self.settled(at, &conversation, settled);
                }
            }
            Message::Removed(id, removed) => {
                if let Ok(at) = self.find(&id) {
                    self.sessions[at].busy = false;
                    match removed {
                        Ok(true) => {
                            let r = &mut self.sessions[at].record;
                            r.worktree_removed = r.session.runs_in.is_sandbox();
                            self.save(at);
                            self.note(at, "is merged, so its worktree is removed");
                        }
                        Ok(false) => {}
                        // What git says can have the person's own words in it.
                        Err(_) => self.note(at, "has a worktree that could not be removed"),
                    }
                }
            }
            Message::Packed(id, file, packed) => self.packed(&id, &file, packed),
            Message::Unpacked(file, ids) => self.unpacked(&file, ids),
            Message::Pulls(all) => {
                self.asks_pulls = false;
                for (id, url, state) in all {
                    self.pull_is(&id, &url, state);
                }
            }
            Message::Output(id, number, output) => {
                if let Ok(at) = self.find(&id)
                    && self.sessions[at].number == number
                {
                    match output {
                        Output::Line(v) => self.line(at, &v),
                        Output::Left { why, by_app } => {
                            self.sandbox_is_seen_to(at, why, by_app);
                        }
                        Output::Ended { why, by_app, after } => {
                            self.sandbox_left(at, after);
                            self.ended(at, &why, by_app);
                        }
                    }
                }
            }
        }
    }

    fn ask(&mut self, request: Request) -> Outcome {
        match request {
            Request::Create(new) => return self.create(new, None).map(Some),
            Request::Send {
                session,
                text,
                pictures,
            } => {
                let at = self.find(&session)?;
                if is_clear(&text, &self.sessions[at].commands) {
                    if !pictures.is_empty() {
                        return Err(
                            "Remove the pictures first, or send them without /clear.".into()
                        );
                    }
                    self.clear(at)?;
                    return Ok(None);
                }
                self.are_there(&pictures)?;
                let mut direct = text.clone();
                if !pictures.is_empty() {
                    let with = pictures::count(pictures.len());
                    direct = format!("{direct}\n({with})").trim_start().into();
                }
                self.send(at, Kind::User, Said::new(text, pictures))?;
                if self.sessions[at].is_child() {
                    let record = &mut self.sessions[at].record;
                    record.direct.push(direct);
                    record.figures.count(|c| c.direct += 1);
                    self.save(at);
                }
                self.pass_on_reports(at);
            }
            Request::Answer {
                session,
                need,
                answer,
                pictures,
            } => {
                let at = self.find(&session)?;
                self.are_there(&pictures)?;
                self.answer(at, &need, &answer, pictures)?;
            }
            Request::Configure {
                session,
                setup,
                for_sessions,
            } => {
                let at = self.find(&session)?;
                self.configure(at, setup, for_sessions)?;
            }
            Request::Repos { session, repos } => {
                let at = self.find(&session)?;
                self.set_repos(at, repos)?;
            }
            Request::Place {
                session,
                item,
                place,
            } => {
                let at = self.find(&session)?;
                self.choose_place(at, item.as_deref(), place)?;
            }
            Request::Go {
                session,
                answers,
                pictures,
            } => {
                let at = self.find(&session)?;
                self.are_there(&pictures)?;
                self.go(at, &answers, pictures)?;
            }
            Request::Early { session, item } => {
                let at = self.find(&session)?;
                self.start_early(at, &item)?;
            }
            Request::Seen { session } => {
                let at = self.find(&session)?;
                if let Some(r) = &mut self.sessions[at].record.session.reported {
                    r.seen = true;
                }
                self.changed(at);
            }
            Request::Look => {
                // Not again for someone who goes back and forth.
                if self.looked.is_none_or(|l| l.elapsed() > LOOK_AGE) {
                    self.looked = Some(Instant::now());
                    self.sessions.iter_mut().for_each(|r| r.pull_asked = None);
                }
            }
            Request::Note { session, note } => {
                let at = self.find(&session)?;
                let note = notes::Note {
                    at: now() / 1_000_000,
                    ..note
                };
                notes::write(&mut self.sessions[at].record.session.notes, note)?;
                self.changed(at);
            }
            Request::Afresh { session, go } => {
                let at = self.find(&session)?;
                let on_its_way = self.sessions[at].record.in_turn;
                let session = &mut self.sessions[at].record.session;
                if !go {
                    session.fresh = false;
                    self.changed(at);
                } else if session.can_start_afresh() && !on_its_way {
                    self.start_afresh(at, Afresh::default())?;
                } else {
                    return Err("Wait until the orchestrator has gone through its notes.".into());
                }
            }
            Request::Open { session } => {
                let at = self.find(&session)?;
                self.tell_conversation(at);
            }
            Request::Earlier { session, which } => {
                let items = self.store.earlier(&session, which);
                let items = items.map_err(|e| format!("It could not be read: {e}"))?;
                let items = serde_json::to_string(&items).map_err(|e| e.to_string())?;
                return Ok(Some(items));
            }
            Request::Search { session, words } => {
                let at = self.find(&session)?;
                let most = Most {
                    hits: 30,
                    skip: 0,
                    letters: 240,
                };
                let found = search(self.earlier(at).into_iter(), &words, &most);
                let found = serde_json::to_string(&found).map_err(|e| e.to_string())?;
                return Ok(Some(found));
            }
            Request::Rename { session, name } => {
                let at = self.find(&session)?;
                self.rename(at, &name)?;
            }
            Request::PutAway { session, away } => {
                let at = self.find(&session)?;
                self.put_away(at, away)?;
            }
            Request::Archive { session } => {
                let at = self.find(&session)?;
                self.pack(at)?;
            }
            Request::BringBack { file } => self.bring_back(&file)?,
            Request::Interrupt { session } => {
                let at = self.find(&session)?;
                self.interrupt(at);
            }
            Request::Stop { session } => {
                let at = self.find(&session)?;
                self.stop(at);
            }
            Request::Wake { session } => {
                let at = self.find(&session)?;
                self.wake(at)?;
            }
            Request::ToTerminal { session } => {
                let at = self.find(&session)?;
                return self.leave_to_terminal(at).map(Some);
            }
            Request::Asks { session, asks } => {
                let at = self.find(&session)?;
                self.choose_asks(at, asks)?;
            }
            // These take too long for this thread, so `handle` has them.
            Request::FromTerminal { .. }
            | Request::Sandboxes { .. }
            | Request::Slack { .. }
            | Request::TrySlack => {}
            Request::Settings { settings } => self.set_settings(settings)?,
            Request::Ping => {}
            Request::Quit => {
                self.log.note("hub is ending");
                // First, so that nothing is started for what this gives: orchestrators hear of it from the next hub.
                self.quitting = true;
                (0..self.sessions.len()).for_each(|at| self.give_up_sandbox(at));
                self.tell(&Update::Ending);
                (0..self.sessions.len()).for_each(|at| self.stop(at));
            }
        }
        Ok(None)
    }

    /// Whether the window's names of pictures lead to files in their folder.
    fn are_there(&self, pictures: &[String]) -> Answer<()> {
        let folder = pictures::folder_in(&self.config.data);
        let there = |p: &String| pictures::type_of(p).is_some() && folder.join(p).is_file();
        match pictures.iter().all(there) {
            true => Ok(()),
            false => Err("A picture is gone. Remove it and paste it again.".into()),
        }
    }

    fn find(&self, id: &str) -> Answer<usize> {
        let at = self.sessions.iter().position(|r| r.record.session.id == id);
        at.ok_or("There is no such session.".into())
    }

    fn tell(&mut self, update: &Update) {
        self.windows.retain_mut(|w| w(update));
    }

    /// Something other than the conversation changed.
    fn changed(&mut self, at: usize) {
        self.follow_items(at);
        self.save(at);
        let session = self.sessions[at].told();
        self.tell(&Update::Changed { session });
    }

    fn save(&mut self, at: usize) {
        let record = &mut self.sessions[at].record;
        record.figures.follow(&record.session, now());
        if let Err(e) = self.store.save(&self.sessions[at].record) {
            self.note(at, &format!("could not be saved: {e}"));
        }
    }

    /// Take over what the last hub left.
    fn load(&mut self) {
        let settings = self.store.settings().map_err(|e| e.to_string());
        match settings.and_then(|s| check_settings(&s).map(|()| s)) {
            Ok(s) => self.settings = s,
            Err(_) => self
                .log
                .note("settings.json can't be used, so the usual ones are"),
        }
        let mut problems = self.archive.recover();
        let (archived, unread) = self.archive.list();
        self.archived = archived;
        if unread > 0 {
            problems.push(format!("archives that could not be read: {unread}"));
        }
        let (found, more) = self.store.load();
        problems.extend(more);
        for p in problems {
            self.log.note(&p);
        }
        for record in found {
            self.take_in(record);
        }
        let n = self.sessions.len();
        self.log.note(&format!("sessions found: {n}"));
        for at in 0..n {
            self.follow_plan(at);
            self.follow_items(at);
        }
    }

    /// Have a session that is on disk among the others.
    fn take_in(&mut self, mut record: Record) {
        record.session.needs.clear();
        if record.session.state != State::Terminal {
            record.session.state = State::Stopped;
        }
        bring_up_to_date(&mut record);
        // An earlier hub didn't keep it. What it was told then isn't known, so only what changes from now on is news.
        if record.session.role == Role::Orchestrator && !record.begun_there {
            let now = || Known::now(&record.session);
            record.known.get_or_insert_with(now);
        }
        record.figures.called_off(&record.session);
        // The last hub was killed, and nobody knows when.
        record.figures.needs_no_place();
        // An earlier hub didn't write it down.
        record.gate_from = record.gate_from.max(record.transcript_length);
        let id = &record.session.id;
        let commands = self.store.commands(id);
        let last = self.store.last_of(id, 1).first().map(|i| i.kind);
        self.sessions.push(Run {
            commands,
            last,
            ..Run::new(record)
        });
    }

    /// Go on with what the last hub's end cut off, so that nobody has to notice and ask.
    fn go_on(&mut self) {
        for at in 0..self.sessions.len() {
            let record = &mut self.sessions[at].record;
            let was_awake = std::mem::take(&mut record.running.awake);
            if record.session.state == State::Terminal {
                continue;
            }
            if !record.in_turn {
                record.figures.turn_over();
                if was_awake {
                    self.wait_on(at);
                }
                continue;
            }
            let in_line = record.in_line;
            if !in_line && record.resumed >= TRIES {
                self.note(at, "was cut off too many times in a row");
                let record = &mut self.sessions[at].record;
                record.in_turn = false;
                record.figures.turn_over();
                self.had_an_error(at, Failure::Restarts);
                let why = format!(
                    "The hub has ended {TRIES} times in the middle of this turn, so it isn't tried again by itself. \
                     Write something to go on."
                );
                self.add(
                    at,
                    vec![Item::new(Kind::Error, "The work was cut off", why)],
                );
                continue;
            }
            let what = match in_line {
                true => "has messages that were in line",
                false => "goes on with a turn that was cut off",
            };
            self.note(at, what);
            let r = &mut self.sessions[at];
            (r.cut_off, r.urgent) = (true, !r.is_child());
            self.set_state(at, State::Queued);
            if in_line && was_awake {
                // It was to get its process back for a timer when the message came.
                self.wait_on(at);
            }
        }
        // What came for an orchestrator while the last hub was ending, or couldn't reach it.
        for at in 0..self.sessions.len() {
            let session = &self.sessions[at].record.session;
            if session.state != State::Terminal && !session.put_away {
                self.pass_on_reports(at);
            }
        }
    }

    /// Session `at` was in no turn when the last hub ended. It may have waited for something of its own.
    fn wait_on(&mut self, at: usize) {
        let running = &self.sessions[at].record.running;
        if running.has_lost(now() / 1000) {
            self.note(at, "waited for something that has ended, and is told");
            if let Err(e) = self.send(at, Kind::Report, LOST) {
                self.could_not_start(at, &e);
            }
        } else if !running.is_empty() {
            // Claude Code sets its timers again, and there is nothing to say.
            self.note(at, "has timers, so its process starts again");
            let r = &mut self.sessions[at];
            r.urgent = !r.is_child();
            // Still so if this hub ends before it is its turn.
            r.record.running.awake = true;
            self.set_state(at, State::Queued);
        }
    }

    /// Give a process everything that waits for it.
    fn hand_over(&mut self, at: usize) {
        let r = &mut self.sessions[at];
        let known = r.untouched.take();
        r.urgent = false;
        let waiting = std::mem::take(&mut r.waiting);
        let in_line = std::mem::take(&mut r.record.in_line);
        let cut_off = std::mem::take(&mut r.cut_off) && !in_line;
        let before = r.record.unanswered.len().saturating_sub(waiting.len());
        // What an earlier process was sent and never gave to Claude. A process that runs already has it.
        let mut texts = match known {
            Some(_) => r.record.unanswered[..before].to_vec(),
            None => vec![],
        };
        texts.retain(|t| t.text != CUT_OFF);
        if known == Some(true) {
            self.leave_out_given(at, &mut texts);
        }
        if cut_off {
            self.sessions[at].record.resumed += 1;
            self.sessions[at].record.figures.went_on();
            if known == Some(true) {
                texts.insert(0, CUT_OFF.into());
                self.add(at, vec![Item::new(Kind::Report, "", CUT_OFF)]);
            }
        }
        texts.extend(waiting);
        // It may have been stopped before it got its brief.
        let record = &self.sessions[at].record;
        let brief = &record.brief;
        let given = || self.given(at).iter().any(|g| g.ends_with(brief));
        if (known == Some(false) || known.is_some() && record.begun_there && !given())
            && !brief.is_empty()
            && !texts.iter().any(|t| t.text.ends_with(brief))
        {
            texts.insert(0, self.brief_for(at));
        }
        if known.is_some() {
            texts = texts.into_iter().map(Said::with_id).collect();
            self.sessions[at].record.unanswered = texts.clone();
            self.save(at);
        }
        self.add_news(at, &mut texts);
        if !texts.is_empty() {
            // From here on the transcript in the sandbox has more.
            self.sessions[at].copied = None;
        }
        texts.iter().for_each(|t| self.say(at, t));
        if self.sessions[at].record.session.needs.is_empty() {
            let nothing = texts.is_empty();
            self.set_state(at, if nothing { State::Idle } else { State::Working });
        }
    }

    /// Take out the messages that Claude's transcript has. A message that it doesn't have is sent again, also when Claude
    /// Code had begun with it: then nothing has come of it, and the conversation goes on from the transcript.
    fn leave_out_given(&self, at: usize, texts: &mut Vec<Said>) {
        if texts.is_empty() {
            return;
        }
        // When it isn't known, they are looked at again before the next process gets them.
        let Ok(Some(transcript)) = self.transcript(at) else {
            return;
        };
        let ids = transcript.ids();
        texts.retain(|t| !ids.contains(&t.id));
        // An older hub sent them without.
        let (mut old, new): (Vec<_>, Vec<_>) = texts.drain(..).partition(|t| t.id.is_empty());
        if !old.is_empty() {
            // The newest first, since the same may have been said before.
            for g in transcript.messages().iter().rev() {
                let sent: Vec<&str> = old.iter().map(|t| t.text.as_str()).collect();
                old.drain(made_of(g, &sent));
            }
        }
        texts.extend(old.into_iter().chain(new));
    }

    /// Have the first of these messages tell an orchestrator what the person has changed in its notes and folders. It
    /// comes last in the message, since one that begins with the hub's mark is never the person's.
    fn add_news(&mut self, at: usize, texts: &mut [Said]) {
        let record = &self.sessions[at].record;
        let now = Known::now(&record.session);
        let Some(text) = record.known.as_ref().and_then(|k| k.news(&now)) else {
            return;
        };
        // What is added to a command would be its arguments, and a picture alone would look like the hub's.
        let fits = |t: &&mut Said| !is_command(&t.text) && !t.text.trim().is_empty();
        let Some(said) = texts.iter_mut().find(fits) else {
            return;
        };
        let after = self.given(at).len();
        let record = &mut self.sessions[at].record;
        let old = said.clone();
        said.text = format!("{}\n\n{text}", old.text.trim_end());
        // So that the next hub sends the same if Claude never got it.
        if let Some(u) = record.unanswered.iter_mut().find(|u| **u == old) {
            *u = said.clone();
        }
        let before = record.known.replace(now).unwrap_or_default();
        record.telling.push(Telling {
            text: text.clone(),
            after,
            before,
        });
        self.save(at);
        self.add(at, vec![Item::new(Kind::Report, "", text)]);
    }

    /// What an orchestrator was told of such changes that Claude hasn't written down yet, the oldest first.
    fn on_its_way(&self, at: usize) -> Vec<Telling> {
        let record = &self.sessions[at].record;
        if record.telling.is_empty() {
            return vec![];
        }
        // Which message, and how far into it, since Claude Code makes one of those that wait at the same time.
        let (given, mut from) = (self.given(at), (0, 0));
        for (i, t) in record.telling.iter().enumerate() {
            from = from.max((t.after, 0));
            let place = given.iter().enumerate().skip(from.0).find_map(|(n, g)| {
                let begin = if n == from.0 { from.1 } else { 0 };
                let found = g[begin..].find(&t.text)?;
                Some((n, begin + found + t.text.len()))
            });
            let Some(place) = place else {
                return record.telling[i..].to_vec();
            };
            from = place;
        }
        vec![]
    }

    /// The messages that Claude has written down.
    fn given(&self, at: usize) -> Vec<String> {
        let transcript = self.transcript(at).ok().flatten();
        transcript.map_or(vec![], |t| t.messages())
    }

    /// An orchestrator's process starts. A new conversation is given its notes and folders as they are. One that Claude
    /// has from before keeps those that it began with. What never reached it is taken back, and is news again.
    fn recall(&mut self, at: usize, resume: bool) {
        let lost = self.take_back_news(at);
        let r = &mut self.sessions[at];
        r.began_with = r.record.session.repos.clone();
        if r.is_child() {
            return;
        }
        let record = &mut r.record;
        if !resume || record.begun_there && record.known.is_none() {
            record.known = Some(Known::now(&record.session));
        } else if let Some(first) = lost.into_iter().next() {
            record.known = Some(first.before);
        }
        self.save(at);
    }

    /// Take what never reached Claude of such changes out of the messages that are sent again. By then something else may
    /// be true.
    fn take_back_news(&mut self, at: usize) -> Vec<Telling> {
        let lost = self.on_its_way(at);
        let record = &mut self.sessions[at].record;
        record.telling.clear();
        for said in &mut record.unanswered {
            for t in &lost {
                if let Some(own) = said.text.strip_suffix(&t.text) {
                    said.text = own.trim_end().into();
                }
            }
        }
        lost
    }

    fn brief_for(&self, at: usize) -> Said {
        let record = &self.sessions[at].record;
        let parent = record
            .session
            .parent
            .as_ref()
            .and_then(|p| self.find(p).ok());
        let from = parent.map_or("", |p| &self.sessions[p].record.session.name);
        let Said { text, pictures, .. } = &record.passed;
        let text = format!(
            "{text}{MARK} Brief from the orchestrator {from}:\n\n{}",
            record.brief
        );
        Said::new(text, pictures.clone())
    }

    /// Give a session's process a message. The files are read here, so that no picture stays in memory.
    fn say(&mut self, at: usize, said: &Said) {
        let mut content = vec![];
        for p in &said.pictures {
            let file = pictures::folder_in(&self.config.data).join(p);
            match (pictures::type_of(p), std::fs::read(file)) {
                (Some(kind), Ok(bytes)) => content.push(json!({"type":"image","source":
                    {"type":"base64","media_type":kind,"data":BASE64_STANDARD.encode(bytes)}})),
                _ => self.note(at, "did not get a picture, since its file is gone"),
            }
        }
        let content = match content.is_empty() {
            true => json!(said.text),
            false => {
                // The text comes last, where Claude Code looks for a command.
                if !said.text.is_empty() {
                    content.push(json!({"type":"text","text":said.text}));
                }
                json!(content)
            }
        };
        self.sessions[at].write(
            &json!({"type":"user","uuid":said.id,"message":{"role":"user","content":content}}),
        );
    }

    /// Where a session runs.
    fn place(&self, at: usize) -> Place {
        match &self.sessions[at].record.session.runs_in {
            Place::ThisPc if self.as_in_a_sandbox => Place::AsInASandbox,
            place => place.clone(),
        }
    }

    /// How things are done there.
    fn site(&self, at: usize) -> Site {
        let own = self.store.folder_of(&self.sessions[at].record.session.id);
        Site::of(self.place(at), &self.config, &own)
    }

    /// Of the conversation that the session has now. `None` when Claude has none.
    fn transcript(&self, at: usize) -> Result<Option<Transcript>, NotKnown> {
        let r = &self.sessions[at];
        let conversation = r.record.conversation();
        let transcript = self.site(at).transcript(conversation);
        if !r.record.session.runs_in.is_sandbox() {
            return Ok(transcript);
        }
        match &r.copied {
            Some((of, ids)) if of == conversation => {
                Ok(transcript.map(|t| t.with_ids(ids.clone())))
            }
            _ => Err(NotKnown),
        }
    }

    fn set_state(&mut self, at: usize, state: State) {
        self.sessions[at].quiet_since = Instant::now();
        if self.sessions[at].record.session.state != state {
            self.sessions[at].record.session.state = state;
            self.changed(at);
        }
    }

    fn add(&mut self, at: usize, mut items: Vec<Item>) {
        if items.is_empty() {
            return;
        }
        // What comes from a transcript has its time already.
        for i in items.iter_mut().filter(|i| i.at == 0) {
            i.at = now() / 1_000_000;
        }
        let r = &mut self.sessions[at];
        r.last = items.last().map(|i| match i.is_explained() {
            true => Kind::Note,
            false => i.kind,
        });
        r.live.clear();
        let id = r.record.session.id.clone();
        if let Err(e) = self.store.append(&id, &items) {
            self.note(at, &format!("conversation could not be saved: {e}"));
        }
        self.tell(&Update::Items { id, items });
    }

    /// A line about a session in the log. The name is the person's own words, so the id has to do.
    fn note(&mut self, at: usize, what: &str) {
        let s = &self.sessions[at].record.session;
        let what = format!("{:?} {}: {what}", s.role, &s.id[..8]).to_lowercase();
        self.log.note(&what);
    }

    /// In the sandbox with this name, if there is one.
    fn create(&mut self, new: NewSession, sandbox: Option<String>) -> Answer<String> {
        let name = check_name(&new.name)?;
        are_there([&new.folder])?;
        check_setups(&new.setup, new.for_sessions.as_ref())?;
        if let Some(p) = &new.parent {
            self.find(p)?;
        }
        self.may_choose(new.role, new.deliveries_in)?;
        let (id, created) = (Uuid::new_v4().to_string(), now());
        let for_all = self.config.sandboxes.as_ref();
        let sandbox = sandbox.or_else(|| for_all?.for_sessions.clone());
        let runs_in = match sandbox.filter(|_| new.role != Role::Orchestrator) {
            Some(name) => Place::Sandbox(name),
            None => Place::ThisPc,
        };
        let mut record = Record {
            version: 0,
            created,
            session: Session {
                id: id.clone(),
                name: name.into(),
                role: new.role,
                parent: new.parent,
                folder: new.folder,
                repos: vec![],
                runs_in,
                setup: new.setup,
                for_sessions: new.for_sessions,
                deliveries_in: new.deliveries_in,
                asks: new.asks,
                items_in: BTreeMap::new(),
                actual: None,
                state: State::Stopped,
                under_way: false,
                used: Default::default(),
                reported: None,
                pull: None,
                plan: None,
                item: None,
                steps: vec![],
                notes: vec![],
                fresh: false,
                earlier: vec![],
                questions: vec![],
                put_away: false,
                needs: vec![],
            },
            worktree: None,
            worktree_removed: false,
            brief: new.brief,
            passed: Said::default(),
            owes: false,
            direct: vec![],
            reports: vec![],
            in_turn: false,
            in_line: false,
            unanswered: vec![],
            resumed: 0,
            conversation: None,
            transcript_length: 0,
            gate_from: 0,
            gate_later: vec![],
            steps_in: None,
            begun_there: false,
            unheard: vec![],
            known: None,
            telling: vec![],
            running: Running::default(),
            figures: Figures::of(new.role, created),
            item_waits: BTreeMap::new(),
        };
        record.version = version_for(&record.session);
        let saved = self.store.save(&record);
        saved.map_err(|e| format!("The session could not be saved: {e}"))?;
        let run = Run::new(record);
        self.tell(&run.whole());
        self.sessions.push(run);
        self.note(self.sessions.len() - 1, "created");
        Ok(id)
    }

    /// From the person, or passed on by the hub when `kind` is a report.
    fn send(&mut self, at: usize, kind: Kind, said: impl Into<Said>) -> Answer<()> {
        self.send_answers(at, kind, said.into(), vec![])
    }

    /// `asked` are the questions in the text, which are Claude's own.
    fn send_answers(
        &mut self,
        at: usize,
        kind: Kind,
        said: Said,
        asked: Vec<String>,
    ) -> Answer<()> {
        if self.quitting {
            return Err("The hub is ending.".into());
        }
        if said.text.trim().is_empty() && said.pictures.is_empty() {
            return Err("There is nothing to send.".into());
        }
        if self.sessions[at].record.session.state == State::Terminal {
            return Err("The session is open in a terminal.".into());
        }
        let r = &mut self.sessions[at];
        let running = r.process.as_ref().is_some_and(|p| !p.is_stopping());
        r.urgent |= !running && (kind == Kind::User || !r.is_child());
        let ready = !running && r.urgent && r.process.is_none() && !r.busy;
        let launched = if ready && !self.needs_worktree(at) && !self.needs_settling(at) {
            // At once, so that the person hears of it if it can't be done.
            self.launch(at)?;
            true
        } else {
            false
        };
        let record = &mut self.sessions[at].record;
        if !std::mem::replace(&mut record.in_turn, true) {
            record.in_line = !running && !launched;
        }
        record.session.put_away = false;
        record.figures.goes_on();
        let plan = record.session.plan.as_mut();
        if let Some(gate) = plan.and_then(|p| p.gate.as_mut())
            && kind == Kind::User
        {
            gate.heard = true;
        }
        let said = said.with_id();
        record.unanswered.push(said.clone());
        self.sessions[at].waiting.push(said.clone());
        self.save(at);
        let item = Item {
            asked,
            pictures: said.pictures,
            ..Item::new(kind, "", said.text)
        };
        self.add(at, vec![item]);
        if running || launched {
            self.hand_over(at);
        } else {
            self.set_state(at, State::Queued);
        }
        Ok(())
    }

    /// The person wants to start afresh. An orchestrator goes through its notes first.
    fn clear(&mut self, at: usize) -> Answer<()> {
        let r = &self.sessions[at];
        let resting = matches!(r.record.session.state, State::Idle | State::Stopped);
        // Between two turns a message may be on its way to Claude.
        if !resting || r.in_turn() || !r.waiting.is_empty() || r.busy {
            return Err("Wait until the turn has ended, and clear it then.".into());
        }
        if r.last.is_none() {
            return Err("There is nothing to clear yet.".into());
        }
        if r.is_child() {
            if r.process.is_none() && self.transcript(at).is_err() {
                // Or the new conversation could get what Claude got in this one, and something that is left of this one
                // could go on beside it.
                self.sessions[at].clears = true;
                self.settle(at);
                return Ok(());
            }
            return self.start_afresh(at, Afresh::default());
        }
        if self.quitting {
            return Err("The hub is ending.".into());
        }
        if r.process.is_none() {
            // Nothing is let go of when it can't start.
            self.launch(at)?;
        }
        // Or Claude would be told to go on with it first.
        self.sessions[at].drop_cut_off();
        self.let_go(at);
        self.sessions[at].record.session.fresh = true;
        let sent = self.send(at, Kind::Report, TIDY);
        if sent.is_err() {
            self.sessions[at].record.session.fresh = false;
        }
        sent
    }

    /// Put the conversation aside and begin a new one. The next message starts it, and a session that an orchestrator
    /// started gets its brief again with it.
    fn start_afresh(&mut self, at: usize, new: Afresh) -> Answer<()> {
        let id = self.sessions[at].record.session.id.clone();
        let items = self.store.conversation(&id);
        let n = self.store.put_aside(&id);
        let n = n.map_err(|e| format!("The conversation could not be put aside: {e}"))?;
        self.sleep(at, "starts afresh, so its process ends");
        // Whether Claude has them is only in the transcript of the conversation that ends here.
        self.take_back_news(at);
        let mut kept = std::mem::take(&mut self.sessions[at].record.unanswered);
        kept.retain(|m| m.text != LOST && !is_of_the_moment(&m.text));
        self.leave_out_given(at, &mut kept);
        let let_go = leave_out_the_persons(&mut kept, self.transcript(at).is_ok());
        let r = &mut self.sessions[at];
        r.record.unanswered = kept;
        let times = items.iter().map(|i| i.at);
        let from = times.filter(|t| *t > 0).min().unwrap_or(0);
        r.last = None;
        r.live.clear();
        r.record.running = Running::default();
        // All at once, so that a hub that ends here doesn't leave the next one with half of it.
        r.record.conversation = Some(new.conversation);
        r.settled = false;
        r.record.transcript_length = 0;
        r.record.begun_there = new.begun_there;
        r.record.known = None;
        r.record.in_turn = false;
        r.drop_cut_off();
        let to = now() / 1_000_000;
        let session = &mut r.record.session;
        session.earlier.push(Earlier { n, from, to });
        if !new.keeps_steps {
            session.steps.clear();
        }
        session.fresh = false;
        self.save(at);
        let whole = self.sessions[at].whole();
        self.tell(&whole);
        self.tell_conversation(at);
        let session = &self.sessions[at].record.session;
        let said = match (session.role, session.notes.len()) {
            (Role::Orchestrator, 0) => {
                "Started afresh. The orchestrator has no notes from before.".into()
            }
            (Role::Orchestrator, 1) => "Started afresh with 1 note from before.".into(),
            (Role::Orchestrator, n) => format!("Started afresh with {n} notes from before."),
            _ => "Started afresh. It gets its brief again with the next message.".to_string(),
        };
        let said = Item::new(Kind::Note, "", said);
        self.add(at, [said].into_iter().chain(let_go).collect());
        Ok(())
    }

    /// The repositories besides its own folder.
    fn set_repos(&mut self, at: usize, repos: Vec<PathBuf>) -> Answer<()> {
        if self.sessions[at].is_child() {
            return Err("Only an orchestrator has several repositories.".into());
        }
        are_there(&repos)?;
        let r = &mut self.sessions[at];
        r.record.session.repos = repos;
        // Claude Code only takes them when it starts.
        r.outdated = r.process.is_some();
        self.changed(at);
        Ok(())
    }

    /// The person chooses where an orchestrator's deliveries run, or the one for this item in its plan.
    fn choose_place(&mut self, at: usize, item: Option<&str>, to: Where) -> Answer<()> {
        self.may_choose(self.sessions[at].record.session.role, to)?;
        let record = &mut self.sessions[at].record;
        let plan = record.session.plan.as_ref().filter(|p| !p.over);
        let is_there = |key: &str| plan.is_some_and(|p| p.item(key).is_some());
        match item {
            Some(key) if !to.is_this_pc() && !is_there(key) => {
                return Err("The plan has changed meanwhile.".into());
            }
            Some(_) => {}
            // Nobody sees those of other items, so they would come back as a surprise.
            None => {
                let mut kept = std::mem::take(&mut record.session.items_in);
                kept.retain(|key, _| is_there(key));
                record.session.items_in = kept;
            }
        }
        record.session.deliver_in(item, to);
        record.version = version_for(&record.session);
        self.changed(at);
        Ok(())
    }

    fn may_choose(&self, role: Role, to: Where) -> Answer<()> {
        if to.is_this_pc() {
            return Ok(());
        }
        if role != Role::Orchestrator {
            return Err("Only an orchestrator has deliveries.".into());
        }
        self.config
            .sandboxes
            .as_ref()
            .map(|_| ())
            .ok_or(NO_SBX.into())
    }

    /// The person agrees to the plan.
    fn go(&mut self, at: usize, answers: &[String], pictures: Vec<String>) -> Answer<()> {
        let plan = self.sessions[at].record.session.plan.as_ref();
        let gate = plan.and_then(|p| p.gate.as_ref());
        let gate = gate.ok_or("The plan doesn't wait for you any more.")?;
        let given = answers.iter().filter(|a| !a.trim().is_empty()).count();
        if given != gate.questions.len() || given != answers.len() {
            return Err("Answer every question in the plan first.".into());
        }
        let mut text = String::from("Go ahead with the plan.");
        for (question, answer) in gate.questions.iter().zip(answers) {
            text += &format!("\n\n{question}\n{}", answer.trim());
        }
        let asked = gate.questions.clone();
        self.send_answers(at, Kind::User, Said::new(text, pictures), asked)?;
        if let Some(plan) = &mut self.sessions[at].record.session.plan {
            plan.gate = None;
        }
        self.changed(at);
        Ok(())
    }

    /// The person answers what an orchestrator asked with its tool.
    fn answer_question(
        &mut self,
        at: usize,
        asked: &Question,
        answer: &Chosen,
        pictures: Vec<String>,
    ) -> Answer<()> {
        // The go for a plan is something else.
        let heard = |i: &mut Self| {
            let plan = i.sessions[at].record.session.plan.as_mut();
            plan.and_then(|p| p.gate.as_mut()).map(|g| g.heard)
        };
        let before = heard(self);
        match answer {
            Chosen::Choose(all) => {
                let answer = all.get(&asked.text).map_or("", |a| a.trim());
                if answer.is_empty() && pictures.is_empty() {
                    return Err("The answer doesn't fit what was asked.".into());
                }
                let text = with_answer(&asked.text, answer);
                let questions = vec![asked.text.clone()];
                self.send_answers(at, Kind::User, Said::new(text, pictures), questions)?;
            }
            Chosen::Refuse => {
                let text = format!(
                    "{MARK} The person chose not to answer your question {}. Go on without it, or ask in another way.",
                    asked.name
                );
                self.send(at, Kind::Report, text)?;
            }
            Chosen::Allow => return Err("The answer doesn't fit what was asked.".into()),
        }
        let session = &mut self.sessions[at].record.session;
        session.questions.retain(|q| q.id != asked.id);
        if let Some(gate) = session.plan.as_mut().and_then(|p| p.gate.as_mut()) {
            gate.heard = before.unwrap_or(gate.heard);
        }
        self.changed(at);
        Ok(())
    }

    /// The person doesn't want an item to wait for the ones before it. The orchestrator starts it, since it writes the
    /// brief.
    fn start_early(&mut self, at: usize, key: &str) -> Answer<()> {
        let plan = self.sessions[at].record.session.plan.as_ref();
        let plan = plan.filter(|p| !p.over && p.gate.is_none());
        let item = plan.and_then(|p| p.item(key));
        let (Some(plan), Some(item)) = (plan, item) else {
            return Err("The plan has changed meanwhile.".into());
        };
        let left = plan.waits_for(item, |k| self.is_finished(at, k)).join(", ");
        if left.is_empty() {
            return Err("It doesn't wait for anything any more.".into());
        }
        let title = &item.title;
        let text = format!("Start {key} now ({title}). It doesn't have to wait for {left}.");
        self.send(at, Kind::User, &text)?;
        if let Some(plan) = &mut self.sessions[at].record.session.plan {
            let same = plan.items.iter_mut().filter(|i| i.key() == key);
            same.for_each(|i| i.early = true);
        }
        self.changed(at);
        Ok(())
    }

    /// An orchestrator sets, changes or clears its plan.
    fn set_plan(&mut self, me: usize, input: &Value) -> Answer<String> {
        let mut new = match input["clear"] == true {
            true => None,
            false => Some(Plan::read(input)?),
        };
        let heard = self.heard_in_terminal(me);
        let old = self.sessions[me].record.session.plan.as_ref();
        let unheard = old.and_then(|p| p.gate.clone());
        let unheard = unheard.filter(|g| !g.heard && !heard);
        let first = unheard.is_none();
        let gate = new.as_mut().and_then(|p| p.gate.as_mut());
        let waits = gate.is_some();
        match (gate, unheard) {
            (Some(gate), old) => gate.since = old.map_or_else(now, |o| o.since),
            // Otherwise it could approve its own plan.
            (None, Some(_)) => {
                return Err("The plan waits for the person's go, and they haven't said anything yet. Until then \
                            keep waiting_for_go set."
                    .into());
            }
            (None, None) => {}
        }
        if new.is_none() {
            // What was done under it is still worth seeing. Without that there is nothing to keep.
            let old = self.sessions[me].record.session.plan.clone();
            let begun = |p: &Plan| p.items.iter().any(|i| self.is_taken(me, &i.key()));
            if let Some(old) = old.filter(begun) {
                self.sessions[me].record.session.plan = Some(Plan {
                    gate: None,
                    over: true,
                    ..old
                });
                self.changed(me);
                return Ok(
                    "The plan is over. The person sees how it went until you show a new one."
                        .into(),
                );
            }
        }
        let gone = new.is_none();
        // What the person has decided, which the orchestrator doesn't know how to say.
        let old = self.sessions[me].record.session.plan.as_ref();
        if let (Some(old), Some(new)) = (old.filter(|p| !p.over), &mut new) {
            for item in &mut new.items {
                item.early = old.item(&item.key()).is_some_and(|i| i.early);
            }
        }
        self.sessions[me].record.session.plan = new;
        if first && self.sessions[me].record.session.state == State::Terminal {
            let went = self.went(me).conversations.into_iter();
            let site = self.site(me);
            let length = |c: &str| site.transcript(c).map_or(0, |t| t.length());
            let mut lengths = went.map(|c| (length(&c), c));
            let own = lengths.next().map_or(0, |(length, _)| length);
            let later = lengths.map(|(length, c)| (c, length)).collect();
            let record = &mut self.sessions[me].record;
            (record.gate_from, record.gate_later) = (own, later);
        }
        // First, so that nothing seems to wait for an item whose delivery isn't known yet.
        self.follow_plan(me);
        self.changed(me);
        let there = self.in_sandbox_by_plan(me);
        let answer = if waits {
            "The person sees the plan. Deliveries can't start before their go, so end your turn. Their answer \
             arrives as a message."
        } else if gone {
            "The plan is removed."
        } else {
            "The plan is saved."
        };
        Ok(format!("{answer}{there}"))
    }

    /// What to tell orchestrator `me` of where the person wants the deliveries that its plan has left.
    fn in_sandbox_by_plan(&self, me: usize) -> String {
        let left = self.to_start(me);
        let there = left.iter().filter(|(_, there)| *there);
        let there: Vec<_> = there.map(|(key, _)| key.clone()).collect();
        in_plan(&there, left.len())
    }

    /// The items in orchestrator `me`'s plan that a delivery is still to start for, and whether the person wants it in
    /// a sandbox.
    fn to_start(&self, me: usize) -> Vec<(String, bool)> {
        let session = &self.sessions[me].record.session;
        let plan = session.plan.iter().filter(|p| !p.over);
        let items = plan.flat_map(|p| &p.items);
        let left = items.filter(|i| i.start != Start::Skip).map(|i| i.key());
        let left = left.filter(|key| self.is_to_start(me, key));
        let there = |key: &str| !session.delivers_in(Some(key)).is_this_pc();
        left.map(|key| (key.clone(), there(&key))).collect()
    }

    /// The sessions that orchestrator `me` has started.
    fn children(&self, me: usize) -> impl Iterator<Item = &Session> {
        let id = Some(&self.sessions[me].record.session.id);
        let all = self.sessions.iter().map(|r| &r.record.session);
        all.filter(move |s| s.parent.as_ref() == id)
    }

    fn is_finished(&self, me: usize, key: &str) -> bool {
        session::is_finished(self.children(me), key)
    }

    /// The last delivery that orchestrator `me` has started for an item.
    fn newest_for(&self, me: usize, key: &str) -> Option<&Run> {
        let id = Some(&self.sessions[me].record.session.id);
        let mut all = self.sessions.iter().rev().filter(|r| {
            let s = &r.record.session;
            s.role == Role::Delivery && s.parent.as_ref() == id && s.item.as_deref() == Some(key)
        });
        all.next()
    }

    /// Whether the next delivery for an item is still to be started.
    fn is_to_start(&self, me: usize, key: &str) -> bool {
        let newest = self.newest_for(me, key);
        newest.is_none_or(|r| !r.can_be_written_to() && !r.record.session.is_finished())
    }

    /// Why a delivery can't start for an item yet, in words for the orchestrator.
    fn may_start(&self, me: usize, plan: &Plan, item: &plan::Item) -> Result<(), No> {
        let key = item.key();
        let on = |key: &str| self.newest_for(me, key);
        if let Some(r) = on(&key).filter(|r| r.can_be_written_to()) {
            return refuse(
                Refusal::Taken,
                format!(
                    "Session {} already works on {key}. Write to it with message_session. If this is other work, leave \
                 item out and give it a name that doesn't begin with the item's.",
                    r.record.session.name
                ),
            );
        }
        let why = |key: &&str| {
            let Some(s) = on(key).map(|r| &r.record.session) else {
                return format!("{key}, which no delivery works on");
            };
            match s.pull.as_ref().and_then(|p| p.state) {
                Some(PullState::Open) => format!("{key}, whose pull request isn't merged"),
                Some(PullState::Closed) => {
                    format!("{key}, whose pull request was closed without being merged")
                }
                _ => format!("{key}, which session {} hasn't finished", s.name),
            }
        };
        let left = plan.waits_for(item, |k| self.is_finished(me, k));
        if left.is_empty() {
            return Ok(());
        }
        let left: Vec<_> = left.iter().map(why).collect();
        refuse(
            Refusal::Order,
            format!(
                "{key} waits for {}. You will hear when nothing is left. If it doesn't have to wait, or it was done outside \
             the app, change the item's after in the plan first.",
                left.join(", and for ")
            ),
        )
    }

    /// The items in orchestrator `me`'s plan that waited for session `at` and can start now.
    fn ready_after(&self, me: usize, at: usize) -> Vec<String> {
        let s = &self.sessions[at].record.session;
        let plan = self.sessions[me].record.session.plan.as_ref();
        let plan = plan.filter(|p| !p.over && p.gate.is_none());
        let (Some(plan), Some(own)) = (plan, &s.item) else {
            return vec![];
        };
        if !s.is_finished() {
            return vec![];
        }
        let ready = plan.items.iter().filter(|i| {
            i.after.contains(own)
                && matches!(i.start, Start::Now | Start::Later)
                && !self.is_taken(me, &i.key())
                && plan.waits_for(i, |k| self.is_finished(me, k)).is_empty()
        });
        ready.map(plan::Item::key).collect()
    }

    /// Whether one of orchestrator `me`'s sessions works on the item.
    fn is_taken(&self, me: usize, key: &str) -> bool {
        self.children(me).any(|s| s.item.as_deref() == Some(key))
    }

    /// A delivery may have been started before the plan, or without saying which item it is for. Its name can tell.
    fn follow_plan(&mut self, me: usize) {
        let plan = self.sessions[me].record.session.plan.clone();
        let Some(plan) = plan.filter(|p| !p.over) else {
            return;
        };
        let id = self.sessions[me].record.session.id.clone();
        let mut found = vec![];
        // The newest first, as the window has it when there have been several.
        for at in (0..self.sessions.len()).rev() {
            let s = &self.sessions[at].record.session;
            let has_one = s.item.as_ref().is_some_and(|i| plan.item(i).is_some());
            if s.parent.as_ref() != Some(&id) || s.role != Role::Delivery || has_one {
                continue;
            }
            let key = plan.named(&s.name).map(|i| i.key());
            if let Some(key) = key.filter(|k| !self.is_taken(me, k)) {
                self.sessions[at].record.session.item = Some(key);
                found.push(at);
            }
        }
        found.into_iter().for_each(|at| self.changed(at));
    }

    /// Session `at` has changed. See which items in its orchestrator's plan, or its own, wait for earlier ones, and count
    /// the waits that are over.
    fn follow_items(&mut self, at: usize) {
        let parent = self.sessions[at].record.session.parent.as_ref();
        let Some(me) = parent.map_or(Some(at), |p| self.find(p).ok()) else {
            return;
        };
        let record = &self.sessions[me].record;
        let plan = record.session.plan.as_ref();
        let plan = plan.filter(|p| !p.over && !record.session.put_away);
        if plan.is_none() && record.item_waits.is_empty() {
            return;
        }
        // One that says that it is done, while the hub asks if its pull request is merged.
        let id = Some(&record.session.id);
        let asks = |key: &str| {
            self.sessions.iter().any(|r| {
                let s = &r.record.session;
                let pull = s.pull.as_ref().filter(|p| p.state.is_none());
                let answered = r.pull_asked.is_some_and(|(_, failed)| failed);
                s.parent.as_ref() == id
                    && s.item.as_deref() == Some(key)
                    && pull.is_some()
                    && !answered
            })
        };
        let (mut waits, mut over) = (BTreeMap::new(), vec![]);
        for item in plan.iter().flat_map(|p| &p.items) {
            if !matches!(item.start, Start::Now | Start::Later) {
                continue;
            }
            let key = item.key();
            let plan = plan.expect("it has the item");
            let left = !plan.waits_for(item, |k| self.is_finished(me, k)).is_empty();
            let sure = |k: &str| self.is_finished(me, k) && !asks(k);
            let sure = plan.waits_for(item, sure).is_empty();
            let mut children = self.children(me);
            let built = children.any(|s| s.role == Role::Delivery && s.item.as_ref() == Some(&key));
            match record.item_waits.get(&key) {
                Some(since) if sure => over.push(since.clone()),
                Some(since) if !built => drop(waits.insert(key, since.clone())),
                // Until the go, it waits for that.
                None if left && !built && plan.gate.is_none() => {
                    waits.insert(key, record.figures.item_waits(now()));
                }
                _ => {}
            }
        }
        if waits == record.item_waits {
            return;
        }
        let record = &mut self.sessions[me].record;
        record.item_waits = waits;
        for since in over {
            record.figures.item_waited(&since, now());
        }
        self.save(me);
    }

    /// Its process hears of it at its next start.
    fn rename(&mut self, at: usize, name: &str) -> Answer<()> {
        // Others are found by their names, by their orchestrator and in its plan.
        if self.sessions[at].is_child() {
            return Err("Only an orchestrator can be renamed.".into());
        }
        self.sessions[at].record.session.name = check_name(name)?.into();
        self.changed(at);
        Ok(())
    }

    fn put_away(&mut self, at: usize, away: bool) -> Answer<()> {
        if self.sessions[at].is_child() {
            return Err("Only an orchestrator can be put away.".into());
        }
        self.sessions[at].record.session.put_away = away;
        self.changed(at);
        if away {
            let id = Some(self.sessions[at].record.session.id.clone());
            for one in 0..self.sessions.len() {
                if one == at || self.sessions[one].record.session.parent == id {
                    self.stop(one);
                }
            }
        }
        Ok(())
    }

    /// Move an orchestrator with its sessions into a file.
    fn pack(&mut self, at: usize) -> Answer<()> {
        let Session { id, name, .. } = self.sessions[at].record.session.clone();
        if !self.sessions[at].record.session.put_away {
            return Err("Only an orchestrator that is put away can be archived.".into());
        }
        let mine = |r: &Run| {
            let s = &r.record.session;
            s.id == id || s.parent.as_ref() == Some(&id)
        };
        let all = self.sessions.iter().filter(|r| mine(r));
        for r in all {
            if r.record.session.state == State::Terminal {
                let name = &r.record.session.name;
                return Err(format!("{name} is open in a terminal. Take it back first."));
            }
            if r.record.session.state != State::Stopped || r.process.is_some() || r.busy {
                return Err("Its sessions are still ending. Try again in a moment.".into());
            }
        }
        self.note(at, "is being archived");
        for one in 0..self.sessions.len() {
            // Put away while it was open in a terminal, so nothing has ended it yet.
            if mine(&self.sessions[one]) {
                self.sessions[one].record.figures.stopped(now());
                self.save(one);
            }
        }
        let all = std::mem::take(&mut self.sessions);
        let (mut packing, rest): (Vec<Run>, Vec<Run>) = all.into_iter().partition(mine);
        self.sessions = rest;
        packing.sort_by_key(|r| r.record.session.id != id);
        let ids: Vec<_> = packing
            .iter()
            .map(|r| r.record.session.id.clone())
            .collect();
        let used: Vec<_> = packing.iter().map(|r| r.record.figures.used()).collect();
        let used = used.iter().collect();
        self.packing.extend(packing);
        self.tell(&Update::Removed { ids: ids.clone() });
        let (file, when) = (self.archive.name_for(&name, &id), now() / 1_000_000);
        self.archived.insert(
            0,
            Archived {
                file: file.clone(),
                name: name.clone(),
                at: when,
                sessions: ids.len() - 1,
                used,
                bytes: 0,
                busy: true,
                problem: String::new(),
            },
        );
        self.tell(&self.told_archived());
        let (archive, queue) = (self.archive.clone(), self.queue.clone());
        let lock = self.lock.clone();
        std::thread::spawn(move || {
            let packed = archive.pack(&file, &name, when, &ids);
            drop(lock);
            let _ = queue.send(Message::Packed(id, file, packed));
        });
        Ok(())
    }

    fn packed(&mut self, id: &str, file: &str, packed: Answer<Archived>) {
        let mine = |r: &Run| {
            let s = &r.record.session;
            s.id == id || s.parent.as_deref() == Some(id)
        };
        let (own, others) = std::mem::take(&mut self.packing)
            .into_iter()
            .partition(mine);
        self.packing = others;
        match packed {
            Ok(a) => {
                self.log.note("an orchestrator is archived");
                let place = self.archived.iter_mut().find(|a| a.file == file);
                place.into_iter().for_each(|p| *p = a.clone());
            }
            Err(e) => {
                self.archived.retain(|a| a.file != file);
                self.come_back(own);
                if let Ok(at) = self.find(id) {
                    self.note(at, &format!("could not be archived: {e}"));
                    let title = "The orchestrator could not be archived";
                    self.add(at, vec![Item::new(Kind::Error, title, e)]);
                }
            }
        }
        self.tell(&self.told_archived());
    }

    /// Have these among the others again.
    fn come_back(&mut self, runs: Vec<Run>) {
        let both = |r: &Run| [r.whole(), r.told_commands()];
        let whole: Vec<_> = runs.iter().flat_map(both).collect();
        self.sessions.extend(runs);
        self.sessions.sort_by_key(|r| r.record.created);
        whole.iter().for_each(|w| self.tell(w));
    }

    fn bring_back(&mut self, file: &str) -> Answer<()> {
        let found = self.archived.iter_mut().find(|a| a.file == file);
        let found = found.ok_or("It isn't in the archive any more.")?;
        if found.busy {
            return Ok(()); // asked for twice
        }
        (found.busy, found.problem) = (true, String::new());
        self.tell(&self.told_archived());
        let (archive, queue, file) = (self.archive.clone(), self.queue.clone(), file.to_string());
        let lock = self.lock.clone();
        std::thread::spawn(move || {
            let ids = archive.unpack(&file);
            drop(lock);
            let _ = queue.send(Message::Unpacked(file, ids));
        });
        Ok(())
    }

    fn unpacked(&mut self, file: &str, ids: Answer<Vec<String>>) {
        match ids {
            Ok(ids) => {
                self.archived.retain(|a| a.file != file);
                let others = self.sessions.len();
                for id in &ids {
                    match self.store.record(id) {
                        Ok(record) => self.take_in(record),
                        Err(e) => self.log.note(&format!("session {id} was left out: {e}")),
                    }
                }
                let mut back = self.sessions.split_off(others);
                back.iter_mut()
                    .for_each(|r| r.record.session.put_away = false);
                self.come_back(back);
                if let Some(at) = ids.first().and_then(|id| self.find(id).ok()) {
                    self.save(at);
                    self.note(at, "is back from the archive");
                    self.follow_plan(at);
                    self.follow_items(at);
                }
            }
            Err(e) => {
                self.log
                    .note(&format!("an archive could not be brought back: {e}"));
                let place = self.archived.iter_mut().find(|a| a.file == file);
                place
                    .into_iter()
                    .for_each(|p| (p.busy, p.problem) = (false, e.clone()));
            }
        }
        self.tell(&self.told_archived());
    }

    fn told_archived(&self) -> Update {
        let all = self.archived.clone();
        Update::Archived { all }
    }

    fn configure(&mut self, at: usize, setup: Setup, for_sessions: Option<Setup>) -> Answer<()> {
        check_setups(&setup, for_sessions.as_ref())?;
        let session = &mut self.sessions[at].record.session;
        session.for_sessions = for_sessions;
        let asks = session.asks;
        self.run_with(at, setup, asks);
        Ok(())
    }

    /// The person chooses whether a session in a sandbox asks for permission, or an orchestrator's deliveries there.
    fn choose_asks(&mut self, at: usize, asks: Asks) -> Answer<()> {
        let session = &mut self.sessions[at].record.session;
        if session.role == Role::Orchestrator {
            if asks.never() && self.config.sandboxes.is_none() {
                return Err(NO_SBX.into());
            }
            session.asks = asks;
            self.changed(at);
            return Ok(());
        }
        if !session.runs_in.is_sandbox() {
            return Err("Only a session in a sandbox can do without asking.".into());
        }
        let (setup, before) = (session.setup.clone(), session.asks);
        self.run_with(at, setup, asks);
        let r = &self.sessions[at];
        if asks != before && asks.never() && r.outdated && !r.record.running.is_empty() {
            self.add(at, vec![Item::new(Kind::Note, HELP, NEVER_LATER)]);
        }
        Ok(())
    }

    /// Have a session go on with this, now if it can.
    fn run_with(&mut self, at: usize, setup: Setup, asks: Asks) {
        let site = self.site(at);
        let r = &mut self.sessions[at];
        let session = &mut r.record.session;
        let mode = site.mode(session);
        let old = std::mem::replace(&mut session.setup, setup);
        let asked_before = std::mem::replace(&mut session.asks, asks);
        let new = site.mode(session);
        if r.process.is_none() {
            // Nobody to ask. The next one starts with it, and nothing else says what holds until then.
            if let Some(actual) = session.actual.as_mut() {
                if session.setup.model != old.model {
                    actual.model = session.setup.model.clone();
                }
                if new != mode {
                    actual.mode = new.into();
                }
            }
            return self.changed(at);
        }
        let mut asked = vec![];
        if session.setup.model != old.model {
            let request = json!({"subtype":"set_model","model":session.setup.model});
            asked.push((request, Before::Model(old.model)));
        }
        if new == NEVER_ASKS && new != mode && !r.never_asks {
            // Claude Code only does this when it was started so. It starts again as soon as it rests.
            r.outdated = true;
        } else if new != mode {
            let request = json!({"subtype":"set_permission_mode","mode":new});
            asked.push((request, Before::Mode(old.mode, asked_before)));
        }
        for (request, before) in asked {
            let id = Uuid::new_v4().to_string();
            r.write(&json!({"type":"control_request","request_id":id,"request":request}));
            r.unsettled.push((id, before));
        }
        self.changed(at);
    }

    /// So that its commands are known before the first message. The answer tells them to the windows.
    fn wake(&mut self, at: usize) -> Answer<()> {
        let r = &self.sessions[at];
        let asleep = r.process.is_none() && r.record.session.state == State::Stopped;
        if asleep && !r.is_child() && !self.quitting {
            self.launch(at)?;
            self.set_state(at, State::Idle);
        }
        Ok(())
    }

    fn set_settings(&mut self, settings: Settings) -> Answer<()> {
        check_settings(&settings)?;
        let saved = self.store.save_settings(&settings);
        saved.map_err(|e| format!("The settings could not be saved: {e}"))?;
        self.settings = settings;
        self.log.note("settings changed");
        let told = self.told_settings();
        self.tell(&told);
        Ok(())
    }

    fn told_settings(&self) -> Update {
        Update::Settings {
            settings: self.settings.clone(),
            told: for_the_person(self.config.sandboxes.is_some()),
        }
    }

    fn learn_account(&mut self, learn: impl FnOnce(&mut Account)) {
        let before = self.account.clone();
        learn(&mut self.account);
        if self.account != before {
            let account = self.account.clone();
            self.tell(&Update::Account { account });
        }
    }

    fn ask_usage(&mut self, at: usize) {
        // A sandbox has a sign-in of its own.
        let elsewhere = self.sessions[at].record.session.runs_in.is_sandbox();
        if elsewhere || self.usage_asked.is_some_and(|t| t.elapsed() < USAGE_AGE) {
            return;
        }
        self.usage_asked = Some(Instant::now());
        // Without the last part it would read through every conversation of the week.
        let request = json!({"subtype":"get_usage","skip_behaviors":true});
        self.sessions[at]
            .write(&json!({"type":"control_request","request_id":USAGE,"request":request}));
    }

    fn learn_commands(&mut self, at: usize, answer: &Value) {
        let all = commands_of(answer);
        if all.is_empty() || all == self.sessions[at].commands {
            return;
        }
        self.sessions[at].commands = all;
        let r = &self.sessions[at];
        let (saved, told) = (
            self.store.save_commands(&r.record.session.id, &r.commands),
            r.told_commands(),
        );
        if let Err(e) = saved {
            self.note(at, &format!("commands could not be saved: {e}"));
        }
        self.tell(&told);
    }

    fn setting_answered(&mut self, at: usize, response: &Value) {
        if response["request_id"] == INIT {
            if !self.sessions[at].record.session.runs_in.is_sandbox() {
                self.learn_account(|a| a.signed_in(&response["response"]));
            }
            self.learn_commands(at, &response["response"]);
            return self.ask_usage(at);
        }
        if response["request_id"] == USAGE && !self.sessions[at].record.session.runs_in.is_sandbox()
        {
            return self.learn_account(|a| a.used(&response["response"]));
        }
        let r = &mut self.sessions[at];
        let place = r
            .unsettled
            .iter()
            .position(|(id, _)| response["request_id"] == id.as_str());
        let Some(place) = place else { return };
        let (_, before) = r.unsettled.remove(place);
        if response["subtype"] != "error" {
            return;
        }
        // Otherwise the next process would start with what this one refused.
        let session = &mut r.record.session;
        match before {
            Before::Model(model) => session.setup.model = model,
            Before::Mode(mode, asks) => (session.setup.mode, session.asks) = (mode, asks),
        }
        self.changed(at);
        let why = response["error"]
            .as_str()
            .unwrap_or("Claude Code didn't say why.");
        self.add(
            at,
            vec![Item::new(Kind::Error, "The setting was not changed", why)],
        );
    }

    /// Claude Code says what it runs with, which can be another thing than what was asked for.
    fn runs_with(&mut self, at: usize, v: &Value) {
        let r = &mut self.sessions[at];
        let by_proxy = r.record.session.runs_in.is_sandbox() && r.by_proxy;
        let session = &mut r.record.session;
        let mut actual = session.actual.clone().unwrap_or_default();
        if let Some(model) = v["model"].as_str() {
            actual.model = model.into();
        }
        if let Some(mode) = v["permissionMode"].as_str() {
            let manual = mode == "default";
            actual.mode = if manual { Mode::Manual.word() } else { mode }.into();
        }
        if v["subtype"] == "init" {
            actual.key = api_key(v).filter(|k| !(by_proxy && k == "apiKeyHelper"));
        }
        let asks_anyway = actual.mode != NEVER_ASKS;
        if session.actual.as_ref() != Some(&actual) {
            session.actual = Some(actual);
            self.changed(at);
        }
        let r = &mut self.sessions[at];
        let said_before = r.has_said;
        r.has_said |= v["subtype"] == "init";
        let first = r.has_said && !said_before;
        if first && r.never_asks && r.record.session.asks.never() && asks_anyway {
            // It says nothing of it by itself.
            self.add(at, vec![Item::new(Kind::Note, HELP, ASKS_ANYWAY)]);
        }
    }

    /// What a sandbox is signed in with is seen to before each start. This is for what has changed since, or wasn't seen.
    fn keep_off_keys(&mut self, at: usize) {
        let r = &mut self.sessions[at];
        let session = &r.record.session;
        let has_key = session.actual.as_ref().is_some_and(|a| a.key.is_some());
        let runs = r.process.as_ref().is_some_and(|p| !p.is_stopping());
        if session.runs_in.is_sandbox() && has_key && runs {
            let kept = r.record.unanswered.clone();
            self.note(at, "runs on an API key in its sandbox");
            self.stop(at);
            // The person didn't ask for this end, so nothing is let go of.
            self.sessions[at].on_key = Some(kept);
        }
    }

    fn interrupt(&mut self, at: usize) {
        self.sessions[at].ends += 1;
        self.sessions[at].write(
            &json!({"type":"control_request","request_id":Uuid::new_v4().to_string(),
            "request":{"subtype":"interrupt"}}),
        );
    }

    fn stop(&mut self, at: usize) {
        let r = &mut self.sessions[at];
        r.ends += 1;
        // What was kept from before still goes along with the next message: all of it when nothing runs or is to start,
        // and otherwise what the process hasn't been given.
        let all = r.record.unanswered.len();
        let kept = match (&r.process, r.untouched) {
            (None, _) if r.record.session.state == State::Stopped => all,
            (None, _) if !r.cut_off => all.saturating_sub(r.waiting.len()),
            (Some(_), Some(_)) => all.saturating_sub(r.waiting.len()),
            _ => 0,
        };
        // Said to a session that was still ending, so nobody waits for it.
        r.waiting.clear();
        (r.cut_off, r.urgent, r.settled) = (false, false, false);
        if self.quitting {
            // The next hub begins a new wait, so that the time between them isn't in it.
            r.record.figures.got_place(now());
        } else {
            r.record.figures.needs_no_place();
            // The person wants it to end. When the hub ends, the next one goes on.
            r.record.in_turn = false;
            r.record.figures.turn_over();
            r.record.unanswered.truncate(kept);
            r.record.running.end();
            // In a terminal it goes on.
            if r.record.session.state != State::Terminal {
                r.record.figures.stopped(now());
            }
            self.save(at);
        }
        let r = &mut self.sessions[at];
        if let Some(p) = r.process.as_mut().filter(|p| p.left) {
            // It is gone already, and this is the end that the person wanted.
            p.stop(TIME_TO_END);
        }
        if r.process.as_ref().is_none_or(Process::is_stopping) {
            if r.record.session.state == State::Queued {
                self.set_state(at, State::Stopped);
            }
            return;
        }
        self.note(at, "asked to end");
        if self.sessions[at].record.session.state != State::Idle {
            // Left to finish, it would work on with nobody to ask.
            self.interrupt(at);
        }
        let process = self.sessions[at].process.as_mut();
        process.expect("checked above").stop(TIME_TO_END);
    }

    /// Say what to run in a terminal, and leave the session alone from when its process has ended.
    fn leave_to_terminal(&mut self, at: usize) -> Answer<String> {
        let r = &self.sessions[at];
        match r.record.session.state {
            State::Terminal => return Err("It is open in a terminal already.".into()),
            State::Stopped | State::Idle if r.waiting.is_empty() && !r.busy => {}
            _ => return Err("Wait until the turn has ended, then open it in a terminal.".into()),
        }
        if self.quitting {
            return Err("The hub is ending.".into());
        }
        if self.sessions[at].record.session.runs_in.is_sandbox() {
            return Err(NO_TERMINAL.into());
        }
        if !matches!(self.transcript(at), Ok(Some(_))) {
            return Err("There is no conversation to open yet. Write something first.".into());
        }
        let ready = match self.get_ready(at, true) {
            Ok(ready) => ready,
            Err(NotStarted(_, e)) => {
                // The next message makes a new worktree, but only when it starts a process. So this one ends, as soon as
                // nothing is lost by it.
                if is_half(&e) {
                    let r = &mut self.sessions[at];
                    r.outdated = r.process.is_some();
                }
                return Err(e);
            }
        };
        let record = &self.sessions[at].record;
        let run = self.site(at).in_terminal(record, &ready)?;
        let run = serde_json::to_string(&run).map_err(|e| e.to_string())?;
        // Two processes must never write one conversation.
        if self.sessions[at].process.is_some() {
            self.sessions[at].to_terminal = true;
            self.sleep(at, "goes to a terminal, so its process ends");
        } else {
            self.now_in_terminal(at);
        }
        Ok(run)
    }

    fn now_in_terminal(&mut self, at: usize) {
        let transcript = self.transcript(at).ok().flatten();
        let length = transcript.map_or(0, |t| t.length());
        let r = &mut self.sessions[at];
        (r.record.transcript_length, r.record.gate_from) = (length, length);
        r.record.gate_later.clear();
        r.record.steps_in = None;
        // What becomes of its timers there isn't known.
        r.record.running = Running::default();
        self.note(at, "is left to a terminal");
        self.set_state(at, State::Terminal);
    }

    /// Where the conversation went in the terminal that it was last opened in.
    fn went(&self, at: usize) -> Went {
        let record = &self.sessions[at].record;
        let own = self.store.folder_of(&record.session.id);
        self.site(at).went(&own, record.conversation())
    }

    /// Count what the conversation has cost since this.
    fn count_since(&mut self, at: usize, before: u64) {
        let more = self.cost(at).map_or(0, |c| c.saturating_sub(before));
        if more > 0 {
            self.sessions[at].record.figures.count(|c| c.cost += more);
            self.save(at);
        }
    }

    /// What the conversation has cost so far.
    fn cost(&self, at: usize) -> Option<u64> {
        self.transcript(at).ok()??.cost(u64::MAX)
    }

    /// In a terminal the hub doesn't hear the person, but the transcript tells.
    fn heard_in_terminal(&self, at: usize) -> bool {
        let record = &self.sessions[at].record;
        if record.session.state != State::Terminal {
            return false;
        }
        let (all, site) = (self.went(at).conversations, self.site(at));
        let heard = |(i, c): (usize, &String)| {
            let later = record.gate_later.iter().find(|(l, _)| l == c);
            let from = match i {
                0 => record.gate_from,
                _ => later.map_or(0, |(_, length)| *length),
            };
            let transcript = site.transcript(c);
            transcript.is_some_and(|t| has_the_person(&t.said_since(from)))
        };
        all.iter().enumerate().any(heard)
    }

    /// Find out on another thread whether a session is still open in a terminal.
    fn look(&self, session: &str, reply: &Sender<Outcome>) -> Answer<()> {
        let at = self.find(session)?;
        if self.sessions[at].record.session.state != State::Terminal {
            return Err("It isn't open in a terminal.".into());
        }
        let (site, id) = (self.site(at), session.to_string());
        let (queue, reply) = (self.queue.clone(), reply.clone());
        std::thread::spawn(move || {
            let _ = queue.send(Message::Looked(id, site.open_ones(), reply));
        });
        Ok(())
    }

    /// `open` is what is open in terminals.
    fn take_from_terminal(&mut self, at: usize, open: Answer<Vec<String>>) -> Answer<()> {
        if self.sessions[at].record.session.state != State::Terminal {
            return Ok(()); // asked for twice
        }
        let open = open?;
        let went = self.went(at);
        // After a /clear the terminal has the new one open.
        if went.conversations.iter().any(|c| open.contains(c)) {
            return Err("It is still open in the terminal. Type /exit there first.".into());
        }
        let heard = self.heard_in_terminal(at);
        let plan = self.sessions[at].record.session.plan.as_mut();
        if let Some(gate) = plan.and_then(|p| p.gate.as_mut()) {
            gate.heard |= heard;
        }
        self.note(at, "is back from a terminal");
        let keeps_steps = self.sessions[at].record.steps_in.as_ref() == went.conversations.last();
        for (i, conversation) in went.conversations.iter().enumerate() {
            let cleared = i > 0;
            let from = if cleared {
                0
            } else {
                self.sessions[at].record.transcript_length
            };
            let transcript = self.site(at).transcript(conversation);
            let transcript = transcript.as_ref();
            let length = transcript.map_or(0, |t| t.length());
            let new = transcript.map_or(vec![], |t| t.said_since(from));
            // Claude Code counts from nothing again after a /clear.
            let before = match from {
                0 => Some(0),
                _ => transcript.and_then(|t| t.cost(from)),
            };
            let costs = before.zip(transcript.and_then(|t| t.cost(u64::MAX)));
            let cost = costs.map_or(0, |(before, after)| after.saturating_sub(before));
            if cleared {
                // Claude Code may have no transcript of the last one, or one that nothing was said in.
                let unused = new.is_empty() && i + 1 == went.conversations.len();
                let usual = Afresh::default();
                self.start_afresh(
                    at,
                    Afresh {
                        conversation: if unused {
                            usual.conversation
                        } else {
                            conversation.clone()
                        },
                        begun_there: !new.is_empty(),
                        keeps_steps,
                    },
                )?;
            }
            let r = &mut self.sessions[at];
            r.record.transcript_length = length;
            if cost > 0 {
                r.record.figures.count(|c| c.cost += cost);
            }
            if new.is_empty() {
                continue;
            }
            if r.is_child() {
                let said =
                    |i: &&Item| i.kind == Kind::User && !is_for_the_terminal(&i.text, &r.commands);
                let theirs = new.iter().filter(said).count() as u32;
                r.record.figures.count(|c| c.direct += theirs);
                if theirs > 0 {
                    r.record.figures.goes_on();
                }
            }
            self.let_go(at);
            self.add(at, vec![Item::new(Kind::Note, "", "In a terminal")]);
            self.add(at, new);
            // Only now, so that a crash can't lose any of it.
            self.save(at);
        }
        if went.lost {
            self.note(at, "did things in a terminal that are not known");
            self.add(at, vec![Item::new(Kind::Note, "", NOT_TOLD)]);
        }
        self.set_state(at, State::Stopped);
        self.pass_on_reports(at);
        if self.sessions[at].is_done() {
            self.tidy();
        }
        Ok(())
    }

    /// What a session starts with. Nothing has changed when it is known at once that it can't.
    fn get_ready(&mut self, at: usize, in_terminal: bool) -> Result<Ready, NotStarted> {
        self.site(at).can_start(&self.sessions[at].record)?;
        let Ok(transcript) = self.transcript(at) else {
            let why = "It isn't known what Claude has of the conversation in its sandbox.";
            return Err(NotStarted(Failure::Start, why.into()));
        };
        let resume = transcript.is_some();
        let instructions = self.instructions(at, resume);
        let r = &self.sessions[at];
        let reach = Reach::of(self.place(at), in_terminal);
        Ok(Ready {
            resume,
            instructions,
            tools: reach.settings(self.tools.port, &r.token),
            own: self.store.folder_of(&r.record.session.id),
        })
    }

    /// What a session is told when its process starts. A conversation that Claude has from before keeps the wording that
    /// it began with. What belongs to the session, such as its folders, is filled in as it is now, but Claude Code only
    /// takes it for a new conversation, in a terminal and after a compact. See `add_news` for the others.
    fn instructions(&mut self, at: usize, resume: bool) -> String {
        let record = &self.sessions[at].record;
        let (role, figures) = (record.session.role, &record.figures);
        // Nobody has told Claude its first instructions yet, as the terminal keeps none. See `in_terminal`.
        let resume = resume && !record.begun_there;
        let kept = resume.then(|| self.versions.wording(&figures.wording));
        let (text, file, version) = match kept.flatten() {
            Some(w) => (w, figures.wording.clone(), figures.now.instructions.clone()),
            None => {
                let new = wording(role);
                // Without the file the conversation gets the newest again the next time, and counts as unknown.
                let file = self.versions.keep(&new).unwrap_or_default();
                let version = if resume {
                    UNKNOWN.into()
                } else {
                    version_of(&new)
                };
                (new, file, version)
            }
        };
        let along = along_the_way(role);
        let _ = self.versions.keep(&along);
        let parent = record.session.parent.as_ref();
        let parent = parent.and_then(|p| self.find(p).ok());
        let under = parent.map(|p| self.sessions[p].record.figures.now.told());
        let record = &mut self.sessions[at].record;
        record.figures.wording = file;
        let under = under.unwrap_or_default();
        record.figures.starts(&version, &version_of(&along), &under);
        let text = text.for_session(&record.session, record.worktree.is_some());
        self.save(at);
        text
    }

    /// Start a process.
    fn launch(&mut self, at: usize) -> Answer<()> {
        self.sessions[at].record.figures.got_place(now());
        self.try_to_launch(at).map_err(|NotStarted(why, text)| {
            self.had_an_error(at, why);
            text
        })
    }

    fn had_an_error(&mut self, at: usize, why: Failure) {
        self.sessions[at].record.figures.error(why);
        self.save(at);
    }

    fn try_to_launch(&mut self, at: usize) -> Result<(), NotStarted> {
        let ready = self.get_ready(at, false)?;
        // Whatever comes of it, the next one has to ask again.
        self.sessions[at].settled = false;
        let resume = ready.resume;
        self.recall(at, resume);
        // The process counts on from here. What one that was killed had used since isn't part of it.
        let spent = match resume {
            true => self.cost(at),
            false => Some(0),
        };
        let id = self.sessions[at].record.session.id.clone();
        self.processes += 1;
        let (number, queue) = (self.processes, self.queue.clone());
        let record = &self.sessions[at].record;
        let never_asks = self.site(at).mode(&record.session) == NEVER_ASKS;
        let process = self.site(at).start(record, &ready, move |o| {
            let _ = queue.send(Message::Output(id.clone(), number, o));
        });
        let process = process.inspect_err(|NotStarted(_, e)| self.note(at, e))?;
        let how = if resume { "resumed" } else { "started" };
        self.note(at, &format!("{how} as process {}", process.pid));
        let r = &mut self.sessions[at];
        r.started_with = r.record.conversation().into();
        r.number = number;
        r.process = Some(process);
        r.spent = spent;
        r.record.running.begin(resume, now() / 1000);
        (r.follows, r.at_work, r.failure) = (false, false, None);
        r.begun.clear();
        r.untouched = Some(resume);
        r.outdated = false;
        (r.never_asks, r.has_said) = (never_asks, false);
        r.unsettled.clear();
        let mut request = json!({"subtype":"initialize"});
        if !r.is_child() {
            request["hooks"] =
                json!({"SessionStart":[{"matcher":"compact","hookCallbackIds":[COMPACTED]}]});
        }
        r.write(&json!({"type":"control_request","request_id":INIT,"request":request}));
        Ok(())
    }

    /// The process is gone, and `Ended` comes later. A hub that quits doesn't wait for that.
    fn sandbox_is_seen_to(&mut self, at: usize, why: String, by_app: bool) {
        let r = &mut self.sessions[at];
        let Some(p) = &mut r.process else {
            return;
        };
        p.left = true;
        // One that was cut off because it was asked to end is done again.
        if !p.was_asked_to_stop() {
            r.leave_out_begun_commands();
            r.left = Some((why, by_app));
            self.save(at);
        }
    }

    /// The hub quits and doesn't wait for the sandbox. If the process ended by itself, the next hub mustn't take the turn
    /// for one that was cut off. What Claude got isn't known until the next start.
    fn give_up_sandbox(&mut self, at: usize) {
        let r = &mut self.sessions[at];
        let asked_to = r.process.as_ref().is_none_or(Process::was_asked_to_stop);
        if let Some((why, by_app)) = r.left.take().filter(|_| !asked_to) {
            // Nothing that comes from it is heard any more.
            r.number = 0;
            self.sandbox_left(at, None);
            self.ended(at, &why, by_app);
        }
    }

    /// The process has ended. `after` is as in `Output::Ended`.
    fn sandbox_left(&mut self, at: usize, after: Option<Result<Ids, String>>) {
        let r = &mut self.sessions[at];
        (r.copied, r.left) = (None, None);
        match after {
            None => {}
            Some(Ok(ids)) => r.copied = Some((std::mem::take(&mut r.started_with), ids)),
            Some(Err(e)) => {
                self.note(at, &format!("may have left something in its sandbox: {e}"));
            }
        }
    }

    fn ended(&mut self, at: usize, why: &str, by_app: bool) {
        let mode = self.site(at).mode(&self.sessions[at].record.session);
        let r = &mut self.sessions[at];
        r.ends += 1;
        let asked_to = r.process.take().is_some_and(|p| p.was_asked_to_stop());
        if r.outdated
            && let Some(actual) = r.record.session.actual.as_mut()
        {
            // As the next one starts.
            actual.mode = mode.into();
        }
        r.live.clear();
        r.record.session.needs.clear();
        r.record.figures.called_off(&r.record.session);
        // What ran on in the background after the last turn is only in what it wrote as it ended.
        if let Some(before) = self.sessions[at].spent.take() {
            match self.transcript(at) {
                Ok(_) => self.count_since(at, before),
                Err(NotKnown) => {
                    let r = &mut self.sessions[at];
                    r.uncounted = Some((r.record.conversation().into(), before));
                }
            }
        }
        let r = &mut self.sessions[at];
        // Something was said to it while it was ending.
        let more = !r.waiting.is_empty();
        // The next hub goes on with what this one has asked to end.
        if !self.quitting || !asked_to {
            r.record.running.end();
            r.record.figures.turn_over();
        }
        r.record.session.state = if more { State::Queued } else { State::Stopped };
        let to_terminal = std::mem::take(&mut r.to_terminal) && !more;
        self.changed(at);
        // The rest of `why` is the error output, which may quote the conversation.
        let how = why.lines().next().unwrap_or("");
        if asked_to {
            self.note(at, &format!("ended, {how}"));
        } else {
            self.note(at, &format!("ended by itself, {how}"));
            let r = &mut self.sessions[at];
            let waited = std::mem::take(&mut r.record.in_turn);
            // `turn_ended` has counted it, and told its orchestrator unless a message waited.
            let counted = r.failure.take() == Some(Failure::Resume);
            let (kept, keeps) = self.keep_waiting(at);
            // Something came while the sandbox was seen to, so it goes on.
            let record = &mut self.sessions[at].record;
            (record.in_turn, record.in_line) = (more, more);
            self.save(at);
            // The error comes last, since a conversation that ends with one is shown as failed.
            let in_sandbox = self.sessions[at].record.session.runs_in.is_sandbox();
            let (why, said) = match why.split_once('\n') {
                Some((how, said)) if in_sandbox => {
                    let r = &self.sessions[at];
                    // Claude Code names the mode's flag when it refuses it, as it does for root.
                    let refused = r.never_asks && !r.has_said && said.contains(FLAG_OF_NEVER);
                    let help = refused.then(|| Item::new(Kind::Note, HELP, REFUSED_NEVER));
                    (how, from_sandbox(said).into_iter().chain(help).collect())
                }
                _ => (why, vec![]),
            };
            let error = Item::new(Kind::Error, "Claude stopped", why);
            self.add(at, kept.into_iter().chain(said).chain([error]).collect());
            let cause = if by_app {
                Failure::Killed
            } else {
                Failure::Ended
            };
            if !counted {
                self.had_an_error(at, cause);
            }
            if !more && (!counted || waited) {
                self.tell_parent(at, "stopped unexpectedly", keeps);
            }
        }
        if let Some(mut kept) = self.sessions[at].on_key.take() {
            kept.retain(|m| !is_of_the_moment(&m.text));
            self.leave_out_given(at, &mut kept);
            let told = told_of_kept(kept.len(), self.transcript(at).is_ok());
            // What came while it was ending is the last.
            let unanswered = &mut self.sessions[at].record.unanswered;
            unanswered.retain(|m| !kept.contains(m));
            unanswered.splice(..0, kept);
            let keeps = !unanswered.is_empty();
            self.had_an_error(at, Failure::SignIn);
            let why = "The session ran on an API key and not on your Claude subscription, so the app ended it. What it \
                       had begun to do may have been charged to the key.";
            let error = Item::new(Kind::Error, "Claude stopped", why);
            self.add(at, told.into_iter().chain([error]).collect());
            let what = "was ended by the app, since it ran on an API key and not on the person's Claude subscription.";
            self.tell_parent(at, what, keeps);
        }
        if to_terminal && !self.quitting {
            self.now_in_terminal(at);
        }
        if self.sessions[at].is_done() && !self.quitting {
            self.tidy();
        }
    }

    /// Claude Code ended by itself. What it hadn't got to goes along with the next message. Gives what
    /// the person is told, and whether its orchestrator can count on that all it wrote is kept.
    fn keep_waiting(&mut self, at: usize) -> (Vec<Item>, bool) {
        let r = &mut self.sessions[at];
        r.leave_out_begun_commands();
        let begun = std::mem::take(&mut r.begun);
        let mut kept = std::mem::take(&mut r.record.unanswered);
        let tried = std::mem::take(&mut r.tried);
        kept.retain(|m| !is_of_the_moment(&m.text));
        self.leave_out_given(at, &mut kept);
        // Another message may do so too, and then nothing that comes after it would get through. Not the brief, which a
        // session without a conversation always gets, and not what came with it.
        let brief = &self.sessions[at].record.brief;
        let is_brief = |m: &Said| !brief.is_empty() && m.text.ends_with(brief);
        let with_brief = kept.iter().any(|m| begun.contains(&m.id) && is_brief(m));
        let known = self.transcript(at).is_ok();
        let twice =
            |m: &Said| known && !with_brief && begun.contains(&m.id) && tried.contains(&m.id);
        let (ends_it, kept): (Vec<_>, Vec<_>) = kept.into_iter().partition(twice);
        let told = ends_it.iter().map(|m| {
            let what = match m.text.trim() {
                "" => "A picture",
                text => &cut(text, 200),
            };
            let why = "Not sent again, since Claude Code has ended twice as it began with it:";
            Item::new(Kind::Note, "", format!("{why}\n\n{what}"))
        });
        let told = told.chain(told_of_kept(kept.len(), known)).collect();
        let keeps = !kept.is_empty() && !ends_it.iter().any(|m| m.text.starts_with(MARK));
        let r = &mut self.sessions[at];
        r.tried = begun;
        r.record.unanswered = kept;
        (told, keeps)
    }

    /// What a session has under way between turns may have changed.
    fn runs_on(&mut self, at: usize, change: impl FnOnce(&mut Running)) {
        // What ends now ends because the hub does, and the next one has to know of it.
        if self.quitting {
            return;
        }
        let before = self.sessions[at].record.running.clone();
        change(&mut self.sessions[at].record.running);
        let running = &self.sessions[at].record.running;
        if running.is_empty() != before.is_empty() {
            self.changed(at);
        } else if *running != before {
            self.save(at);
        }
    }

    /// One line from Claude Code.
    fn line(&mut self, at: usize, v: &Value) {
        if v["parent_tool_use_id"].is_null() {
            self.runs_on(at, |r| r.timers.hear(v, now() / 1000));
        }
        match v["type"].as_str().unwrap_or("") {
            // Every turn begins with one, also a turn that Claude Code starts itself.
            "system" if v["subtype"] == "init" => {
                self.check_tools(at, v);
                self.runs_with(at, v);
                let record = &mut self.sessions[at].record;
                let mut claude = v["claude_code_version"].as_str().unwrap_or(UNKNOWN);
                let mut model = v["model"].as_str().unwrap_or(UNKNOWN);
                if record.session.runs_in.is_sandbox() {
                    // Anything could be written there, and the figures only have what they are for.
                    let digits = |c: char| c.is_ascii_digit() || c == '.';
                    if claude.len() > 20 || !claude.chars().all(digits) {
                        claude = UNKNOWN;
                    }
                    let fits = |c: char| {
                        c.is_ascii_lowercase() || c.is_ascii_digit() || "-.[]".contains(c)
                    };
                    let is_claude = model.starts_with("claude-") && model.len() <= 40;
                    if model != record.session.setup.model
                        && !(is_claude && model.chars().all(fits))
                    {
                        model = UNKNOWN;
                    }
                }
                if record.figures.runs(claude, model) {
                    self.save(at);
                }
                self.sessions[at].at_work = true;
                self.sessions[at].failure = None;
                self.sessions[at].record.in_turn = true;
                self.sessions[at].record.in_line = false;
                self.set_state(at, State::Working);
                self.keep_off_keys(at);
            }
            "command_lifecycle" => self.follow(at, v),
            "system" if v["permissionMode"].is_string() => self.runs_with(at, v),
            "system" if v["subtype"] == "compact_boundary" => {
                self.note(at, "was compacted");
                self.add(at, items_of(v));
            }
            "control_response" => self.setting_answered(at, &v["response"]),
            "system" if v["subtype"] == "background_tasks_changed" => {
                let n = v["tasks"].as_array().map_or(0, Vec::len);
                self.runs_on(at, |r| r.background = n);
                self.sessions[at].quiet_since = Instant::now();
            }
            "stream_event" if v["parent_tool_use_id"].is_null() => {
                if let Some(more) = v["event"]["delta"]["text"].as_str() {
                    let r = &mut self.sessions[at];
                    r.live.push_str(more);
                    let id = r.record.session.id.clone();
                    self.tell(&Update::Live {
                        id,
                        more: more.into(),
                    });
                }
            }
            "assistant" | "user" => {
                // What Claude says after an error shows that it went on.
                if v["type"] == "assistant" && v["parent_tool_use_id"].is_null() {
                    self.sessions[at].failure = Failure::in_line(v);
                }
                let mut items = items_of(v);
                // The hub adds the person's messages itself. This is a skill's text and the like.
                items.retain(|i| i.kind != Kind::User);
                self.add(at, items);
            }
            "control_request" => self.request(at, v),
            "control_cancel_request" => {
                let record = &mut self.sessions[at].record;
                let needs = &mut record.session.needs;
                needs.retain(|n| v["request_id"] != n.id.as_str());
                if needs.is_empty() {
                    record.session.state = State::Working;
                }
                record.figures.called_off(&record.session);
                self.changed(at);
            }
            "rate_limit_event" if self.sessions[at].record.session.runs_in.is_sandbox() => {}
            "rate_limit_event" => self.learn_account(|a| a.told(&v["rate_limit_info"])),
            "result" => {
                self.turn_ended(at, v);
                self.ask_usage(at);
            }
            _ => {}
        }
    }

    /// Claude Code asks for something. The person answers a permission request or a question.
    fn request(&mut self, at: usize, v: &Value) {
        let (id, q) = (v["request_id"].as_str().unwrap_or(""), &v["request"]);
        let reach = Reach::of(self.place(at), false);
        let r = &mut self.sessions[at];
        if q["subtype"] == "hook_callback" && q["callback_id"] == COMPACTED {
            let notes = after_compact(&r.record.session.notes);
            let output = json!({"hookSpecificOutput":
                {"hookEventName":"SessionStart","additionalContext":notes}});
            r.write(&json!({"type":"control_response","response":
                {"subtype":"success","request_id":id,"response":output}}));
            // From here on Claude Code goes by the instructions that the process was started with.
            let given = Known {
                folders: r.began_with.clone(),
                ..Known::now(&r.record.session)
            };
            let mut waits = self.on_its_way(at);
            let record = &mut self.sessions[at].record;
            let known = record.known.get_or_insert_with(|| given.clone());
            known.refresh(given.clone(), &waits);
            waits.iter_mut().for_each(|t| t.before = given.clone());
            record.telling = waits;
            self.save(at);
            return;
        }
        if q["subtype"] == "mcp_message" && reach == Reach::Stdio {
            if r.process.as_ref().is_none_or(Process::is_stopping) {
                // Its input is closed, so it can't get an answer. It would take the call for cut off, and do it again.
                return;
            }
            let role = r.record.session.role;
            if let Some(answer) = reach::answer(q, role, |call| self.tool(at, &call)) {
                self.sessions[at].write(&json!({"type":"control_response","response":
                    {"subtype":"success","request_id":id,"response":answer}}));
                return;
            }
        }
        let r = &mut self.sessions[at];
        if q["subtype"] != "can_use_tool" {
            r.write(&json!({"type":"control_response","response":
                {"subtype":"error","request_id":id,"error":"not supported by this host"}}));
            return;
        }
        r.record.session.needs.push(Need {
            id: id.into(),
            tool: q["tool_name"].as_str().unwrap_or("").into(),
            input: q["input"].clone(),
            asked: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.as_micros() as u64),
        });
        r.record.session.state = State::Waiting;
        self.changed(at);
    }

    fn answer(
        &mut self,
        at: usize,
        need: &str,
        answer: &Chosen,
        pictures: Vec<String>,
    ) -> Answer<()> {
        let asked = &self.sessions[at].record.session.questions;
        if let Some(asked) = asked.iter().find(|q| q.id == need).cloned() {
            return self.answer_question(at, &asked, answer, pictures);
        }
        let r = &mut self.sessions[at];
        let needs = &mut r.record.session.needs;
        let place = needs.iter().position(|n| n.id == need);
        let place = place.ok_or("This has been answered or withdrawn already.")?;
        let need = &needs[place];
        let fits = match answer {
            Chosen::Allow => !need.is_question(),
            Chosen::Choose(answers) => need.is_question() && !answers.is_empty(),
            Chosen::Refuse => true,
        };
        if !fits || !(pictures.is_empty() || matches!(answer, Chosen::Choose(_))) {
            return Err("The answer doesn't fit what was asked.".into());
        }
        let need = needs.remove(place);
        if needs.is_empty() {
            r.record.session.state = State::Working;
        }
        let mut input = need.input.clone();
        let (response, mut item) = match answer {
            Chosen::Allow => (
                json!({"behavior":"allow","updatedInput":input}),
                Item::new(Kind::Note, "", format!("You allowed {}", need.tool)),
            ),
            Chosen::Choose(answers) => {
                input["answers"] = json!(answers);
                let said: Vec<_> = answers.iter().map(|(q, a)| with_answer(q, a)).collect();
                (
                    json!({"behavior":"allow","updatedInput":input}),
                    Item {
                        asked: answers.keys().cloned().collect(),
                        ..Item::new(Kind::User, "", said.join("\n\n"))
                    },
                )
            }
            Chosen::Refuse if need.is_question() => (
                json!({"behavior":"deny","message":"The person chose not to answer. Go on without it, or ask in another way."}),
                Item::new(Kind::Note, "", "You didn't answer the question"),
            ),
            Chosen::Refuse => (
                json!({"behavior":"deny","message":"The person refused this."}),
                Item::new(Kind::Note, "", format!("You refused {}", need.tool)),
            ),
        };
        if !pictures.is_empty() {
            // An answer only holds text, so they are a message of their own. Before the answer, it reaches Claude
            // together with it.
            let said = Said::new("These pictures go with my answer.", pictures.clone()).with_id();
            r.record.unanswered.push(said.clone());
            self.say(at, &said);
            item.pictures = pictures;
        }
        self.sessions[at].write(&json!({"type":"control_response","response":
            {"subtype":"success","request_id":need.id,"response":response}}));
        self.changed(at);
        self.add(at, vec![item]);
        Ok(())
    }

    /// Without the hub's tools a session works on alone, and nobody would know why.
    fn check_tools(&mut self, at: usize, init: &Value) {
        let mut servers = init["mcp_servers"].as_array().into_iter().flatten();
        let connected = servers.any(|s| s["name"] == "hub" && s["status"] == "connected");
        let title = "The hub's tools are missing";
        // Every turn begins with this line, so it is only said once in a row.
        let told = |i: &Item| i.kind == Kind::Error && i.title == title;
        if !connected && !self.conversation(at).iter().any(told) {
            self.note(at, "did not connect to the hub's tools");
            let why = "Claude Code did not connect to them, so this session can't start others or report.";
            self.add(at, vec![Item::new(Kind::Error, title, why)]);
        }
    }

    fn with_token(&self, token: &str) -> Option<usize> {
        self.sessions.iter().position(|r| r.token == token)
    }

    /// A session of this orchestrator's own, by name.
    fn child(&self, me: usize, name: &str) -> Answer<usize> {
        let mine = |r: &Run| {
            let s = &r.record.session;
            s.name == name && s.parent.as_ref() == Some(&self.sessions[me].record.session.id)
        };
        let at = self.sessions.iter().position(mine);
        at.ok_or(format!("You have no session named {name}."))
    }

    /// Session `me` uses one of the hub's tools.
    /// The session with this token has called a tool. What was `found` is about the same call.
    fn called(
        &mut self,
        token: String,
        call: Call,
        found: Option<Found>,
        reply: Sender<Answer<String>>,
    ) {
        let Some(me) = self.with_token(&token) else {
            return drop(reply.send(Err("There is no such session.".into())));
        };
        let role = self.sessions[me].record.session.role;
        if role != Role::Orchestrator || call.tool != "start_session" {
            return drop(reply.send(self.tool(me, &call)));
        }
        let folder = match self.start_session(me, &call.input, found.as_ref()) {
            Ok(Begun::Look(folder)) => folder,
            Ok(Begun::Yes(text)) => return drop(reply.send(Ok(text))),
            Err(text) => return drop(reply.send(Err(text))),
        };
        let sbx = self.config.sandboxes.as_ref().map(|s| s.sbx.clone());
        let (queue, ends) = (self.queue.clone(), self.sessions[me].ends);
        // sbx takes its time. The call is gone through again after that, since anything may have changed.
        std::thread::spawn(move || {
            let found = sbx.and_then(|sbx| that_fit(&sbx, vec![folder]).pop());
            if let Some(found) = found {
                let _ = queue.send(Message::Fits(token, call, found, ends, reply));
            }
        });
    }

    fn start_session(&mut self, me: usize, input: &Value, found: Option<&Found>) -> Answer<Begun> {
        self.start_child(me, input, found).map_err(|No(why, text)| {
            self.sessions[me].record.figures.refused(why);
            self.save(me);
            text
        })
    }

    fn tool(&mut self, me: usize, call: &Call) -> Answer<String> {
        let arg = |k: &str| call.input[k].as_str().unwrap_or("").trim();
        let Session { name, role, .. } = self.sessions[me].record.session.clone();
        match (role, call.tool.as_str()) {
            (_, "steps") => {
                let steps = steps::read(&call.input)?;
                let there = self.sessions[me].record.session.state == State::Terminal;
                let steps_in = there.then(|| self.went(me).conversations.pop()).flatten();
                let record = &mut self.sessions[me].record;
                (record.session.steps, record.steps_in) = (steps, steps_in);
                self.changed(me);
                Ok("The person sees the list.".into())
            }
            // Only for an orchestrator with its tools over stdin and stdout, which the app has none of. See `called`.
            (Role::Orchestrator, "start_session") => {
                match self.start_session(me, &call.input, None)? {
                    Begun::Yes(text) => Ok(text),
                    Begun::Look(_) => Err("No sandbox can be looked for from here.".into()),
                }
            }
            (Role::Orchestrator, "remember") => {
                let at = now() / 1_000_000;
                let new = notes::change(&self.sessions[me].record.session.notes, &call.input, at)?;
                let waits = self.on_its_way(me);
                let record = &mut self.sessions[me].record;
                let old = &record.session.notes;
                if let Some(known) = &mut record.known {
                    known.follow(old, &new, &waits);
                }
                for t in &mut record.telling {
                    t.before.follow(old, &new, &[]);
                }
                let all = as_text(&new);
                record.session.notes = new;
                self.changed(me);
                Ok(format!("Your notes are now:\n{all}"))
            }
            (Role::Orchestrator, "ask") => {
                let session = &mut self.sessions[me].record.session;
                let id = Uuid::new_v4().to_string();
                session.questions = question::change(&session.questions, &call.input, id, now())?;
                self.changed(me);
                Ok(match call.input["withdraw"] == true {
                    true => "The person no longer sees the question.",
                    false => {
                        "The person sees the question. Their answer arrives as a message, so go on with what doesn't \
                         depend on it."
                    }
                }
                .into())
            }
            (Role::Orchestrator, "search") => self.search(me, &call.input),
            (Role::Orchestrator, "plan") => self.set_plan(me, &call.input),
            (Role::Orchestrator, "list_sessions") => Ok(self.list_children(me)),
            (Role::Orchestrator, "read_session") => {
                let at = self.child(me, arg("name"))?;
                Ok(self.sessions[at].last_part(&self.store))
            }
            (Role::Orchestrator, "message_session") => {
                let at = self.child(me, arg("name"))?;
                let (own, quote) = (passed::unmarked(arg("text")), arg("quote"));
                let mut said = Said::default();
                if !quote.is_empty() {
                    said = self.quoted(me, quote)?;
                } else if own.is_empty() {
                    return Err("There is nothing to send.".into());
                } else {
                    self.is_own(me, arg("text"))?;
                }
                if !own.is_empty() {
                    said.text += &format!("{MARK} Message from the orchestrator {name}:\n\n{own}");
                }
                said.text.truncate(said.text.trim_end().len());
                let along = along(&said.pictures);
                self.send(at, Kind::Report, said)?;
                self.sessions[at].record.owes = true;
                self.save(at);
                self.fill_slots();
                if self.sessions[at].can_start() {
                    return Ok(format!(
                        "It waits for its turn, since {} sessions run already. The session gets it by itself{along}.",
                        self.settings.sessions
                    ));
                }
                Ok(format!("Sent{along}."))
            }
            (Role::Delivery | Role::Exploration, "report") => {
                let answer = self.report(me, arg("kind"), arg("summary"), arg("details"))?;
                self.keep_hindrance(me, arg("hindered"));
                Ok(answer)
            }
            _ => Err(format!("You have no tool named {}.", call.tool)),
        }
    }

    /// Session `me` has said what made its work harder. That goes nowhere but into its own file.
    fn keep_hindrance(&mut self, me: usize, text: &str) {
        if text.is_empty() {
            return;
        }
        let Record {
            session, figures, ..
        } = &self.sessions[me].record;
        let at = now() / 1_000_000;
        if let Err(e) = note_hindrance(&self.config.data, &session.id, figures, at, text) {
            self.note(me, &format!("had a note that could not be saved: {e}"));
        }
    }

    /// What has been said in a session, from its file.
    fn conversation(&self, at: usize) -> Vec<Item> {
        self.store
            .conversation(&self.sessions[at].record.session.id)
    }

    fn tell_conversation(&mut self, at: usize) {
        let whole = Update::Conversation {
            id: self.sessions[at].record.session.id.clone(),
            items: self.conversation(at),
            live: self.sessions[at].live.clone(),
        };
        self.tell(&whole);
    }

    /// The conversations that a session has had before this one. One that can't be read is left out.
    fn earlier(&self, at: usize) -> Vec<(u32, Vec<Item>)> {
        let session = &self.sessions[at].record.session;
        let read = |e: &Earlier| Some((e.n, self.store.earlier(&session.id, e.n).ok()?));
        session.earlier.iter().filter_map(read).collect()
    }

    /// Orchestrator `me` looks for something that it no longer has in front of it. Its sessions' reports are part of
    /// its conversations.
    fn search(&self, me: usize, input: &Value) -> Answer<String> {
        let words = input["words"].as_str().unwrap_or("");
        if words.trim().is_empty() {
            return Err("Give the words to look for.".into());
        }
        let mut all = self.earlier(me);
        all.push((0, before_compact(&self.conversation(me)).to_vec()));
        if all.iter().all(|(_, items)| items.is_empty()) {
            return Err("There is nothing from before this conversation.".into());
        }
        let skip = input["skip"].as_u64().unwrap_or(0) as usize;
        let most = Most {
            hits: 8,
            skip,
            letters: 800,
        };
        let found = search(all.into_iter(), words, &most);
        if found.hits.is_empty() {
            return Ok("Nothing has all of those words. Try fewer, or others.".into());
        }
        Ok(found.as_text(skip))
    }

    /// The person's words must not arrive as the orchestrator's, so it is told how to pass them on.
    fn is_own(&self, me: usize, text: &str) -> Answer<()> {
        let items = self.conversation(me);
        let found = items.iter().rev().find_map(|i| match i.kind {
            Kind::User => passed::copied(text, &i.own_words()).map(String::from),
            _ => None,
        });
        found.map_or(Ok(()), |words| {
            Err(format!(
                "Nothing was sent, since a part of it is what the person wrote: \"{}\". Give that as quote and leave \
                 it out of your own text, so that the session gets it as the person's words.",
                cut(&words, 200)
            ))
        })
    }

    /// What the person wrote to orchestrator `me`, as it is passed on. A quote that isn't theirs is refused.
    fn quoted(&self, me: usize, quote: &str) -> Answer<Said> {
        let r = &self.sessions[me];
        let items = self.conversation(me);
        let theirs = items.iter().rev().filter(|i| i.kind == Kind::User);
        let mut found = theirs.enumerate();
        let Some((later, item)) = found.find(|(_, i)| passed::has(&i.own_words(), quote)) else {
            return Err(
                "The person hasn't written that to you. Copy the quote exactly from one of their messages, or leave \
                 it out and use your own words."
                    .into(),
            );
        };
        let words = item.own_words();
        let part = if passed::has(quote, &words) {
            String::new()
        } else {
            let part = passed::unmarked(quote);
            format!("{}\n\n{part}\n\n", passed::PART)
        };
        let name = &r.record.session.name;
        let minutes = match item.at {
            0 => 0,
            at => (now() / 1_000_000).saturating_sub(at) / 60,
        };
        let text = passed::wrap(&words, name, minutes, later, &part);
        Ok(Said::new(text, item.pictures.clone()))
    }

    /// Nothing is started until it is `found` which sandbox to use, if it is to be in one.
    fn start_child(
        &mut self,
        me: usize,
        input: &Value,
        found: Option<&Found>,
    ) -> Result<Begun, No> {
        let arg = |k: &str| input[k].as_str().unwrap_or("").trim();
        let role = match arg("role") {
            "delivery" => Role::Delivery,
            "exploration" => Role::Exploration,
            _ => return refuse(Refusal::Arguments, "The role is delivery or exploration."),
        };
        let (name, brief, folder) = (arg("name"), arg("brief"), arg("folder"));
        let fits = |c: char| c.is_alphanumeric() || "-_.".contains(c);
        if !name.starts_with(char::is_alphanumeric)
            || name.chars().count() > 40
            || !name.chars().all(fits)
        {
            return refuse(
                Refusal::Arguments,
                "Give a name of at most 40 letters, digits and hyphens that starts with a letter or digit.",
            );
        }
        if brief.is_empty() {
            return refuse(
                Refusal::Arguments,
                "Give a brief. The session knows nothing else.",
            );
        }
        if self.child(me, name).is_ok() {
            return refuse(
                Refusal::Name,
                format!(
                    "You already have a session named {name}. Write to it with message_session."
                ),
            );
        }
        let mine = self.sessions[me].record.session.clone();
        let said = Some(arg("item")).filter(|i| !i.is_empty());
        let plan = mine.plan.as_ref().filter(|p| !p.over);
        let named = plan.and_then(|p| p.named(name));
        let named = named.map(|i| i.key()).filter(|_| role == Role::Delivery);
        // Another for something that is finished is taken to be other work.
        let named = named.filter(|key| !self.is_finished(me, key));
        let item = said.or(named.as_deref());
        if let Some(plan) = plan {
            if plan.gate.is_some() && role == Role::Delivery {
                return refuse(
                    Refusal::Gate,
                    "The plan waits for the person's go. No delivery can start before that.",
                );
            }
            let found = item.map(|i| (i, plan.item(i)));
            if let Some((key, None)) = found {
                return refuse(
                    Refusal::Item,
                    format!("There is no {key} in the plan. Write it as repo#id."),
                );
            }
            if let Some((key, Some(i))) = found
                && matches!(i.start, Start::Hold | Start::Skip)
            {
                return refuse(
                    Refusal::Held,
                    format!("The plan says that {key} doesn't start. Change the plan first."),
                );
            }
            if let Some((_, Some(i))) = found.filter(|_| role == Role::Delivery) {
                self.may_start(me, plan, i)?;
            }
        } else if item.is_some() {
            return refuse(
                Refusal::Item,
                "You have no plan. Set one with the plan tool, or leave item out.",
            );
        }
        let passed = match arg("quote") {
            "" => {
                self.is_own(me, brief).map_err(|e| No(Refusal::Copied, e))?;
                Said::default()
            }
            quote => self.quoted(me, quote).map_err(|e| No(Refusal::Quote, e))?,
        };
        let along = along(&passed.pictures);
        let folder = match folder {
            "" => mine.folder.clone(),
            f if PathBuf::from(f).is_absolute() => f.into(),
            _ => return refuse(Refusal::Arguments, "Give the folder's full path."),
        };
        let mut allowed = std::iter::once(&mine.folder).chain(&mine.repos);
        if !allowed.any(|a| is_inside(&folder, a)) {
            return refuse(
                Refusal::Folder,
                format!(
                    "The person hasn't given you the folder {}. Ask them to add it.",
                    folder.display()
                ),
            );
        }
        let to = match role {
            Role::Delivery => mine.delivers_in(item),
            _ => Where::ThisPc,
        };
        if role == Role::Delivery && item.is_none() && to.is_this_pc() {
            // It may be for one of these, and then it must not start here. The plan doesn't count, since the
            // orchestrator writes that.
            let chosen = mine.items_in.iter().filter(|(_, to)| !to.is_this_pc());
            let there = chosen.filter(|(key, _)| self.is_to_start(me, key));
            let there: Vec<_> = there.map(|(key, _)| key.clone()).collect();
            if !there.is_empty() {
                return refuse(Refusal::Item, which_item(name, &there));
            }
        }
        let mut setup = mine.for_sessions.unwrap_or(mine.setup);
        let mut asks = mine.asks;
        if !arg("model").is_empty() {
            setup.model = arg("model").into();
        }
        if !arg("permission_mode").is_empty() {
            let mode: Mode =
                serde_json::from_value(input["permission_mode"].clone()).or_else(|_| {
                    refuse(
                        Refusal::Arguments,
                        "The permission mode is plan, manual, acceptEdits or auto.",
                    )
                })?;
            if mode > setup.mode {
                let most = setup.mode.word();
                return refuse(
                    Refusal::Mode,
                    format!("The person allows your sessions at most the mode {most}."),
                );
            }
            setup.mode = mode;
            // The orchestrator wants it stricter than not asking at all.
            asks = Asks::AsChosen;
        }
        let other = |e| No(Refusal::Other, e);
        let sandbox = match to {
            Where::ThisPc => None,
            Where::Sandbox => {
                are_there([&folder]).map_err(other)?;
                let has_sbx = self.config.sandboxes.is_some();
                let fits = found.filter(|f| f.folder == folder).map(|f| &f.fits);
                match fits {
                    Some(Fits::One(sandbox)) => Some(sandbox.clone()),
                    None if has_sbx => return Ok(Begun::Look(folder)),
                    _ => {
                        let (told, shown) = not_there(name, &folder, fits);
                        self.add(me, vec![shown]);
                        return refuse(Refusal::Sandbox, told);
                    }
                }
            }
        };
        let new = NewSession {
            name: name.into(),
            role,
            parent: Some(mine.id),
            folder,
            setup,
            for_sessions: None,
            deliveries_in: Where::ThisPc,
            asks,
            brief: passed::unmarked(brief),
        };
        let id = self.create(new, sandbox).map_err(other)?;
        let at = self.find(&id).map_err(other)?;
        let record = &mut self.sessions[at].record;
        record.session.item = item.map(Into::into);
        (record.passed, record.owes) = (passed, true);
        self.send(at, Kind::Report, self.brief_for(at))
            .map_err(other)?;
        self.fill_slots();
        let there = match to {
            Where::ThisPc => String::new(),
            Where::Sandbox => format!(
                " There it has {WHAT_IT_HAS} If your brief points to anything else on this computer, or to work that \
                 hasn't been pushed, write to it now with what it needs."
            ),
        };
        let chosen = match to {
            Where::ThisPc => "",
            Where::Sandbox => " in the repository's sandbox, as the person has chosen",
        };
        if self.sessions[at].can_start() {
            let comma = if chosen.is_empty() { "" } else { "," };
            return Ok(Begun::Yes(format!(
                "{name} waits for its turn, since {} sessions run already. It starts by itself{along}{comma}{chosen}.\
                 {there} Its reports will arrive as messages, so end your turn instead of waiting.",
                self.settings.sessions
            )));
        }
        Ok(Begun::Yes(format!(
            "Started {name}{along}{chosen}.{there} Its reports will arrive as messages, so end your turn instead of \
             waiting."
        )))
    }

    fn list_children(&self, me: usize) -> String {
        let id = &self.sessions[me].record.session.id;
        let mine = self.sessions.iter().map(|r| &r.record);
        let mine = mine.filter(|r| r.session.parent.as_ref() == Some(id));
        let list: Vec<Value> = mine
            .map(|r| {
                let now = now() / 1_000_000;
                let last = r.reports.last().map(|l| {
                    json!({"report":format!("{}: {}", l.kind, l.summary),
                        "minutes_ago":now.saturating_sub(l.at) / 60})
                });
                // Without what reviewers say, which isn't the person's go.
                let pull = r.session.pull.as_ref();
                let pull = pull.map(|p| json!({"url":p.url,"state":p.state}));
                let asks: Vec<_> = r.session.needs.iter().map(|n| &n.tool).collect();
                let mut one = json!({"name":r.session.name,"role":r.session.role,"state":r.session.state,
                    "folder":r.session.folder,"item":r.session.item,"brief":cut(&r.brief, 200),"progress":steps::progress(&r.session.steps),
                    "last_report":last,"pull_request":pull,
                    "waits_for_the_person":asks,"the_person_wrote_to_it":r.direct});
                if r.session.runs_in.is_sandbox() {
                    one["runs_in"] = json!("sandbox");
                }
                one
            })
            .collect();
        // The plan too, since the orchestrator may have forgotten it in a long conversation.
        let mine = &self.sessions[me].record.session;
        let asked: Vec<_> = mine
            .questions
            .iter()
            .map(|q| json!({"name":q.name,"question":q.text}))
            .collect();
        let mut plan = json!(mine.plan);
        let items = plan["items"].as_array_mut().into_iter().flatten();
        let to_start = self.to_start(me);
        for (item, shown) in mine.plan.iter().flat_map(|p| &p.items).zip(items) {
            if to_start.contains(&(item.key(), true)) {
                shown["runs_in"] = json!("sandbox");
            }
        }
        let all = json!({"sessions":list,"plan":plan,"questions_to_the_person":asked});
        serde_json::to_string_pretty(&all).unwrap_or_default()
    }

    fn report(&mut self, me: usize, kind: &str, summary: &str, details: &str) -> Answer<String> {
        if !KINDS.contains(&kind) {
            return Err(format!("The kind is one of {}.", KINDS.join(", ")));
        }
        if summary.is_empty() {
            return Err("Give a summary of one sentence.".into());
        }
        // It becomes part of a heading.
        let summary = summary.split_whitespace().collect::<Vec<_>>().join(" ");
        let summary = passed::unmarked(&summary);
        let record = &mut self.sessions[me].record;
        // Having started isn't what came of it.
        record.owes &= kind == "STARTED";
        let links = pull::find(&summary).or_else(|| pull::find(details));
        if let Some(url) = links.filter(|_| matches!(kind, "PR" | "IN_REVIEW" | "DONE")) {
            // What is known of the same one still holds, unless it is over or may be by now.
            let same = |p: &Pull| p.url == url && !p.is_over() && kind != "DONE";
            if !record.session.pull.as_ref().is_some_and(same) {
                record.session.pull = Some(Pull::new(url));
            }
        } else if let Some(pull) = record.session.pull.as_mut().filter(|_| kind == "DONE") {
            // It may have been merged since the last time, so what is known is too old.
            pull.state = None;
        }
        let details = passed::unmarked(details);
        record.session.reported = Some(Reported {
            kind: kind.into(),
            summary: summary.clone(),
            details: match kind {
                "IN_REVIEW" => cut(&details, 600),
                _ => String::new(),
            },
            at: now() / 1_000_000,
            seen: false,
        });
        record.reports.push(Report {
            kind: kind.into(),
            summary,
            details,
            at: now() / 1_000_000,
            delivered: false,
        });
        // One that was just opened isn't merged yet.
        let fresh = (kind != "DONE").then(|| (Instant::now(), false));
        self.sessions[me].pull_asked = fresh;
        // Kept before it is sent, so that it isn't lost if that fails.
        self.changed(me);
        self.note(me, &format!("reported {kind}"));
        let parent = self.sessions[me].record.session.parent.clone();
        let parent = self.find(&parent.unwrap_or_default())?;
        self.pass_on_reports(parent);
        let arrived = self.sessions[me].record.reports.iter().all(|r| r.delivered);
        Ok(if arrived {
            "The orchestrator has it.".into()
        } else {
            "It is kept, and the orchestrator gets it as soon as it can be reached.".into()
        })
    }

    /// Give an orchestrator the reports that it hasn't been sent, and what else it couldn't be told.
    fn pass_on_reports(&mut self, to: usize) {
        while let Some(text) = self.sessions[to].record.unheard.first().cloned() {
            if let Err(e) = self.send(to, Kind::Report, &text) {
                return self.note(to, &format!("still can't be told: {e}"));
            }
            self.sessions[to].record.unheard.remove(0);
            self.save(to);
        }
        let id = self.sessions[to].record.session.id.clone();
        for at in 0..self.sessions.len() {
            if self.sessions[at].record.session.parent.as_ref() != Some(&id) {
                continue;
            }
            for i in 0..self.sessions[at].record.reports.len() {
                let record = &self.sessions[at].record;
                let (name, r) = (&record.session.name, &record.reports[i]);
                if r.delivered {
                    continue;
                }
                let mut text = match r.kind.as_str() {
                    PULL => format!(
                        "{MARK} The pull request of session {name} {}\n\n{}",
                        r.summary, r.details
                    ),
                    kind => format!(
                        "{MARK} Automated report from session {name}: {kind}: {}\n\n{}",
                        r.summary, r.details
                    ),
                };
                // Not while the hub is asking what has become of its pull request. That is told when it is known.
                let asks = record
                    .session
                    .pull
                    .as_ref()
                    .is_some_and(|p| p.state.is_none());
                let ready = self.ready_after(to, at);
                if (r.kind == PULL || r.kind == "DONE" && !asks) && !ready.is_empty() {
                    text = format!(
                        "{}\n\nThis was the last that these items in your plan waited for: {}",
                        text.trim_end(),
                        ready.join(", ")
                    );
                }
                if !record.direct.is_empty() {
                    text = format!(
                        "{}\n\n{MARK} End of the report. Since you last heard from it, the person has written this to it directly:\n\n{}",
                        text.trim_end(),
                        record.direct.join("\n\n")
                    );
                }
                if let Err(e) = self.send(to, Kind::Report, text.trim_end()) {
                    return self.note(to, &format!("did not get a report: {e}"));
                }
                self.sessions[at].record.direct.clear();
                self.sessions[at].record.reports[i].delivered = true;
                self.save(at);
            }
        }
    }

    fn turn_ended(&mut self, at: usize, v: &Value) {
        let how = v["terminal_reason"].as_str().or(v["subtype"].as_str());
        self.note(at, &format!("turn ended, {}", one_word(how)));
        let r = &mut self.sessions[at];
        // Claude Code gives what the conversation has cost so far, and not what the turn did.
        let spent = millionths(&v["total_cost_usd"]).or(r.spent);
        let before = std::mem::replace(&mut r.spent, spent);
        let cost = spent.zip(before).map_or(0, |(s, b)| s.saturating_sub(b));
        r.record.figures.count(|c| {
            c.turns += 1;
            c.cost += cost;
        });
        self.sessions[at].record.telling = self.on_its_way(at);
        let aborted = how.is_some_and(|h| h.starts_with("aborted"));
        let r = &mut self.sessions[at];
        let began = std::mem::take(&mut r.at_work);
        let failure = Failure::of_turn(v, r.failure.take(), began);
        r.begun.clear();
        // When the hub ends it cuts turns short, and the next one goes by the transcript.
        if !self.quitting {
            if r.untouched.is_some() {
                // Claude Code began this turn itself, and what is kept goes along with the next message.
            } else if r.follows {
                let given = v["user_message_uuids"].as_array();
                let given = given.into_iter().flatten().filter_map(Value::as_str);
                let given: Vec<&str> = given.collect();
                r.record.unanswered.retain(|u| !given.contains(&&*u.id));
            } else if began {
                // Without a turn Claude Code only said why it can't go on with the conversation, and ends. Those that
                // wait for the next process haven't been seen by this one.
                let answered = r.record.unanswered.len().saturating_sub(r.waiting.len());
                r.record.unanswered.drain(..answered);
            }
            // Messages that came during the turn and get one of their own.
            let waits = match r.untouched {
                Some(_) => !r.waiting.is_empty(),
                None => !r.record.unanswered.is_empty(),
            };
            let record = &mut r.record;
            record.in_turn = waits;
            record.figures.turn_over();
            // It has its instructions and its brief.
            record.begun_there = false;
            if v["is_error"] != true {
                record.resumed = 0;
            }
        }
        self.save(at);
        let r = &self.sessions[at];
        // A refused request has said so in the conversation already.
        let told = r.last == Some(Kind::Error);
        if v["is_error"] == true && !aborted && !told {
            let why = v["errors"][0].as_str().or(v["result"].as_str());
            let why = why.or(how).unwrap_or("Claude Code didn't say why.");
            self.add(at, vec![Item::new(Kind::Error, "The turn failed", why)]);
        }
        // With a message that waits, the next turn begins at once.
        let goes_on = self.sessions[at].record.in_turn;
        if self.sessions[at].record.session.needs.is_empty() {
            self.set_state(at, if goes_on { State::Working } else { State::Idle });
        }
        if v["is_error"] == true && !aborted {
            self.had_an_error(at, failure);
            self.sessions[at].failure = Some(failure).filter(|f| *f == Failure::Resume);
            if !goes_on || self.quitting {
                self.tell_parent(at, "had an error and has stopped working", false);
            }
        } else if !aborted && !self.quitting {
            self.tell_if_silent(at);
        }
    }

    /// Claude Code tells what becomes of a message. The end of a turn says which were in it, so this is for those that
    /// never get one, such as one that Claude had already.
    fn follow(&mut self, at: usize, v: &Value) {
        let r = &mut self.sessions[at];
        let state = v["state"].as_str().unwrap_or("");
        r.follows = true;
        let Some(id) = v["command_uuid"].as_str() else {
            return;
        };
        if state == "started" {
            r.begun.push(id.into());
        }
        if self.quitting || matches!(state, "queued" | "started") {
            return;
        }
        let before = r.record.unanswered.len();
        r.record.unanswered.retain(|u| u.id != id);
        if r.record.unanswered.len() == before {
            return;
        }
        let over = r.record.unanswered.is_empty() && !r.at_work;
        if over {
            r.record.in_turn = false;
        }
        self.note(
            at,
            &format!("had a message without a turn, {}", one_word(Some(state))),
        );
        self.save(at);
        if state != "completed" {
            let why = "Claude Code put it aside. Send it again if it still matters.";
            let title = "A message did not reach Claude";
            self.add(at, vec![Item::new(Kind::Error, title, why)]);
        }
        if over {
            if self.sessions[at].record.session.needs.is_empty() {
                self.set_state(at, State::Idle);
            }
            self.tell_if_silent(at);
        }
    }

    /// The person has gone on without what they wrote and Claude never got, so it must not be done later. What comes from
    /// the hub is still news.
    fn let_go(&mut self, at: usize) {
        let known = self.transcript(at).is_ok();
        let unanswered = &mut self.sessions[at].record.unanswered;
        if let Some(told) = leave_out_the_persons(unanswered, known) {
            self.add(at, vec![told]);
            self.save(at);
        }
    }

    /// A session that stops without saying what came of its work would leave its orchestrator waiting.
    fn tell_if_silent(&mut self, at: usize) {
        let r = &mut self.sessions[at];
        let waits = !r.record.running.is_empty() || !r.record.session.needs.is_empty();
        if !r.is_child() || !r.record.owes || r.record.in_turn || waits {
            return;
        }
        r.record.owes = false;
        r.record.figures.count(|c| c.silent += 1);
        let items = self.store.conversation(&r.record.session.id);
        let said = items.iter().rev().find(|i| i.kind == Kind::Assistant);
        let said = said.map_or("", |i| i.text.as_str());
        let text = format!(
            "{MARK} Session {} has ended its turn without a report, and does nothing until someone writes to it. The \
             last it said:\n\n{}",
            r.record.session.name,
            passed::unmarked(&cut(said, 1500))
        );
        self.save(at);
        self.wake_parent(at, &text);
    }

    /// An orchestrator waits for reports, and a session that failed sends none. When it `keeps` messages, the orchestrator
    /// would otherwise write them again.
    fn tell_parent(&mut self, at: usize, what: &str, keeps: bool) {
        let s = &self.sessions[at].record.session;
        let text = format!(
            "{MARK} Session {} {} It won't go on by itself. Write to it with message_session to have it go on, \
             or tell the person if it keeps failing.{}",
            s.name,
            with_full_stop(what),
            if keeps { KEPT } else { "" }
        );
        self.sessions[at].record.owes = false;
        self.wake_parent(at, &text);
    }

    fn wake_parent(&mut self, at: usize, text: &str) {
        let parent = self.sessions[at].record.session.parent.as_ref();
        let Some(parent) = parent.and_then(|p| self.find(p).ok()) else {
            return;
        };
        if let Err(e) = self.send(parent, Kind::Report, text) {
            self.note(
                parent,
                &format!("has yet to hear that a session stopped: {e}"),
            );
            self.sessions[parent].record.unheard.push(text.into());
            self.save(parent);
        }
    }
}

impl Run {
    fn new(record: Record) -> Self {
        Run {
            record,
            token: Uuid::new_v4().to_string(),
            last: None,
            ends: 0,
            commands: vec![],
            live: String::new(),
            process: None,
            quiet_since: Instant::now(),
            unsettled: vec![],
            number: 0,
            spent: None,
            waiting: vec![],
            follows: false,
            begun: vec![],
            tried: vec![],
            at_work: false,
            failure: None,
            untouched: None,
            cut_off: false,
            urgent: false,
            busy: false,
            plain: false,
            outdated: false,
            never_asks: false,
            has_said: false,
            began_with: vec![],
            copied: None,
            settled: false,
            left: None,
            uncounted: None,
            clears: false,
            by_proxy: false,
            on_key: None,
            started_with: String::new(),
            to_terminal: false,
            pull_asked: None,
        }
    }

    /// Instead of starting another for the same work. One that an error has stopped may be beyond help.
    fn can_be_written_to(&self) -> bool {
        self.record.session.can_go_on() && self.last != Some(Kind::Error)
    }

    /// The session as windows get it.
    fn told(&self) -> Session {
        let running = &self.record.running;
        Session {
            under_way: running.awake && !running.is_empty(),
            used: self.record.figures.used(),
            ..self.record.session.clone()
        }
    }

    fn whole(&self) -> Update {
        Update::Whole {
            session: self.told(),
            failed: self.last == Some(Kind::Error),
        }
    }

    fn told_commands(&self) -> Update {
        Update::Commands {
            id: self.record.session.id.clone(),
            all: self.commands.clone(),
        }
    }

    /// A turn is under way, or a message is on its way to Claude.
    fn in_turn(&self) -> bool {
        self.record.in_turn && !self.cut_off
    }

    /// Claude Code ended by itself. Some commands are only in the transcript when they are done, and one that ended it
    /// would do it again.
    fn leave_out_begun_commands(&mut self) {
        let begun = &self.begun;
        let keep = |m: &Said| !begun.contains(&m.id) || !is_command(&m.text);
        self.record.unanswered.retain(keep);
    }

    /// The person clears the session, so nothing goes on with a turn that was cut off.
    fn drop_cut_off(&mut self) {
        self.cut_off = false;
        self.record.resumed = 0;
        self.record.figures.turn_over();
    }

    /// Started by an orchestrator, or at least not one itself.
    fn is_child(&self) -> bool {
        self.record.session.role != Role::Orchestrator
    }

    fn can_start(&self) -> bool {
        self.record.session.state == State::Queued && self.process.is_none() && !self.busy
    }

    fn takes_slot(&self) -> bool {
        let starting = self.busy && self.record.session.state == State::Queued;
        self.is_child() && (self.process.is_some() || starting)
    }

    /// Said so itself, and nothing is under way.
    fn is_done(&self) -> bool {
        let last = self.record.reports.last();
        let quiet = self.process.is_none() && !self.busy;
        quiet
            && self.record.session.state == State::Stopped
            && last.is_some_and(|r| matches!(r.kind.as_str(), "DONE" | PULL))
    }

    /// Since when nothing would be lost if its process ended. `None` when something would, or there is none.
    fn idle_since(&self) -> Option<Instant> {
        let running = self.process.as_ref().is_some_and(|p| !p.is_stopping());
        let idle = self.record.session.state == State::Idle && !self.record.in_turn;
        let alone = self.record.running.is_empty();
        (running && idle && alone).then_some(self.quiet_since)
    }

    /// The end of the conversation, for its orchestrator.
    fn last_part(&self, store: &Store) -> String {
        const ITEMS: usize = 20;
        const LETTERS: usize = 1500;
        let mut s = format!("It is {:?}.\n", self.record.session.state).to_lowercase();
        let items = store.last_of(&self.record.session.id, ITEMS);
        // What a sandbox writes outside the conversation is only for the person.
        for i in items
            .iter()
            .filter(|i| ![FROM_SANDBOX, HELP].contains(&&*i.title))
        {
            let text = if is_half(&i.text) {
                format!("Its {FOR_ITS_ORCHESTRATOR}.")
            } else {
                cut(&i.text, LETTERS)
            };
            s += &format!("\n{:?} {}\n{text}\n", i.kind, i.title);
            if !i.pictures.is_empty() {
                s += &format!("({})\n", pictures::count(i.pictures.len()));
            }
        }
        s
    }

    fn write(&self, line: &Value) {
        if let Some(p) = &self.process {
            p.write(line);
        }
    }
}

/// So that an orchestrator knows that it needn't describe them.
/// What the person was asked and what they answered, for the session. After several lines the answer stands apart, or it
/// would be read as part of a list that the question ends with.
fn with_answer(question: &str, answer: &str) -> String {
    let apart = if question.contains('\n') {
        "\n\n"
    } else {
        "\n"
    };
    format!("{question}{apart}{answer}")
}

fn along(pictures: &[String]) -> String {
    match pictures.len() {
        0 => String::new(),
        n => format!(", with {} from the person", pictures::count(n)),
    }
}

/// The first `letters` of a text.
fn cut(text: &str, letters: usize) -> String {
    let end = text.char_indices().nth(letters);
    end.map_or(text.into(), |(at, _)| format!("{} …", &text[..at]))
}

/// Whether a message from the hub is only about what was under way when it was sent. It may have news after it.
fn is_of_the_moment(text: &str) -> bool {
    text == CUT_OFF || text.starts_with(TIDY)
}

/// The title of what sbx or something in a sandbox wrote when it went wrong.
const FROM_SANDBOX: &str = "What the sandbox wrote";

const NOT_CLEARED: &str = "The conversation was not cleared";

/// The title of what the person can do about it.
const HELP: &str = "What you can do";

const FLAG_OF_NEVER: &str = "--dangerously-skip-permissions";

const REFUSED_NEVER: &str = "Claude Code doesn't start without permission prompts in this sandbox, such as when it runs \
                             as root there. Let this session ask for permission as chosen for it, or change the \
                             sandbox, and then write to it.";

const ASKS_ANYWAY: &str = "You have chosen that this session never asks for permission, but Claude Code's settings in \
                           the sandbox don't allow that. So it asks.";

const NEVER_LATER: &str = "This session still asks for permission, since something runs in the background or is planned \
                           for later. When nothing is left of that, it never asks.";

fn from_sandbox(said: &str) -> Vec<Item> {
    match said.trim() {
        "" => vec![],
        said => vec![Item::new(Kind::Error, FROM_SANDBOX, said)],
    }
}

/// What Claude Code calls something, for the log. That never has what was said, and in a sandbox anything could be
/// written in its place.
fn one_word(word: Option<&str>) -> &str {
    let fits = |c: char| c.is_ascii_lowercase() || c == '_';
    let word = word.filter(|w| (1..=40).contains(&w.len()) && w.chars().all(fits));
    word.unwrap_or(UNKNOWN)
}

/// A reason can have its own already.
fn with_full_stop(text: &str) -> String {
    format!("{}.", text.strip_suffix('.').unwrap_or(text))
}

/// What the person sees when Claude never got so many messages, or when it isn't `known` whether it did.
fn told_of_kept(n: usize, known: bool) -> Option<Item> {
    let text = match n {
        0 => return None,
        _ if !known => {
            "It isn't known yet what Claude got before this. What it didn't get goes along with the next message.".into()
        }
        1 => "Claude never got 1 message. It is kept, and goes along with the next one.".into(),
        n => {
            format!("Claude never got {n} messages. They are kept, and go along with the next one.")
        }
    };
    Some(Item::new(Kind::Note, "", text))
}

/// Take what the person wrote out of the messages that are kept, and say so if there was any. `known` is as in
/// `told_of_kept`.
fn leave_out_the_persons(kept: &mut Vec<Said>, known: bool) -> Option<Item> {
    let before = kept.len();
    kept.retain(|m| m.text.starts_with(MARK));
    let why = match known {
        true => "What you wrote before this and Claude never got isn't sent any more.",
        false => {
            "It isn't known if Claude got what you wrote last before this. It isn't sent again."
        }
    };
    (kept.len() < before).then(|| Item::new(Kind::Note, "", why))
}

/// What an earlier hub didn't keep of a session's last report.
fn bring_up_to_date(record: &mut Record) {
    let last = record.reports.iter().rfind(|r| r.kind != PULL);
    let (Some(last), Some(reported)) = (last, record.session.reported.as_mut()) else {
        return;
    };
    if reported.at > 0 {
        return;
    }
    reported.at = last.at;
    if last.kind == "IN_REVIEW" {
        reported.details = cut(&last.details, 600);
    }
    if last.kind == "DONE" {
        return;
    }
    let mut kinds = record.reports.iter().rev();
    let url = kinds.find_map(|r| match r.kind.as_str() {
        "PR" | "IN_REVIEW" => pull::find(&r.summary).or_else(|| pull::find(&r.details)),
        _ => None,
    });
    record.session.pull = url.map(Pull::new);
}

fn has_the_person(items: &[Item]) -> bool {
    items.iter().any(|i| i.kind == Kind::User)
}

/// Microseconds since 1970.
fn now() -> u64 {
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
    since_1970.map_or(0, |d| d.as_micros() as u64)
}

fn check_settings(s: &Settings) -> Answer<()> {
    if !IDLE_MINUTES.contains(&s.idle_minutes) || !SESSIONS.contains(&s.sessions) {
        return Err("That is outside what the app can use.".into());
    }
    // It goes into what is sent to Slack.
    let user = &s.slack.user;
    if user.len() > 40 || !user.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err("That isn't a member ID. It looks like U012AB3CD.".into());
    }
    match &s.for_new {
        Some(new) => check_setups(&new.own, Some(&new.for_sessions)),
        None => Ok(()),
    }
}

/// The name without spaces around it.
fn check_name(name: &str) -> Answer<&str> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.contains(char::is_control) {
        return Err("Give it a name of at most 60 characters.".into());
    }
    Ok(name)
}

fn check_setups(own: &Setup, for_sessions: Option<&Setup>) -> Answer<()> {
    // The model goes on a command line.
    let fits = |c: char| c.is_ascii_alphanumeric() || "-_.:@/[]".contains(c);
    let good = |m: &str| (1..100).contains(&m.len()) && !m.starts_with('-') && m.chars().all(fits);
    let mut models = [Some(own), for_sessions]
        .into_iter()
        .flatten()
        .map(|s| &s.model);
    match models.find(|m| !good(m)) {
        Some(m) => Err(format!("{m:?} is not the name of a model.")),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reason_gets_one_full_stop() {
        assert_eq!(with_full_stop("It is gone."), "It is gone.");
        assert_eq!(with_full_stop("It is gone"), "It is gone.");
        // Other marks are left as they are.
        assert_eq!(with_full_stop("Is it gone?"), "Is it gone?.");
        assert_eq!(with_full_stop("It is gone…"), "It is gone….");
    }
}
