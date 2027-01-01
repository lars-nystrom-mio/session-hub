//! The commands and skills that can be written after a `/`.
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Command {
    /// Without the `/`.
    pub name: String,
    pub about: String,
    /// What can be written after the name. Empty when it takes nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hint: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
}

const CLEAR: &str = "clear";
/// Claude Code's other names for it.
const CLEAR_TOO: [&str; 2] = ["reset", "new"];

/// Whether a message is the command that starts afresh. `known` are the commands there are, since a skill of the
/// person's own may have one of its other names.
pub fn is_clear(text: &str, known: &[Command]) -> bool {
    let first = text.split_whitespace().next().unwrap_or("");
    let Some(name) = first.strip_prefix('/') else {
        return false;
    };
    name == CLEAR || CLEAR_TOO.contains(&name) && known.iter().all(|c| c.name != name)
}

/// Whether Claude Code takes a message for a command or a skill. What comes after the name is then its arguments.
pub fn is_command(text: &str) -> bool {
    let first = text.split_whitespace().next().unwrap_or("");
    // Otherwise it is a path.
    first.strip_prefix('/').is_some_and(|n| !n.contains('/'))
}

/// Whether a message is a command that only a terminal has, such as `/exit`. It says nothing to Claude. `known` are the
/// commands that work in the app.
pub fn is_for_the_terminal(text: &str, known: &[Command]) -> bool {
    let first = text.split_whitespace().next().unwrap_or("");
    let name = first.strip_prefix('/').filter(|n| !n.contains('/'));
    name.is_some_and(|name| {
        let is = |c: &Command| c.name == name || c.aliases.iter().any(|a| a == name);
        !known.iter().any(is)
    })
}

/// The commands in Claude Code's answer to `initialize`. With `-p` it leaves out most that need a terminal.
pub fn commands_of(answer: &Value) -> Vec<Command> {
    let all = answer["commands"].as_array().into_iter().flatten();
    all.filter_map(command_of).collect()
}

fn command_of(v: &Value) -> Option<Command> {
    let s = |k: &str| v[k].as_str().unwrap_or("");
    let name = s("name");
    // `color` and `focus` change how a terminal looks. The others are Claude Code's own.
    let no_use = matches!(name, "" | "color" | "focus" | "workflow-launch-exec");
    if no_use || name.starts_with('_') || s("description").starts_with("(removed)") {
        return None;
    }
    if name == CLEAR {
        // The hub does this itself.
        return Some(Command {
            name: name.into(),
            about: "Start the conversation afresh. What was said is kept to read".into(),
            hint: String::new(),
            aliases: CLEAR_TOO.map(Into::into).into(),
        });
    }
    let about = v["menuDescription"].as_str().unwrap_or(s("description"));
    let aliases = v["aliases"].as_array().into_iter().flatten();
    Some(Command {
        name: name.into(),
        // A skill's description can be long, and only its beginning is ever seen.
        about: about
            .lines()
            .next()
            .unwrap_or("")
            .chars()
            .take(300)
            .collect(),
        hint: s("argumentHint").into(),
        aliases: aliases.filter_map(|a| Some(a.as_str()?.into())).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn some_commands_are_only_for_a_terminal() {
        let known = [Command {
            name: "deliver".into(),
            ..Command::default()
        }];
        let only = |text: &str| is_for_the_terminal(text, &known);
        assert!(only("/exit") && only("/model opus"));
        assert!(!only("/deliver 12") && !only("go on") && !only("/home/me/file is wrong"));
    }

    #[test]
    fn only_what_works_here() {
        let all = commands_of(&json!({"commands":[
            {"name":"compact","description":"Free up context\nand more","argumentHint":"<how>","aliases":["c"]},
            {"name":"clear","description":"New"},
            {"name":"focus","description":"Toggle focus view"},
            {"name":"_own","description":"x"},
            {"name":"old","description":"(removed) Use another"},
            {"name":"tidy","description":"Long","menuDescription":"Short"}]}));
        let compact = Command {
            name: "compact".into(),
            about: "Free up context".into(),
            hint: "<how>".into(),
            aliases: vec!["c".into()],
        };
        let tidy = Command {
            name: "tidy".into(),
            about: "Short".into(),
            ..Command::default()
        };
        assert_eq!(all[1].name, "clear");
        assert_eq!([&all[0], &all[2]], [&compact, &tidy]);
        assert!(is_clear("/clear", &all) && is_clear(" /new name", &all));
        assert!(!is_clear("/cleared", &all) && !is_clear("clear", &all));
        let own = Command {
            name: "new".into(),
            ..Command::default()
        };
        assert!(!is_clear("/new", &[own]));
        assert_eq!(commands_of(&json!({})), []);
    }
}
