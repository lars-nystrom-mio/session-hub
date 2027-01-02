//! Runs the hub's command line against the stand-in, and checks that it gives what the hub has to handle.
mod common;

use common::{Folder, STAND_IN};
use hub::launch::Launch;
use hub_core::claude::transcript_in;
use hub_core::conversation::{Item, Kind, items_of};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;
use uuid::Uuid;

struct Session {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<Value>,
}

impl Session {
    fn start(folder: &Folder, session: Uuid, resume: bool) -> Self {
        Self::start_as(folder, session, resume, "You are a test.")
    }

    fn start_as(folder: &Folder, session: Uuid, resume: bool, role: &str) -> Self {
        std::fs::write(folder.0.join("role.txt"), role).unwrap();
        std::fs::write(folder.0.join("mcp.json"), "{}").unwrap();
        let mut c = Launch {
            claude: Path::new(STAND_IN),
            session,
            resume,
            name: "test",
            folder: &folder.0,
            more_folders: &[],
            model: "sonnet",
            permission_mode: "manual",
            role_file: &folder.0.join("role.txt"),
            mcp_file: &folder.0.join("mcp.json"),
        }
        .command();
        c.env("CLAUDE_CONFIG_DIR", folder.0.join("claude"));
        let mut child = c.spawn().unwrap();
        let out = BufReader::new(child.stdout.take().unwrap());
        let (tx, lines) = channel();
        std::thread::spawn(move || {
            for l in out.lines().map_while(Result::ok) {
                let _ = tx.send(serde_json::from_str(&l).unwrap());
            }
        });
        Session {
            stdin: child.stdin.take(),
            child,
            lines,
        }
    }

    fn write(&mut self, v: Value) {
        writeln!(self.stdin.as_mut().unwrap(), "{v}").unwrap();
    }

    fn send(&mut self, text: &str) {
        self.write(json!({"type":"user","message":{"role":"user","content":text}}));
    }

    fn answer(&mut self, request: &Value, response: Value) {
        self.write(json!({"type":"control_response","response":
            {"subtype":"success","request_id":request["request_id"],"response":response}}));
    }

    /// Everything up to and including the first line of this type.
    fn until(&self, kind: &str) -> Vec<Value> {
        let mut got = vec![];
        loop {
            let v = self.lines.recv_timeout(Duration::from_secs(20));
            got.push(v.unwrap_or_else(|e| panic!("no {kind}: {e}, after {got:#?}")));
            if got.last().unwrap()["type"] == kind {
                return got;
            }
        }
    }

    /// The exit code and what was written to stderr.
    fn end(mut self) -> (Option<i32>, String) {
        drop(self.stdin.take());
        let mut err = String::new();
        let from = self.child.stderr.as_mut().unwrap();
        from.read_to_string(&mut err).unwrap();
        (self.child.wait().unwrap().code(), err)
    }
}

fn items(lines: &[Value]) -> Vec<Item> {
    lines.iter().flat_map(items_of).collect()
}

fn last_text(lines: &[Value]) -> String {
    items(lines).pop().unwrap().text
}

#[test]
fn text_comes_in_pieces_and_then_whole() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    s.send("hello åäö");
    let got = s.until("result");
    assert_eq!(got[0]["subtype"], "init");
    assert_eq!(got[0]["apiKeySource"], "none");
    let pieces = got
        .iter()
        .filter_map(|v| v["event"]["delta"]["text"].as_str());
    assert_eq!(pieces.collect::<String>(), "You said: hello åäö");
    assert_eq!(
        items(&got),
        [Item::new(Kind::Assistant, "", "You said: hello åäö")]
    );
    assert_eq!(s.end(), (Some(0), String::new()));
}

#[test]
fn a_conversation_keeps_its_instructions_until_a_compact() {
    let folder = Folder::new();
    let id = Uuid::new_v4();
    let mut s = Session::start(&folder, id, false);
    s.send("instructions");
    assert_eq!(last_text(&s.until("result")), "You are a test.");
    s.end();
    let mut s = Session::start_as(&folder, id, true, "You are another.");
    s.send("instructions");
    assert_eq!(last_text(&s.until("result")), "You are a test.");
    s.send("/compact");
    s.until("result");
    s.end();
    // It is the next request that counts, and not the compact.
    for role in ["You are a third.", "You are a fourth."] {
        let mut s = Session::start_as(&folder, id, true, role);
        s.send("instructions");
        assert_eq!(last_text(&s.until("result")), "You are a third.");
        s.end();
    }
}

#[test]
fn messages_that_wait_become_one() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    s.send("slow");
    for text in ["one ", "two", "/src/a is a path", "three"] {
        s.send(text);
    }
    s.until("result");
    for text in ["one \ntwo", "/src/a is a path", "three"] {
        assert_eq!(last_text(&s.until("result")), format!("You said: {text}"));
    }
}

#[test]
fn a_message_with_an_id_can_be_followed() {
    let folder = Folder::new();
    let session = Uuid::new_v4();
    let say = |s: &mut Session, text: &str, id: &str| {
        s.write(json!({"type":"user","uuid":id,"message":{"role":"user","content":text}}));
    };
    let mut s = Session::start(&folder, session, false);
    for (text, id) in [("slow", "a"), ("one", "b"), ("two", "c")] {
        say(&mut s, text, id);
    }
    for (ids, others) in [
        (json!(["a"]), json!(null)),
        (json!(["b", "c"]), json!(["b"])),
    ] {
        let end = s.until("result").pop().unwrap();
        assert_eq!(end["user_message_uuids"], ids);
        assert_eq!(end["queued_turn_count"], 0);
        let last = &ids.as_array().unwrap().last().unwrap();
        let file = transcript_in(&folder.0.join("claude/projects"), &session.to_string()).unwrap();
        let lines = std::fs::read_to_string(file).unwrap();
        let mut lines = lines
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap());
        let line = lines.find(|l| l["uuid"] == **last).unwrap();
        assert_eq!(line["mergedSendUuids"], others);
    }
    s.end();
    // Only a line's own id keeps it from being given twice.
    let mut s = Session::start(&folder, session, true);
    say(&mut s, "two", "c");
    let end = s.until("command_lifecycle").pop().unwrap();
    assert_eq!(
        (&end["state"], &end["command_uuid"]),
        (&json!("completed"), &json!("c"))
    );
    say(&mut s, "one", "b");
    assert_eq!(last_text(&s.until("result")), "You said: one");
}

#[test]
fn tool_call_with_its_result() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    s.send("tool");
    let got = items(&s.until("result"));
    let kinds: Vec<Kind> = got.iter().map(|i| i.kind).collect();
    assert_eq!(
        kinds,
        [Kind::Assistant, Kind::Tool, Kind::Result, Kind::Assistant]
    );
    assert_eq!(got[1].tool_id, got[2].tool_id);
}

#[test]
fn permission_allowed_and_refused() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    for (response, said) in [
        (
            json!({"behavior":"allow","updatedInput":{}}),
            "The file is there.",
        ),
        (
            json!({"behavior":"deny","message":"No."}),
            "Then I'll leave it.",
        ),
    ] {
        s.send("permission");
        let request = s.until("control_request").pop().unwrap();
        assert_eq!(request["request"]["subtype"], "can_use_tool");
        assert_eq!(request["request"]["tool_name"], "Bash");
        s.answer(&request, response);
        assert_eq!(last_text(&s.until("result")), said);
    }
}

#[test]
fn question_gets_its_answers() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    s.send("question");
    let request = s.until("control_request").pop().unwrap();
    let mut input = request["request"]["input"].clone();
    input["answers"] = json!({"Which color?":"Green"});
    s.answer(&request, json!({"behavior":"allow","updatedInput":input}));
    assert!(last_text(&s.until("result")).contains("\"Which color?\"=\"Green\""));
}

#[test]
fn failed_turn_leaves_the_session_usable() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    s.send("fail");
    let end = s.until("result").pop().unwrap();
    // Claude Code calls it a success, so `is_error` is what counts.
    assert_eq!(
        (&end["subtype"], &end["is_error"]),
        (&json!("success"), &json!(true))
    );
    s.send("hello");
    assert_eq!(s.until("result").pop().unwrap()["is_error"], false);
}

#[test]
fn interrupt_cuts_text_and_withdraws_a_request() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    let interrupt =
        json!({"type":"control_request","request_id":"i","request":{"subtype":"interrupt"}});
    s.send("slow");
    s.until("stream_event");
    s.write(interrupt.clone());
    let end = s.until("result").pop().unwrap();
    assert_eq!(end["terminal_reason"], "aborted_streaming");

    s.send("permission");
    let request = s.until("control_request").pop().unwrap();
    s.write(interrupt);
    let withdrawn = s.until("control_cancel_request").pop().unwrap();
    assert_eq!(withdrawn["request_id"], request["request_id"]);
    assert_eq!(s.until("result").pop().unwrap()["is_error"], true);
}

#[test]
fn a_death_shows_in_the_exit_code_and_stderr() {
    let folder = Folder::new();
    let mut s = Session::start(&folder, Uuid::new_v4(), false);
    s.send("die");
    s.until("stream_event");
    let (code, err) = s.end();
    assert_eq!(code, Some(3));
    assert!(err.contains("told to die"), "{err}");
}

#[test]
fn a_conversation_goes_on_only_where_there_is_one() {
    let folder = Folder::new();
    let id = Uuid::new_v4();
    let (code, err) = Session::start(&folder, id, true).end();
    assert_eq!(code, Some(1));
    assert!(err.contains("No conversation found"), "{err}");

    let mut s = Session::start(&folder, id, false);
    s.send("hello");
    s.until("result");
    s.end();
    let (code, err) = Session::start(&folder, id, false).end();
    assert_eq!(code, Some(1));
    assert!(err.contains("already in use"), "{err}");

    let mut s = Session::start(&folder, id, true);
    s.send("count");
    assert_eq!(last_text(&s.until("result")), "You have sent 2 messages.");
}
