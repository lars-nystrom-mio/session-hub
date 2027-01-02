//! What goes to Slack and comes back, against a stand-in for Slack on this computer.
mod common;

use common::{Folder, LONG, STAND_IN};
use hub::hub::{Config, Hub};
use hub::slack::Place;
use hub_core::session::{Mode, Role, Session, Setup, Update};
use hub_core::settings::Settings;
use hub_core::slack::{Going, How, Keys, Slack};
use hub_core::wire::{NewSession, Request};
use serde_json::{Value, json};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use tungstenite::{Message, WebSocket};

const ME: &str = "U0ME";

struct StandIn {
    base: String,
    /// The method, the key and what was sent.
    calls: Receiver<(String, String, Value)>,
    lines: Receiver<WebSocket<TcpStream>>,
}

/// It takes the tokens `xoxb-good` and `xapp-good`.
fn stand_in() -> StandIn {
    let http = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let base = format!("http://{}", http.server_addr());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("ws://{}/link", listener.local_addr().unwrap());
    let (told, calls) = channel();
    std::thread::spawn(move || answer(&http, &address, &told));
    let (opened, lines) = channel();
    std::thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let mut line = tungstenite::accept(s).unwrap();
            line.send(Message::text(json!({"type":"hello"}).to_string()))
                .unwrap();
            if opened.send(line).is_err() {
                return;
            }
        }
    });
    StandIn { base, calls, lines }
}

fn answer(http: &tiny_http::Server, address: &str, told: &Sender<(String, String, Value)>) {
    for (n, mut request) in http.incoming_requests().enumerate() {
        let method = request.url().trim_start_matches('/').to_string();
        let key = request.headers().iter();
        let key = key.filter(|h| h.field.equiv("Authorization"));
        let key = key.map(|h| h.value.to_string()).collect::<String>();
        let what: Value = serde_json::from_reader(request.as_reader()).unwrap();
        let good = match &*method {
            "apps.connections.open" => "Bearer xapp-good",
            _ => "Bearer xoxb-good",
        };
        let answer = match key == good {
            true if what["blocks"].to_string().contains("unlucky") => {
                json!({"ok":false,"error":"invalid_blocks"})
            }
            true => json!({"ok":true,"url":address,"channel":"D1","ts":format!("{n}.0")}),
            false => json!({"ok":false,"error":"invalid_auth"}),
        };
        let _ = told.send((method, key, what));
        let _ = request.respond(tiny_http::Response::from_string(answer.to_string()));
    }
}

impl StandIn {
    /// The next message that is written or changed.
    fn next(&self, method: &str) -> Value {
        loop {
            let (m, _, what) = self.calls.recv_timeout(LONG).expect(method);
            if m != "apps.connections.open" {
                assert_eq!(m, method, "{what}");
                return what;
            }
        }
    }

    fn is_quiet(&self) {
        let more = self.calls.recv_timeout(Duration::from_millis(400));
        assert!(more.is_err(), "{more:?}");
    }
}

fn hub(folder: &Folder, slack: &StandIn) -> Hub {
    let place = Place {
        base: slack.base.clone(),
        wait: Duration::ZERO,
    };
    Hub::start(Config {
        data: folder.0.join("data"),
        claude: Some(STAND_IN.into()),
        claude_config: Some(folder.0.join("claude")),
        program: None,
        sandboxes: None,
        idle: None,
        ask_pull: |_| Err("Nobody to ask.".into()),
        slack: place,
    })
    .unwrap()
}

fn choose(hub: &Hub, how: How) {
    let slack = Slack {
        how,
        user: ME.into(),
    };
    let settings = Settings {
        slack,
        ..Settings::default()
    };
    hub.ask(Request::Settings { settings }).unwrap();
}

fn give_keys(hub: &Hub, bot: &str, app: &str) -> Result<(), String> {
    let keys = Keys {
        bot: Some(bot.into()),
        app: Some(app.into()),
    };
    hub.ask(Request::Slack { keys }).map(drop)
}

/// An orchestrator that is told this.
fn session(hub: &Hub, folder: &Folder, text: &str) {
    let work = folder.0.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let new = NewSession {
        name: "Kassan".into(),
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
    let session = hub.ask(Request::Create(new)).unwrap().unwrap();
    hub.ask(Request::Send {
        session,
        text: text.into(),
        pictures: vec![],
    })
    .unwrap();
}

fn updates(hub: &Hub) -> Receiver<Update> {
    let (tx, rx) = channel();
    hub.subscribe(move |u| tx.send(u.clone()).is_ok());
    rx
}

fn until_going(updates: &Receiver<Update>, done: impl Fn(&Going) -> bool) {
    let mut last = None;
    loop {
        match updates.recv_timeout(LONG) {
            Ok(Update::Slack { going }) if done(&going) => return,
            Ok(Update::Slack { going }) => last = Some(going),
            Ok(_) => {}
            Err(_) => panic!("last heard {last:?}"),
        }
    }
}

fn until_session(updates: &Receiver<Update>, done: impl Fn(&Session) -> bool) {
    loop {
        if let Update::Whole { session, .. } | Update::Changed { session } =
            updates.recv_timeout(LONG).unwrap()
            && done(&session)
        {
            return;
        }
    }
}

/// Press this button in the message, as this person.
fn press(line: &mut WebSocket<TcpStream>, message: &Value, ts: &str, button: &str, user: &str) {
    press_with(line, message, ts, button, user, &Value::Null);
}

fn press_with(
    line: &mut WebSocket<TcpStream>,
    message: &Value,
    ts: &str,
    button: &str,
    user: &str,
    state: &Value,
) {
    let blocks = message["blocks"].as_array().unwrap().iter();
    let mut buttons = blocks.flat_map(|b| b["elements"].as_array().into_iter().flatten());
    let action = buttons.find(|b| b["action_id"] == button).expect(button);
    let payload = json!({"type":"block_actions","user":{"id":user},"actions":[action],"state":{"values":state},
        "container":{"channel_id":"D1","message_ts":ts}});
    let envelope = json!({"type":"interactive","envelope_id":"e1","payload":payload});
    line.send(Message::text(envelope.to_string())).unwrap();
    let heard: Value = serde_json::from_str(line.read().unwrap().to_text().unwrap()).unwrap();
    assert_eq!(heard["envelope_id"], "e1");
}

#[test]
fn nothing_is_sent_until_it_is_chosen() {
    let (folder, slack) = (Folder::new(), stand_in());
    let hub = hub(&folder, &slack);
    give_keys(&hub, "xoxb-good", "xapp-good").unwrap();
    session(&hub, &folder, "permission");
    until_session(&updates(&hub), |s| !s.needs.is_empty());
    slack.is_quiet();

    // What waits already is told when it is turned on, with no names and not what it is.
    choose(&hub, How::Notify);
    let first = slack.next("chat.postMessage");
    assert_eq!(first["channel"], ME);
    assert!(!first.to_string().contains("Kassan"), "{first}");
    slack.is_quiet();
    assert!(slack.lines.try_recv().is_err(), "it listens for nothing");

    // The message is changed when the person has answered in the window.
    let session = first_session(&hub);
    let need = session.needs[0].id.clone();
    hub.ask(Request::Answer {
        session: session.id,
        need,
        answer: hub_core::wire::Answer::Refuse,
        pictures: vec![],
    })
    .unwrap();
    let changed = slack.next("chat.update");
    assert!(changed["text"].as_str().unwrap().contains("no longer"));
    slack.is_quiet();
    hub.ask(Request::Quit).unwrap();
    hub.wait();
}

fn first_session(hub: &Hub) -> Session {
    let all = updates(hub);
    loop {
        if let Update::Whole { session, .. } = all.recv_timeout(LONG).unwrap() {
            return session;
        }
    }
}

#[test]
fn a_command_is_allowed_from_slack_by_the_person_only() {
    let (folder, slack) = (Folder::new(), stand_in());
    let hub = hub(&folder, &slack);
    let heard = updates(&hub);
    give_keys(&hub, "xoxb-good", "xapp-good").unwrap();
    choose(&hub, How::Answer);
    until_going(&heard, |g| g.text.starts_with("Connected"));
    let mut line = slack.lines.recv_timeout(LONG).unwrap();

    session(&hub, &folder, "permission");
    let asked = slack.next("chat.postMessage");
    assert!(asked["blocks"].to_string().contains("wants to run"));
    press(&mut line, &asked, "7.0", "allow", "U0OTHER");
    slack.is_quiet();
    assert_eq!(first_session(&hub).needs.len(), 1);

    press(&mut line, &asked, "7.0", "allow", ME);
    let changed = slack.next("chat.update");
    assert_eq!(
        (&changed["channel"], &changed["ts"]),
        (&json!("D1"), &json!("7.0"))
    );
    assert!(
        changed["text"]
            .as_str()
            .unwrap()
            .ends_with("You allowed it.")
    );
    assert!(first_session(&hub).needs.is_empty());

    // Slack tells of the same press twice, and then wants a new connection.
    press(&mut line, &asked, "7.0", "allow", ME);
    slack.is_quiet();
    line.send(Message::text(
        json!({"type":"disconnect","reason":"refresh_requested"}).to_string(),
    ))
    .unwrap();
    let mut line = slack.lines.recv_timeout(LONG).unwrap();

    // One question has a button for each choice, and several have a form.
    let question = r#"call ask {"name":"n","question":"Now?","recommend":1,"choices":[{"label":"Yes"},{"label":"No"}]}"#;
    session(&hub, &folder, question);
    let asked = slack.next("chat.postMessage");
    press(&mut line, &asked, "8.0", "pick 1", ME);
    let changed = slack.next("chat.update");
    assert!(
        changed["text"] == "You answered." && changed["blocks"][2].to_string().contains(r#""No""#),
        "{changed}"
    );
    // One that Slack turns down is told without what it is.
    session(&hub, &folder, &question.replace("Now?", "unlucky?"));
    slack.next("chat.postMessage");
    let told = slack.next("chat.postMessage");
    assert!(told["blocks"].to_string().contains("in the app"), "{told}");
    session(&hub, &folder, "question");
    let asked = slack.next("chat.postMessage");
    let picked = json!({"question 0":{"choice":{"selected_option":{"value":"1"}}},
        "question 1":{"choice":{"selected_options":[{"value":"0"},{"value":"1"}]}}});
    press_with(&mut line, &asked, "9.0", "send", ME, &picked);
    slack.next("chat.update");
    let told = r#"\"Which color?\"=\"Green\""#;
    assert!(comes_in_a_transcript(&folder.0.join("claude"), told));
    hub.ask(Request::Quit).unwrap();
    hub.wait();
}

#[test]
fn what_is_wrong_is_told_and_a_restart_repeats_nothing() {
    let (folder, slack) = (Folder::new(), stand_in());
    let first = hub(&folder, &slack);
    let heard = updates(&first);
    assert!(give_keys(&first, "xapp-good", "").is_err(), "the wrong one");
    choose(&first, How::Notify);
    until_going(&heard, |g| g.bad && g.text.contains("bot token"));
    give_keys(&first, "xoxb-bad", "").unwrap();
    let outcome = first.ask(Request::TrySlack);
    assert!(outcome.unwrap_err().contains("doesn't accept"));
    slack.next("chat.postMessage");

    give_keys(&first, "xoxb-good", "").unwrap();
    first.ask(Request::TrySlack).unwrap();
    slack.next("chat.postMessage");
    let question = r#"call ask {"name":"n","question":"Now?","recommend":1,"choices":[{"label":"Yes"},{"label":"No"}]}"#;
    session(&first, &folder, question);
    slack.next("chat.postMessage");
    first.ask(Request::Quit).unwrap();
    first.wait();
    drop(first);

    let second = hub(&folder, &slack);
    let heard = updates(&second);
    until_going(&heard, |g| g.bot && !g.app && !g.bad && !g.text.is_empty());
    slack.is_quiet();
    let log = std::fs::read_to_string(folder.0.join("data").join("hub.log")).unwrap();
    assert!(log.contains("Slack:") && !log.contains("xoxb") && !log.contains(ME));
    second.ask(Request::Quit).unwrap();
    second.wait();
}

#[test]
fn what_is_archived_no_longer_waits() {
    let (folder, slack) = (Folder::new(), stand_in());
    let hub = hub(&folder, &slack);
    give_keys(&hub, "xoxb-good", "").unwrap();
    choose(&hub, How::Notify);
    let review = json!({"kind":"IN_REVIEW","summary":"Ready"});
    let start = json!({"name":"x","role":"exploration","brief":format!("call report {review}")});
    session(&hub, &folder, &format!("call start_session {start}"));
    slack.next("chat.postMessage");
    let session = first_session(&hub).id;
    let away = Request::PutAway {
        session: session.clone(),
        away: true,
    };
    hub.ask(away).unwrap();
    // Its sessions take a moment to end.
    let archive = || {
        let session = session.clone();
        hub.ask(Request::Archive { session }).is_ok()
    };
    assert!((0..200).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        archive()
    }));
    let changed = slack.next("chat.update");
    assert!(changed["text"].as_str().unwrap().contains("no longer"));
    slack.is_quiet();
    hub.ask(Request::Quit).unwrap();
    hub.wait();
}

/// Whether Claude has been given this, within a while.
fn comes_in_a_transcript(folder: &std::path::Path, text: &str) -> bool {
    fn is_in(folder: &std::path::Path, text: &str) -> bool {
        let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
        all.map(|e| e.path()).any(|p| match p.is_dir() {
            true => is_in(&p, text),
            false => std::fs::read_to_string(p).is_ok_and(|t| t.contains(text)),
        })
    }
    (0..100).any(|_| {
        std::thread::sleep(Duration::from_millis(50));
        is_in(folder, text)
    })
}
