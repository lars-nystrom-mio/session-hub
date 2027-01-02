//! One Claude Code process: lines in, lines out, and a certain end.
use crate::job::Job;
use serde_json::Value;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What is kept of the error output, in bytes.
const TAIL: usize = 2000;
/// The longest line that is taken, in bytes. The API takes requests of 32 MB, so no picture or answer in a conversation
/// is larger, and Claude Code can have a tool's result twice in one line. It makes pictures smaller: one of 18 MB gave a
/// line of 1.3 MB.
pub const LONGEST: u64 = 64 * 1024 * 1024;
const TOO_LONG: &str =
    "Claude Code sent a line of more than 64 MB, which is more than the app takes";
/// How long a process gets to end by itself when its output or input has closed. A healthy one is gone within moments.
const GRACE: Duration = Duration::from_secs(1);
/// The same as `GRACE`, when Claude Code has ended in a sandbox and its input has been closed.
const GRACE_INSIDE: Duration = Duration::from_secs(5);

/// The ids of the messages that a transcript has.
pub type Ids = Arc<HashSet<String>>;

pub enum Output {
    Line(Value),
    /// The process is gone, and `Inside::after` is at work. `Ended` comes when it is done, which can take a while.
    /// Says the same of how it ended.
    Left {
        why: String,
        by_app: bool,
    },
    /// The process is gone, and nothing more comes.
    Ended {
        /// How it ended, and the end of its error output.
        why: String,
        /// The app ended it, since something was wrong.
        by_app: bool,
        /// What `Inside::after` gave, or `None` when it wasn't called. Unless it went well, a transcript that was fetched
        /// earlier is an old one.
        after: Option<Result<Ids, String>>,
    },
}

/// For a process that runs Claude Code in a sandbox, by way of `inside/start.sh`.
pub struct Inside {
    /// What to write when it is ready, before anything else.
    pub opening: String,
    /// How long it gets to say that it is ready, and Claude Code to say something after that.
    pub patience: Duration,
    /// See to what may be left in the sandbox, and fetch the transcript. Called on a thread of the process's own before
    /// `Ended` is told, and may take its time. Not when the process was asked to end and Claude Code did, and not when
    /// the sandbox never got ready: then something else may have the conversation, which mustn't be ended.
    pub after: Box<dyn FnOnce() -> Result<Ids, String> + Send>,
}

/// Dropping it closes the process's input but doesn't wait for it.
pub struct Process {
    input: Input,
    stopping: bool,
    /// See `Output::Left`.
    pub left: bool,
    keeper: Sender<Keep>,
    pub pid: u32,
}

/// Lines for the process. Without the sender its input is closed when the last of them is written.
type Input = Arc<Mutex<Option<Sender<String>>>>;

fn close(input: &Input) {
    input.lock().unwrap_or_else(|e| e.into_inner()).take();
}

enum Keep {
    /// The sandbox is ready to be written to.
    Ready,
    /// The first line from Claude Code there.
    Began,
    /// Claude Code has ended there, with this code.
    EndedInside(i64),
    OutputClosed,
    /// A line was longer than `LONGEST`, and the rest isn't read.
    TooLong,
    /// It no longer reads.
    InputBroke,
    StopWithin(Duration),
}

impl Process {
    /// `tell` gets everything from the process, on threads of the process's own.
    pub fn start(
        command: Command,
        tell: impl Fn(Output) + Clone + Send + 'static,
    ) -> std::io::Result<Self> {
        Self::start_in(command, None, tell)
    }

    /// With `inside` nothing is written before the sandbox has said that it is ready. What is for the process waits.
    pub fn start_in(
        mut command: Command,
        inside: Option<Inside>,
        tell: impl Fn(Output) + Clone + Send + 'static,
    ) -> std::io::Result<Self> {
        let in_sandbox = inside.is_some();
        let mut child = command.spawn()?;
        let job = match if in_sandbox {
            Job::around_one(&child)
        } else {
            Job::around(&child)
        } {
            Ok(j) => j,
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e);
            }
        };
        let pid = child.id();
        let mut stdin = child.stdin.take().expect("stdin is piped");
        let stdout = child.stdout.take().expect("stdout is piped");
        let stderr = child.stderr.take().expect("stderr is piped");
        let (keeper, kept) = channel();
        let (opening, patience, after) = match inside {
            Some(i) => (Some(i.opening), Some(i.patience), Some(i.after)),
            None => (None, None, None),
        };

        // Writing has a thread of its own, since a process that doesn't read would block it.
        let (sender, lines) = channel::<String>();
        let input = Input::new(Mutex::new(Some(sender)));
        let (ready, is_ready) = channel::<()>();
        let broke = keeper.clone();
        std::thread::spawn(move || {
            if in_sandbox && is_ready.recv().is_err() {
                return; // It ended before that.
            }
            for l in opening.into_iter().chain(lines) {
                if writeln!(stdin, "{l}").and_then(|()| stdin.flush()).is_err() {
                    let _ = broke.send(Keep::InputBroke);
                    return;
                }
            }
        });
        let (told, tell_line, its_input) = (keeper.clone(), tell.clone(), input.clone());
        std::thread::spawn(move || {
            let (mut is_open, mut began) = (!in_sandbox, !in_sandbox);
            let end = read_lines(BufReader::new(stdout), LONGEST, |l| {
                let Ok(v) = serde_json::from_slice::<Value>(l) else {
                    return;
                };
                if !is_open {
                    // Anything else here isn't from Claude Code, which hasn't been started.
                    if v["type"] == "hub_ready" {
                        is_open = true;
                        let _ = told.send(Keep::Ready);
                        let _ = ready.send(());
                    }
                    return;
                }
                if in_sandbox && v["type"] == "hub_ended" {
                    // It reads until then, so that nothing is on its way to it when it ends.
                    close(&its_input);
                    let _ = told.send(Keep::EndedInside(v["code"].as_i64().unwrap_or(-1)));
                    return;
                }
                if !std::mem::replace(&mut began, true) {
                    let _ = told.send(Keep::Began);
                }
                tell_line(Output::Line(v));
            });
            let _ = told.send(end);
        });
        let (errors, all_read) = read_tail(stderr);
        std::thread::spawn(move || {
            let end = keep(child, job, &kept, patience);
            let _ = all_read.recv_timeout(Duration::from_millis(500));
            let errors = String::from_utf8_lossy(&errors.lock().unwrap()).into_owned();
            let why = format!("{}\n{}", end.how, errors.trim()).trim().to_string();
            let after = after.filter(|_| end.may_leave).map(|a| {
                tell(Output::Left {
                    why: why.clone(),
                    by_app: end.by_app,
                });
                a()
            });
            tell(Output::Ended {
                why,
                by_app: end.by_app,
                after,
            });
        });
        Ok(Process {
            input,
            stopping: false,
            left: false,
            keeper,
            pid,
        })
    }

    pub fn write(&self, line: &Value) {
        // When it is on its way out, `Ended` tells.
        let input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(i) = &*input {
            let _ = i.send(line.to_string());
        }
    }

    /// Close its input, which is how Claude Code is told to end, and kill it if that takes too long.
    pub fn stop(&mut self, within: Duration) {
        self.stopping = true;
        close(&self.input);
        let _ = self.keeper.send(Keep::StopWithin(within));
    }

    /// It takes nothing more.
    pub fn is_stopping(&self) -> bool {
        self.stopping || self.left
    }

    pub fn was_asked_to_stop(&self) -> bool {
        self.stopping
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        close(&self.input);
    }
}

/// How a process ended.
struct End {
    how: String,
    by_app: bool,
    /// Something may go on in the sandbox, or Claude Code ended there by itself.
    may_leave: bool,
}

/// Wait for the end, and see to it that it comes. `patience` is for a sandbox, as in `Inside`.
fn keep(mut child: Child, job: Job, kept: &Receiver<Keep>, patience: Option<Duration>) -> End {
    let soon = || patience.map(|p| Instant::now() + p);
    let mut until = soon();
    let mut late = "The sandbox didn't get ready in time";
    let (mut asked, mut began) = (false, false);
    // `None` when it took too long.
    let heard = loop {
        let next = match until {
            None => kept.recv().map_err(|_| RecvTimeoutError::Disconnected),
            Some(t) => kept.recv_timeout(t.saturating_duration_since(Instant::now())),
        };
        began |= matches!(next, Ok(Keep::Ready));
        match next {
            Ok(Keep::Ready) if !asked => {
                until = soon();
                late = "Claude Code didn't get going in the sandbox in time";
            }
            Ok(Keep::Began) if !asked => until = None,
            Ok(Keep::Ready | Keep::Began) => {}
            Ok(Keep::StopWithin(d)) if !asked => {
                asked = true;
                until = Some(Instant::now() + d);
                late = "Claude Code didn't end in time";
            }
            Ok(other) => break Some(other),
            Err(_) => break None,
        }
    };
    // What is wrong if it is still there.
    let (grace, wrong) = match heard {
        Some(Keep::OutputClosed) => (GRACE, "Claude Code closed its output but didn't end"),
        Some(Keep::InputBroke) => (GRACE, "Claude Code stopped reading but didn't end"),
        Some(Keep::TooLong) => (Duration::ZERO, TOO_LONG),
        Some(Keep::EndedInside(_)) => (GRACE_INSIDE, ""),
        _ => (GRACE, late),
    };
    let until = Instant::now() + grace;
    let mut status = child.try_wait().ok().flatten();
    while status.is_none() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(50));
        status = child.try_wait().ok().flatten();
    }
    // Ends what it left running too, which would otherwise keep the conversation's folder busy.
    job.end();
    let ended_by_app = status.is_none();
    if ended_by_app {
        // Only needed where there are no jobs.
        let _ = child.kill();
        status = child.wait().ok();
    }
    if !matches!(heard, Some(Keep::OutputClosed | Keep::TooLong)) {
        // The last lines may still be on their way.
        let _ = kept.recv_timeout(Duration::from_millis(500));
    }
    if let Some(Keep::EndedInside(code)) = heard {
        // sbx may hang after that, which is nothing that Claude Code did.
        return End {
            how: format!("exit code: {code}"),
            by_app: false,
            may_leave: !asked,
        };
    }
    if ended_by_app || matches!(heard, Some(Keep::TooLong)) {
        return End {
            how: format!("{wrong}, so the app ended it."),
            by_app: true,
            may_leave: began,
        };
    }
    End {
        how: status.map_or("It ended in an unknown way".into(), |s| s.to_string()),
        by_app: false,
        may_leave: began,
    }
}

/// Give each line to `take`, until the end or a line of more than `longest` bytes. No more than that is ever held.
fn read_lines(mut from: impl BufRead, longest: u64, mut take: impl FnMut(&[u8])) -> Keep {
    loop {
        // A new one each time, so that a large one isn't held on to.
        let mut line = vec![];
        let read = from.by_ref().take(longest + 1).read_until(b'\n', &mut line);
        if read.is_err() || line.is_empty() {
            return Keep::OutputClosed;
        }
        if line.last() == Some(&b'\n') {
            line.pop();
        } else if line.len() as u64 > longest {
            return Keep::TooLong;
        }
        take(&line);
    }
}

pub type Tail = Arc<Mutex<Vec<u8>>>;

/// Collects the end of a stream. The receiver hears when all of it has been read.
pub fn read_tail(mut from: impl Read + Send + 'static) -> (Tail, Receiver<()>) {
    let tail = Tail::default();
    let (done, all_read) = channel();
    let into = tail.clone();
    std::thread::spawn(move || {
        let mut part = [0; 1024];
        while let Ok(n @ 1..) = from.read(&mut part) {
            let mut t = into.lock().unwrap();
            t.extend(&part[..n]);
            let cut = t.len().saturating_sub(TAIL);
            t.drain(..cut);
        }
        let _ = done.send(());
    });
    (tail, all_read)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(from: impl Read) -> (Vec<String>, bool) {
        let mut lines = vec![];
        let end = read_lines(BufReader::new(from), 5, |l| {
            lines.push(String::from_utf8(l.into()).unwrap());
        });
        (lines, matches!(end, Keep::TooLong))
    }

    #[test]
    fn a_line_may_be_as_long_as_the_limit() {
        let all = ["one", "", "12345", "end"].map(String::from).to_vec();
        assert_eq!(read(&b"one\n\n12345\nend"[..]), (all, false));
        assert_eq!(read(&b"12345"[..]), (vec!["12345".into()], false));
    }

    #[test]
    fn nothing_is_read_after_a_line_that_is_too_long() {
        let one = vec!["one".to_string()];
        assert_eq!(read(&b"one\n123456\ntwo\n"[..]), (one.clone(), true));
        let endless = b"one\n".chain(std::io::repeat(b'x'));
        assert_eq!(read(endless), (one, true));
    }
}
