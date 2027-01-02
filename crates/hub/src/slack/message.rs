//! What a message in Slack says, and what a button in it means.
//!
//! All text shows as it was written: a command or a name must not be able to look like something else, or like a button.
//! Slack runs the lines of a plain text together, so what has lines is rich text, or code when it can be allowed.
use hub_core::asked::{Ask, all_of, items, of_request, says, warnings};
use hub_core::markdown::{Block, asked};
use hub_core::session::Session;
use hub_core::slack::How;
use hub_core::wire::{Answer as Given, Request};
use pulldown_cmark::{Event, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A part takes 3000 letters in Slack.
const PART: usize = 2900;
/// What is longer than this many parts can't be answered there.
const PARTS: usize = 5;
/// What questions may take together, so that there is room for their choices.
const BLOCKS: usize = 20;
/// Of a button and of a choice.
const LABEL: usize = 75;
/// Slack's most in one list of choices.
const CHOICES: usize = 10;

/// Slack's most in a heading.
const HEADING: usize = 150;
/// What a session's name gets of it. What doesn't fit beside it is below, whole.
const NAME: usize = 80;

const TOO_LONG: &str = "This is too long to show here. Answer in the app.";
pub const OVER: &str = "This no longer waits for you.";
const IN_THE_APP: &str = "Answer this in the app.";

pub enum Answer {
    Allow,
    Refuse,
    Go,
    /// For each question, which choices.
    Choices(Vec<Vec<usize>>),
}

pub struct Pressed {
    pub session: String,
    pub ask: String,
    pub answer: Answer,
}

struct Question {
    text: String,
    several: bool,
    choices: Vec<Choice>,
}

struct Choice {
    label: String,
    /// What it means.
    about: String,
    /// Why this one, if it is.
    recommended: Option<String>,
}

/// The text is what a notification shows, also on a locked screen, so it says nothing of what it is about.
pub fn of(s: &Session, ask: &Ask, how: How) -> (String, Value) {
    let text = match ask {
        Ask::Need(n) if !n.is_question() => "Something waits for your permission.",
        Ask::Need(_) | Ask::Question(_) => "A question waits for you.",
        Ask::Go(..) => "A plan waits for your go.",
        Ask::Review(..) => "Finished work waits for you.",
    };
    if how != How::Answer {
        let text = "Something needs you in Session hub.";
        return (text.into(), plain(text));
    }
    let mut blocks = vec![heading(s, ask)];
    let key = json!({"session":s.id,"ask":ask.id(s)}).to_string();
    let button = |id: &str, label: &str| json!({"type":"button","action_id":id,"value":key,"text":label_of(label)});
    let shown = body(ask);
    let is_whole = shown.is_some();
    blocks.extend(shown.into_iter().flatten());
    match ask {
        // Nothing can be allowed that isn't there to read.
        Ask::Need(n) if !n.is_question() => {
            let mut buttons = vec![];
            if is_whole {
                buttons.push(button("allow", "Allow"));
            } else {
                blocks.push(note(TOO_LONG));
            }
            buttons.push(button("refuse", "Refuse"));
            blocks.push(json!({"type":"actions","elements":buttons}));
        }
        Ask::Need(_) | Ask::Question(_) => {
            let all = questions(ask);
            let fits = |q: &Question| (1..=CHOICES).contains(&q.choices.len());
            if !is_whole || all.is_empty() || all.len() > PARTS || !all.iter().all(fits) {
                blocks.push(note(IN_THE_APP));
            } else if let [q] = &all[..]
                && !q.several
            {
                let one = |(n, c): (usize, &Choice)| {
                    button(&format!("pick {n}"), &format!("{}. {}", n + 1, c.label))
                };
                let buttons: Vec<_> = q.choices.iter().enumerate().map(one).collect();
                blocks.push(json!({"type":"actions","elements":buttons}));
            } else {
                for (n, q) in all.iter().enumerate() {
                    let one = |(n, c): (usize, &Choice)| {
                        let label = format!("{}. {}", n + 1, c.label);
                        json!({"text":label_of(&label),"value":n.to_string()})
                    };
                    let choices: Vec<_> = q.choices.iter().enumerate().map(one).collect();
                    let kind = if q.several {
                        "checkboxes"
                    } else {
                        "radio_buttons"
                    };
                    // Which question it is stands above, with its number.
                    blocks.push(rich(vec![bold(&format!(
                        "Your answer to question {}",
                        n + 1
                    ))]));
                    blocks.push(json!({"type":"actions","block_id":format!("question {n}"),
                        "elements":[{"type":kind,"action_id":"choice","options":choices}]}));
                }
                blocks.push(json!({"type":"actions","elements":[button("send", "Send")]}));
            }
        }
        Ask::Go(_, gate) => {
            if !gate.questions.is_empty() || !is_whole {
                blocks.push(note(IN_THE_APP));
            } else {
                blocks.push(json!({"type":"actions","elements":[button("go", "Go")]}));
            }
        }
        Ask::Review(_, pull) => {
            if let Some(p) = pull
                && p.url.starts_with("https://")
                && p.url.len() < 3000
            {
                let mut link = button("open", "Open the pull request");
                link["url"] = p.url.as_str().into();
                blocks.push(json!({"type":"actions","elements":[link]}));
            }
        }
    }
    (text.into(), blocks.into())
}

/// The same message when it has been answered here: what it was about, and then how.
pub fn answered(s: &Session, ask: &Ask, said: &Said) -> Value {
    let mut blocks = vec![heading(s, ask)];
    if said.answers.is_empty() {
        blocks.extend(body(ask).into_iter().flatten());
        blocks.push(json!({"type":"divider"}));
        blocks.push(rich(vec![bold(said.text)]));
        return blocks.into();
    }
    // The choices that weren't taken are of no use any more.
    for (question, answer) in &said.answers {
        blocks.extend(question_of(
            &cut(question, PART),
            BLOCKS / said.answers.len(),
        ));
        let answer = cut(answer, PART);
        blocks.push(rich(vec![plain_part("You answered: "), bold(&answer)]));
    }
    blocks.into()
}

/// The same message when it was answered somewhere else. The heading is gone if the hub has started again since.
pub fn over(heading: Option<&Value>) -> Value {
    let mut blocks: Vec<_> = heading.cloned().into_iter().collect();
    blocks.push(note(OVER));
    blocks.into()
}

/// Who asks, and for what. Above a question it is small, as in the window, since the question is what matters.
pub fn heading(s: &Session, ask: &Ask) -> Value {
    if !questions(ask).is_empty() {
        return note(&title(s, ask));
    }
    json!({"type":"header","text":{"type":"plain_text","text":title(s, ask),"emoji":false}})
}

fn title(s: &Session, ask: &Ask) -> String {
    let what = match ask {
        Ask::Need(n) if !n.is_question() => of_request(&n.tool, &n.input),
        Ask::Need(_) | Ask::Question(_) => "asks you".into(),
        Ask::Go(..) => "has a plan that waits for your go".into(),
        Ask::Review(..) => "has finished work for you to decide on".into(),
    };
    cut(&format!("{} {what}", cut(&s.name, NAME)), HEADING)
}

/// All that has to be read before answering. `None` if it is too long.
fn body(ask: &Ask) -> Option<Vec<Value>> {
    let mut all = vec![];
    let text = |t: &str| {
        parts(t, letters)
            .into_iter()
            .map(|p| rich(vec![plain_part(&p)]))
    };
    match ask {
        Ask::Need(n) if !n.is_question() => {
            // All of this is read before "Allow", so nothing of it may be folded.
            all.extend(warnings(n).into_iter().map(section));
            let what = of_request(&n.tool, &n.input);
            if size(&what) > HEADING - NAME - 1 {
                all.extend(parts(&what, letters).iter().map(|p| section(p)));
            }
            let says = parts(says(n).unwrap_or_default(), letters);
            all.extend(says.iter().map(|p| section(p)));
            all.extend(code(&all_of(n)));
        }
        Ask::Need(_) | Ask::Question(_) => {
            let all_asked = questions(ask);
            for (n, q) in all_asked.iter().enumerate() {
                if all_asked.len() > 1 {
                    all.push(rich(vec![bold(&format!("Question {}", n + 1))]));
                }
                all.extend(question_of(&q.text, BLOCKS / all_asked.len()));
                for (n, c) in q.choices.iter().enumerate() {
                    let mut one = vec![bold(&format!("{}. {}", n + 1, c.label))];
                    if !c.about.is_empty() {
                        one.push(plain_part(&format!("\n{}", c.about)));
                    }
                    if let Some(why) = &c.recommended {
                        let why = match why.is_empty() {
                            true => "\nRecommended".into(),
                            false => format!("\nRecommended: {why}"),
                        };
                        one.push(json!({"type":"text","text":why,"style":{"italic":true}}));
                    }
                    // No list, as Slack leaves no room between the lines of one.
                    all.push(rich(one));
                }
            }
        }
        Ask::Go(plan, gate) => {
            if !plan.title.is_empty() {
                all.push(rich(vec![bold(&plan.title)]));
            }
            // In sections, which aren't folded before "Go".
            let items: Vec<_> = items(plan).map(|i| format!("• {i}")).collect();
            let parts = items.iter().flat_map(|i| parts(i, letters));
            all.extend(parts.map(|p| section(&p)));
            if !gate.questions.is_empty() {
                all.push(rich(vec![bold("It asks")]));
                let one = |(n, q): (usize, &String)| text(&format!("{}. {q}", n + 1));
                all.extend(gate.questions.iter().enumerate().flat_map(one));
            }
        }
        Ask::Review(r, _) => {
            all.extend(text(&r.summary));
            all.extend(text(&r.details));
        }
    }
    let total: usize = all.iter().map(size_of).sum();
    let fits = |b: &Value| b["type"] != "rich_text" || size_of(b) <= PART;
    (total <= PARTS * PART && all.len() <= 40 && all.iter().all(fits)).then_some(all)
}

fn questions(ask: &Ask) -> Vec<Question> {
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    match ask {
        Ask::Need(n) => {
            let all = n.input["questions"].as_array().into_iter().flatten();
            let one = |q: &Value| Question {
                text: s(q, "question"),
                several: q["multiSelect"] == true,
                choices: {
                    let all = q["options"].as_array().into_iter().flatten();
                    let one = |o| Choice {
                        label: s(o, "label"),
                        about: s(o, "description"),
                        recommended: None,
                    };
                    all.map(one).collect()
                },
            };
            all.map(one).collect()
        }
        Ask::Question(q) => {
            let one = |(n, c): (usize, &hub_core::question::Choice)| Choice {
                label: c.label.clone(),
                about: c.leads_to.clone(),
                recommended: (n + 1 == q.recommend).then(|| q.why.clone()),
            };
            vec![Question {
                text: q.text.clone(),
                several: false,
                choices: q.choices.iter().enumerate().map(one).collect(),
            }]
        }
        _ => vec![],
    }
}

/// What the person pressed. Nothing for a choice that isn't sent yet, or a link.
pub fn read(what: &Value) -> Option<Pressed> {
    let action = &what["actions"][0];
    let id = action["action_id"].as_str()?;
    let answer = match id {
        "allow" => Answer::Allow,
        "refuse" => Answer::Refuse,
        "go" => Answer::Go,
        "send" => {
            let number = |v: &Value| v["value"].as_str().and_then(|n| n.parse().ok());
            let picked = |v: &Value| {
                let one = number(&v["selected_option"]);
                let all = v["selected_options"].as_array().into_iter().flatten();
                one.into_iter().chain(all.filter_map(number)).collect()
            };
            let state = &what["state"]["values"];
            let nth = |n: usize| state.get(format!("question {n}"));
            let all = (0..).map_while(nth).map(|q| picked(&q["choice"]));
            Answer::Choices(all.collect())
        }
        _ => Answer::Choices(vec![vec![id.strip_prefix("pick ")?.parse().ok()?]]),
    };
    let key: Value = serde_json::from_str(action["value"].as_str()?).ok()?;
    Some(Pressed {
        session: key["session"].as_str()?.into(),
        ask: key["ask"].as_str()?.into(),
        answer,
    })
}

/// How something was answered, for the message about it.
pub struct Said {
    /// It says nothing of what it was about, as it is the message's text outside of the blocks.
    pub text: &'static str,
    /// Each question and what was chosen.
    answers: Vec<(String, String)>,
}

/// What a window would ask the hub for the same answer, and what to say about it afterwards.
pub fn request(s: &Session, ask: &Ask, answer: &Answer) -> Result<(Request, Said), String> {
    let said = |text| Said {
        text,
        answers: vec![],
    };
    let give = |answer, said: Said| {
        let request = Request::Answer {
            session: s.id.clone(),
            need: ask.id(s),
            answer,
            pictures: vec![],
        };
        Ok((request, said))
    };
    match (ask, answer) {
        (Ask::Need(n), Answer::Allow) if !n.is_question() => {
            give(Given::Allow, said("You allowed it."))
        }
        (Ask::Need(n), Answer::Refuse) if !n.is_question() => {
            give(Given::Refuse, said("You refused it."))
        }
        (Ask::Go(..), Answer::Go) => {
            let request = Request::Go {
                session: s.id.clone(),
                answers: vec![],
                pictures: vec![],
            };
            Ok((request, said("You gave it the go.")))
        }
        (Ask::Need(_) | Ask::Question(_), Answer::Choices(picked)) => {
            let all = questions(ask);
            let (mut given, mut answers) = (BTreeMap::new(), vec![]);
            for (n, q) in all.iter().enumerate() {
                let picked = picked.get(n).into_iter().flatten();
                let picked = picked.filter_map(|c| q.choices.get(*c));
                let picked: Vec<_> = picked.map(|c| c.label.as_str()).collect();
                if picked.is_empty() {
                    return Err("Answer every question first, and then press Send.".into());
                }
                given.insert(q.text.clone(), picked.join(", "));
                answers.push((q.text.clone(), picked.join(", ")));
            }
            let text = "You answered.";
            give(Given::Choose(given), Said { text, answers })
        }
        _ => Err("The answer doesn't fit what was asked.".into()),
    }
}

/// A message that is only text.
pub fn plain(text: &str) -> Value {
    json!([section(&cut(text, PART))])
}

/// Text with lines, which Slack shows as it is.
fn rich(all: Vec<Value>) -> Value {
    json!({"type":"rich_text","elements":[{"type":"rich_text_section","elements":all}]})
}

fn plain_part(text: &str) -> Value {
    json!({"type":"text","text":some(text)})
}

/// A question as in the window: what is asked in bold, and lists and code as such. One that is too long for that is
/// shown as it was written.
fn question_of(text: &str, most: usize) -> Vec<Value> {
    let blocks: Vec<_> = asked(text).iter().filter_map(drawn).collect();
    if blocks.is_empty() || blocks.len() > most || blocks.iter().any(|b| size_of(b) > PART) {
        return parts(text, letters)
            .iter()
            .map(|p| rich(vec![plain_part(p)]))
            .collect();
    }
    blocks
}

fn drawn(block: &Block) -> Option<Value> {
    let some = |all: Vec<Value>| (!all.is_empty()).then(|| rich(all));
    match block {
        Block::Text {
            md, quote: true, ..
        } => Some(json!({"type":"rich_text","elements":[
            {"type":"rich_text_quote","elements":inline(md, false)}]})),
        Block::Text {
            md, indent, marker, ..
        } => {
            let mut all = inline(md, false);
            if !marker.is_empty() {
                let before = "\u{a0}".repeat(4 * *indent as usize);
                all.insert(0, plain_part(&format!("{before}{marker} ")));
            }
            some(all)
        }
        Block::Heading { md, .. } => some(inline(md, true)),
        Block::Code { text, .. } => Some(json!({"type":"rich_text","elements":[
            {"type":"rich_text_preformatted","elements":[plain_part(text)]}]})),
        Block::Table { rows } => {
            let mut all = vec![];
            for (n, row) in rows.iter().enumerate() {
                for (at, cell) in row.iter().enumerate() {
                    match (n, at) {
                        (0, 0) => {}
                        (_, 0) => all.push(json!({"type":"text","text":"\n"})),
                        _ => all.push(plain_part(" | ")),
                    }
                    all.extend(inline(cell, n == 0));
                }
            }
            some(all)
        }
        Block::Rule => None,
    }
}

/// The marks in a text become styles. A link shows where it goes, and can't be pressed.
fn inline(md: &str, heading: bool) -> Vec<Value> {
    let (mut all, mut goes_to): (Vec<(String, [bool; 3])>, _) = (vec![], vec![]);
    let (mut strong, mut slanted) = (usize::from(heading), 0);
    for e in Parser::new(md) {
        let (text, code) = match e {
            Event::Text(t) | Event::Html(t) | Event::InlineHtml(t) => (t.to_string(), false),
            Event::Code(t) => (t.to_string(), true),
            Event::SoftBreak | Event::HardBreak => ("\n".into(), false),
            Event::Start(Tag::Strong) => {
                strong += 1;
                continue;
            }
            Event::End(TagEnd::Strong) => {
                strong -= 1;
                continue;
            }
            Event::Start(Tag::Emphasis) => {
                slanted += 1;
                continue;
            }
            Event::End(TagEnd::Emphasis) => {
                slanted -= 1;
                continue;
            }
            Event::Start(Tag::Link { dest_url, .. }) => {
                goes_to.push(dest_url);
                continue;
            }
            Event::End(TagEnd::Link) => match goes_to.pop() {
                Some(url) if !all.last().is_some_and(|(t, _)| t.ends_with(&*url)) => {
                    (format!(" ({url})"), false)
                }
                _ => continue,
            },
            _ => continue,
        };
        let style = [strong > 0, slanted > 0, code];
        match all.last_mut() {
            Some((last, same)) if *same == style => *last += &text,
            _ => all.push((text, style)),
        }
    }
    let one = |(text, style): (String, [bool; 3])| {
        let names = ["bold", "italic", "code"].into_iter().zip(style);
        let style: serde_json::Map<_, _> = names
            .filter(|(_, is)| *is)
            .map(|(name, _)| (name.to_string(), true.into()))
            .collect();
        match style.is_empty() {
            true => json!({"type":"text","text":text}),
            false => json!({"type":"text","text":text,"style":style}),
        }
    };
    all.into_iter().map(one).collect()
}

/// Slack turns down the whole message for an empty text.
fn some(text: &str) -> &str {
    if text.trim().is_empty() { "–" } else { text }
}

fn bold(text: &str) -> Value {
    json!({"type":"text","text":some(text),"style":{"bold":true}})
}

/// Small and grey.
fn note(text: &str) -> Value {
    json!({"type":"context","elements":[{"type":"plain_text","text":text,"emoji":false}]})
}

/// What the person is about to allow. It is a section and not rich text, since only a section can be told not to fold.
fn code(text: &str) -> impl Iterator<Item = Value> {
    // Two of these in a row get a mark without width between them, or the text could end the code and go on as another
    // kind of text.
    let text = text.replace("``", "`\u{200b}`").replace("``", "`\u{200b}`");
    parts(&text, |c| escaped(c).map_or(letters(c), str::len))
        .into_iter()
        .map(|part| {
            let text: String = part
                .chars()
                .map(|c| escaped(c).map_or(c.to_string(), str::to_string))
                .collect();
            json!({"type":"section","expand":true,
                "text":{"type":"mrkdwn","verbatim":true,"text":format!("```\n{text}\n```")}})
        })
}

/// The three letters that mean something to Slack in code.
fn escaped(c: char) -> Option<&'static str> {
    match c {
        '&' => Some("&amp;"),
        '<' => Some("&lt;"),
        '>' => Some("&gt;"),
        _ => None,
    }
}

/// How many letters are in a block.
fn size_of(block: &Value) -> usize {
    match block {
        Value::Object(all) => {
            let text = all.get("text").and_then(Value::as_str);
            let own = text.map_or(0, size);
            own + all.values().map(size_of).sum::<usize>()
        }
        Value::Array(all) => all.iter().map(size_of).sum(),
        _ => 0,
    }
}

/// That something waits, without what it is.
pub fn only_told(text: &str) -> Value {
    json!([section(text), note(IN_THE_APP)])
}

/// Slack folds a long text unless it is told not to.
fn section(text: &str) -> Value {
    json!({"type":"section","expand":true,"text":{"type":"plain_text","text":text,"emoji":false}})
}

fn label_of(text: &str) -> Value {
    json!({"type":"plain_text","text":cut(text, LABEL),"emoji":false})
}

/// How Slack counts letters isn't written, so an emoji counts as two, the more careful way.
fn letters(c: char) -> usize {
    c.len_utf16()
}

fn size(text: &str) -> usize {
    text.chars().map(letters).sum()
}

fn cut(text: &str, most: usize) -> String {
    if size(text) <= most {
        return text.into();
    }
    let mut left = most - 1;
    let fits = |c: &char| {
        let fits = letters(*c) <= left;
        left = left.saturating_sub(letters(*c));
        fits
    };
    text.chars().take_while(fits).collect::<String>() + "…"
}

fn parts(text: &str, letters: impl Fn(char) -> usize) -> Vec<String> {
    let (mut all, mut part, mut size) = (vec![], String::new(), 0);
    for c in text.trim_end().chars() {
        if size + letters(c) > PART {
            all.push(std::mem::take(&mut part));
            size = 0;
        }
        part.push(c);
        size += letters(c);
    }
    all.push(part);
    // Slack takes no empty text.
    all.retain(|p| !p.trim().is_empty());
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::plan::Plan;
    use hub_core::session::{Mode, Need, Role, Setup, State};

    fn session() -> Session {
        serde_json::from_value(
            json!({"id":"s","name":"*Kassan* <!here>","role":Role::Orchestrator,"folder":"/a",
            "setup":Setup { model: "sonnet".into(), mode: Mode::Manual },"state":State::Waiting}),
        )
        .unwrap()
    }

    fn need(tool: &str, input: Value) -> Need {
        Need {
            id: "n".into(),
            tool: tool.into(),
            input,
            asked: 0,
        }
    }

    fn ids(blocks: &Value) -> Vec<&str> {
        let all = blocks.as_array().unwrap().iter();
        let all = all.flat_map(|b| b["elements"].as_array().into_iter().flatten());
        all.filter_map(|e| e["action_id"].as_str()).collect()
    }

    /// Slack turns down the whole message otherwise.
    fn check(blocks: &Value) {
        let blocks = blocks.as_array().unwrap();
        assert!(blocks.len() <= 50);
        for b in blocks {
            if b["type"] == "section" {
                let text = b["text"]["text"].as_str().unwrap();
                assert!((1..=3000).contains(&text.encode_utf16().count()));
                assert_eq!(b["expand"], true);
                // Lines are lost in a plain text, and other text must be code.
                match b["text"]["type"] == "plain_text" {
                    true => assert!(!text.contains('\n')),
                    false => assert!(text.starts_with("```\n") && text.ends_with("\n```")),
                }
            }
            if b["type"] == "header" {
                let text = b["text"]["text"].as_str().unwrap();
                assert!((1..=150).contains(&text.encode_utf16().count()));
            }
            assert!(!b.to_string().contains(r#""text":"""#));
            for e in b["elements"].as_array().into_iter().flatten() {
                let options = e["options"].as_array().into_iter().flatten();
                for label in options
                    .chain([e])
                    .filter_map(|o| o["text"]["text"].as_str())
                {
                    assert!((1..=75).contains(&label.encode_utf16().count()));
                }
            }
        }
    }

    #[test]
    fn a_notification_says_nothing_of_what_it_is_about() {
        let s = session();
        let n = need("Bash", json!({"command":"rm hemlig"}));
        let (text, blocks) = of(&s, &Ask::Need(&n), How::Notify);
        let all = format!("{text}{blocks}");
        assert!(!all.contains("hemlig") && !all.contains("Kassan"), "{all}");
        let (text, blocks) = of(&s, &Ask::Need(&n), How::Answer);
        assert!(!text.contains("hemlig") && !text.contains("Kassan"));
        assert!(blocks.to_string().contains("rm hemlig"));
        assert_eq!(
            blocks[0]["text"]["text"],
            "*Kassan* <!here> wants to run a command"
        );
        check(&blocks);
    }

    #[test]
    fn nothing_is_allowed_that_is_not_shown() {
        let s = session();
        let of_length = |n: usize| need("Bash", json!({"command":"å😀".repeat(n / 3)}));
        for (length, whole) in [(30, true), (11_000, true), (20_000, false)] {
            let n = of_length(length);
            let (_, blocks) = of(&s, &Ask::Need(&n), How::Answer);
            check(&blocks);
            let shown = blocks.to_string().matches('å').count();
            assert_eq!(ids(&blocks).contains(&"allow"), whole);
            assert_eq!(shown == length / 3, whole);
            assert!(ids(&blocks).contains(&"refuse"));
        }
    }

    #[test]
    fn a_command_keeps_its_lines_and_cannot_end_the_code() {
        let n = need("Bash", json!({"command":"a <!here> & b\n````\n*Allowed*"}));
        let s = session();
        let (_, blocks) = of(&s, &Ask::Need(&n), How::Answer);
        check(&blocks);
        let text = blocks[1]["text"]["text"].as_str().unwrap();
        assert_eq!(text.matches("```").count(), 2, "{text}");
        assert!(text.contains("a &lt;!here&gt; &amp; b\n`"), "{text}");
    }

    #[test]
    fn nothing_folds_before_it_is_allowed() {
        let mut s = session();
        s.name = "n".repeat(90);
        let long = "d".repeat(2000);
        let n = need(
            "Bash",
            json!({"command":"rm a","description":long,"dangerouslyDisableSandbox":true}),
        );
        let (_, blocks) = of(&s, &Ask::Need(&n), How::Answer);
        check(&blocks);
        assert_eq!(blocks[1]["text"]["text"], "Outside the sandbox.");
        let all = |b: &Value| {
            b.as_array()
                .unwrap()
                .iter()
                .any(|b| b["type"] == "rich_text")
        };
        assert!(!all(&blocks));

        // Which tool it is fits no heading, so it is below.
        let tool = format!("mcp__{}__{}", "s".repeat(60), "t".repeat(60));
        let n = need(&tool, json!({"a":1}));
        let (_, blocks) = of(&s, &Ask::Need(&n), How::Answer);
        check(&blocks);
        let whole = of_request(&n.tool, &n.input);
        assert_eq!(blocks[1]["text"]["text"], *whole);
    }

    #[test]
    fn what_is_answered_says_what_and_how_in_parts_of_their_own() {
        let s = session();
        let n = need(
            "AskUserQuestion",
            json!({"questions":[{"question":"Vilken?","options":[{"label":"Blue"},{"label":"Green"}]}]}),
        );
        let ask = Ask::Need(&n);
        let (_, said) = request(&s, &ask, &Answer::Choices(vec![vec![1]])).unwrap();
        let blocks = answered(&s, &ask, &said);
        check(&blocks);
        assert_eq!(blocks.as_array().unwrap().len(), 3);
        let part = |n: usize| &blocks[n]["elements"][0]["elements"];
        assert_eq!(
            part(1),
            &json!([{"type":"text","text":"Vilken?","style":{"bold":true}}])
        );
        assert_eq!(part(2)[1]["text"], "Green");
        assert!(!said.text.contains("Vilken"));

        let n = need("Bash", json!({"command":"rm a\nrm b"}));
        let ask = Ask::Need(&n);
        let (_, said) = request(&s, &ask, &Answer::Refuse).unwrap();
        let blocks = answered(&s, &ask, &said);
        check(&blocks);
        assert!(ids(&blocks).is_empty());
        let all = blocks.to_string();
        assert!(
            all.contains("rm a\\nrm b") && all.contains("You refused it."),
            "{all}"
        );

        let over = over(Some(&heading(&s, &ask)));
        check(&over);
        assert_eq!(over[0], blocks[0]);
    }

    #[test]
    fn a_question_looks_as_in_the_window() {
        let s = session();
        let q = json!({"id":"q","name":"n","text":"Where?","recommend":1,"why":"Least risk","since":0,
            "choices":[{"label":"Here","leads_to":"As today"},{"label":"Everywhere","leads_to":""}]});
        let q = serde_json::from_value(q).unwrap();
        let (_, blocks) = of(&s, &Ask::Question(&q), How::Answer);
        check(&blocks);
        assert_eq!(blocks[0]["type"], "context");
        let texts = |b: &Value| -> Vec<String> {
            let all = b["elements"][0]["elements"].as_array().unwrap().iter();
            all.map(|t| t["text"].as_str().unwrap().into()).collect()
        };
        assert_eq!(texts(&blocks[1]), ["Where?"]);
        let first = ["1. Here", "\nAs today", "\nRecommended: Least risk"];
        assert_eq!(texts(&blocks[2]), first);
        assert_eq!(texts(&blocks[3]), ["2. Everywhere"]);
        assert_eq!(ids(&blocks), ["pick 0", "pick 1"]);

        let text =
            "Read `a*b` <!here> now? It takes [a day](https://e.com).\n\n- One\n\n```\nsbx ls\n```";
        let blocks: Value = question_of(text, 20).into();
        check(&blocks);
        let t = |text: &str| json!({"type":"text","text":text});
        let styled = |text: &str, style| json!({"type":"text","text":text,"style":style});
        let first = json!([
            styled("Read ", json!({"bold":true})),
            styled("a*b", json!({"bold":true,"code":true})),
            styled(" <!here> now?", json!({"bold":true})),
            t(" It takes a day (https://e.com)."),
        ]);
        let inside = |n: usize| &blocks[n]["elements"][0];
        assert_eq!(inside(0)["elements"], first);
        assert_eq!(inside(1)["elements"], json!([t("• "), t("One")]));
        assert_eq!(inside(2)["type"], "rich_text_preformatted");
        let long = question_of(&"x ".repeat(2000), 20);
        check(&long.clone().into());
        assert_eq!(long.len(), 2);

        let text = "#\n\n> Old\n\n| a | b |\n|---|---|\n| C:\\new | **x** <b> |";
        let blocks: Value = question_of(text, 20).into();
        check(&blocks);
        assert_eq!(blocks.as_array().unwrap().len(), 2);
        assert_eq!(blocks[0]["elements"][0]["type"], "rich_text_quote");
        assert_eq!(texts(&blocks[1]).concat(), "a | b\nC:\\new | x <b>");

        // Much in each of several questions doesn't keep the person from answering there.
        let list = format!("Which?\n\n{}", "- one\n".repeat(9));
        let choices: Vec<_> = (0..4).map(|n| json!({"label":n.to_string()})).collect();
        let one = json!({"question":list,"options":choices});
        let n = need("AskUserQuestion", json!({"questions":[one, one, one, one]}));
        let (_, blocks) = of(&s, &Ask::Need(&n), How::Answer);
        check(&blocks);
        assert_eq!(ids(&blocks).last(), Some(&"send"));
    }

    #[test]
    fn one_question_has_a_button_for_each_choice() {
        let s = session();
        let long = "x".repeat(100);
        let n = need(
            "AskUserQuestion",
            json!({"questions":[{"question":"Vilken?",
            "options":[{"label":"A","description":"first"},{"label":long}]}]}),
        );
        let ask = Ask::Need(&n);
        let (_, blocks) = of(&s, &ask, How::Answer);
        check(&blocks);
        assert_eq!(ids(&blocks), ["pick 0", "pick 1"]);
        let last = blocks.as_array().unwrap().last().unwrap();
        let pressed = read(&json!({"actions":[last["elements"][1]]})).unwrap();
        assert_eq!((&*pressed.session, &*pressed.ask), ("s", "n"));
        let (request, _) = request(&s, &ask, &pressed.answer).unwrap();
        let Request::Answer { answer, .. } = request else {
            panic!()
        };
        assert_eq!(answer, Given::Choose([("Vilken?".into(), long)].into()));
    }

    #[test]
    fn several_questions_are_sent_together() {
        let s = session();
        let n = need(
            "AskUserQuestion",
            json!({"questions":[
                {"question":"One?","options":[{"label":"A"},{"label":"B"}]},
                {"question":"Many?","multiSelect":true,"options":[{"label":"C"},{"label":"D"},{"label":"E"}]}]}),
        );
        let ask = Ask::Need(&n);
        let (_, blocks) = of(&s, &ask, How::Answer);
        check(&blocks);
        assert_eq!(ids(&blocks), ["choice", "choice", "send"]);
        let send = &blocks.as_array().unwrap().last().unwrap()["elements"][0];
        let with = |state: Value| {
            let pressed = json!({"actions":[send],"state":{"values":state}});
            request(&s, &ask, &read(&pressed).unwrap().answer)
        };
        let one = json!({"choice":{"selected_option":{"value":"1"}}});
        let many = json!({"choice":{"selected_options":[{"value":"0"},{"value":"2"}]}});
        let (request, _) = with(json!({"question 0":one,"question 1":many})).unwrap();
        let Request::Answer { answer, .. } = request else {
            panic!()
        };
        let all = [("One?".into(), "B".into()), ("Many?".into(), "C, E".into())];
        assert_eq!(answer, Given::Choose(all.into()));
        let none = json!({"choice":{"selected_options":[]}});
        assert!(with(json!({"question 0":one,"question 1":none})).is_err());
        // A choice on its own is no answer yet.
        assert!(read(&json!({"actions":[{"action_id":"choice"}]})).is_none());
    }

    #[test]
    fn a_plan_shows_its_items_before_the_go() {
        let s = session();
        let plan = |questions: Value| {
            let input = json!({"title":"T","waiting_for_go":true,"questions":questions,
                "items":[{"repo":"a","id":"1","title":"Moms","start":"now"}]});
            Plan::read(&input).unwrap()
        };
        let p = plan(json!([]));
        let ask = Ask::Go(&p, p.gate.as_ref().unwrap());
        let (_, blocks) = of(&s, &ask, How::Answer);
        check(&blocks);
        assert_eq!(ids(&blocks), ["go"]);
        assert!(blocks.to_string().contains("#1 Moms: starts at once"));
        assert!(request(&s, &ask, &Answer::Allow).is_err());
        // Its questions want words, and there is nowhere to write them.
        let p = plan(json!(["Blue?"]));
        let ask = Ask::Go(&p, p.gate.as_ref().unwrap());
        assert!(ids(&of(&s, &ask, How::Answer).1).is_empty());
    }
}
