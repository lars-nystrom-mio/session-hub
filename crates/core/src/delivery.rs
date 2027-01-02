//! What came of a delivery as a whole. It is part of the session's figures, and there is one for each session, so
//! nothing is counted twice however often the session is woken, archived or taken over by another hub.
use crate::figures::{Versions, today};
use crate::pull::PullState;
use crate::session::Session;
use crate::used::worth;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// How one can end. They are kept as words, so that an older version can read one that it doesn't know.
const MERGED: &str = "merged";
/// It says so itself, and nothing is known of a pull request.
const DONE: &str = "done";
const PARKED: &str = "parked";
/// Its pull request was closed without being merged.
const CLOSED: &str = "closed";
/// The person ended it, or put its orchestrator away, before anything else had come of it.
const STOPPED: &str = "stopped";
/// In the order that they are shown.
const ALL: [&str; 5] = [MERGED, DONE, PARKED, CLOSED, STOPPED];

/// Times are in microseconds since 1970.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Delivery {
    started: u64,
    /// What it was told when it began.
    pub(crate) ran: Versions,
    /// How long it has waited for the person, in microseconds, without what is in `waits`.
    waited: u64,
    /// From when to when it has waited while something else still waits, which may have begun before them. In order,
    /// and none overlaps another.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    waits: Vec<(u64, u64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) end: Option<End>,
}

/// In seconds.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct End {
    how: String,
    /// `2027-01-01`, in the PC's time zone.
    pub day: String,
    took: u64,
    waited: u64,
    /// When the session made the report that it ended with, in seconds since 1970. 0 when it ended by something else.
    #[serde(default)]
    reported: u64,
}

impl Delivery {
    pub(crate) fn new(started: u64) -> Self {
        Delivery {
            started,
            ..Delivery::default()
        }
    }

    /// Something has waited for the person, and doesn't any more. Called in the order that they end.
    pub(crate) fn has_waited(&mut self, since: u64, until: u64) {
        join(&mut self.waits, since, until);
    }

    /// See what has come of it. `waiting` is since when each thing waits that still does.
    pub(crate) fn follow(&mut self, s: &Session, waiting: &[u64], now: u64) {
        if waiting.is_empty() {
            // Whatever waits from now on begins later.
            self.waited += length(&self.waits);
            self.waits.clear();
        }
        let pull = s.pull.as_ref().and_then(|p| p.state);
        let was = self.end.as_ref().map(|e| e.how.as_str());
        let kind = s.reported.as_ref().map_or("", |r| r.kind.as_str());
        // These stand, also when the session is woken for something more. Only a pull request can say otherwise, and
        // at `DONE` the hub asks about the same one again.
        let stands = match was {
            Some(MERGED) => true,
            Some(DONE) => pull.is_none(),
            Some(CLOSED) => pull.is_none() && kind == "DONE",
            _ => false,
        };
        if stands {
            return;
        }
        let how = match (pull, kind) {
            (Some(PullState::Merged), _) => MERGED,
            (Some(PullState::Closed), _) => CLOSED,
            (_, "PARKED") => PARKED,
            (None, "DONE") => DONE,
            _ if was == Some(STOPPED) => return,
            // It goes on.
            _ => {
                self.end = None;
                return;
            }
        };
        let at = match how {
            PARKED | DONE => s.reported.as_ref().map_or(0, |r| r.at),
            _ => 0,
        };
        // It can be parked again after more work.
        let again = how == PARKED && self.end.as_ref().is_some_and(|e| e.reported != at);
        if was != Some(how) || again {
            self.ends(how, at, waiting, now);
        }
    }

    pub(crate) fn stopped(&mut self, waiting: &[u64], now: u64) {
        // Without versions it was never started, and there is nothing to judge.
        if self.end.is_none() && !self.ran.instructions.is_empty() {
            self.ends(STOPPED, 0, waiting, now);
        }
    }

    /// Someone writes to it.
    pub(crate) fn goes_on(&mut self) {
        self.end.take_if(|e| e.how == STOPPED);
    }

    fn ends(&mut self, how: &str, reported: u64, waiting: &[u64], now: u64) {
        let mut waits = self.waits.clone();
        for since in waiting {
            join(&mut waits, *since, now);
        }
        let took = now.saturating_sub(self.started);
        // A report's time is in whole seconds, so a wait can seem to begin a little early.
        let waited = (self.waited + length(&waits)).min(took);
        self.end = Some(End {
            how: how.into(),
            day: today(),
            took: took / 1_000_000,
            waited: waited / 1_000_000,
            reported,
        });
    }
}

/// Add one that ends last of them all.
fn join(waits: &mut Vec<(u64, u64)>, mut since: u64, until: u64) {
    while let Some((from, _)) = waits.pop_if(|(_, to)| *to >= since) {
        since = since.min(from);
    }
    waits.push((since, until));
}

fn length(waits: &[(u64, u64)]) -> u64 {
    waits.iter().map(|(a, b)| b.saturating_sub(*a)).sum()
}

/// Those that ended, by how.
#[derive(Default)]
pub(crate) struct Ended(BTreeMap<String, Vec<[u64; 3]>>);

impl Ended {
    /// `cost` is in millionths of a dollar.
    pub fn add(&mut self, end: &End, cost: u64) {
        let all = self.0.entry(end.how.clone()).or_default();
        all.push([end.took, end.waited, cost]);
    }

    /// `took` writes a time.
    pub fn in_lines(&self, took: impl Fn(u64) -> String) -> String {
        let n: usize = self.0.values().map(Vec::len).sum();
        let mut text = format!("  Deliveries that ended: {n}\n");
        let mut all: Vec<_> = self.0.iter().collect();
        let place = |how: &str| ALL.iter().position(|a| *a == how).unwrap_or(ALL.len());
        all.sort_by_key(|(how, _)| place(how));
        for (how, each) in all {
            let [time, waited, cost] = [0, 1, 2].map(|i| median(each.iter().map(|e| e[i])));
            let (n, time, waited) = (each.len(), took(time), took(waited));
            text += &format!(
                "    {how}: {n}, median {time} from start to end, {waited} waiting for the person"
            );
            if cost > 0 {
                text += &format!(", {}", worth(cost));
            }
            text += "\n";
        }
        text
    }
}

/// Halfway between the two in the middle when there is an even number.
fn median(all: impl Iterator<Item = u64>) -> u64 {
    let mut all: Vec<u64> = all.collect();
    all.sort_unstable();
    let n = all.len();
    match n {
        0 => 0,
        _ => (all[(n - 1) / 2] + all[n / 2]) / 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const S: u64 = 1_000_000;

    /// `state` is its pull request's, `none` when it isn't known, and empty without one.
    fn session(kind: &str, state: &str) -> Session {
        let mut all = json!({"id":"a","name":"n","role":"delivery","folder":"/x",
            "setup":{"model":"m","mode":"manual"},"state":"idle"});
        if !kind.is_empty() {
            all["reported"] = json!({"kind":kind,"summary":""});
        }
        match state {
            "" => {}
            "none" => all["pull"] = json!({"url":"u"}),
            _ => all["pull"] = json!({"url":"u","state":state}),
        }
        serde_json::from_value(all).unwrap()
    }

    fn started() -> Delivery {
        let mut d = Delivery::new(0);
        d.ran.instructions = "aa".into();
        d
    }

    /// How it ended and how long it took, after each of these in turn, a second apart.
    fn after(steps: &[(&str, &str)]) -> Option<(String, u64)> {
        let mut d = started();
        for (i, (kind, state)) in steps.iter().enumerate() {
            let now = (i as u64 + 1) * S;
            match *kind {
                "stop" => d.stopped(&[], now),
                "write" => d.goes_on(),
                _ => {
                    let mut s = session(kind, state);
                    // The same word once more is another report.
                    s.reported.iter_mut().for_each(|r| r.at = i as u64 + 1);
                    d.follow(&s, &[], now)
                }
            }
            // As when another hub takes over.
            d = serde_json::from_value(json!(d)).unwrap();
        }
        d.end.map(|e| (e.how, e.took))
    }

    #[test]
    fn it_ends_once() {
        let ends = |how: &str, at| Some((how.to_string(), at));
        let (open, merged) = (("IN_REVIEW", "open"), ("IN_REVIEW", "merged"));
        assert_eq!(after(&[("STARTED", ""), ("PR", "none"), open]), None);
        assert_eq!(after(&[open, merged]), ends("merged", 2));
        // It says so afterwards, and the hub asks again.
        let done = [merged, ("DONE", "none"), ("DONE", "merged")];
        assert_eq!(after(&done), ends("merged", 1));
        assert_eq!(after(&[merged, ("PR", "none"), open]), ends("merged", 1));
        // Or before the hub has asked.
        let done = [("DONE", "none"), ("DONE", "merged"), ("DONE", "merged")];
        assert_eq!(after(&done), ends("merged", 2));
        assert_eq!(after(&done[..1]), ends("done", 1));
        assert_eq!(after(&[("DONE", "none"), ("DONE", "open")]), None);
        let closed = [("DONE", "none"), ("DONE", "closed")];
        assert_eq!(after(&closed), ends("closed", 2));
    }

    #[test]
    fn one_that_is_woken_is_still_one() {
        let ends = |how: &str, at| Some((how.to_string(), at));
        let done = ("DONE", "");
        for more in [
            ("STARTED", ""),
            ("PARKED", ""),
            done,
            ("stop", ""),
            ("PR", "none"),
        ] {
            assert_eq!(after(&[done, more, done]), ends("done", 1), "{more:?}");
        }
        let pull = [done, ("PR", "none"), ("PR", "open"), ("PR", "merged")];
        assert_eq!(after(&pull[..3]), None);
        assert_eq!(after(&pull), ends("merged", 4));

        let parked = ("PARKED", "");
        assert_eq!(after(&[parked, ("stop", "")]), ends("parked", 1));
        assert_eq!(after(&[parked, ("STARTED", "")]), None);
        assert_eq!(after(&[parked, ("STARTED", ""), done]), ends("done", 3));

        assert_eq!(after(&[parked, parked]), ends("parked", 2));

        let stop = [("STARTED", ""), ("stop", ""), ("STARTED", "")];
        assert_eq!(after(&stop), ends("stopped", 2));
        assert_eq!(after(&[("stop", ""), ("write", "")]), None);
        assert_eq!(
            after(&[("stop", ""), ("IN_REVIEW", "merged")]),
            ends("merged", 2)
        );
        // Another pull request after one that was closed.
        let closed = [("PR", "closed"), ("PR", "none"), ("PR", "merged")];
        assert_eq!(after(&closed[..2]), None);
        assert_eq!(after(&closed), ends("merged", 3));
        // The same one, which the hub asks about again.
        let same = [("PR", "closed"), ("DONE", "none"), ("DONE", "closed")];
        assert_eq!(after(&same[..2]), ends("closed", 1));
        assert_eq!(after(&same), ends("closed", 1));
    }

    #[test]
    fn one_that_never_started_is_not_counted() {
        let mut d = Delivery::new(0);
        d.stopped(&[], S);
        assert_eq!(d.end, None);
    }

    #[test]
    fn a_report_that_is_saved_again_is_the_same() {
        let mut d = started();
        let parked = session("PARKED", "");
        d.follow(&parked, &[], S);
        d.follow(&parked, &[], 9 * S);
        assert_eq!(d.end.unwrap().took, 1);
    }

    #[test]
    fn a_minute_is_waited_only_once() {
        let mut d = started();
        let nothing = session("", "");
        d.has_waited(S, 3 * S);
        d.follow(&nothing, &[], 3 * S);
        // A long one around two short ones.
        d.has_waited(12 * S, 14 * S);
        d.follow(&nothing, &[10 * S], 14 * S);
        d.has_waited(16 * S, 18 * S);
        d.follow(&nothing, &[10 * S], 18 * S);
        let waited = |d: &Delivery| d.end.as_ref().unwrap().waited;
        // And it still waits.
        let mut stopped = d.clone();
        stopped.stopped(&[10 * S], 19 * S);
        assert_eq!(waited(&stopped), 11);
        d.has_waited(10 * S, 20 * S);
        // One that goes on after another began.
        d.has_waited(19 * S, 22 * S);
        d.follow(&session("DONE", ""), &[], 30 * S);
        assert_eq!(waited(&d), 14);
        assert!(d.waits.is_empty());
    }

    #[test]
    fn a_median_is_in_the_middle() {
        let of = |all: &[u64]| median(all.iter().copied());
        assert_eq!(of(&[900, 1, 3]), 3);
        assert_eq!(of(&[900, 1, 3, 5]), 4);
        assert_eq!((of(&[7]), of(&[])), (7, 0));
    }

    #[test]
    fn a_word_from_a_newer_version_is_shown_last() {
        let mut all = Ended::default();
        for how in ["abandoned", "stopped", "merged"] {
            let end = json!({"how":how,"day":"2027-01-01","took":9,"waited":3});
            all.add(&serde_json::from_value(end).unwrap(), 0);
        }
        let text = all.in_lines(|s| format!("{s} s"));
        let hows = text.lines().skip(1).filter_map(|l| l.split(':').next());
        let hows: Vec<_> = hows.collect();
        assert_eq!(hows, ["    merged", "    stopped", "    abandoned"]);
    }
}
