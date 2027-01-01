//! What sessions were told and how the work went, with sessions that are stand-ins for Claude Code.
mod common;

use common::{Folder, STAND_IN};
use hub::figures::summary;
use hub::hub::{Config, Hub};
use hub::store::{Record, Store};
use hub_core::figures::{Counts, period};
use hub_core::session::{Mode, Role, Setup};
use hub_core::wire::{Answer, NewSession, Request};
use serde_json::{Value, json};
use std::path::PathBuf;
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
        let hub = Hub::start(config(&folder)).unwrap();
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
        let end = Instant::now() + Duration::from_secs(20);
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
        self.hub = Hub::start(config(&self.folder)).unwrap();
    }

    fn summary(&self) -> String {
        let (from, to) = period(&[]).unwrap();
        summary(&self.data(), &from, &to)
    }
}

fn config(folder: &Folder) -> Config {
    Config {
        data: folder.0.join("data"),
        claude: Some(STAND_IN.into()),
        claude_config: Some(folder.0.join("claude")),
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

#[test]
fn what_is_archived_is_summed_up_too() {
    let t = Trial::new();
    t.send(&t.id, "hello");
    t.own(turns(1));
    let before = t.summary();
    assert!(before.contains("Turns: 1\n"), "{before}");
    let (session, away) = (t.id.clone(), true);
    t.hub.ask(Request::PutAway { session, away }).unwrap();
    let end = Instant::now() + Duration::from_secs(20);
    loop {
        let session = t.id.clone();
        match t.hub.ask(Request::Archive { session }) {
            Ok(_) => break,
            Err(e) => assert!(e.contains("still ending") && Instant::now() < end, "{e}"),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    while t.store().folder_of(&t.id).exists() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(50));
    }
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
    t.own(|r| sum(r, |c| c.errors) == 1);
    t.quit();
}
