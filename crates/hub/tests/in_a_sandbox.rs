//! Sessions in a sandbox, from the hub's side, with stand-ins for `sbx` and Claude Code.
mod common;

use common::{Folder, LONG, Made, SBX, STAND_IN};
use hub::hub::{Config, Hub, Sandboxes};
use hub::store::{IN_A_SANDBOX, Record, Store};
use hub_core::claude::messages_given;
use hub_core::conversation::{Item, Kind};
use hub_core::pull::{PullState, Status};
use hub_core::sandbox::{Asks, Fits, Found, Where};
use hub_core::session::{Mode, Place, Role, Session, Setup, State, Update};
use hub_core::wire::{NewSession, Request};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::process::Command;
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
        // The address says what has become of it.
        ask_pull: |url| {
            let state = match url.ends_with("/1") {
                true => PullState::Merged,
                false => PullState::Open,
            };
            let review = None;
            Ok(Status { state, review })
        },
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
        // Enough to look like a repository.
        std::fs::create_dir_all(work.join(".git")).unwrap();
        made.has_clone_of(&work);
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
            deliveries_in: Default::default(),
            asks: Default::default(),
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

    /// The person's checkout.
    fn work(&self) -> PathBuf {
        self.folder.0.join("work")
    }

    fn start_two(&self, brief: &str) -> String {
        self.start_as("exploration", brief)
    }

    fn start_as(&self, role: &str, brief: &str) -> String {
        let new = json!({"name":"two","role":role,"brief":brief});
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
        assert!(failed.ends_with('.'), "{failed}");
        let told = format!("[hub] Session two could not start: {failed} It won't go on");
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

const OAUTH: &str = "oauth · anthropic";
const PLAN: &str = "firstParty - - plan -";

#[test]
fn it_only_starts_on_the_subscription() {
    let (t, two) = Try::with_two("hello");
    let starts = || t.made.calls().iter().filter(|c| *c == "start").count();
    for (n, (docker, inside, why, help)) in [
        (
            "apikey · anthropic",
            PLAN,
            "would run on an API key",
            "sbx secret rm",
        ),
        ("not configured", PLAN, "isn't signed in", "/login"),
        ("something new", PLAN, "It isn't known if", "sbx inspect"),
        (
            OAUTH,
            "firstParty claude.ai ANTHROPIC_API_KEY no-plan -",
            "would run on an API key",
            "settings.json",
        ),
        (
            OAUTH,
            "firstParty none - no-plan -",
            "isn't signed in",
            "/login",
        ),
        (OAUTH, "nonsense", "It isn't known if", "sbx inspect"),
    ]
    .into_iter()
    .enumerate()
    {
        t.stop(&two);
        t.until(&two, State::Stopped);
        t.made.signed_in(docker, inside);
        let (before, began) = (t.items(&two).len(), starts());
        let failed = t.fails(&two, &format!("message {n}."));
        assert!(failed.contains(why), "{docker}, {inside}: {failed}");
        assert_eq!(starts(), began);
        let said = t.items(&two).split_off(before);
        let helps = |i: &Item| i.title == "What you can do" && i.text.contains(help);
        assert!(said.iter().any(helps), "{said:?}");
        // What else sbx lists is for nobody.
        assert!(!said.iter().any(|i| i.text.contains("a-stored-secret")));
        // The orchestrator gets the reason, and not what to do about it.
        let told = format!("[hub] Session two could not start: {failed} It won't go on");
        wait_for("told", || {
            let mut items = t.items(&t.one).into_iter();
            items.find(|i| i.text.starts_with(&told))
        });
        assert!(!t.items(&t.one).iter().any(|i| i.text.contains(help)));
        t.made.signed_in(OAUTH, PLAN);
        t.turn(&two, "go on");
        assert_eq!(t.times(&two, &format!("message {n}.")), 1);
        t.until(&two, State::Idle);
    }
}

#[test]
fn a_session_that_turns_out_to_run_on_a_key_is_ended() {
    let (t, two) = Try::with_two("hello");
    let key = t.made.folder.join("claude").join("api-key");
    // Docker's own helper is no key.
    t.stop(&two);
    t.until(&two, State::Stopped);
    std::fs::write(&key, "").unwrap();
    t.made
        .signed_in(OAUTH, "firstParty apiKeyHelper apiKeyHelper no-plan docker");
    t.turn(&two, "hello again");
    let session = t.until(&two, State::Idle);
    assert_eq!(session.actual.unwrap().key, None);
    // Another one came into the settings after the sandbox was asked.
    t.stop(&two);
    t.until(&two, State::Stopped);
    t.made.signed_in(OAUTH, PLAN);
    t.send(&two, "slow and steady");
    wait_for("ended", || {
        let last = t.items(&two).pop()?;
        (last.kind == Kind::Error && last.text.contains("ran on an API key")).then_some(())
    });
    t.until(&two, State::Stopped);
    wait_for("told", || {
        let told = "[hub] Session two was ended by the app, since it ran on an API key";
        let mut items = t.items(&t.one).into_iter();
        items.find(|i| i.text.starts_with(told))
    });
    // It can go on when the key is gone.
    std::fs::remove_file(&key).unwrap();
    t.turn(&two, "and again");
    assert_eq!(t.times(&two, "slow and steady"), 1);
    // What waits while the key comes isn't lost.
    t.until(&two, State::Idle);
    t.send(&two, "slow and careful");
    wait_for("at work", || {
        (t.times(&two, "slow and careful") == 1).then_some(())
    });
    std::fs::write(&key, "").unwrap();
    t.send(&two, "the first in line");
    t.send(&two, "the second in line");
    t.until(&two, State::Stopped);
    std::fs::remove_file(&key).unwrap();
    t.turn(&two, "once more");
    for said in ["the first in line", "the second in line", "once more"] {
        assert_eq!(t.times(&two, said), 1, "{said}");
    }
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
    t.made.has_clone_of(&t.work());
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
        "Docker Sandboxes (sbx) isn't on this computer. The app looks for it when the hub starts."
    );
    assert!(!t.is_on_this_pc(&two));
}

#[test]
fn an_orchestrator_is_refused() {
    let mut t = Try::new();
    t.end();
    let mut record = t.record(&t.one);
    record.version = IN_A_SANDBOX;
    record.session.runs_in = serde_json::from_value(json!({"sandbox":t.made.name})).unwrap();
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
    // The next hub doesn't go on with it by itself, and the orchestrator hears of it.
    let last = t.items(&two).pop().unwrap();
    assert_eq!(last.title, "Claude stopped");
    assert!(!t.record(&two).in_turn);
    let after = last.at;
    // Not from the hub that ended, which would have had to start it.
    assert!(!t.items(&t.one).iter().any(stopped));
    assert!(!t.record(&t.one).in_turn);
    assert_eq!(t.record(&t.one).unheard.len(), 1);
    t.made.does("");
    t.again();
    wait_for("told", || t.items(&t.one).iter().any(stopped).then_some(()));
    assert_eq!(t.record(&two).session.state, State::Stopped);
    t.turn(&two, "last");
    let cut_off = |i: &Item| i.text.contains("in the middle of your turn");
    assert!(!t.items(&two).iter().any(cut_off));
    assert_eq!(t.times(&two, "last"), 1);
    assert_eq!(t.times(&two, "/compact"), 0);
    assert!(
        !t.items(&two)
            .iter()
            .any(|i| i.title == "Claude stopped" && i.at > after)
    );
}

#[test]
fn what_was_used_after_the_last_turn_is_counted_at_the_next_start() {
    let (t, two) = Try::with_two("hello");
    let cents = || t.record(&two).figures.used().total / 10_000;
    t.turn(&two, "late");
    t.until(&two, State::Idle);
    assert_eq!(cents(), 2);
    t.stop(&two);
    t.until(&two, State::Stopped);
    for (n, turn) in ["one", "two"].into_iter().enumerate() {
        t.turn(&two, turn);
        t.until(&two, State::Idle);
        assert_eq!(cents(), 103 + n as u64);
        t.stop(&two);
        t.until(&two, State::Stopped);
    }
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
    t.made.has_clone_of(&t.work());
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

fn git(folder: &Path, args: &[&str]) -> String {
    let mut c = Command::new("git");
    c.arg("-C").arg(folder);
    for setting in [
        "user.name=t",
        "user.email=t@example.com",
        "core.autocrlf=false",
    ] {
        c.args(["-c", setting]);
    }
    let out = c.args(args).output().unwrap();
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {said}");
    String::from_utf8_lossy(&out.stdout).trim_end().into()
}

fn commit(folder: &Path, file: &str, text: &str) {
    std::fs::write(folder.join(file), text).unwrap();
    git(folder, &["add", "-A"]);
    git(folder, &["commit", "-q", "-m", file]);
}

const PULL: &str = "https://github.com/someone/something/pull";

impl Try {
    /// With a server, the person's checkout and the sandbox's clone.
    fn with_clone() -> Self {
        let t = Self::new();
        let server = t.server();
        std::fs::create_dir_all(&server).unwrap();
        git(&server, &["init", "-q", "-b", "trunk"]);
        commit(&server, "a.txt", "one\n");
        std::fs::create_dir(server.join("sub")).unwrap();
        commit(&server, "sub/b.txt", "b\n");
        std::fs::remove_dir_all(t.work()).unwrap();
        for to in [t.work(), t.clone_there()] {
            let (from, to) = (server.to_string_lossy(), to.to_string_lossy());
            git(&server, &["clone", "-q", &from, &to]);
        }
        commit(&server, "new.txt", "new\n");
        t
    }

    fn server(&self) -> PathBuf {
        self.folder.0.join("server")
    }

    fn clone_there(&self) -> PathBuf {
        self.made.folder.join("clone")
    }

    /// Where the worktree of this session is for the stand-in.
    fn tree(&self, session: &str) -> PathBuf {
        let path = self.record(session).worktree.unwrap().path;
        let all = self.clone_there().join(".claude").join("worktrees");
        all.join(path.file_name().unwrap())
    }

    /// With a delivery that has done its work on a branch.
    fn with_work() -> (Self, String) {
        let t = Self::with_clone();
        let two = t.start_as("delivery", "hello");
        t.until(&two, State::Idle);
        let tree = t.tree(&two);
        git(&tree, &["switch", "-q", "-c", "feature"]);
        commit(&tree, "work.txt", "work\n");
        git(&tree, &["push", "-q", "origin", "feature"]);
        (t, two)
    }

    fn merge(&self) {
        git(&self.server(), &["merge", "-q", "--squash", "feature"]);
        git(&self.server(), &["commit", "-q", "-m", "squashed"]);
    }

    /// It reports that it is done with this pull request, and its process ends.
    fn done(&self, session: &str, pull: Option<u32>) {
        let details = pull.map_or(String::new(), |n| format!("{PULL}/{n}"));
        let report = json!({"kind":"DONE","summary":"All good","details":details});
        self.turn(session, &format!("call report {report}"));
        self.until(session, State::Idle);
        self.stop(session);
        self.until(session, State::Stopped);
    }

    fn asked(&self, answer: &str) -> usize {
        self.made.calls().iter().filter(|c| *c == answer).count()
    }

    /// Nothing of this ever reached the person's checkout.
    fn checkout_is_as_it_was(&self) {
        let work = self.work();
        assert_eq!(git(&work, &["status", "--porcelain"]), "");
        assert!(!work.join(".claude").exists());
        assert!(!work.join(".git").join("worktrees").exists());
        assert!(!work.join("new.txt").exists());
        let refs = git(&work, &["for-each-ref", "--format=%(refname)"]);
        assert!(!refs.contains("feature"), "{refs}");
    }
}

#[test]
fn a_delivery_gets_a_worktree_there_and_keeps_it() {
    let (mut t, two) = Try::with_work();
    let record = t.record(&two);
    let made = record.worktree.clone().unwrap();
    assert!(t.tree(&two).join("new.txt").is_file());
    assert_eq!(made.original(), t.work());
    assert_eq!(record.session.folder, made.folder);
    let folder = record.session.folder.to_string_lossy().into_owned();
    assert!(
        folder.starts_with('/') && !folder.contains('\\'),
        "{folder}"
    );
    assert!(folder.contains("/work/.claude/worktrees/two-"), "{folder}");
    // Its instructions say so.
    let role = std::fs::read_to_string(t.made.folder.join("role.txt")).unwrap();
    assert!(role.contains("Your folder is a git worktree"), "{role}");
    t.again();
    t.turn(&two, "go on");
    t.until(&two, State::Idle);
    assert_eq!(t.record(&two).worktree, Some(made));
    assert!(t.tree(&two).join("work.txt").is_file());
    // It is looked at before every start.
    assert_eq!(t.made.calls(), ["free", "made folder", "start"].repeat(2));
    t.checkout_is_as_it_was();
}

#[test]
fn a_worktree_there_is_removed_when_its_pull_request_is_merged() {
    let (t, two) = Try::with_work();
    t.merge();
    let tree = t.tree(&two);
    t.done(&two, Some(1));
    wait_for("removed", || t.record(&two).worktree_removed.then_some(()));
    assert!(!tree.exists());
    assert_eq!(t.asked("gone"), 1);
    // It can be woken again, in the same place, and then it isn't done any more.
    t.turn(&two, "go on");
    t.until(&two, State::Idle);
    assert!(tree.join("work.txt").is_file());
    assert!(!t.record(&two).worktree_removed);
    t.checkout_is_as_it_was();
}

#[test]
fn a_worktree_there_stays_when_its_pull_request_is_not_known_to_be_merged() {
    for pull in [None, Some(2)] {
        let (t, two) = Try::with_work();
        t.merge();
        t.done(&two, pull);
        std::thread::sleep(Duration::from_millis(1500));
        // The sandbox wasn't even asked.
        assert_eq!(t.asked("gone") + t.asked("kept"), 0, "{pull:?}");
        assert!(t.tree(&two).join("work.txt").is_file());
        assert!(!t.record(&two).worktree_removed);
    }
}

#[test]
fn a_worktree_there_with_more_in_it_stays() {
    let (t, two) = Try::with_work();
    t.merge();
    commit(&t.tree(&two), "more.txt", "more\n");
    t.done(&two, Some(1));
    wait_for("asked", || (t.asked("kept") == 1).then_some(()));
    std::thread::sleep(Duration::from_millis(300));
    assert!(t.tree(&two).join("more.txt").is_file());
    assert!(!t.record(&two).worktree_removed);
}

#[test]
fn a_sandbox_that_has_stopped_is_not_started_to_tidy() {
    let (t, two) = Try::with_work();
    t.merge();
    let report = json!({"kind":"DONE","summary":"All good","details":format!("{PULL}/1")});
    t.turn(&two, &format!("call report {report}"));
    t.until(&two, State::Idle);
    t.made.stop();
    t.stop(&two);
    t.until(&two, State::Stopped);
    std::thread::sleep(Duration::from_millis(1500));
    assert!(t.made.has_stopped());
    assert!(t.tree(&two).is_dir());
    assert!(!t.record(&two).worktree_removed);
}

#[test]
fn a_sandbox_without_a_clone_of_its_own_is_refused() {
    let (t, two) = Try::with_two("hello");
    let work = t.work().display().to_string();
    let other = t.folder.0.display().to_string();
    let source = format!("{work}:/run/sandbox/source:ro");
    for mounts in [
        vec![],
        vec![format!("{work}:/c/work")],
        vec![source.clone(), format!("{work}:/mine")],
        vec![format!("{other}/claude:/run/sandbox/source:ro")],
    ] {
        t.stop(&two);
        t.until(&two, State::Stopped);
        t.made
            .mounts(&mounts.iter().map(|m| &**m).collect::<Vec<_>>());
        let starts = t.asked("start");
        let why = t.fails(&two, "first");
        assert!(why.contains("has no clone of its own"), "{mounts:?}: {why}");
        assert_eq!(t.asked("start"), starts);
        // The person is told what to do, and the orchestrator isn't.
        let help = |i: &Item| i.text.contains("sbx create --clone");
        assert!(t.items(&two).iter().any(help));
        assert!(!t.items(&t.one).iter().any(help));
        t.made.has_clone_of(&t.work());
        t.turn(&two, "second");
        t.until(&two, State::Idle);
    }
}

#[test]
fn a_delivery_does_not_start_without_a_whole_worktree_there() {
    let t = Try::with_clone();
    t.made.does("offline");
    let two = t.start_as("delivery", "hello");
    t.until(&two, State::Stopped);
    for (does, why) in [
        ("offline", "could not get the newest commit"),
        ("no-server", "has no server to get"),
        ("git-fails", "could not make a worktree"),
    ] {
        t.made.does(does);
        let failed = t.fails(&two, does);
        assert!(failed.contains(why), "{does}: {failed}");
    }
    // What git wrote is only for the person.
    let wrote = |i: &Item| i.text.contains("unable to access the server");
    let from = |i: &&Item| wrote(i) && i.title == "What the sandbox wrote";
    assert!(t.items(&two).iter().any(|i| from(&i)));
    assert!(!t.items(&t.one).iter().any(wrote));
    assert_eq!(t.asked("start"), 0);
    assert!(t.record(&two).worktree.is_none());

    t.made.does("");
    t.turn(&two, "go on");
    t.until(&two, State::Idle);
    t.stop(&two);
    t.until(&two, State::Stopped);
    let tree = t.tree(&two);
    std::fs::write(tree.join("mine.txt"), "mine").unwrap();
    std::fs::remove_file(tree.join(".git")).unwrap();
    let failed = t.fails(&two, "and on");
    assert!(failed.contains("only half there"), "{failed}");
    let told = |i: &Item| i.text.contains("then delete it");
    assert!(t.items(&two).iter().any(told));
    assert!(!t.items(&t.one).iter().any(told));
    assert!(tree.join("mine.txt").is_file());
    assert_eq!(t.asked("start"), 1);
    t.checkout_is_as_it_was();
}

#[test]
fn a_delivery_goes_on_in_its_own_folder_there_or_not_at_all() {
    let t = Try::with_clone();
    let sub = t.work().join("sub");
    let new = json!({"name":"two","role":"delivery","brief":"hello","folder":sub});
    t.send(&t.one, &format!("call start_session {new}"));
    let two = wait_for("there", || {
        let all = t.store().load().0;
        let two = all.into_iter().find(|r| r.session.name == "two");
        two.map(|r| r.session.id)
    });
    let folder = t.until(&two, State::Idle).folder;
    assert!(folder.ends_with("sub"), "{folder:?}");
    assert_eq!(t.record(&two).worktree.unwrap().original(), sub);
    // What the person does with their own doesn't matter to it.
    std::fs::remove_dir_all(&sub).unwrap();
    t.stop(&two);
    t.until(&two, State::Stopped);
    t.turn(&two, "go on");
    assert_eq!(t.until(&two, State::Idle).folder, folder);
    // But it isn't moved to another.
    t.stop(&two);
    t.until(&two, State::Stopped);
    std::fs::remove_dir_all(t.tree(&two).join("sub")).unwrap();
    let gone = format!("The folder {} is gone.", folder.display());
    assert_eq!(t.fails(&two, "and on"), gone);
    assert_eq!(t.record(&two).session.folder, folder);
}

#[test]
fn a_repository_inside_the_cloned_one_is_refused() {
    let t = Try::with_clone();
    let inner = t.work().join("inner");
    std::fs::create_dir_all(inner.join(".git")).unwrap();
    let new = json!({"name":"two","role":"delivery","brief":"hello","folder":inner});
    t.send(&t.one, &format!("call start_session {new}"));
    wait_for("refused", || {
        let all = t.items(&t.one);
        let why = "has no clone of its own of the session's repository";
        all.iter().any(|i| i.text.contains(why)).then_some(())
    });
    assert_eq!(t.asked("start") + t.asked("made top"), 0);
}

#[test]
fn the_person_chooses_where_deliveries_run() {
    let mut t = Try::new();
    let place = |t: &Try, item: Option<&str>, place| {
        t.ask(Request::Place {
            session: t.one.clone(),
            item: item.map(Into::into),
            place,
        })
    };
    let plan = json!({"title":"Shop","items":[{"repo":"shop","id":"1","title":"Pay","start":"now"},{"repo":"shop","id":"2","title":"Ship","start":"now"}]});
    t.send(&t.one, &format!("call plan {plan}"));
    let keys = wait_for("planned", || {
        let plan = t.record(&t.one).session.plan?;
        Some(plan.items.iter().map(|i| i.key()).collect::<Vec<_>>())
    });
    place(&t, Some(&keys[0]), Where::Sandbox).unwrap();
    assert!(place(&t, Some("another#9"), Where::Sandbox).is_err());
    // Taking a choice back is never refused.
    place(&t, Some("another#9"), Where::ThisPc).unwrap();
    let all_of = |t: &Try| {
        let one = t.record(&t.one);
        let s = &one.session;
        let of = |item: Option<&str>| s.delivers_in(item);
        let all = [of(None), of(Some(&keys[0])), of(Some(&keys[1]))];
        (one.version, all)
    };
    let (here, there) = (Where::ThisPc, Where::Sandbox);
    assert_eq!(all_of(&t), (IN_A_SANDBOX, [here, there, here]));
    // It is still so after a new plan, and a new hub.
    t.until(&t.one, State::Idle);
    t.send(&t.one, &format!("call plan {plan}"));
    t.until(&t.one, State::Idle);
    t.again();
    assert_eq!(all_of(&t), (IN_A_SANDBOX, [here, there, here]));
    place(&t, None, there).unwrap();
    place(&t, Some(&keys[1]), here).unwrap();
    assert_eq!(all_of(&t), (IN_A_SANDBOX, [there, there, here]));
    place(&t, Some(&keys[0]), here).unwrap();
    place(&t, None, here).unwrap();
    assert_eq!(all_of(&t), (1, [here, here, here]));

    // Without sbx the choice can only be taken back.
    place(&t, None, there).unwrap();
    t.end();
    t.hub = Some(start(&t.folder, None));
    assert!(place(&t, Some(&keys[0]), there).is_err());
    place(&t, None, here).unwrap();
    assert!(t.ask(Request::Sandboxes { folders: vec![] }).is_err());
}

#[test]
fn a_window_learns_which_sandbox_fits() {
    let t = Try::new();
    let (tell, told) = std::sync::mpsc::channel();
    let hub = t.hub.as_ref().unwrap();
    hub.subscribe(move |u| {
        let _ = tell.send(matches!(u, Update::Sandboxes));
        *u != Update::All
    });
    assert!(told.iter().any(|sandboxes| sandboxes));
    let other = t.folder.0.join("other");
    std::fs::create_dir_all(&other).unwrap();
    let folders = vec![t.work(), other.clone()];
    let found = t.ask(Request::Sandboxes { folders }).unwrap().unwrap();
    let found: Vec<Found> = serde_json::from_str(&found).unwrap();
    let (work, name) = (t.work(), t.made.name.clone());
    let one = |folder, fits| Found { folder, fits };
    assert_eq!(
        found,
        [one(work, Fits::One(name)), one(other, Fits::NoRepository)]
    );
}

/// With nothing in a sandbox but what the person chooses.
fn by_choice() -> Try {
    let mut t = Try::with_clone();
    t.end();
    let only_chosen = Sandboxes {
        for_sessions: None,
        ..Try::in_it(&t.made)
    };
    t.hub = Some(start(&t.folder, Some(only_chosen)));
    t
}

fn choose(t: &Try, item: Option<&str>, place: Where) {
    t.ask(Request::Place {
        session: t.one.clone(),
        item: item.map(Into::into),
        place,
    })
    .unwrap();
}

/// Have the orchestrator use a tool, and give the answer. It also hears of its sessions meanwhile, and answers that.
fn call(t: &Try, what: &str) -> String {
    let before = t.items(&t.one).len();
    t.send(&t.one, &format!("call {what}"));
    let said = wait_for("answered by the hub", || {
        let said = t.items(&t.one).split_off(before);
        let mut said = said.into_iter().filter(|i| i.kind == Kind::Assistant);
        said.find(|i| i.text.starts_with("The hub said: "))
    });
    t.until(&t.one, State::Idle);
    said.text
}

/// Have the orchestrator start it, and give the answer.
fn begin(t: &Try, name: &str, role: &str) -> String {
    let new = json!({"name":name,"role":role,"brief":"hello"});
    call(t, &format!("start_session {new}"))
}

fn named(t: &Try, name: &str) -> Option<Session> {
    let all = t.store().load().0.into_iter().map(|r| r.session);
    all.into_iter().find(|s| s.name == name)
}

#[test]
fn a_delivery_starts_where_the_person_has_chosen() {
    let t = by_choice();
    assert!(!begin(&t, "here", "delivery").contains("sandbox"));
    assert!(!named(&t, "here").unwrap().runs_in.is_sandbox());

    choose(&t, None, Where::Sandbox);
    let said = begin(&t, "there", "delivery");
    let started = "Started there in the repository's sandbox, as the person has chosen. There it has a clone of the \
                   repository, and not the person's other files, programs and sign-ins. If your brief";
    assert!(said.contains(started), "{said}");
    let there = named(&t, "there").unwrap();
    assert_eq!(there.runs_in, Place::Sandbox(t.made.name.clone()));
    t.until(&there.id, State::Idle);
    assert!(t.made.transcript(&there.id).is_some() && !t.is_on_this_pc(&there.id));

    // The choice is only about deliveries.
    assert!(!begin(&t, "asks", "exploration").contains("sandbox"));
    assert!(!named(&t, "asks").unwrap().runs_in.is_sandbox());

    let listed = call(&t, "list_sessions {}");
    assert_eq!(listed.matches("\"runs_in\": \"sandbox\"").count(), 1);
}

#[test]
fn a_plan_tells_what_runs_in_the_sandbox() {
    let t = by_choice();
    let item = |id: &str| json!({"repo":"shop","id":id,"title":"Pay","start":"now"});
    let plan = json!({"title":"Shop","items":[item("1"), item("2")]});
    let set = || call(&t, &format!("plan {plan}"));
    assert!(set().ends_with("The plan is saved."));
    choose(&t, Some("shop#2"), Where::Sandbox);
    let said = set();
    let one = "The plan is saved. The person has chosen that shop#2 runs in the repository's sandbox, and only they";
    assert!(said.contains(one), "{said}");
    let listed = call(&t, "list_sessions {}");
    assert_eq!(listed.matches("\"runs_in\": \"sandbox\"").count(), 1);
    t.until(&t.one, State::Idle);

    // One for it must not slip through because the item isn't said.
    let said = begin(&t, "pay", "delivery");
    assert!(
        said.contains("sandbox for shop#2. Say with item which one pay is for."),
        "{said}"
    );
    assert!(named(&t, "pay").is_none());
    // An exploration has looked at it, which changes nothing.
    let new = json!({"name":"look","role":"exploration","brief":"hello","item":"shop#2"});
    call(&t, &format!("start_session {new}"));
    assert!(set().contains(one));

    assert!(!begin(&t, "1-pay", "delivery").contains("sandbox"));
    assert!(begin(&t, "2-pay", "delivery").contains("Started 2-pay in the repository's sandbox"));
    // Nothing is left to choose for.
    assert!(set().ends_with("The plan is saved."));
}

#[test]
fn a_delivery_for_the_sandbox_never_starts_here_instead() {
    let mut t = by_choice();
    choose(&t, None, Where::Sandbox);
    let own = format!("{}:/c/work", t.work().display());
    for (mounts, why, shown) in [
        (
            vec![],
            "work has none",
            "sbx create --clone --name work claude ",
        ),
        (
            vec![own.as_str()],
            "the one for work has no clone of its own",
            "works in your own files",
        ),
    ] {
        t.made.mounts(&mounts);
        let said = begin(&t, "two", "delivery");
        let refused = format!(
            "sandbox for two, and {why}. It hasn't started, and doesn't start on this computer"
        );
        assert!(said.contains(&refused), "{said}");
        let items = t.items(&t.one);
        let error = items.iter().rfind(|i| i.kind == Kind::Error).unwrap();
        assert_eq!(error.title, "two has not started");
        assert!(error.text.contains(shown), "{}", error.text);
        assert!(named(&t, "two").is_none());
    }
    // A hub that has lost sbx.
    t.end();
    t.hub = Some(start(&t.folder, None));
    assert!(begin(&t, "two", "delivery").contains("(sbx) isn't on this computer. It hasn't"));
    assert!(named(&t, "two").is_none());
    choose(&t, None, Where::ThisPc);
    assert!(begin(&t, "two", "delivery").contains("Started two."));
    assert_eq!(t.made.calls().len(), 0);
}

#[test]
fn a_sandbox_with_more_folders_is_used_when_none_leads_to_the_checkout() {
    let t = by_choice();
    choose(&t, None, Where::Sandbox);
    let (mine, other) = (t.folder.0.join("mine"), t.folder.0.join("other"));
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    std::fs::write(t.work().join("sbxenv.yaml"), "").unwrap();
    let source = format!("{}:/run/sandbox/source:ro", t.work().display());
    let writes = format!("{}:/c/mine", mine.display());
    let reads = format!("{}:/c/other:ro", other.display());
    t.made.mounts(&[&source, &writes, &reads]);
    assert!(begin(&t, "two", "delivery").contains("Started two in the repository's sandbox"));
    t.until(&named(&t, "two").unwrap().id, State::Idle);
    let leads_there = format!("{}:/c/work", t.work().display());
    t.made.mounts(&[&source, &writes, &leads_there]);
    let said = begin(&t, "three", "delivery");
    assert!(said.contains("may reach the person's own files"), "{said}");
    assert!(named(&t, "three").is_none());
}

#[test]
fn nothing_starts_when_the_turn_was_ended_meanwhile() {
    let t = by_choice();
    choose(&t, None, Where::Sandbox);
    t.made.does("slow-ls");
    for stop in [true, false] {
        let new = json!({"name":"two","role":"delivery","brief":"hello"});
        t.send(&t.one, &format!("call start_session {new}"));
        t.until(&t.one, State::Working);
        std::thread::sleep(Duration::from_millis(700));
        if stop {
            t.stop(&t.one);
            t.until(&t.one, State::Stopped);
        } else {
            let session = t.one.clone();
            t.ask(Request::Interrupt { session }).unwrap();
        }
        // At work again at once, with something else.
        t.send(&t.one, "slow and steady");
        std::thread::sleep(Duration::from_secs(3));
        assert!(named(&t, "two").is_none(), "{stop}");
        t.until(&t.one, State::Idle);
    }
    t.made.does("");
    assert!(begin(&t, "two", "delivery").contains("Started two in the repository's sandbox"));
}

#[test]
fn an_item_for_the_sandbox_is_not_forgotten() {
    let t = by_choice();
    let plan =
        json!({"title":"Shop","items":[{"repo":"shop","id":"2","title":"Pay","start":"now"}]});
    let hears = |what: &str, answer: &str| {
        let said = call(&t, what);
        assert!(said.contains(answer), "{said}");
    };
    let set = format!("plan {plan}");
    hears(&set, "The plan is saved.");
    choose(&t, Some("shop#2"), Where::Sandbox);
    let refused = |name: &str| {
        let new = json!({"name":name,"role":"delivery","brief":"hello"});
        hears(
            &format!("start_session {new}"),
            "sandbox for shop#2. Say with item",
        );
        assert!(named(&t, name).is_none());
    };
    // Without the plan that it stood in.
    hears("plan {\"clear\":true}", "The plan is removed.");
    refused("2-pay");
    hears(&set, "shop#2 runs in the repository's sandbox");
    // When the one that was started has failed, and another is to do it.
    begin(&t, "2-pay", "delivery");
    let first = named(&t, "2-pay").unwrap();
    assert!(first.runs_in.is_sandbox());
    t.until(&first.id, State::Idle);
    t.send(&first.id, "die");
    t.until(&first.id, State::Stopped);
    refused("pay-again");
    hears(&set, "shop#2 runs in the repository's sandbox");
}

/// A delivery that the orchestrator has started in the sandbox, at rest.
fn there(t: &Try, name: &str, mode: Option<&str>) -> String {
    let mut new = json!({"name":name,"role":"delivery","brief":"hello"});
    if let Some(mode) = mode {
        new["permission_mode"] = mode.into();
    }
    call(t, &format!("start_session {new}"));
    let it = named(t, name).unwrap();
    assert!(it.runs_in.is_sandbox());
    t.until(&it.id, State::Idle);
    it.id
}

fn let_ask(t: &Try, session: &str, asks: Asks) -> Result<Option<String>, String> {
    let session = session.into();
    t.ask(Request::Asks { session, asks })
}

/// Whether the person is asked before it runs a command. They say no.
fn asks_first(t: &Try, session: &str) -> bool {
    let before = t.items(session).len();
    t.send(session, "permission");
    let asked = wait_for("asked or done", || {
        if let Some(need) = t.record(session).session.needs.pop() {
            return Some(Some(need));
        }
        let said = t.items(session).split_off(before);
        let done = said.iter().any(|i| i.text == "Nobody was asked.");
        done.then_some(None)
    });
    if let Some(need) = &asked {
        assert!(!need.is_question());
        t.ask(Request::Interrupt {
            session: session.into(),
        })
        .unwrap();
    }
    t.until(session, State::Idle);
    asked.is_some()
}

#[test]
fn nobody_is_asked_for_permission_there_unless_the_person_wants_it() {
    let t = by_choice();
    let here = begin(&t, "here", "delivery");
    assert!(here.contains("Started here."), "{here}");
    let here = named(&t, "here").unwrap().id;
    t.until(&here, State::Idle);
    // It is only for a sandbox, whatever a record says.
    assert!(t.record(&here).session.asks.never());
    assert!(asks_first(&t, &here));
    assert!(let_ask(&t, &here, Asks::Never).is_err());

    choose(&t, None, Where::Sandbox);
    let two = there(&t, "two", None);
    assert!(!asks_first(&t, &two));
    let mode = |s: &str| t.record(s).session.actual.unwrap().mode;
    assert_eq!(mode(&two), "bypassPermissions");
    // A question is still the person's.
    t.send(&two, "question");
    let waits = t.until(&two, State::Waiting);
    assert!(waits.needs[0].is_question());
    let session = two.clone();
    t.ask(Request::Interrupt { session }).unwrap();
    t.until(&two, State::Idle);
    // Changed at once, both ways.
    let starts = t.asked("start");
    let_ask(&t, &two, Asks::AsChosen).unwrap();
    assert!(asks_first(&t, &two));
    let_ask(&t, &two, Asks::Never).unwrap();
    assert!(!asks_first(&t, &two));
    assert_eq!(t.asked("start"), starts);
    // A refused model doesn't undo what was chosen after it.
    let mut setup = t.record(&two).session.setup;
    setup.model = "nonsense".into();
    let (session, for_sessions) = (two.clone(), None);
    t.ask(Request::Configure {
        session,
        setup,
        for_sessions,
    })
    .unwrap();
    let_ask(&t, &two, Asks::AsChosen).unwrap();
    wait_for("refused", || {
        let all = t.items(&two);
        let mut titles = all.iter().map(|i| &i.title);
        titles
            .any(|t| t == "The setting was not changed")
            .then_some(())
    });
    assert_eq!(t.record(&two).session.asks, Asks::AsChosen);
    assert_ne!(t.record(&two).session.setup.model, "nonsense");
    // Without a process there is nobody to say what holds.
    let session = two.clone();
    t.ask(Request::Stop { session }).unwrap();
    t.until(&two, State::Stopped);
    let_ask(&t, &two, Asks::Never).unwrap();
    assert_eq!(mode(&two), "bypassPermissions");

    let_ask(&t, &t.one, Asks::AsChosen).unwrap();
    let three = there(&t, "three", None);
    assert!(asks_first(&t, &three));
    // One that was started so has to start again for it, and goes on with the same conversation.
    // What runs in the background isn't ended for it, and the person is told.
    t.turn(&three, "background 2");
    let_ask(&t, &three, Asks::Never).unwrap();
    assert_ne!(mode(&three), "bypassPermissions");
    let told = t.items(&three).pop().unwrap();
    assert!(told.text.contains("still asks"), "{}", told.text);
    wait_for("ended", || {
        (mode(&three) == "bypassPermissions").then_some(())
    });
    assert!(!asks_first(&t, &three));
    assert_eq!(mode(&three), "bypassPermissions");
    assert!(t.turn(&three, "count").starts_with("You have sent"));

    // An orchestrator can want it stricter, and not freer.
    let strict = there(&t, "strict", Some("manual"));
    assert!(asks_first(&t, &strict));
    let_ask(&t, &t.one, Asks::Never).unwrap();
    let plans = there(&t, "plans", Some("plan"));
    assert!(t.record(&plans).session.asks == Asks::AsChosen);
    assert_eq!(mode(&plans), "plan");
}

#[test]
fn a_sandbox_that_does_not_allow_it_never_gives_more() {
    let t = by_choice();
    choose(&t, None, Where::Sandbox);
    t.made.does("must-ask");
    let two = there(&t, "two", None);
    let told = |s: &str, what: &str| {
        let all = t.items(s);
        all.iter().filter(|i| i.text.contains(what)).count()
    };
    assert!(asks_first(&t, &two));
    assert_eq!(told(&two, "So it asks."), 1);

    t.made.does("root");
    begin(&t, "three", "delivery");
    let three = named(&t, "three").unwrap().id;
    wait_for("told", || {
        (told(&three, "Let this session ask for permission") == 1).then_some(())
    });
    t.until(&three, State::Stopped);
    // Only the person can change that, so the orchestrator isn't told how.
    let read = call(&t, "read_session {\"name\":\"three\"}");
    assert!(!read.contains("Let this session ask"), "{read}");
    // And then it starts.
    let_ask(&t, &three, Asks::AsChosen).unwrap();
    // Its brief was kept, and goes along.
    t.send(&three, "go on");
    t.until(&three, State::Idle);
    assert!(asks_first(&t, &three));
}
