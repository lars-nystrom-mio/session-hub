//! The command line for one Claude Code session that the hub talks to over stdin and stdout.
use crate::terminal::InTerminal;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use uuid::Uuid;

/// Variables that would change how a session runs. An API key would outrank the subscription's sign-in.
const REMOVED: [&str; 4] = [
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDECODE",
    "NO_COLOR",
];

pub struct Launch<'a> {
    pub claude: &'a Path,
    pub session: Uuid,
    /// Whether Claude has a transcript for the session already.
    pub resume: bool,
    pub name: &'a str,
    pub folder: &'a Path,
    /// Other folders that it may read and work in.
    pub more_folders: &'a [PathBuf],
    pub model: &'a str,
    pub permission_mode: &'a str,
    /// The role's instructions. In a file, since claude.cmd can't take line breaks in an argument. `None` in a sandbox,
    /// where `inside/start.sh` adds it.
    pub role_file: Option<&'a Path>,
    /// The hub's own tools. In a file, so that the token for them stays off the command line. In a sandbox there is no
    /// token, and these are the settings themselves.
    pub mcp: &'a OsStr,
}

impl Launch<'_> {
    pub fn command(&self) -> Command {
        let mut c = Command::new(self.claude);
        self.add_folders(&mut c);
        c.args(["-p", "--verbose", "--include-partial-messages"])
            .args(["--input-format", "stream-json"])
            .args(["--output-format", "stream-json"])
            // Permission requests and questions come to the hub as messages.
            .args(["--permission-prompt-tool", "stdio"])
            .args(["--name", self.name]);
        self.add_common(&mut c);
        c.arg(if self.resume {
            "--resume"
        } else {
            "--session-id"
        })
        .arg(self.session.to_string())
        .current_dir(self.folder)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        without_key(&mut c);
        hide_console(&mut c);
        c
    }

    /// What Claude Code is started with in a sandbox.
    pub fn inside(&self) -> Vec<String> {
        let c = self.command();
        c.get_args().map(|a| a.to_string_lossy().into()).collect()
    }

    /// The same conversation, role and tools, for a person at a terminal. `hooks` is a file with settings.
    pub fn in_terminal(&self, hooks: &Path) -> InTerminal {
        let mut c = Command::new(self.claude);
        self.add_folders(&mut c);
        self.add_common(&mut c);
        // Claude Code keeps the instructions that a conversation has at its first request, and ignores others after
        // that. One that begins there with /clear would never get the notes and the newest instructions.
        c.args(["--system-prompt-snapshot", "off"]);
        c.arg("--settings").arg(hooks);
        c.arg("--resume").arg(self.session.to_string());
        InTerminal {
            program: self.claude.into(),
            args: c.get_args().map(|a| a.to_string_lossy().into()).collect(),
            folder: self.folder.into(),
            config: None,
        }
    }

    fn add_folders(&self, c: &mut Command) {
        if !self.more_folders.is_empty() {
            // It takes everything up to the next flag.
            c.arg("--add-dir").args(self.more_folders);
        }
    }

    fn add_common(&self, c: &mut Command) {
        c.args(["--permission-mode", self.permission_mode])
            .args(["--model", self.model])
            .args(["--allowedTools", "mcp__hub"]);
        if let Some(file) = self.role_file {
            c.arg("--append-system-prompt-file").arg(file);
        }
        c.arg("--mcp-config").arg(self.mcp);
    }
}

pub fn without_key(c: &mut Command) {
    for k in REMOVED {
        c.env_remove(k);
    }
}

pub fn hide_console(c: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let _ = c;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(resume: bool) -> Launch<'static> {
        Launch {
            claude: Path::new("claude"),
            session: Uuid::nil(),
            resume,
            name: "orchestrator",
            folder: Path::new("."),
            more_folders: &[],
            model: "sonnet",
            permission_mode: "manual",
            role_file: Some(Path::new("role.txt")),
            mcp: OsStr::new("mcp.json"),
        }
    }

    fn command(resume: bool) -> Command {
        launch(resume).command()
    }

    #[test]
    fn runs_on_the_subscription() {
        let c = command(false);
        for k in ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN"] {
            assert!(c.get_envs().any(|(n, v)| n == k && v.is_none()), "{k}");
        }
        // --bare ignores the subscription's sign-in.
        assert!(c.get_args().all(|a| a != "--bare"));
    }

    #[test]
    fn resumes_only_a_known_session() {
        let last_two = |c: Command| -> Vec<String> {
            let a: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into()).collect();
            a[a.len() - 2..].to_vec()
        };
        let id = Uuid::nil().to_string();
        assert_eq!(last_two(command(false)), ["--session-id", &id]);
        assert_eq!(last_two(command(true)), ["--resume", &id]);
    }

    #[test]
    fn in_a_terminal_it_is_for_a_person() {
        let folders = ["other".into()];
        let it = Launch {
            more_folders: &folders,
            ..launch(true)
        }
        .in_terminal(Path::new("hooks.json"));
        let id = Uuid::nil().to_string();
        assert_eq!(it.args[..3], ["--add-dir", "other", "--permission-mode"]);
        assert_eq!(it.args[it.args.len() - 2..], ["--resume", &id]);
        assert!(
            !it.args
                .iter()
                .any(|a| a == "-p" || a.contains("stream-json"))
        );
    }
}
