//! The timers that a session has set itself. They only live in its process, so the process has to stay until they have
//! gone off or been removed.
use serde_json::Value;

/// A session has at most one of these. A new one takes the place of the last.
const WAKEUP: &str = "wakeup";

#[derive(Default)]
pub struct Timers(Vec<Timer>);

struct Timer {
    id: String,
    /// When it goes off, in milliseconds since 1970. `None` for one that goes off again and again.
    once: Option<u64>,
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
            Some("user") => self.set(&line["tool_use_result"]),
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
    fn set(&mut self, result: &Value) {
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
        let id = id.into();
        self.0.push(Timer { id, once });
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
