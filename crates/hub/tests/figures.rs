//! What sessions were told and how the work went, with sessions that are stand-ins for Claude Code.
mod common;

use common::{Folder, LONG, STAND_IN};
use hub::figures::summary;
use hub::hub::{Config, Hub, StartError};
use hub::store::{Record, Store};
use hub::terminal::InTerminal;
use hub_core::claude::transcript_in;
use hub_core::conversation::{Item, Kind};
use hub_core::figures::{Counts, period, today};
use hub_core::notes::{About, Note};
use hub_core::pull::{PullState, Status};
use hub_core::session::{Mode, Role, Setup, State, Update};
use hub_core::settings::Settings;
use hub_core::used::worth;
use hub_core::wire::{Answer, NewSession, Request};
use serde_json::{Value, json};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

struct Trial {
    folder: Folder,
    hub: Hub,
    /// The orchestrator.
    id: String,
}

impl Trial {
    fn new() -> Self {
        let folder = Folder::new();
        let usual = config(&folder);
        Trial::with(folder, usual)
    }

    fn with(folder: Folder, config: Config) -> Self {
        let hub = Hub::start(config).unwrap();
        let work = folder.0.join("work");
        std::fs::create_dir_all(&work).unwrap();
        let new = NewSession {
            name: "Beställningar".into(),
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

    fn data(&self) -> PathBuf {
        self.folder.0.join("data")
    }

    fn store(&self) -> Store {
        Store::new(&self.data())
    }

    fn send(&self, session: &str, text: &str) {
        let request = Request::Send {
            session: session.into(),
            text: text.into(),
            pictures: vec![],
        };
        self.hub.ask(request).unwrap();
    }

    fn call(&self, tool: &str, input: Value) {
        self.send(&self.id, &format!("call {tool} {input}"));
    }

    /// The record of the session with this name, once it is as wanted.
    fn until(&self, name: &str, wanted: impl Fn(&Record) -> bool) -> Record {
        let end = Instant::now() + LONG;
        loop {
            let (all, _) = self.store().load();
            let found = all.into_iter().find(|r| r.session.name == name);
            if let Some(r) = found.as_ref().filter(|r| wanted(r)) {
                return r.clone();
            }
            assert!(Instant::now() < end, "never as wanted: {found:#?}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn own(&self, wanted: impl Fn(&Record) -> bool) -> Record {
        self.until("Beställningar", wanted)
    }

    fn told(&self) -> String {
        let file = self.store().folder_of(&self.id).join("role.txt");
        std::fs::read_to_string(file).unwrap()
    }

    fn quit(&self) {
        self.hub.ask(Request::Quit).unwrap();
        self.hub.wait();
    }

    fn restart(&mut self) {
        let end = Instant::now() + LONG;
        self.hub = loop {
            match Hub::start(config(&self.folder)) {
                // Someone may still work on an archive.
                Err(StartError::AlreadyRunning) if Instant::now() < end => {}
                started => break started.unwrap(),
            }
            std::thread::sleep(Duration::from_millis(50));
        };
    }

    /// Open it in a terminal, type this there, and close it.
    fn type_there(&self, lines: &str) {
        let session = self.id.clone();
        let run = self.hub.ask(Request::ToTerminal { session });
        let run: InTerminal = serde_json::from_str(&run.unwrap().unwrap()).unwrap();
        self.own(|r| r.session.state == State::Terminal);
        let mut c = std::process::Command::new(&run.program);
        c.args(&run.args).current_dir(&run.folder);
        c.env("CLAUDE_CONFIG_DIR", run.config.as_ref().unwrap());
        let mut child = c.stdin(std::process::Stdio::piped()).spawn().unwrap();
        writeln!(child.stdin.take().unwrap(), "{lines}").unwrap();
        assert!(child.wait().unwrap().success());
    }

    fn take_back(&self) -> Record {
        let session = self.id.clone();
        self.hub.ask(Request::FromTerminal { session }).unwrap();
        self.own(|r| r.session.state == State::Stopped)
    }

    fn archive(&self) {
        let (session, away) = (self.id.clone(), true);
        self.hub.ask(Request::PutAway { session, away }).unwrap();
        let end = Instant::now() + LONG;
        loop {
            let session = self.id.clone();
            match self.hub.ask(Request::Archive { session }) {
                Ok(_) => break,
                Err(e) => assert!(e.contains("still ending") && Instant::now() < end, "{e}"),
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        // The hub doesn't wait for this when it quits.
        let done = || {
            let all = std::fs::read_dir(self.data().join("archive"));
            let all: Vec<_> = all.into_iter().flatten().flatten().collect();
            all.len() == 1 && all[0].path().extension().is_some_and(|e| e == "zip")
        };
        while !done() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn summary(&self) -> String {
        let (from, to) = period(&[]).unwrap();
        let end = Instant::now() + LONG;
        loop {
            let all = summary(&self.data(), &from, &to);
            // A hub that runs may be replacing a record just then.
            if !all.contains("could not be read") {
                return all;
            }
            assert!(Instant::now() < end, "{all}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn config(folder: &Folder) -> Config {
    Config {
        data: folder.0.join("data"),
        claude: Some(STAND_IN.into()),
        claude_config: Some(folder.0.join("claude")),
        program: Some(STAND_IN.into()),
        sandboxes: None,
        idle: None,
        ask_pull: |_| Err("Nobody to ask.".into()),
        slack: Default::default(),
    }
}

/// Over all days and versions.
fn sum(r: &Record, of: impl Fn(&Counts) -> u32) -> u32 {
    r.figures.days.iter().map(|d| of(&d.counts)).sum()
}

fn turns(n: u32) -> impl Fn(&Record) -> bool {
    move |r| sum(r, |c| c.turns) >= n && !r.in_turn
}

#[test]
fn a_conversation_keeps_what_it_was_told_at_first() {
    let mut t = Trial::new();
    t.send(&t.id, "hello");
    let mut record = t.own(turns(1));
    let newest = record.figures.now.instructions.clone();
    assert_eq!(record.figures.wording, newest);
    assert_eq!(record.figures.now.claude, "2.1.358");
    assert_eq!(record.figures.now.model, "sonnet");
    t.quit();

    // As if the hub had been updated since.
    let old = json!({"own":"The old text.\n{folders}","notes":"The old notes:"});
    let file = t.data().join("instructions").join("01d.json");
    std::fs::write(&file, old.to_string()).unwrap();
    record = t.own(|_| true);
    record.figures.wording = "01d".into();
    record.figures.now.instructions = "01d".into();
    t.store().save(&record).unwrap();
    t.restart();
    t.send(&t.id, "hello");
    record = t.own(turns(2));
    assert_eq!(record.figures.now.instructions, "01d");
    assert!(t.told().starts_with("The old text.\n- "));

    // What belongs to the session is as it is now.
    let more = t.folder.0.join("more");
    std::fs::create_dir_all(&more).unwrap();
    let (session, repos) = (t.id.clone(), vec![more.clone()]);
    t.hub.ask(Request::Repos { session, repos }).unwrap();
    t.own(|r| !r.running.awake);
    t.send(&t.id, "hello");
    t.own(turns(3));
    assert!(t.told().contains(&format!("- {}\n", more.display())));
    assert!(t.told().starts_with("The old text."));

    t.send(&t.id, "/clear");
    t.own(turns(4));
    let (session, go) = (t.id.clone(), true);
    t.hub.ask(Request::Afresh { session, go }).unwrap();
    t.send(&t.id, "hello");
    record = t.own(turns(5));
    assert_eq!(record.figures.now.instructions, newest);
    assert!(t.told().starts_with("You are an orchestrator"));
    t.quit();
    let summary = t.summary();
    assert!(summary.contains("orchestrator 01d+") && summary.contains(&newest));
}

#[test]
fn a_conversation_begun_in_a_terminal_gets_the_newest() {
    let mut t = Trial::new();
    t.send(&t.id, "hello");
    let mut record = t.own(turns(1));
    let newest = record.figures.now.instructions.clone();
    t.quit();
    // As if the hub had been updated since.
    let old = json!({"own":"The old text.","notes":"The old notes:"});
    let file = t.data().join("instructions").join("01d.json");
    std::fs::write(&file, old.to_string()).unwrap();
    record.figures.wording = "01d".into();
    record.figures.now.instructions = "01d".into();
    t.store().save(&record).unwrap();
    t.restart();

    t.type_there("/clear\nafter");
    assert!(t.told().starts_with("The old text."));
    let note = Note {
        n: 0,
        about: About::Wish,
        text: "Short answers".into(),
        at: 0,
    };
    let session = t.id.clone();
    t.hub.ask(Request::Note { session, note }).unwrap();
    t.take_back();

    // And keeps it, with the notes as they are now.
    for n in 2..=3 {
        t.send(&t.id, "hello");
        record = t.own(turns(n));
        assert!(!record.begun_there);
        assert_eq!(record.figures.now.instructions, newest);
        assert!(t.told().starts_with("You are an orchestrator"));
        assert!(t.told().contains("Short answers"));
    }
    t.quit();
}

#[test]
fn a_conversation_from_before_counts_as_unknown() {
    let mut t = Trial::new();
    t.send(&t.id, "hello");
    t.own(turns(1));
    t.quit();
    let mut record = t.own(|_| true);
    record.figures = Default::default();
    t.store().save(&record).unwrap();
    for n in 1..=2 {
        t.restart();
        t.send(&t.id, "hello");
        record = t.own(turns(n));
        assert_eq!(record.figures.now.instructions, "unknown");
        // It keeps the text from now on all the same.
        assert!(!record.figures.wording.is_empty());
        t.quit();
    }
    assert!(t.summary().contains("orchestrator unknown+"));
}

#[test]
fn how_the_work_went_is_counted_without_what_was_said() {
    let t = Trial::new();
    let start = |name: &str, role: &str, brief: &str| {
        t.call(
            "start_session",
            json!({"name":name,"role":role,"brief":brief}),
        );
    };
    start("1-quiet", "exploration", "sentinel");
    let quiet = t.until("1-quiet", |r| sum(r, |c| c.silent) == 1);
    let own = t.own(|_| true);
    assert_eq!(quiet.figures.now.under, own.figures.now.told());
    t.send(&quiet.session.id, "a sentinel for the session");
    t.until("1-quiet", turns(2));
    t.send(&quiet.session.id, "fail");
    let quiet = t.until("1-quiet", |r| sum(r, |c| c.errors) == 1);
    assert_eq!(sum(&quiet, |c| c.direct), 2);

    start("1-quiet", "exploration", "again");
    start("2", "sentinel", "x");
    let item = json!({"name":"3","role":"delivery","brief":"x","item":"sentinel#3"});
    t.call("start_session", item);
    let own = t.own(|r| sum(r, |c| c.refused.values().sum()) == 3);
    let mut refused = own.figures.days.iter().flat_map(|d| &d.counts.refused);
    assert!(refused.all(|(why, _)| ["name", "arguments", "item"].contains(&why.as_str())));

    // Counted when it is answered, and not when it is called off.
    t.own(|r| !r.in_turn);
    for allow in [false, true] {
        t.send(&t.id, "permission");
        let own = t.own(|r| !r.session.needs.is_empty());
        let session = t.id.clone();
        t.hub
            .ask(match allow {
                false => Request::Interrupt { session },
                true => Request::Answer {
                    session,
                    need: own.session.needs[0].id.clone(),
                    answer: Answer::Allow,
                    pictures: vec![],
                },
            })
            .unwrap();
        let own = t.own(|r| r.session.needs.is_empty() && !r.in_turn);
        assert_eq!(sum(&own, |c| c.permissions.n), u32::from(allow));
    }

    let report =
        json!({"kind":"DONE","summary":"ok","details":"","hindered":"a sentinel that hindered"});
    let brief = format!("call report {report}");
    t.send(&quiet.session.id, &brief);
    let reported = t.until("1-quiet", |r| !r.reports.is_empty() && !r.in_turn);
    t.quit();

    let notes = std::fs::read_to_string(t.data().join("hindered.jsonl")).unwrap();
    let note: Value = serde_json::from_str(&notes).unwrap();
    assert_eq!(note["text"], "a sentinel that hindered");
    assert_eq!(note["session"], reported.session.id.as_str());
    assert_eq!(note["told"], reported.figures.now.told());
    let log = std::fs::read_to_string(t.data().join("hub.log")).unwrap();
    let (all, _) = t.store().load();
    let figures = all.iter().map(|r| json!(r.figures).to_string());
    let summary = t.summary();
    for place in figures.chain([log, summary.clone()]) {
        assert!(!place.contains("sentinel"), "{place}");
        assert!(!place.contains("Beställningar") && !place.contains("1-quiet"));
    }
    assert!(summary.contains("Refused starts: 3 (arguments 1, item 1, name 1)"));
    assert!(summary.contains("Sessions that worked for it: 1"));
    assert!(summary.contains("Permission requests: 1, waited"));
}

/// In cents.
fn cost(r: &Record) -> u64 {
    r.figures.used().total / 10_000
}

#[test]
fn what_was_used_is_counted_once() {
    let mut t = Trial::new();
    t.send(&t.id, "dear");
    t.own(turns(1));
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(2))), 101);

    // Claude Code ends by itself, and the next process goes on from its total.
    let put_away = |t: &Trial| {
        let (session, away) = (t.id.clone(), true);
        t.hub.ask(Request::PutAway { session, away }).unwrap();
        t.own(|r| r.session.state == State::Stopped);
    };
    put_away(&t);
    t.send(&t.id, "dear");
    assert_eq!(cost(&t.own(turns(3))), 201);

    // One that is cut off doesn't write its total, so the next goes on from the one before.
    t.send(&t.id, "die");
    t.own(|r| sum(r, |c| c.errors) == 1);
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(4))), 202);
    t.quit();
    t.restart();
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(5))), 203);

    // What is used after a turn is known when the process has ended.
    t.send(&t.id, "late");
    assert_eq!(cost(&t.own(turns(6))), 204);
    put_away(&t);
    assert_eq!(cost(&t.own(|_| true)), 304);
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(7))), 305);

    // A new conversation begins from nothing.
    t.send(&t.id, "/clear");
    t.own(turns(8));
    let (session, go) = (t.id.clone(), true);
    t.hub.ask(Request::Afresh { session, go }).unwrap();
    t.send(&t.id, "dear");
    assert_eq!(cost(&t.own(turns(9))), 406);
    t.quit();
}

#[test]
fn what_was_used_in_a_terminal_is_counted() {
    let t = Trial::new();
    t.send(&t.id, "dear");
    t.own(turns(1));
    let session = t.id.clone();
    t.hub.ask(Request::ToTerminal { session }).unwrap();
    t.own(|r| r.session.state == State::Terminal);
    let transcript = transcript_in(&t.folder.0.join("claude/projects"), &t.id).unwrap();
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(transcript)
        .unwrap();
    writeln!(file, "{}", json!({"type":"cost-state","totalCostUSD":3.5})).unwrap();
    drop(file);
    let session = t.id.clone();
    t.hub.ask(Request::FromTerminal { session }).unwrap();
    assert_eq!(cost(&t.own(|r| r.session.state == State::Stopped)), 350);
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(2))), 351);
    t.quit();
}

#[test]
fn what_was_used_around_a_clear_in_a_terminal_is_counted_once() {
    let mut t = Trial::new();
    t.send(&t.id, "dear");
    t.own(turns(1));
    // Before it, between two of them, and after.
    t.type_there("dear\nhello\n/clear\ndear\n/clear\nhello\nhello");
    assert_eq!(cost(&t.take_back()), 303);
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(2))), 304);
    t.quit();
    t.restart();
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(3))), 305);

    // Nothing is said after the last one, so the next conversation is new.
    t.type_there("hello\n/clear");
    assert_eq!(cost(&t.take_back()), 306);
    t.send(&t.id, "dear");
    assert_eq!(cost(&t.own(turns(4))), 406);
    // And without any.
    t.type_there("hello");
    assert_eq!(cost(&t.take_back()), 407);
    t.send(&t.id, "hello");
    assert_eq!(cost(&t.own(turns(5))), 408);
    t.quit();
}

#[test]
fn what_an_archived_one_used_today_is_still_known() {
    let mut t = Trial::new();
    t.send(&t.id, "dear");
    let used = t.own(turns(1)).figures.used();
    assert_eq!(used.on(&today()), 1_000_000);
    t.archive();
    t.quit();
    t.restart();
    let (tell, told) = channel();
    t.hub.subscribe(move |u| tell.send(u.clone()).is_ok());
    let end = LONG;
    let all = loop {
        if let Update::Archived { all } = told.recv_timeout(end).unwrap() {
            break all;
        }
    };
    assert_eq!(all[0].used, used);
    t.quit();
}

#[test]
fn what_is_archived_is_summed_up_too() {
    let t = Trial::new();
    t.send(&t.id, "hello");
    t.own(turns(1));
    let before = t.summary();
    assert!(before.contains("Turns: 1\n"), "{before}");
    t.archive();
    t.quit();
    assert_eq!(t.summary(), before);
}

#[test]
fn a_start_that_fails_is_an_error() {
    let t = Trial::new();
    let work = t.folder.0.join("work");
    std::fs::remove_dir_all(&work).unwrap();
    let request = Request::Send {
        session: t.id.clone(),
        text: "hello".into(),
        pictures: vec![],
    };
    assert!(t.hub.ask(request).unwrap_err().contains("is gone"));
    let own = t.own(|r| sum(r, |c| c.errors) == 1);
    assert_eq!(causes(&own), ["folder 1"]);
    t.quit();
}

/// Over all days and versions, sorted.
fn causes(r: &Record) -> Vec<String> {
    let days = r.figures.days.iter();
    let all = days.flat_map(|d| d.counts.causes.iter().map(|(why, n)| format!("{why} {n}")));
    let mut all: Vec<_> = all.collect();
    all.sort();
    all
}

#[test]
fn errors_are_counted_by_cause_and_never_in_claude_codes_words() {
    let t = Trial::new();
    for (n, text) in ["fail", "fail rate_limit", "fail sentinel", "die", "deaf"]
        .into_iter()
        .enumerate()
    {
        t.send(&t.id, text);
        t.own(|r| sum(r, |c| c.errors) == n as u32 + 1 && !r.in_turn);
    }
    let own = t.own(|_| true);
    assert_eq!(
        causes(&own),
        ["ended 1", "killed 1", "limit 1", "request 1", "unknown 1"]
    );
    t.quit();
    let log = std::fs::read_to_string(t.data().join("hub.log")).unwrap();
    let all = t.summary();
    assert!(all.contains("  Errors: 5 (ended 1, killed 1, limit 1, request 1, unknown 1)\n"));
    for place in [json!(own.figures).to_string(), log, all] {
        assert!(!place.contains("sentinel"), "{place}");
    }
}

#[test]
fn a_conversation_that_cannot_be_resumed_is_one_error() {
    let mut t = Trial::new();
    let new = json!({"name":"x","role":"exploration","brief":"job"});
    t.call("start_session", new);
    // It waits for its timer, so the next hub starts it without a word.
    let x = t.until("x", |r| !r.running.is_empty() && turns(1)(r));
    let x = x.session.id;
    t.own(|r| !r.in_turn);
    t.quit();
    std::fs::write(t.folder.0.join("claude/broken"), "").unwrap();
    t.restart();
    let count = |id: &str, wanted: &dyn Fn(&Item) -> bool| {
        let items = t.store().conversation(id);
        items.iter().filter(|i| wanted(i)).count()
    };
    let told = |i: &Item| i.kind == Kind::Report && i.text.contains("Session x ");
    // The orchestrator can't be resumed either, so it is only in its conversation that it was told.
    for n in 1..=2 {
        let end = Instant::now() + LONG;
        while count(&x, &|i| i.title == "Claude stopped") < n {
            assert!(Instant::now() < end, "never ended {n} times");
            std::thread::sleep(Duration::from_millis(50));
        }
        // The hub does one thing at a time, and is done with the end when it has answered this.
        let session = x.clone();
        t.hub.ask(Request::Open { session }).unwrap();
        let record = t.until("x", |r| r.session.state == State::Stopped);
        assert_eq!(causes(&record), [format!("resume {n}")]);
        assert_eq!(count(&t.id, &told), n);
        if n == 1 {
            // Also with a message, which is kept.
            t.send(&x, "again");
        }
    }
    let kept = t.until("x", |_| true).unanswered;
    assert_eq!(kept.len(), 1);
    assert_eq!(count(&t.id, &|i| told(i) && i.text.contains("kept")), 1);
    t.quit();
}

#[test]
fn what_waited_for_a_place_was_not_cut_off() {
    let mut t = Trial::new();
    let settings = Settings {
        sessions: 1,
        ..Settings::default()
    };
    t.hub.ask(Request::Settings { settings }).unwrap();
    let start = |name: &str, brief: &str| {
        let new = json!({"name":name,"role":"exploration","brief":brief});
        t.call("start_session", new);
    };
    start("1", "permission");
    t.until("1", |r| !r.session.needs.is_empty());
    start("2", "hello");
    let waits = |r: &Record| json!(r.figures)["place"].is_u64();
    t.until("2", waits);
    let (places, cut_off) = (|c: &Counts| c.places.n, |c: &Counts| c.cut_off);
    t.own(|r| !r.in_turn);
    t.quit();
    let two = t.until("2", |r| !waits(r));
    assert_eq!((sum(&two, places), sum(&two, cut_off)), (1, 0));

    // Both wait for the only place, and the first was in a turn.
    t.restart();
    for name in ["1", "2"] {
        let wanted = |r: &Record| sum(r, |c| c.turns) >= 1 && !r.in_turn;
        t.until(name, wanted);
    }
    let (one, two) = (t.until("1", |_| true), t.until("2", |_| true));
    assert_eq!((sum(&one, cut_off), sum(&two, cut_off)), (1, 0));
    assert_eq!(sum(&one, places) + sum(&two, places), 2);
    // Also when it is resumed. The person's message starts the first beside it, so it has to end before that.
    let session = two.session.id.clone();
    t.hub.ask(Request::Stop { session }).unwrap();
    t.until("2", |r| r.session.state == State::Stopped);
    t.send(&one.session.id, "permission");
    t.until("1", |r| !r.session.needs.is_empty());
    let before = sum(&two, places);
    t.call("message_session", json!({"name":"2","text":"again"}));
    t.until("2", waits);
    let session = one.session.id.clone();
    t.hub.ask(Request::Stop { session }).unwrap();
    t.until("2", |r| sum(r, places) == before + 1);
    t.quit();
    let all = t.summary();
    assert!(all.contains("Turns cut off that went on: 1\n"), "{all}");
    assert!(all.contains("Waits for a place to run: 3, waited"), "{all}");
}

#[test]
fn an_item_waits_until_the_ones_before_it_are_finished() {
    let t = Trial::new();
    let item = |id: &str, after: Value| json!({"repo":"sentinel","id":id,"title":"sentinel","start":"now","after":after});
    let items = json!([
        item("1", json!([])),
        item("2", json!(["1"])),
        item("3", json!(["1"]))
    ]);
    t.call("plan", json!({"items":items,"waiting_for_go":true}));
    t.own(|r| r.session.plan.is_some() && !r.in_turn);
    // So far it waits for the go.
    assert!(t.own(|_| true).item_waits.is_empty());
    t.call("plan", json!({"items":items}));
    t.own(|r| r.item_waits.len() == 2);
    // The person doesn't want to wait, which ends the wait too.
    let early = Request::Early {
        session: t.id.clone(),
        item: "sentinel#3".into(),
    };
    t.hub.ask(early).unwrap();
    let waited = |n| move |r: &Record| sum(r, |c| c.items.n) == n && !r.in_turn;
    assert_eq!(t.own(waited(1)).item_waits.len(), 1);

    let report = json!({"kind":"DONE","summary":"ok","details":""});
    let brief = format!("call report {report}");
    t.call(
        "start_session",
        json!({"name":"1","role":"delivery","brief":brief}),
    );
    let own = t.own(waited(2));
    assert!(own.item_waits.is_empty());
    assert!(!json!(own.figures).to_string().contains("sentinel"));
    t.quit();
    let all = t.summary();
    assert!(all.contains("Items that waited for earlier ones: 2, waited"));
}

#[test]
fn a_delivery_is_counted_once_however_often_it_is_woken() {
    static SERVER: Mutex<PullState> = Mutex::new(PullState::Open);
    let folder = Folder::new();
    let asks = |folder: &Folder| Config {
        ask_pull: |_| {
            let (state, review) = (*SERVER.lock().unwrap(), None);
            Ok(Status { state, review })
        },
        ..config(folder)
    };
    let first = asks(&folder);
    let mut t = Trial::with(folder, first);
    let item = json!({"repo":"sentinel","id":"1","title":"sentinel","start":"now"});
    t.call("plan", json!({"items":[item]}));
    t.own(|r| r.session.plan.is_some() && !r.in_turn);
    let report = |kind: &str| {
        let details = "https://github.com/sentinel/b/pull/7";
        let report = json!({"kind":kind,"summary":"ok","details":details});
        format!("call report {report}")
    };
    let new = |name: &str, brief: &str| json!({"name":name,"role":"delivery","brief":brief});
    t.call("start_session", new("1", &report("IN_REVIEW")));
    let state = |r: &Record| r.session.pull.as_ref().and_then(|p| p.state);
    let one = t.until("1", |r| !r.in_turn && !r.reports.is_empty());
    let ended = |n: u32| format!("  Deliveries that ended: {n}\n");
    assert!(t.summary().contains(&ended(0)), "{}", t.summary());

    *SERVER.lock().unwrap() = PullState::Merged;
    t.hub.ask(Request::Look).unwrap();
    t.until("1", |r| state(r) == Some(PullState::Merged));
    let merged = |t: &Trial| {
        let (all, told) = (t.summary(), "merged: 1, median ");
        // For its own version and for its orchestrator's.
        assert_eq!(all.matches(&ended(1)).count(), 2, "{all}");
        assert_eq!(all.matches(told).count(), 2, "{all}");
    };
    merged(&t);

    // It says that it is done, and the hub asks once more.
    t.send(&one.session.id, &report("DONE"));
    t.until("1", |r| {
        r.reports.iter().any(|r| r.kind == "DONE") && state(r) == Some(PullState::Merged)
    });
    merged(&t);
    t.quit();
    t.hub = Hub::start(asks(&t.folder)).unwrap();
    t.send(&one.session.id, &report("PARKED"));
    t.until("1", |r| {
        r.reports.iter().any(|r| r.kind == "PARKED") && !r.in_turn
    });
    merged(&t);
    let (all, _) = t.store().load();
    for r in all {
        assert!(!json!(r.figures).to_string().contains("sentinel"));
    }
    t.archive();
    t.quit();
    merged(&t);
    assert!(!t.summary().contains("sentinel"));
}

#[test]
fn a_delivery_that_is_ended_before_it_is_done_was_stopped() {
    let mut t = Trial::new();
    let new = json!({"name":"1","role":"delivery","brief":"permission"});
    t.call("start_session", new);
    let one = t.until("1", |r| !r.session.needs.is_empty());
    // The hub's own end isn't the person's.
    t.quit();
    assert!(t.summary().contains("Deliveries that ended: 0"));
    t.restart();
    let session = one.session.id.clone();
    t.until("1", |r| r.resumed == 0 && !r.in_turn);
    t.send(&session, "permission");
    t.until("1", |r| !r.session.needs.is_empty());
    t.hub.ask(Request::Stop { session }).unwrap();
    t.until("1", |r| r.session.state == State::Stopped);
    assert!(t.summary().contains("stopped: 1, median "));

    // It goes on after all. The turn's cost comes after the report in it.
    let report = json!({"kind":"DONE","summary":"ok","details":""});
    t.send(&one.session.id, &format!("call report {report}"));
    let one = t.until("1", |r| !r.reports.is_empty() && !r.in_turn);
    let all = t.summary();
    assert!(!all.contains("stopped") && all.contains("done: 1, median "));
    let worth = worth(one.figures.used().total);
    assert!(!worth.is_empty() && all.contains(&worth), "{all}");
    t.archive();
    t.quit();
    assert_eq!(t.summary(), all);
}

#[test]
fn nothing_waits_for_what_was_done_before_the_plan() {
    let t = Trial::new();
    let report = json!({"kind":"DONE","summary":"ok","details":""});
    let new = json!({"name":"1","role":"delivery","brief":format!("call report {report}")});
    t.call("start_session", new);
    t.until("1", |r| !r.reports.is_empty() && !r.in_turn);
    t.own(|r| !r.in_turn);
    let item = |id: &str, after: Value| json!({"repo":"a","id":id,"title":"b","start":"now","after":after});
    t.call(
        "plan",
        json!({"items":[item("1", json!([])), item("2", json!(["1"]))]}),
    );
    let own = t.own(|r| r.session.plan.is_some() && !r.in_turn);
    assert_eq!((own.item_waits.len(), sum(&own, |c| c.items.n)), (0, 0));
    t.quit();
}

#[test]
fn a_turn_that_the_person_ended_is_not_cut_off_later() {
    let mut t = Trial::new();
    let settings = Settings {
        sessions: 1,
        ..Settings::default()
    };
    t.hub.ask(Request::Settings { settings }).unwrap();
    let waits = |r: &Record| json!(r.figures)["place"].is_u64();
    let asks = |r: &Record| !r.session.needs.is_empty();
    let start = |name: &str| {
        let new = json!({"name":name,"role":"exploration","brief":"permission"});
        t.call("start_session", new);
    };
    start("1");
    let one = t.until("1", asks);
    assert_eq!(json!(one.figures)["at_work"], true);
    start("2");
    let two = t.until("2", waits);
    // The person starts the second too, so both are in a turn when the hub ends.
    t.send(&two.session.id, "permission");
    t.until("2", asks);
    t.quit();
    // Without a transcript they begin again with their brief, so the one that gets the only place keeps it.
    for r in [&one, &two] {
        let transcript = transcript_in(&t.folder.0.join("claude/projects"), &r.session.id);
        std::fs::remove_file(transcript.unwrap()).unwrap();
    }
    t.restart();
    let end = Instant::now() + LONG;
    let waiting = loop {
        let (all, _) = t.store().load();
        if let Some(r) = all.into_iter().find(waits) {
            break r;
        }
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(20));
    };
    let (session, name) = (waiting.session.id.clone(), waiting.session.name.clone());
    t.hub.ask(Request::Stop { session }).unwrap();
    let ended = t.until(&name, |r| !waits(r));
    assert!(json!(ended.figures)["at_work"].is_null());
    t.quit();
}

#[test]
fn an_item_waits_on_when_the_one_before_it_says_done_too_early() {
    static SERVER: Mutex<PullState> = Mutex::new(PullState::Open);
    let folder = Folder::new();
    let config = Config {
        ask_pull: |_| {
            let (state, review) = (*SERVER.lock().unwrap(), None);
            Ok(Status { state, review })
        },
        ..config(&folder)
    };
    let t = Trial::with(folder, config);
    let item = |id: &str, after: Value| json!({"repo":"a","id":id,"title":"b","start":"now","after":after});
    let items = json!([item("1", json!([])), item("2", json!(["1"]))]);
    t.call("plan", json!({"items":items}));
    let began = t.own(|r| r.item_waits.len() == 1 && !r.in_turn).item_waits;
    let report =
        json!({"kind":"DONE","summary":"ok","details":"https://github.com/a/b/pull/7"}).to_string();
    let new = json!({"name":"1","role":"delivery","brief":format!("call report {report}")});
    t.call("start_session", new);
    let state = |r: &Record| r.session.pull.as_ref().and_then(|p| p.state);
    t.until("1", |r| state(r) == Some(PullState::Open));
    let own = t.own(|r| !r.in_turn);
    assert_eq!((sum(&own, |c| c.items.n), own.item_waits), (0, began));
    *SERVER.lock().unwrap() = PullState::Merged;
    t.hub.ask(Request::Look).unwrap();
    assert!(t.own(|r| sum(r, |c| c.items.n) == 1).item_waits.is_empty());
    t.quit();
}
