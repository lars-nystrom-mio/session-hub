//! Where a session runs, and how things are done there: start it, read its transcript, work with git and write its
//! instructions. The rest of the hub asks here, and never opens a session's folder or transcript by itself.
//!
//! The hub's own thread calls everything that isn't said to take time, so none of that may wait for another computer.
//! Nothing here tells where a file is, since it may not be on this PC.
use crate::hub::Config;
use crate::launch::Launch;
use crate::process::{Output, Process};
use crate::store::Record;
use crate::terminal::{self, InTerminal, Went, hooks, open_ones};
use crate::worktree::{self, Worktree};
use hub_core::claude::{
    claude_path, cost_in, ids_given, messages_given, projects_dir, transcript_in,
};
use hub_core::commands::is_clear;
use hub_core::conversation::{Item, read_transcript};
use hub_core::failure::Failure;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::env::current_exe;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long Claude Code gets to say what is open in terminals. A window gives up on the hub after longer than this.
const TIME_TO_LOOK: Duration = Duration::from_secs(8);

/// Kept in a session's record. One that this hub doesn't know can't be read, and then the session is left out. It must
/// never be taken for this PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Place {
    #[default]
    ThisPc,
    /// On this PC, but with the hub's tools as in a sandbox. Only for tests and `tools/real`, and never in a record.
    #[serde(skip)]
    AsInASandbox,
}

impl Place {
    pub fn is_this_pc(&self) -> bool {
        *self == Place::ThisPc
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
}

impl Site {
    /// The only way to get one, so another place can't be taken for this PC.
    pub fn of(place: Place, config: &Config) -> Self {
        match place {
            Place::ThisPc | Place::AsInASandbox => Site {
                claude: config.claude.clone(),
                claude_config: config.claude_config.clone(),
                program: config.program.clone(),
            },
        }
    }

    fn claude(&self) -> Result<PathBuf, String> {
        let claude = self.claude.clone().or_else(claude_path);
        claude.ok_or("Claude Code was not found on PATH.".into())
    }

    /// What is known at once to be in the way of a start. `start` can fail all the same.
    pub fn can_start(&self, record: &Record) -> Result<(), NotStarted> {
        let folder = &record.session.folder;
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

    /// Start a process. `tell` gets everything from it, on other threads.
    pub fn start(
        &self,
        record: &Record,
        ready: &Ready,
        tell: impl Fn(Output) + Clone + Send + 'static,
    ) -> Result<Process, NotStarted> {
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
        let (session, conversation) = (&record.session, record.conversation());
        Ok(then(Launch {
            claude: &self.claude()?,
            session: conversation.parse().map_err(|_| "Its record is damaged.")?,
            resume: ready.resume,
            name: &session.name,
            folder: &session.folder,
            more_folders: &session.repos,
            model: &session.setup.model,
            permission_mode: session.setup.mode.word(),
            role_file: &role_file,
            mcp_file: &mcp_file,
        }))
    }

    /// Where a conversation went in the terminal that it was last opened in. `own` is as in `Ready`.
    pub fn went(&self, own: &Path, conversation: &str) -> Went {
        terminal::went(&terminal_files(own).1, conversation)
    }

    /// The conversations that are open in terminals. Takes time.
    pub fn open_ones(&self) -> Result<Vec<String>, String> {
        open_ones(&self.claude()?, self.claude_config.as_deref(), TIME_TO_LOOK)
    }

    /// What Claude Code has written down of a conversation. `None` until it has been given its first message, and
    /// then the next start begins the conversation anew. So it must never mean that it isn't known.
    pub fn transcript(&self, conversation: &str) -> Option<Transcript> {
        let config = self.claude_config.as_ref();
        let projects = config.map_or_else(projects_dir, |c| c.join("projects"));
        transcript_in(&projects, conversation).map(Transcript)
    }

    /// Whether a session can work in its worktree as it is. When it isn't known, it isn't, and `make_worktree` finds
    /// out.
    pub fn has_worktree(&self, w: &Worktree) -> bool {
        w.is_whole().is_ok()
    }

    /// Whether it is known that there is nothing left of a worktree to remove.
    pub fn is_removed(&self, w: &Worktree) -> bool {
        !w.path.is_dir()
    }

    /// A worktree for a session that was asked to work in this folder of the person's, or the one with this name that
    /// is there already. `None` when the folder isn't in a repository. Takes time.
    pub fn make_worktree(&self, folder: &Path, name: &str) -> Result<Option<Worktree>, String> {
        worktree::make(folder, name)
    }

    /// Remove a worktree if its work is merged. True when it is gone. Takes time.
    pub fn remove_if_merged(&self, w: &Worktree) -> Result<bool, String> {
        worktree::remove_if_merged(w)
    }
}

/// The settings that a terminal gets, and the file where what it tells is written.
fn terminal_files(own: &Path) -> (PathBuf, PathBuf) {
    (own.join("hooks.json"), own.join("heard.jsonl"))
}

fn not_written(e: io::Error) -> String {
    format!("The session's files could not be written: {e}")
}

/// A conversation as Claude Code has written it down.
pub struct Transcript(PathBuf);

impl Transcript {
    /// The messages that Claude has been given.
    pub fn messages(&self) -> Vec<String> {
        messages_given(&self.0).unwrap_or_default()
    }

    /// The ids of those messages.
    pub fn ids(&self) -> HashSet<String> {
        ids_given(&self.0).unwrap_or_default()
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
