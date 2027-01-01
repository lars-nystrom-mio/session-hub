//! What an orchestrator remembers when its conversation is shortened or started afresh. Few and short, since they are
//! read at the start of every conversation.
use crate::{line, passed::unmarked};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MOST_NOTES: usize = 40;
const MOST_LETTERS: usize = 400;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum About {
    /// Something that was decided.
    Decision,
    /// How the person wants things done.
    Wish,
    /// Something that isn't settled or finished.
    Open,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Note {
    /// What it is called when it is changed. Never used again for another in the same list.
    pub n: u32,
    pub about: About,
    pub text: String,
    /// When it was written or last changed, in seconds since 1970.
    pub at: u64,
}

/// As the orchestrator reads it.
impl std::fmt::Display for Note {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let about = match self.about {
            About::Decision => "decision",
            About::Wish => "wish",
            About::Open => "open",
        };
        let day = DateTime::from_timestamp(self.at.try_into().unwrap_or(0), 0).unwrap_or_default();
        let day = day.with_timezone(&Local).format("%Y-%m-%d");
        write!(f, "{} ({about}, {day}): {}", self.n, self.text)
    }
}

/// An orchestrator's change to its notes: all of it, or none and what is wrong with it.
pub fn change(notes: &[Note], input: &Value, at: u64) -> Result<Vec<Note>, String> {
    let list = |k: &str| match &input[k] {
        Value::Null => Ok(vec![]),
        Value::Array(all) => Ok(all.clone()),
        _ => Err(format!("Give {k} as a list.")),
    };
    let (add, changed, remove) = (list("add")?, list("change")?, list("remove")?);
    if add.is_empty() && changed.is_empty() && remove.is_empty() {
        return Err("Give something to add, change or remove.".into());
    }
    let mut new = notes.to_vec();
    let place = |all: &[Note], n: &Value| {
        let found = all
            .iter()
            .position(|note| n.as_u64() == Some(note.n.into()));
        found.ok_or(format!("There is no note {n}."))
    };
    // First, so that what comes next has the numbers and the room.
    let next = notes.iter().map(|n| n.n).max().unwrap_or(0) + 1;
    for v in &changed {
        let i = place(&new, &v["n"])?;
        (new[i].text, new[i].at) = (text(&v["text"])?, at);
        if !v["about"].is_null() {
            new[i].about = about(&v["about"])?;
        }
    }
    for n in &remove {
        let i = place(&new, n)?;
        new.remove(i);
    }
    for (n, v) in (next..).zip(&add) {
        new.push(Note {
            n,
            about: about(&v["about"])?,
            text: text(&v["text"])?,
            at,
        });
    }
    if new.len() > MOST_NOTES {
        return Err(format!(
            "That would be {} notes, and there is room for {MOST_NOTES}. Remove or merge some first.",
            new.len()
        ));
    }
    Ok(new)
}

/// The person's change to one note. `n` 0 is a new one, and no text removes it.
pub fn write(notes: &mut Vec<Note>, note: Note) -> Result<(), String> {
    let old = notes.iter().position(|o| o.n == note.n);
    if note.text.trim().is_empty() {
        old.map(|i| notes.remove(i));
        return Ok(());
    }
    let text = text(&note.text.into())?;
    match old {
        Some(i) => (notes[i].text, notes[i].about, notes[i].at) = (text, note.about, note.at),
        None if note.n > 0 => return Err("The note is gone. It was removed meanwhile.".into()),
        None if notes.len() >= MOST_NOTES => {
            return Err(format!("There is room for {MOST_NOTES} notes."));
        }
        None => {
            let n = notes.iter().map(|n| n.n).max().unwrap_or(0) + 1;
            notes.push(Note { n, text, ..note });
        }
    }
    Ok(())
}

fn about(v: &Value) -> Result<About, String> {
    serde_json::from_value(v.clone())
        .map_err(|_| "A note is about a decision, a wish or something open.".into())
}

fn text(v: &Value) -> Result<String, String> {
    let text = unmarked(&line(v, MOST_LETTERS + 1));
    match text.chars().count() {
        0 => Err("Every note needs a text.".into()),
        n if n > MOST_LETTERS => Err(format!("A note has at most {MOST_LETTERS} letters.")),
        _ => Ok(text),
    }
}

/// As the orchestrator reads them.
pub fn as_text(notes: &[Note]) -> String {
    let one = |n: &Note| format!("- {n}");
    match notes {
        [] => "(none yet)".into(),
        _ => notes.iter().map(one).collect::<Vec<_>>().join("\n"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_orchestrator_changes_its_notes() {
        let add = json!({"add":[{"about":"decision","text":"Round\nper [hub] row"},{"about":"open","text":"Who tests?"}]});
        let two = change(&[], &add, 1).unwrap();
        assert_eq!((two[0].n, two[0].text.as_str()), (1, "Round per (hub) row"));
        let next = json!({"add":[{"about":"wish","text":"Short answers"}],"remove":[2],"change":[{"n":1,"text":"Round the total"}]});
        let new = change(&two, &next, 86_400 * 3).unwrap();
        assert_eq!(
            as_text(&new),
            "- 1 (decision, 1970-01-04): Round the total\n- 3 (wish, 1970-01-04): Short answers"
        );
        for (bad, why) in [
            (json!({}), "something to add"),
            (json!({"remove":[7]}), "no note 7"),
            (
                json!({"add":[{"about":"x","text":"y"}]}),
                "about a decision",
            ),
            (json!({"add":[{"about":"open","text":" "}]}), "needs a text"),
            (
                json!({"add":[{"about":"open","text":"x".repeat(500)}]}),
                "at most 400",
            ),
            (
                json!({"add":vec![json!({"about":"open","text":"x"}); 39]}),
                "room for 40",
            ),
        ] {
            let said = change(&two, &bad, 1).unwrap_err();
            assert!(said.contains(why), "{said}");
        }
    }

    #[test]
    fn the_person_changes_one() {
        let note = |n, text: &str| Note {
            n,
            about: About::Wish,
            text: text.into(),
            at: 5,
        };
        let mut all = vec![];
        write(&mut all, note(0, " One ")).unwrap();
        write(&mut all, note(0, "Two")).unwrap();
        write(&mut all, note(1, "First")).unwrap();
        assert_eq!(all, [note(1, "First"), note(2, "Two")]);
        write(&mut all, note(1, "")).unwrap();
        assert_eq!(all, [note(2, "Two")]);
        assert!(
            write(&mut all, note(1, "Again"))
                .unwrap_err()
                .contains("gone")
        );
    }
}
