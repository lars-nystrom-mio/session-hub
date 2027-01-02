//! Running things in a Docker sandbox with `sbx`. The person makes the sandboxes. Nothing here makes, stops or removes
//! one, though `sbx exec` starts one that has stopped.
//!
//! What comes out of a sandbox is data: anything in it can have written it. So what goes wrong is told in words of the
//! hub's own, and what the sandbox said is kept apart.
use crate::command::output_of;
use crate::job::Job;
use crate::launch::{hide_console, without_key};
use crate::process::{Ids, Inside, LONGEST, read_tail};
use base64::prelude::*;
use hub_core::claude::ids_given;
use serde_json::Value;
use std::fs::File;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};
use uuid::Uuid;

const START: &str = include_str!("inside/start.sh");
const END: &str = include_str!("inside/end.sh");

/// How long each step gets: to end what is left and give the transcript, to get ready, and for Claude Code to get going.
/// Ending what is left can take 36 seconds, and a sandbox that has stopped is started first. In the trial that took 3
/// seconds, Claude Code at most 5, and a transcript of 60 MB less than one.
pub const PATIENCE: Duration = Duration::from_secs(90);
/// How long `sbx ls` gets.
const TIME_TO_LIST: Duration = Duration::from_secs(10);
/// The largest transcript that is taken from a sandbox, in bytes, so that one can't fill the disk.
const LARGEST: u64 = 512 * 1024 * 1024;
/// How sbx ends when it couldn't run the command.
const NOT_RUN: i32 = 125;

#[derive(Clone, Debug)]
pub struct Sandbox {
    /// The program `sbx`.
    pub sbx: PathBuf,
    pub name: String,
    /// `PATIENCE`, or less in tests.
    pub patience: Duration,
}

/// Why nothing may start in a sandbox.
#[derive(Debug, PartialEq)]
pub struct Trouble {
    pub why: Why,
    /// What sbx or the sandbox wrote about it. Only for the person, since anything in the sandbox can write there.
    pub said: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// There is no sandbox with this name.
    Missing,
    /// Something in it still has the conversation.
    Held,
    /// It gave no answer in time.
    Silent,
    /// The transcript is there and couldn't be fetched, or it isn't known whether it is there.
    NotFetched,
    /// The same, since it has more than is taken. Nothing is left of the last process.
    TooLarge,
    /// sbx couldn't run anything in it.
    NotRun,
}

fn trouble(why: Why, said: impl ToString) -> Trouble {
    let said = said.to_string().trim().into();
    Trouble { why, said }
}

/// What a sandbox answered when it had ended what was left of a conversation.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Settled {
    /// The transcript was copied.
    Copied,
    /// It said that it has none.
    NoTranscript,
}

impl Sandbox {
    /// A name goes on sbx's command line, where one that begins with a hyphen would be a flag.
    pub fn is_name(name: &str) -> bool {
        let fits = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        name.len() <= 100
            && name.starts_with(|c: char| c.is_ascii_alphanumeric())
            && name.chars().all(fits)
    }

    /// Start Claude Code there with these arguments, in this folder of the sandbox's. `instructions` are the session's.
    /// Goes with `Process::start_in`.
    pub fn start(
        &self,
        folder: &str,
        conversation: Uuid,
        claude: &[String],
        instructions: &str,
    ) -> (Command, String) {
        let mut c = self.exec(&["-i", "-w", folder], START, "hub-start", conversation);
        c.arg("claude").args(claude).stdin(Stdio::piped());
        (c, BASE64_STANDARD.encode(instructions))
    }

    /// What the process needs to know of the sandbox. `to` is where the transcript goes if Claude Code ends by itself.
    pub fn inside(&self, conversation: Uuid, opening: String, to: PathBuf) -> Inside {
        let (sandbox, patience) = (self.clone(), self.patience);
        let after = move || match sandbox.has_stopped() {
            Ok(false) => sandbox
                .settle(conversation, &to)
                .map_err(|t| format!("{:?}", t.why)),
            // Nothing runs in it, and it shouldn't be started only for this.
            Ok(true) => Err("it has stopped".into()),
            Err(t) => Err(format!("{:?}", t.why)),
        };
        Inside {
            opening,
            patience,
            after: Box::new(after),
        }
    }

    /// End what is left of a conversation's last process, and copy the transcript to this file. Until this has gone well,
    /// neither that it is safe to start nor what Claude has been given is known. Gives the ids of the messages that it
    /// has. There is no file when the sandbox said that it has no transcript. Takes time.
    pub fn settle(&self, conversation: Uuid, to: &Path) -> Result<Ids, Trouble> {
        // An old copy must not be taken for this one.
        match std::fs::remove_file(to) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(trouble(Why::NotFetched, e)),
            _ => {}
        }
        let mut c = self.exec(&[], END, "hub-end", conversation);
        c.stdin(Stdio::null());
        let mut child = c.spawn().map_err(|e| trouble(Why::NotRun, e))?;
        // It goes with the hub.
        let job = Job::around_one(&child);
        let stdout = child.stdout.take().expect("stdout is piped");
        let (errors, all_read) = read_tail(child.stderr.take().expect("stderr is piped"));
        let (tx, answer) = channel();
        let part = to.with_extension("part");
        let into = part.clone();
        std::thread::spawn(move || {
            let _ = tx.send(take_answer(BufReader::new(stdout), &into));
        });
        let answer = answer.recv_timeout(self.patience);
        // The answer is whole by itself, so it doesn't matter how sbx ends after it, or whether it does.
        let code = end(&mut child, job);
        let _ = all_read.recv_timeout(Duration::from_millis(500));
        let said = String::from_utf8_lossy(&errors.lock().unwrap()).into_owned();
        let answer = answer.map_err(|_| trouble(Why::Silent, &said))?;
        let settled = match answer {
            Ok(Some(s)) => s,
            Ok(None) if code == Some(NOT_RUN) => {
                let missing = self.status().is_ok_and(|s| s.is_none());
                return Err(trouble(
                    if missing { Why::Missing } else { Why::NotRun },
                    said,
                ));
            }
            Ok(None) => return Err(trouble(Why::NotFetched, said)),
            Err(why) => return Err(trouble(why, said)),
        };
        if settled == Settled::NoTranscript {
            return Ok(Ids::default());
        }
        let not = |e| trouble(Why::NotFetched, e);
        std::fs::rename(&part, to).map_err(not)?;
        ids_given(to).map(Ids::new).map_err(not)
    }

    fn has_stopped(&self) -> Result<bool, Trouble> {
        Ok(self.status()?.ok_or(trouble(Why::Missing, ""))? == "stopped")
    }

    /// What sbx says of it, or `None` when there is no such sandbox. Starts nothing.
    fn status(&self) -> Result<Option<String>, Trouble> {
        let mut c = Command::new(&self.sbx);
        c.args(["ls", "--json"]);
        without_key(&mut c);
        let all = output_of(c, "sbx ls", TIME_TO_LIST).map_err(|e| trouble(Why::NotRun, e))?;
        status_in(&all, &self.name).map_err(|e| trouble(Why::NotRun, e))
    }

    /// Run a script there, for this conversation.
    fn exec(&self, flags: &[&str], script: &str, called: &str, conversation: Uuid) -> Command {
        let mut c = Command::new(&self.sbx);
        c.arg("exec").args(flags).arg(&self.name);
        c.args(["sh", "-c", script, called])
            .arg(conversation.to_string());
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        without_key(&mut c);
        hide_console(&mut c);
        c
    }
}

/// Its exit code, or `None` when it had to be killed.
fn end(child: &mut Child, job: io::Result<Job>) -> Option<i32> {
    let until = Instant::now() + Duration::from_secs(2);
    let mut status = child.try_wait().ok().flatten();
    while status.is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
        status = child.try_wait().ok().flatten();
    }
    if let Ok(job) = job {
        job.end();
    }
    if status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    status?.code()
}

/// Read what `inside/end.sh` writes, with the transcript to this file. `None` when it isn't an answer.
fn take_answer(mut from: impl BufRead, to: &Path) -> Result<Option<Settled>, Why> {
    let mut line = vec![];
    let _ = from.by_ref().take(100).read_until(b'\n', &mut line);
    let line = String::from_utf8_lossy(&line);
    // Without the line break a number may have been cut off.
    let words: Vec<&str> = match line.strip_suffix('\n') {
        Some(l) => l.split(' ').collect(),
        None => return Ok(None),
    };
    let size = match words[..] {
        ["hub", "held"] => return Err(Why::Held),
        ["hub", "free" | "ended" | "killed", "none"] => return Ok(Some(Settled::NoTranscript)),
        ["hub", "free" | "ended" | "killed", size] => size.parse::<u64>().ok(),
        _ => None,
    };
    let Some(size) = size else {
        return Ok(None);
    };
    if size > LARGEST {
        return Err(Why::TooLarge);
    }
    let copy = || {
        let mut file = File::create(to)?;
        let (mut from, mut copied, mut line) = (from.take(size), 0, 0);
        loop {
            let part = from.fill_buf()?;
            if part.is_empty() {
                return io::Result::Ok(copied);
            }
            // Whoever reads it holds a whole line.
            for b in part {
                line = if *b == b'\n' { 0 } else { line + 1 };
                if line > LONGEST {
                    return Err(ErrorKind::InvalidData.into());
                }
            }
            file.write_all(part)?;
            let n = part.len();
            copied += n as u64;
            from.consume(n);
        }
    };
    match copy() {
        Ok(copied) if copied == size => Ok(Some(Settled::Copied)),
        Err(e) if e.kind() == ErrorKind::InvalidData => Err(Why::TooLarge),
        _ => Err(Why::NotFetched),
    }
}

/// From what `sbx ls --json` writes: a list, or an object with one in it.
fn status_in(all: &str, name: &str) -> Result<Option<String>, String> {
    let all: Value = serde_json::from_str(all).map_err(|_| "sbx ls gave no JSON")?;
    let list = match &all {
        Value::Object(o) => o.values().find_map(Value::as_array),
        v => v.as_array(),
    };
    let list = list.ok_or("sbx ls gave no list")?;
    let it = list.iter().find(|s| s["name"] == name);
    Ok(it.map(|s| s["status"].as_str().unwrap_or("").into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_whole_answer_counts() {
        let to = std::env::temp_dir().join(format!("answer-{}", Uuid::new_v4()));
        let take = |from: &str| take_answer(from.as_bytes(), &to);
        for no_answer in [
            "",
            "hub",
            "hub free",
            "hub free none",
            "hub free 1",
            "hub free x\n",
            "hi\nhub free none\n",
        ] {
            assert_eq!(take(no_answer), Ok(None), "{no_answer:?}");
        }
        assert!(!to.exists());
        for none in ["hub free none\n", "hub ended none\n", "hub killed none\n"] {
            assert_eq!(take(none), Ok(Some(Settled::NoTranscript)));
        }
        assert_eq!(take("hub held\n"), Err(Why::Held));
        assert_eq!(take("hub free 4\nabc"), Err(Why::NotFetched));
        assert_eq!(
            take(&format!("hub free {}\n", LARGEST + 1)),
            Err(Why::TooLarge)
        );
        assert_eq!(take("hub ended 4\na\r\nb"), Ok(Some(Settled::Copied)));
        assert_eq!(std::fs::read(&to).unwrap(), b"a\r\nb");
        std::fs::remove_file(to).unwrap();
    }

    #[test]
    fn a_sandbox_is_found_by_its_whole_name() {
        let list = r#"[{"name":"one-two","status":"running"},{"name":"one","status":"stopped"}]"#;
        for all in [list, &format!("{{\"sandboxes\":{list}}}")] {
            assert_eq!(status_in(all, "one"), Ok(Some("stopped".into())));
            assert_eq!(status_in(all, "two"), Ok(None));
        }
        assert!(status_in("No sandboxes", "one").is_err());
        assert!(status_in("{}", "one").is_err());
    }

    #[test]
    fn a_name_is_never_a_flag() {
        for good in ["a", "session-hub", "x_1.y"] {
            assert!(Sandbox::is_name(good), "{good}");
        }
        for bad in ["", "-u", "a b", "a\nb", ".x", "ö", "a/b"] {
            assert!(!Sandbox::is_name(bad), "{bad}");
        }
    }

    #[test]
    fn no_key_goes_along() {
        let s = Sandbox {
            sbx: "sbx".into(),
            name: "one".into(),
            patience: PATIENCE,
        };
        let (c, _) = s.start("/c/x", Uuid::nil(), &["-p".into()], "Be good.");
        for k in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] {
            assert!(c.get_envs().any(|(n, v)| n == k && v.is_none()), "{k}");
            assert!(START.contains(k));
        }
        assert!(c.get_args().all(|a| a != "--bare" && a != "-e"));
    }
}
