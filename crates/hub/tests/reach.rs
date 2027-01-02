//! How sessions reach the hub's tools: over HTTP on this PC, and over stdin and stdout in a sandbox.
mod common;

use common::{Folder, LONG, STAND_IN};
use hub::hub::{Config, Hub};
use hub::terminal::InTerminal;
use hub_core::conversation::{Item, Kind};
use hub_core::session::{Mode, Role, Session, Setup, State, Update};
use hub_core::wire::{NewSession, Request};
use serde_json::{Value, json};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

type Start = fn(Config) -> Result<Hub, hub::hub::StartError>;
const ON_THIS_PC: Start = Hub::start;
const IN_A_SANDBOX: Start = Hub::start_as_in_a_sandbox;

struct Try {
    folder: Folder,
    hub: Hub,
    updates: Receiver<Update>,
    sessions: Vec<Session>,
}

impl Try {
    fn new(start: Start) -> Self {
        Self::within(Folder::new(), start)
    }

    fn within(folder: Folder, start: Start) -> Self {
        let hub = start(Config {
            data: folder.0.join("data"),
            claude: Some(STAND_IN.into()),
            claude_config: Some(folder.0.join("claude")),
            program: Some(STAND_IN.into()),
            sandboxes: None,
            idle: None,
            ask_pull: |_| Err("Nobody to ask.".into()),
            slack: Default::default(),
        })
        .unwrap();
        let (tx, updates) = channel();
        hub.subscribe(move |u| tx.send(u.clone()).is_ok());
        Try {
            folder,
            hub,
            updates,
            sessions: vec![],
        }
    }

    /// As when the hub is restarted.
    fn again(self, start: Start) -> Self {
        Self::within(self.end(), start)
    }

    fn end(self) -> Folder {
        self.hub.ask(Request::Quit).unwrap();
        self.hub.wait();
        self.folder
    }

    fn orchestrator(&self) -> String {
        let folder = self.folder.0.join("work");
        std::fs::create_dir_all(&folder).unwrap();
        let new = NewSession {
            name: "one".into(),
            role: Role::Orchestrator,
            parent: None,
            folder,
            setup: Setup {
                model: "sonnet".into(),
                mode: Mode::Manual,
            },
            for_sessions: None,
            deliveries_in: Default::default(),
            asks: Default::default(),
            brief: String::new(),
        };
        self.hub.ask(Request::Create(new)).unwrap().unwrap()
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self) -> bool) {
        while !done(self) {
            let update = self.updates.recv_timeout(LONG);
            match update.unwrap_or_else(|_| panic!("never {what}: {:#?}", self.sessions)) {
                Update::Whole { session, .. } | Update::Changed { session } => {
                    self.sessions.retain(|s| s.id != session.id);
                    self.sessions.push(session);
                }
                _ => {}
            }
        }
    }

    fn named(&self, name: &str) -> Option<&Session> {
        self.sessions.iter().find(|s| s.name == name)
    }

    fn send(&self, session: &str, text: &str) {
        let (session, text) = (session.into(), text.into());
        let pictures = vec![];
        let request = Request::Send {
            session,
            text,
            pictures,
        };
        self.hub.ask(request).unwrap();
    }

    /// What was said, from its file.
    fn items(&self, session: &str) -> Vec<Item> {
        let file = self.file(session, "conversation.jsonl");
        let lines = std::fs::read_to_string(file).unwrap_or_default();
        lines
            .lines()
            .filter_map(|l| serde_json::from_str(l).ok())
            .collect()
    }

    /// Say this, and give what the session said last when the turn has ended.
    fn turn(&mut self, session: &str, text: &str) -> String {
        let before = self.items(session).len();
        self.send(session, text);
        self.until("answered", |t| {
            let idle = |s: &&Session| s.id == session && s.state == State::Idle;
            t.sessions.iter().find(idle).is_some()
                && t.items(session)[before..]
                    .iter()
                    .any(|i| i.kind == Kind::Assistant)
        });
        self.items(session).pop().unwrap().text
    }

    fn file(&self, session: &str, name: &str) -> std::path::PathBuf {
        self.folder.0.join("data/sessions").join(session).join(name)
    }

    /// The server in the MCP settings that the session was last started with.
    fn server(&self, session: &str) -> Value {
        let file = std::fs::read(self.file(session, "mcp.json")).unwrap();
        let all: Value = serde_json::from_slice(&file).unwrap();
        all["mcpServers"]["hub"].clone()
    }
}

const STEPS: &str = r#"call steps {"steps":[{"text":"Try","state":"now"}]}"#;
const SEEN: &str = "The hub said: The person sees the list.";

#[test]
fn a_session_in_a_sandbox_uses_the_tools_over_stdio() {
    let mut t = Try::new(IN_A_SANDBOX);
    let id = t.orchestrator();
    assert_eq!(t.turn(&id, STEPS), SEEN);
    assert_eq!(t.server(&id)["type"], "sdk");
    assert!(!t.server(&id).to_string().contains("Bearer"));

    // One that it starts reports as itself, and has no orchestrator's tools.
    let report = json!({"kind":"DONE","summary":"All good","details":"","name":"one"});
    let brief = format!("call report {report}");
    let start = json!({"name":"two","role":"exploration","brief":brief});
    t.send(&id, &format!("call start_session {start}"));
    t.until("reported", |t| {
        let two = t.named("two");
        two.is_some_and(|s| s.reported.is_some() && s.state == State::Idle)
    });
    assert!(t.named("one").unwrap().reported.is_none());
    let two = t.named("two").unwrap().id.clone();
    assert_eq!(
        t.turn(&two, "call list_sessions {}"),
        "The hub said: You have no tool named list_sessions."
    );
    let heard = |i: &Item| i.kind == Kind::Report && i.text.contains("DONE: All good");
    assert_eq!(t.items(&id).iter().filter(|i| heard(i)).count(), 1);
    t.end();
}

#[test]
fn a_report_counts_once_when_claude_code_ends_before_the_answer() {
    let mut t = Try::new(IN_A_SANDBOX);
    let id = t.orchestrator();
    let start = json!({"name":"two","role":"exploration","brief":"hello"});
    t.turn(&id, &format!("call start_session {start}"));
    t.until("ready", |t| {
        t.named("two").is_some_and(|s| s.state == State::Idle)
    });
    let two = t.named("two").unwrap().id.clone();
    let report = json!({"kind":"PARKED","summary":"Once","details":""});
    t.send(&two, &format!("hangup report {report}"));
    let once = |t: &Try| {
        let items = t.items(&id);
        let heard = items.iter().filter(|i| i.kind == Kind::Report);
        heard.filter(|i| i.text.contains("PARKED: Once")).count()
    };
    t.until("ended", |t| {
        t.named("two").unwrap().state == State::Stopped && once(t) > 0
    });
    t = t.again(IN_A_SANDBOX);
    t.turn(&two, "hello");
    assert_eq!(once(&t), 1);
    t.end();
}

#[test]
fn a_call_that_comes_when_the_hub_ends_is_not_carried_out() {
    let mut t = Try::new(IN_A_SANDBOX);
    let id = t.orchestrator();
    t.send(&id, &STEPS.replacen("call", "parting", 1));
    t.until("at work", |t| {
        t.items(&id).iter().any(|i| i.kind == Kind::Tool)
    });
    // It gets no answer, so the session does it again when the next hub has it go on.
    t = t.again(IN_A_SANDBOX);
    t.until("went on", |t| {
        t.named("one").is_some_and(|s| s.state == State::Idle)
    });
    assert!(t.named("one").unwrap().steps.is_empty());
    assert_eq!(t.turn(&id, STEPS), SEEN);
    t.end();
}

#[test]
fn nothing_gives_a_session_on_this_pc_its_tools_over_stdio() {
    let t = Try::new(ON_THIS_PC);
    let id = t.orchestrator();
    let folder = t.end();
    // Words that somebody could think would do it.
    for file in ["settings.json", &format!("sessions/{id}/session.json")] {
        let file = folder.0.join("data").join(file);
        let all = std::fs::read(&file).unwrap_or(b"{}".into());
        let mut all: Value = serde_json::from_slice(&all).unwrap();
        for (k, v) in [
            ("place", "Sandbox"),
            ("reach", "Stdio"),
            ("sandbox", "true"),
        ] {
            all[k] = v.into();
        }
        std::fs::write(file, all.to_string()).unwrap();
    }
    let mut t = Try::within(folder, ON_THIS_PC);
    assert_eq!(t.turn(&id, STEPS), SEEN);
    assert_eq!(t.server(&id)["type"], "http");
    // Not even when Claude Code would send it so.
    let refused = t.turn(&id, &STEPS.replacen("call", "smuggle", 1));
    assert_eq!(refused, "The hub said: not supported by this host");
    t.end();
}

#[test]
fn a_list_that_the_tools_are_not_on_holds_on_this_pc() {
    let mut t = Try::new(ON_THIS_PC);
    std::fs::create_dir_all(t.folder.0.join("claude")).unwrap();
    std::fs::write(t.folder.0.join("claude/denied"), "").unwrap();
    let id = t.orchestrator();
    t.turn(&id, "hello");
    let missing = |i: &&Item| i.title == "The hub's tools are missing";
    assert_eq!(t.items(&id).iter().filter(missing).count(), 1);
    t.end();
}

#[test]
fn a_conversation_goes_on_when_the_way_changes() {
    let mut t = Try::new(ON_THIS_PC);
    let id = t.orchestrator();
    for (start, kind) in [(IN_A_SANDBOX, "sdk"), (ON_THIS_PC, "http")] {
        assert_eq!(t.turn(&id, STEPS), SEEN);
        t = t.again(start);
        assert_eq!(t.turn(&id, STEPS), SEEN);
        assert_eq!(t.server(&id)["type"], kind);
    }
    assert_eq!(t.turn(&id, "count"), "You have sent 5 messages.");
    t.end();
}

#[test]
fn in_a_terminal_the_tools_go_over_http() {
    let mut t = Try::new(IN_A_SANDBOX);
    let id = t.orchestrator();
    t.turn(&id, "hello");
    let session = id.clone();
    let run = t.hub.ask(Request::ToTerminal { session }).unwrap().unwrap();
    let run: InTerminal = serde_json::from_str(&run).unwrap();
    t.until("left alone", |t| {
        t.named("one").unwrap().state == State::Terminal
    });
    assert_eq!(t.server(&id)["type"], "http");
    let mut c = Command::new(&run.program);
    c.args(&run.args).current_dir(&run.folder);
    c.env("CLAUDE_CONFIG_DIR", run.config.as_ref().unwrap());
    let mut child = c.stdin(Stdio::piped()).spawn().unwrap();
    writeln!(child.stdin.take().unwrap(), "{STEPS}").unwrap();
    assert!(child.wait().unwrap().success());
    t.until("has steps", |t| !t.named("one").unwrap().steps.is_empty());

    let session = id.clone();
    t.hub.ask(Request::FromTerminal { session }).unwrap();
    assert_eq!(t.turn(&id, STEPS), SEEN);
    // The token was only for the terminal.
    assert_eq!(t.server(&id)["type"], "sdk");
    t.end();
}
