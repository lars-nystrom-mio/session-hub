//! Running a program that answers and ends, such as git.
use crate::launch::hide_console;
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What it writes, without the last line break. `what` names it in an error. It takes as long as the program does, so
/// never call it on the hub's own thread.
pub fn output_of(mut c: Command, what: &str, patience: Duration) -> Result<String, String> {
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    hide_console(&mut c);
    let mut child = c
        .spawn()
        .map_err(|e| format!("{what} did not start: {e}"))?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let out = std::thread::spawn(move || read(out));
    let err = std::thread::spawn(move || read(err));
    let end = Instant::now() + patience;
    let mut pause = Duration::from_millis(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < end => std::thread::sleep(pause),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{what} took too long."));
            }
        }
        pause = (pause * 2).min(Duration::from_millis(100));
    };
    let text = |t: std::thread::JoinHandle<String>| t.join().unwrap_or_default();
    if status.success() {
        return Ok(text(out).trim_end().into());
    }
    Err(format!("{what} failed: {}", text(err).trim()))
}

fn read(from: Option<impl Read>) -> String {
    let mut bytes = vec![];
    if let Some(mut f) = from {
        let _ = f.read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
