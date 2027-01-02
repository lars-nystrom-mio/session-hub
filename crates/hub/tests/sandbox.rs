//! A process in a sandbox, with a stand-in for `sbx`.
mod common;

use common::{Folder, LONG, Made};
use hub::process::{Output, Process};
use hub::sandbox::{Sandbox, Settled, Why};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use uuid::Uuid;

/// For what hangs. Long enough for a busy PC to start a few programs.
const SHORT: Duration = Duration::from_secs(8);

struct Try {
    folder: Folder,
    made: Made,
    sandbox: Sandbox,
    conversation: Uuid,
}

type Ended = (String, bool, Option<Result<(), String>>);

impl Try {
    fn new() -> Self {
        let made = Made::new();
        Try {
            folder: Folder::new(),
            sandbox: Sandbox {
                sbx: common::SBX.into(),
                name: made.name.clone(),
                patience: LONG,
            },
            made,
            conversation: Uuid::new_v4(),
        }
    }

    fn copy(&self) -> PathBuf {
        self.folder.0.join("transcript.jsonl")
    }

    fn settle(&self) -> Result<Settled, Why> {
        let settled = self.sandbox.settle(self.conversation, &self.copy());
        settled.map_err(|t| t.why)
    }

    fn start(&self, resume: bool) -> (Process, Receiver<Output>) {
        let flag = if resume { "--resume" } else { "--session-id" };
        let claude = [
            "-p",
            "--mcp-config",
            "{}",
            flag,
            &self.conversation.to_string(),
        ];
        let claude = claude.map(String::from);
        let (command, opening) =
            self.sandbox
                .start("/c/work", self.conversation, &claude, "Be good.\nAlways.");
        let inside = self.sandbox.inside(self.conversation, opening, self.copy());
        let (tx, rx) = channel();
        let tell = move |o| drop(tx.send(o));
        (Process::start_in(command, Some(inside), tell).unwrap(), rx)
    }
}

fn say(p: &Process, text: &str) {
    p.write(&json!({"type":"user","message":{"role":"user","content":text}}));
}

fn until_line(from: &Receiver<Output>, kind: &str) -> Value {
    loop {
        match from.recv_timeout(LONG).expect("a line") {
            Output::Line(v) if v["type"] == kind => return v,
            Output::Line(_) => {}
            Output::Ended { why, .. } => panic!("ended before {kind}: {why}"),
        }
    }
}

fn until_ended(from: &Receiver<Output>) -> Ended {
    loop {
        if let Output::Ended { why, by_app, after } = from.recv_timeout(LONG).expect("an end") {
            return (why, by_app, after);
        }
    }
}

#[test]
fn nothing_is_written_before_it_is_ready() {
    let t = Try::new();
    let (mut p, rx) = t.start(false);
    // The stand-in ends with an error if this comes too early.
    say(&p, "instructions");
    until_line(&rx, "result");
    let said = std::fs::read_to_string(t.made.transcript(t.conversation).unwrap()).unwrap();
    assert!(said.contains(r"Be good.\nAlways."), "{said}");
    p.stop(LONG);
    let (why, by_app, after) = until_ended(&rx);
    assert!(why.starts_with("exit code: 0"), "{why}");
    // It ended as it should, so there is nothing to see to.
    assert_eq!((by_app, after), (false, None));
    assert_eq!(t.made.calls(), ["start"]);
}

#[test]
fn claude_code_can_end_at_once_with_input_on_its_way() {
    let t = Try::new();
    let (p, rx) = t.start(true); // There is nothing to resume.
    (0..50).for_each(|_| say(&p, "hello"));
    let (why, by_app, after) = until_ended(&rx);
    assert!(why.starts_with("exit code: 1\n"), "{why}");
    assert!(why.contains("No conversation found"));
    assert!(!p.is_stopping());
    assert_eq!((by_app, after), (false, Some(Ok(()))));
    assert_eq!(t.made.calls(), ["start", "free"]);
}

#[test]
fn what_goes_on_inside_is_ended_before_the_end_is_told() {
    let t = Try::new();
    let (mut p, rx) = t.start(false);
    say(&p, "silent");
    until_line(&rx, "system");
    p.stop(Duration::ZERO);
    let (_, by_app, after) = until_ended(&rx);
    assert_eq!((by_app, after), (true, Some(Ok(()))));
    assert_eq!(t.made.calls(), ["start", "ended"]);
    let copy = std::fs::read(t.copy()).unwrap();
    assert!(!copy.is_empty());
    assert_eq!(
        copy,
        std::fs::read(t.made.transcript(t.conversation).unwrap()).unwrap()
    );
}

#[test]
fn only_one_process_has_a_conversation() {
    let t = Try::new();
    let (mut p, rx) = t.start(false);
    say(&p, "hello");
    until_line(&rx, "result");
    let (_second, second) = t.start(true);
    // And what has it isn't ended by that, which would happen if the second saw to the sandbox. So not here.
    t.made.does("held");
    let (why, by_app, after) = until_ended(&second);
    assert!(
        why.contains("75") && why.contains("still has this conversation"),
        "{why}"
    );
    assert_eq!((by_app, after), (false, Some(Err("Held".into()))));
    say(&p, "hello again");
    until_line(&rx, "result");
    p.stop(LONG);
    until_ended(&rx);
}

#[test]
fn a_sandbox_that_has_stopped_is_not_started_to_see_to_it() {
    let t = Try::new();
    let (mut p, rx) = t.start(false);
    say(&p, "silent");
    until_line(&rx, "system");
    t.made.stop();
    p.stop(Duration::ZERO);
    assert!(until_ended(&rx).2.unwrap().is_err());
    assert_eq!(t.made.calls(), ["start"]);
    assert!(t.made.has_stopped());
}

fn is_given_up(does: &str, why: &str) {
    let mut t = Try::new();
    t.sandbox.patience = SHORT;
    t.made.does(does);
    let (p, rx) = t.start(false);
    say(&p, "hello");
    let (told, by_app, _) = until_ended(&rx);
    assert!(told.starts_with(why), "{told}");
    assert!(by_app);
}

#[test]
fn getting_ready_has_a_limit() {
    is_given_up("hangs", "The sandbox didn't get ready in time");
}

#[test]
fn so_has_claude_code_when_the_sandbox_is_ready() {
    let why = "Claude Code didn't get going in the sandbox in time";
    is_given_up("hangs-after", why);
}

#[test]
fn so_has_seeing_to_what_is_left() {
    let mut t = Try::new();
    t.sandbox.patience = SHORT;
    t.made.does("hangs");
    assert_eq!(t.settle(), Err(Why::Silent));
}

#[test]
fn a_conversation_that_is_not_known_is_never_taken_for_none() {
    let t = Try::new();
    assert_eq!(t.settle(), Ok(Settled::NoTranscript));
    let (mut p, rx) = t.start(false);
    say(&p, "hello");
    until_line(&rx, "result");
    p.stop(LONG);
    until_ended(&rx);
    assert_eq!(t.settle(), Ok(Settled::Copied));
    assert!(t.copy().exists());
    for (does, why) in [
        ("cut", Why::NotFetched),
        ("no-answer", Why::NotFetched),
        ("not-run", Why::NotRun),
    ] {
        t.made.does(does);
        assert_eq!(t.settle(), Err(why), "{does}");
        // Nor is an old copy left that could be taken for a new one.
        assert!(!t.copy().exists());
    }
    std::fs::remove_dir_all(&t.made.folder).unwrap();
    assert_eq!(t.settle(), Err(Why::Missing));
}

#[test]
fn claude_code_that_is_not_there_is_told_of() {
    let t = Try::new();
    t.made.does("no-claude");
    let (p, rx) = t.start(false);
    say(&p, "hello");
    let (why, by_app, after) = until_ended(&rx);
    assert!(
        why.contains("127") && why.contains("claude was not found"),
        "{why}"
    );
    assert_eq!((by_app, after), (false, Some(Ok(()))));
}
