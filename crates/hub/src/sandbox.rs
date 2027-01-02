//! Running things in a Docker sandbox with `sbx`. The person makes the sandboxes. Nothing here makes, stops or removes
//! one, though `sbx exec` starts one that has stopped.
//!
//! What comes out of a sandbox is data: anything in it can have written it. So what goes wrong is told in words of the
//! hub's own, and what the sandbox said is kept apart.
use crate::command::output_of;
use crate::job::Job;
use crate::launch::{hide_console, without_key};
use crate::place::{in_sandbox, is_inside, within};
use crate::process::{Ids, Inside, LONGEST, read_tail};
use base64::prelude::*;
use hub_core::claude::{find_on_path, ids_given};
use hub_core::sandbox::{Fits, Found, ITS_FILE, free_name};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use uuid::Uuid;

const START: &str = include_str!("inside/start.sh");
const END: &str = include_str!("inside/end.sh");
const WORKTREE: &str = include_str!("inside/worktree.sh");
const SIGN_IN: &str = include_str!("inside/sign-in.sh");

/// How long each step gets: to end what is left and give the transcript, to get ready, and for Claude Code to get going.
/// Ending what is left can take 36 seconds, and a sandbox that has stopped is started first. In the trial that took 3
/// seconds, Claude Code at most 5, and a transcript of 60 MB less than one.
pub const PATIENCE: Duration = Duration::from_secs(90);
/// Docker's program on this PC. Only the app itself looks for it, so that no test reaches the person's own sandboxes.
pub fn sbx_path() -> Option<PathBuf> {
    find_on_path(&[if cfg!(windows) { "sbx.exe" } else { "sbx" }])
}

/// How long `sbx ls` gets.
const TIME_TO_LIST: Duration = Duration::from_secs(10);
/// How long `sbx inspect` gets.
const TIME_TO_INSPECT: Duration = Duration::from_secs(10);
/// And when a window waits for it. Less than `Timing::patience` in `client.rs`, or the window takes the hub for gone.
const TIME_TO_LOOK: Duration = Duration::from_secs(6);
/// The largest transcript that is taken from a sandbox, in bytes, so that one can't fill the disk.
const LARGEST: u64 = 512 * 1024 * 1024;
/// Where sbx mounts the person's checkout for a sandbox that has a clone of it.
const SOURCE: &str = "/run/sandbox/source";
/// Git gets this many times the patience. It may wait for another and then for a server, which has limits of its own in
/// `inside/worktree.sh`.
const FOR_GIT: u32 = 3;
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
    /// It hasn't a clone of its own of the folder's repository, or that isn't known. A session could then work in the
    /// person's checkout.
    NoClone,
    /// Git was cut off while it made or removed the worktree, and there may be work in it.
    Half,
    /// The clone has no server but the person's checkout, if any.
    NoServer,
    /// Git there couldn't ask the server.
    ServerSilent,
    /// Git there failed in another way.
    Git,
    /// sbx on this PC signs in with an API key.
    KeyStored,
    /// Claude Code there would use an API key that it has found.
    KeyInside,
    /// It has no sign-in with a subscription.
    NotSignedIn,
    /// It isn't known what it is signed in with.
    SignInUnknown,
}

/// How a session in a sandbox is on the person's subscription.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SignIn {
    /// Claude Code there has the sign-in, or a stand-in for it.
    Own,
    /// It has Docker's `apiKeyHelper`, which gives a fixed word that sbx on this PC replaces with the sign-in. Claude Code
    /// takes it for a key.
    ByProxy,
}

/// A sandbox's own clone of a repository of the person's.
#[derive(Clone, Debug, PartialEq)]
pub struct Cloned {
    /// The person's checkout, on this PC.
    pub repo: PathBuf,
    /// Where the clone is in the sandbox.
    pub root: String,
}

/// What a sandbox answered about a worktree.
#[derive(Clone, Copy, Debug, PartialEq)]
enum AboutWorktree {
    /// It is there and whole. Whether it has the folder that was asked for.
    Made(bool),
    Gone,
    Kept,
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
        let c = self.exec(&[], END, "hub-end", conversation);
        let part = to.with_extension("part");
        let into = part.clone();
        let (settled, _) = self.hear(c, self.patience, Why::NotFetched, move |from| {
            take_answer(from, &into)
        })?;
        if settled == Settled::NoTranscript {
            return Ok(Ids::default());
        }
        let not = |e| trouble(Why::NotFetched, e);
        std::fs::rename(&part, to).map_err(not)?;
        ids_given(to).map(Ids::new).map_err(not)
    }

    /// Run this there, and give what `read` makes of its answer, with what was written besides. `None` from `read` is no
    /// answer, which is `unclear` unless sbx couldn't run it. Takes time.
    fn hear<T: Send + 'static>(
        &self,
        mut c: Command,
        patience: Duration,
        unclear: Why,
        read: impl FnOnce(BufReader<ChildStdout>) -> Result<Option<T>, Why> + Send + 'static,
    ) -> Result<(T, String), Trouble> {
        c.stdin(Stdio::null());
        let mut child = c.spawn().map_err(|e| trouble(Why::NotRun, e))?;
        // It goes with the hub.
        let job = Job::around_one(&child);
        let stdout = child.stdout.take().expect("stdout is piped");
        let (errors, all_read) = read_tail(child.stderr.take().expect("stderr is piped"));
        let (tx, answer) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(read(BufReader::new(stdout)));
        });
        let answer = answer.recv_timeout(patience);
        // The answer is whole by itself, so it doesn't matter how sbx ends after it, or whether it does.
        let code = end(&mut child, job);
        let _ = all_read.recv_timeout(Duration::from_millis(500));
        let said = String::from_utf8_lossy(&errors.lock().unwrap()).into_owned();
        match answer.map_err(|_| trouble(Why::Silent, &said))? {
            Ok(Some(answer)) => Ok((answer, said)),
            Ok(None) if code == Some(NOT_RUN) => {
                let missing = self.listed().is_ok_and(|s| s.is_none());
                let why = if missing { Why::Missing } else { Why::NotRun };
                Err(trouble(why, said))
            }
            Ok(None) => Err(trouble(unclear, said)),
            Err(why) => Err(trouble(why, said)),
        }
    }

    /// The sandbox's own clone of the repository that this folder on this PC is in. An error when it has none, or when
    /// that isn't known. sbx on this PC says what is mounted, so nothing in the sandbox can answer for it. Starts
    /// nothing. Takes time.
    pub fn clone_with(&self, folder: &Path) -> Result<Cloned, Trouble> {
        let listed = self.listed()?.ok_or(trouble(Why::Missing, ""))?;
        clone_in(&listed["mounts"], folder).ok_or(trouble(Why::NoClone, ""))
    }

    /// Whether sbx on this PC signs in to Claude with the person's subscription for it. Nothing in the sandbox can answer
    /// for it. An error when it doesn't, or when that isn't known. Starts nothing. Takes time.
    pub fn signs_in(&self) -> Result<(), Trouble> {
        let mut c = Command::new(&self.sbx);
        c.args(["inspect", &self.name]);
        without_key(&mut c);
        // It also lists the names of stored secrets, so nothing of it is told, also when it fails.
        let all = output_of(c, "sbx inspect", TIME_TO_INSPECT);
        let all = all.map_err(|_| trouble(Why::SignInUnknown, ""))?;
        auth_mode_in(&all).map_err(|why| trouble(why, ""))
    }

    /// Whether Claude Code would run on the subscription in this folder of the sandbox's. `signs_in` has to have said so
    /// first, since a stand-in for a sign-in looks the same whatever sbx replaces it with. Takes time.
    pub fn signed_in(&self, folder: &str) -> Result<SignIn, Trouble> {
        let mut c = self.run(&[], SIGN_IN, "hub-sign-in");
        c.args([folder, "claude"]);
        let answer = self.hear(c, self.patience, Why::SignInUnknown, sign_in_in);
        answer.map(|(how, _)| how)
    }

    /// Make a worktree with this name in the clone, on the newest commit of the server's default branch, or find the
    /// whole one that is there. `folder` is where in it the session works. False when it has no such folder. Takes time.
    pub fn make_worktree(&self, of: &Cloned, name: &str, folder: &str) -> Result<bool, Trouble> {
        match self.about_worktree("make", of, name, folder)? {
            (AboutWorktree::Made(has), _) => Ok(has),
            (_, said) => Err(trouble(Why::Git, said)),
        }
    }

    /// Remove a worktree from the clone if all that it has is in the server's default branch. True when it is gone. A
    /// sandbox that has stopped isn't started for it, and then it isn't. Takes time.
    pub fn remove_worktree(&self, of: &Cloned, name: &str) -> Result<bool, Trouble> {
        if self.has_stopped()? {
            return Ok(false);
        }
        match self.about_worktree("remove", of, name, "")? {
            (AboutWorktree::Gone, _) => Ok(true),
            (AboutWorktree::Kept, _) => Ok(false),
            (_, said) => Err(trouble(Why::Git, said)),
        }
    }

    fn about_worktree(
        &self,
        what: &str,
        of: &Cloned,
        name: &str,
        folder: &str,
    ) -> Result<(AboutWorktree, String), Trouble> {
        // The script lets one in at a time too, but gives up after a while.
        let turn = turn_in(&self.name);
        let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
        let mut c = self.run(&[], WORKTREE, "hub-worktree");
        c.args([what, &of.root, name, folder]);
        self.hear(c, self.patience * FOR_GIT, Why::Git, about_worktree_in)
    }

    fn has_stopped(&self) -> Result<bool, Trouble> {
        let listed = self.listed()?.ok_or(trouble(Why::Missing, ""))?;
        Ok(listed["status"] == "stopped")
    }

    /// What sbx says of it, or `None` when there is no such sandbox. Starts nothing.
    fn listed(&self) -> Result<Option<Value>, Trouble> {
        let all = list(&self.sbx, TIME_TO_LIST).map_err(|e| trouble(Why::NotRun, e))?;
        Ok(all.into_iter().find(|s| s["name"] == *self.name))
    }

    /// Run a script there, for this conversation.
    fn exec(&self, flags: &[&str], script: &str, called: &str, conversation: Uuid) -> Command {
        let mut c = self.run(flags, script, called);
        c.arg(conversation.to_string());
        c
    }

    /// Run a script there. Its arguments are added to this.
    fn run(&self, flags: &[&str], script: &str, called: &str) -> Command {
        let mut c = Command::new(&self.sbx);
        c.arg("exec").args(flags).arg(&self.name);
        c.args(["sh", "-c", script, called]);
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        without_key(&mut c);
        hide_console(&mut c);
        c
    }
}

/// The sandbox that deliveries in each of these folders can run in, as sbx on this PC says. Starts none. Takes time.
pub fn that_fit(sbx: &Path, folders: Vec<PathBuf>) -> Vec<Found> {
    let (tx, rx) = channel();
    let (sbx, asked) = (sbx.to_path_buf(), folders.clone());
    // Not only sbx can be slow. A folder can be on a server that doesn't answer.
    std::thread::spawn(move || drop(tx.send(find(&sbx, asked))));
    let unknown = |folder| Found {
        folder,
        fits: Fits::Unknown,
    };
    let found = rx.recv_timeout(TIME_TO_LOOK + Duration::from_secs(1));
    found.unwrap_or_else(|_| folders.into_iter().map(unknown).collect())
}

fn find(sbx: &Path, folders: Vec<PathBuf>) -> Vec<Found> {
    let all = list(sbx, TIME_TO_LOOK);
    let name = |s: &Value| s["name"].as_str().map(String::from);
    let mut taken: Vec<_> = all.iter().flatten().filter_map(name).collect();
    // Two folders may be in the same repository, and two repositories may have the same name.
    let mut named: Vec<(PathBuf, String)> = vec![];
    let mut name_for = |top: &Path| {
        if let Some((_, name)) = named.iter().find(|(t, _)| t == top) {
            return name.clone();
        }
        let name = free_name(top, &taken);
        taken.push(name.clone());
        named.push((top.into(), name.clone()));
        name
    };
    let one = |folder: PathBuf| Found {
        fits: match &all {
            Ok(all) => fits(all, &folder, &mut name_for),
            Err(_) => Fits::Unknown,
        },
        folder,
    };
    folders.into_iter().map(one).collect()
}

fn fits(all: &[Value], folder: &Path, name_for: &mut dyn FnMut(&Path) -> String) -> Fits {
    let Some(top) = top_of(folder) else {
        return Fits::NoRepository;
    };
    let named = |has: &dyn Fn(&Value) -> bool| -> Vec<String> {
        let all = all.iter().filter(|s| has(&s["mounts"]));
        let names = all.filter_map(|s| s["name"].as_str());
        let names = names.filter(|n| Sandbox::is_name(n));
        names.map(Into::into).collect()
    };
    let mut clones = named(&|mounts| clone_in(mounts, folder).is_some());
    match clones.len() {
        1 => return Fits::One(clones.remove(0)),
        0 => {}
        _ => return Fits::Several(clones),
    }
    let first_with = |has: &dyn Fn(&(PathBuf, String, bool)) -> bool| {
        let any = |mounts: &Value| {
            let mut mounts = mounts.as_array().into_iter().flatten();
            mounts.any(|m| mount_in(m).is_some_and(|m| has(&m)))
        };
        named(&any).into_iter().next()
    };
    if let Some(name) =
        first_with(&|(here, there, _)| there == SOURCE && within(folder, here).is_some())
    {
        return Fits::Unsafe(name);
    }
    // It can write in the folder itself.
    if let Some(name) = first_with(&|(here, _, only_read)| !only_read && is_inside(folder, here)) {
        return Fits::NoClone(name);
    }
    let name = name_for(&top);
    let has_file = top.join(ITS_FILE).is_file();
    Fits::Nothing {
        top,
        name,
        has_file,
    }
}

/// The top of the repository that the folder is in, as `sbx create --clone` wants it: not of a worktree. `None` when it
/// is in none.
fn top_of(folder: &Path) -> Option<PathBuf> {
    // A last separator is left out.
    let folder: PathBuf = folder.components().collect();
    let top = folder.ancestors().find(|f| f.join(".git").exists())?;
    let of_worktree = || {
        let link = std::fs::read_to_string(top.join(".git")).ok()?;
        let its = top.join(link.strip_prefix("gitdir:")?.trim());
        let all = its.parent().filter(|p| p.ends_with("worktrees"))?;
        // Git writes C:/a.
        Some(all.parent()?.parent()?.components().collect())
    };
    Some(of_worktree().unwrap_or_else(|| top.into()))
}

/// Every sandbox, as sbx on this PC says. Starts none. Takes time.
fn list(sbx: &Path, patience: Duration) -> Result<Vec<Value>, String> {
    let mut c = Command::new(sbx);
    c.args(["ls", "--json"]);
    without_key(&mut c);
    list_in(&output_of(c, "sbx ls", patience)?)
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

/// To hold while git works in this sandbox.
fn turn_in(name: &str) -> Arc<Mutex<()>> {
    static ALL: Mutex<BTreeMap<String, Arc<Mutex<()>>>> = Mutex::new(BTreeMap::new());
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    all.entry(name.into()).or_default().clone()
}

/// What sbx says of a mount: `<folder on this PC>:<folder in the sandbox>`, and `:ro` when it can only be read there.
fn mount_in(m: &Value) -> Option<(PathBuf, String, bool)> {
    let m = m.as_str()?;
    let (m, only_read) = m.strip_suffix(":ro").map_or((m, false), |m| (m, true));
    let (here, there) = m.rsplit_once(":/")?;
    // Something after it that isn't known would hide what it is.
    if there.contains(':') {
        return None;
    }
    let there = format!("/{}", there.trim_end_matches('/'));
    Some((PathBuf::from(here), there, only_read))
}

/// From what sbx says is mounted in a sandbox. `None` unless it is certain that the folder is in a repository that the
/// sandbox has a clone of, and that nothing there can write in the person's checkout.
fn clone_in(mounts: &Value, folder: &Path) -> Option<Cloned> {
    let all: Option<Vec<_>> = mounts.as_array()?.iter().map(mount_in).collect();
    let all = all?;
    let mut sources = all.iter().filter(|(_, there, _)| there == SOURCE);
    let (repo, _, only_read) = sources.next()?;
    if !only_read || sources.next().is_some() || within(folder, repo).is_none() {
        return None;
    }
    let root = in_sandbox(repo)?;
    let holds = |outer: &str, inner: &str| {
        let rest = inner.strip_prefix(outer.trim_end_matches('/'));
        rest.is_some_and(|r| r.is_empty() || r.starts_with('/'))
    };
    let is_apart = |(here, there, only_read): &(PathBuf, String, bool)| {
        let over_it = holds(there, &root) || holds(&root, there);
        // One that isn't on this PC now could be anything.
        let of_it = is_inside(here, repo) || is_inside(repo, here) || !here.exists();
        !over_it && (*only_read || !of_it)
    };
    let others = all.iter().filter(|(_, there, _)| there != SOURCE);
    others.into_iter().all(is_apart).then(|| Cloned {
        repo: repo.clone(),
        root,
    })
}

/// Read the line that `inside/worktree.sh` writes. `None` when it isn't an answer.
fn about_worktree_in(from: impl BufRead) -> Result<Option<AboutWorktree>, Why> {
    let mut line = vec![];
    let _ = from.take(100).read_until(b'\n', &mut line);
    Err(match &line[..] {
        b"hub made folder\n" => return Ok(Some(AboutWorktree::Made(true))),
        b"hub made top\n" => return Ok(Some(AboutWorktree::Made(false))),
        b"hub gone\n" => return Ok(Some(AboutWorktree::Gone)),
        b"hub kept\n" => return Ok(Some(AboutWorktree::Kept)),
        b"hub no-clone\n" => Why::NoClone,
        b"hub half\n" => Why::Half,
        b"hub no-server\n" => Why::NoServer,
        b"hub not-fetched\n" => Why::ServerSilent,
        b"hub busy\n" => Why::Silent,
        b"hub failed\n" => Why::Git,
        _ => return Ok(None),
    })
}

/// From what `sbx inspect` writes for a person. What it can say isn't documented. Seen are `oauth · anthropic` and `not
/// configured`, and only the first is a sign-in with the subscription.
fn auth_mode_in(all: &str) -> Result<(), Why> {
    let mut modes = all.lines().filter_map(|l| {
        let mode = l.trim().strip_prefix("Auth mode:")?;
        let words = mode.split(|c: char| !c.is_ascii_alphanumeric());
        let words = words.filter(|w| !w.is_empty());
        Some(words.collect::<Vec<_>>().join(" ").to_lowercase())
    });
    let (mode, more) = (modes.next(), modes.next());
    match mode.as_deref().filter(|_| more.is_none()) {
        Some("oauth anthropic") => Ok(()),
        Some("not configured") => Err(Why::NotSignedIn),
        // Believed, from the texts in the program.
        Some("apikey anthropic" | "api key anthropic") => Err(Why::KeyStored),
        _ => Err(Why::SignInUnknown),
    }
}

/// Read the line that `inside/sign-in.sh` writes. `None` when it isn't an answer.
fn sign_in_in(from: impl BufRead) -> Result<Option<SignIn>, Why> {
    let mut line = vec![];
    let _ = from.take(300).read_until(b'\n', &mut line);
    let line = String::from_utf8_lossy(&line);
    let words: Vec<&str> = match line.strip_suffix('\n') {
        Some(l) => l.split(' ').collect(),
        None => return Ok(None),
    };
    let ["hub", "sign-in", provider, token, key, plan, helper] = words[..] else {
        return Ok(None);
    };
    match (provider, token, key, plan, helper) {
        ("firstParty", "apiKeyHelper", "apiKeyHelper", _, "docker") => Ok(Some(SignIn::ByProxy)),
        ("firstParty", "-" | "claude.ai", "-", "plan", _)
        | ("firstParty", "CLAUDE_CODE_OAUTH_TOKEN", "-", _, _) => Ok(Some(SignIn::Own)),
        ("firstParty", "none", "-", _, _) => Err(Why::NotSignedIn),
        ("firstParty", "ANTHROPIC_AUTH_TOKEN", _, _, _) => Err(Why::KeyInside),
        ("firstParty", _, key, _, _) if key != "-" => Err(Why::KeyInside),
        _ => Err(Why::SignInUnknown),
    }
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
fn list_in(all: &str) -> Result<Vec<Value>, String> {
    let all: Value = serde_json::from_str(all).map_err(|_| "sbx ls gave no JSON")?;
    let list = match &all {
        // What sbx writes when there are none hasn't been seen. It is in Go, where an empty list can become this.
        Value::Null => return Ok(vec![]),
        Value::Object(o) => o.values().find_map(Value::as_array),
        v => v.as_array(),
    };
    Ok(list.ok_or("sbx ls gave no list")?.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_may_be_no_sandboxes() {
        for none in ["[]", "null", r#"{"sandboxes":[]}"#] {
            assert_eq!(list_in(none), Ok(vec![]));
        }
        assert!(list_in("No sandboxes").is_err());
    }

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
    fn the_list_may_be_in_an_object() {
        let list = r#"[{"name":"one-two","status":"running"},{"name":"one","status":"stopped"}]"#;
        for all in [list, &format!("{{\"sandboxes\":{list}}}")] {
            assert_eq!(list_in(all).unwrap()[1]["status"], "stopped");
        }
        assert!(list_in("No sandboxes").is_err());
        assert!(list_in("{}").is_err());
    }

    #[test]
    fn the_sandbox_that_fits_a_repository() {
        let all = std::env::temp_dir().join(format!("fits-{}", Uuid::new_v4()));
        let (repo, other) = (all.join("repo"), all.join("other"));
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(other.join(".git")).unwrap();
        let sandbox = |name: &str, here: &Path, there: &str| serde_json::json!({"name":name,"mounts":[format!("{}:{there}", here.display())]});
        let clone = |name: &str, of: &Path| sandbox(name, of, "/run/sandbox/source:ro");
        let works = sandbox("works", &repo, "/c/repo");
        let reads = sandbox("reads", &repo, "/c/repo:ro");
        let odd = clone("-u", &repo);
        let extra = all.join("gone").display().to_string();
        let unsafe_one = serde_json::json!({"name":"u","mounts":[format!("{}:/run/sandbox/source:ro", repo.display()), format!("{extra}:/data")]});
        let with_file = |has_file| Fits::Nothing {
            top: repo.clone(),
            name: "free".into(),
            has_file,
        };
        let none = || with_file(false);
        for (there, fit) in [
            (vec![], none()),
            (vec![clone("o", &other), reads, odd], none()),
            (
                vec![works.clone(), unsafe_one.clone()],
                Fits::Unsafe("u".into()),
            ),
            (vec![unsafe_one, clone("a", &repo)], Fits::One("a".into())),
            (vec![works.clone()], Fits::NoClone("works".into())),
            (
                vec![works.clone(), clone("a", &repo)],
                Fits::One("a".into()),
            ),
            (
                vec![clone("a", &repo), works, clone("b", &repo)],
                Fits::Several(vec!["a".into(), "b".into()]),
            ),
        ] {
            assert_eq!(fits(&there, &repo, &mut |_| "free".into()), fit);
        }
        std::fs::write(repo.join("sbxenv.yaml"), "").unwrap();
        assert_eq!(fits(&[], &repo, &mut |_| "free".into()), with_file(true));
        let mut name = |_: &Path| String::new();
        assert_eq!(fits(&[], &all.join("gone"), &mut name), Fits::NoRepository);
        // What is to be made is for the whole repository, also from a folder in it or a worktree.
        let (sub, tree) = (repo.join("sub"), all.join("tree"));
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::create_dir_all(&tree).unwrap();
        let link = format!("gitdir: {}/.git/worktrees/tree\n", repo.display());
        std::fs::write(tree.join(".git"), link).unwrap();
        for folder in [sub, tree, repo.join("")] {
            assert_eq!(top_of(&folder).unwrap().as_os_str(), repo.as_os_str());
        }
        std::fs::remove_dir_all(all).unwrap();
    }

    #[test]
    fn only_a_clone_that_is_apart_from_the_checkout_counts() {
        let all = std::env::temp_dir().join(format!("mounts-{}", Uuid::new_v4()));
        let (repo, other) = (all.join("repo"), all.join("other"));
        std::fs::create_dir_all(repo.join("sub")).unwrap();
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let root = in_sandbox(&repo).unwrap();
        let is = |here: &Path, there: &str| format!("{}:{there}", here.display());
        let source = is(&repo, "/run/sandbox/source:ro");
        let found = |mounts: &[&String], folder: &Path| {
            let found = clone_in(&serde_json::json!(mounts), folder);
            assert!(
                found
                    .as_ref()
                    .is_none_or(|c| c.root == root && c.repo == repo)
            );
            found.is_some()
        };
        let sub = repo.join("sub");
        assert!(found(&[&source], &repo) && found(&[&source], &sub));
        let more = is(&other, "/data");
        let docs = is(&sub, "/docs:ro");
        assert!(found(&[&source, &more, &docs], &sub));
        // Another repository's, or a folder that is gone.
        assert!(!found(&[&source], &other) && !found(&[&source], &repo.join("gone")));
        for bad in [
            // Nothing but the person's folder.
            vec![is(&repo, &root)],
            // It can be written to.
            vec![is(&repo, "/run/sandbox/source")],
            vec![source.clone(), is(&repo, "/mine")],
            vec![source.clone(), is(&sub, "/mine")],
            vec![source.clone(), is(&all, "/mine")],
            // Something lies over the clone.
            vec![source.clone(), is(&other, &root)],
            vec![source.clone(), is(&other, &format!("{root}/sub:ro"))],
            vec![source.clone(), is(&other, "/")],
            // What isn't understood.
            vec![source.clone(), "x".into()],
            vec![source.clone(), is(&other, &format!("{root}:rw"))],
            vec![source.clone(), is(&all.join("gone"), "/data")],
            vec![source.clone(), source.clone()],
            vec![],
        ] {
            assert!(!found(&bad.iter().collect::<Vec<_>>(), &repo), "{bad:?}");
        }
        for bad in [Value::Null, "x".into(), serde_json::json!([source, 1])] {
            assert_eq!(clone_in(&bad, &repo), None, "{bad}");
        }
        std::fs::remove_dir_all(all).unwrap();
    }

    #[test]
    fn only_a_whole_answer_about_a_worktree_counts() {
        let take = |from: &str| about_worktree_in(from.as_bytes());
        assert_eq!(take("hub gone\n"), Ok(Some(AboutWorktree::Gone)));
        assert_eq!(take("hub kept\nmore"), Ok(Some(AboutWorktree::Kept)));
        assert_eq!(take("hub made top\n"), Ok(Some(AboutWorktree::Made(false))));
        assert_eq!(take("hub half\n"), Err(Why::Half));
        for no_answer in [
            "",
            "hub gone",
            "hub",
            "gone\n",
            "\nhub gone\n",
            "hub gone \n",
        ] {
            assert_eq!(take(no_answer), Ok(None), "{no_answer:?}");
        }
    }

    #[test]
    fn only_a_sign_in_with_the_subscription_counts() {
        let mode =
            |mode: &str| auth_mode_in(&format!("  State:  running\n  Auth mode:    {mode}\r\n"));
        assert_eq!(mode("oauth · anthropic"), Ok(()));
        for (other, why) in [
            ("not configured", Why::NotSignedIn),
            ("apikey · anthropic", Why::KeyStored),
            ("", Why::SignInUnknown),
            ("oauth", Why::SignInUnknown),
            ("oauth · openai", Why::SignInUnknown),
            ("oauth · anthropic, apikey · openai", Why::SignInUnknown),
            (
                "oauth · anthropic\n  Auth mode: oauth · anthropic",
                Why::SignInUnknown,
            ),
        ] {
            assert_eq!(mode(other), Err(why), "{other}");
        }
        assert_eq!(auth_mode_in("Secrets: x"), Err(Why::SignInUnknown));
    }

    #[test]
    fn what_claude_code_says_of_its_sign_in() {
        let take = |from: &str| sign_in_in(format!("hub sign-in {from}\n").as_bytes());
        for (said, how) in [
            ("firstParty - - plan -", SignIn::Own),
            ("firstParty claude.ai - plan -", SignIn::Own),
            (
                "firstParty CLAUDE_CODE_OAUTH_TOKEN - no-plan -",
                SignIn::Own,
            ),
            (
                "firstParty apiKeyHelper apiKeyHelper no-plan docker",
                SignIn::ByProxy,
            ),
        ] {
            assert_eq!(take(said), Ok(Some(how)), "{said}");
        }
        for (said, why) in [
            ("firstParty none - no-plan -", Why::NotSignedIn),
            (
                "firstParty none ANTHROPIC_API_KEY no-plan -",
                Why::KeyInside,
            ),
            (
                "firstParty claude.ai ANTHROPIC_API_KEY no-plan docker",
                Why::KeyInside,
            ),
            (
                "firstParty ANTHROPIC_AUTH_TOKEN - no-plan -",
                Why::KeyInside,
            ),
            (
                "firstParty apiKeyHelper apiKeyHelper no-plan other",
                Why::KeyInside,
            ),
            (
                "firstParty apiKeyHelper apiKeyHelper no-plan -",
                Why::KeyInside,
            ),
            // A sign-in without a plan is paid for in another way.
            ("firstParty - - no-plan -", Why::SignInUnknown),
            ("firstParty new - plan -", Why::SignInUnknown),
            ("bedrock - - no-plan -", Why::SignInUnknown),
            ("- - - plan -", Why::SignInUnknown),
        ] {
            assert_eq!(take(said), Err(why), "{said}");
        }
        for no_answer in [
            "",
            "hub sign-in",
            "hub sign-in firstParty - - plan -",
            "hi\n",
        ] {
            assert_eq!(sign_in_in(no_answer.as_bytes()), Ok(None), "{no_answer:?}");
        }
        assert_eq!(take("firstParty - - plan - more"), Ok(None));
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
            assert!(START.contains(k) && SIGN_IN.contains(k));
        }
        assert!(c.get_args().all(|a| a != "--bare" && a != "-e"));
    }
}
