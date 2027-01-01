//! Tool calls and messages between sessions, said in a few words for the line they fold to.
use crate::Light;
use hub_core::conversation::{CUT_OFF, LOST};
use hub_core::passed;
use hub_core::pull::{Pull, PullState, Review};
use hub_core::session::Archived;
use serde_json::Value;
use std::collections::HashSet;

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

/// Whether a call only matters to Claude, and not to somebody who follows the work.
pub fn is_step(name: &str) -> bool {
    match name.strip_prefix("mcp__hub__") {
        Some(tool) => !matches!(tool, "start_session" | "message_session" | "report"),
        None => !matches!(name, "AskUserQuestion" | "ExitPlanMode"),
    }
}

/// What some steps did together, such as "Read 3 files, ran 2 commands". Each is a call's name and text.
pub fn of_steps<'a>(steps: impl Iterator<Item = (&'a str, &'a str)>) -> String {
    let (mut read, mut changed) = (HashSet::new(), HashSet::new());
    let (mut searched, mut ran, mut agents, mut other) = (0, 0, 0, 0);
    let (mut looked, mut planned, mut listed, mut noted) = (false, false, false, false);
    let mut skills = vec![];
    for (name, text) in steps {
        match name {
            "Read" => drop(read.insert(text)),
            "Edit" | "Write" | "NotebookEdit" => drop(changed.insert(text.lines().next())),
            "Glob" | "Grep" | "WebSearch" | "mcp__hub__search" => searched += 1,
            "Bash" | "PowerShell" => ran += 1,
            "Agent" | "Task" => agents += 1,
            "Skill" => skills.push(of_call(name, text)),
            "mcp__hub__list_sessions" | "mcp__hub__read_session" => looked = true,
            "mcp__hub__plan" => planned = true,
            "mcp__hub__remember" => noted = true,
            // The list itself stands above the conversation.
            "mcp__hub__steps" => listed = true,
            _ => other += 1,
        }
    }
    let count = |n: usize, does: &str, one: &str, more: &str| match n {
        0 => None,
        1 => Some(format!("{does} {one}")),
        _ => Some(format!("{does} {n} {more}")),
    };
    let mut parts = skills;
    parts.extend(looked.then(|| "Looked at its sessions".into()));
    parts.extend(count(read.len(), "Read", "a file", "files"));
    parts.extend(count(searched, "Searched", "once", "times"));
    parts.extend(count(changed.len(), "Changed", "a file", "files"));
    parts.extend(count(ran, "Ran", "a command", "commands"));
    parts.extend(count(agents, "Used", "a helper", "helpers"));
    parts.extend(count(other, "Used", "a tool", "tools"));
    parts.extend(planned.then(|| "Updated its plan".into()));
    parts.extend(noted.then(|| "Updated its notes".into()));
    if parts.is_empty() && listed {
        parts.push("Updated its steps".into());
    }
    for p in parts.iter_mut().skip(1) {
        if let Some(first) = p.get_mut(..1) {
            first.make_ascii_lowercase();
        }
    }
    parts.join(", ")
}

/// What a step under way does, in plain words.
pub fn of_running(name: &str, text: &str) -> String {
    let path = text.lines().next().unwrap_or("");
    let file = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name {
        "Read" => format!("Reading {file}"),
        "Edit" | "Write" => format!("Changing {file}"),
        "Glob" | "Grep" => "Searching".into(),
        "mcp__hub__search" => "Searching what was said before".into(),
        "WebSearch" => "Searching the web".into(),
        "WebFetch" => "Reading a web page".into(),
        "Bash" | "PowerShell" => "Running a command".into(),
        "Agent" | "Task" => "Waiting for a helper".into(),
        _ => "Using a tool".into(),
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
        "message_session" if s("text").is_empty() => {
            format!("Passed on your words to {}", s("name"))
        }
        "message_session" => format!("Wrote to {}: {}", s("name"), first_line(s("text"))),
        "plan" if input["clear"] == true => "Cleared its plan".into(),
        "plan" => "Updated its plan".into(),
        "steps" => "Updated its steps".into(),
        "remember" => "Updated its notes".into(),
        "search" => format!("Searched what was said before: {}", s("words")),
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
    format!("{}: {}", of_kind(kind), first_line(summary))
}

/// A kind of report, as the beginning of a line.
pub fn of_kind(kind: &str) -> String {
    let mut kind = match kind {
        "PR" => "pull request open".into(),
        k => kind_in_words(k),
    };
    if let Some(first) = kind.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    kind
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

/// What a call to the hub quotes from the person.
pub fn quote_of(name: &str, text: &str) -> Option<String> {
    matches!(
        name,
        "mcp__hub__start_session" | "mcp__hub__message_session"
    )
    .then_some(())?;
    let input: Value = serde_json::from_str(text).ok()?;
    let quote = input["quote"].as_str()?.trim();
    (!quote.is_empty()).then(|| quote.into())
}

/// Where a call took the person's words: what to say about it, and the session's name.
pub fn of_passing(name: &str, text: &str) -> (String, String) {
    let input: Value = serde_json::from_str(text).unwrap_or_default();
    let to = input["name"].as_str().unwrap_or("");
    let what = match name {
        "mcp__hub__start_session" => "Started",
        _ => "Passed on to",
    };
    (format!("{what} {to}"), to.into())
}

/// Over the person's words in a session that got them through its orchestrator.
pub fn of_passed(after: &str) -> String {
    let part = after.strip_prefix(passed::PART);
    match part.map(|p| first_line(p.trim_start())) {
        Some(quote) => format!("Passed on by the orchestrator, about \"{quote}\""),
        None => "Passed on by the orchestrator".into(),
    }
}

/// What stands under the name of an orchestrator in a zip file.
/// A pull request with how it is, if that is known, and the color for it.
pub fn of_pull(p: &Pull) -> (String, Light) {
    let (how, light) = match (p.state, p.review) {
        (Some(PullState::Merged), _) => ("Merged", Light::Done),
        (Some(PullState::Closed), _) => ("Closed", Light::Off),
        (_, Some(Review::Approved)) => ("Approved", Light::Done),
        (_, Some(Review::Changes)) => ("Changes asked for", Light::Waiting),
        (Some(PullState::Open), None) => ("Open", Light::Working),
        (None, None) => return (format!("PR {}", p.number()), Light::Working),
    };
    (format!("PR {} · {how}", p.number()), light)
}

pub fn of_archived(a: &Archived, now: u64) -> String {
    match a {
        a if !a.problem.is_empty() => format!("Not brought back: {}", a.problem),
        a if a.busy && a.bytes == 0 => "Is being archived".into(),
        a if a.busy => "Is brought back".into(),
        a => {
            let size = a.bytes.max(100_000) as f64 / 1e6;
            format!("{}, {size:.1} MB", crate::clock::day(a.at, now))
        }
    }
}

/// What a note says to the person.
pub fn of_note(text: &str) -> &str {
    match text {
        CUT_OFF => "The app was restarted, and the session continued",
        LOST => {
            "The app was restarted, and the session was told that its background work has ended"
        }
        _ => text,
    }
}

/// The hub's envelope around a message between sessions, as a heading and the message itself.
pub fn of_letter(text: &str) -> (String, &str) {
    let text = passed::unwrap(text).map_or(text, |(_, after)| own_part(after));
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let head = head.trim_start_matches("[hub] ");
    if head.starts_with("The person wants to start this conversation afresh.") {
        return ("Asked it to go through its notes first".into(), head);
    }
    if text.starts_with(passed::ADDED) {
        let body = text.trim_start_matches("[hub] End of the message. ");
        return ("Told it what you have changed".into(), body);
    }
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

/// What the orchestrator wrote itself, after the person's words and which part of them it means.
fn own_part(after: &str) -> &str {
    if !after.starts_with(passed::PART) {
        return after;
    }
    // Quotes have no marks of the hub in them, so the next one begins what the orchestrator wrote.
    let own = after[1..].find(passed::MARK);
    own.map_or("", |at| &after[1 + at..])
}

/// Whether an orchestrator added anything of its own.
pub fn has_own_part(text: &str) -> bool {
    passed::unwrap(text).is_none_or(|(_, after)| !own_part(after).is_empty())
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
    fn steps_together() {
        let steps = [
            ("Bash", "ls"),
            ("Read", "/a"),
            ("Read", "/b"),
            ("Read", "/a"),
            ("Edit", "/a\n-x\n+y"),
            ("Grep", "{}"),
            ("mcp__hub__plan", "{}"),
        ];
        assert_eq!(
            of_steps(steps.into_iter()),
            "Read 2 files, searched once, changed a file, ran a command, updated its plan"
        );
        assert!(is_step("Bash") && !is_step("mcp__hub__report"));
        assert_eq!(of_running("Read", "C:\\a\\b.rs"), "Reading b.rs");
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
        let added = format!("{} The person has changed x:\n\n- y", passed::ADDED);
        let (head, body) = of_letter(&added);
        assert_eq!(head, "Told it what you have changed");
        assert!(body.starts_with("The app adds") && body.ends_with("- y"));
        assert_eq!(
            of_letter("[hub] The hub restarted."),
            ("The hub restarted.".into(), "")
        );
    }
}
