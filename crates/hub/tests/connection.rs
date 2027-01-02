//! A window's connection to the hub, with a stand-in for Claude Code behind it.
mod common;

use common::{Folder, LONG, STAND_IN};
use hub::client::{Client, Event, Timing};
use hub::hub::{Config, StartError};
use hub::server::Server;
use hub_core::conversation::{Item, Kind};
use hub_core::session::{Mode, Role, Setup, State, Update};
use hub_core::wire::{ADDRESS_FILE, Address, NewSession, Outcome, Request};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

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

fn start(folder: &Folder) -> Server {
    Server::start(config(folder), "c3f822c 1").unwrap()
}

fn address(folder: &Folder) -> Address {
    let file = folder.0.join("data").join(ADDRESS_FILE);
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

/// A window without anything to look at.
struct Window {
    client: Client,
    events: Receiver<Event>,
    state: Option<State>,
    items: Vec<Item>,
    live: String,
    /// The conversation is on its way, and what comes before it is in it.
    opening: bool,
}

impl Window {
    fn open(folder: &Folder, timing: Timing) -> Self {
        let (tx, events) = channel();
        let client = Client::new(
            &folder.0.join("data"),
            timing,
            || panic!("a hub is running"),
            move |e| drop(tx.send(e)),
        );
        Window {
            client,
            events,
            state: None,
            items: vec![],
            live: String::new(),
            opening: false,
        }
    }

    fn ask(&self, request: Request) -> Outcome {
        let (tx, rx) = channel();
        self.client.ask(request, move |o| tx.send(o).unwrap());
        rx.recv_timeout(LONG).unwrap()
    }

    fn until(&mut self, what: &str, done: impl Fn(&Self, &Event) -> bool) {
        loop {
            let e = self.events.recv_timeout(LONG);
            let e = e.unwrap_or_else(|_| panic!("never {what}: {:?} {:?}", self.state, self.items));
            match &e {
                Event::Connected(_) => self.items.clear(),
                Event::Lost => {}
                Event::Update(Update::Whole { session, .. }) => {
                    self.state = Some(session.state);
                    let session = session.id.clone();
                    self.opening = true;
                    self.client.ask(Request::Open { session }, |_| ());
                }
                Event::Update(Update::Conversation { items, live, .. }) => {
                    (self.items, self.live) = (items.clone(), live.clone());
                    self.opening = false;
                }
                Event::Update(Update::Changed { session }) => self.state = Some(session.state),
                Event::Update(Update::Items { .. } | Update::Live { .. }) if self.opening => {}
                Event::Update(Update::Items { items, .. }) => {
                    self.items.extend(items.iter().cloned());
                    self.live.clear();
                }
                Event::Update(Update::Live { more, .. }) => self.live += more,
                Event::Update(
                    Update::All
                    | Update::Commands { .. }
                    | Update::Account { .. }
                    | Update::Settings { .. }
                    | Update::Removed { .. }
                    | Update::Archived { .. }
                    | Update::Slack { .. }
                    | Update::Sandboxes
                    | Update::Ending,
                ) => {}
            }
            if done(self, &e) {
                return;
            }
        }
    }

    fn until_connected(&mut self) {
        self.until("connected", |_, e| matches!(e, Event::Connected(_)));
    }

    fn quit(self, server: Server) {
        self.client.quit(|_| ());
        server.wait();
    }
}

fn new_session(folder: &Folder) -> Request {
    Request::Create(NewSession {
        name: "one".into(),
        role: Role::Orchestrator,
        parent: None,
        folder: folder.0.clone(),
        setup: Setup {
            model: "sonnet".into(),
            mode: Mode::Manual,
        },
        for_sessions: None,
        deliveries_in: Default::default(),
        asks: Default::default(),
        brief: String::new(),
    })
}

fn say(session: &str, text: &str) -> Request {
    Request::Send {
        session: session.into(),
        text: text.into(),
        pictures: vec![],
    }
}

#[test]
fn a_window_can_close_and_reopen_in_the_middle_of_a_turn() {
    let folder = Folder::new();
    let server = start(&folder);
    let mut first = Window::open(&folder, Timing::default());
    first.until_connected();
    let id = first.ask(new_session(&folder)).unwrap().unwrap();
    assert_eq!(first.ask(say(&id, "slow")), Ok(None));
    first.until("writing", |w, _| w.live.len() > 20);
    drop(first);

    let mut second = Window::open(&folder, Timing::default());
    second.until("there", |w, _| w.state.is_some());
    assert_eq!(second.state, Some(State::Working));
    second.until("told that it was all", |_, e| {
        matches!(e, Event::Update(Update::All))
    });
    second.until("open", |w, _| !w.opening);
    // It has the text so far, and the rest follows without a gap.
    assert!(second.live.starts_with("word word"), "{}", second.live);
    second.until("done", |w, _| w.state == Some(State::Idle));
    let whole = Item::new(Kind::Assistant, "", "word ".repeat(200).trim());
    let at = |n: usize| second.items[n].at;
    assert!(0 < at(0) && at(0) <= at(1));
    let expected = [
        Item {
            at: at(0),
            ..Item::new(Kind::User, "", "slow")
        },
        Item { at: at(1), ..whole },
    ];
    assert_eq!(second.items, expected);
    second.quit(server);
    assert!(!folder.0.join("data").join(ADDRESS_FILE).exists());
}

#[test]
fn an_error_comes_back_in_words() {
    let folder = Folder::new();
    let server = start(&folder);
    let mut window = Window::open(&folder, Timing::default());
    window.until_connected();
    assert_eq!(
        window.ask(say("nobody", "hello")),
        Err("There is no such session.".into())
    );
    window.quit(server);
}

#[test]
fn a_connection_without_the_token_is_refused() {
    let folder = Folder::new();
    let server = start(&folder);
    let port = address(&folder).port;
    for first in [
        "",
        "not the token",
        "GET / HTTP/1.1\r\nHost: 127.0.0.1",
        &"x".repeat(100_000),
    ] {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        s.set_read_timeout(Some(LONG)).unwrap();
        // The hub may hang up before it has all of it.
        let _ = writeln!(s, "{first}");
        let _ = writeln!(s, "{{\"n\":1,\"ask\":\"ping\"}}");
        let mut got = vec![];
        let _ = s.read_to_end(&mut got);
        assert_eq!(got, b"", "{}", String::from_utf8_lossy(&got));
    }
    let mut window = Window::open(&folder, Timing::default());
    window.until_connected();
    window.quit(server);
}

#[test]
fn a_new_hub_is_found() {
    let folder = Folder::new();
    let (tx, events) = channel();
    let (asked, starts) = channel();
    let _client = Client::new(
        &folder.0.join("data"),
        Timing::default(),
        move || {
            let _ = asked.send(());
            Ok(())
        },
        move |e| {
            if !matches!(e, Event::Update(_)) {
                drop(tx.send(e));
            }
        },
    );
    starts.recv_timeout(LONG).expect("a hub is asked for");
    let server = start(&folder);
    assert!(matches!(events.recv_timeout(LONG), Ok(Event::Connected(v)) if v == "c3f822c 1"));
    let mut other = Window::open(&folder, Timing::default());
    other.until_connected();
    other.quit(server);
    // The person ended it, so no window starts another. But one that somebody starts is found.
    assert!(matches!(events.recv_timeout(LONG), Ok(Event::Lost)));
    assert!(starts.recv_timeout(Duration::from_millis(500)).is_err());
    let server = start(&folder);
    assert!(matches!(events.recv_timeout(LONG), Ok(Event::Connected(_))));
    let mut other = Window::open(&folder, Timing::default());
    other.until_connected();
    other.quit(server);
}

#[test]
fn a_hub_does_not_wait_for_one_that_runs() {
    let folder = Folder::new();
    let server = start(&folder);
    let began = Instant::now();
    let second = Server::start(config(&folder), "c3f822c 1");
    assert!(matches!(second, Err(StartError::AlreadyRunning)));
    assert!(began.elapsed() < Duration::from_secs(2));
    let mut window = Window::open(&folder, Timing::default());
    window.until_connected();
    window.quit(server);
}

#[test]
fn a_hub_waits_for_the_last_one_to_be_gone() {
    let folder = Folder::new();
    let data = folder.0.join("data");
    std::fs::create_dir_all(&data).unwrap();
    let lock = std::fs::File::create(data.join("hub.lock")).unwrap();
    lock.lock().unwrap();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            lock.unlock().unwrap();
        });
        let server = start(&folder);
        let mut window = Window::open(&folder, Timing::default());
        window.until_connected();
        window.quit(server);
    });
}

/// What went wrong in the trial's first run: the hub had stopped reading, and nothing noticed.
#[test]
fn a_hub_that_does_not_answer_is_noticed() {
    let folder = Folder::new();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let deaf = Address {
        port: listener.local_addr().unwrap().port(),
        token: "t".into(),
    };
    std::fs::create_dir_all(folder.0.join("data")).unwrap();
    let file = folder.0.join("data").join(ADDRESS_FILE);
    std::fs::write(file, serde_json::to_vec(&deaf).unwrap()).unwrap();
    std::thread::spawn(move || {
        let mut open = vec![];
        for s in listener.incoming().flatten() {
            let mut token = String::new();
            BufReader::new(&s).read_line(&mut token).unwrap();
            writeln!(&s, "{{\"hello\":\"0\"}}").unwrap();
            open.push(s);
        }
    });
    let timing = || Timing {
        check: Duration::from_millis(100),
        patience: Duration::from_millis(300),
    };
    let mut window = Window::open(&folder, timing());
    window.until_connected();
    let outcome = window.ask(say("one", "hello"));
    assert!(outcome.unwrap_err().contains("lost"));
    window.until("lost", |_, e| matches!(e, Event::Lost));
    window.until_connected();

    // Also when nobody asks for anything.
    let mut idle = Window::open(&folder, timing());
    idle.until_connected();
    idle.until("lost", |_, e| matches!(e, Event::Lost));
}
