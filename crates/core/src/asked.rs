//! What a session asks the person: a permission request, questions with choices, the go for a plan, or a decision on
//! what it has done. The window and Slack show the same.
use crate::conversation::describe_tool;
use crate::plan::{Gate, Item, Plan, Start, full_title, short};
use crate::pull::Pull;
use crate::question::Question;
use crate::session::{Need, Reported, Session, State};
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};

/// Something that waits for the person.
#[derive(Clone, Copy)]
pub enum Ask<'a> {
    Need(&'a Need),
    /// The orchestrator goes on meanwhile.
    Question(&'a Question),
    Go(&'a Plan, &'a Gate),
    Review(&'a Reported, Option<&'a Pull>),
}

/// What a session waits for, in the order that it asked.
pub fn asked_by(session: &Session) -> Vec<Ask<'_>> {
    let mut all: Vec<_> = session.needs.iter().map(Ask::Need).collect();
    if let Some(plan) = &session.plan
        && let Some(gate) = &plan.gate
    {
        // After the person has written something it is the orchestrator's turn, as long as it is at it.
        let at_it = matches!(
            session.state,
            State::Working | State::Waiting | State::Queued
        );
        if !session.put_away && !(gate.heard && at_it) {
            all.push(Ask::Go(plan, gate));
        }
    }
    if !session.put_away {
        all.extend(session.questions.iter().map(Ask::Question));
    }
    let review = session.review();
    all.extend(review.map(|r| Ask::Review(r, session.pull.as_ref())));
    all.sort_by_key(Ask::since);
    all
}

impl Ask<'_> {
    pub fn since(&self) -> u64 {
        match self {
            Ask::Need(n) => n.asked,
            Ask::Question(q) => q.since,
            Ask::Go(_, gate) => gate.since,
            Ask::Review(r, _) => r.at * 1_000_000,
        }
    }

    /// A plan that is changed while it waits is another one, since the go is for what the person has seen.
    pub fn id(&self, session: &Session) -> String {
        match self {
            Ask::Need(n) => n.id.clone(),
            Ask::Question(q) => q.id.clone(),
            Ask::Go(plan, gate) => {
                let mut hash = DefaultHasher::new();
                format!("{:?}{:?}", plan.items, gate.questions).hash(&mut hash);
                format!("go {} {} {:x}", session.id, gate.since, hash.finish())
            }
            Ask::Review(r, _) => format!("review {} {}", session.id, r.at),
        }
    }
}

/// One line for each item, with when it starts.
pub fn items(plan: &Plan) -> impl Iterator<Item = String> + '_ {
    let one = move |i: &Item| {
        let after: Vec<_> = i.after.iter().map(|a| short(plan, a)).collect();
        let mut when = match i.start {
            Start::Now => "starts at once".into(),
            Start::Later => "starts later".into(),
            Start::Hold => "held".into(),
            Start::Skip => "skipped".to_string(),
        };
        if !after.is_empty() && matches!(i.start, Start::Now | Start::Later) {
            when = format!("starts after {}", after.join(", "));
        } else if !after.is_empty() {
            when += &format!(", after {}", after.join(", "));
        }
        if i.proposed {
            when += " (suggested order)";
        }
        if let Some(q) = i.question {
            when += &format!(", waits for question {q}");
        }
        if !i.reason.is_empty() {
            when += &format!(", {}", i.reason);
        }
        format!("{}: {when}", full_title(plan, i))
    };
    plan.items.iter().map(one)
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

/// What a request says of itself, and then what to know about it.
pub fn about(need: &Need) -> String {
    let mut parts: Vec<&str> = says(need).into_iter().collect();
    parts.extend(warnings(need));
    parts.join("\n")
}

/// The file, or the session's own words for a command.
pub fn says(need: &Need) -> Option<&str> {
    let s = |k: &str| need.input[k].as_str().filter(|t| !t.is_empty());
    match need.tool.as_str() {
        "Edit" | "Write" => s("file_path"),
        "Bash" | "PowerShell" => s("description"),
        _ => None,
    }
}

pub fn warnings(need: &Need) -> Vec<&'static str> {
    let all = [
        ("replace_all", "Every place in the file."),
        ("run_in_background", "It runs on in the background."),
        ("dangerouslyDisableSandbox", "Outside the sandbox."),
    ];
    let all = all.into_iter().filter(|(key, _)| need.input[key] == true);
    all.map(|(_, text)| text).collect()
}

/// All of what the person is about to allow.
pub fn all_of(need: &Need) -> String {
    match need.tool.as_str() {
        "ExitPlanMode" => need.input["plan"].as_str().unwrap_or("").into(),
        _ => describe_tool(&need.tool, &need.input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_plan_says_when_each_item_starts() {
        let plan = json!({"questions":["Q?"],"items":[
            {"repo":"a","id":"1","title":"One","start":"now"},
            {"repo":"a","id":"2","title":"Two","start":"later","after":["1"],"proposed":true},
            {"repo":"a","id":"3","title":"Three","start":"hold","question":1},
            {"repo":"a","id":"4","title":"Four","start":"skip","reason":"done already"}]});
        let mut plan = Plan::read(&plan).unwrap();
        let text = |p: &Plan| -> Vec<String> { items(p).collect() };
        assert_eq!(
            text(&plan),
            [
                "#1 One: starts at once",
                "#2 Two: starts after #1 (suggested order)",
                "#3 Three: held, waits for question 1",
                "#4 Four: skipped, done already"
            ]
        );
        plan.items[3].repo = "b".into();
        assert!(text(&plan)[3].starts_with("b#4 Four"));
        assert!(text(&plan)[1].contains("after a#1"));
    }
}
