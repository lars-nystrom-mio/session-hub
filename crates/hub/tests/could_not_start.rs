//! What becomes of a session that could not start, or hadn't yet when the hub ended: its turn, its messages and `/clear`.
mod common;

use common::{Folder, LONG, STAND_IN};
use hub::hub::{Config, Hub};
use hub::store::{Record, Store};
use hub_core::claude::{messages_given, transcript_in};
use hub_core::conversation::{CUT_OFF, Item, Kind, LOST};
use hub_core::session::{Mode, Role, Setup, State};
use hub_core::settings::Settings;
use hub_core::wire::{NewSession, Request};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

const OWN: &str = "Beställningar";

struct Trial {
    folder: Folder,
    hub: Hub,
    /// The orchestrator.
    id: String,
}

impl Trial {
    fn new() -> Self {
        let folder = Folder::new();
        let hub = hub_in(&folder);
        let work = folder.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let new = NewSession {
            name: OWN.into(),
            role: Role::Orchestrator,
            parent: None,
            folder: work,
            setup: Setup {
                model: "sonnet".into(),
                mode: Mode::Manual,
            },
            for_sessions: None,
            deliveries_in: Default::default(),
            asks: Default::default(),
            brief: String::new(),
        };
        let id = hub.ask(Request::Create(new)).unwrap().unwrap();
        Trial { folder, hub, id }
    }

    fn work(&self) -> PathBuf {
        self.folder.0.join("work")
    }

    fn store(&self) -> Store {
        Store::new(&self.folder.0.join("data"))
    }

    fn send(&self, session: &str, text: &str) -> Result<(), String> {
        let request = Request::Send {
            session: session.into(),
            text: text.into(),
            pictures: vec![],
        };
        self.hub.ask(request).map(drop)
    }

    /// Have the orchestrator use one of the hub's tools.
    fn call(&self, tool: &str, input: serde_json::Value) {
        self.send(&self.id, &format!("call {tool} {input}"))
            .unwrap();
    }

    fn start(&self, role: &str, brief: &str) {
        let new = json!({"name":"x","role":role,"brief":brief});
        self.call("start_session", new);
    }

    /// The record of the session with this name, once it and its conversation are as wanted.
    fn until(&self, name: &str, wanted: impl Fn(&Record, &[Item]) -> bool) -> Record {
        let end = Instant::now() + LONG;
        loop {
            let (all, _) = self.store().load();
            let found = all.into_iter().find(|r| r.session.name == name);
            let items = found.as_ref().map(|r| self.items(r)).unwrap_or_default();
            if let Some(r) = found.as_ref().filter(|r| wanted(r, &items)) {
                return r.clone();
            }
            assert!(
                Instant::now() < end,
                "never as wanted: {found:#?} {items:#?}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn items(&self, r: &Record) -> Vec<Item> {
        self.store().conversation(&r.session.id)
    }

    fn until_failed(&self, name: &str, times: usize) -> Record {
        self.until(name, |r, items| {
            let failed = items.iter().filter(|i| i.title == FAILED).count();
            r.session.state == State::Stopped && failed == times
        })
    }

    fn until_answered(&self, name: &str, text: &str) -> Record {
        self.until(name, |r, items| {
            let last = items.last();
            r.session.state == State::Idle
                && last.is_some_and(|i| i.kind == Kind::Assistant && i.text.ends_with(text))
        })
    }

    /// What Claude was given in the conversation that the session has now.
    fn given(&self, r: &Record) -> String {
        let projects = self.folder.0.join("claude/projects");
        let transcript = transcript_in(&projects, r.conversation()).unwrap();
        messages_given(&transcript).unwrap().join("\n")
    }

    /// The person has looked at the orchestrator's notes and says go.
    fn afresh(&self) -> Result<(), String> {
        let session = self.id.clone();
        let request = Request::Afresh { session, go: true };
        self.hub.ask(request).map(drop)
    }

    fn quit(&self) {
        self.hub.ask(Request::Quit).unwrap();
        self.hub.wait();
    }

    fn restart(&mut self) {
        self.quit();
        self.hub = hub_in(&self.folder);
    }

    /// End the hub, and start the next one when the sessions' folder is gone.
    fn restart_without_folder(&mut self) {
        self.quit();
        std::fs::remove_dir_all(self.work()).unwrap();
        self.hub = hub_in(&self.folder);
    }
}

/// The session x has a conversation from before and a message in line, since y has the only place and is in a turn.
fn with_one_in_line() -> (Trial, String) {
    let t = Trial::new();
    let settings = Settings {
        sessions: 1,
        ..Settings::default()
    };
    t.hub.ask(Request::Settings { settings }).unwrap();
    t.start("exploration", "hello");
    let x = t.until_answered("x", "hello").session.id;
    let session = x.clone();
    t.hub.ask(Request::Stop { session }).unwrap();
    t.until("x", |r, _| r.session.state == State::Stopped);
    let y = json!({"name":"y","role":"exploration","brief":"permission"});
    t.call("start_session", y);
    t.until("y", asks);
    t.call(
        "message_session",
        json!({"name":"x","text":"permission first"}),
    );
    t.until("x", |r, _| {
        r.session.state == State::Queued && !r.unanswered.is_empty()
    });
    t.until(OWN, |r, _| !r.in_turn);
    (t, x)
}

const FAILED: &str = "The session could not start";

fn hub_in(folder: &Folder) -> Hub {
    let config = Config {
        data: folder.0.join("data"),
        claude: Some(STAND_IN.into()),
        claude_config: Some(folder.0.join("claude")),
        program: Some(STAND_IN.into()),
        sandboxes: None,
        idle: None,
        ask_pull: |_| Err("Nobody to ask.".into()),
        slack: Default::default(),
    };
    Hub::start(config).unwrap()
}

fn git(folder: &Path, args: &[&str]) {
    let mut c = Command::new("git");
    c.args(["-c", "user.name=t", "-c", "user.email=t@example.com"]);
    let out = c.arg("-C").arg(folder).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {out:?}");
}

fn asks(r: &Record, _: &[Item]) -> bool {
    !r.session.needs.is_empty()
}

fn cut_off(r: &Record) -> u32 {
    r.figures.days.iter().map(|d| d.counts.cut_off).sum()
}

#[test]
fn a_delivery_without_a_worktree_can_be_cleared() {
    let t = Trial::new();
    // There is no commit to start from.
    git(&t.work(), &["init", "-q"]);
    t.start("delivery", "count");
    let x = t.until_failed("x", 1);
    t.send(&x.session.id, "/clear").unwrap();
    let x = t.until("x", |r, _| r.session.earlier.len() == 1);
    // It still has its brief, once.
    git(&t.work(), &["commit", "-q", "--allow-empty", "-m", "first"]);
    t.send(&x.session.id, "go on").unwrap();
    let x = t.until_answered("x", "go on");
    let given = t.given(&x);
    assert_eq!(given.matches("count").count(), 1, "{given}");
    t.quit();
}

#[test]
fn a_turn_that_never_began_is_not_taken_for_one_that_was_cut_off() {
    let mut t = Trial::new();
    t.start("exploration", "hello");
    let x = t.until_answered("x", "hello").session.id;
    let session = x.clone();
    t.hub.ask(Request::Stop { session }).unwrap();
    t.until("x", |r, _| r.session.state == State::Stopped);
    // Its files can't be written.
    let role = t.store().folder_of(&x).join("role.txt");
    std::fs::remove_file(&role).unwrap();
    std::fs::create_dir(&role).unwrap();
    t.call("message_session", json!({"name":"x","text":"first"}));
    t.until_failed("x", 1);
    std::fs::remove_dir(&role).unwrap();

    t.restart();
    // As the conversation says, it goes along with the next one.
    t.send(&x, "second").unwrap();
    let x = t.until_answered("x", "second");
    assert!(!t.items(&x).iter().any(|i| i.text == CUT_OFF));
    let given = t.given(&x);
    assert_eq!(given.matches("first").count(), 1, "{given}");
    assert_eq!(cut_off(&x), 0);
    t.quit();
}

#[test]
fn a_turn_that_was_cut_off_goes_on_when_the_folder_is_back() {
    let mut t = Trial::new();
    t.send(&t.id, "permission").unwrap();
    t.until(OWN, asks);
    t.send(&t.id, "and this").unwrap();
    t.restart_without_folder();
    t.until_failed(OWN, 1);
    t.restart();
    let own = t.until_failed(OWN, 2);
    // It was never tried, so it isn't given up either.
    assert_eq!(own.resumed, 0);
    t.quit();
    std::fs::create_dir(t.work()).unwrap();
    t.hub = hub_in(&t.folder);
    // The last process may have got to the second message as it ended. It isn't sent again then.
    let own = t.until(OWN, |r, items| {
        let last = items.last().map(|i| i.kind);
        r.session.state == State::Idle && last == Some(Kind::Assistant)
    });
    let told = t.items(&own);
    assert_eq!(told.iter().filter(|i| i.text == CUT_OFF).count(), 1);
    let given = t.given(&own);
    assert_eq!(given.matches("and this").count(), 1, "{given}");
    assert_eq!(cut_off(&own), 1);
    t.quit();
}

#[test]
fn a_turn_that_was_cut_off_and_cleared_is_over() {
    let mut t = Trial::new();
    t.start("exploration", "permission");
    t.until("x", asks);
    t.restart_without_folder();
    let x = t.until_failed("x", 1).session.id;
    t.send(&x, "/clear").unwrap();
    let cleared = t.until("x", |r, _| r.session.earlier.len() == 1);
    assert!(!cleared.in_turn);
    std::fs::create_dir(t.work()).unwrap();
    t.send(&x, "on").unwrap();
    // The brief asks again in the new conversation.
    let x = t.until("x", asks);
    assert!(!t.items(&x).iter().any(|i| i.text == CUT_OFF));
    assert_eq!((x.resumed, cut_off(&x)), (0, 0));
    t.quit();
}

#[test]
fn an_orchestrator_that_was_cut_off_can_be_cleared_when_the_folder_is_back() {
    let mut t = Trial::new();
    t.send(&t.id, "permission").unwrap();
    t.until(OWN, asks);
    t.send(&t.id, "and this").unwrap();
    t.restart_without_folder();
    t.until_failed(OWN, 1);
    // It has to go through its notes first, and can't. Then nothing is let go of.
    let why = t.send(&t.id, "/clear").unwrap_err();
    assert!(why.contains("is gone"), "{why}");
    let own = t.until(OWN, |_, _| true);
    assert!(own.unanswered.iter().any(|m| m.text == "and this"));
    assert!(own.in_turn);

    std::fs::create_dir(t.work()).unwrap();
    // As when the person opens it in the window.
    let session = t.id.clone();
    t.hub.ask(Request::Wake { session }).unwrap();
    t.send(&t.id, "/clear").unwrap();
    let own = t.until(OWN, |r, items| {
        let last = items.last().map(|i| i.kind);
        r.session.can_start_afresh() && !r.in_turn && last == Some(Kind::Assistant)
    });
    // It isn't told to go on with its work first.
    assert!(!t.items(&own).iter().any(|i| i.text == CUT_OFF));
    assert_eq!((own.resumed, cut_off(&own)), (0, 0));
    t.afresh().unwrap();
    let own = t.until(OWN, |r, _| r.session.earlier.len() == 1);
    assert!(own.unanswered.is_empty() && !own.in_turn);
    t.quit();
}

#[test]
fn notes_that_were_not_gone_through_hold_back_the_go() {
    let mut t = Trial::new();
    t.send(&t.id, "hello").unwrap();
    let mut own = t.until_answered(OWN, "hello");
    t.quit();
    // The hub was killed while the orchestrator went through them.
    (own.in_turn, own.session.fresh) = (true, true);
    t.store().save(&own).unwrap();
    std::fs::remove_dir_all(t.work()).unwrap();
    t.hub = hub_in(&t.folder);
    let own = t.until_failed(OWN, 1);
    // Nor does the window offer it.
    assert!(!own.session.fresh);
    assert!(t.afresh().unwrap_err().contains("its notes"));
    t.quit();
}

#[test]
fn a_clear_that_could_not_start_has_to_be_asked_for_again() {
    let t = Trial::new();
    t.send(&t.id, "hello").unwrap();
    t.until_answered(OWN, "hello");
    // Its files can't be written the next time.
    let role = t.store().folder_of(&t.id).join("role.txt");
    std::fs::remove_file(&role).unwrap();
    std::fs::create_dir(&role).unwrap();
    let session = t.id.clone();
    t.hub.ask(Request::Stop { session }).unwrap();
    // It waits for the process to end, unless that has been quick. Then it is refused at once.
    if t.send(&t.id, "/clear").is_ok() {
        t.until_failed(OWN, 1);
    }
    assert!(t.afresh().unwrap_err().contains("its notes"));
    std::fs::remove_dir(&role).unwrap();
    t.send(&t.id, "on").unwrap();
    let own = t.until_answered(OWN, "on");
    let given = t.given(&own);
    assert!(!given.contains("afresh"), "{given}");
    t.quit();
}

#[test]
fn a_message_that_was_in_line_is_all_that_the_next_hub_sends() {
    let (mut t, _) = with_one_in_line();
    t.restart();
    let x = t.until("x", asks);
    let told = |items: &[Item]| items.iter().filter(|i| i.text == CUT_OFF).count();
    assert_eq!((told(&t.items(&x)), x.resumed, cut_off(&x)), (0, 0, 0));
    let given = t.given(&x);
    assert_eq!(given.matches("first").count(), 1, "{given}");

    // Now this one is in a turn too. The other was, and has waited for the place since.
    t.restart();
    for name in ["x", "y"] {
        t.until(name, |r, items| (told(items), cut_off(r)) == (1, 1));
    }
    t.quit();
}

#[test]
fn a_message_that_was_in_line_waits_for_the_next_when_it_cannot_start() {
    let (mut t, x) = with_one_in_line();
    t.restart_without_folder();
    assert!(!t.until_failed("x", 1).in_turn);
    t.quit();
    std::fs::create_dir(t.work()).unwrap();
    t.hub = hub_in(&t.folder);
    t.send(&x, "second").unwrap();
    let x = t.until("x", asks);
    assert!(!t.items(&x).iter().any(|i| i.text == CUT_OFF));
    let given = t.given(&x);
    assert_eq!(given.matches("first").count(), 1, "{given}");
    t.quit();
}

#[test]
fn an_older_record_does_not_say_that_a_message_was_in_line() {
    let (mut t, x) = with_one_in_line();
    t.quit();
    let file = t.store().folder_of(&x).join("session.json");
    let record = std::fs::read(&file).unwrap();
    let mut record: serde_json::Value = serde_json::from_slice(&record).unwrap();
    record.as_object_mut().unwrap().remove("in_line");
    std::fs::write(&file, record.to_string()).unwrap();
    t.hub = hub_in(&t.folder);
    // It may have been cut off, and then it mustn't end without a word.
    let x = t.until("x", |_, items| items.iter().any(|i| i.text == CUT_OFF));
    let x = t.until(&x.session.name, asks);
    let given = t.given(&x);
    assert_eq!(given.matches("first").count(), 1, "{given}");
    t.quit();
}

#[test]
fn a_message_in_line_is_sent_after_a_turn_that_was_given_up() {
    let (mut t, _) = with_one_in_line();
    t.quit();
    let mut x = t.until("x", |_, _| true);
    x.resumed = 3;
    t.store().save(&x).unwrap();
    t.hub = hub_in(&t.folder);
    let x = t.until("x", asks);
    assert!(!t.items(&x).iter().any(|i| i.text == CUT_OFF));
    t.quit();
}

#[test]
fn a_session_with_a_message_in_line_hears_what_it_has_lost() {
    let (mut t, _) = with_one_in_line();
    t.quit();
    // It waited for something of its own too when the message came.
    let mut x = t.until("x", |_, _| true);
    (x.running.awake, x.running.background) = (true, 1);
    t.store().save(&x).unwrap();
    t.hub = hub_in(&t.folder);
    let x = t.until("x", asks);
    let told = |text: &str| t.items(&x).iter().filter(|i| i.text == text).count();
    assert_eq!((told(LOST), told(CUT_OFF)), (1, 0));
    let given = t.given(&x);
    assert_eq!(given.matches("first").count(), 1, "{given}");
    t.quit();
}
