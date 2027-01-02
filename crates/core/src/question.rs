//! What an orchestrator asks the person without waiting for the answer. The hub keeps the questions, and an answer goes
//! back as the person's own message.
use crate::{line, paragraphs, sentence};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MOST_QUESTIONS: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// Another one when the question is changed, since an answer is for what the person has seen.
    pub id: String,
    /// What the orchestrator calls it.
    pub name: String,
    /// May be Markdown.
    pub text: String,
    pub choices: Vec<Choice>,
    /// The choice that the orchestrator recommends, counted from 1.
    pub recommend: usize,
    pub why: String,
    /// When it was first asked, in microseconds since 1970.
    pub since: u64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Choice {
    pub label: String,
    pub leads_to: String,
}

/// An orchestrator asks, changes or withdraws a question. Gives the questions that are left, or what is wrong, in words
/// for the orchestrator. `id` is for the question if it is a new one or has changed.
pub fn change(
    all: &[Question],
    input: &Value,
    id: String,
    now: u64,
) -> Result<Vec<Question>, String> {
    let name = line(&input["name"], 60);
    if name.is_empty() {
        return Err("Give the question a short name.".into());
    }
    let mut all = all.to_vec();
    let old = all.iter().position(|q| q.name == name);
    if input["withdraw"] == true {
        let old =
            old.ok_or_else(|| format!("No question named {name} is waiting for the person."))?;
        all.remove(old);
        return Ok(all);
    }
    let text = paragraphs(&input["question"], 1500);
    if text.is_empty() {
        return Err("Give the question that they have to decide.".into());
    }
    let choice = |v: &Value| Choice {
        label: sentence(&v["label"], 100),
        leads_to: sentence(&v["leads_to"], 500),
    };
    let choices = input["choices"].as_array().into_iter().flatten();
    let choices: Vec<_> = choices.map(choice).collect();
    if !(2..=4).contains(&choices.len()) || choices.iter().any(|c| c.label.is_empty()) {
        return Err("Give two to four choices, each with a label.".into());
    }
    let recommend = input["recommend"].as_u64().unwrap_or(0) as usize;
    if recommend == 0 || recommend > choices.len() {
        return Err("Recommend one of the choices, by its number from 1.".into());
    }
    let new = Question {
        id,
        name,
        text,
        choices,
        recommend,
        why: sentence(&input["why"], 500),
        since: old.map_or(now, |at| all[at].since),
    };
    match old {
        // The same again must not take away what the person is writing.
        Some(at) => {
            let same = Question {
                id: all[at].id.clone(),
                ..new.clone()
            };
            if all[at] != same {
                all[at] = new;
            }
        }
        None if all.len() >= MOST_QUESTIONS => {
            return Err(format!(
                "{MOST_QUESTIONS} questions wait for the person already. Withdraw one that matters less."
            ));
        }
        None => all.push(new),
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn shipping() -> Value {
        json!({"name":"shipping","question":"Can a gift card pay\nfor shipping?","recommend":2,"why":"As today",
            "choices":[{"label":"Yes","leads_to":"One more row"},{"label":"No","leads_to":"Nothing changes"}]})
    }

    #[test]
    fn a_long_question_is_whole_or_says_that_it_is_not() {
        let asked = |text: String| {
            let mut all = shipping();
            all["question"] = text.into();
            change(&[], &all, "a".into(), 5).unwrap()[0].text.clone()
        };
        let whole = "ord ".repeat(300).trim_end().to_string();
        assert_eq!(asked(whole.clone()), whole);
        let cut = asked("längre ".repeat(300));
        assert!(cut.ends_with("längre…"), "{cut}");
        assert!(cut.chars().count() <= 1500);
        let link = asked(format!("Use {}", "x".repeat(2000)));
        assert_eq!(link.chars().count(), 1500);
    }

    #[test]
    fn a_question_is_asked_changed_and_withdrawn() {
        let first = change(&[], &shipping(), "a".into(), 5).unwrap();
        assert_eq!(first[0].text, "Can a gift card pay\nfor shipping?");
        assert_eq!(change(&first, &shipping(), "b".into(), 9).unwrap(), first);

        let mut other = shipping();
        other["recommend"] = 1.into();
        let changed = change(&first, &other, "b".into(), 9).unwrap();
        let one = &changed[0];
        assert_eq!((changed.len(), &*one.id, one.since), (1, "b", 5));

        let gone = json!({"name":"shipping","withdraw":true});
        assert_eq!(change(&changed, &gone, "c".into(), 9), Ok(vec![]));
        assert!(change(&[], &gone, "c".into(), 9).is_err());
    }

    #[test]
    fn says_what_is_wrong() {
        let wrong = |key: &str, v: Value| {
            let mut input = shipping();
            input[key] = v;
            change(&[], &input, "a".into(), 0).unwrap_err()
        };
        assert!(wrong("name", json!(" ")).contains("short name"));
        assert!(wrong("question", json!("")).contains("have to decide"));
        assert!(wrong("choices", json!([{"label":"Yes"}])).contains("two to four"));
        assert!(wrong("choices", json!([{"label":"Yes"},{}])).contains("label"));
        assert!(wrong("recommend", json!(3)).contains("Recommend"));
        assert!(wrong("recommend", json!(0)).contains("Recommend"));
    }
}
