//! Which of the things that need the person they haven't been told of yet, for notifications on the desktop.
use crate::asked::Ask;
use crate::session::Session;
use std::collections::HashSet;

/// Something that needs the person, for as long as it does.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Name(String);

impl Name {
    /// A plan that is changed while it waits is still the same wait, unlike in `Ask::id`.
    pub fn of(session: &Session, ask: &Ask) -> Self {
        Name(match ask {
            Ask::Go(_, gate) => format!("go {} {}", session.id, gate.since),
            _ => ask.id(session),
        })
    }

    pub fn of_error(session: &Session) -> Self {
        Name(format!("error {}", session.id))
    }
}

#[derive(Default)]
pub struct Untold {
    /// What needs the person and isn't news: they have been told, or it was there from the start.
    old: HashSet<Name>,
    /// The hub has told of every session, so what isn't there is gone, and what comes now is new.
    has_all: bool,
    begun: bool,
}

impl Untold {
    /// The hub begins to tell of its sessions from the start.
    pub fn connected(&mut self) {
        self.has_all = false;
    }

    /// It has told of them all. What waits the first time isn't news: the person has just opened the window.
    pub fn has_all(&mut self, now: impl IntoIterator<Item = Name>) {
        self.has_all = true;
        if !std::mem::replace(&mut self.begun, true) {
            self.old.extend(now);
        }
    }

    /// Whether some of what needs the person now is new. What no longer does is forgotten, so that an error that comes
    /// back is news again.
    pub fn is_any(&mut self, now: &[Name]) -> bool {
        if !self.has_all {
            return false;
        }
        self.old.retain(|o| now.contains(o));
        now.iter().any(|n| !self.old.contains(n))
    }

    /// Whether this is new. It isn't after this.
    pub fn take(&mut self, name: &Name) -> bool {
        self.has_all && self.old.insert(name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(all: &[&str]) -> Vec<Name> {
        all.iter().map(|n| Name(n.to_string())).collect()
    }

    /// What is new of these.
    fn new(untold: &mut Untold, all: &[&str]) -> usize {
        let all = names(all);
        let any = untold.is_any(&all);
        let n = all.iter().filter(|n| untold.take(n)).count();
        assert_eq!(any, n > 0);
        n
    }

    #[test]
    fn each_is_new_once_and_not_if_it_was_there_from_the_start() {
        let mut u = Untold::default();
        u.connected();
        assert_eq!(new(&mut u, &["a"]), 0);
        u.has_all(names(&["a"]));
        assert_eq!(new(&mut u, &["a"]), 0);
        assert_eq!(new(&mut u, &["a", "b", "c"]), 2);
        assert_eq!(new(&mut u, &["a", "b", "c"]), 0);
        // One that ends and comes back is another.
        assert_eq!(new(&mut u, &["a", "c"]), 0);
        assert_eq!(new(&mut u, &["a", "b", "c"]), 1);
    }

    #[test]
    fn a_hub_that_comes_back_makes_nothing_new_but_what_began_meanwhile() {
        let mut u = Untold::default();
        u.connected();
        u.has_all(names(&["a"]));
        u.connected();
        // It tells of one session at a time.
        assert_eq!(new(&mut u, &[]), 0);
        u.has_all(names(&["a", "b"]));
        assert_eq!(new(&mut u, &["a", "b"]), 1);
    }
}
