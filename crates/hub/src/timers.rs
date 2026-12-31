//! What a session has under way between its turns: commands and the like that run on, and timers that it has set
//! itself. They only live in its process, so the process has to stay until they are over.
//!
//! When a conversation is resumed, Claude Code sets the timers from `CronCreate` again that are still to come. Nothing
//! else comes back.
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Kept in the record, so that the next hub knows what ended with this one.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Running {
    /// It has a process, or had one when its hub ended.
    pub awake: bool,
    /// How many commands and the like run on.
    pub background: usize,
    pub timers: Timers,
}

impl Running {
    pub fn is_empty(&self) -> bool {
        self.background == 0 && self.timers.is_empty()
    }

    /// Its process has ended for good, or ends because the person wants it to.
    pub fn end(&mut self) {
        (self.awake, self.background) = (false, 0);
    }

    /// Whether something has ended with the process that won't come back. `now` is in milliseconds since 1970.
    pub fn has_lost(&self, now: u64) -> bool {
        self.background > 0 || self.timers.0.iter().any(|t| !t.comes_back(now))
    }

    /// A new process begins. `resumed` when it has the conversation from before.
    pub fn begin(&mut self, resumed: bool, now: u64) {
        (self.awake, self.background) = (true, 0);
        self.timers.0.retain(|t| resumed && t.comes_back(now));
    }
}

/// A session has at most one of these. A new one takes the place of the last.
const WAKEUP: &str = "wakeup";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Timers(Vec<Timer>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Timer {
    id: String,
    /// When it goes off, in milliseconds since 1970. `None` for one that goes off again and again.
    once: Option<u64>,
    /// When Claude Code gives up one that repeats.
    expires: Option<u64>,
}

impl Timer {
    fn comes_back(&self, now: u64) -> bool {
        let ahead = |at: Option<u64>| at.is_none_or(|at| at > now);
        self.id != WAKEUP && ahead(self.once) && ahead(self.expires)
    }
}

impl Timers {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Learn from a line from Claude Code. `now` is in milliseconds since 1970.
    pub fn hear(&mut self, line: &Value, now: u64) {
        match line["type"].as_str() {
            // It begins a turn because one went off. When that was due is only told for some.
            Some("command_lifecycle")
                if line["state"] == "started" && line["wakeup_source"].is_string() =>
            {
                self.0.retain(|t| t.once.is_none_or(|at| at > now));
            }
            Some("user") => self.set(&line["tool_use_result"], now),
            Some("assistant") => {
                let blocks = line["message"]["content"].as_array().into_iter().flatten();
                for b in blocks.filter(|b| b["name"] == "CronDelete") {
                    self.0.retain(|t| b["input"]["id"] != t.id.as_str());
                }
            }
            _ => {}
        }
    }

    /// From what a tool returned.
    fn set(&mut self, result: &Value, now: u64) {
        // A job that repeats has parts of a millisecond in it.
        let time = |k: &str| result[k].as_f64().map(|t| t as u64);
        let (id, once) = if let Some(at) = time("scheduledFor") {
            self.0.retain(|t| t.id != WAKEUP);
            if at == 0 {
                return; // it was called off
            }
            (WAKEUP, Some(at))
        } else if let (Some(id), Some(at)) = (result["id"].as_str(), time("nextFireAt")) {
            (id, (result["recurring"] != true).then_some(at))
        } else {
            return;
        };
        self.0.push(Timer {
            id: id.into(),
            once,
            expires: time("maxAgeMs").map(|age| now + age),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // As Claude Code 2.1.358 writes them.
    fn returned(result: Value) -> Value {
        json!({"type":"user","parent_tool_use_id":null,"tool_use_result":result})
    }

    fn went_off() -> Value {
        json!({"type":"command_lifecycle","state":"started","wakeup_source":"schedule_wakeup"})
    }

    #[test]
    fn one_that_has_gone_off_is_gone() {
        let mut timers = Timers::default();
        let wakeup = |at: u64| returned(json!({"scheduledFor":at,"clampedDelaySeconds":60}));
        timers.hear(&wakeup(1000), 0);
        timers.hear(&json!({"type":"command_lifecycle","state":"started"}), 2000);
        assert!(!timers.is_empty());
        timers.hear(&went_off(), 1000);
        assert!(timers.is_empty());

        timers.hear(&wakeup(1000), 0);
        timers.hear(&wakeup(5000), 0);
        timers.hear(&went_off(), 2000);
        assert!(!timers.is_empty());
        timers.hear(
            &returned(json!({"scheduledFor":0,"stopped":true,"cancelledWakeups":1})),
            2000,
        );
        assert!(timers.is_empty());
    }

    #[test]
    fn only_jobs_that_are_still_to_come_survive_a_new_process() {
        let mut running = Running::default();
        running.begin(false, 0);
        let job = |id: &str, recurring: bool, at: u64| {
            returned(json!({"id":id,"recurring":recurring,"nextFireAt":at,"maxAgeMs":9000}))
        };
        running.timers.hear(&job("repeats", true, 1000), 0);
        running.timers.hear(&job("later", false, 5000), 0);
        assert!(!running.has_lost(4000));
        // One was due while nothing ran.
        assert!(running.has_lost(6000));
        running.begin(true, 6000);
        assert!(!running.has_lost(6000) && !running.is_empty());
        assert!(running.has_lost(9000));

        running
            .timers
            .hear(&returned(json!({"scheduledFor":8000})), 6000);
        assert!(running.has_lost(6000));
        running.begin(false, 6000);
        assert!(running.is_empty());
        running.background = 1;
        assert!(running.has_lost(6000));
        running.end();
        assert_eq!(running, Running::default());
    }

    #[test]
    fn one_that_repeats_stays_until_it_is_removed() {
        let mut timers = Timers::default();
        let job = |id: &str, recurring: bool, at: f64| {
            returned(json!({"id":id,"recurring":recurring,"durable":false,"nextFireAt":at}))
        };
        timers.hear(&job("a", true, 1000.5), 0);
        timers.hear(&job("b", false, 1000.0), 0);
        timers.hear(&went_off(), 1001);
        let delete = |id: &str| {
            json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","name":"CronDelete","input":{"id":id}}]}})
        };
        timers.hear(&delete("b"), 1001);
        assert!(!timers.is_empty());
        timers.hear(&delete("a"), 1001);
        assert!(timers.is_empty());
        timers.hear(&returned(json!({"file":{"filePath":"a"}})), 0);
        assert!(timers.is_empty());
    }
}
