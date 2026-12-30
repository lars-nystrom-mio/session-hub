//! Tool calls and messages between sessions, said in a few words for the line they fold to.
use serde_json::Value;

/// What a tool call does. `text` is what `describe_tool` made of its input.
pub fn of_call(name: &str, text: &str) -> String {
    let input: Value = serde_json::from_str(text).unwrap_or(Value::Null);
    let s = |k: &str| input[k].as_str().unwrap_or("");
    let path = text.lines().next().unwrap_or("");
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name {
        "Read" => format!("Read {file}"),
        "Write" => format!("Wrote {file}"),
        "Edit" => format!("Edited {file}"),
        "Bash" | "PowerShell" => format!("Ran {}", first_line(text)),
        "Glob" | "Grep" => format!("Searched for {}", first_line(s("pattern"))),
        "WebSearch" => format!("Searched the web for {}", first_line(s("query"))),
        "Skill" => format!("Used the skill {}", s("skill")),
        "AskUserQuestion" => {
            let question = input["questions"][0]["question"].as_str();
            format!(
                "Asked you: {}",
                first_line(question.unwrap_or("a question"))
            )
        }
        _ => match name.strip_prefix("mcp__hub__") {
            Some(tool) => of_hub_call(tool, &input),
            None => of_other_call(name, &input),
        },
    }
}

/// What a session wants to be allowed to do, after its name.
pub fn of_request(tool: &str, input: &Value) -> String {
    let path = input["file_path"].as_str().unwrap_or("");
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match tool {
        "Bash" | "PowerShell" => "wants to run a command".into(),
        "Edit" => format!("wants to change {file}"),
        "Write" => format!("wants to write {file}"),
        "Read" => format!("wants to read {file}"),
        "WebFetch" => "wants to read a web page".into(),
        "ExitPlanMode" => "has a plan and wants to start on it".into(),
        _ => match tool.strip_prefix("mcp__").and_then(|t| t.split_once("__")) {
            Some((server, tool)) => format!("wants to use {tool} from {server}"),
            None => format!("wants to use {tool}"),
        },
    }
}

fn of_hub_call(tool: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().unwrap_or("");
    match tool {
        "start_session" if s("role") == "exploration" => {
            format!("Started the exploration {}", s("name"))
        }
        "start_session" if s("role") == "delivery" => format!("Started the delivery {}", s("name")),
        "start_session" => format!("Started the session {}", s("name")),
        "message_session" => format!("Wrote to {}: {}", s("name"), first_line(s("text"))),
        "plan" if input["clear"] == true => "Cleared its plan".into(),
        "plan" => "Updated its plan".into(),
        "read_session" => format!("Read what {} has done", s("name")),
        "list_sessions" => "Looked at its sessions".into(),
        "report" => {
            let summary = first_line(s("summary"));
            match s("kind") {
                "QUESTION" => format!("Asked the orchestrator: {summary}"),
                k => format!("Reported {}: {summary}", kind_in_words(k)),
            }
        }
        _ => format!("Used the hub's {}", tool.replace('_', " ")),
    }
}

fn of_other_call(name: &str, input: &Value) -> String {
    let name = match name.strip_prefix("mcp__") {
        Some(n) => n.replacen("__", ": ", 1),
        None => name.into(),
    };
    let about = ["description", "query", "url", "prompt"]
        .iter()
        .filter_map(|k| input[k].as_str())
        .find(|t| !t.is_empty());
    match about {
        Some(a) => format!("Used {name}: {}", first_line(a)),
        None => format!("Used {name}"),
    }
}

/// A session's last report, for its line in the list.
pub fn of_report(kind: &str, summary: &str) -> String {
    let mut kind = kind_in_words(kind);
    if let Some(first) = kind.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    format!("{kind}: {}", first_line(summary))
}

/// The kinds of report are the ones the delivery skills use.
fn kind_in_words(kind: &str) -> String {
    match kind {
        "PR" => "a pull request".into(),
        k => k.to_lowercase().replace('_', " "),
    }
}

/// The part of a call to the hub that is written for people: a brief, a message or a report's details.
pub fn hub_letter(name: &str, text: &str) -> Option<String> {
    let key = match name.strip_prefix("mcp__hub__")? {
        "start_session" => "brief",
        "message_session" => "text",
        "report" => "details",
        _ => return None,
    };
    let input: Value = serde_json::from_str(text).ok()?;
    Some(input[key].as_str().unwrap_or("").into())
}

/// The hub's envelope around a message between sessions, as a heading and the message itself.
pub fn of_letter(text: &str) -> (String, &str) {
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let head = head.trim_start_matches("[hub] ");
    if let Some(report) = head.strip_prefix("Automated report from session ") {
        let mut parts = report.splitn(3, ": ");
        let mut next = || parts.next().unwrap_or("");
        let (who, kind, summary) = (next(), next(), next());
        let head = match kind {
            "QUESTION" => format!("{who} asks: {summary}"),
            k => format!("{who} reported {}: {summary}", kind_in_words(k)),
        };
        return (head, body);
    }
    let head = head.trim_end_matches(':');
    if body.is_empty() {
        return (first_line(head).into(), body);
    }
    (format!("{head}: {}", first_line(body)), body)
}

/// The first line with something in it. The window cuts it where the room ends.
fn first_line(s: &str) -> &str {
    /// Longer than any window is wide.
    const MAX: usize = 300;
    let mut lines = s.lines().map(str::trim);
    let line = lines.find(|l| !l.is_empty()).unwrap_or("");
    &line[..line.floor_char_boundary(MAX)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::conversation::describe_tool;
    use serde_json::json;

    fn call(name: &str, input: Value) -> String {
        of_call(name, &describe_tool(name, &input))
    }

    #[test]
    fn calls() {
        assert_eq!(
            call("Read", json!({"file_path":"C:\\a\\b.txt"})),
            "Read b.txt"
        );
        assert_eq!(
            call(
                "Edit",
                json!({"file_path":"/a/b.rs","old_string":"x","new_string":"y"})
            ),
            "Edited b.rs"
        );
        assert_eq!(
            call("Bash", json!({"command":"\nls -A\nmore"})),
            "Ran ls -A"
        );
        assert_eq!(call("mcp__a__b", json!({})), "Used a: b");
        assert_eq!(
            call("Agent", json!({"description":"Look"})),
            "Used Agent: Look"
        );
    }

    #[test]
    fn calls_to_the_hub() {
        assert_eq!(
            call(
                "mcp__hub__start_session",
                json!({"name":"x","role":"delivery"})
            ),
            "Started the delivery x"
        );
        assert_eq!(
            call(
                "mcp__hub__report",
                json!({"kind":"IN_REVIEW","summary":"ok"})
            ),
            "Reported in review: ok"
        );
        assert_eq!(
            call("mcp__hub__new_thing", json!({})),
            "Used the hub's new thing"
        );
        let text = describe_tool(
            "mcp__hub__message_session",
            &json!({"name":"x","text":"a\nb"}),
        );
        assert_eq!(
            hub_letter("mcp__hub__message_session", &text).unwrap(),
            "a\nb"
        );
        assert_eq!(hub_letter("mcp__hub__list_sessions", "{}"), None);
    }

    #[test]
    fn letters() {
        assert_eq!(
            of_letter("[hub] Automated report from session x: PR: 91: open\n\nMore\n\nand more"),
            (
                "x reported a pull request: 91: open".into(),
                "More\n\nand more"
            )
        );
        assert_eq!(
            of_letter("[hub] Automated report from session x: QUESTION: Why?").0,
            "x asks: Why?"
        );
        assert_eq!(
            of_letter("[hub] Brief from the orchestrator x:\n\nDo this.\nThen that."),
            (
                "Brief from the orchestrator x: Do this.".into(),
                "Do this.\nThen that."
            )
        );
        assert_eq!(
            of_letter("[hub] The hub restarted."),
            ("The hub restarted.".into(), "")
        );
    }
}
