//! The list of commands that opens when a message starts with `/`.
use crate::{App, Hit};
use hub_core::commands::Command;
use slint::{ModelRc, VecModel};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
pub struct Menu {
    /// By session, since each has the skills of its own folder.
    commands: HashMap<String, Vec<Command>>,
    /// Sessions that have been woken to learn their commands.
    woken: HashSet<String>,
}

impl Menu {
    pub fn learn(&mut self, session: String, all: Vec<Command>) {
        self.commands.insert(session, all);
    }

    /// Fill the list for what is written so far, or close it. True when the session has to be woken to know more.
    pub fn show(&mut self, app: &App, session: &str, text: &str) -> bool {
        let writing_name = name_part(text).is_some();
        let known = self.commands.get(session);
        let hits: Vec<Hit> = known.map_or(vec![], |all| {
            let hits = matching(all, text).into_iter();
            hits.map(hit).collect()
        });
        app.set_menu_looking(writing_name && known.is_none() && self.woken.contains(session));
        app.set_menu(ModelRc::new(VecModel::from(hits)));
        writing_name && known.is_none() && self.woken.insert(session.into())
    }

    /// It couldn't be woken. The next `/` tries again.
    pub fn not_woken(&mut self, session: &str) {
        self.woken.remove(session);
    }
}

fn hit(c: &Command) -> Hit {
    Hit {
        name: c.name.as_str().into(),
        hint: c.hint.as_str().into(),
        about: c.about.as_str().into(),
    }
}

/// What is written of a command's name. None when the text isn't one, or when the name is finished.
fn name_part(text: &str) -> Option<&str> {
    let name = text.strip_prefix('/')?;
    (!name.contains(char::is_whitespace)).then_some(name)
}

/// The commands that fit, the best first.
fn matching<'a>(all: &'a [Command], text: &str) -> Vec<&'a Command> {
    let Some(typed) = name_part(text).map(str::to_lowercase) else {
        return vec![];
    };
    let mut hits: Vec<(u8, &Command)> = all
        .iter()
        .filter_map(|c| {
            let name = rank(&c.name, &typed);
            // Another name for it counts a little less.
            let aliases = c.aliases.iter().filter_map(|a| rank(a, &typed));
            let best = name.into_iter().chain(aliases.map(|r| r + 1)).min();
            Some((best?, c))
        })
        .collect();
    // Those that fit equally well stay in Claude Code's own order.
    hits.sort_by_key(|(rank, _)| *rank);
    hits.into_iter().map(|(_, c)| c).collect()
}

/// How well a name fits, the lower the better: it begins so, a word in it does, or it is somewhere inside.
fn rank(name: &str, typed: &str) -> Option<u8> {
    let name = name.to_lowercase();
    if name.starts_with(typed) {
        return Some(0);
    }
    let mut places = name.match_indices(typed);
    if places.any(|(at, _)| name[..at].ends_with([':', '-', '_'])) {
        return Some(1);
    }
    name.contains(typed).then_some(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_ranks() {
        let named = |name: &str| Command {
            name: name.into(),
            ..Command::default()
        };
        let usage = Command {
            aliases: vec!["cost".into()],
            ..named("usage")
        };
        let all = [
            named("my-skill"),
            named("skill-x"),
            usage,
            named("task"),
            named("p:sk"),
        ];
        let names = |t: &str| -> Vec<&str> {
            let hits = matching(&all, t).into_iter();
            hits.map(|c| c.name.as_str()).collect()
        };
        assert_eq!(names("/sk"), ["skill-x", "my-skill", "p:sk", "task"]);
        assert_eq!(names("/COST"), ["usage"]);
        assert_eq!(names("/").len(), 5);
        for closed in ["/usage now", "/usage ", "see /usage", ""] {
            assert!(names(closed).is_empty(), "{closed}");
        }
    }
}
