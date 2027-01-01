//! A session outside the hub, in a terminal of the person's own.
use crate::launch::{hide_console, without_key};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::channel;
use std::time::Duration;
use uuid::Uuid;

/// What to run in a terminal to go on with a conversation there. The hub says it, and the window runs it, since only
/// the program that the person works in can bring a new window to the front.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InTerminal {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub folder: PathBuf,
    /// Another folder than `~/.claude`, for tests.
    pub config: Option<PathBuf>,
}

impl InTerminal {
    pub fn open(&self) -> io::Result<()> {
        // Windows Terminal opens a tab in the window that was used last.
        let tried = if cfg!(windows) {
            self.start(self.command("wt.exe", &["-w", "0", "new-tab", "-d"], ";"))
        } else {
            self.start(self.command("xterm", &["-e"], ""))
        };
        match tried {
            Err(e) if cfg!(windows) && e.kind() == io::ErrorKind::NotFound => {
                // A window of Windows' own, where Windows Terminal isn't installed.
                self.start(self.command("conhost.exe", &[], ""))
            }
            other => other,
        }
    }

    /// `special` is what the terminal would read as its own in an argument.
    fn command(&self, terminal: &str, before: &[&str], special: &str) -> Command {
        let plain = |t: &str| match special {
            "" => t.to_string(),
            _ => t.replace(special, &format!("\\{special}")),
        };
        let mut c = Command::new(terminal);
        c.args(before);
        if before.last() == Some(&"-d") {
            c.arg(plain(&self.folder.to_string_lossy()));
        }
        c.arg(plain(&self.program.to_string_lossy()));
        c.args(self.args.iter().map(|a| plain(a)));
        c
    }

    fn start(&self, mut c: Command) -> io::Result<()> {
        without_key(&mut c);
        if let Some(config) = &self.config {
            c.env("CLAUDE_CONFIG_DIR", config);
        }
        let mut child = c.current_dir(&self.folder).spawn()?;
        // Nobody asks how it ended, but on Linux it stays in the list of processes until someone has.
        std::thread::spawn(move || child.wait());
        Ok(())
    }
}

/// The conversations that any Claude Code on this computer has open. One that still asks whether it may trust a folder
/// isn't there, since it hasn't opened any yet.
pub fn open_ones(
    claude: &Path,
    config: Option<&Path>,
    patience: Duration,
) -> Result<Vec<String>, String> {
    let mut c = Command::new(claude);
    c.args(["agents", "--json", "--all"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    without_key(&mut c);
    hide_console(&mut c);
    if let Some(config) = config {
        c.env("CLAUDE_CONFIG_DIR", config);
    }
    let unknown =
        || String::from("Claude Code could not say whether the terminal has closed. Try again.");
    let mut child = c.spawn().map_err(|_| unknown())?;
    let mut stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut all = vec![];
        let _ = stdout.read_to_end(&mut all);
        let _ = tx.send(all);
    });
    let all = rx.recv_timeout(patience);
    let _ = child.kill();
    let _ = child.wait();
    let all: Vec<Value> = all
        .ok()
        .and_then(|a| serde_json::from_slice(&a).ok())
        .ok_or_else(unknown)?;
    let open = all.iter().filter(|s| s["pid"].is_u64());
    Ok(open
        .filter_map(|s| Some(s["sessionId"].as_str()?.into()))
        .collect())
}

/// Settings that have Claude Code in a terminal tell this program when it goes from one conversation to another. Its
/// transcripts don't say it: `session_id` there is the conversation that the process began with.
pub fn hooks(program: &Path, file: &Path) -> Value {
    // With `args` it is run without a shell.
    let hook = json!([{"hooks":[{"type":"command","command":program,"args":["heard",file]}]}]);
    json!({"hooks":{"SessionStart":hook,"SessionEnd":hook}})
}

/// That a conversation begins or ends in a terminal, as one line in the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Heard {
    ends: bool,
    /// `clear`, `resume` and so on.
    why: String,
    conversation: String,
}

/// Write down what Claude Code tells a hook. It reads what a hook prints, so nothing is.
pub fn hear(file: &Path, from: impl Read) -> io::Result<()> {
    let told: Value = serde_json::from_reader(from)?;
    let ends = told["hook_event_name"] == "SessionEnd";
    let why = &told[if ends { "reason" } else { "source" }];
    // It goes on a command line and names a file.
    let conversation = told["session_id"].as_str().unwrap_or("");
    let conversation = Uuid::parse_str(conversation).map_err(io::Error::other)?;
    let heard = Heard {
        ends,
        why: why.as_str().unwrap_or("").into(),
        conversation: conversation.to_string(),
    };
    let line = serde_json::to_string(&heard)? + "\n";
    let mut options = std::fs::OpenOptions::new();
    let mut file = options.create(true).append(true).open(file)?;
    file.write_all(line.as_bytes())
}

/// Where a conversation went in a terminal.
#[derive(Debug, PartialEq)]
pub struct Went {
    /// The one that was opened there, and those that `/clear` began after it.
    pub conversations: Vec<String>,
    /// Something may have been cleared, and what came after it isn't known. Also when nothing was told at all, as with
    /// hooks that are turned off.
    pub lost: bool,
}

pub fn went(file: &Path, opened: &str) -> Went {
    let lines = std::fs::read_to_string(file).unwrap_or_default();
    // One that can't be read keeps its place, so that those around it aren't taken for neighbors.
    let all: Vec<Option<Heard>> = lines
        .lines()
        .map(|l| serde_json::from_str(l).ok())
        .collect();
    let mut conversations = vec![opened.to_string()];
    // Claude Code tells of the one that it opens before anything else.
    let begins = |h: &Heard| !h.ends && h.conversation == opened;
    let mut lost = !all.iter().flatten().any(begins);
    for (i, heard) in all.iter().enumerate() {
        let Some(heard) = heard else { continue };
        let id = &heard.conversation;
        let cleared = |h: &Heard, ends| h.ends == ends && h.why == "clear";
        if cleared(heard, true) && conversations.last() == Some(id) {
            // Claude Code ends the one just before it begins the other. The person may have gone to another session's
            // conversation and cleared that, so nothing else counts.
            match all.get(i + 1) {
                Some(Some(next)) if cleared(next, false) => {
                    conversations.push(next.conversation.clone());
                }
                _ => lost = true,
            }
        } else if cleared(heard, false) {
            let before = i.checked_sub(1).and_then(|i| all[i].as_ref());
            lost |= !before.is_some_and(|b| cleared(b, true));
        } else if !heard.ends
            && let Some(at) = conversations.iter().position(|c| c == id)
        {
            // They took back the `/clear`.
            conversations.truncate(at + 1);
        }
    }
    Went {
        conversations,
        lost,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";
    const C: &str = "00000000-0000-4000-8000-00000000000c";

    /// Where A went, when the hooks were told this. An empty event is a line that can't be read.
    fn after(told: &[(&str, &str, &str)]) -> (Vec<String>, bool) {
        let file = std::env::temp_dir().join(format!("heard-{}", Uuid::new_v4()));
        for (event, why, id) in told {
            if event.is_empty() {
                let mut f = std::fs::OpenOptions::new()
                    .append(true)
                    .open(&file)
                    .unwrap();
                f.write_all(b"{\n").unwrap();
                continue;
            }
            let about = if *event == "SessionEnd" {
                "reason"
            } else {
                "source"
            };
            let line = json!({"hook_event_name":event,about:why,"session_id":id});
            hear(&file, line.to_string().as_bytes()).unwrap();
        }
        let w = went(&file, A);
        let _ = std::fs::remove_file(file);
        (w.conversations, w.lost)
    }

    const START: &str = "SessionStart";
    const END: &str = "SessionEnd";

    #[test]
    fn each_clear_is_followed() {
        let ids = |all: &[&str]| all.iter().map(|i| i.to_string()).collect::<Vec<_>>();
        assert_eq!(after(&[(START, "resume", A)]), (ids(&[A]), false));
        let mut told = vec![
            (START, "resume", A),
            (END, "clear", A),
            (START, "clear", B),
            (END, "clear", B),
            (START, "clear", C),
            (END, "prompt_input_exit", C),
        ];
        assert_eq!(after(&told), (ids(&[A, B, C]), false));
        // Back to the first one.
        told.extend([(END, "resume", C), (START, "resume", A)]);
        assert_eq!(after(&told), (ids(&[A]), false));
    }

    #[test]
    fn another_sessions_conversation_is_never_taken() {
        // As Claude Code 2.1.358 told it when the person went on to B, and cleared that.
        let told = [
            (START, "resume", A),
            (END, "resume", A),
            (START, "resume", B),
            (END, "clear", B),
            (START, "clear", C),
        ];
        assert_eq!(after(&told), (vec![A.to_string()], false));
        let told = [
            (START, "resume", A),
            (END, "resume", A),
            (START, "fork", B),
            (END, "clear", B),
            (START, "clear", C),
        ];
        assert_eq!(after(&told), (vec![A.to_string()], false));
    }

    #[test]
    fn what_is_missing_is_not_guessed() {
        let only_a = (vec![A.to_string()], true);
        assert_eq!(after(&[]), only_a);
        let start = (START, "resume", A);
        assert_eq!(after(&[start, (START, "clear", B)]), only_a);
        assert_eq!(after(&[start, (END, "clear", A)]), only_a);
        let unread = ("", "", "");
        let told = [start, (END, "clear", A), unread, (START, "clear", B)];
        assert_eq!(after(&told), only_a);
    }

    #[test]
    fn windows_terminal_does_not_split_the_command() {
        let it = InTerminal {
            program: "claude".into(),
            args: vec!["--add-dir".into(), "C:\\a;b".into()],
            folder: "C:\\c;d".into(),
            config: None,
        };
        let c = it.command("wt.exe", &["new-tab", "-d"], ";");
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy()).collect();
        assert_eq!(
            args,
            [
                "new-tab",
                "-d",
                "C:\\c\\;d",
                "claude",
                "--add-dir",
                "C:\\a\\;b"
            ]
        );
    }
}
