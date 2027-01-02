//! The hub's own tools, which sessions reach over MCP. Over HTTP each session has a token that says who is calling.
//!
//! This part speaks HTTP and JSON-RPC and knows what the tools look like. What they do is in `hub`, and which sessions
//! come another way is in `reach`.
use crate::store::KINDS;
use hub_core::session::Role;
use serde_json::{Value, json};
use std::io::Read;
use std::sync::Arc;
use tiny_http::{Header, Method, Request, Response, Server};

/// Enough for calls that come at the same time. Each is answered in moments, but for a start that waits
/// for sbx.
const THREADS: usize = 4;
/// No brief or report is near this.
const LARGEST: u64 = 1 << 20;

/// A tool call: its name and arguments.
pub struct Call {
    pub tool: String,
    pub input: Value,
}

/// Answers for the session that has a token.
pub trait Desk: Clone + Send + 'static {
    /// `None` when no session has it.
    fn role_of(&self, token: &str) -> Option<Role>;
    /// What the session is told, also when it is an error.
    fn call(&self, token: &str, call: Call) -> Result<String, String>;
}

pub struct Tools {
    server: Arc<Server>,
    pub port: u16,
}

impl Tools {
    pub fn listen() -> std::io::Result<Self> {
        let server = Server::http("127.0.0.1:0").map_err(std::io::Error::other)?;
        let port = server.server_addr().to_ip().map_or(0, |a| a.port());
        Ok(Tools {
            server: Arc::new(server),
            port,
        })
    }

    pub fn serve(&self, desk: &impl Desk) {
        for _ in 0..THREADS {
            let (server, desk) = (self.server.clone(), desk.clone());
            std::thread::spawn(move || {
                for request in server.incoming_requests() {
                    answer(request, &desk);
                }
            });
        }
    }
}

impl Drop for Tools {
    fn drop(&mut self) {
        (0..THREADS).for_each(|_| self.server.unblock());
    }
}

fn answer(mut request: Request, desk: &impl Desk) {
    let header = |name: &'static str| {
        let found = request.headers().iter().find(|h| h.field.equiv(name));
        found.map(|h| h.value.as_str().to_string())
    };
    // A web page can reach this port too, but not without these giving it away.
    let local =
        header("Host").is_some_and(|h| h.starts_with("127.0.0.1:")) && header("Origin").is_none();
    let token = header("Authorization").unwrap_or_default();
    let token = token
        .strip_prefix("Bearer ")
        .unwrap_or_default()
        .to_string();
    let role = if local { desk.role_of(&token) } else { None };
    let (code, body) = match role {
        None => (403, String::new()),
        Some(_) if *request.method() != Method::Post => (405, String::new()),
        Some(role) => {
            let mut body = vec![];
            let _ = request.as_reader().take(LARGEST).read_to_end(&mut body);
            match serde_json::from_slice::<Value>(&body) {
                Ok(q) => match reply(&q, role, |call| desk.call(&token, call)) {
                    Some(answer) => (200, answer.to_string()),
                    None => (202, String::new()),
                },
                Err(_) => (400, String::new()),
            }
        }
    };
    let json = Header::from_bytes("Content-Type", "application/json").expect("a valid header");
    let response = Response::from_string(body)
        .with_status_code(code)
        .with_header(json);
    let _ = request.respond(response);
}

/// The answer to a JSON-RPC message, however it came. `None` for a notification, which has nothing to be told.
pub fn reply(
    q: &Value,
    role: Role,
    call: impl FnOnce(Call) -> Result<String, String>,
) -> Option<Value> {
    if q["id"].is_null() {
        return None;
    }
    let params = &q["params"];
    let result = match q["method"].as_str().unwrap_or("") {
        "initialize" => {
            json!({"protocolVersion":params["protocolVersion"],"capabilities":{"tools":{}},
            "serverInfo":{"name":"hub","version":env!("CARGO_PKG_VERSION")}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":tools_for(role)}),
        "tools/call" => {
            let outcome = call(Call {
                tool: params["name"].as_str().unwrap_or("").into(),
                input: params["arguments"].clone(),
            });
            let failed = outcome.is_err();
            let text = outcome.unwrap_or_else(|e| e);
            json!({"content":[{"type":"text","text":text}],"isError":failed})
        }
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":q["id"],"error":{"code":-32601,"message":"not supported"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":q["id"],"result":result}))
}

pub fn tools_for(role: Role) -> Value {
    let text = |about: &str| json!({"type":"string","description":about});
    let name = || text("The session's name");
    let quote = || {
        text(
            "Only to pass on what the person wrote to you: the part that concerns this session, copied exactly from \
             one of their messages or answers. The app adds the whole message as the person's own words. The person's \
             approval only gets through this way.",
        )
    };
    let about = || {
        json!({"type":"string","enum":["decision","wish","open"],
            "description":"decision: what was decided. wish: how the person wants things done. open: not settled yet."})
    };
    let steps = tool(
        "steps",
        "Show the person how far your own work has come, as a short list. Each call replaces the whole list, and one \
         without steps removes it. It wakes nobody.",
        &[],
        json!({"steps":{"type":"array","items":{"type":"object","required":["text","state"],"properties":{
            "text":text("What is done in the step, in a few words, such as Run the tests"),
            "state":{"type":"string","enum":["todo","now","done"],
                "description":"now: what you are doing, usually one step"}}}}}),
    );
    if role != Role::Orchestrator {
        return json!([
            tool(
                "report",
                "Tell the orchestrator that started you how the work goes. It wakes the orchestrator.",
                &["hindered"],
                json!({"kind":{"type":"string","enum":KINDS},
                "summary":text("One sentence"),
                "details":text("What was done or found, how it was checked, links, and open questions"),
                "hindered":text("What made the work harder than it should have been, in a sentence or two, such as \
                                 something missing from the brief. Leave it out when nothing did.")})
            ),
            steps
        ]);
    }
    json!([
        tool(
            "start_session",
            "Start a session that works by itself and reports back to you. It knows nothing but its brief.",
            &["folder", "item", "model", "permission_mode", "quote"],
            json!({"name":text("A short name of letters, digits and hyphens, such as 1412-gift-cards"),
                "role":{"type":"string","enum":["delivery","exploration"],
                    "description":"A delivery builds something. An exploration finds something out and changes nothing."},
                "brief":text("Everything it needs to know"),
                "quote":quote(),
                "item":text("The item in your plan that it works on, as repo#id"),
                "folder":text("The full path of the repository to work in, when it isn't your own folder"),
                "model":text("Only when the person has asked for another than usual: opus, sonnet, haiku or a full name"),
                "permission_mode":{"type":"string","enum":["plan","manual","acceptEdits","auto"],
                    "description":"Only to give the session less freedom than the person has chosen for your sessions"}})
        ),
        tool(
            "list_sessions",
            "List your sessions with what they are doing and their last report, and your plan as it stands.",
            &[],
            json!({})
        ),
        tool(
            "read_session",
            "Read the last part of a session's conversation, when its reports aren't enough.",
            &[],
            json!({"name":name()})
        ),
        tool(
            "message_session",
            "Send a message to one of your sessions. It wakes the session if it was idle or stopped.",
            &["text", "quote"],
            json!({"name":name(),"text":text("Your own words. Can be left out with a quote"),"quote":quote()})
        ),
        tool(
            "plan",
            "Show the person your plan: every item, in the order you want them done. Call it again with the whole \
             plan when it changes, and with clear when it is over. Not for progress, which the person sees from the \
             session that works on each item. While waiting_for_go is set, or there are questions, no delivery can start.",
            &["title", "waiting_for_go", "questions", "clear", "items"],
            json!({"title":text("Such as the milestone's name"),
                "items":{"type":"array","items":{"type":"object","required":["repo","id","title","start"],"properties":{
                    "repo":text("The repository's name, such as webshop"),
                    "id":text("The number of the issue or work item, or a short name"),
                    "title":text("What it is"),
                    "kind":text("Bug, story, task and the like"),
                    "start":{"type":"string","enum":["now","later","hold","skip"],
                        "description":"now: at once, or on the person's go. later: after the items in after. hold: waits for a decision. skip: is not done."},
                    "after":{"type":"array","items":{"type":"string"},
                        "description":"The items that have to be finished first, as repo#id"},
                    "proposed":{"type":"boolean","description":"The order in after is your proposal, and not agreed"},
                    "question":{"type":"integer","description":"For hold: which of the questions it waits for, from 1"},
                    "reason":text("Why it is held or skipped, in one line")}}},
                "waiting_for_go":{"type":"boolean","description":"The person has to approve the plan first"},
                "questions":{"type":"array","items":{"type":"string"},
                    "description":"What the person has to answer along with the go"},
                "clear":{"type":"boolean","description":"Remove the plan"}})
        ),
        tool(
            "ask",
            "Put a question to the person where they see everything that needs them. You don't wait for the answer, \
             which arrives as a message from them. Ask again with the same name to change the question, and use \
             withdraw when it no longer matters.",
            &["question", "choices", "recommend", "why", "withdraw"],
            json!({"name":text("A short name for the question, such as shipping"),
                "question":text("What they have to decide, clear without the conversation. Begin with the question in one short \
                     sentence, then what they need to know. Use Markdown, with a list for several things"),
                "choices":{"type":"array","items":{"type":"object","required":["label","leads_to"],"properties":{
                    "label":text("A few words"),"leads_to":text("One sentence on what it leads to")}},
                    "description":"Two to four, each with a label of a few words and one sentence on what it leads to"},
                "recommend":{"type":"integer","description":"The number of the choice that you recommend, from 1"},
                "why":text("Why you recommend it, in one sentence"),
                "withdraw":{"type":"boolean","description":"Take the question away"}})
        ),
        tool(
            "remember",
            "Change your notes, which you keep when the conversation is shortened or started afresh. The person can \
             read and change them too. The answer is the notes as they are now.",
            &["add", "change", "remove"],
            json!({"add":{"type":"array","items":{"type":"object","required":["about","text"],"properties":{
                    "about":about(),"text":text("One thing, in a sentence or two that can be understood alone")}}},
                "change":{"type":"array","items":{"type":"object","required":["n","text"],"properties":{
                    "n":{"type":"integer","description":"The note's number"},"about":about(),
                    "text":text("All of its new text")}}},
                "remove":{"type":"array","items":{"type":"integer"},"description":"The numbers of notes to remove"}})
        ),
        tool(
            "search",
            "Search what you no longer have in front of you: earlier conversations with the person, and this one from \
             before it was shortened. It finds the person's messages, your answers and your sessions' reports. Use it \
             when your notes don't have what you need.",
            &["skip"],
            json!({"words":text("A few words. Only what has all of them is found, so begin with one or two"),
                "skip":{"type":"integer","description":"How many of the newest to leave out, to see older ones"}})
        ),
        steps,
    ])
}

fn tool(name: &str, about: &str, optional: &[&str], properties: Value) -> Value {
    let all = properties.as_object().into_iter().flatten();
    let required: Vec<_> = all
        .map(|(k, _)| k)
        .filter(|k| !optional.contains(&k.as_str()))
        .collect();
    json!({"name":name,"description":about,
        "inputSchema":{"type":"object","properties":properties,"required":required}})
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Write, read_to_string};
    use std::net::TcpStream;

    #[derive(Clone)]
    struct TestDesk;

    impl Desk for TestDesk {
        fn role_of(&self, token: &str) -> Option<Role> {
            (token == "secret").then_some(Role::Delivery)
        }
        fn call(&self, _: &str, call: Call) -> Result<String, String> {
            Err(format!("{} {}", call.tool, call.input))
        }
    }

    fn post(port: u16, headers: &str, body: &str) -> (String, Value) {
        let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let length = body.len();
        write!(
            s,
            "POST /mcp HTTP/1.1\r\nConnection: close\r\nContent-Length: {length}\r\n{headers}\r\n\r\n{body}"
        )
        .unwrap();
        let answer = read_to_string(s).unwrap();
        let (head, body) = answer.split_once("\r\n\r\n").unwrap();
        let code = head.split(' ').nth(1).unwrap().into();
        (code, serde_json::from_str(body).unwrap_or_default())
    }

    #[test]
    fn answers_only_with_a_token_and_from_here() {
        let tools = Tools::listen().unwrap();
        tools.serve(&TestDesk);
        let ping = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        for (headers, code) in [
            ("Host: 127.0.0.1:1\r\nAuthorization: Bearer secret", "200"),
            ("Host: 127.0.0.1:1", "403"),
            ("Host: 127.0.0.1:1\r\nAuthorization: Bearer wrong", "403"),
            ("Host: evil.example\r\nAuthorization: Bearer secret", "403"),
            (
                "Host: 127.0.0.1:1\r\nOrigin: http://evil.example\r\nAuthorization: Bearer secret",
                "403",
            ),
        ] {
            assert_eq!(post(tools.port, headers, ping).0, code, "{headers}");
        }
    }

    #[test]
    fn speaks_mcp() {
        let tools = Tools::listen().unwrap();
        tools.serve(&TestDesk);
        let ask = |body: Value| {
            let headers = "Host: 127.0.0.1:1\r\nAuthorization: Bearer secret";
            post(tools.port, headers, &body.to_string())
        };
        let started =
            ask(json!({"id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}));
        assert_eq!(started.1["result"]["protocolVersion"], "2025-06-18");
        assert_eq!(ask(json!({"method":"notifications/initialized"})).0, "202");
        let list = ask(json!({"id":2,"method":"tools/list"})).1;
        assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 2);
        assert_eq!(list["result"]["tools"][0]["name"], "report");
        let called = ask(
            json!({"id":3,"method":"tools/call","params":{"name":"report","arguments":{"a":1}}}),
        );
        assert_eq!(called.1["result"]["isError"], true);
        assert_eq!(called.1["result"]["content"][0]["text"], "report {\"a\":1}");
        assert_eq!(
            ask(json!({"id":4,"method":"other"})).1["error"]["code"],
            -32601
        );
    }

    #[test]
    fn what_can_be_left_out() {
        let report = &tools_for(Role::Delivery)[0]["inputSchema"];
        assert_eq!(report["required"], json!(["details", "kind", "summary"]));
        assert!(report["properties"]["hindered"].is_object());
        let all = tools_for(Role::Orchestrator);
        let start = &all[0]["inputSchema"];
        assert_eq!(start["required"], json!(["brief", "name", "role"]));
        assert!(start["properties"]["folder"].is_object());
        assert!(start["properties"]["model"].is_object());
        assert_eq!(all[3]["inputSchema"]["required"], json!(["name"]));
    }
}
