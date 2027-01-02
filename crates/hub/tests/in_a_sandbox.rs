//! Sessions in a sandbox, from the hub's side, with stand-ins for `sbx` and Claude Code.
mod common;

use common::{Folder, LONG, Made, SBX, STAND_IN};
use hub::hub::{Config, Hub, Sandboxes};
use hub::store::{IN_A_SANDBOX, Record, Store};
use hub_core::claude::messages_given;
use hub_core::conversation::{Item, Kind};
use hub_core::session::{Mode, Role, Session, Setup, State};
use hub_core::wire::{NewSession, Request};
use serde_json::{Value, json};
use std::time::{Duration, Instant};

struct Try {
    folder: Folder,
    made: Made,
    hub: Option<Hub>,
    /// The orchestrator, on this PC.
    one: String,
}

fn start(folder: &Folder, sandboxes: Option<Sandboxes>) -> Hub {
    Hub::start(Config {
        data: folder.0.join("data"),
        claude: Some(STAND_IN.into()),
        claude_config: Some(folder.0.join("claude")),
        program: Some(STAND_IN.into()),
        sandboxes,
        idle: None,
        ask_pull: |_| Err("Nobody to ask.".into()),
        slack: Default::default(),
    })
    .unwrap()
}

fn wait_for<T>(what: &str, mut get: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + LONG;
    loop {
        if let Some(found) = get() {
            return found;
        }
        assert!(Instant::now() < end, "never {what}");
        std::thread::sleep(Duration::from_millis(30));
    }
}

impl Try {
    fn new() -> Self {
        let (folder, made) = (Folder::new(), Made::new());
        let hub = start(&folder, Some(Self::in_it(&made)));
        let work = folder.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let setup = Setup {
            model: "sonnet".into(),
            mode: Mode::Manual,
        };
        let one = hub.ask(Request::Create(NewSession {
            name: "one".into(),
            role: Role::Orchestrator,
            parent: None,
            folder: work,
            setup,
            for_sessions: None,
            brief: String::new(),
        }));
        Try {
            folder,
            made,
            hub: Some(hub),
            one: one.unwrap().unwrap(),
        }
    }

    fn in_it(made: &Made) -> Sandboxes {
        Sandboxes {
            sbx: SBX.into(),
            patience: LONG,
            for_sessions: Some(made.name.clone()),
        }
    }

    /// With a session in the sandbox that has answered its brief.
    fn with_two(brief: &str) -> (Self, String) {
        let t = Self::new();
        let two = t.start_two(brief);
        t.until(&two, State::Idle);
        (t, two)
    }

    fn start_two(&self, brief: &str) -> String {
        let new = json!({"name":"two","role":"exploration","brief":brief});
        self.send(&self.one, &format!("call start_session {new}"));
        wait_for("there", || {
            let all = self.store().load().0;
            let two = all.into_iter().find(|r| r.session.name == "two");
            two.map(|r| r.session.id)
        })
    }

    fn end(&mut self) {
        if let Some(hub) = self.hub.take() {
            hub.ask(Request::Quit).unwrap();
            hub.wait();
        }
    }

    fn again(&mut self) {
        self.end();
        self.hub = Some(start(&self.folder, Some(Self::in_it(&self.made))));
    }

    fn ask(&self, request: Request) -> Result<Option<String>, String> {
        self.hub.as_ref().unwrap().ask(request)
    }

    fn send(&self, session: &str, text: &str) {
        let request = Request::Send {
            session: session.into(),
            text: text.into(),
            pictures: vec![],
        };
        self.ask(request).unwrap();
    }

    fn stop(&self, session: &str) {
        let session = session.to_string();
        self.ask(Request::Stop { session }).unwrap();
    }

    fn store(&self) -> Store {
        Store::new(&self.folder.0.join("data"))
    }

    fn record(&self, session: &str) -> Record {
        // It may be replaced right now.
        wait_for("readable", || self.store().record(session).ok())
    }

    fn until(&self, session: &str, state: State) -> Session {
        wait_for(&format!("{state:?}"), || {
            Some(self.record(session).session).filter(|s| s.state == state)
        })
    }

    fn items(&self, session: &str) -> Vec<Item> {
        self.store().conversation(session)
    }

    /// Say this, and give the answer.
    fn turn(&self, session: &str, text: &str) -> String {
        let before = self.items(session).len();
        self.send(session, text);
        wait_for("answered", || {
            let said = self.items(session).split_off(before);
            said.into_iter().find(|i| i.kind == Kind::Assistant)
        })
        .text
    }

    /// Say this, and give how it failed.
    fn fails(&self, session: &str, text: &str) -> String {
        let before = self.items(session).len();
        self.send(session, text);
        let title = "The session could not start";
        let error = wait_for("failed", || {
            let said = self.items(session).split_off(before);
            said.into_iter().find(|i| i.title == title)
        });
        self.until(session, State::Stopped);
        error.text
    }

    /// What Claude has been given there.
    fn given(&self, session: &str) -> Vec<String> {
        let conversation = self.record(session).conversation().to_string();
        let file = self.made.transcript(conversation);
        file.map_or(vec![], |f| messages_given(&f).unwrap())
    }

    /// How many of the messages that it has been given hold this.
    fn times(&self, session: &str, text: &str) -> usize {
        self.given(session)
            .iter()
            .filter(|g| g.contains(text))
            .count()
    }

    fn is_on_this_pc(&self, session: &str) -> bool {
        let projects = self.folder.0.join("claude").join("projects");
        hub_core::claude::transcript_in(&projects, session).is_some()
    }
}

impl Drop for Try {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            self.end();
        }
    }
}

#[test]
fn it_runs_there_and_reports_as_itself() {
    let report = json!({"kind":"DONE","summary":"All good","details":"","name":"one"});
    let (t, two) = Try::with_two(&format!("call report {report}"));
    let record = t.record(&two);
    assert_eq!(record.session.reported.unwrap().summary, "All good");
    assert_eq!(record.version, IN_A_SANDBOX);
    assert!(t.record(&t.one).session.reported.is_none());
    assert!(t.made.transcript(&two).is_some());
    assert!(!t.is_on_this_pc(&two));
    // The orchestrator stays here.
    assert!(t.is_on_this_pc(&t.one));
    assert!(t.made.transcript(&t.one).is_none());

    // No token goes there, and it can't do what an orchestrator can.
    let mcp = std::fs::read_to_string(t.made.folder.join("mcp.json")).unwrap();
    let mcp: Value = serde_json::from_str(&mcp).unwrap();
    assert_eq!(mcp["mcpServers"]["hub"]["type"], "sdk");
    assert!(!mcp.to_string().contains("Bearer"));
    assert_eq!(
        t.turn(&two, "call list_sessions {}"),
        "The hub said: You have no tool named list_sessions."
    );
    let session = two.clone();
    let refused = t.ask(Request::ToTerminal { session }).unwrap_err();
    assert!(refused.contains("can't be opened in a terminal yet"));
}

#[test]
fn it_goes_on_after_every_kind_of_end() {
    let (mut t, two) = Try::with_two("hello");
    assert_eq!(t.turn(&two, "count"), "You have sent 2 messages.");
    t.stop(&two);
    t.until(&two, State::Stopped);
    assert_eq!(t.turn(&two, "count"), "You have sent 3 messages.");
    t.again();
    assert_eq!(t.turn(&two, "count"), "You have sent 4 messages.");
    t.until(&two, State::Idle);
    t.made.stop();
    t.stop(&two);
    t.until(&two, State::Stopped);
    assert_eq!(t.turn(&two, "count"), "You have sent 5 messages.");
    // Each start asked first, and nothing was left.
    let calls = t.made.calls();
    assert_eq!(calls, ["free", "start"].repeat(4));
}

#[test]
fn a_turn_that_the_end_of_the_hub_cut_off_goes_on() {
    let (mut t, two) = Try::with_two("hello");
    t.send(&two, "slow and steady");
    wait_for("at work", || {
        (t.times(&two, "slow and steady") == 1).then_some(())
    });
    t.again();
    t.until(&two, State::Idle);
    assert_eq!(t.times(&two, "slow and steady"), 1);
    assert_eq!(t.times(&two, "hello"), 1);
    assert_eq!(t.times(&two, "was cut off"), 1, "{:?}", t.given(&two));
}

#[test]
fn what_is_left_inside_is_ended_before_the_next_start() {
    let (mut t, two) = Try::with_two("hello");
    t.end();
    // As after a hub that was killed.
    std::fs::write(t.made.folder.join("locks").join(&two), "gone").unwrap();
    t.again();
    t.turn(&two, "hello again");
    assert_eq!(t.made.calls()[2..], ["ended", "start"]);
}

#[test]
fn nothing_starts_when_it_is_not_certain() {
    let (t, two) = Try::with_two("hello");
    for (does, why) in [
        ("held", "still has this conversation"),
        ("cut", "did not give the conversation"),
        ("no-answer", "did not give the conversation"),
        ("not-run", "Nothing could be run"),
    ] {
        t.stop(&two);
        t.until(&two, State::Stopped);
        let lock = t.made.folder.join("locks").join(&two);
        if does == "held" {
            std::fs::write(&lock, "gone").unwrap();
        }
        t.made.does(does);
        let starts = || t.made.calls().iter().filter(|c| *c == "start").count();
        let before = starts();
        let failed = t.fails(&two, &format!("first {does}"));
        assert!(failed.contains(why), "{does}: {failed}");
        assert_eq!(starts(), before);
        // The orchestrator hears why, in the hub's words.
        let told = format!("[hub] Session two could not start: {failed}. It won't go on");
        wait_for("told", || {
            let items = t.items(&t.one);
            items
                .iter()
                .any(|i| i.text.starts_with(&told))
                .then_some(())
        });
        // When it can start, what was kept goes along, and the conversation is the same.
        t.made.does("");
        t.turn(&two, &format!("second {does}"));
        for said in ["first", "second"] {
            assert_eq!(t.times(&two, &format!("{said} {does}")), 1);
        }
        t.until(&two, State::Idle);
    }
    assert_eq!(t.times(&two, "Brief from the orchestrator"), 1);
}

#[test]
fn what_the_sandbox_wrote_is_only_for_the_person() {
    let (t, two) = Try::with_two("hello");
    t.stop(&two);
    t.until(&two, State::Stopped);
    t.made.does("not-run");
    t.fails(&two, "hello again");
    let wrote = "it could not be run";
    let from = |i: &&Item| i.title == "What the sandbox wrote" && i.text.contains(wrote);
    assert_eq!(t.items(&two).iter().filter(from).count(), 1);
    t.made.does("");
    t.turn(&two, "and again");
    t.until(&two, State::Idle);
    // So is what it wrote when Claude Code ended.
    t.send(&two, "die");
    let told = "the stand-in was told to die";
    wait_for("ended", || {
        let last = t.items(&two).pop()?;
        (last.title == "Claude stopped").then_some(())
    });
    let all = t.items(&two);
    let said: Vec<&Item> = all.iter().filter(|i| i.text.contains(told)).collect();
    assert_eq!(said.len(), 1);
    assert_eq!(said[0].title, "What the sandbox wrote");

    // Or this would become part of the news that the session stopped.
    wait_for("told", || {
        let told = |i: &Item| i.text.contains("stopped unexpectedly");
        let all = t.items(&t.one);
        let record = t.record(&t.one);
        let rests = record.session.state == State::Idle && record.unanswered.is_empty();
        (rests && all.iter().any(told)).then_some(())
    });
    t.send(&t.one, r#"call read_session {"name":"two"}"#);
    let read = wait_for("read", || {
        let mut items = t.items(&t.one).into_iter().rev();
        items.find(|i| i.kind == Kind::Assistant && i.text.starts_with("The hub said: it is"))
    });
    let read = read.text;
    assert!(read.contains("Claude stopped"), "{read}");
    assert!(!read.contains(told) && !read.contains(wrote), "{read}");
    assert!(!read.contains("You can see how it is"), "{read}");
}

#[test]
fn a_message_that_was_given_is_not_sent_again_when_it_ends_by_itself() {
    let (t, two) = Try::with_two("hello");
    t.send(&two, "die");
    t.until(&two, State::Stopped);
    t.turn(&two, "hello again");
    assert_eq!(t.given(&two).iter().filter(|g| *g == "die").count(), 1);
    // One that didn't reach the transcript is kept.
    t.until(&two, State::Idle);
    t.send(&two, "choke");
    let kept = |i: &Item| i.text.contains("Claude never got 1 message");
    wait_for("kept", || t.items(&two).iter().any(kept).then_some(()));
}

#[test]
fn a_sandbox_that_is_not_there_is_refused_with_what_to_do() {
    let t = Try::new();
    std::fs::remove_dir_all(&t.made.folder).unwrap();
    let two = t.start_two("hello");
    wait_for("told", || {
        let all = t.items(&two);
        let help = all
            .iter()
            .any(|i| i.text.contains("You make the sandboxes yourself"));
        let why = all
            .iter()
            .any(|i| i.text.contains("There is no sandbox named"));
        (help && why).then_some(())
    });
    // The next message has it start once the person has made one, with its brief.
    std::fs::create_dir_all(&t.made.folder).unwrap();
    t.until(&two, State::Stopped);
    t.turn(&two, "go on");
    assert_eq!(t.times(&two, "hello"), 1);
}

#[test]
fn without_sandboxes_it_never_starts_on_this_pc() {
    let (mut t, two) = Try::with_two("hello");
    t.end();
    t.hub = Some(start(&t.folder, None));
    assert_eq!(
        t.fails(&two, "hello again"),
        "Sessions can't run in a sandbox yet."
    );
    assert!(!t.is_on_this_pc(&two));
}

#[test]
fn an_orchestrator_is_refused() {
    let mut t = Try::new();
    t.end();
    let mut record = t.record(&t.one);
    record.version = IN_A_SANDBOX;
    record.runs_in = serde_json::from_value(json!({"sandbox":t.made.name})).unwrap();
    t.store().save(&record).unwrap();
    t.again();
    let one = t.one.clone();
    assert_eq!(
        t.fails(&one, "hello"),
        "An orchestrator can't run in a sandbox."
    );
    let session = one.clone();
    assert!(t.ask(Request::Wake { session }).is_err());
    assert!(t.made.calls().is_empty());
    assert!(!t.is_on_this_pc(&one));
}

#[test]
fn a_new_conversation_begins_after_clear() {
    let (t, two) = Try::with_two("hello");
    t.turn(&two, "before");
    t.until(&two, State::Idle);
    t.send(&two, "/clear");
    t.turn(&two, "after");
    assert_eq!(t.times(&two, "hello"), 1);
    assert_eq!(t.times(&two, "after"), 1);
    assert_eq!(t.times(&two, "before"), 0);
}

#[test]
fn an_answer_from_before_it_was_stopped_is_not_used_later() {
    let (t, two) = Try::with_two("hello");
    t.stop(&two);
    t.until(&two, State::Stopped);
    t.made.does("slow");
    t.send(&two, "never mind");
    t.until(&two, State::Queued);
    t.stop(&two);
    t.until(&two, State::Stopped);
    wait_for("answered", || (t.made.calls().len() == 3).then_some(()));
    t.made.does("");
    t.turn(&two, "hello again");
    // The hub may hear the first answer when the next message has come already, and then it is no old one.
    let calls = t.made.calls();
    let asked_again = ["free", "start", "free", "free", "start"];
    assert!(
        calls == asked_again || calls == ["free", "start", "free", "start"],
        "{calls:?}"
    );
    assert_eq!(t.times(&two, "never mind"), 0);
}

#[test]
fn what_comes_while_the_sandbox_is_seen_to_goes_on_by_itself() {
    let (mut t, two) = Try::with_two("hello");
    t.made.does("slow");
    t.send(&two, "die");
    wait_for("died", || (t.times(&two, "die") == 1).then_some(()));
    std::thread::sleep(Duration::from_millis(1000));
    t.send(&two, "and then");
    wait_for("gone on", || (t.times(&two, "and then") == 1).then_some(()));
    assert_eq!(t.given(&two).iter().filter(|g| *g == "die").count(), 1);
    let stopped = |i: &Item| i.text.contains("stopped unexpectedly");
    assert!(!t.items(&t.one).iter().any(stopped));
    t.until(&two, State::Idle);

    // Nor does a hub that ends wait for it.
    t.made.does("very-slow");
    // A command that ends Claude Code before it is in the transcript would do it again.
    t.send(&two, "/compact die");
    wait_for("died", || (!t.made.is_running(&two)).then_some(()));
    std::thread::sleep(Duration::from_millis(1000));
    let begun = Instant::now();
    t.end();
    assert!(begun.elapsed() < Duration::from_secs(15));
    let after = t.items(&two).last().unwrap().at;
    t.made.does("");
    t.again();
    t.turn(&two, "last");
    assert_eq!(t.times(&two, "last"), 1);
    assert_eq!(t.times(&two, "/compact"), 0);
    assert!(
        !t.items(&two)
            .iter()
            .any(|i| i.title == "Claude stopped" && i.at > after)
    );
}

#[test]
fn stop_counts_while_the_sandbox_is_seen_to() {
    let (t, two) = Try::with_two("hello");
    t.made.does("slow");
    t.send(&two, "die");
    wait_for("died", || (t.times(&two, "die") == 1).then_some(()));
    std::thread::sleep(Duration::from_millis(1000));
    t.stop(&two);
    t.until(&two, State::Stopped);
    assert!(!t.items(&two).iter().any(|i| i.title == "Claude stopped"));
}

#[test]
fn clear_works_when_the_sandbox_is_gone() {
    let (t, two) = Try::with_two("hello");
    t.stop(&two);
    t.until(&two, State::Stopped);
    std::fs::remove_dir_all(&t.made.folder).unwrap();
    t.fails(&two, "hello again");
    t.send(
        &t.one,
        r#"call message_session {"name":"two","text":"from one"}"#,
    );
    wait_for("failed twice", || {
        let all = t.items(&two);
        let failed = all
            .iter()
            .filter(|i| i.title == "The session could not start");
        (failed.count() == 2).then_some(())
    });
    t.until(&two, State::Stopped);
    t.send(&two, "/clear");
    wait_for("cleared", || {
        t.record(&two).conversation.is_some().then_some(())
    });
    std::fs::create_dir_all(&t.made.folder).unwrap();
    t.turn(&two, "after");
    // What the person wrote goes with the old one, and what the orchestrator wrote is still news.
    assert_eq!(t.times(&two, "hello again"), 0);
    assert_eq!(t.times(&two, "from one"), 1);
    assert_eq!(t.times(&two, "after"), 1);
}

#[test]
fn clear_first_asks_what_claude_has_got() {
    let (t, two) = Try::with_two("hello");
    t.made.does("no-answer");
    // From the orchestrator, so that it would be kept.
    t.send(
        &t.one,
        r#"call message_session {"name":"two","text":"die"}"#,
    );
    wait_for("ended", || {
        let last = t.items(&two).pop()?;
        (last.title == "Claude stopped").then_some(())
    });
    let unsure = |i: &Item| i.text.contains("It isn't known yet what Claude got");
    assert!(t.items(&two).iter().any(unsure));
    let cleared = || t.record(&two).conversation.is_some();
    t.send(&two, "/clear");
    wait_for("refused", || {
        let all = t.items(&two);
        all.iter()
            .any(|i| i.title == "The conversation was not cleared")
            .then_some(())
    });
    assert!(!cleared());
    t.made.does("");
    t.send(&two, "/clear");
    wait_for("cleared", || cleared().then_some(()));
    t.turn(&two, "after");
    assert_eq!(t.times(&two, "die"), 0);
    assert_eq!(t.times(&two, "hello"), 1);
}
