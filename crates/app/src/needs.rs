//! What a session asks the person: a permission request, questions with choices, the go for a plan, or a decision on
//! what it has done.
use crate::plan::PullRow;
use crate::rows::{pieces_of, remark};
use crate::{Choice, Line, NeedView, Piece, Question, Remark, clock};
use hub_core::asked::{Ask, about, all_of, items, of_request};
use hub_core::markdown::{asked, typed};
use hub_core::question::Question as Asked;
use hub_core::session::{Need, Session};
use hub_core::wire::Answer;
use serde_json::Value;
use slint::{Model, ModelRc, VecModel};
use std::collections::BTreeMap;
use std::rc::Rc;

/// The questions of one need, with what the person has picked and written so far.
pub type Questions = Rc<VecModel<Question>>;

/// What the window needs of it.
pub trait InWindow {
    fn questions(&self) -> Questions;
    /// `more` is how many others wait in the same session.
    fn view(&self, session: &Session, questions: &Questions, more: usize) -> NeedView;
}

impl InWindow for Ask<'_> {
    fn questions(&self) -> Questions {
        match self {
            Ask::Need(need) => questions(need),
            Ask::Question(q) => Rc::new([with_choices(q)].into_iter().collect()),
            Ask::Review(..) => Questions::default(),
            Ask::Go(_, gate) => {
                let one = |q: &String| Question {
                    text: q.as_str().into(),
                    pieces: pieces_of(q, typed(q)),
                    ..Default::default()
                };
                Rc::new(gate.questions.iter().map(one).collect())
            }
        }
    }

    fn view(&self, session: &Session, questions: &Questions, more: usize) -> NeedView {
        let (waited, long) = clock::waited(self.since(), clock::now());
        let view = NeedView {
            waited: waited.into(),
            long,
            id: self.id(session).into(),
            from: session.name.as_str().into(),
            session: session.id.as_str().into(),
            more: more as i32,
            questions: questions.clone().into(),
            ready: is_ready(questions),
            ..Default::default()
        };
        match self {
            Ask::Need(need) => view_of_need(need, view),
            // It says it all.
            Ask::Question(_) => view,
            Ask::Go(plan, _) => NeedView {
                title: "Start this plan?".into(),
                about: plan.title.as_str().into(),
                plan: true,
                ..with_lines(items(plan).map(plain).collect(), view)
            },
            Ask::Review(r, pull) => NeedView {
                title: r.summary.as_str().into(),
                about: r.details.as_str().into(),
                review: true,
                pull: PullRow::of(*pull).view(),
                ..view
            },
        }
    }
}

/// The go for a plan that is on the screen already.
pub fn go_beside_plan(view: NeedView) -> NeedView {
    NeedView {
        title: "Waiting for your go".into(),
        about: Default::default(),
        lines: Default::default(),
        more: 0,
        ..view
    }
}

/// Nothing is left to answer.
pub fn is_ready(questions: &Questions) -> bool {
    answers(questions).is_some()
}

fn plain(text: String) -> Line {
    Line {
        text: text.into(),
        sign: 0,
    }
}

fn questions(need: &Need) -> Questions {
    let all = need.input["questions"].as_array().into_iter().flatten();
    let s = |v: &Value, k: &str| v[k].as_str().unwrap_or("").to_string();
    let one = |q: &Value| Question {
        text: s(q, "question").into(),
        pieces: in_pieces(&s(q, "question")),
        multi: q["multiSelect"] == true,
        options: model(
            q["options"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| Choice {
                    label: s(o, "label").into(),
                    about: remarks(&s(o, "description"), None),
                    ..Default::default()
                }),
        ),
        other: Default::default(),
    };
    Rc::new(all.map(one).collect())
}

fn in_pieces(question: &str) -> ModelRc<Piece> {
    pieces_of(question, asked(question))
}

/// What a choice leads to, and why it is recommended if it is.
fn remarks(about: &str, why: Option<&str>) -> ModelRc<Remark> {
    let advice = why.map(|why| match why.is_empty() {
        true => "Recommended".to_string(),
        false => format!("Recommended: {why}"),
    });
    let about = Some(about).filter(|a| !a.is_empty());
    let one = |text: &str, advice| Remark {
        text: remark(text),
        advice,
    };
    let all = [about.map(|a| one(a, false)), advice.map(|a| one(&a, true))];
    model(all.into_iter().flatten())
}

fn with_choices(q: &Asked) -> Question {
    let one = |(at, c): (usize, &hub_core::question::Choice)| Choice {
        label: c.label.as_str().into(),
        about: remarks(&c.leads_to, (at + 1 == q.recommend).then_some(&q.why)),
        picked: false,
    };
    Question {
        text: q.text.as_str().into(),
        pieces: in_pieces(&q.text),
        options: model(q.choices.iter().enumerate().map(one)),
        ..Default::default()
    }
}

/// The person picked an option, or took it back.
pub fn pick(questions: &Questions, question: usize, option: usize) {
    let Some(q) = questions.row_data(question) else {
        return;
    };
    for (at, o) in q.options.iter().enumerate() {
        let picked = match at == option {
            true => !o.picked,
            // One answer replaces another.
            false => o.picked && q.multi,
        };
        q.options.set_row_data(at, Choice { picked, ..o });
    }
    if !q.multi && !q.other.is_empty() {
        let other = Default::default();
        questions.set_row_data(question, Question { other, ..q });
    }
}

/// The person writes an answer of their own.
pub fn write(questions: &Questions, question: usize, text: &str) {
    let Some(q) = questions.row_data(question) else {
        return;
    };
    if !q.multi && !text.is_empty() {
        for (at, o) in q.options.iter().enumerate().filter(|(_, o)| o.picked) {
            q.options.set_row_data(at, Choice { picked: false, ..o });
        }
    }
    let other = text.into();
    questions.set_row_data(question, Question { other, ..q });
}

/// The answer to a session's questions, once each of them has one.
pub fn answer(questions: &Questions) -> Option<Answer> {
    let all: BTreeMap<_, _> = answers(questions)?.into_iter().collect();
    (!all.is_empty()).then_some(Answer::Choose(all))
}

/// Each question with what the person has answered, once all have an answer.
pub fn answers(questions: &Questions) -> Option<Vec<(String, String)>> {
    let one = |q: Question| {
        let picked = q.options.iter().filter(|o| o.picked).map(|o| o.label);
        let own = Some(q.other.trim().into()).filter(|t: &slint::SharedString| !t.is_empty());
        let all: Vec<_> = picked.chain(own).map(String::from).collect();
        (!all.is_empty()).then(|| (q.text.into(), all.join(", ")))
    };
    questions.iter().map(one).collect()
}

fn view_of_need(need: &Need, view: NeedView) -> NeedView {
    if need.is_question() {
        // The question says it all.
        return view;
    }
    let mut title = of_request(&need.tool, &need.input);
    if let Some(first) = title.get_mut(..1) {
        first.make_ascii_uppercase();
    }
    NeedView {
        title: title.into(),
        about: about(need).into(),
        ..with_lines(lines(need), view)
    }
}

fn with_lines(lines: Vec<Line>, view: NeedView) -> NeedView {
    NeedView {
        rows: rows(&lines) as i32,
        lines: model(lines.into_iter()),
        ..view
    }
}

/// All of the command or change, since the person is about to allow it.
fn lines(need: &Need) -> Vec<Line> {
    let text = all_of(need);
    let is_change = matches!(need.tool.as_str(), "Edit" | "Write");
    // A change begins with the path, which has its own place.
    let lines = text.lines().skip(usize::from(is_change));
    let sign = |l: &str| match l.chars().next() {
        Some('+') if is_change => 1,
        Some('-') if is_change => -1,
        _ => 0,
    };
    lines
        .map(|l| Line {
            sign: sign(l),
            text: l.into(),
        })
        .collect()
}

/// Roughly how many rows the lines take when the long ones are broken.
fn rows(lines: &[Line]) -> usize {
    let one = |l: &Line| l.text.chars().count().div_ceil(95).max(1);
    lines.iter().map(one).sum()
}

fn model<T: Clone + 'static>(all: impl Iterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(all.collect::<VecModel<T>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::asked::asked_by;
    use hub_core::session::State;
    use serde_json::json;

    fn need(tool: &str, input: Value) -> Need {
        Need {
            id: "n".into(),
            tool: tool.into(),
            input,
            asked: 0,
        }
    }

    #[test]
    fn answers_are_what_was_picked_and_written() {
        let q = questions(&need(
            "AskUserQuestion",
            json!({"questions":[
                {"question":"One?","options":[{"label":"A"},{"label":"B"}]},
                {"question":"Many?","multiSelect":true,"options":[{"label":"C"},{"label":"D"}]}]}),
        ));
        assert_eq!(answer(&q), None);
        pick(&q, 0, 0);
        pick(&q, 0, 1);
        assert_eq!(answer(&q), None, "the second has no answer yet");
        pick(&q, 1, 0);
        pick(&q, 1, 1);
        write(&q, 1, " E ");
        let is = |one: &str, many: &str| {
            let all = [("One?".into(), one.into()), ("Many?".into(), many.into())];
            Some(Answer::Choose(all.into()))
        };
        assert_eq!(answer(&q), is("B", "C, D, E"));
        // Where one answer is wanted, the last one counts.
        write(&q, 0, "neither");
        assert_eq!(answer(&q), is("neither", "C, D, E"));
        pick(&q, 0, 0);
        pick(&q, 1, 0);
        assert_eq!(answer(&q), is("A", "D, E"));
        pick(&q, 0, 0);
        assert_eq!(answer(&q), None);
    }

    #[test]
    fn all_of_a_change_is_shown() {
        let new: String = (0..5000).map(|n| format!("line {n}\n")).collect();
        let edit = json!({"file_path":"C:\\a\\b.rs","old_string":"- x","new_string":new,"replace_all":true});
        let edit = need("Edit", edit);
        let lines = lines(&edit);
        assert_eq!(lines.len(), 5001);
        assert_eq!((lines[0].sign, lines[0].text.as_str()), (-1, "-- x"));
        assert_eq!(lines[5000].sign, 1);
        assert_eq!(about(&edit), "C:\\a\\b.rs\nEvery place in the file.");
        // A command that begins with a sign isn't a change.
        let command = need("Bash", json!({"command":"-x\n+y"}));
        assert!(self::lines(&command).iter().all(|l| l.sign == 0));
    }

    #[test]
    fn a_plan_waits_until_the_orchestrator_is_at_it() {
        let samples = crate::samples::samples();
        let mut session = samples
            .into_iter()
            .find(|s| s.session.plan.as_ref().is_some_and(|p| p.gate.is_some()))
            .unwrap()
            .session;
        session.questions.clear();
        let waits = |s: &Session| asked_by(s).len() == 1;
        assert!(waits(&session));
        let id = |s: &Session| asked_by(s)[0].id(s);
        let before = id(&session);
        session.plan.as_mut().unwrap().items.pop();
        assert_ne!(id(&session), before, "the go is for what was seen");

        let gate = session.plan.as_mut().unwrap().gate.as_mut().unwrap();
        gate.heard = true;
        session.state = State::Working;
        assert!(!waits(&session));
        session.state = State::Idle;
        assert!(waits(&session));
        session.put_away = true;
        assert!(!waits(&session));
    }

    #[test]
    fn a_question_says_what_is_recommended() {
        let input = json!({"name":"n","question":"Now?","recommend":2,"why":"It is safer",
            "choices":[{"label":"Now"},{"label":"Later","leads_to":"A week"}]});
        let asked = hub_core::question::change(&[], &input, "id".into(), 7).unwrap();
        let ask = Ask::Question(&asked[0]);
        let q = ask.questions();
        let choice = |n| q.row_data(0).unwrap().options.row_data(n).unwrap();
        let about = |n| choice(n).about.iter().collect::<Vec<_>>();
        let one = |text, advice| Remark {
            text: remark(text),
            advice,
        };
        assert_eq!(about(0), []);
        let second = [one("A week", false), one("Recommended: It is safer", true)];
        assert_eq!(about(1), second);
        pick(&q, 0, 1);
        let is = Answer::Choose([("Now?".into(), "Later".into())].into());
        assert_eq!(answer(&q), Some(is));
    }

    #[test]
    fn a_review_waits_until_it_is_decided() {
        let samples = crate::samples::samples();
        let mut all = samples.into_iter().map(|s| s.session);
        let session = all.find(|s| s.review().is_some()).unwrap();
        let ask = asked_by(&session)[0];
        let view = ask.view(&session, &ask.questions(), 0);
        assert!(view.review && view.long && view.waited.contains("2 h 40 min"));
        assert!(view.pull.url.ends_with("/pull/97"));
        assert_eq!(view.pull.text, "PR 97 · Approved");
        let waits = |change: fn(&mut Session)| {
            let mut s = session.clone();
            change(&mut s);
            !asked_by(&s).is_empty()
        };
        assert!(waits(|s| s.pull = None));
        assert!(!waits(|s| s.state = State::Working));
        assert!(!waits(|s| s.reported.as_mut().unwrap().seen = true));
        assert!(!waits(|s| s.reported.as_mut().unwrap().kind = "DONE".into()));
        let merged = Some(hub_core::pull::PullState::Merged);
        let mut over = session.clone();
        over.pull.as_mut().unwrap().state = merged;
        assert!(asked_by(&over).is_empty());
    }
}
