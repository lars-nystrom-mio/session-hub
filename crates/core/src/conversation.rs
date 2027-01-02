//! What a conversation consists of, read from Claude Code's stream or from a transcript file.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::borrow::Cow;
use std::io::BufRead;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    User,
    Assistant,
    /// A tool call.
    Tool,
    /// What a tool call returned.
    Result,
    /// A message between an orchestrator and one of its sessions.
    Report,
    /// Something the hub noted, such as an answered permission.
    Note,
    Error,
}

/// What the hub tells Claude when it goes on after a restart. The window says it to the person in fewer words.
pub const CUT_OFF: &str = "[hub] The hub was restarted in the middle of your turn. A tool call, permission request or \
question that was open then was cut off. That was not an answer or a refusal from the person. Check what was \
already done, then continue the same work from there, and ask again for what you still need. If the work was in \
fact finished, just say so.";

/// The same for a session that had ended its turn and waited for something of its own.
pub const LOST: &str = "[hub] The hub was restarted while you waited for something in the background. Commands, \
monitors and wakeups that you had started have ended with it, and will not report back. Jobs from CronCreate that are \
still to come have been set again, so don't add them twice. Check how far the rest came, start again what you still \
need, and continue from there. If the work was in fact finished, just say so.";

/// How the title of an error ends when a session that the person decides about didn't start. Its text is the hub's own
/// words as Markdown, where others show what a program wrote.
pub const NOT_STARTED: &str = " has not started";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub kind: Kind,
    /// A tool's name, or what an error is about.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    pub text: String,
    /// The questions in `text` that the person answered there. They are Claude's words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<String>,
    /// The person's, by name. See `pictures.rs`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<String>,
    /// Ties a tool's result to its call.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tool_id: String,
    /// When it was said or done, in seconds since 1970. 0 when nobody knows: earlier versions didn't write it down.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub at: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

impl Item {
    /// Whether it is an error that the hub explains in its own words.
    pub fn is_explained(&self) -> bool {
        self.kind == Kind::Error && self.title.ends_with(NOT_STARTED)
    }

    /// Whether the session that it is in has failed. One that is explained is about another session.
    pub fn is_failure(&self) -> bool {
        self.kind == Kind::Error && !self.is_explained()
    }

    pub fn new(kind: Kind, title: &str, text: impl Into<String>) -> Self {
        Item {
            kind,
            title: title.into(),
            text: text.into(),
            asked: vec![],
            pictures: vec![],
            tool_id: String::new(),
            at: 0,
        }
    }

    /// The text without the questions that it answers.
    pub fn own_words(&self) -> Cow<'_, str> {
        if self.asked.is_empty() {
            return Cow::Borrowed(&self.text);
        }
        let (mut own, mut rest) = (String::new(), self.text.as_str());
        for question in &self.asked {
            if let Some((before, after)) = rest.split_once(&format!("{question}\n")) {
                own += before;
                rest = after;
            }
        }
        Cow::Owned(own + rest)
    }

    fn with_tool(self, id: &Value) -> Self {
        Item {
            tool_id: id.as_str().unwrap_or("").into(),
            ..self
        }
    }
}

/// Items in one line of the stream or of a transcript, which use the same message shape.
/// A subagent's lines give none: they belong to the tool call that started it.
pub fn items_of(line: &Value) -> Vec<Item> {
    if line["type"] == "system" && line["subtype"] == "compact_boundary" {
        return vec![compacted(line)];
    }
    let kind = match line["type"].as_str() {
        Some("user") => Kind::User,
        Some("assistant") => Kind::Assistant,
        _ => return vec![],
    };
    if line["isMeta"] == true
        || line["isCompactSummary"] == true
        || line["isSidechain"] == true
        || !line["parent_tool_use_id"].is_null()
    {
        return vec![];
    }
    let content = &line["message"]["content"];
    // The stream and the transcript spell it differently.
    if line["is_api_error_message"] == true || line["isApiErrorMessage"] == true {
        return vec![Item::new(
            Kind::Error,
            "The turn failed",
            result_text(content),
        )];
    }
    if let Some(t) = content.as_str() {
        return text_item(kind, t).into_iter().collect();
    }
    let blocks = content.as_array().into_iter().flatten();
    blocks.filter_map(|b| item_of_block(kind, b)).collect()
}

/// Whether Claude had a summary from here on.
pub fn is_compact(item: &Item) -> bool {
    item.kind == Kind::Note && item.text.starts_with("Compacted: ")
}

/// Claude Code has replaced what was said with a summary.
fn compacted(line: &Value) -> Item {
    // The stream and the transcript spell it differently.
    let about = |stream: &str, transcript: &str| {
        let of_stream = &line["compact_metadata"][stream];
        let of_transcript = &line["compactMetadata"][transcript];
        of_stream.as_u64().or(of_transcript.as_u64())
    };
    let (before, after) = (
        about("pre_tokens", "preTokens"),
        about("post_tokens", "postTokens"),
    );
    let thousands = |n: u64| n.div_ceil(1000);
    let size = match before.zip(after) {
        Some((b, a)) if a < b => {
            format!(" ({}k tokens became {}k)", thousands(b), thousands(a))
        }
        _ => String::new(),
    };
    let text = format!(
        "Compacted: Claude now has a summary of what was said before this{size}. You can still read all of it."
    );
    Item::new(Kind::Note, "", text)
}

fn item_of_block(kind: Kind, b: &Value) -> Option<Item> {
    match b["type"].as_str()? {
        "text" => text_item(kind, b["text"].as_str()?),
        "tool_use" => {
            let name = b["name"].as_str().unwrap_or("tool");
            let text = describe_tool(name, &b["input"]);
            Some(Item::new(Kind::Tool, name, text).with_tool(&b["id"]))
        }
        "tool_result" => {
            let title = if b["is_error"] == true { "failed" } else { "" };
            let text = result_text(&b["content"]);
            Some(Item::new(Kind::Result, title, text.trim_end()).with_tool(&b["tool_use_id"]))
        }
        _ => None,
    }
}

fn text_item(kind: Kind, t: &str) -> Option<Item> {
    let t = t.trim();
    if t.starts_with("[Request interrupted by user") {
        return Some(Item::new(Kind::Note, "", "Interrupted"));
    }
    // What a command such as a change of model says when it has run.
    let said = t.strip_prefix("<local-command-stdout>");
    if let Some(said) = said.and_then(|t| t.strip_suffix("</local-command-stdout>")) {
        // The compact has a line of its own.
        let known = said.trim().is_empty() || said.starts_with("Compacted");
        return (!known).then(|| Item::new(Kind::Note, "", said.trim()));
    }
    // A command that was typed in a terminal.
    let part = |tag: &str| {
        let after = t.split_once(&format!("<{tag}>"))?.1;
        Some(after.split_once(&format!("</{tag}>"))?.0.trim())
    };
    if kind == Kind::User && t.starts_with("<command-") {
        let (name, args) = (part("command-name")?, part("command-args").unwrap_or(""));
        return Some(Item::new(kind, "", format!("{name} {args}").trim_end()));
    }
    // One that the person ran in a terminal with an exclamation mark, and what it printed. Neither is something they
    // said to Claude.
    if kind == Kind::User && t.starts_with("<bash-input>") {
        return Some(Item::new(Kind::Tool, "Bash", part("bash-input")?));
    }
    if kind == Kind::User && t.starts_with("<bash-stdout>") {
        let printed = [part("bash-stdout"), part("bash-stderr")];
        let printed = printed.into_iter().flatten().filter(|p| !p.is_empty());
        let printed: Vec<_> = printed.collect();
        return Some(Item::new(Kind::Result, "", printed.join("\n")));
    }
    let hidden = [
        "<system-reminder>",
        "<task-notification>",
        "<agent-message",
        "<cross-session-message",
    ];
    let hidden = hidden.iter().any(|h| t.starts_with(h));
    let own = kind == Kind::User && is_claude_codes(t);
    (!t.is_empty() && !hidden && !own).then(|| Item::new(kind, "", t))
}

/// Something that Claude Code adds for Claude in the person's place: a note after reading a picture, or a skill's
/// text. It is marked where it comes from, but not in conversations that were kept before the hub left it out.
pub fn is_claude_codes(text: &str) -> bool {
    let on_picture =
        |l: &str| l.starts_with("[Image: original ") && l.contains(" Multiply coordinates by ");
    text.starts_with("Base directory for this skill: ")
        || (!text.is_empty() && text.lines().all(on_picture))
}

/// What a tool call does, in full enough form to decide on: the command, or the change as a diff.
pub fn describe_tool(name: &str, input: &Value) -> String {
    let s = |k: &str| input[k].as_str().unwrap_or("");
    let signed =
        |sign: char, t: &str| -> String { t.lines().map(|l| format!("{sign}{l}\n")).collect() };
    match name {
        "Bash" | "PowerShell" => s("command").into(),
        "Read" => s("file_path").into(),
        "Edit" => format!(
            "{}\n{}{}",
            s("file_path"),
            signed('-', s("old_string")),
            signed('+', s("new_string"))
        ),
        "Write" => format!("{}\n{}", s("file_path"), signed('+', s("content"))),
        _ => serde_json::to_string_pretty(input).unwrap_or_default(),
    }
}

fn result_text(content: &Value) -> String {
    if let Some(s) = content.as_str() {
        return s.into();
    }
    let parts = content.as_array().into_iter().flatten();
    let parts: Vec<String> = parts
        .map(|b| match b["type"].as_str() {
            Some("text") => b["text"].as_str().unwrap_or("").into(),
            Some(t) => format!("[{t}]"),
            None => String::new(),
        })
        .collect();
    parts.join("\n")
}

/// A message as the person typed it. A transcript has a command in another form.
pub fn as_typed(said: String) -> String {
    match said.starts_with("<command-") {
        true => text_item(Kind::User, &said).map_or(said, |i| i.text),
        false => said,
    }
}

/// The text of a message to Claude, which is empty when it only has pictures. `None` for what a tool returned.
pub fn said_in(content: &Value) -> Option<String> {
    if let Some(text) = content.as_str() {
        return Some(text.into());
    }
    let blocks = content.as_array()?;
    let known = |b: &Value| b["type"] == "text" || b["type"] == "image";
    let texts = blocks.iter().filter_map(|b| b["text"].as_str());
    let texts: Vec<&str> = texts.collect();
    blocks.iter().all(known).then(|| texts.join("\n"))
}

/// When a line of a transcript was written.
fn time_of(line: &Value) -> u64 {
    let at = line["timestamp"].as_str().unwrap_or("");
    let at = chrono::DateTime::parse_from_rfc3339(at);
    at.map_or(0, |t| t.timestamp().try_into().unwrap_or(0))
}

/// A whole transcript. Lines that aren't JSON are skipped, since the last one may be half written.
pub fn read_transcript(from: impl BufRead) -> Vec<Item> {
    from.split(b'\n')
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_slice(&l).ok())
        .flat_map(|v: Value| {
            // What was said in the middle of a turn. The stream has it as any other message.
            let added = v["attachment"]["type"] == "queued_command";
            let mut items = match said_in(&v["attachment"]["prompt"]).filter(|_| added) {
                Some(said) => text_item(Kind::User, &said).into_iter().collect(),
                None => items_of(&v),
            };
            for i in &mut items {
                i.at = time_of(&v);
            }
            items
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const PICTURE: &str = "[Image: original 3000x2000, displayed at 2000x1333. Multiply coordinates by 1.50 to map to original image.]";

    #[test]
    fn a_note_on_a_picture_is_not_the_persons() {
        assert!(is_claude_codes(PICTURE));
        assert!(is_claude_codes(&format!("{PICTURE}\n{PICTURE}")));
        assert!(!is_claude_codes(&format!("{PICTURE}\nWhat is this?")));
        assert!(!is_claude_codes(""));
    }

    #[test]
    fn text_and_tool_call() {
        let got = items_of(&json!({"type":"assistant","message":{"content":[
            {"type":"text","text":" hi "},
            {"type":"tool_use","id":"t1","name":"Edit",
             "input":{"file_path":"a","old_string":"x","new_string":"y\nz"}}]}}));
        assert_eq!(got[0], Item::new(Kind::Assistant, "", "hi"));
        assert_eq!(got[1].text, "a\n-x\n+y\n+z\n");
        assert_eq!(got[1].tool_id, "t1");
    }

    #[test]
    fn failed_result_keeps_its_call() {
        let got = items_of(&json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","is_error":true,
             "content":[{"type":"text","text":"bad"},{"type":"image"}]}]}}));
        assert_eq!(got[0].title, "failed");
        assert_eq!(got[0].text, "bad\n[image]");
        assert_eq!(got[0].tool_id, "t1");
    }

    #[test]
    fn what_claude_code_says_itself_is_not_the_persons_or_claudes() {
        let user = |t: &str| json!({"type":"user","message":{"content":t}});
        for (line, item) in [
            (
                json!({"type":"assistant","is_api_error_message":true,"message":{"content":[{"type":"text","text":"API Error: 400"}]}}),
                Item::new(Kind::Error, "The turn failed", "API Error: 400"),
            ),
            (
                user("[Request interrupted by user for tool use]"),
                Item::new(Kind::Note, "", "Interrupted"),
            ),
            (
                user("<local-command-stdout>Set model to opus</local-command-stdout>"),
                Item::new(Kind::Note, "", "Set model to opus"),
            ),
        ] {
            assert_eq!(items_of(&line), [item]);
        }
    }

    #[test]
    fn leaves_out_what_is_not_the_conversation() {
        for hidden in [
            json!({"type":"assistant","parent_tool_use_id":"t","message":{"content":"x"}}),
            json!({"type":"user","isMeta":true,"message":{"content":"x"}}),
            json!({"type":"user","message":{"content":"<system-reminder>x</system-reminder>"}}),
            json!({"type":"user","isCompactSummary":true,"message":{"content":"x"}}),
            json!({"type":"user","message":{"content":"<task-notification>x</task-notification>"}}),
            json!({"type":"user","message":{"content":"<agent-message from=\"a\">x</agent-message>"}}),
            json!({"type":"user","message":{"content":"<cross-session-message from=\"a\">x</cross-session-message>"}}),
            // As Claude Code 2.1.358 writes it to the stream. In a transcript it has isMeta.
            json!({"type":"user","isSynthetic":true,"message":{"content":[{"type":"text","text":PICTURE}]}}),
            json!({"type":"system","subtype":"init"}),
        ] {
            assert_eq!(items_of(&hidden), vec![], "{hidden}");
        }
    }

    #[test]
    fn a_compact_is_told_once() {
        // As Claude Code 2.1.358 writes them, to the stream and to the transcript.
        let streamed = json!({"type":"system","subtype":"compact_boundary","compact_metadata":
            {"trigger":"auto","pre_tokens":167_007,"post_tokens":11_608}});
        let kept = json!({"type":"system","subtype":"compact_boundary","content":"Conversation compacted",
            "compactMetadata":{"trigger":"auto","preTokens":167_007,"postTokens":11_608}});
        let told = items_of(&streamed);
        assert_eq!(told[0].kind, Kind::Note);
        assert!(told[0].text.contains("(168k tokens became 12k)"));
        assert_eq!(items_of(&kept), told);
        // A short conversation can become longer.
        let short = json!({"type":"system","subtype":"compact_boundary","compact_metadata":
            {"pre_tokens":105,"post_tokens":2526}});
        assert!(!items_of(&short)[0].text.contains("tokens"));
        let after = json!({"type":"user","message":
            {"content":"<local-command-stdout>Compacted </local-command-stdout>"}});
        assert_eq!(items_of(&after), []);
    }

    #[test]
    fn a_question_is_not_the_persons_words() {
        let item = Item {
            asked: vec!["Which one?".into(), "Yes or\nno?".into()],
            ..Item::new(Kind::User, "", "Go.\n\nWhich one?\nA\n\nYes or\nno?\nno")
        };
        assert_eq!(item.own_words(), "Go.\n\nA\n\nno");
    }

    #[test]
    fn what_was_said_in_a_terminal() {
        // As Claude Code 2.1.358 writes them.
        let file = [
            r#"{"type":"user","message":{"content":"<command-name>/compact</command-name>\n   <command-message>compact</command-message>\n   <command-args></command-args>"}}"#,
            r#"{"type":"user","message":{"content":"<command-message>deliver</command-message>\n<command-name>/deliver</command-name>\n<command-args>12 now</command-args>"}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"in between"}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":[{"type":"image"},{"type":"text","text":"with this"}]}}"#,
        ];
        let said = ["/compact", "/deliver 12 now", "in between", "with this"];
        let got = read_transcript(file.join("\n").as_bytes());
        assert_eq!(got, said.map(|t| Item::new(Kind::User, "", t)));
    }

    #[test]
    fn what_a_command_printed_in_a_terminal_is_not_the_persons() {
        // As Claude Code 2.1.358 writes them.
        let file = [
            r#"{"type":"user","message":{"content":"<bash-input>cat a; ls /b</bash-input>"}}"#,
            r#"{"type":"user","message":{"content":"<bash-stdout>go ahead</bash-stdout><bash-stderr>no /b\n</bash-stderr>"}}"#,
        ];
        let got = read_transcript(file.join("\n").as_bytes());
        let ran = Item::new(Kind::Tool, "Bash", "cat a; ls /b");
        let printed = Item::new(Kind::Result, "", "go ahead\nno /b");
        assert_eq!(got, [ran, printed]);
    }

    #[test]
    fn a_transcript_tells_when() {
        let file = r#"{"type":"user","timestamp":"2026-12-30T23:28:23.184Z","message":{"content":"one"}}
{"type":"user","timestamp":"soon","message":{"content":"two"}}"#;
        let got = read_transcript(file.as_bytes());
        assert_eq!([got[0].at, got[1].at], [1_798_673_303, 0]);
        let kept = serde_json::to_string(&got[1]).unwrap();
        assert!(!kept.contains("at\""), "{kept}");
        assert_eq!(serde_json::from_str::<Item>(&kept).unwrap(), got[1]);
    }

    #[test]
    fn transcript_with_a_half_written_line() {
        let file = "{\"type\":\"user\",\"message\":{\"content\":\"one\"}}\n\n{\"type\":\"us";
        let got = read_transcript(file.as_bytes());
        assert_eq!(got, vec![Item::new(Kind::User, "", "one")]);
    }
}
