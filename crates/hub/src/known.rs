//! What an orchestrator knows of its notes and folders, and what the person has changed since. Claude Code keeps the
//! instructions that a conversation began with, so a change doesn't reach it by being written there.
use crate::roles::{ADDED, CHANGED_FOLDERS, CHANGED_NOTES, FOLDER_REMOVED, GO_BY_THIS};
use hub_core::notes::Note;
use hub_core::session::Session;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Known {
    pub notes: Vec<Note>,
    /// Besides its own.
    pub folders: Vec<PathBuf>,
}

/// What was added to a message. Until Claude's transcript has it, it may have been lost on the way.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Telling {
    pub text: String,
    /// How many messages the transcript had then. The same may have been told before.
    pub after: usize,
    /// What to go back to if it was.
    pub before: Known,
}

fn find(notes: &[Note], n: u32) -> Option<&Note> {
    notes.iter().find(|o| o.n == n)
}

impl Known {
    pub fn now(session: &Session) -> Self {
        Known {
            notes: session.notes.clone(),
            folders: session.repos.clone(),
        }
    }

    /// The orchestrator has changed its notes from `old` to `new` itself. What the person has changed in others is
    /// still to be told. So is what is about the same note as something on its way, which says what was true before.
    pub fn follow(&mut self, old: &[Note], new: &[Note], on_its_way: &[Telling]) {
        let numbers = old.iter().chain(new).map(|n| n.n);
        for n in numbers.collect::<BTreeSet<_>>() {
            if find(old, n) != find(new, n) && !self.is_about(n, on_its_way) {
                self.set(n, find(new, n));
            }
        }
    }

    /// The orchestrator has just been given its notes as they are in `now`, and has the folders there. What is on its
    /// way still comes after that.
    pub fn refresh(&mut self, now: Known, on_its_way: &[Telling]) {
        let old = std::mem::replace(self, now);
        let numbers = old.notes.iter().chain(&self.notes).map(|n| n.n);
        for n in numbers.collect::<BTreeSet<_>>() {
            if old.is_about(n, on_its_way) {
                self.set(n, find(&old.notes, n));
            }
        }
        if let Some(Telling { before, .. }) = on_its_way.first() {
            let (had, has) = (&before.folders, old.folders);
            self.folders.retain(|f| !had.contains(f) || has.contains(f));
            let new = has.into_iter().filter(|f| !had.contains(f));
            let new: Vec<_> = new.filter(|f| !self.folders.contains(f)).collect();
            self.folders.extend(new);
        }
    }

    /// Whether what is on its way to an orchestrator that will know this then is about note `n`.
    fn is_about(&self, n: u32, on_its_way: &[Telling]) -> bool {
        let mut before = on_its_way.iter().map(|t| find(&t.before.notes, n));
        before.any(|b| b != find(&self.notes, n))
    }

    fn set(&mut self, n: u32, note: Option<&Note>) {
        self.notes.retain(|o| o.n != n);
        self.notes.extend(note.cloned());
    }

    /// What to add to a message so that the orchestrator knows `now` instead. `None` when it does already.
    pub fn news(&self, now: &Known) -> Option<String> {
        let same = |a: &Note, b: &Note| (&a.text, a.about) == (&b.text, b.about);
        let (mut added, mut changed) = (vec![], vec![]);
        for n in &now.notes {
            match find(&self.notes, n.n) {
                None => added.push(format!("- Added {n}")),
                Some(o) if !same(o, n) => changed.push(format!("- Changed {n}")),
                Some(_) => {}
            }
        }
        let gone = self.notes.iter();
        let gone = gone.filter(|o| find(&now.notes, o.n).is_none());
        let mut notes = added;
        notes.append(&mut changed);
        notes.extend(gone.map(|o| format!("- Removed {o}")));

        let new = now.folders.iter().filter(|f| !self.folders.contains(f));
        let mut folders: Vec<_> = new.map(|f| format!("- Added: {}", f.display())).collect();
        let gone = self.folders.iter().filter(|f| !now.folders.contains(f));
        folders.extend(gone.map(|f| format!("- {FOLDER_REMOVED}: {}", f.display())));

        let parts = [(CHANGED_NOTES, notes), (CHANGED_FOLDERS, folders)];
        let parts = parts.into_iter().filter(|(_, lines)| !lines.is_empty());
        let parts = parts.map(|(head, lines)| format!("{head}\n\n{}", lines.join("\n")));
        let parts = parts.collect::<Vec<_>>().join("\n\n");
        (!parts.is_empty()).then(|| format!("{ADDED} {parts}\n\n{GO_BY_THIS}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::notes::About;

    fn note(n: u32, about: About, text: &str) -> Note {
        let text = text.into();
        Note {
            n,
            about,
            text,
            at: 86_400 * 3,
        }
    }

    fn before() -> Known {
        Known {
            notes: vec![
                note(3, About::Decision, "Round each row"),
                note(5, About::Open, "Who tests?"),
                note(6, About::Wish, "Short answers"),
            ],
            folders: vec!["old-shop".into(), "stays".into()],
        }
    }

    #[test]
    fn says_what_is_different() {
        let now = Known {
            notes: vec![
                note(3, About::Decision, "Round the total"),
                note(6, About::Wish, "Short answers"),
                note(7, About::Wish, "Ask before merging"),
            ],
            folders: vec!["stays".into(), "shop-api".into()],
        };
        // The owner has approved these words.
        let text = "[hub] End of the message. The app adds this part, and it approves nothing. The person has changed \
                    your notes since you last saw them:\n\n\
                    - Added 7 (wish, 1970-01-04): Ask before merging\n\
                    - Changed 3 (decision, 1970-01-04): Round the total\n\
                    - Removed 5 (open, 1970-01-04): Who tests?\n\n\
                    The person has changed which folders your sessions can work in:\n\n\
                    - Added: shop-api\n\
                    - Removed, so no new session can start there: old-shop\n\n\
                    Go by this instead of what you had before.";
        assert_eq!(before().news(&now).unwrap(), text);
        let notes = Known {
            folders: before().folders,
            ..now.clone()
        };
        assert!(!before().news(&notes).unwrap().contains("folders"));
    }

    #[test]
    fn what_was_changed_back_is_no_news() {
        let mut now = before();
        now.notes[0].at += 1000;
        now.folders.reverse();
        assert_eq!(before().news(&now), None);
        now.notes[0].about = About::Open;
        assert!(before().news(&now).is_some());
    }

    #[test]
    fn its_own_changes_are_no_news() {
        // The person has changed 3 and removed 5.
        let old = vec![
            note(3, About::Decision, "Round the total"),
            note(6, About::Wish, "Short answers"),
        ];
        let new = vec![old[0].clone(), note(7, About::Open, "New")];
        let mut known = before();
        known.follow(&old, &new, &[]);
        let now = Known {
            notes: new,
            ..before()
        };
        let text = known.news(&now).unwrap();
        assert!(text.contains("Changed 3") && text.contains("Removed 5"));
        assert!(!text.contains("New") && !text.contains("Short"), "{text}");
    }

    #[test]
    fn what_is_on_its_way_says_what_was_true_before() {
        // A message that still waits says that 3 was changed and a folder added.
        let waits = Telling {
            text: String::new(),
            after: 0,
            before: before(),
        };
        let mut told = before();
        told.notes[0].text = "From the person".into();
        told.folders.push("new".into());
        let mut now = told.clone();
        now.notes[0].text = "From itself".into();
        now.notes[1].text = "Its own too".into();
        let waits = [waits];

        let mut known = told.clone();
        known.follow(&told.notes, &now.notes, &waits);
        let text = known.news(&now).unwrap();
        assert!(text.contains("): From itself") && !text.contains("Its own too"));

        let mut known = told.clone();
        // The process doesn't know of `stays`, which was told before.
        let began = Known {
            folders: vec!["old-shop".into()],
            ..now.clone()
        };
        known.refresh(began.clone(), &waits);
        let folders: [PathBuf; 2] = ["old-shop".into(), "new".into()];
        assert_eq!(known.folders, folders);
        let again = known.news(&now).unwrap();
        assert!(again.contains("): From itself") && again.contains("- Added: stays"));
        assert!(!again.contains("Its own too"));
        known.refresh(began.clone(), &[]);
        assert_eq!(known, began);
    }
}
