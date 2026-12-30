//! The short list that a session keeps of its own work, so that the person sees how far it has come.
use crate::line;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// More than this is no longer read at a glance.
const MOST_STEPS: usize = 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub state: Progress,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Progress {
    Todo,
    Now,
    Done,
}

/// The list as a session writes it, or what is wrong with it, in words for the session. None at all clears it.
pub fn read(input: &Value) -> Result<Vec<Step>, String> {
    let list = input["steps"]
        .as_array()
        .ok_or("Give the steps as a list.")?;
    if list.len() > MOST_STEPS {
        return Err(format!("Give at most {MOST_STEPS} steps."));
    }
    let read = |v: &Value| {
        let text = line(&v["text"], 200);
        if text.is_empty() {
            return Err("Every step needs a text.".to_string());
        }
        let state = serde_json::from_value(v["state"].clone())
            .map_err(|_| format!("The state of \"{text}\" is todo, now or done."))?;
        Ok(Step { text, state })
    };
    list.iter().map(read).collect()
}

/// The step that is worked on, counted from 0.
pub fn now(steps: &[Step]) -> Option<usize> {
    steps.iter().position(|s| s.state == Progress::Now)
}

/// Where the work is: `3 of 5: Watch CI`, or `2 of 5 done` between steps. `None` without a list.
pub fn progress(steps: &[Step]) -> Option<String> {
    let all = steps.len();
    if let Some(at) = now(steps) {
        return Some(format!("{} of {all}: {}", at + 1, steps[at].text));
    }
    let done = steps.iter().filter(|s| s.state == Progress::Done).count();
    (all > 0).then(|| format!("{done} of {all} done"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn steps(states: &[&str]) -> Value {
        let one = |(i, s): (usize, &&str)| json!({"text":format!("Step\n{i}"),"state":s});
        json!({"steps":states.iter().enumerate().map(one).collect::<Vec<_>>()})
    }

    #[test]
    fn says_where_the_work_is() {
        let at = |states: &[&str]| progress(&read(&steps(states)).unwrap());
        assert_eq!(at(&["done", "now", "todo"]).unwrap(), "2 of 3: Step 1");
        assert_eq!(at(&["done", "todo"]).unwrap(), "1 of 2 done");
        assert_eq!(at(&["done", "done"]).unwrap(), "2 of 2 done");
        assert_eq!(at(&[]), None);
    }

    #[test]
    fn says_what_is_wrong() {
        let wrong = |v: Value| read(&v).unwrap_err();
        assert!(wrong(json!({})).contains("as a list"));
        assert!(wrong(steps(&["later"])).contains("todo, now or done"));
        assert!(wrong(json!({"steps":[{"text":" ","state":"now"}]})).contains("needs a text"));
        assert!(wrong(steps(&["todo"; 21])).contains("at most 20"));
    }
}
