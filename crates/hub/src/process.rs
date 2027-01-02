//! One Claude Code process: lines in, lines out, and a certain end.
use crate::job::Job;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, Command};
use std::sync::mpsc::{Receiver, RecvError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// What is kept of the error output, in bytes.
const TAIL: usize = 2000;
/// The longest line that is taken, in bytes. The API takes requests of 32 MB, so no picture or answer in a conversation
/// is larger, and Claude Code can have a tool's result twice in one line. It makes pictures smaller: one of 18 MB gave a
/// line of 1.3 MB.
const LONGEST: u64 = 64 * 1024 * 1024;
const TOO_LONG: &str =
    "Claude Code sent a line of more than 64 MB, which is more than the app takes";
/// How long a process gets to end by itself when its output or input has closed. A healthy one is gone within moments.
const GRACE: Duration = Duration::from_secs(1);

pub enum Output {
    Line(Value),
    /// The process is gone, and nothing more comes.
    Ended {
        /// How it ended, and the end of its error output.
        why: String,
        /// The app ended it, since something was wrong.
        by_app: bool,
    },
}

/// Dropping it closes the process's input but doesn't wait for it.
pub struct Process {
    input: Option<Sender<String>>,
    keeper: Sender<Keep>,
    pub pid: u32,
}

enum Keep {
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
        mut command: Command,
        tell: impl Fn(Output) + Clone + Send + 'static,
    ) -> std::io::Result<Self> {
        let mut child = command.spawn()?;
        let job = match Job::around(&child) {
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

        // Writing has a thread of its own, since a process that doesn't read would block it.
        let (input, lines) = channel::<String>();
        let broke = keeper.clone();
        std::thread::spawn(move || {
            for l in lines {
                if writeln!(stdin, "{l}").and_then(|()| stdin.flush()).is_err() {
                    let _ = broke.send(Keep::InputBroke);
                    return;
                }
            }
        });
        let (closed, tell_line) = (keeper.clone(), tell.clone());
        std::thread::spawn(move || {
            let end = read_lines(BufReader::new(stdout), LONGEST, |l| {
                if let Ok(v) = serde_json::from_slice(l) {
                    tell_line(Output::Line(v));
                }
            });
            let _ = closed.send(end);
        });
        let (errors, all_read) = read_tail(stderr);
        std::thread::spawn(move || {
            let (how, by_app) = keep(child, job, &kept);
            let _ = all_read.recv_timeout(Duration::from_millis(500));
            let errors = String::from_utf8_lossy(&errors.lock().unwrap()).into_owned();
            let why = format!("{how}\n{}", errors.trim()).trim().to_string();
            tell(Output::Ended { why, by_app });
        });
        Ok(Process {
            input: Some(input),
            keeper,
            pid,
        })
    }

    pub fn write(&self, line: &Value) {
        // When it is on its way out, `Ended` tells.
        if let Some(i) = &self.input {
            let _ = i.send(line.to_string());
        }
    }

    /// Close its input, which is how Claude Code is told to end, and kill it if that takes too long.
    pub fn stop(&mut self, within: Duration) {
        self.input = None;
        let _ = self.keeper.send(Keep::StopWithin(within));
    }

    pub fn is_stopping(&self) -> bool {
        self.input.is_none()
    }
}

/// Wait for the end, and see to it that it comes. Gives how it ended, and whether the app did it.
fn keep(mut child: Child, job: Job, kept: &Receiver<Keep>) -> (String, bool) {
    let mut heard = kept.recv();
    if let Ok(Keep::StopWithin(d)) = heard {
        heard = kept.recv_timeout(d).map_err(|_| RecvError);
    }
    // What is wrong if it is still there.
    let (grace, wrong) = match heard {
        Ok(Keep::OutputClosed) => (GRACE, "Claude Code closed its output but didn't end"),
        Ok(Keep::InputBroke) => (GRACE, "Claude Code stopped reading but didn't end"),
        Ok(Keep::TooLong) => (Duration::ZERO, TOO_LONG),
        Ok(Keep::StopWithin(_)) | Err(_) => (GRACE, "Claude Code didn't end in time"),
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
    if !matches!(heard, Ok(Keep::OutputClosed | Keep::TooLong)) {
        // The last lines may still be on their way.
        let _ = kept.recv_timeout(Duration::from_millis(500));
    }
    if ended_by_app || matches!(heard, Ok(Keep::TooLong)) {
        return (format!("{wrong}, so the app ended it."), true);
    }
    let how = status.map_or("It ended in an unknown way".into(), |s| s.to_string());
    (how, false)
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

type Tail = Arc<Mutex<Vec<u8>>>;

/// Collects the end of a stream. The receiver hears when all of it has been read.
fn read_tail(mut from: impl Read + Send + 'static) -> (Tail, Receiver<()>) {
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
