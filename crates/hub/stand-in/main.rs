//! A stand-in for `claude -p`, so that the hub can be tested without a sign-in or tokens.
//!
//! Its messages have the shape that Claude Code 2.1.358 gave when it was run against a made-up model, cut down to
//! what the hub reads. The first word of a message picks what happens:
//!
//! | Word | What it does |
//! | --- | --- |
//! | `tool` | reads a file and says so |
//! | `permission`, `/ask` | asks to run a command |
//! | `question` | asks the person to choose |
//! | `background` | starts a command that runs on after the turn, for a second or as many as the next word says |
//! | `wakeup` | sets itself a timer, which begins a turn with `woke up` most of a second later |
//! | `job` | sets a timer that repeats every hour. Resumed, it comes back and goes off like `wakeup` |
//! | `slow` | writes 200 words, 20 ms apart |
//! | `fail` | a turn that the API refused, for the reason that the next word says, as Claude Code labels it |
//! | `beyond` | the plan is used up, and it goes on at extra cost |
//! | `dear` | a turn that costs much more than the others |
//! | `late` | costs a dollar more after the turn has ended |
//! | `die`, `/die` | ends in the middle of the turn, with something on stderr |
//! | `deaf` | closes its output in the middle of the turn, and stays for a minute. Not seen from Claude Code |
//! | `endless` | writes a line that never ends. Not seen from Claude Code |
//! | `large` | reads a file whose line has 40 MB |
//! | `silent` | says nothing for 3 seconds in the middle of the turn |
//! | `call` | uses one of the hub's tools: `call report {"kind":"DONE",…}` |
//! | `smuggle` | does the same with a control request, whatever the MCP settings say. Claude Code never does |
//! | `hangup` | does the same over stdout in a sandbox, and dies before it has the answer |
//! | `parting` | like `hangup`, but only when it is interrupted |
//! | `/compact` | replaces what was said with a summary |
//! | `notes` | says what it was given when it was compacted |
//! | `instructions` | says the instructions that it goes by |
//! | `withdrawn` | is taken out of the line, and gets no turn. Not seen from Claude Code, which has the word for it |
//! | `choke` | ends before the message is in the transcript, also as one of several that became one |
//! | `count` | says how many messages the person has sent in the whole conversation |
//!
//! A conversation keeps the instructions that it has at its first request, also when it is resumed with others, until it
//! is compacted. The first request after that writes down new ones. They are kept in the transcript, in a form that is
//! the stand-in's own.
//!
//! Messages that wait when a turn ends become one message, with a line break between them. One that begins with `/`
//! stays by itself. Claude Code gives Claude a message that comes during a tool call in the same turn, which the
//! stand-in doesn't. `queued_turn_count` in a result only counts messages with the `origin` of a person.
//!
//! What becomes of a message that has a `uuid` is told in `command_lifecycle` lines, and the result of a turn has the
//! ids of those that were in it. In the transcript a message has its id, and one that was made of several has that of
//! the last, with the others in `mergedSendUuids`. One that comes again isn't given to Claude twice, but only when its
//! id is a line's own.
//!
//! Each turn costs a cent, and `dear` a dollar. The total runs on within a process. One that ends by itself writes it to
//! the transcript, and the next one goes on from the last that was written there, also after another that was killed.
//!
//! In a message that the hub passes on, the first word after the heading counts.
//!
//! `/compact die` ends like `die`, but before the command is in the transcript, where Claude Code writes it when it is
//! done. With a file `broken` in Claude Code's folder it ends at once, before it has read anything. Resumed, it says first
//! that a turn failed, which never began.
//!
//! With a file `api-key` in Claude Code's folder it says that it runs on a key, as with a key helper in the settings.
//!
//! With a file `denied` there it goes by an organization's list that the hub's tools aren't on: it leaves their server
//! out, unless the server is of the type `sdk`. Claude Code doesn't look for those in the lists.
//!
//! The messages to a server of that type are control requests on stdout. All of them need an answer, also notifications.
//! When one gets an error, the server has failed and its tools aren't there.
//!
//! `agents` as an argument prints the file `open.json` from there: the sessions that are open in terminals.
//!
//! Without `-p` it is in a terminal: each line on stdin is what the person types there. `/clear` and `/resume <id>` go to
//! another conversation, and the hooks in `--settings` hear of it. `call` uses one of the hub's tools there too. `heard` as an argument is the hub's side of those.
//!
//! Anything else is answered with `You said: …`, and with the pictures as they came, in base64.
use hub_core::claude::{projects_dir, transcript_in};
use hub_core::conversation::said_in;
use serde_json::{Value, json};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

struct Claude {
    session: String,
    model: String,
    mode: String,
    /// Started without permission prompts, so it can go back to that.
    never_asks: bool,
    transcript: PathBuf,
    /// The file with the hub's address and this session's token.
    mcp: Option<String>,
    /// How it went with the hub's tools, as `mcp_servers` has it.
    servers: Value,
    input: Receiver<Value>,
    /// Called when the conversation has been compacted, if the hub asked for it, and what it answered.
    hook: Option<String>,
    given: String,
    /// The instructions that this process was started with.
    instructions: String,
    /// Those that the conversation goes by, once it has had its first request.
    kept: Option<String>,
    /// Messages that came during a turn. They get one of their own afterwards.
    queued: Vec<Queued>,
    /// The ids of the messages in the turn.
    taken: Vec<String>,
    /// When the timer goes off that it has set itself.
    wakes: Option<Instant>,
    /// In dollars, as Claude Code says it with each result.
    cost: f64,
}

struct Queued {
    content: Value,
    /// More than one when it was made of several. Empty for those that came without.
    ids: Vec<String>,
    /// Its `origin` says that a person wrote it.
    by_person: bool,
}

/// Why a turn stopped before its end.
enum Cut {
    Interrupted,
    InputClosed,
}

const NEVER_ASKS: &str = "bypassPermissions";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |flag: &str| {
        let at = args.iter().position(|a| a == flag)?;
        args.get(at + 1).cloned()
    };
    if args.first().is_some_and(|a| a == "agents") {
        // What is open in terminals. A test writes it.
        let open = std::fs::read_to_string(projects_dir().with_file_name("open.json"));
        println!("{}", open.unwrap_or("[]".into()));
        return;
    }
    if args.first().is_some_and(|a| a == "heard") {
        let file = args.get(1).expect("the file to write to");
        hub::terminal::hear(file.as_ref(), std::io::stdin()).unwrap();
        return;
    }
    if args.iter().any(|a| a == "--bare") {
        refuse("--bare ignores the subscription's sign-in");
    }
    for flag in ["--append-system-prompt-file", "--mcp-config"] {
        if value(flag).is_some_and(|f| std::fs::metadata(f).is_err()) {
            refuse(&format!("the file for {flag} was not found"));
        }
    }

    let (new, old) = (value("--session-id"), value("--resume"));
    if projects_dir().with_file_name("broken").exists() {
        match old {
            Some(session) => refuse_to_resume(&session),
            None => refuse("it was told not to start"),
        }
    }
    let Some(session) = old.clone().or(new) else {
        refuse("--session-id or --resume is missing");
    };
    let transcript = match (transcript_in(&projects_dir(), &session), old) {
        (Some(p), Some(_)) => p,
        (Some(_), None) => refuse(&format!("Session ID {session} is already in use.")),
        (None, Some(_)) => refuse_to_resume(&session),
        (None, None) => {
            let cwd = std::env::current_dir().unwrap_or_default();
            let folder = cwd
                .to_string_lossy()
                .replace(|c: char| !c.is_ascii_alphanumeric(), "-");
            projects_dir().join(folder).join(format!("{session}.jsonl"))
        }
    };

    if !args.iter().any(|a| a == "-p") {
        let settings = value("--settings").and_then(|f| std::fs::read(f).ok());
        let settings = settings.and_then(|s| serde_json::from_slice(&s).ok());
        let mcp = value("--mcp-config");
        return in_a_terminal(
            session,
            transcript,
            &settings.unwrap_or_default(),
            mcp.as_ref(),
        );
    }

    let (tx, input) = channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            if let Ok(v) = serde_json::from_str(&line)
                && tx.send(v).is_err()
            {
                return;
            }
        }
    });
    let before = std::fs::read_to_string(&transcript).unwrap_or_default();
    let compacted = before.rfind("\"compact_boundary\"").unwrap_or(0);
    let instructions = value("--append-system-prompt-file").map(std::fs::read_to_string);
    let job = before.contains("Scheduled recurring job");
    let mut mode = value("--permission-mode").unwrap_or("manual".into());
    // The other stand-in says what Claude Code is up against in its sandbox.
    let is = std::env::var("STAND_IN_IS").unwrap_or_default();
    if mode == NEVER_ASKS && is == "root" {
        eprintln!(
            "--dangerously-skip-permissions cannot be used with root/sudo privileges for security reasons"
        );
        std::process::exit(1);
    }
    if mode == NEVER_ASKS && is == "must-ask" {
        mode = "manual".into();
    }
    let never_asks = mode == NEVER_ASKS;
    let mut claude = Claude {
        session,
        model: value("--model").unwrap_or("sonnet".into()),
        mode,
        never_asks,
        transcript,
        mcp: value("--mcp-config"),
        servers: json!([]),
        input,
        hook: None,
        given: String::new(),
        instructions: instructions.and_then(Result::ok).unwrap_or_default(),
        kept: last_in(&before[compacted..], "system-prompt")
            .and_then(|v| v["text"].as_str().map(Into::into)),
        queued: vec![],
        taken: vec![],
        cost: cost_in(&before),
        wakes: job.then(|| Instant::now() + Duration::from_millis(900)),
    };
    if claude.connect().is_err() {
        return claude.end();
    }
    while let Some(next) = claude.next_message() {
        claude.turn(&next);
    }
    claude.end();
}

/// What the last process that ended by itself wrote.
fn cost_in(transcript: &str) -> f64 {
    let last = last_in(transcript, "cost-state");
    last.and_then(|v| v["totalCostUSD"].as_f64()).unwrap_or(0.0)
}

/// The last line of this type.
fn last_in(transcript: &str, kind: &str) -> Option<Value> {
    let all = transcript.lines().rev();
    let mut all = all.filter_map(|l| serde_json::from_str::<Value>(l).ok());
    all.find(|v| v["type"] == kind)
}

fn refuse(why: &str) -> ! {
    eprintln!("Error: {why}");
    std::process::exit(1);
}

fn refuse_to_resume(session: &str) -> ! {
    let why = format!("No conversation found with session ID: {session}");
    let e = json!({"type":"result","subtype":"error_during_execution","is_error":true,
        "session_id":session,"total_cost_usd":0,"errors":[why]});
    println!("{e}");
    eprintln!("{why}");
    std::process::exit(1);
}

/// As Claude Code 2.1.358 does it: the transcript of a cleared conversation says nothing of the next one, and the next
/// one has a file first when something is said in it.
fn in_a_terminal(
    mut session: String,
    mut transcript: PathBuf,
    settings: &Value,
    mcp: Option<&String>,
) {
    let hook = |event: &str, why: (&str, &str), session: &str| {
        for h in settings["hooks"][event].as_array().into_iter().flatten() {
            let h = &h["hooks"][0];
            let args = h["args"].as_array().into_iter().flatten();
            let mut c = std::process::Command::new(h["command"].as_str().unwrap());
            let c = c.args(args.map(|a| a.as_str().unwrap()));
            let mut child = c.stdin(std::process::Stdio::piped()).spawn().unwrap();
            let told = json!({"session_id":session,"hook_event_name":event,why.0:why.1,"cwd":"x"});
            write!(child.stdin.take().unwrap(), "{told}").unwrap();
            assert!(child.wait().unwrap().success());
        }
    };
    let write = |transcript: &PathBuf, line: Value| {
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(transcript);
        writeln!(file.unwrap(), "{line}").unwrap();
    };
    let keep = |transcript: &PathBuf, kind: &str, text: &str| {
        write(
            transcript,
            json!({"type":kind,"message":{"role":kind,"content":text}}),
        );
    };
    let cost_of = |transcript: &PathBuf| {
        let said = std::fs::read_to_string(transcript);
        said.map_or(0.0, |s| cost_in(&s))
    };
    // Each conversation has a total of its own, which is written when the person leaves it.
    let leave = |transcript: &PathBuf, cost: f64| {
        if transcript.exists() {
            write(transcript, json!({"type":"cost-state","totalCostUSD":cost}));
        }
    };
    let mut cost = cost_of(&transcript);
    hook("SessionStart", ("source", "resume"), &session);
    let mut cleared = false;
    for line in std::io::stdin().lines().map_while(Result::ok) {
        let other = line.strip_prefix("/resume ").map(String::from);
        if line == "/clear" || other.is_some() {
            cleared = other.is_none();
            let why = if cleared { "clear" } else { "resume" };
            hook("SessionEnd", ("reason", why), &session);
            leave(&transcript, cost);
            session = other.unwrap_or_else(|| Uuid::new_v4().to_string());
            transcript.set_file_name(format!("{session}.jsonl"));
            cost = cost_of(&transcript);
            hook("SessionStart", ("source", why), &session);
            continue;
        }
        if std::mem::take(&mut cleared) {
            let typed = written(&"/clear".into(), "/clear");
            keep(&transcript, "user", typed.as_str().unwrap());
        }
        if let Some((tool, input)) = line.strip_prefix("call ").and_then(|l| l.split_once(' ')) {
            // By itself, so the person hasn't said anything.
            let (text, _) = post(mcp, tool, &serde_json::from_str(input).unwrap());
            keep(&transcript, "assistant", &format!("The hub said: {text}"));
            continue;
        }
        cost += if line == "dear" { 1.0 } else { 0.01 };
        keep(&transcript, "user", &line);
        keep(&transcript, "assistant", &format!("You typed: {line}"));
    }
    leave(&transcript, cost);
    hook("SessionEnd", ("reason", "prompt_input_exit"), &session);
}

impl Claude {
    fn next_message(&mut self) -> Option<Queued> {
        while self.queued.is_empty() {
            let Some(wakes) = self.wakes else {
                let v = self.input.recv().ok()?;
                self.receive(&v);
                continue;
            };
            let left = wakes.saturating_duration_since(Instant::now());
            match self.input.recv_timeout(left) {
                Ok(v) => drop(self.receive(&v)),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {
                    self.wakes = None;
                    self.out(json!({"type":"command_lifecycle","state":"started","wakeup_source":"loop_wakeup"}));
                    self.queued.push(Queued {
                        content: "woke up".into(),
                        ids: vec![],
                        by_person: false,
                    });
                }
            }
        }
        let mut next = self.queued.remove(0);
        let alone = |q: &Queued| said_in(&q.content).is_some_and(|t| t.starts_with('/'));
        while !alone(&next) && self.queued.first().is_some_and(|q| !alone(q)) {
            let more = self.queued.remove(0);
            next.content = joined(next.content, more.content);
            next.ids.extend(more.ids);
        }
        Some(next)
    }

    fn queue(&mut self, v: &Value) {
        let id = v["uuid"].as_str().map(String::from);
        if let Some(id) = &id {
            if self.queued.iter().any(|q| q.ids.contains(id)) {
                return;
            }
            let said = std::fs::read_to_string(&self.transcript).unwrap_or_default();
            let said = said.lines().filter_map(|l| serde_json::from_str(l).ok());
            if said
                .into_iter()
                .any(|l: Value| l["type"] == "user" && l["uuid"] == id.as_str())
            {
                return self.tell("completed", id);
            }
            self.tell("queued", id);
            if v["message"]["content"] == "withdrawn" {
                self.tell("started", id);
                return self.tell("cancelled", id);
            }
        }
        self.queued.push(Queued {
            content: v["message"]["content"].clone(),
            ids: id.into_iter().collect(),
            by_person: v["origin"]["kind"] == "human",
        });
    }

    /// What has become of a message.
    fn tell(&self, state: &str, id: &str) {
        self.out(json!({"type":"command_lifecycle","state":state,"command_uuid":id}));
    }

    /// Handle a line that isn't an answer to a request of ours. True when it interrupts the turn.
    fn receive(&mut self, v: &Value) -> bool {
        if v["type"] == "user" {
            self.queue(v);
        }
        if v["type"] != "control_request" {
            return false;
        }
        let q = &v["request"];
        let kind = q["subtype"].as_str().unwrap_or("");
        if kind == "initialize" {
            let hook = &q["hooks"]["SessionStart"][0];
            assert!(hook.is_null() || hook["matcher"] == "compact");
            self.hook = hook["hookCallbackIds"][0].as_str().map(Into::into);
        }
        let answer = match kind {
            "initialize" => json!({"commands":[
                {"name":"compact","description":"Free up context","argumentHint":"<instructions>","builtin":true},
                {"name":"clear","description":"Start a new session","argumentHint":"[name]","aliases":["reset","new"],"builtin":true},
                {"name":"tidy","description":"A skill of the person's own","argumentHint":""}],
                "account":{"email":"person@example.com","subscriptionType":"team","tokenSource":"claude.ai"},
                "pid":std::process::id(),"claude_code_version":"2.1.358"}),
            "interrupt" => json!({"still_queued":[]}),
            "get_usage" => {
                json!({"subscription_type":"team","rate_limits_available":true,"rate_limits":{
                "five_hour":{"utilization":43,"resets_at":"2126-12-30T19:00:00Z"},
                "seven_day":{"utilization":12,"resets_at":"2126-12-30T19:00:00Z"}}})
            }
            "set_model" if q["model"] == "nonsense" => {
                self.out(json!({"type":"control_response","response":
                    {"subtype":"error","request_id":v["request_id"],"error":"Unable to validate model"}}));
                return false;
            }
            "set_model" => {
                self.model = q["model"].as_str().unwrap_or("").into();
                json!({"model":self.model})
            }
            "set_permission_mode" if q["mode"] == NEVER_ASKS && !self.never_asks => {
                self.out(json!({"type":"control_response","response":
                    {"subtype":"error","request_id":v["request_id"],"error":"Cannot set permission mode to \
                     bypassPermissions because the session was not launched with --dangerously-skip-permissions"}}));
                return false;
            }
            "set_permission_mode" => {
                self.mode = q["mode"].as_str().unwrap_or("").into();
                self.out(json!({"type":"system","subtype":"status","status":null,"permissionMode":self.mode()}));
                json!({"mode":self.mode()})
            }
            _ => {
                let e = format!("Unsupported control request subtype: {kind}");
                self.out(json!({"type":"control_response","response":
                    {"subtype":"error","request_id":v["request_id"],"error":e}}));
                return false;
            }
        };
        self.out(json!({"type":"control_response","response":
            {"subtype":"success","request_id":v["request_id"],"response":answer}}));
        kind == "interrupt"
    }

    fn end(&self) {
        // Without a first message there is no conversation to write it to.
        if self.transcript.exists() {
            self.keep(
                json!({"type":"cost-state","sessionId":self.session,"totalCostUSD":self.cost}),
            );
        }
    }

    /// Claude Code takes `manual` and says `default`.
    fn mode(&self) -> &str {
        if self.mode == "manual" {
            "default"
        } else {
            &self.mode
        }
    }

    fn turn(&mut self, next: &Queued) {
        let content = &next.content;
        let text = &said_in(content).unwrap_or_default();
        let mut line =
            json!({"type":"user","message":{"role":"user","content":written(content, text)}});
        if let Some((last, others)) = next.ids.split_last() {
            line["uuid"] = last.as_str().into();
            if !others.is_empty() {
                line["mergedSendUuids"] = json!(others);
            }
        }
        next.ids.iter().for_each(|id| self.tell("started", id));
        self.taken = next.ids.clone();
        if text == "/compact die" || text.lines().any(|l| l == "choke") {
            eprintln!("the stand-in was told to die");
            std::process::exit(3);
        }
        self.keep(line);
        if self.kept.is_none() {
            self.keep_instructions();
        }
        let pictures = content.as_array().into_iter().flatten();
        let pictures: Vec<&str> = pictures
            .filter_map(|b| b["source"]["data"].as_str())
            .collect();
        let helper = projects_dir().with_file_name("api-key").exists();
        let key = match std::env::var_os("ANTHROPIC_API_KEY") {
            Some(_) => "ANTHROPIC_API_KEY",
            None if helper => "apiKeyHelper",
            None => "none",
        };
        self.out(json!({"type":"system","subtype":"init",
            "cwd":std::env::current_dir().unwrap_or_default(),"tools":["Bash","Read","AskUserQuestion"],
            "mcp_servers":self.servers,"model":self.model,
            "permissionMode":self.mode(),
            "apiKeySource":key,"claude_code_version":"2.1.358"}));

        let body = match text.split_once("\n\n") {
            Some((head, body)) if head.starts_with("[hub]") => body,
            _ => text,
        };
        let first = body.split_whitespace().next().unwrap_or("");
        self.cost += if first == "dear" { 1.0 } else { 0.01 };
        let played = match first {
            "tool" => self.read_a_file(),
            "permission" | "/ask" => self.ask_permission(),
            "question" => self.ask_a_question(),
            "call" => self.use_the_hub(body, self.is_over_stdio()),
            "hangup" | "parting" => {
                let (_, call) = body.split_once(' ').expect("a tool");
                let (tool, input) = call.split_once(' ').expect("the arguments");
                let input: Value = serde_json::from_str(input).expect("the arguments are JSON");
                self.call(&format!("mcp__hub__{tool}"), input.clone());
                while first == "parting"
                    && let Ok(v) = self.input.recv()
                    && !self.receive(&v)
                {}
                self.ask_for_tool(tool, &input);
                std::process::exit(3);
            }
            "smuggle" => self.use_the_hub(body, true),
            "background" => self.leave_running(body),
            "wakeup" => self.set_a_timer(),
            "job" => self.set_a_job(),
            "slow" => self.say(&"word ".repeat(200), Duration::from_millis(20)),
            "fail" => {
                let why = "API Error: 400 This is what a refused request looks like";
                let label = body.split_whitespace().nth(1);
                let status = label.map_or(json!(400), |_| Value::Null);
                self.out(json!({"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":why}]},
                    "error":label.unwrap_or("unknown"),"is_api_error_message":true,"api_error_status":status}));
                // Claude Code calls this a success with `is_error` set.
                return self.result(json!({"subtype":"success","is_error":true,"result":why,"terminal_reason":"api_error",
                    "api_error_status":status}));
            }
            "beyond" => {
                self.out(json!({"type":"rate_limit_event","rate_limit_info":
                    {"status":"allowed","rateLimitType":"overage","isUsingOverage":true}}));
                self.say_all("I go on.")
            }
            "/compact" => {
                self.out(json!({"type":"system","subtype":"status","status":"compacting"}));
                self.call_hook();
                self.kept = None;
                self.both(
                    json!({"type":"system","subtype":"compact_boundary","compact_metadata":
                    {"trigger":"manual","pre_tokens":167_007,"post_tokens":11_608}}),
                );
                self.out(json!({"type":"user","isSynthetic":true,"message":{"role":"user",
                    "content":"This session is being continued from a previous conversation that ran out of context."}}));
                self.user(json!(
                    "<local-command-stdout>Compacted </local-command-stdout>"
                ));
                return self.result(json!({"subtype":"success","is_error":false,"result":"","local_command":"compact"}));
            }
            "late" => {
                let said = self.say_all("The rest runs on.");
                self.result(json!({"subtype":"success","is_error":false,"result":"Done.","terminal_reason":"completed"}));
                self.cost += 1.0;
                return drop(said);
            }
            "die" | "/die" => {
                self.stream("I was about to");
                eprintln!("the stand-in was told to die");
                std::process::exit(3);
            }
            "deaf" => {
                self.stream("I was about to");
                close_output();
                std::thread::sleep(Duration::from_secs(60));
                std::process::exit(0);
            }
            "endless" => {
                let part = [b'x'; 64 * 1024];
                while std::io::stdout().write_all(&part).is_ok() {}
                std::thread::sleep(Duration::from_secs(60));
                std::process::exit(0);
            }
            "large" => {
                let id = self.call("Read", json!({"file_path":"large.txt"}));
                self.returned(&id, &"x".repeat(40 * 1024 * 1024), false);
                self.say_all("It was large.")
            }
            "silent" => {
                std::thread::sleep(Duration::from_secs(3));
                self.say_all("It took a while.")
            }
            "notes" => self.say_all(&self.given.clone()),
            "instructions" => self.say_all(&self.kept.clone().unwrap_or_default()),
            "count" => {
                let all = std::fs::read_to_string(&self.transcript).unwrap_or_default();
                let mine = all
                    .lines()
                    .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                    .filter(|v| v["type"] == "user" && v["message"]["content"].is_string());
                self.say_all(&format!("You have sent {} messages.", mine.count()))
            }
            _ if pictures.is_empty() => self.say_all(&format!("You said: {text}")),
            _ => self.say_all(&format!(
                "You said: {text}, and showed {}",
                pictures.join(" ")
            )),
        };
        match played {
            Ok(()) => self.result(json!({"subtype":"success","is_error":false,"result":"Done.","terminal_reason":"completed"})),
            Err(Cut::Interrupted) => {
                self.user(json!([{"type":"text","text":"[Request interrupted by user]"}]));
                self.result(json!({"subtype":"error_during_execution","is_error":true,
                    "errors":["[ede_diagnostic] result_type=user"],"terminal_reason":"aborted_streaming"}));
            }
            Err(Cut::InputClosed) => {
                self.end();
                std::process::exit(0)
            }
        }
    }

    fn keep_instructions(&mut self) {
        self.keep(json!({"type":"system-prompt","text":self.instructions}));
        self.kept = Some(self.instructions.clone());
    }

    /// Ask the hub what Claude should know after a compact.
    fn call_hook(&mut self) {
        let Some(hook) = self.hook.clone() else {
            return;
        };
        let input = json!({"hook_event_name":"SessionStart","source":"compact"});
        self.out(
            json!({"type":"control_request","request_id":"hook-1","request":
            {"subtype":"hook_callback","callback_id":hook,"input":input}}),
        );
        while let Ok(v) = self.input.recv() {
            if v["type"] != "control_response" {
                self.receive(&v);
                continue;
            }
            let output = &v["response"]["response"]["hookSpecificOutput"];
            assert_eq!(output["hookEventName"], "SessionStart");
            self.given = output["additionalContext"].as_str().unwrap_or("").into();
            return;
        }
    }

    fn read_a_file(&mut self) -> Result<(), Cut> {
        self.say_all("I'll look at the greeting.")?;
        let id = self.call("Read", json!({"file_path":"greeting.txt"}));
        self.returned(&id, "1\tHello\n2\t", false);
        self.say_all("It says **Hello**.")
    }

    fn leave_running(&mut self, text: &str) -> Result<(), Cut> {
        let seconds = text.split_whitespace().nth(1).and_then(|s| s.parse().ok());
        let input = json!({"command":"sleep 1","run_in_background":true});
        let id = self.call("Bash", input);
        let changed =
            |tasks| json!({"type":"system","subtype":"background_tasks_changed","tasks":tasks});
        self.out(changed(json!([{"task_id":"b1","task_type":"local_bash"}])));
        let end = changed(json!([])).to_string();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_secs(seconds.unwrap_or(1)));
            println!("{end}");
        });
        self.returned(&id, "Command running in background with ID: b1.", false);
        self.say_all("It runs in the background.")
    }

    fn set_a_timer(&mut self) -> Result<(), Cut> {
        let wait = Duration::from_millis(900);
        let id = self.call(
            "ScheduleWakeup",
            json!({"delaySeconds":60,"prompt":"woke up"}),
        );
        self.wakes = Some(Instant::now() + wait);
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap() + wait;
        let mut returned = json!({"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":id,"content":"Next wakeup scheduled."}]},"parent_tool_use_id":null});
        returned["tool_use_result"] = json!({"scheduledFor":at.as_millis() as u64});
        self.both(returned);
        self.say_all("I'll look again.")
    }

    fn set_a_job(&mut self) -> Result<(), Cut> {
        let input = json!({"cron":"7 * * * *","prompt":"woke up","recurring":true});
        let id = self.call("CronCreate", input);
        let at = SystemTime::now().duration_since(UNIX_EPOCH).unwrap() + Duration::from_secs(3600);
        let mut returned = json!({"type":"user","message":{"role":"user","content":[
            {"type":"tool_result","tool_use_id":id,"content":"Scheduled recurring job c1."}]},"parent_tool_use_id":null});
        returned["tool_use_result"] = json!({"id":"c1","recurring":true,"durable":false,
            "nextFireAt":at.as_millis() as f64 + 0.5,"maxAgeMs":2_592_000_000u64});
        self.both(returned);
        self.say_all("I'll look every hour.")
    }

    fn is_over_stdio(&self) -> bool {
        server(self.mcp.as_ref())["type"] == "sdk"
    }

    /// Before the first turn. Fails when there is nobody to answer any more.
    fn connect(&mut self) -> Result<(), Cut> {
        let denied = projects_dir().with_file_name("denied").exists();
        if server(self.mcp.as_ref()).is_null() || denied && !self.is_over_stdio() {
            return Ok(());
        }
        let mut status = "connected";
        if self.is_over_stdio() {
            for message in [
                json!({"id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}),
                json!({"method":"notifications/initialized"}),
                json!({"id":1,"method":"tools/list"}),
            ] {
                let id = self.send_mcp(message);
                let answer = loop {
                    let v = self.input.recv().map_err(|_| Cut::InputClosed)?;
                    if is_answer(&v, &id) {
                        break v;
                    }
                    self.receive(&v);
                };
                if answer["response"]["subtype"] != "success" {
                    status = "failed";
                    break;
                }
            }
        }
        self.servers = json!([{"name":"hub","status":status}]);
        Ok(())
    }

    fn send_mcp(&self, mut message: Value) -> String {
        message["jsonrpc"] = "2.0".into();
        let id = Uuid::new_v4().to_string();
        self.out(json!({"type":"control_request","request_id":id,"request":
            {"subtype":"mcp_message","server_name":"hub","message":message}}));
        id
    }

    fn ask_for_tool(&self, tool: &str, input: &Value) -> String {
        let params = json!({"name":tool,"arguments":input});
        self.send_mcp(json!({"id":2,"method":"tools/call","params":params}))
    }

    /// Call a tool over stdin and stdout, and take what else comes meanwhile.
    fn call_over_stdio(&mut self, tool: &str, input: &Value) -> Result<(String, bool), Cut> {
        let id = self.ask_for_tool(tool, input);
        loop {
            let v = self.input.recv().map_err(|_| Cut::InputClosed)?;
            if is_answer(&v, &id) {
                let r = &v["response"];
                return Ok(match r["error"].as_str() {
                    Some(e) => (e.into(), true),
                    None => told(&r["response"]["mcp_response"]),
                });
            }
            if self.receive(&v) {
                let params = json!({"requestId":2});
                self.send_mcp(json!({"method":"notifications/cancelled","params":params}));
                return Err(Cut::Interrupted);
            }
        }
    }

    fn use_the_hub(&mut self, text: &str, over_stdio: bool) -> Result<(), Cut> {
        let mut words = text.splitn(3, ' ').skip(1);
        let (tool, input) = (words.next().unwrap_or(""), words.next().unwrap_or("{}"));
        // The hub may have added something after it.
        let mut input = serde_json::Deserializer::from_str(input).into_iter::<Value>();
        let input = input
            .next()
            .and_then(Result::ok)
            .expect("the arguments are JSON");
        let id = self.call(&format!("mcp__hub__{tool}"), input.clone());
        let (text, failed) = match over_stdio {
            true => self.call_over_stdio(tool, &input).inspect_err(|_| {
                self.returned(&id, "This call was stopped while running.", true);
            })?,
            false => post(self.mcp.as_ref(), tool, &input),
        };
        self.returned(&id, &text, failed);
        self.say_all(&format!("The hub said: {text}"))
    }

    fn ask_permission(&mut self) -> Result<(), Cut> {
        let command = json!({"command":"touch made-by-stand-in","description":"Create a file"});
        if self.mode == NEVER_ASKS {
            let id = self.call("Bash", command);
            self.returned(&id, "(Bash completed with no output)", false);
            return self.say_all("Nobody was asked.");
        }
        let (id, answer) = self.ask("Bash", command)?;
        if answer["behavior"] == "allow" {
            self.returned(&id, "(Bash completed with no output)", false);
            self.say_all("The file is there.")
        } else {
            let why = answer["message"].as_str().unwrap_or("").to_string();
            self.returned(&id, &why, true);
            self.say_all("Then I'll leave it.")
        }
    }

    fn ask_a_question(&mut self) -> Result<(), Cut> {
        let questions = json!({"questions":[
            {"question":"Which color?","header":"Color","multiSelect":false,"options":[
                {"label":"Blue","description":"Like the sea"},{"label":"Green","description":"Like the forest"}]},
            {"question":"Which sizes?","header":"Sizes","multiSelect":true,"options":[
                {"label":"Small","description":""},{"label":"Large","description":""}]}]});
        let (id, answer) = self.ask("AskUserQuestion", questions)?;
        if answer["behavior"] != "allow" {
            self.returned(&id, answer["message"].as_str().unwrap_or(""), true);
            return self.say_all("I'll decide myself then.");
        }
        let answers = answer["updatedInput"]["answers"].as_object().cloned();
        let answers: Vec<String> = answers
            .iter()
            .flatten()
            .map(|(q, a)| format!("\"{q}\"=\"{}\"", a.as_str().unwrap_or("")))
            .collect();
        let told = format!("Your questions have been answered: {}.", answers.join(", "));
        self.returned(&id, &told, false);
        self.say_all(&told)
    }

    /// Call a tool that needs the person, and wait for as long as it takes.
    fn ask(&mut self, tool: &str, input: Value) -> Result<(String, Value), Cut> {
        let id = self.call(tool, input.clone());
        let request = Uuid::new_v4().to_string();
        self.out(json!({"type":"control_request","request_id":request,"request":
            {"subtype":"can_use_tool","tool_name":tool,"display_name":tool,"input":input,"tool_use_id":id}}));
        loop {
            let v = self.input.recv().map_err(|_| Cut::InputClosed)?;
            if v["type"] == "control_response" && v["response"]["request_id"] == request.as_str() {
                return Ok((id, v["response"]["response"].clone()));
            }
            if v["request"]["subtype"] == "interrupt" {
                self.out(json!({"type":"control_cancel_request","request_id":request}));
            }
            if self.receive(&v) {
                self.returned(
                    &id,
                    "The user doesn't want to proceed with this tool use.",
                    true,
                );
                return Err(Cut::Interrupted);
            }
        }
    }

    fn say_all(&mut self, text: &str) -> Result<(), Cut> {
        self.say(text, Duration::ZERO)
    }

    /// Write a text word by word, then the whole of it, as Claude Code does.
    fn say(&mut self, text: &str, pause: Duration) -> Result<(), Cut> {
        let mut said = 0;
        for word in text.split_inclusive(' ') {
            self.stream(word);
            said += word.len();
            if pause.is_zero() {
                continue;
            }
            match self.input.recv_timeout(pause) {
                Ok(v) if self.receive(&v) => {
                    self.assistant(json!({"type":"text","text":text[..said]}));
                    return Err(Cut::Interrupted);
                }
                // Closed input doesn't stop a turn that needs no answer.
                Err(RecvTimeoutError::Disconnected) => std::thread::sleep(pause),
                _ => {}
            }
        }
        self.assistant(json!({"type":"text","text":text}));
        Ok(())
    }

    fn stream(&self, text: &str) {
        self.out(
            json!({"type":"stream_event","parent_tool_use_id":null,"event":
            {"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":text}}}),
        );
    }

    fn call(&self, tool: &str, input: Value) -> String {
        let id = format!("toolu_{}", Uuid::new_v4().simple());
        self.assistant(json!({"type":"tool_use","id":id,"name":tool,"input":input}));
        id
    }

    fn returned(&self, call: &str, text: &str, failed: bool) {
        self.user(
            json!([{"type":"tool_result","tool_use_id":call,"content":text,"is_error":failed}]),
        );
    }

    fn assistant(&self, block: Value) {
        self.both(json!({"type":"assistant","message":{"role":"assistant","model":self.model,"content":[block]},
            "parent_tool_use_id":null}));
    }

    fn user(&self, content: Value) {
        self.both(json!({"type":"user","message":{"role":"user","content":content},"parent_tool_use_id":null}));
    }

    fn result(&mut self, mut v: Value) {
        v["type"] = "result".into();
        v["total_cost_usd"] = self.cost.into();
        let by_person = self.queued.iter().filter(|q| q.by_person);
        v["queued_turn_count"] = by_person.count().into();
        let taken = std::mem::take(&mut self.taken);
        if !taken.is_empty() {
            v["user_message_uuids"] = json!(taken);
        }
        let failed = v["is_error"] == true;
        self.out(v);
        let end = if failed { "cancelled" } else { "completed" };
        taken.iter().for_each(|id| self.tell(end, id));
    }

    fn both(&self, v: Value) {
        self.keep(v.clone());
        self.out(v);
    }

    fn out(&self, mut v: Value) {
        v["session_id"] = self.session.as_str().into();
        // The hub may be gone already, which is no reason to panic.
        let _ = writeln!(std::io::stdout(), "{v}");
    }

    fn keep(&self, v: Value) {
        let _ = std::fs::create_dir_all(self.transcript.parent().unwrap());
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.transcript);
        if let Ok(mut f) = file {
            let _ = writeln!(f, "{v}");
        }
    }
}

/// The other end hears that nothing more comes.
fn close_output() {
    let _ = std::io::stdout().flush();
    // SAFETY: nothing is written after this. The process only sleeps and exits.
    #[cfg(windows)]
    unsafe {
        use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
        drop(OwnedHandle::from_raw_handle(
            std::io::stdout().as_raw_handle(),
        ));
    }
    // SAFETY: as above.
    #[cfg(not(windows))]
    unsafe {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        drop(OwnedFd::from_raw_fd(std::io::stdout().as_raw_fd()));
    }
}

/// Two messages that waited at the same time, as Claude Code 2.1.358 makes one of them.
fn joined(one: Value, other: Value) -> Value {
    if let (Some(a), Some(b)) = (one.as_str(), other.as_str()) {
        return json!(format!("{a}\n{b}"));
    }
    let blocks = |v: Value| match v {
        Value::Array(all) => all,
        text => vec![json!({"type":"text","text":text})],
    };
    let (mut all, more) = (blocks(one), blocks(other));
    if let (Some(a), Some(_)) = (
        all.last().and_then(|b| b["text"].as_str()),
        more[0]["text"].as_str(),
    ) {
        let text = format!("{a}\n");
        all.last_mut().unwrap()["text"] = text.into();
    }
    all.extend(more);
    json!(all)
}

/// A message as the transcript has it. A command is taken apart, but not something that only begins with a path.
fn written(content: &Value, text: &str) -> Value {
    let (name, args) = text.split_once(' ').unwrap_or((text, ""));
    match name.strip_prefix('/') {
        Some(n) if content.is_string() && !n.contains('/') => json!(format!(
            "<command-message>{n}</command-message>\n<command-name>{name}</command-name>\n<command-args>{}</command-args>",
            args.trim()
        )),
        _ => content.clone(),
    }
}

/// The hub's server in the MCP settings.
fn server(mcp: Option<&String>) -> Value {
    let file = std::fs::read(mcp.expect("--mcp-config")).unwrap();
    let all: Value = serde_json::from_slice(&file).unwrap();
    all["mcpServers"]["hub"].clone()
}

fn is_answer(v: &Value, request: &str) -> bool {
    v["type"] == "control_response" && v["response"]["request_id"] == request
}

/// What a tool said, and whether that is an error.
fn told(answer: &Value) -> (String, bool) {
    let result = &answer["result"];
    let text = result["content"][0]["text"].as_str().unwrap_or("").into();
    (text, result["isError"] == true)
}

/// Call a tool over HTTP, with only what this one server needs.
fn post(mcp: Option<&String>, tool: &str, input: &Value) -> (String, bool) {
    let hub = server(mcp);
    let host = hub["url"].as_str().unwrap().trim_start_matches("http://");
    let host = host.trim_end_matches("/mcp");
    let token = hub["headers"]["Authorization"].as_str().unwrap();
    let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":tool,"arguments":input}});
    let body = body.to_string();
    let mut s = std::net::TcpStream::connect(host).unwrap();
    write!(
        s,
        "POST /mcp HTTP/1.1\r\nHost: {host}\r\nAuthorization: {token}\r\nConnection: close\r\n\
        Content-Length: {}\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let answer = std::io::read_to_string(s).unwrap();
    let (_, answer) = answer.split_once("\r\n\r\n").unwrap();
    told(&serde_json::from_str(answer).unwrap())
}
