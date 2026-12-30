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
        if input["waiting_for_go"] == true || !questions.is_empty() {
            plan.gate = Some(Gate {
                questions,
                ..Gate::default()
            });
        }
        Ok(plan)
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
