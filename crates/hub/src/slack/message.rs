//! What a message in Slack says, and what a button in it means.
//!
//! All text is plain: a command or a name must not be able to look like something else, or like a button.
use hub_core::asked::{Ask, about, all_of, items, of_request};
use hub_core::session::Session;
use hub_core::slack::How;
use hub_core::wire::{Answer as Given, Request};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A part takes 3000 letters in Slack.
const PART: usize = 2900;
/// What is longer than this many parts can't be answered there.
const PARTS: usize = 5;
/// Of a button and of a choice.
const LABEL: usize = 75;
/// Slack's most in one list of choices.
const CHOICES: usize = 10;

const TOO_LONG: &str = "This is too long to show here. Answer in the app.";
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
    /// What it is called, and what it means.
    choices: Vec<(String, String)>,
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
    let mut blocks = vec![section(&title(s, ask))];
    let key = json!({"session":s.id,"ask":ask.id(s)}).to_string();
    let button = |id: &str, label: &str| json!({"type":"button","action_id":id,"value":key,"text":label_of(label)});
    let shown = body(ask);
    let is_whole = shown.is_some();
    blocks.extend(shown.into_iter().flatten().map(|p| section(&p)));
    match ask {
        // Nothing can be allowed that isn't there to read.
        Ask::Need(n) if !n.is_question() => {
            let mut buttons = vec![];
            if is_whole {
                buttons.push(button("allow", "Allow"));
            } else {
                blocks.push(section(TOO_LONG));
            }
            buttons.push(button("refuse", "Refuse"));
            blocks.push(json!({"type":"actions","elements":buttons}));
        }
        Ask::Need(_) | Ask::Question(_) => {
            let all = questions(ask);
            let fits = |q: &Question| (1..=CHOICES).contains(&q.choices.len());
            if !is_whole || all.is_empty() || all.len() > PARTS || !all.iter().all(fits) {
                blocks.push(section(IN_THE_APP));
            } else if let [q] = &all[..]
                && !q.several
            {
                let one = |(n, (label, _)): (usize, &(String, String))| {
                    button(&format!("pick {n}"), &format!("{}. {label}", n + 1))
                };
                let buttons: Vec<_> = q.choices.iter().enumerate().map(one).collect();
                blocks.push(json!({"type":"actions","elements":buttons}));
            } else {
                for (n, q) in all.iter().enumerate() {
                    let one = |(c, (label, _)): (usize, &(String, String))| json!({"text":label_of(&format!("{}. {label}", c + 1)),"value":c.to_string()});
                    let choices: Vec<_> = q.choices.iter().enumerate().map(one).collect();
                    let kind = if q.several {
                        "checkboxes"
                    } else {
                        "radio_buttons"
                    };
                    // Which question it is stands above, with its number.
                    blocks.push(section(&format!("Your answer to question {}:", n + 1)));
                    blocks.push(json!({"type":"actions","block_id":format!("question {n}"),
                        "elements":[{"type":kind,"action_id":"choice","options":choices}]}));
                }
                blocks.push(json!({"type":"actions","elements":[button("send", "Send")]}));
            }
        }
        Ask::Go(_, gate) => {
            if !gate.questions.is_empty() || !is_whole {
                blocks.push(section(IN_THE_APP));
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

/// What is asked, in a line.
pub fn title(s: &Session, ask: &Ask) -> String {
    let what = match ask {
        Ask::Need(n) if !n.is_question() => of_request(&n.tool, &n.input),
        Ask::Need(_) | Ask::Question(_) => "asks you".into(),
        Ask::Go(..) => "has a plan that waits for your go".into(),
        Ask::Review(..) => "has finished work for you to decide on".into(),
    };
    cut(&format!("{} {what}", s.name), 300)
}

/// All that has to be read before answering, in parts. `None` if it is too long.
fn body(ask: &Ask) -> Option<Vec<String>> {
    let mut all = vec![];
    match ask {
        Ask::Need(n) if !n.is_question() => all.extend([about(n), all_of(n)]),
        Ask::Need(_) | Ask::Question(_) => {
            let asked = questions(ask);
            for (n, q) in asked.iter().enumerate() {
                let mut text = match asked.len() {
                    1 => q.text.clone(),
                    _ => format!("Question {}: {}", n + 1, q.text),
                };
                for (n, (label, about)) in q.choices.iter().enumerate() {
                    text += &format!("\n{}. {label}", n + 1);
                    if !about.is_empty() {
                        text += &format!(": {about}");
                    }
                }
                all.push(text);
            }
        }
        Ask::Go(plan, gate) => {
            all.push(plan.title.clone());
            all.push(items(plan).collect::<Vec<_>>().join("\n"));
            all.extend(gate.questions.iter().cloned());
        }
        Ask::Review(r, _) => all.extend([r.summary.clone(), r.details.clone()]),
    }
    let parts: Vec<_> = all.iter().flat_map(|t| parts(t)).collect();
    (parts.len() <= PARTS).then_some(parts)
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
                    all.map(|o| (s(o, "label"), s(o, "description"))).collect()
                },
            };
            all.map(one).collect()
        }
        Ask::Question(q) => {
            let one = |(n, c): (usize, &hub_core::question::Choice)| {
                let mut about = c.leads_to.clone();
                if n + 1 == q.recommend {
                    let why = match q.why.is_empty() {
                        true => "(recommended)".into(),
                        false => format!("(recommended: {})", q.why),
                    };
                    about = format!("{about} {why}").trim().into();
                }
                (c.label.clone(), about)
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

/// What a window would ask the hub for the same answer, and what to say about it afterwards.
pub fn request(s: &Session, ask: &Ask, answer: &Answer) -> Result<(Request, String), String> {
    let give = |answer, said: String| {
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
            give(Given::Allow, "You allowed it.".into())
        }
        (Ask::Need(n), Answer::Refuse) if !n.is_question() => {
            give(Given::Refuse, "You refused it.".into())
        }
        (Ask::Go(..), Answer::Go) => {
            let request = Request::Go {
                session: s.id.clone(),
                answers: vec![],
                pictures: vec![],
            };
            Ok((request, "You gave it the go.".into()))
        }
        (Ask::Need(_) | Ask::Question(_), Answer::Choices(picked)) => {
            let all = questions(ask);
            let mut given = BTreeMap::new();
            for (n, q) in all.iter().enumerate() {
                let picked = picked.get(n).into_iter().flatten();
                let picked = picked.filter_map(|c| q.choices.get(*c));
                let picked: Vec<_> = picked.map(|(label, _)| label.as_str()).collect();
                if picked.is_empty() {
                    return Err("Answer every question first, and then press Send.".into());
                }
                given.insert(q.text.clone(), picked.join(", "));
            }
            let said: Vec<_> = given.iter().map(|(q, a)| format!("{q}\n{a}")).collect();
            let said = format!("You answered.\n{}", said.join("\n"));
            give(Given::Choose(given), said)
        }
        _ => Err("The answer doesn't fit what was asked.".into()),
    }
}

/// A message that is only text.
pub fn plain(text: &str) -> Value {
    json!([section(&cut(text, PART))])
}

/// Slack folds a long text unless it is told not to, and what is folded isn't read before "Allow".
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

fn cut(text: &str, most: usize) -> String {
    if text.chars().map(letters).sum::<usize>() <= most {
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

fn parts(text: &str) -> Vec<String> {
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
        all.map(|e| e["action_id"].as_str().unwrap()).collect()
    }

    /// Slack turns down the whole message otherwise.
    fn check(blocks: &Value) {
        let blocks = blocks.as_array().unwrap();
        assert!(blocks.len() <= 50);
        for b in blocks {
            if b["type"] == "section" {
                let text = b["text"]["text"].as_str().unwrap();
                assert!((1..=3000).contains(&text.encode_utf16().count()));
                assert_eq!(
                    (&b["text"]["type"], &b["expand"]),
                    (&json!("plain_text"), &json!(true))
                );
            }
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
