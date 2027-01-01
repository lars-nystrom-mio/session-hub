//! What has become of a pull request. The person merges in the browser, so the hub has to ask. It does so with the
//! person's own `gh` or `az`, which are signed in already, and only while something waits for the answer.
use crate::command::output_of;
use hub_core::pull::{Host, PullState, Review, Status, host};
use serde_json::Value;
use std::process::Command;
use std::time::Duration;

/// How to ask about the pull request with this address.
pub type Asker = fn(&str) -> Result<Status, String>;

const PATIENCE: Duration = Duration::from_secs(60);
const MINUTE: u64 = 60;

/// How long to wait before asking again about something that was reported this many seconds ago. It soon matters less
/// to hear of it at once, and each time starts a program.
pub fn pause(age: u64, failed: bool) -> Duration {
    let minutes = match age / MINUTE {
        _ if failed => 60,
        0..60 => 5,
        60..1440 => 15,
        _ => 60,
    };
    Duration::from_secs(minutes * MINUTE)
}

/// Takes a second or more.
pub fn ask(url: &str) -> Result<Status, String> {
    let (command, name) = match host(url).ok_or("It isn't a pull request.")? {
        Host::GitHub => {
            let mut c = Command::new("gh");
            let what = "state,reviewDecision,latestReviews";
            c.args(["pr", "view", url, "--json", what]);
            // Nobody is there to answer.
            c.env("GH_PROMPT_DISABLED", "1");
            (c, "gh")
        }
        Host::Azure { organization, id } => {
            let mut c = Command::new(if cfg!(windows) { "az.cmd" } else { "az" });
            c.args(["repos", "pr", "show", "--id", &id]);
            c.args(["--organization", &organization]);
            c.args(["--output", "json"]);
            (c, "az")
        }
    };
    let said = output_of(command, name, PATIENCE)?;
    let said = serde_json::from_str(&said).unwrap_or_default();
    read(&said).ok_or(format!("{name} gave another answer than expected."))
}

/// Both servers' answers.
fn read(said: &Value) -> Option<Status> {
    let state = said["state"].as_str().or(said["status"].as_str())?;
    Some(Status {
        state: state_of(state)?,
        review: of_decision(said).or_else(|| of_votes(said)),
    })
}

/// GitHub only decides where a review is required. Otherwise it is what the reviewers said last.
fn of_decision(said: &Value) -> Option<Review> {
    let last = |what: &str| {
        let mut all = said["latestReviews"].as_array().into_iter().flatten();
        all.any(|r| r["state"] == what)
    };
    match said["reviewDecision"].as_str() {
        Some("APPROVED") => Some(Review::Approved),
        Some("CHANGES_REQUESTED") => Some(Review::Changes),
        // One of several may have approved it.
        Some("REVIEW_REQUIRED") => None,
        _ if last("CHANGES_REQUESTED") => Some(Review::Changes),
        _ if last("APPROVED") => Some(Review::Approved),
        _ => None,
    }
}

/// Azure DevOps: 10 and 5 approve, the latter with suggestions. -5 waits for the author, and -10 rejects.
fn of_votes(said: &Value) -> Option<Review> {
    let all = said["reviewers"].as_array()?.iter();
    let votes: Vec<_> = all.filter_map(|r| r["vote"].as_i64()).collect();
    if votes.iter().any(|v| *v < 0) {
        return Some(Review::Changes);
    }
    let approved = votes.iter().any(|v| matches!(v, 5 | 10));
    approved.then_some(Review::Approved)
}

fn state_of(said: &str) -> Option<PullState> {
    Some(match said.to_ascii_lowercase().as_str() {
        "open" | "active" => PullState::Open,
        "merged" | "completed" => PullState::Merged,
        "closed" | "abandoned" => PullState::Closed,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_servers_words() {
        assert_eq!(state_of("MERGED"), Some(PullState::Merged));
        assert_eq!(state_of("completed"), Some(PullState::Merged));
        assert_eq!(state_of("abandoned"), Some(PullState::Closed));
        assert_eq!(state_of("active"), Some(PullState::Open));
        assert_eq!(state_of("notSet"), None);
    }

    #[test]
    fn what_reviewers_say() {
        let github = |decision: Value, last: &[&str]| {
            let last: Vec<_> = last.iter().map(|s| json!({"state":s})).collect();
            read(&json!({"state":"OPEN","reviewDecision":decision,"latestReviews":last}))
                .unwrap()
                .review
        };
        let (approved, changes) = (Some(Review::Approved), Some(Review::Changes));
        assert_eq!(github("APPROVED".into(), &["APPROVED"]), approved);
        assert_eq!(github("REVIEW_REQUIRED".into(), &["APPROVED"]), None);
        assert_eq!(github("CHANGES_REQUESTED".into(), &[]), changes);
        // Nobody has to review it.
        assert_eq!(github("".into(), &["COMMENTED", "APPROVED"]), approved);
        assert_eq!(
            github(Value::Null, &["APPROVED", "CHANGES_REQUESTED"]),
            changes
        );
        assert_eq!(github("".into(), &[]), None);

        let azure = |votes: &[i32]| {
            let all: Vec<_> = votes.iter().map(|v| json!({"vote":v})).collect();
            let said = json!({"status":"active","reviewers":all});
            let status = read(&said).unwrap();
            assert_eq!(status.state, PullState::Open);
            status.review
        };
        assert_eq!(azure(&[0, 10]), approved);
        assert_eq!(azure(&[5]), approved);
        assert_eq!(azure(&[10, -5]), changes);
        // 15 is one that needn't answer.
        assert_eq!(azure(&[0, 15]), None);
        assert_eq!(azure(&[]), None);
        assert_eq!(read(&Value::Null), None);
    }

    #[test]
    fn asks_less_often_with_time() {
        let minutes = |age: u64, failed| pause(age * 60, failed).as_secs() / 60;
        assert_eq!(
            [minutes(0, false), minutes(90, false), minutes(3000, false)],
            [5, 15, 60]
        );
        assert_eq!(minutes(0, true), 60);
    }
}
