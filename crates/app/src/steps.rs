//! The list of steps above a conversation.
use crate::{StepLight, StepView};
use hub_core::steps::{Progress, Step, now};

/// A longer list shows only what is nearest to the step that is worked on.
const FEW: usize = 5;

/// How much of a session's list the person wants to see.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Shown {
    /// Without a choice it is open until everything is done.
    pub open: Option<bool>,
    pub all: bool,
}

pub fn is_open(steps: &[Step], shown: Shown) -> bool {
    let done = steps.iter().all(|s| s.state == Progress::Done);
    shown.open.unwrap_or(!done)
}

/// The steps to show, and what to press for the rest or for fewer.
pub fn rows(steps: &[Step], shown: Shown) -> (Vec<StepView>, String) {
    let hidden = steps.len().saturating_sub(FEW);
    let (from, count) = match shown.all {
        true => (0, steps.len()),
        // What was done last stays in view, and otherwise what comes.
        false => (at(steps).saturating_sub(1).min(hidden), FEW),
    };
    let view = |s: &Step| StepView {
        text: s.text.as_str().into(),
        light: match s.state {
            Progress::Todo => StepLight::Todo,
            Progress::Now => StepLight::Now,
            Progress::Done => StepLight::Done,
        },
    };
    let more = match hidden {
        0 => String::new(),
        _ if shown.all => "Show fewer".into(),
        n => format!("Show {n} more"),
    };
    let rows = steps.iter().skip(from).take(count).map(view).collect();
    (rows, more)
}

/// The step that is worked on, or else the first that isn't done.
fn at(steps: &[Step]) -> usize {
    let next = || steps.iter().position(|s| s.state != Progress::Done);
    now(steps).or_else(next).unwrap_or(steps.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `done` steps, then one that is worked on, up to `all`.
    fn steps(done: usize, all: usize) -> Vec<Step> {
        let state = |i| match i {
            _ if i < done => Progress::Done,
            _ if i == done => Progress::Now,
            _ => Progress::Todo,
        };
        let one = |i: usize| Step {
            text: i.to_string(),
            state: state(i),
        };
        (0..all).map(one).collect()
    }

    #[test]
    fn a_long_list_shows_what_is_near() {
        let shown = |done, all, whole| {
            let whole = Shown {
                all: whole,
                ..Shown::default()
            };
            let (rows, more) = rows(&steps(done, all), whole);
            let texts: Vec<String> = rows.iter().map(|r| r.text.to_string()).collect();
            (texts.join(""), more)
        };
        assert_eq!(shown(1, 5, false), ("01234".into(), "".into()));
        assert_eq!(shown(0, 8, false), ("01234".into(), "Show 3 more".into()));
        assert_eq!(shown(3, 8, false), ("23456".into(), "Show 3 more".into()));
        assert_eq!(shown(8, 8, false), ("34567".into(), "Show 3 more".into()));
        assert_eq!(shown(3, 8, true), ("01234567".into(), "Show fewer".into()));
    }

    #[test]
    fn closes_when_everything_is_done() {
        let default = Shown::default();
        assert!(is_open(&steps(1, 3), default) && !is_open(&steps(3, 3), default));
        let chosen = Shown {
            open: Some(true),
            all: false,
        };
        assert!(is_open(&steps(3, 3), chosen));
    }
}
