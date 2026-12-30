//! An orchestrator's plan as the panel shows it: each item with what it waits for and how far it is.
use crate::{Light, PlanRow, RailPart};
use hub_core::plan::{Item, Plan, Start};
use slint::{ModelRc, VecModel};

/// The session that works on an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Worker {
    pub id: String,
    pub light: Light,
    /// Its state in a few words.
    pub about: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub number: String,
    pub title: String,
    pub about: String,
    pub light: Light,
    /// It waits for a decision.
    pub held: bool,
    pub skipped: bool,
    /// Empty when no session works on it.
    pub session: String,
    pub rail: Vec<RailPart>,
}

/// `worker` finds the session for an item's key.
pub fn rows(plan: &Plan, worker: impl Fn(&str) -> Option<Worker>) -> Vec<Row> {
    let workers: Vec<_> = plan.items.iter().map(|i| worker(&i.key())).collect();
    let is_done = |at: usize| {
        let light = workers[at].as_ref().map(|w| w.light);
        light == Some(Light::Done)
    };
    let place = |key: &str| plan.items.iter().position(|i| i.key() == key);
    let one = |(at, i): (usize, &Item)| {
        let row = Row {
            number: short(plan, &i.key()),
            title: i.title.clone(),
            skipped: i.start == Start::Skip,
            ..Row::default()
        };
        if let Some(w) = &workers[at] {
            return Row {
                about: w.about.clone(),
                light: w.light,
                session: w.id.clone(),
                skipped: false,
                ..row
            };
        }
        let left: Vec<_> = i
            .after
            .iter()
            .filter(|a| place(a).is_none_or(|p| !is_done(p)))
            .map(|a| short(plan, a))
            .collect();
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
        Row { about, held, ..row }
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
                met: is_done(from),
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

/// Such as "1 of 5 done, 2 running, 1 needs you".
pub fn tally(rows: &[Row]) -> String {
    let count = |l: Light| rows.iter().filter(|r| r.light == l).count();
    let all = rows.iter().filter(|r| !r.skipped).count();
    let mut parts = vec![format!("{} of {all} done", count(Light::Done))];
    for (light, one, several) in [
        (Light::Working, "running", "running"),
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

/// The number alone, when all items are in one repository.
pub fn short(plan: &Plan, key: &str) -> String {
    let repo = plan.items.first().map(|i| &i.repo);
    let several = plan.items.iter().any(|i| Some(&i.repo) != repo);
    match key.split_once('#') {
        Some((_, id)) if !several => format!("#{id}"),
        _ => key.into(),
    }
}

pub fn model(rows: &[Row]) -> ModelRc<PlanRow> {
    let one = |r: &Row| PlanRow {
        number: r.number.as_str().into(),
        title: r.title.as_str().into(),
        about: r.about.as_str().into(),
        light: r.light,
        held: r.held,
        skipped: r.skipped,
        session: r.session.as_str().into(),
        rail: ModelRc::new(VecModel::from(r.rail.clone())),
    };
    ModelRc::new(rows.iter().map(one).collect::<VecModel<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;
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
            rows(p, w).into_iter().map(|r| r.about).collect()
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
        let rows = rows(&going, done);
        assert_eq!(rows[0].session, "s1");
        assert_eq!(tally(&rows), "1 of 4 done");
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
        let rows = rows(&plan(items, json!([])), done);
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
        assert_eq!(lanes(&super::rows(&plan(items, json!([])), done)), 1);
    }
}
