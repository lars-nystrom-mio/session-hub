//! A git worktree of its own for each delivery, so that deliveries don't disturb each other or the person's checkout.
//!
//! They are where Claude Code's own are, in `.claude/worktrees` of the repository. Everything here can take
//! seconds, so it runs on a thread of its own.
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A fetch from a server that doesn't answer has to end some time.
const PATIENCE: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Worktree {
    /// The person's checkout.
    pub repo: PathBuf,
    pub path: PathBuf,
    /// Where in it the session works. The same place as the folder that was asked for.
    pub folder: PathBuf,
}

impl Worktree {
    /// The same place in the person's checkout.
    pub fn original(&self) -> PathBuf {
        let inside = self.folder.strip_prefix(&self.path);
        inside.map_or(self.repo.clone(), |i| self.repo.join(i))
    }

    /// A folder that isn't in the repository's files isn't in the worktree either.
    fn with_folder(mut self) -> Self {
        if !self.folder.is_dir() {
            self.folder = self.path.clone();
        }
        self
    }
}

/// A name for a session's worktree. Two orchestrators may use the same name for a session, so it has the id too.
/// Short, since a path on Windows can't be of any length.
pub fn name_for(name: &str, id: &str) -> String {
    let fits = |c: char| if c.is_alphanumeric() { c } else { '-' };
    let name: String = name.chars().take(20).map(fits).collect();
    format!("{name}-{}", &id[..8])
}

/// Make a worktree with the newest of the default branch. `None` when the folder isn't in a repository.
pub fn make(folder: &Path, name: &str) -> Result<Option<Worktree>, String> {
    if git(folder, &["rev-parse", "--is-inside-work-tree"]).as_deref() != Ok("true") {
        return Ok(None);
    }
    // The folder may be in a worktree itself, but the new one belongs to the repository.
    let common = git(
        folder,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    // Git writes C:/a. Put together again, it is written the way the system does.
    let common: PathBuf = Path::new(&common).components().collect();
    let repo = common
        .parent()
        .ok_or("The repository has no folder of its own.")?;
    let inside = git(folder, &["rev-parse", "--show-prefix"])?;
    let path = repo.join(".claude").join("worktrees").join(name);
    let made = Worktree {
        repo: repo.into(),
        folder: path.join(inside.trim_end_matches('/')),
        path,
    };
    let turn = turn_in(repo);
    let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
    let start = newest(repo)?;
    if made.path.is_dir() {
        // Left by a hub that ended before it could write this down.
        return Ok(Some(made.with_folder()));
    }
    keep_out_of_status(repo, &common)?;
    // Forget worktrees whose folders are gone, since this one may have had the same.
    git(repo, &["worktree", "prune"])?;
    let to = made.path.to_string_lossy();
    // No branch: its name is the session's business.
    git(repo, &["worktree", "add", "--detach", &to, &start])?;
    Ok(Some(made.with_folder()))
}

/// Remove a worktree when everything in it is in the default branch. True when it is gone.
pub fn remove_if_merged(w: &Worktree) -> Result<bool, String> {
    if !w.path.is_dir() {
        return Ok(true);
    }
    let turn = turn_in(&w.repo);
    let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
    if !git(&w.path, &["status", "--porcelain"])?.is_empty() {
        return Ok(false);
    }
    // A skill may have made another worktree inside this one, which git would delete along with it.
    let top = PathBuf::from(git(&w.path, &["rev-parse", "--show-toplevel"])?);
    let all = git(&w.repo, &["worktree", "list", "--porcelain"])?;
    let mut others = all.lines().filter_map(|l| l.strip_prefix("worktree "));
    if others.any(|o| Path::new(o) != top && Path::new(o).starts_with(&top)) {
        return Ok(false);
    }
    let main = newest(&w.repo)?;
    // Merging it would change nothing. This holds for a squash merge too, where the commits are others.
    let merged = git(&w.path, &["merge-tree", "--write-tree", &main, "HEAD"]);
    if merged.ok() != Some(git(&w.repo, &["rev-parse", &format!("{main}^{{tree}}")])?) {
        return Ok(false);
    }
    // Without --force, git refuses if something has changed since.
    git(&w.repo, &["worktree", "remove", &w.path.to_string_lossy()])?;
    Ok(true)
}

/// To hold while working in a repository. Two fetches of the same news at once make one of them fail.
fn turn_in(repo: &Path) -> Arc<Mutex<()>> {
    static ALL: Mutex<Option<HashMap<PathBuf, Arc<Mutex<()>>>>> = Mutex::new(None);
    let mut all = ALL.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_default();
    all.entry(repo.into()).or_default().clone()
}

/// Fetch, and give the commit that the default branch is at.
fn newest(repo: &Path) -> Result<String, String> {
    if git(repo, &["remote", "get-url", "origin"]).is_err() {
        return git(repo, &["rev-parse", "HEAD"]);
    }
    let fetch = || git(repo, &["fetch", "--quiet", "origin"]);
    fetch().or_else(|e| {
        // A session or the person may be fetching too, and then the news is here a moment later.
        let taken = e.contains("cannot lock ref");
        if taken { fetch() } else { Err(e) }
    })?;
    let named = git(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    );
    let names = named
        .into_iter()
        .chain(["origin/main".into(), "origin/master".into()]);
    let mut commits =
        names.filter_map(|n| git(repo, &["rev-parse", "--verify", "--quiet", &n]).ok());
    commits
        .next()
        .ok_or("The repository's default branch was not found.".into())
}

/// Otherwise the person's `git status` would list the worktrees.
fn keep_out_of_status(repo: &Path, common: &Path) -> Result<(), String> {
    if git(repo, &["check-ignore", "--quiet", ".claude/worktrees/x"]).is_ok() {
        return Ok(());
    }
    let file = common.join("info").join("exclude");
    let mut text = std::fs::read_to_string(&file).unwrap_or_default();
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str("/.claude/worktrees/\n");
    std::fs::create_dir_all(common.join("info"))
        .and_then(|()| std::fs::write(file, text))
        .map_err(|e| format!("The repository's exclude file could not be written: {e}"))
}

fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(folder).args(args);
    // Nobody is there to type a password.
    c.env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never");
    c.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    crate::launch::hide_console(&mut c);
    let mut child = c.spawn().map_err(|e| format!("git did not start: {e}"))?;
    let (out, err) = (child.stdout.take(), child.stderr.take());
    let out = std::thread::spawn(move || read(out));
    let err = std::thread::spawn(move || read(err));
    let end = Instant::now() + PATIENCE;
    let mut pause = Duration::from_millis(2);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < end => std::thread::sleep(pause),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("git {} took too long.", args[0]));
            }
        }
        pause = (pause * 2).min(Duration::from_millis(100));
    };
    let text = |t: std::thread::JoinHandle<String>| t.join().unwrap_or_default();
    if status.success() {
        return Ok(text(out).trim_end().into());
    }
    Err(format!("git {} failed: {}", args[0], text(err).trim()))
}

fn read(from: Option<impl Read>) -> String {
    let mut bytes = vec![];
    if let Some(mut f) = from {
        let _ = f.read_to_end(&mut bytes);
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server's repository with one commit, and the person's clone of it.
    struct Repos(PathBuf);

    impl Repos {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("träd test {}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(root.join("server")).unwrap();
            let r = Repos(root);
            let server = r.0.join("server");
            run(&server, &["init", "-q", "-b", "trunk"]);
            commit(&server, "a.txt", "one\n");
            std::fs::create_dir(server.join("sub")).unwrap();
            commit(&server, "sub/b.txt", "b\n");
            let (from, to) = (server.to_string_lossy(), r.clone_folder());
            run(&r.0, &["clone", "-q", &from, &to.to_string_lossy()]);
            r
        }
        fn clone_folder(&self) -> PathBuf {
            self.0.join("min klon")
        }
        fn server(&self) -> PathBuf {
            self.0.join("server")
        }
    }

    impl Drop for Repos {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run(folder: &Path, args: &[&str]) -> String {
        let who = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "core.autocrlf=false",
        ];
        git(folder, &[&who, args].concat()).unwrap()
    }

    fn commit(folder: &Path, file: &str, text: &str) {
        std::fs::write(folder.join(file), text).unwrap();
        run(folder, &["add", "-A"]);
        run(folder, &["commit", "-q", "-m", file]);
    }

    #[test]
    fn starts_from_the_newest_and_leaves_the_checkout_alone() {
        let r = Repos::new();
        let mine = r.clone_folder();
        std::fs::write(mine.join("a.txt"), "my unfinished change\n").unwrap();
        commit(&r.server(), "new.txt", "new\n");
        let w = make(&mine.join("sub"), "1412-gåvor").unwrap().unwrap();
        assert!(w.path.join("new.txt").is_file());
        assert_eq!(
            std::fs::read_to_string(w.path.join("a.txt"))
                .unwrap()
                .trim(),
            "one"
        );
        assert_eq!(w.folder, w.path.join("sub"));
        assert_eq!(
            run(&mine, &["status", "--porcelain"]),
            "M a.txt".to_string().replace("M a", " M a")
        );
        // One that is asked for from inside a worktree is beside it, not in it. A second time gives the same.
        let beside = make(&w.path, "other").unwrap().unwrap();
        assert_eq!(beside.path.parent(), w.path.parent());
        assert_eq!(make(&mine.join("sub"), "1412-gåvor").unwrap(), Some(w));
    }

    #[test]
    fn a_folder_without_a_repository_gets_none() {
        let r = Repos::new();
        assert_eq!(make(&r.0, "x"), Ok(None));
    }

    #[test]
    fn is_removed_only_when_all_of_it_is_merged() {
        let r = Repos::new();
        let w = make(&r.clone_folder(), "work").unwrap().unwrap();
        std::fs::write(w.path.join("untracked.txt"), "x").unwrap();
        assert_eq!(remove_if_merged(&w), Ok(false));
        std::fs::remove_file(w.path.join("untracked.txt")).unwrap();

        run(&w.path, &["switch", "-q", "-c", "feature"]);
        commit(&w.path, "a.txt", "one\ntwo\n");
        commit(&w.path, "c.txt", "c\n");
        assert_eq!(remove_if_merged(&w), Ok(false));
        // Pushed isn't merged.
        run(&w.path, &["push", "-q", "origin", "feature"]);
        assert_eq!(remove_if_merged(&w), Ok(false));
        // The server squashes the two commits into one, and has moved on besides.
        run(&r.server(), &["merge", "-q", "--squash", "feature"]);
        run(&r.server(), &["commit", "-q", "-m", "squashed"]);
        run(&r.server(), &["branch", "-q", "-D", "feature"]);
        commit(&r.server(), "later.txt", "later\n");
        assert_eq!(remove_if_merged(&w), Ok(true));
        assert!(!w.path.exists());
        // The session may be woken again.
        assert_eq!(make(&r.clone_folder(), "work").unwrap(), Some(w));
    }

    #[test]
    fn several_can_be_made_at_once() {
        let r = Repos::new();
        let mine = r.clone_folder();
        for round in 0..5 {
            commit(&r.server(), "new.txt", &format!("{round}\n"));
            let made: Vec<_> = (0..6)
                .map(|n| {
                    let mine = mine.clone();
                    std::thread::spawn(move || make(&mine, &format!("w{round}-{n}")))
                })
                .collect();
            for m in made {
                let w = m.join().unwrap().unwrap().unwrap();
                let text = std::fs::read_to_string(w.path.join("new.txt")).unwrap();
                assert_eq!(text.trim(), round.to_string());
            }
        }
    }

    #[test]
    fn one_with_another_inside_stays() {
        let r = Repos::new();
        let w = make(&r.clone_folder(), "outer").unwrap().unwrap();
        run(
            &w.path,
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "x",
                ".claude/worktrees/issue-1",
            ],
        );
        assert_eq!(remove_if_merged(&w), Ok(false));
        run(
            &w.path,
            &["worktree", "remove", ".claude/worktrees/issue-1"],
        );
        assert_eq!(remove_if_merged(&w), Ok(true));
    }

    #[test]
    fn a_repository_without_a_server_works_too() {
        let r = Repos::new();
        let w = make(&r.server(), "local").unwrap().unwrap();
        assert!(w.path.join("a.txt").is_file());
    }
}
