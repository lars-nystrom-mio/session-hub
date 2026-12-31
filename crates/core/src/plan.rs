//! What an orchestrator plans to have done, and in what order. The hub starts nothing from it, but holds deliveries
//! back while it waits for the person's go.
use crate::line;
use serde::{Deserialize, Serialize};
use serde_json::Value;

const MOST_ITEMS: usize = 60;
const MOST_QUESTIONS: usize = 9;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub title: String,
    pub items: Vec<Item>,
    /// It waits for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gate: Option<Gate>,
    /// The orchestrator is done with it. It is only there to show how it went.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Gate {
    /// Microseconds since 1970.
    pub since: u64,
    /// What the person has to answer along with the go.
    #[serde(default)]
    pub questions: Vec<String>,
    /// The person has written something since. It may have been the go, so the orchestrator can lift the gate.
    #[serde(default)]
    pub heard: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    /// The repository's name. The same number in two of them is two items.
    pub repo: String,
    /// The number of an issue or work item, or a short name.
    pub id: String,
    pub title: String,
    /// Bug, story and the like. May be empty.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub kind: String,
    pub start: Start,
    /// The keys of the items that have to be finished first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<String>,
    /// The person hasn't agreed to the order in `after`.
    #[serde(default)]
    pub proposed: bool,
    /// The person has decided that it starts without waiting for those.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub early: bool,
    /// Why it is held or skipped.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub reason: String,
    /// The question that it is held for, counted from 1.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Start {
    /// At once, or as soon as the person has given the go.
    Now,
    /// After others.
    Later,
    /// It waits for a decision.
    Hold,
    /// It gets no session.
    Skip,
}

impl Item {
    /// Names the item in `after`, and in the session that works on it.
    pub fn key(&self) -> String {
        format!("{}#{}", self.repo, self.id)
    }
}

impl Plan {
    pub fn item(&self, key: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.key() == key)
    }

    /// The keys of what an item still has to wait for. What is skipped is never finished, so nothing waits for it.
    pub fn waits_for<'a>(
        &'a self,
        item: &'a Item,
        finished: impl Fn(&str) -> bool,
    ) -> Vec<&'a str> {
        let skipped = |key: &str| self.item(key).is_some_and(|i| i.start == Start::Skip);
        let after = item.after.iter().map(String::as_str);
        after
            .filter(|a| !item.early && !skipped(a) && !finished(a))
            .collect()
    }

    /// An item that waits for itself by way of others, so that none of them could ever start.
    fn circle(&self) -> Option<&Item> {
        // Take away what waits for nothing that is left, until nothing changes.
        let mut left: Vec<&Item> = self.items.iter().collect();
        loop {
            let before = left.len();
            let keys: Vec<String> = left.iter().map(|i| i.key()).collect();
            left.retain(|i| i.after.iter().any(|a| keys.contains(a)));
            if left.len() == before {
                return left.first().copied();
            }
        }
    }

    /// The item that a session's name points out: `remove-checks` for one with that id, and `12-gift-cards` for number
    /// 12. None when several fit, such as the same number in two repositories.
    pub fn named(&self, session: &str) -> Option<&Item> {
        let first = session.split('-').next().unwrap_or("");
        let fits = |i: &&Item| {
            let number = i.id.chars().all(|c| c.is_ascii_digit());
            i.id.eq_ignore_ascii_case(session) || (number && i.id == first)
        };
        let mut all = self.items.iter().filter(fits);
        all.next().filter(|_| all.next().is_none())
    }

    /// A plan as an orchestrator writes it, or what is wrong with it, in words for the orchestrator.
    pub fn read(input: &Value) -> Result<Plan, String> {
        let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let mut plan = Plan {
            title: line(&input["title"], 200),
            ..Plan::default()
        };
        let questions: Vec<String> = list(&input["questions"])
            .iter()
            .map(|q| line(q, 500))
            .filter(|q| !q.is_empty())
            .collect();
        if questions.len() > MOST_QUESTIONS {
            return Err(format!("Ask at most {MOST_QUESTIONS} questions."));
        }
        for v in list(&input["items"]) {
            let (repo, id) = (line(&v["repo"], 100), line(&v["id"], 60));
            let id = id.trim_start_matches('#').to_string();
            if repo.is_empty() || id.is_empty() || repo.contains('#') || id.contains('#') {
                return Err("Every item needs a repo and an id, without a # in them.".into());
            }
            let start = serde_json::from_value(v["start"].clone())
                .map_err(|_| format!("The start of {repo}#{id} is now, later, hold or skip."))?;
            let after = list(&v["after"]).iter().map(|a| line(a, 170)).collect();
            let question = v["question"].as_u64().map(|q| q as usize);
            if question.is_some_and(|q| q == 0 || q > questions.len()) {
                return Err(format!(
                    "{repo}#{id} waits for a question that isn't there."
                ));
            }
            let item = Item {
                title: line(&v["title"], 200),
                kind: line(&v["kind"], 30),
                start,
                after,
                proposed: v["proposed"] == true,
                early: false,
                reason: line(&v["reason"], 300),
                question,
                repo,
                id,
            };
            if plan.item(&item.key()).is_some() {
                return Err(format!("{} is there twice.", item.key()));
            }
            plan.items.push(item);
        }
        if plan.items.is_empty() || plan.items.len() > MOST_ITEMS {
            return Err(format!("Give between 1 and {MOST_ITEMS} items."));
        }
        let keys: Vec<String> = plan.items.iter().map(Item::key).collect();
        for item in &mut plan.items {
            let own = item.key();
            for a in &mut item.after {
                let bare = a.trim_start_matches('#');
                if !bare.contains('#') {
                    // Without a repository it is one in the same.
                    *a = format!("{}#{bare}", item.repo);
                }
                if !keys.contains(a) || *a == own {
                    return Err(format!(
                        "{own} can't wait for {a}, which isn't another item in the plan."
                    ));
                }
            }
        }
        if let Some(item) = plan.circle() {
            return Err(format!(
                "{} waits for itself by way of others in the plan.",
                item.key()
            ));
        }
        if input["waiting_for_go"] == true || !questions.is_empty() {
            plan.gate = Some(Gate {
                questions,
                ..Gate::default()
            });
        }
        Ok(plan)
    }
}

pub fn in_several_repos(plan: &Plan) -> bool {
    let repo = plan.items.first().map(|i| &i.repo);
    plan.items.iter().any(|i| Some(&i.repo) != repo)
}

/// `#12`. An orchestrator makes up a short name for what has no issue, and nobody else knows it.
pub fn number(i: &Item) -> Option<String> {
    let is_number = i.id.bytes().all(|b| b.is_ascii_digit());
    is_number.then(|| format!("#{}", i.id))
}

/// An item where others are said to wait for it: its number, with the repository if there are several, or its title.
pub fn short(plan: &Plan, key: &str) -> String {
    let Some(i) = plan.item(key) else {
        return key.into();
    };
    match number(i) {
        Some(_) if in_several_repos(plan) => key.into(),
        Some(number) => number,
        None => i.title.clone(),
    }
}

/// An item's number as in `short`, and its title. Only the title if it has no number.
pub fn full_title(plan: &Plan, i: &Item) -> String {
    match number(i) {
        Some(_) => format!("{} {}", short(plan, &i.key()), i.title),
        None => i.title.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_same_number_in_two_repositories_is_two_items() {
        let plan = Plan::read(&json!({"title":"Checkout\n3.2","items":[
            {"repo":"shop","id":12,"title":"A","start":"now"},
            {"repo":"stock","id":"#12","title":"B","start":"later","after":["shop#12"]},
            {"repo":"stock","id":"13","title":"C","start":"later","after":["#12"],"proposed":true}]}))
        .unwrap();
        assert_eq!(plan.title, "Checkout 3.2");
        let keys: Vec<_> = plan.items.iter().map(Item::key).collect();
        assert_eq!(keys, ["shop#12", "stock#12", "stock#13"]);
        assert_eq!(plan.items[1].after, ["shop#12"]);
        assert_eq!(plan.items[2].after, ["stock#12"]);
        assert_eq!(plan.gate, None);
    }

    #[test]
    fn an_item_waits_for_what_is_not_finished() {
        let item = |id: u32, start: &str, after: &[&str]| json!({"repo":"a","id":id,"title":"t","start":start,"after":after});
        let mut plan = Plan::read(&json!({"items":[
            item(1, "now", &[]), item(2, "skip", &[]), item(3, "now", &[]), item(4, "later", &["1", "2", "3"])]}))
        .unwrap();
        let left = |p: &Plan| -> Vec<String> {
            let all = p.waits_for(&p.items[3], |key| key == "a#1");
            all.into_iter().map(Into::into).collect()
        };
        assert_eq!(left(&plan), ["a#3"]);
        plan.items[3].early = true;
        assert!(left(&plan).is_empty());
    }

    #[test]
    fn a_name_points_out_an_item() {
        let item = |repo: &str, id: &str| json!({"repo":repo,"id":id,"title":"t","start":"now"});
        let plan = Plan::read(&json!({"items":[
            item("shop", "12"), item("shop", "13"), item("stock", "13"), item("shop", "remove-checks")]}))
        .unwrap();
        let named = |name: &str| plan.named(name).map(Item::key);
        assert_eq!(named("remove-checks").unwrap(), "shop#remove-checks");
        assert_eq!(named("12").unwrap(), "shop#12");
        assert_eq!(named("12-gift-cards").unwrap(), "shop#12");
        for none in [
            "13-vat",
            "1",
            "123-x",
            "remove",
            "remove-checks-2",
            "gift-12",
        ] {
            assert_eq!(named(none), None, "{none}");
        }
    }

    #[test]
    fn says_what_is_wrong() {
        let item = |more: Value| {
            let mut i = json!({"repo":"a","id":"1","title":"t","start":"now"});
            i.as_object_mut()
                .unwrap()
                .extend(more.as_object().unwrap().clone());
            i
        };
        let wrong = |items: Value| Plan::read(&json!({"items":items})).unwrap_err();
        assert!(wrong(json!([])).contains("between 1"));
        assert!(wrong(json!([item(json!({"start":"soon"}))])).contains("now, later"));
        assert!(wrong(json!([item(json!({})), item(json!({}))])).contains("twice"));
        assert!(wrong(json!([item(json!({"after":["2"]}))])).contains("a#2"));
        let circle = [
            json!({"after":["2"]}),
            json!({"id":"2","after":["3"]}),
            json!({"id":"3","after":["2"]}),
        ];
        assert!(wrong(circle.map(item).into_iter().collect()).contains("waits for itself"));
        assert!(wrong(json!([item(json!({"question":1}))])).contains("question"));
        assert!(wrong(json!([item(json!({"repo":""}))])).contains("needs a repo"));
    }

    #[test]
    fn questions_are_a_reason_to_wait() {
        let plan = json!({"questions":["Blue?"],"items":[{"repo":"a","id":"1","title":"t","start":"hold","question":1}]});
        assert_eq!(
            Plan::read(&plan).unwrap().gate.unwrap().questions,
            ["Blue?"]
        );
    }
}
