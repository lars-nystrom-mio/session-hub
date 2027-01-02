//! Where a session runs, and how things are done there: start it, read its transcript, work with git and write its
//! instructions. The rest of the hub asks here, and never opens a session's folder or transcript by itself.
//!
//! The hub's own thread calls everything that isn't said to take time, so none of that may wait for another computer.
//! Nothing here tells where a file is, since it may not be on this PC.
use crate::hub::Config;
use crate::launch::Launch;
use crate::process::{Ids, Output, Process};
use crate::sandbox::{Cloned, Sandbox, SignIn, Trouble, Why};
use crate::store::Record;
use crate::terminal::{self, InTerminal, Went, hooks, open_ones};
use crate::worktree::{self, Worktree};
use hub_core::claude::{
    claude_path, cost_in, ids_given, messages_given, projects_dir, transcript_in,
};
use hub_core::commands::is_clear;
use hub_core::conversation::{Item, read_transcript};
use hub_core::failure::Failure;
use hub_core::sandbox::Asks;
use hub_core::session::{Place, Role, Session};
use serde_json::Value;
use std::env::current_exe;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, BufReader, ErrorKind, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long Claude Code gets to say what is open in terminals. A window gives up on the hub after longer than this.
const TIME_TO_LOOK: Duration = Duration::from_secs(8);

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

/// For a start in a sandbox.
pub struct Starts {
    /// The folder of the person's that the session was asked to work in, on this PC.
    pub folder: PathBuf,
    /// What its worktree is called, for a delivery.
    pub worktree: Option<String>,
    /// The worktree that it has already, unless it was removed.
    pub made: Option<Worktree>,
}

/// What was found when a sandbox had ended what was left of a conversation's last process.
pub struct Settled {
    /// The ids of the messages that Claude has.
    pub ids: Ids,
    /// `None` when it wasn't asked for. With an error, nothing may start.
    pub works_in: Option<Result<WorksIn, NotSettled>>,
}

/// Where a session works, and what on.
pub struct WorksIn {
    /// As it has to be written.
    pub folder: PathBuf,
    /// If it is to have one.
    pub worktree: Option<Worktree>,
    /// It is on the subscription, though Claude Code says that it has a key from `apiKeyHelper`. See `SignIn::ByProxy`.
    pub by_proxy: bool,
}

pub const NO_TERMINAL: &str = "A session in a sandbox can't be opened in a terminal yet.";

impl Site {
    /// The only way to get one, so another place can't be taken for this PC. `own` is as in `Ready`.
    pub fn of(place: Place, config: &Config, own: &Path) -> Self {
        let sandbox = match place {
            Place::ThisPc | Place::AsInASandbox => None,
            Place::Sandbox(name) => Some(InSandbox {
                sandbox: match &config.sandboxes {
                    None => Err(
                        "Docker Sandboxes (sbx) isn't on this computer. The app looks for it when the hub starts.",
                    ),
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

    /// Claude Code's word for how much this session may do without asking. Only in a sandbox can that be everything.
    pub fn mode(&self, session: &Session) -> &'static str {
        match &self.sandbox {
            Some(_) => mode_in_sandbox(session),
            None => session.setup.mode.word(),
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
                Ok(_) if in_sandbox(folder).is_none() => NOT_IN_ONE,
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

    /// What has to be done before each start, in a sandbox: end what is left of the last process, fetch the transcript,
    /// and for what `starts` see that it has a clone of its own, with a worktree for a delivery, and that it is on the
    /// subscription. When any of it fails, nothing may start. Takes time.
    pub fn settle(
        &self,
        conversation: &str,
        starts: Option<Starts>,
    ) -> Result<Settled, NotSettled> {
        let Some(s) = &self.sandbox else {
            return Ok(Settled {
                ids: Ids::default(),
                works_in: starts.map(|s| {
                    Ok(WorksIn {
                        folder: s.folder,
                        worktree: None,
                        by_proxy: false,
                    })
                }),
            });
        };
        let sandbox = s.sandbox.as_ref().map_err(|e| NotSettled::from(*e))?;
        let conversation = conversation.parse();
        let conversation = conversation.map_err(|_| NotSettled::from(DAMAGED))?;
        let settled = sandbox.settle(conversation, &s.copy);
        let ids = settled.map_err(|t| in_words(t, &sandbox.name))?;
        let works_in = starts.map(|s| works_in(sandbox, &s));
        Ok(Settled { ids, works_in })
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

    /// Whether a session on this PC can work in its worktree as it is. When it isn't known, it isn't, and `make_worktree` finds
    /// out.
    pub fn has_worktree(&self, w: &Worktree) -> bool {
        w.is_whole().is_ok()
    }

    /// Whether it is known that there is nothing left of this worktree to remove. What the record says is all that can be
    /// known at once of one in a sandbox.
    pub fn is_removed(&self, record: &Record, w: &Worktree) -> bool {
        match &self.sandbox {
            Some(_) => record.worktree_removed,
            None => !w.path.is_dir(),
        }
    }

    /// A worktree for a session that was asked to work in this folder of the person's, or the one with this name that
    /// is there already. `None` when the folder isn't in a repository. Only on this PC, since `settle` does it in a
    /// sandbox. Takes time.
    pub fn make_worktree(&self, folder: &Path, name: &str) -> Result<Option<Worktree>, String> {
        if self.sandbox.is_some() {
            return Err("Git on this PC can't work in a sandbox.".into());
        }
        worktree::make(folder, name)
    }

    /// Remove a worktree if its work is merged. True when it is gone. One in a sandbox that has stopped stays until
    /// another time. Takes time.
    pub fn remove_if_merged(&self, w: &Worktree) -> Result<bool, String> {
        if let Some(s) = &self.sandbox {
            let sandbox = s.sandbox.as_ref().map_err(|e| e.to_string())?;
            let why = |t: Trouble| format!("{:?}", t.why);
            let clone = sandbox.clone_with(&w.repo).map_err(why)?;
            let name = w.path.file_name().unwrap_or_default().to_string_lossy();
            // The sandbox may have been made anew, from another folder.
            if Path::new(&path_in(&clone, &name)) != w.path {
                return Err("It is in another clone.".into());
            }
            return sandbox.remove_worktree(&clone, &name).map_err(why);
        }
        worktree::remove_if_merged(w)
    }
}

const DAMAGED: &str = "Its record is damaged.";
const NOT_IN_ONE: &str = "Its folder can't be in a sandbox.";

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

/// Claude Code's word for not asking for permission at all.
pub const NEVER_ASKS: &str = "bypassPermissions";

fn mode_in_sandbox(session: &Session) -> &'static str {
    match session.asks {
        Asks::Never => NEVER_ASKS,
        Asks::AsChosen => session.setup.mode.word(),
    }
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
        let folder = folder.ok_or_else(|| not(NOT_IN_ONE))?;
        let tools = ready.tools.to_string();
        let args = launch(record, ready, Path::new("claude"), |l| {
            let mcp = OsStr::new(&tools);
            let permission_mode = mode_in_sandbox(&record.session);
            Launch {
                mcp,
                permission_mode,
                ..l
            }
            .inside()
        });
        let args = args.ok_or_else(|| not(DAMAGED))?;
        let (command, opening) = sandbox.start(&folder, conversation, &args, &ready.instructions);
        let inside = sandbox.inside(conversation, opening, self.copy.clone());
        Process::start_in(command, Some(inside), tell)
            .map_err(|_| not("Docker Sandboxes (sbx) did not start."))
    }
}

/// Where a worktree with this name is in a sandbox. Worked out here and never taken from the sandbox.
fn path_in(clone: &Cloned, name: &str) -> String {
    format!("{}/.claude/worktrees/{name}", clone.root)
}

/// Where a session in this sandbox is to work, when it would be on the subscription there.
fn works_in(sandbox: &Sandbox, starts: &Starts) -> Result<WorksIn, NotSettled> {
    let words = |t| in_words(t, &sandbox.name);
    let clone = clone_for(sandbox, starts)?;
    sandbox.signs_in().map_err(words)?;
    let (folder, worktree) = folder_in(sandbox, starts, clone)?;
    // The last, since the settings in the folder count too.
    let inside = in_sandbox(&folder).ok_or_else(|| NotSettled::from(NOT_IN_ONE))?;
    let how = sandbox.signed_in(&inside).map_err(words)?;
    Ok(WorksIn {
        folder,
        worktree,
        by_proxy: how == SignIn::ByProxy,
    })
}

fn is_gone(folder: &Path) -> NotSettled {
    NotSettled {
        failure: Failure::Folder,
        ..NotSettled::from(&*format!("The folder {} is gone.", folder.display()))
    }
}

/// The folder of the person's that the session works in. What they have done with theirs since doesn't matter to a
/// worktree that was made.
fn asked_for(starts: &Starts) -> &Path {
    starts.made.as_ref().map_or(&starts.folder, |w| &w.repo)
}

/// The clone that it works in.
fn clone_for(sandbox: &Sandbox, starts: &Starts) -> Result<Cloned, NotSettled> {
    let folder = asked_for(starts);
    if !folder.is_dir() {
        return Err(is_gone(folder));
    }
    let clone = sandbox.clone_with(folder);
    clone.map_err(|t| in_words(t, &sandbox.name))
}

/// Its folder there, with its worktree if it is to have one.
fn folder_in(
    sandbox: &Sandbox,
    starts: &Starts,
    clone: Cloned,
) -> Result<(PathBuf, Option<Worktree>), NotSettled> {
    let words = |t| in_words(t, &sandbox.name);
    let made = starts.made.as_ref();
    let inside = match made {
        Some(w) => w.folder.strip_prefix(&w.path).ok().map(Into::into),
        None => within(asked_for(starts), &clone.repo),
    };
    let inside = inside.ok_or_else(|| NotSettled::from(DAMAGED))?;
    let Some(name) = &starts.worktree else {
        // The clone has the spelling that the person gave sbx, which can be another than the disk's.
        let parts = clone.repo.components().chain(inside.components());
        return Ok((parts.collect(), None));
    };
    let parts = inside.iter().map(|p| p.to_string_lossy());
    let inside = parts.collect::<Vec<_>>().join("/");
    let path = path_in(&clone, name);
    let has_folder = sandbox.make_worktree(&clone, name, &inside);
    let has_folder = has_folder.map_err(|t| {
        let why = t.why;
        let mut not = words(t);
        if why != Why::NoClone {
            not.failure = Failure::Worktree;
        }
        if why == Why::Half {
            not.help = format!(
                "The folder {path} in the sandbox {} is only half a worktree, since git was cut off while it made or \
                 removed it. Copy what you want to keep from the folder and then delete it. You get into the sandbox \
                 with: sbx exec -it {} bash. The next message makes a new one. Commits are kept, but changes that \
                 weren't committed are only in the folder.",
                sandbox.name, sandbox.name
            );
        }
        not
    })?;
    // Claude Code goes by the folder, so a conversation can't go on in another.
    if let Some(w) = made.filter(|_| !has_folder) {
        return Err(is_gone(&w.folder));
    }
    let folder: PathBuf = match has_folder && !inside.is_empty() {
        true => format!("{path}/{inside}").into(),
        false => path.clone().into(),
    };
    let made = Worktree {
        repo: clone.repo,
        path: path.into(),
        folder: folder.clone(),
    };
    Ok((folder, Some(made)))
}

/// Why nothing may start in a sandbox.
pub struct NotSettled {
    /// In the hub's own words, since its orchestrator hears it too.
    pub why: String,
    /// What the person can do about it. Not for an orchestrator, which could do it itself and end others' work.
    pub help: String,
    /// What sbx or something in the sandbox wrote. Only for the person.
    pub said: String,
    /// Nothing is left of the last process all the same.
    pub is_gone: bool,
    /// What it is counted as.
    pub failure: Failure,
}

impl From<&str> for NotSettled {
    fn from(why: &str) -> Self {
        NotSettled {
            why: why.into(),
            help: String::new(),
            said: String::new(),
            is_gone: false,
            failure: Failure::Start,
        }
    }
}

fn in_words(t: Trouble, name: &str) -> NotSettled {
    let on_a_key = format!(
        "A session in the sandbox {name} would run on an API key, and not on the person's Claude subscription."
    );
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
        Why::NoClone => (
            format!("The sandbox {name} has no clone of its own of the session's repository."),
            "Without one the session could work in your own files. A sandbox gets its clone when you make it, with: sbx \
             create --clone. It has to be of the repository that the session works in. If you remove a sandbox to make \
             it again, what is only in it is lost."
                .into(),
        ),
        Why::Half => (
            "Its worktree is only half there. Leave the folder alone, since there may be work in it that isn't \
             committed. The person has been told what to do."
                .into(),
            String::new(),
        ),
        Why::NoServer => (
            format!(
                "The clone in the sandbox {name} has no server to get the newest commit of the default branch from."
            ),
            format!(
                "It goes by the clone's remote origin. sbx sets it each time the sandbox starts, from the origin of your \
                 own checkout, if that is a web or SSH address. Set it there, stop the sandbox with: sbx stop {name}, \
                 and then write to the session again. That also ends other sessions in the sandbox."
            ),
        ),
        Why::ServerSilent => (
            format!(
                "Git in the sandbox {name} could not get the newest commit of the default branch from the server."
            ),
            format!(
                "The sandbox needs to reach the server, and its own sign-in there. You can see what it may reach with: \
                 sbx policy ls {name}, and which sign-ins are stored with: sbx secret ls. Then write to the session \
                 again."
            ),
        ),
        Why::Git => (
            format!("Git in the sandbox {name} could not make a worktree."),
            String::new(),
        ),
        Why::KeyStored => (
            on_a_key,
            format!(
                "Docker has an API key for Claude stored on this computer, and uses it for this sandbox. Remove it with: \
                 sbx secret rm anthropic. That also signs out your other sandboxes. Then start Claude Code with: sbx run \
                 --name {name}, write /login there and choose your subscription. Then write to the session again."
            ),
        ),
        Why::KeyInside => (
            on_a_key,
            "Claude Code found the key in the sandbox. It can be in the settings of the repository \
             (.claude/settings.json or .claude/settings.local.json) or in ~/.claude/settings.json in the sandbox, as \
             ANTHROPIC_API_KEY, ANTHROPIC_AUTH_TOKEN or apiKeyHelper. Remove it there, and then write to the session \
             again."
                .into(),
        ),
        Why::NotSignedIn => (
            format!("The sandbox {name} isn't signed in with the person's Claude subscription."),
            format!(
                "Start Claude Code in the sandbox with: sbx run --name {name}, write /login there and choose your \
                 subscription. Then write to the session again."
            ),
        ),
        Why::SignInUnknown => (
            format!(
                "It isn't known if a session in the sandbox {name} would run on the person's Claude subscription."
            ),
            format!(
                "You can see what Docker says with: sbx inspect {name}. Auth mode has to be: oauth · anthropic. If it is, \
                 start Claude Code there with: sbx run --name {name}, and see with /status what it is signed in with. \
                 Then write to the session again."
            ),
        ),
    };
    NotSettled {
        why,
        help,
        said: t.said,
        is_gone: matches!(t.why, Why::Missing | Why::TooLarge),
        failure: match t.why {
            Why::KeyStored | Why::KeyInside | Why::NotSignedIn | Why::SignInUnknown => {
                Failure::SignIn
            }
            _ => Failure::Start,
        },
    }
}

/// How a folder on this PC is written in a sandbox's clone, which has the same path. One that is written so already
/// stays. `None` for one on the network.
pub(crate) fn in_sandbox(folder: &Path) -> Option<String> {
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

/// Where this folder is in the repository that has its top here, or in another worktree of it. `None` when it is in
/// another repository, such as one inside this one, or when that isn't known. Spelled as on the disk, since a sandbox
/// tells large letters from small.
pub(crate) fn within(folder: &Path, repo: &Path) -> Option<PathBuf> {
    let (folder, repo) = (folder.canonicalize().ok()?, repo.canonicalize().ok()?);
    let mut top = None;
    for f in folder.ancestors() {
        if f.join(".git").try_exists().ok()? {
            top = Some(f);
            break;
        }
    }
    let top = top?;
    if top != repo {
        // A submodule's leads to another place in `.git`.
        let link = std::fs::read_to_string(top.join(".git")).ok()?;
        let its = top.join(link.strip_prefix("gitdir:")?.trim());
        let its = its.canonicalize().ok()?;
        if its.parent()? != repo.join(".git").join("worktrees") {
            return None;
        }
    }
    folder.strip_prefix(top).ok().map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_belongs_to_the_nearest_repository() {
        let all = std::env::temp_dir().join(format!("within-{}", uuid::Uuid::new_v4()));
        let repo = all.join("Repo");
        let make = |f: &str| std::fs::create_dir_all(repo.join(f)).unwrap();
        let link = |f: &str, to: &str| {
            make(f);
            let to = repo.join(".git").join(to);
            std::fs::create_dir_all(&to).unwrap();
            let text = format!("gitdir: {}\n", to.display());
            std::fs::write(repo.join(f).join(".git"), text).unwrap();
        };
        make(".git");
        make("Sub/deep");
        make("vendor/inner/.git");
        link("module", "modules/module");
        link(".claude/worktrees/x", "worktrees/x");
        make(".claude/worktrees/x/Sub");
        let is = |f: &str| within(&repo.join(f), &repo);
        assert_eq!(is(""), Some("".into()));
        assert_eq!(is("Sub/deep"), Some(Path::new("Sub").join("deep")));
        assert_eq!(is(".claude/worktrees/x/Sub"), Some("Sub".into()));
        for other in ["vendor/inner", "module", "gone", ".."] {
            assert_eq!(is(other), None, "{other}");
        }
        #[cfg(windows)]
        assert_eq!(is("SUB"), Some("Sub".into()));
        std::fs::remove_dir_all(all).unwrap();
    }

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
}
