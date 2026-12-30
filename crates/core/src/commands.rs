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

/// The commands in Claude Code's answer to `initialize`. With `-p` it leaves out most that need a terminal.
pub fn commands_of(answer: &Value) -> Vec<Command> {
    let all = answer["commands"].as_array().into_iter().flatten();
    all.filter_map(command_of).collect()
}

fn command_of(v: &Value) -> Option<Command> {
    let s = |k: &str| v[k].as_str().unwrap_or("");
    let name = s("name");
    // `clear` gives the conversation a new id, which the hub doesn't follow. `color` and `focus` change how a terminal
    // looks. The others are Claude Code's own.
    let no_use = matches!(
        name,
        "" | "clear" | "color" | "focus" | "workflow-launch-exec"
    );
    if no_use || name.starts_with('_') || s("description").starts_with("(removed)") {
        return None;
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
        assert_eq!(all, [compact, tidy]);
        assert_eq!(commands_of(&json!({})), []);
    }
}
