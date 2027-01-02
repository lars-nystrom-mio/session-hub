//! An orchestrator's plan as the panel shows it: each item with what it waits for and how far it is.
use crate::words::of_pull;
use crate::{Light, PlanRow, PullView, RailPart};
use hub_core::plan::{Item, Plan, Start, in_several_repos, number, short};
use hub_core::pull::Pull;
use slint::{ModelRc, VecModel};

/// The session that works on an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Worker {
    pub id: String,
    pub light: Light,
    /// Its state in a few words.
    pub about: String,
    pub pull: PullRow,
    pub sandbox: bool,
    pub never_asks: bool,
}

/// A session's pull request. Empty when it has none.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PullRow {
    pub text: String,
    pub light: Light,
    pub url: String,
}

impl PullRow {
    pub fn of(pull: Option<&Pull>) -> Self {
        let Some(p) = pull else {
            return Self::default();
        };
        let (text, light) = of_pull(p);
        let url = p.url.clone();
        PullRow { text, light, url }
    }

    pub fn view(&self) -> PullView {
        PullView {
            text: self.text.as_str().into(),
            light: self.light,
            url: self.url.as_str().into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// `#12`, or nothing for an item that has a short name instead of a number.
    pub number: String,
    pub title: String,
    pub about: String,
    pub light: Light,
    /// It waits for a decision.
    pub held: bool,
    pub skipped: bool,
    /// Only for others to be finished, so the person can have it start anyway.
    pub waits: bool,
    /// Its key in the plan.
    pub key: String,
    /// Empty when no session works on it.
    pub session: String,
    pub pull: PullRow,
    /// It runs in a sandbox, or is to.
    pub sandbox: bool,
    /// It doesn't ask for permission there.
    pub never_asks: bool,
    /// The person can choose where it runs.
    pub places: bool,
    pub rail: Vec<RailPart>,
}

/// `worker` finds the session for an item's key, and `finished` says whether others can build on it.
pub fn rows(
    plan: &Plan,
    worker: impl Fn(&str) -> Option<Worker>,
    finished: impl Fn(&str) -> bool,
) -> Vec<Row> {
    let workers: Vec<_> = plan.items.iter().map(|i| worker(&i.key())).collect();
    let place = |key: &str| plan.items.iter().position(|i| i.key() == key);
    let one = |(at, i): (usize, &Item)| {
        // The column with the numbers has no room for it.
        let repo = |about: &str| match in_several_repos(plan) {
            true => format!("{}: {about}", i.repo),
            false => about.into(),
        };
        let row = Row {
            number: number(i).unwrap_or_default(),
            title: i.title.clone(),
            skipped: i.start == Start::Skip,
            key: i.key(),
            ..Row::default()
        };
        if let Some(w) = &workers[at] {
            return Row {
                about: repo(&w.about),
                light: w.light,
                session: w.id.clone(),
                pull: w.pull.clone(),
                sandbox: w.sandbox,
                never_asks: w.never_asks,
                skipped: false,
                ..row
            };
        }
        if plan.over && i.start != Start::Skip {
            return Row {
                about: "Not done".into(),
                ..row
            };
        }
        let left = plan.waits_for(i, &finished);
        let left: Vec<_> = left.into_iter().map(|a| short(plan, a)).collect();
        let (held, skipped) = (i.start == Start::Hold, i.start == Start::Skip);
        let mut about = match i.start {
            Start::Skip => "Skipped".to_string(),
            Start::Hold => "On hold".into(),
            _ if !left.is_empty() => format!("After {}", left.join(", ")),
            _ if plan.gate.is_some() => "Starts on your go".into(),
            Start::Later if i.after.is_empty() => "Later".into(),
            _ => "Next".into(),
        };
        if held && !left.is_empty() {
            about += &format!(", after {}", left.join(", "));
        }
        if i.proposed && !left.is_empty() {
            about += ", a suggestion";
        }
        if let Some(q) = i.question.filter(|_| plan.gate.is_some()) {
            about += &format!(": Q{q}");
        }
        if skipped && !i.reason.is_empty() {
            // The dash instead of a dot says that it is skipped.
            about = capitalized(&i.reason);
        } else if !i.reason.is_empty() {
            about += &format!(": {}", i.reason);
        }
        Row {
            about: repo(&about),
            held,
            waits: !held && !skipped && !left.is_empty() && plan.gate.is_none(),
            ..row
        }
    };
    let mut rows: Vec<_> = plan.items.iter().enumerate().map(one).collect();

    // The lines between items that wait for each other. Two that would cover each other get a lane each.
    let mut edges = vec![];
    for (to, i) in plan.items.iter().enumerate() {
        for from in i.after.iter().filter_map(|a| place(a)) {
            edges.push((from.min(to), from.max(to), to, from, i.proposed));
        }
    }
    edges.sort_by_key(|&(top, end, ..)| (end - top, top));
    let mut lanes: Vec<Vec<(usize, usize, usize)>> = vec![];
    for (top, end, to, from, proposed) in edges {
        let clash = |&(t, e, other): &(usize, usize, usize)| top < e && t < end && other != to;
        let lane = lanes.iter().position(|l| !l.iter().any(clash));
        let lane = lane.unwrap_or_else(|| {
            lanes.push(vec![]);
            lanes.len() - 1
        });
        lanes[lane].push((top, end, to));
        for (at, row) in rows.iter_mut().enumerate().take(end + 1).skip(top) {
            row.rail.push(RailPart {
                // More than this don't fit. They share the last one.
                lane: lane.min(MOST_LANES - 1) as i32,
                up: at > top,
                down: at < end,
                stub: at == top || at == end,
                met: finished(&plan.items[from].key()),
                proposed,
            });
        }
    }
    rows
}

fn capitalized(text: &str) -> String {
    let mut all = text.chars();
    let first = all.next().into_iter().flat_map(char::to_uppercase);
    first.collect::<String>() + all.as_str()
}

const MOST_LANES: usize = 4;

/// Such as "1 of 5 done, 2 running, 1 waiting, 1 needs you".
pub fn tally(rows: &[Row]) -> String {
    let count = |l: Light| rows.iter().filter(|r| r.light == l).count();
    let all = rows.iter().filter(|r| !r.skipped).count();
    let mut parts = vec![format!("{} of {all} done", count(Light::Done))];
    for (light, one, several) in [
        (Light::Working, "running", "running"),
        (Light::Paused, "waiting", "waiting"),
        (Light::Waiting, "needs you", "need you"),
        (Light::Failed, "stopped by an error", "stopped by errors"),
    ] {
        match count(light) {
            0 => {}
            1 => parts.push(format!("1 {one}")),
            n => parts.push(format!("{n} {several}")),
        }
    }
    parts.join(", ")
}

pub fn model(rows: &[Row]) -> ModelRc<PlanRow> {
    let one = |r: &Row| PlanRow {
        number: r.number.as_str().into(),
        title: r.title.as_str().into(),
        about: r.about.as_str().into(),
        light: r.light,
        held: r.held,
        skipped: r.skipped,
        waits: r.waits,
        key: r.key.as_str().into(),
        sandbox: r.sandbox,
        never_asks: r.never_asks,
        places: r.places,
        session: r.session.as_str().into(),
        pull: r.pull.view(),
        rail: ModelRc::new(VecModel::from(r.rail.clone())),
    };
    ModelRc::new(rows.iter().map(one).collect::<VecModel<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::plan::full_title;
    use serde_json::{Value, json};

    fn plan(items: Value, questions: Value) -> Plan {
        Plan::read(&json!({"items":items,"questions":questions})).unwrap()
    }
    fn item(id: u32, start: &str, after: &[&str]) -> Value {
        json!({"repo":"a","id":id,"title":"t","start":start,"after":after})
    }
    fn done(key: &str) -> Option<Worker> {
        (key == "a#1").then(|| Worker {
            id: "s1".into(),
            light: Light::Done,
            about: "Done: ok".into(),
            pull: PullRow::default(),
            sandbox: false,
            never_asks: false,
        })
    }

    #[test]
    fn items_say_what_they_wait_for() {
        let mut held = item(4, "hold", &[]);
        held["question"] = 1.into();
        let mut skipped = item(5, "skip", &[]);
        skipped["reason"] = "not ours".into();
        let items = json!([
            item(1, "now", &[]),
            item(2, "later", &["1"]),
            item(3, "later", &["1", "2"]),
            held,
            skipped
        ]);
        let plan = plan(items, json!(["Q?"]));
        let about = |p: &Plan, w: fn(&str) -> Option<Worker>| -> Vec<String> {
            rows(p, w, |key| w(key).is_some())
                .into_iter()
                .map(|r| r.about)
                .collect()
        };
        assert_eq!(
            about(&plan, |_| None),
            [
                "Starts on your go",
                "After #1",
                "After #1, #2",
                "On hold: Q1",
                "Not ours"
            ]
        );
        let going = Plan { gate: None, ..plan };
        assert_eq!(
            about(&going, done),
            ["Done: ok", "Next", "After #2", "On hold", "Not ours"]
        );
        let rows = rows(&going, done, |key| key == "a#1");
        assert_eq!(rows[0].session, "s1");
        assert_eq!(tally(&rows), "1 of 4 done");
        let waits: Vec<bool> = rows.iter().map(|r| r.waits).collect();
        assert_eq!(waits, [false, false, true, false, false]);
        let over = Plan {
            over: true,
            ..going
        };
        assert_eq!(
            about(&over, done),
            ["Done: ok", "Not done", "Not done", "Not done", "Not ours"]
        );
    }

    #[test]
    fn a_made_up_name_is_not_shown() {
        let named = |repo: &str, id: &str, title: &str, after: &[&str]| json!({"repo":repo,"id":id,"title":title,"start":"later","after":after});
        let one = plan(
            json!([
                named("a", "remove-checks", "Remove the checks", &[]),
                named("a", "pets", "Pets", &["remove-checks", "7"]),
                named("a", "7", "Seven", &[])
            ]),
            json!([]),
        );
        let got = rows(&one, |_| None, |_| false);
        assert_eq!(got[0].number, "");
        assert_eq!(got[2].number, "#7");
        assert_eq!(got[1].about, "After Remove the checks, #7");
        assert_eq!(full_title(&one, &one.items[0]), "Remove the checks");
        assert_eq!(full_title(&one, &one.items[2]), "#7 Seven");

        // The same number may be in both, so the repository is said.
        let two = plan(
            json!([
                named("a", "7", "Seven", &[]),
                named("b", "7", "Other", &["a#7"])
            ]),
            json!([]),
        );
        let got = rows(&two, |_| None, |_| false);
        assert_eq!((&*got[1].number, &*got[1].about), ("#7", "b: After a#7"));
    }

    fn lanes(rows: &[Row]) -> i32 {
        let all = rows.iter().flat_map(|r| &r.rail);
        all.map(|p| p.lane + 1).max().unwrap_or(0)
    }

    #[test]
    fn lines_that_would_cover_each_other_get_a_lane_each() {
        // 1 to 3 passes 2, where 2 to 4 begins.
        let items = json!([
            item(1, "now", &[]),
            item(2, "now", &[]),
            item(3, "later", &["1"]),
            item(4, "later", &["2"])
        ]);
        let rows = rows(&plan(items, json!([])), done, |key| key == "a#1");
        assert_eq!(lanes(&rows), 2);
        let second = &rows[1].rail;
        assert_eq!(second.len(), 2);
        assert!(second.iter().any(|p| p.up && p.down && !p.stub && p.met));
        assert!(second.iter().any(|p| !p.up && p.down && p.stub && !p.met));
        // One after the other fits in one lane.
        let items = json!([
            item(1, "now", &[]),
            item(2, "later", &["1"]),
            item(3, "later", &["2"])
        ]);
        assert_eq!(
            lanes(&super::rows(&plan(items, json!([])), done, |key| key == "a#1")),
            1
        );
    }
}
