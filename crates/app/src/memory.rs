//! What the page with an orchestrator's notes and earlier conversations shows.
use crate::{EarlierView, NoteGroup, NoteView, clock};
use hub_core::notes::{About, Note};
use hub_core::session::Earlier;
use slint::{ModelRc, VecModel};

const GROUPS: [(About, &str, &str); 3] = [
    (About::Decision, "decision", "Decisions"),
    (About::Wish, "wish", "How you want things done"),
    (About::Open, "open", "Still open"),
];

pub fn groups(notes: &[Note], now: u64) -> ModelRc<NoteGroup> {
    let view = |n: &Note| NoteView {
        n: n.n as i32,
        text: n.text.as_str().into(),
        when: clock::day(n.at, now).into(),
    };
    let group = |(about, word, title): (About, &str, &str)| {
        let own = notes.iter().filter(|n| n.about == about);
        NoteGroup {
            title: title.into(),
            about: word.into(),
            notes: model(own.map(view).collect()),
        }
    };
    model(GROUPS.map(group).into())
}

/// What a group's word stands for.
pub fn about(word: &str) -> About {
    let found = GROUPS.iter().find(|(_, w, _)| *w == word);
    found.map_or(About::Open, |(about, ..)| *about)
}

/// The newest first.
pub fn earlier(all: &[Earlier], now: u64) -> ModelRc<EarlierView> {
    let view = |e: &Earlier| EarlierView {
        n: e.n as i32,
        when: clock::span(e.from, e.to, now).into(),
    };
    model(all.iter().rev().map(view).collect())
}

fn model<T: Clone + 'static>(all: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(all))
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn notes_are_under_what_they_are_about() {
        let note = |n, about| Note {
            n,
            about,
            text: n.to_string(),
            at: 0,
        };
        let all = [
            note(1, About::Open),
            note(2, About::Decision),
            note(3, About::Open),
        ];
        let shown: Vec<Vec<i32>> = groups(&all, 0)
            .iter()
            .map(|g| g.notes.iter().map(|n| n.n).collect())
            .collect();
        assert_eq!(shown, [vec![2], vec![], vec![1, 3]]);
        for (kind, word, _) in GROUPS {
            assert_eq!(about(word), kind);
        }
    }
}
