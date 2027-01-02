//! Where a session runs, and how things are done there: start it, read its transcript, work with git and write its
//! instructions. The rest of the hub asks here, and never opens a session's folder or transcript by itself.
//!
//! The hub's own thread calls everything that isn't said to take time, so none of that may wait for another computer.
//! Nothing here tells where a file is, since it may not be on this PC.
use crate::hub::Config;
use crate::launch::Launch;
use crate::process::{Ids, Output, Process};
use crate::sandbox::{Sandbox, Trouble, Why};
use crate::store::Record;
use crate::terminal::{self, InTerminal, Went, hooks, open_ones};
use crate::worktree::{self, Worktree};
use hub_core::claude::{
    claude_path, cost_in, ids_given, messages_given, projects_dir, transcript_in,
};
use hub_core::commands::is_clear;
use hub_core::conversation::{Item, read_transcript};
use hub_core::failure::Failure;
use hub_core::session::Role;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::env::current_exe;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long Claude Code gets to say what is open in terminals. A window gives up on the hub after longer than this.
const TIME_TO_LOOK: Duration = Duration::from_secs(8);

/// Kept in a session's record. One that this hub doesn't know can't be read, and then the session is left out. It must
/// never be taken for this PC.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    #[default]
    ThisPc,
    /// In the Docker sandbox with this name, which the person has made.
    Sandbox(String),
    /// On this PC, but with the hub's tools as in a sandbox. Only for tests and `tools/real`, and never in a record.
    #[serde(skip)]
    AsInASandbox,
}

impl Place {
    pub fn is_this_pc(&self) -> bool {
        *self == Place::ThisPc
    }

    pub fn is_sandbox(&self) -> bool {
        matches!(self, Place::Sandbox(_))
    }
}

/// Why a session didn't start: what is counted, and what the person is told.
#[derive(Debug)]
pub struct NotStarted(pub Failure, pub String);

/// What a session starts with.
pub struct Ready {
    /// Whether Claude has a transcript of the conversation already.
    pub resume: bool,
    pub instructions: String,
    /// The MCP settings with the hub's tools.
    pub tools: Value,
    /// The hub's folder for the session, which is always on this PC.
    pub own: PathBuf,
}

/// How things are done for one session. A copy can be taken to another thread.
#[derive(Clone)]
pub struct Site {
    claude: Option<PathBuf>,
    claude_config: Option<PathBuf>,
    program: Option<PathBuf>,
    /// For a session in a sandbox. Nothing above counts for it then.
    sandbox: Option<InSandbox>,
}

#[derive(Clone)]
struct InSandbox {
    /// Or why none can be used.
    sandbox: Result<Sandbox, &'static str>,
    /// The copy of the transcript on this PC. Only who knows how old it is can say if it counts: see `copied` in `hub`.
    copy: PathBuf,
}

pub const NO_TERMINAL: &str = "A session in a sandbox can't be opened in a terminal yet.";

impl Site {
    /// The only way to get one, so another place can't be taken for this PC. `own` is as in `Ready`.
    pub fn of(place: Place, config: &Config, own: &Path) -> Self {
        let sandbox = match place {
            Place::ThisPc | Place::AsInASandbox => None,
            Place::Sandbox(name) => Some(InSandbox {
                sandbox: match &config.sandboxes {
                    None => Err("Sessions can't run in a sandbox yet."),
                    Some(_) if !Sandbox::is_name(&name) => {
                        Err("The name of its sandbox can't be used.")
                    }
                    Some(s) => Ok(Sandbox {
                        sbx: s.sbx.clone(),
                        name,
                        patience: s.patience,
                    }),
                },
                copy: own.join("transcript.jsonl"),
            }),
        };
        Site {
            claude: config.claude.clone(),
            claude_config: config.claude_config.clone(),
            program: config.program.clone(),
            sandbox,
        }
    }

    fn claude(&self) -> Result<PathBuf, String> {
        let claude = self.claude.clone().or_else(claude_path);
        claude.ok_or("Claude Code was not found on PATH.".into())
    }

    /// What is known at once to be in the way of a start. `start` can fail all the same.
    pub fn can_start(&self, record: &Record) -> Result<(), NotStarted> {
        let folder = &record.session.folder;
        if let Some(s) = &self.sandbox {
            let refused = match &s.sandbox {
                Err(why) => why,
                // Its tools start other sessions, and what comes from a sandbox is only data.
                Ok(_) if record.session.role == Role::Orchestrator => {
                    "An orchestrator can't run in a sandbox."
                }
                Ok(_) if in_sandbox(folder).is_none() => "Its folder can't be in a sandbox.",
                Ok(_) => return Ok(()),
            };
            return Err(NotStarted(Failure::Start, refused.into()));
        }
        if !folder.is_dir() {
            let why = format!("The folder {} is gone.", folder.display());
            return Err(NotStarted(Failure::Folder, why));
        }
        if let Some(w) = &record.worktree {
            w.is_whole().map_err(|e| NotStarted(Failure::Worktree, e))?;
        }
        let claude = self.claude().map(drop);
        claude.map_err(|e| NotStarted(Failure::Program, e))
    }

    /// What has to be done before each start, in a sandbox: end what is left of the last process, and fetch the
    /// transcript. When it fails, nothing may start. Gives the ids of the messages that Claude has, and the session's
    /// folder as it has to be written. Takes time.
    pub fn settle(&self, conversation: &str, folder: &Path) -> Result<(Ids, PathBuf), NotSettled> {
        let Some(s) = &self.sandbox else {
            return Ok((Ids::default(), folder.into()));
        };
        let sandbox = s.sandbox.as_ref().map_err(|e| NotSettled::from(*e))?;
        let conversation = conversation.parse();
        let conversation = conversation.map_err(|_| NotSettled::from(DAMAGED))?;
        let settled = sandbox.settle(conversation, &s.copy);
        let ids = settled.map_err(|t| in_words(t, &sandbox.name))?;
        // One that is written as in the sandbox isn't on this disk.
        let here = !folder.to_string_lossy().starts_with('/');
        let folder = if here {
            as_on_disk(folder)
        } else {
            folder.into()
        };
        Ok((ids, folder))
    }

    /// Start a process. `tell` gets everything from it, on other threads.
    pub fn start(
        &self,
        record: &Record,
        ready: &Ready,
        tell: impl Fn(Output) + Clone + Send + 'static,
    ) -> Result<Process, NotStarted> {
        if let Some(s) = &self.sandbox {
            return s.start(record, ready, tell);
        }
        let command = self.launch(record, ready, |l| l.command());
        let mut command = command.map_err(|e| NotStarted(Failure::Start, e))?;
        if let Some(c) = &self.claude_config {
            command.env("CLAUDE_CONFIG_DIR", c);
        }
        Process::start(command, tell).map_err(|e| {
            let why = format!("Claude Code did not start: {e}");
            NotStarted(Failure::Start, why)
        })
    }

    /// What to run to go on with the conversation in a terminal. See `went` for what happens there.
    pub fn in_terminal(&self, record: &Record, ready: &Ready) -> Result<InTerminal, String> {
        if self.sandbox.is_some() {
            return Err(NO_TERMINAL.into());
        }
        let (file, heard) = terminal_files(&ready.own);
        let program = self.program.clone().map_or_else(current_exe, Ok);
        let written = program.and_then(|p| std::fs::write(&file, hooks(&p, &heard).to_string()));
        // What an earlier terminal told.
        let written = written.and_then(|()| match std::fs::remove_file(&heard) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        });
        written.map_err(not_written)?;
        let mut run = self.launch(record, ready, |l| l.in_terminal(&file))?;
        run.config = self.claude_config.clone();
        Ok(run)
    }

    /// Write the files that Claude Code starts with, and give what it is started from.
    fn launch<T>(
        &self,
        record: &Record,
        ready: &Ready,
        then: impl FnOnce(Launch) -> T,
    ) -> Result<T, String> {
        let (role_file, mcp_file) = (ready.own.join("role.txt"), ready.own.join("mcp.json"));
        std::fs::write(&role_file, &ready.instructions)
            .and_then(|()| std::fs::write(&mcp_file, ready.tools.to_string()))
            .map_err(not_written)?;
        let launch = launch(record, ready, &self.claude()?, |l| {
            then(Launch {
                role_file: Some(&role_file),
                mcp: mcp_file.as_os_str(),
                ..l
            })
        });
        launch.ok_or(DAMAGED.into())
    }

    /// Where a conversation went in the terminal that it was last opened in. `own` is as in `Ready`.
    pub fn went(&self, own: &Path, conversation: &str) -> Went {
        terminal::went(&terminal_files(own).1, conversation)
    }

    /// The conversations that are open in terminals. Takes time.
    pub fn open_ones(&self) -> Result<Vec<String>, String> {
        if self.sandbox.is_some() {
            return Err(NO_TERMINAL.into());
        }
        open_ones(&self.claude()?, self.claude_config.as_deref(), TIME_TO_LOOK)
    }

    /// What Claude Code has written down of a conversation. `None` until it has been given its first message, and
    /// then the next start begins the conversation anew. So it must never mean that it isn't known. In a sandbox it is
    /// what `settle` last fetched, of whatever conversation.
    pub fn transcript(&self, conversation: &str) -> Option<Transcript> {
        if let Some(s) = &self.sandbox {
            return s.copy.is_file().then(|| Transcript(s.copy.clone(), None));
        }
        let config = self.claude_config.as_ref();
        let projects = config.map_or_else(projects_dir, |c| c.join("projects"));
        transcript_in(&projects, conversation).map(|t| Transcript(t, None))
    }

    /// Whether a session can work in its worktree as it is. When it isn't known, it isn't, and `make_worktree` finds
    /// out.
    pub fn has_worktree(&self, w: &Worktree) -> bool {
        w.is_whole().is_ok()
    }

    /// Whether it is known that there is nothing left of a worktree to remove.
    pub fn is_removed(&self, w: &Worktree) -> bool {
        self.sandbox.is_some() || !w.path.is_dir()
    }

    /// A worktree for a session that was asked to work in this folder of the person's, or the one with this name that
    /// is there already. `None` when the folder isn't in a repository. Takes time.
    pub fn make_worktree(&self, folder: &Path, name: &str) -> Result<Option<Worktree>, String> {
        if self.sandbox.is_some() {
            // Until #173 makes one there, a delivery works in the sandbox's clone. Git on this PC mustn't touch it.
            return Ok(None);
        }
        worktree::make(folder, name)
    }

    /// Remove a worktree if its work is merged. True when it is gone. Takes time.
    pub fn remove_if_merged(&self, w: &Worktree) -> Result<bool, String> {
        if self.sandbox.is_some() {
            return Ok(false);
        }
        worktree::remove_if_merged(w)
    }
}

const DAMAGED: &str = "Its record is damaged.";

/// What Claude Code is started from, without the files. `None` when the record is damaged.
fn launch<T>(
    record: &Record,
    ready: &Ready,
    claude: &Path,
    then: impl FnOnce(Launch) -> T,
) -> Option<T> {
    let session = &record.session;
    Some(then(Launch {
        claude,
        session: record.conversation().parse().ok()?,
        resume: ready.resume,
        name: &session.name,
        folder: &session.folder,
        more_folders: &session.repos,
        model: &session.setup.model,
        permission_mode: session.setup.mode.word(),
        role_file: None,
        mcp: OsStr::new(""),
    }))
}

impl InSandbox {
    fn start(
        &self,
        record: &Record,
        ready: &Ready,
        tell: impl Fn(Output) + Clone + Send + 'static,
    ) -> Result<Process, NotStarted> {
        let not = |why: &str| NotStarted(Failure::Start, why.into());
        let sandbox = self.sandbox.as_ref().map_err(|e| not(e))?;
        let conversation = record.conversation().parse().map_err(|_| not(DAMAGED))?;
        let folder = in_sandbox(&record.session.folder);
        let folder = folder.ok_or_else(|| not("Its folder can't be in a sandbox."))?;
        let tools = ready.tools.to_string();
        let args = launch(record, ready, Path::new("claude"), |l| {
            let mcp = OsStr::new(&tools);
            Launch { mcp, ..l }.inside()
        });
        let args = args.ok_or_else(|| not(DAMAGED))?;
        let (command, opening) = sandbox.start(&folder, conversation, &args, &ready.instructions);
        let inside = sandbox.inside(conversation, opening, self.copy.clone());
        Process::start_in(command, Some(inside), tell)
            .map_err(|_| not("Docker Sandboxes (sbx) did not start."))
    }
}

/// Why nothing may start in a sandbox.
#[derive(Default)]
pub struct NotSettled {
    /// In the hub's own words, since its orchestrator hears it too.
    pub why: String,
    /// What the person can do about it. Not for an orchestrator, which could do it itself and end others' work.
    pub help: String,
    /// What sbx or something in the sandbox wrote. Only for the person.
    pub said: String,
    /// Nothing is left of the last process all the same.
    pub is_gone: bool,
}

impl From<&str> for NotSettled {
    fn from(why: &str) -> Self {
        NotSettled {
            why: why.into(),
            ..Self::default()
        }
    }
}

fn in_words(t: Trouble, name: &str) -> NotSettled {
    let (why, help) = match t.why {
        Why::Missing => (
            format!("There is no sandbox named {name}, and only the person makes one."),
            format!(
                "You make the sandboxes yourself, in a terminal with sbx. Make one for the repository, with a clone of \
                 its own and the name {name}. Then write to the session again."
            ),
        ),
        Why::Held => (
            format!(
                "Something in the sandbox {name} still has this conversation and could not be ended."
            ),
            format!("You can end all that runs there, also other sessions, with: sbx stop {name}"),
        ),
        Why::Silent => (
            format!("The sandbox {name} did not answer in time."),
            "You can see how it is with: sbx ls. Then write to the session again.".into(),
        ),
        Why::NotFetched | Why::TooLarge => (
            format!(
                "The sandbox {name} did not give the conversation, so it isn't known what Claude has been told."
            ),
            String::new(),
        ),
        Why::NotRun => (
            format!("Nothing could be run in the sandbox {name}."),
            "You can see how it is with: sbx ls. Then write to the session again.".into(),
        ),
    };
    NotSettled {
        why,
        help,
        said: t.said,
        is_gone: matches!(t.why, Why::Missing | Why::TooLarge),
    }
}

/// A folder with large and small letters as they are on the disk. Windows finds it in any case, and a sandbox doesn't.
/// Takes time.
fn as_on_disk(folder: &Path) -> PathBuf {
    let mut found = PathBuf::new();
    for part in folder.components() {
        let std::path::Component::Normal(name) = part else {
            found.push(part);
            continue;
        };
        let all = std::fs::read_dir(&found).into_iter().flatten().flatten();
        let all: Vec<_> = all.map(|e| e.file_name()).collect();
        let same = |n: &&OsString| {
            n.to_string_lossy().to_lowercase() == name.to_string_lossy().to_lowercase()
        };
        let exact = all.iter().any(|n| n == name);
        let real = all.iter().find(same).filter(|_| !exact);
        found.push(real.map_or(name, |n| n.as_os_str()));
    }
    found
}

/// How a folder on this PC is written in a sandbox's clone, which has the same path. One that is written so already
/// stays. `None` for one on the network.
fn in_sandbox(folder: &Path) -> Option<String> {
    let folder = folder.to_str()?;
    let folder = folder.replace('\\', "/");
    let folder = folder.strip_prefix("//?/").unwrap_or(&folder);
    if folder.starts_with('/') {
        return (!folder.starts_with("//")).then(|| folder.into());
    }
    let (drive, rest) = folder.split_once(":/")?;
    let is_drive = drive.len() == 1 && drive.starts_with(|c: char| c.is_ascii_alphabetic());
    is_drive.then(|| format!("/{}/{rest}", drive.to_lowercase()))
}

/// The settings that a terminal gets, and the file where what it tells is written.
fn terminal_files(own: &Path) -> (PathBuf, PathBuf) {
    (own.join("hooks.json"), own.join("heard.jsonl"))
}

fn not_written(e: io::Error) -> String {
    format!("The session's files could not be written: {e}")
}

/// A conversation as Claude Code has written it down.
pub struct Transcript(PathBuf, Option<Ids>);

impl Transcript {
    /// The messages that Claude has been given.
    pub fn messages(&self) -> Vec<String> {
        messages_given(&self.0).unwrap_or_default()
    }

    /// The ids of those messages.
    pub fn ids(&self) -> Ids {
        let read = || Ids::new(ids_given(&self.0).unwrap_or_default());
        self.1.clone().unwrap_or_else(read)
    }

    /// When they are known already. One from a sandbox can be large, so it isn't read on the hub's thread.
    pub fn with_ids(self, ids: Ids) -> Self {
        Transcript(self.0, Some(ids))
    }

    /// In bytes.
    pub fn length(&self) -> u64 {
        self.0.metadata().map_or(0, |m| m.len())
    }

    /// What the conversation had cost when the transcript had this length.
    pub fn cost(&self, length: u64) -> Option<u64> {
        cost_in(&self.0, length).ok()
    }

    /// What has come since it had this length. The `/clear` that began it isn't counted.
    pub fn said_since(&self, length: u64) -> Vec<Item> {
        let new = || {
            let mut file = File::open(&self.0)?;
            file.seek(SeekFrom::Start(length))?;
            io::Result::Ok(read_transcript(BufReader::new(file)))
        };
        let mut new = new().unwrap_or_default();
        if length == 0 && new.first().is_some_and(|i| is_clear(&i.text, &[])) {
            new.remove(0);
        }
        new
    }
}

/// Whether these folders are there. They are the ones that the person gives the app, which are on this PC wherever the
/// sessions run.
pub fn are_there<'a>(folders: impl IntoIterator<Item = &'a PathBuf>) -> Result<(), String> {
    match folders.into_iter().find(|f| !f.is_dir()) {
        Some(gone) => Err(format!("There is no folder {}.", gone.display())),
        None => Ok(()),
    }
}

/// Whether one of those folders is `outer` or somewhere in it, however the two are written.
pub fn is_inside(folder: &Path, outer: &Path) -> bool {
    match (folder.canonicalize(), outer.canonicalize()) {
        (Ok(f), Ok(o)) => f.starts_with(o),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_has_the_same_path_in_a_clone() {
        for (here, there) in [
            (r"C:\Workspace\min mapp", Some("/c/Workspace/min mapp")),
            (r"\\?\D:\x", Some("/d/x")),
            ("/c/Workspace/x", Some("/c/Workspace/x")),
            (r"\\server\share", None),
            (r"\\?\UNC\server\share", None),
            ("x", None),
        ] {
            assert_eq!(in_sandbox(Path::new(here)).as_deref(), there, "{here}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_is_spelled_as_it_is_on_the_disk() {
        let name = format!("Min Mapp {}", uuid::Uuid::new_v4());
        let folder = std::env::temp_dir().join(&name);
        std::fs::create_dir_all(folder.join("Repo")).unwrap();
        // Some part above may have a short name such as RUNNER~1, which stays.
        let other = std::env::temp_dir().join(name.to_lowercase());
        let there = as_on_disk(&other.join("REPO").join("not there"));
        assert!(there.ends_with(Path::new(&name).join("Repo").join("not there")));
        assert_eq!(as_on_disk(Path::new("/c/X")), Path::new("/c/X"));
        std::fs::remove_dir_all(folder).unwrap();
    }
}
