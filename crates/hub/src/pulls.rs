//! What has become of a pull request. The person merges in the browser, so the hub has to ask. It does so with the
//! person's own `gh` or `az`, which are signed in already, and only while something waits for the answer.
use crate::command::output_of;
use hub_core::pull::{Host, PullState, host};
use std::process::Command;
use std::time::Duration;

/// How to ask about the pull request with this address.
pub type Asker = fn(&str) -> Result<PullState, String>;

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
pub fn ask(url: &str) -> Result<PullState, String> {
    let (command, name) = match host(url).ok_or("It isn't a pull request.")? {
        Host::GitHub => {
            let mut c = Command::new("gh");
            c.args(["pr", "view", url, "--json", "state", "--jq", ".state"]);
            // Nobody is there to answer.
            c.env("GH_PROMPT_DISABLED", "1");
            (c, "gh")
        }
        Host::Azure { organization, id } => {
            let mut c = Command::new(if cfg!(windows) { "az.cmd" } else { "az" });
            c.args(["repos", "pr", "show", "--id", &id]);
            c.args(["--organization", &organization]);
            c.args(["--query", "status", "--output", "tsv"]);
            (c, "az")
        }
    };
    let said = output_of(command, name, PATIENCE)?;
    read(&said).ok_or(format!("{name} gave another answer than expected."))
}

fn read(said: &str) -> Option<PullState> {
    Some(match said.trim().to_ascii_lowercase().as_str() {
        "open" | "active" => PullState::Open,
        "merged" | "completed" => PullState::Merged,
        "closed" | "abandoned" => PullState::Closed,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_servers_words() {
        assert_eq!(read("MERGED\n"), Some(PullState::Merged));
        assert_eq!(read("completed\r\n"), Some(PullState::Merged));
        assert_eq!(read("abandoned"), Some(PullState::Closed));
        assert_eq!(read("active"), Some(PullState::Open));
        assert_eq!(read("notSet"), None);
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
