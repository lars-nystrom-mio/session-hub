//! A git worktree of its own for each delivery, so that deliveries don't disturb each other or the person's checkout.
//!
//! They are where Claude Code's own are, in `.claude/worktrees` of the repository. Everything here can take
//! seconds, so it runs on a thread of its own.
use crate::command::output_of;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A fetch from a server that doesn't answer has to end some time.
const PATIENCE: Duration = Duration::from_secs(120);

/// How long to wait before each new try when git is refused the folder.
const REFUSED: [Duration; 3] = [
    Duration::from_millis(100),
    Duration::from_millis(400),
    Duration::from_millis(1500),
];

/// How the error for half a worktree ends.
const FOR_THE_PERSON: &str = "so the session can't work there. Git may still be at work on it, or was cut off while it \
                              made or removed it. Try again in ten minutes. If that doesn't help, copy what you want to \
                              keep from the folder and then delete it. The next message makes a new one. Commits are \
                              kept, but changes that weren't committed are only in the folder.";

/// What an orchestrator hears instead, after "its" and without the full stop. It could delete work that the person
/// hasn't seen.
pub const FOR_ITS_ORCHESTRATOR: &str = "worktree is only half there. Leave the folder alone, since there may be work in \
                                        it that isn't committed. The person has been told what to do";

/// Whether this is the error for half a worktree.
pub fn is_half(error: &str) -> bool {
    error.ends_with(FOR_THE_PERSON)
}

/// A file in git's folder for a worktree from when its removal begins. Git deletes the files first and that folder last,
/// and goes on alone if the hub ends.
const REMOVING: &str = "session-hub-removes";

/// Git may still be at a removal for this long.
const REMOVAL: Duration = Duration::from_secs(600);

/// What isn't committed. Said in so many words, since the person's settings may leave new files out.
const STATUS: [&str; 3] = ["status", "--porcelain", "--untracked-files=normal"];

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

    /// Where git keeps what belongs to it, if git has finished making it.
    fn git_dir(&self) -> Option<PathBuf> {
        let link = std::fs::read_to_string(self.path.join(".git")).ok()?;
        let dir = self.path.join(link.strip_prefix("gitdir:")?.trim());
        // Only a worktree's has `commondir`. Git writes `index` when all files are there, so files that are missing
        // although it exists were deleted by someone.
        let all = ["HEAD", "commondir", "index"];
        all.iter().all(|f| dir.join(f).is_file()).then_some(dir)
    }

    /// The hub ended before git had begun a removal, or git took too long to begin. Nothing was deleted then.
    fn drop_old_mark(&self) {
        let Some(mark) = self.git_dir().map(|d| d.join(REMOVING)) else {
            return;
        };
        let since = mark.metadata().and_then(|m| m.modified());
        let is_old = since.is_ok_and(|t| t.elapsed().is_ok_and(|e| e >= REMOVAL));
        if is_old && git(&self.path, &STATUS).is_ok_and(|s| s.is_empty()) {
            let _ = std::fs::remove_file(mark);
        }
    }

    /// An error when the folder isn't a whole worktree. Git finds the person's checkout from a folder that has lost its
    /// `.git`, so nothing may work there. Quick, since it only looks at a few files.
    pub fn is_whole(&self) -> Result<(), String> {
        let whole = self.git_dir().is_some_and(|d| !d.join(REMOVING).exists());
        whole.then_some(()).ok_or_else(|| {
            format!(
                "The folder {} is only half a worktree, {FOR_THE_PERSON}",
                self.path.display()
            )
        })
    }
}

/// A name for a session's worktree. Two orchestrators may use the same name for a session, so it has the id too.
/// Short, since a path on Windows can't be of any length.
pub fn name_for(name: &str, id: &str) -> String {
    let fits = |c: char| if c.is_alphanumeric() { c } else { '-' };
    let name: String = name.chars().take(20).map(fits).collect();
    format!("{name}-{}", &id[..8])
}

/// Make a worktree with the newest of the default branch. `None` when the folder isn't in a repository's checkout.
pub fn make(folder: &Path, name: &str) -> Result<Option<Worktree>, String> {
    match git(folder, &["rev-parse", "--is-inside-work-tree"]) {
        Ok(inside) if inside == "true" => {}
        // A bare repository, or the inside of `.git`.
        Ok(_) => return Ok(None),
        Err(_) if has_no_repository(folder) => return Ok(None),
        Err(e) => return Err(e),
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
    let is_empty = |f: &Path| f.read_dir().is_ok_and(|mut all| all.next().is_none());
    if made.path.is_dir() && !is_empty(&made.path) {
        // Left by a hub that ended before it could write this down, or by git. There may be work in it.
        made.drop_old_mark();
        made.is_whole()?;
        return Ok(Some(made.with_folder()));
    }
    let start = newest(repo).or_else(|e| match set_lost_aside(repo, &common) {
        Ok(true) => newest(repo),
        _ => Err(e),
    })?;
    keep_out_of_status(repo, &common)?;
    let to = made.path.to_string_lossy();
    // No branch: its name is the session's business.
    // Git still knows one whose folder is gone. Forced, it forgets this one and no others.
    let mut add = vec!["worktree", "add", "-f", "--detach", &to, &start];
    // Git keeps one locked while it makes it, and refuses to make it again. Without `index` it never finished, so nobody
    // has worked there. Forced twice, git forgets it. It still never writes in a folder that has something in it.
    // Git may call it something else, and there may be an old one from when the repository was in another place.
    let mut before = known(&common)?;
    before.retain(|(_, folder)| folder.file_name().is_some_and(|f| f == name));
    // Cut off at the very end it has `index`, and the commits of one that was worked in are kept below.
    let is_cut_off =
        |b: &Path| b.join("locked").exists() && !b.join("index").exists() || has_gits_lock(b);
    if before.iter().any(|(b, _)| is_cut_off(b)) {
        add.push("-f");
    }
    for (b, _) in &before {
        keep_commits(repo, b)?;
    }
    git(repo, &add)?;
    Ok(Some(made.with_folder()))
}

/// Git leaves its own lock when it was cut off from making a worktree, and its child finished. Others are someone's.
fn has_gits_lock(git_dir: &Path) -> bool {
    text_in(&git_dir.join("locked")).is_ok_and(|why| why.trim() == "initializing")
}

/// Whether the folder is there, and neither it nor one above it has a `.git`. Git ends with the same code whatever
/// went wrong, and says "not a git repository" of a damaged one too. False when it can't be known.
fn has_no_repository(folder: &Path) -> bool {
    // Git goes by where a link leads too. This fails for a folder that isn't there.
    let Ok(folder) = folder.canonicalize() else {
        return false;
    };
    let mut all = folder.ancestors();
    all.all(|f| matches!(f.join(".git").try_exists(), Ok(false)))
}

/// The worktrees that git knows: its own folder for each, and where the worktree is.
fn known(common: &Path) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let unread = |e| format!("Git's list of worktrees could not be read: {e}");
    let all = match common.join("worktrees").read_dir() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(vec![]),
        all => all.map_err(unread)?,
    };
    let mut known = vec![];
    for one in all {
        let one = one.map_err(unread)?.path();
        // It has the path of the worktree's `.git`.
        let link = text_in(&one.join("gitdir")).map_err(unread)?;
        if let Some(folder) = Path::new(link.trim()).parent() {
            // It may be written from there.
            let folder = one.join(folder);
            known.push((one, folder));
        }
    }
    Ok(known)
}

/// Take away worktrees whose last commit is lost, such as after a power cut, since no fetch succeeds while git knows one
/// of them. Only those whose folders are gone. What git keeps of one is moved and not deleted, since the person may have
/// moved the folder. True when there were any.
fn set_lost_aside(repo: &Path, common: &Path) -> Result<bool, String> {
    let mut any = false;
    for (kept, folder) in known(common)? {
        // On a drive that isn't there now, the folder above is gone too.
        let is_seen = folder.starts_with(repo) || folder.parent().is_some_and(Path::is_dir);
        let is_gone = is_seen && matches!(folder.join(".git").try_exists(), Ok(false));
        let head = text_in(&kept.join("HEAD")).unwrap_or_default();
        let head = head.trim();
        // One on a branch is fetched by the branch, and with reftable this isn't the commit.
        if !is_gone || !is_id(head) || kept.join("locked").exists() {
            continue;
        }
        // Git can read others, so it is this one.
        if is_there(repo, head) || !is_there(repo, "HEAD") {
            continue;
        }
        keep_commits(repo, &kept)?;
        let aside = common.join("session-hub-lost");
        let id = kept.file_name().unwrap_or_default().to_string_lossy();
        std::fs::create_dir_all(&aside)
            .and_then(|()| std::fs::rename(&kept, aside.join(format!("{id}-{}", &head[..12]))))
            .map_err(|e| format!("A worktree that is gone could not be set aside: {e}"))?;
        any = true;
    }
    Ok(any)
}

/// Whether git has this commit and can read it.
fn is_there(repo: &Path, commit: &str) -> bool {
    git(repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")]).is_ok()
}

fn is_id(text: &str) -> bool {
    text.len() >= 40 && text.chars().all(|c| c.is_ascii_hexdigit())
}

/// Empty when there is no such file.
fn text_in(file: &Path) -> std::io::Result<String> {
    match std::fs::read(file) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        bytes => bytes.map(|b| String::from_utf8_lossy(&b).into_owned()),
    }
}

/// Git is about to forget a worktree, which `kept` is its own folder for. Give commits that were made there a ref, if no
/// branch has them, or git deletes them in time.
fn keep_commits(repo: &Path, kept: &Path) -> Result<(), String> {
    let been = if kept.join("reftable").exists() {
        let id = kept.file_name().unwrap_or_default().to_string_lossy();
        let head = format!("worktrees/{id}/HEAD");
        git(repo, &["reflog", "show", "--format=%H", &head])?
    } else {
        // Read here, since git lists nothing when the last commit is lost. Each line of the log begins with where it
        // was before and after.
        let read = |file| {
            let text = text_in(&kept.join(file));
            text.map_err(|e| format!("The last worktree's history could not be read: {e}"))
        };
        let (head, log) = (read("HEAD")?, read("logs/HEAD")?);
        let log = log.lines().filter_map(|l| l.split(' ').nth(1));
        log.chain([head.trim()]).collect::<Vec<_>>().join("\n")
    };
    let ids: HashSet<&str> = been.lines().filter(|l| is_id(l)).collect();
    let ids: Vec<&str> = ids.into_iter().collect();
    // A command on Windows can't be of any length.
    for some in ids.chunks(500) {
        let list = ["rev-list", "--ignore-missing", "--parents"];
        let others = ["--not", "--branches", "--remotes", "--tags"];
        let list = |ids: &[&str]| git(repo, &[&list[..], ids, &others[..]].concat());
        // Git ends at one that is damaged, and only passes over those that are missing.
        let lost = list(some).or_else(|_| {
            let some = some.iter().copied().filter(|id| is_there(repo, id));
            list(&some.collect::<Vec<_>>())
        })?;
        let parents = lost.lines().flat_map(|l| l.split(' ').skip(1));
        let parents: HashSet<&str> = parents.collect();
        let all = lost.lines().filter_map(|l| l.split(' ').next());
        // The others come along with these.
        for last in all.filter(|c| !parents.contains(c)) {
            git(
                repo,
                &["update-ref", &format!("refs/session-hub/{last}"), last],
            )?;
        }
    }
    Ok(())
}

/// Remove a worktree when everything in it is in the default branch. True when it is gone.
pub fn remove_if_merged(w: &Worktree) -> Result<bool, String> {
    if !w.path.is_dir() {
        return Ok(true);
    }
    let turn = turn_in(&w.repo);
    let _turn = turn.lock().unwrap_or_else(|e| e.into_inner());
    // An empty folder is what git leaves when a program works there, such as sbx's service. This removes no other.
    if std::fs::remove_dir(&w.path).is_ok() {
        return Ok(true);
    }
    w.drop_old_mark();
    w.is_whole()?;
    if !git(&w.path, &STATUS)?.is_empty() {
        return Ok(false);
    }
    // A skill may have made another worktree inside this one, which git would delete along with it.
    let top = PathBuf::from(git(&w.path, &["rev-parse", "--show-toplevel"])?);
    let all = git(&w.repo, &["worktree", "list", "--porcelain"])?;
    let others = all.lines().filter_map(|l| l.strip_prefix("worktree "));
    // Git still knows one whose folder is gone, but then there is nothing to delete.
    let mut inside = others
        .map(Path::new)
        .filter(|o| *o != top && o.starts_with(&top));
    if inside.any(|o| !matches!(o.try_exists(), Ok(false))) {
        return Ok(false);
    }
    let main = newest(&w.repo)?;
    // Merging it would change nothing. This holds for a squash merge too, where the commits are others.
    let merged = git(&w.path, &["merge-tree", "--write-tree", &main, "HEAD"]);
    if merged.ok() != Some(git(&w.repo, &["rev-parse", &format!("{main}^{{tree}}")])?) {
        return Ok(false);
    }
    let Some(git_dir) = w.git_dir() else {
        return Ok(false);
    };
    let path = w.path.to_string_lossy();
    if has_gits_lock(&git_dir) {
        git(&w.repo, &["worktree", "unlock", &path])?;
    }
    // The fetch may have taken a while, and a file that is missing below was deleted by git.
    if !git(&w.path, &STATUS)?.is_empty() {
        return Ok(false);
    }
    let mark = git_dir.join(REMOVING);
    std::fs::write(&mark, "").map_err(|e| format!("The worktree could not be marked: {e}"))?;
    // Without --force, git refuses if something has changed since.
    let removed = git(&w.repo, &["worktree", "remove", &path]);
    let all_there = |s: String| !s.lines().any(|l| l.starts_with(" D"));
    // One that took too long may still be at it.
    if removed
        .as_ref()
        .is_err_and(|e| e.starts_with("git worktree failed"))
        && w.git_dir().is_some()
        && git(&w.path, &STATUS).is_ok_and(all_there)
    {
        // Git refused.
        let _ = std::fs::remove_file(mark);
    }
    removed.map(|_| true)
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
    if let Err(e) = git(repo, &["remote", "get-url", "origin"]) {
        // Git fails for a repository without a server too, so its settings say which it is. Without --local, git lists
        // the person's own settings and is content when it can't read the repository.
        let only_its_own = ["config", "--local", "--includes", "--list", "--name-only"];
        let settings = git(repo, &only_its_own)?;
        if settings.lines().any(|s| s == "remote.origin.url") {
            return Err(e);
        }
        return git(repo, &["rev-parse", "HEAD"]);
    }
    // Otherwise git may tidy up afterwards, and forget the person's worktrees whose folders are gone.
    let fetch = ["fetch", "--quiet", "--no-auto-maintenance", "origin"];
    let fetch = || git(repo, &fetch);
    fetch().or_else(|e| {
        // A session or the person may be fetching too, and then the news is here a moment later.
        let taken = e.contains("cannot lock ref");
        if taken { fetch() } else { Err(e) }
    })?;
    // Many clones have no origin/HEAD. Git leaves out what isn't there, so an error is a real one.
    let names = ["HEAD", "main", "master"].map(|n| format!("refs/remotes/origin/{n}"));
    let [head, main, master] = names.each_ref().map(String::as_str);
    let format = "--format=%(refname) %(objectname)";
    let there = git(repo, &["for-each-ref", format, head, main, master])?;
    let all: Vec<_> = there.lines().filter_map(|l| l.split_once(' ')).collect();
    let commit = |name: &String| all.iter().find(|(n, _)| n == name).map(|(_, c)| *c);
    let first = names.iter().find_map(commit);
    first
        .map(Into::into)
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
    let mut answer = git_once(folder, args);
    for pause in REFUSED {
        // On Windows, another program can have the folder open in a way that keeps git out for a moment. Git hasn't
        // begun then, so nothing is done twice. In another language than English this is an error at once.
        let refused =
            |e: &String| e.contains("cannot change to") && e.contains("Permission denied");
        if !answer.as_ref().is_err_and(refused) {
            break;
        }
        std::thread::sleep(pause);
        answer = git_once(folder, args);
    }
    answer
}

fn git_once(folder: &Path, args: &[&str]) -> Result<String, String> {
    let mut c = Command::new("git");
    c.arg("-C").arg(folder).args(args);
    // Nobody is there to type a password.
    c.env("GIT_TERMINAL_PROMPT", "0")
        .env("GCM_INTERACTIVE", "never");
    output_of(c, &format!("git {}", args[0]), PATIENCE)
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
            // Also for what the hub runs, so that the PC's own setting doesn't change files.
            let same_ends = ["clone", "-q", "-c", "core.autocrlf=false"];
            run(
                &r.0,
                &[&same_ends[..], &[&from, &to.to_string_lossy()]].concat(),
            );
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
    fn a_repository_that_git_cannot_read_is_an_error() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let config = mine.join(".git").join("config");
        let good = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{good}\n[bad")).unwrap();
        for folder in [&mine, &mine.join("sub")] {
            assert!(make(folder, "x").is_err(), "{folder:?}");
        }
        // For this one, git says the same as for a folder without a repository.
        std::fs::write(&config, good).unwrap();
        let head = mine.join(".git").join("HEAD");
        std::fs::rename(&head, r.0.join("HEAD")).unwrap();
        assert!(make(&mine, "x").is_err());
        std::fs::rename(r.0.join("HEAD"), &head).unwrap();
        assert!(make(&mine, "x").unwrap().is_some());
    }

    #[test]
    fn a_folder_that_is_not_there_is_an_error() {
        let r = Repos::new();
        // It may be on a drive that comes back, so nobody knows that it isn't in a repository.
        assert!(make(&r.0.join("gone"), "x").is_err());
    }

    /// Git is refused a folder while another program has it open like this.
    #[cfg(windows)]
    fn hold(folder: &Path) -> std::fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        const LIST: u32 = 1;
        const A_FOLDER: u32 = 0x0200_0000;
        let mut how = std::fs::OpenOptions::new();
        how.access_mode(LIST).share_mode(0).custom_flags(A_FOLDER);
        how.open(folder).unwrap()
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_that_git_is_refused_is_an_error() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let held = hold(&mine);
        let e = make(&mine, "x").unwrap_err();
        assert!(e.contains("Permission denied"), "{e}");
        // Let go of after a moment, it isn't noticed.
        let soon = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(300));
            drop(held);
        });
        assert!(make(&mine, "x").unwrap().is_some());
        soon.join().unwrap();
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
        // Git couldn't remove the folder itself.
        std::fs::create_dir(&w.path).unwrap();
        assert_eq!(remove_if_merged(&w), Ok(true));
        assert!(!w.path.exists());
        // The session may be woken again.
        assert_eq!(make(&r.clone_folder(), "work").unwrap(), Some(w));
    }

    #[test]
    fn a_server_that_git_cannot_name_is_an_error() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        // It is in the person's checkout, but not on the server.
        commit(&w.path, "a.txt", "one\ntwo\n");
        let work = run(&w.path, &["rev-parse", "HEAD"]);
        run(&mine, &["merge", "-q", &work]);
        let config = mine.join(".git").join("config");
        let good = std::fs::read_to_string(&config).unwrap();
        std::fs::write(&config, format!("{good}\n[remote \"origin\"]\n\turl\n")).unwrap();
        assert!(make(&mine, "x").is_err());
        assert!(remove_if_merged(&w).is_err());
        assert!(w.path.join("a.txt").is_file());
        std::fs::write(&config, good).unwrap();
        let x = make(&mine, "x").unwrap().unwrap();
        assert_ne!(run(&x.path, &["rev-parse", "HEAD"]), work);
        assert_eq!(remove_if_merged(&w), Ok(false));
    }

    #[test]
    fn a_repository_that_git_cannot_read_is_not_one_without_a_server() {
        let r = Repos::new();
        let mine = r.clone_folder();
        std::fs::remove_file(mine.join(".git").join("HEAD")).unwrap();
        // It ends there, and doesn't go on to ask for HEAD, which may be back by then.
        let e = newest(&mine).unwrap_err();
        assert!(e.starts_with("git config"), "{e}");
    }

    #[test]
    fn a_clone_that_does_not_know_the_default_branch_uses_main() {
        let r = Repos::new();
        let mine = r.clone_folder();
        run(&r.server(), &["branch", "-m", "trunk", "main"]);
        commit(&r.server(), "new.txt", "new\n");
        run(&mine, &["fetch", "-q", "origin"]);
        // First origin/HEAD names a branch that is gone, and then there is none.
        run(&mine, &["update-ref", "-d", "refs/remotes/origin/trunk"]);
        let w = make(&mine, "a").unwrap().unwrap();
        assert!(w.path.join("new.txt").is_file());
        run(&mine, &["remote", "set-head", "origin", "-d"]);
        let w = make(&mine, "b").unwrap().unwrap();
        assert!(w.path.join("new.txt").is_file());
    }

    #[test]
    fn new_files_keep_it_also_when_status_leaves_them_out() {
        let r = Repos::new();
        let mine = r.clone_folder();
        run(&mine, &["config", "status.showUntrackedFiles", "no"]);
        let w = make(&mine, "work").unwrap().unwrap();
        std::fs::write(w.path.join("new.txt"), "x").unwrap();
        assert_eq!(remove_if_merged(&w), Ok(false));
        assert!(w.path.join("new.txt").is_file());
    }

    /// Where git keeps what belongs to a worktree.
    fn kept_by_git(w: &Worktree) -> PathBuf {
        run(&w.path, &["rev-parse", "--absolute-git-dir"]).into()
    }

    #[test]
    fn one_that_is_half_made_is_an_error_and_stays() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        // What git leaves when it is ended while it writes the files.
        let git_dir = kept_by_git(&w);
        std::fs::rename(git_dir.join("index"), git_dir.join("index.lock")).unwrap();
        std::fs::write(git_dir.join("locked"), "initializing").unwrap();
        std::fs::remove_file(w.path.join("a.txt")).unwrap();
        let e = make(&mine, "work").unwrap_err();
        assert!(e.contains(&*w.path.to_string_lossy()), "{e}");
        assert!(remove_if_merged(&w).is_err());
        assert!(w.path.join("sub").join("b.txt").is_file());
        // Git still has it written down as locked when the folder is gone.
        std::fs::remove_dir_all(&w.path).unwrap();
        assert_eq!(make(&mine, "work").unwrap(), Some(w.clone()));
        assert!(w.path.join("a.txt").is_file());
    }

    #[test]
    fn what_git_keeps_of_a_locked_one_is_not_forgotten() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        commit(&w.path, "new.txt", "new\n");
        let work = run(&w.path, &["rev-parse", "HEAD"]);
        run(&mine, &["worktree", "lock", &w.path.to_string_lossy()]);
        std::fs::remove_dir_all(&w.path).unwrap();
        assert!(make(&mine, "work").is_err());
        let list = run(&mine, &["worktree", "list", "--porcelain"]);
        assert!(list.contains(&work), "{list}");
    }

    #[test]
    fn one_with_gits_own_lock_is_made_again_and_its_commits_are_kept() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        std::fs::write(kept_by_git(&w).join("locked"), "initializing").unwrap();
        let works = leave_work(&w.path);
        assert_eq!(make(&mine, "work").unwrap(), Some(w.clone()));
        assert!(w.path.join("a.txt").is_file());
        assert!(works.iter().all(|c| is_kept(&mine, c)));
    }

    /// The folder goes away while there are commits that no branch has, one of them only in its history.
    fn leave_work(path: &Path) -> [String; 2] {
        let commits = ["one", "two"].map(|text| {
            commit(path, "work.txt", &format!("{text} {path:?}"));
            let made = run(path, &["rev-parse", "HEAD"]);
            run(path, &["reset", "-q", "--hard", "HEAD~"]);
            made
        });
        run(path, &["reset", "-q", "--hard", &commits[1]]);
        std::fs::remove_dir_all(path).unwrap();
        commits
    }

    /// Whether anything leads to it, also the history of a worktree that git still knows.
    fn is_kept(mine: &Path, commit: &str) -> bool {
        let lost = ["fsck", "--unreachable"];
        !run(mine, &lost).contains(commit)
    }

    #[test]
    fn commits_on_no_branch_are_kept_when_a_new_one_is_made() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        let other = make(&mine, "other").unwrap().unwrap();
        let own = r.0.join("the person's own");
        run(
            &mine,
            &["worktree", "add", "-q", "--detach", &own.to_string_lossy()],
        );
        let works = [&w.path, &other.path, &own].map(|p| leave_work(p));
        for n in ["1", "2"] {
            commit(&mine, "pack.txt", n);
            run(&mine, &["repack", "-q", "-d"]);
        }
        // Git tidies up by itself after a fetch, when there is enough to tidy.
        for (name, value) in [
            ("gc.autoPackLimit", "1"),
            ("gc.autoDetach", "false"),
            ("gc.worktreePruneExpire", "now"),
        ] {
            run(&mine, &["config", name, value]);
        }
        commit(&r.server(), "new.txt", "new\n");
        assert_eq!(make(&mine, "work").unwrap(), Some(w.clone()));
        for lost in works.iter().flatten() {
            assert!(is_kept(&mine, lost), "{lost}");
        }
        // It begins from the newest all the same.
        assert!(w.path.join("new.txt").is_file() && !w.path.join("work.txt").exists());
        let list = run(&mine, &["worktree", "list"]);
        assert_eq!(list.lines().count(), 4, "{list}");
    }

    #[test]
    fn commits_are_kept_whatever_git_calls_it_and_however_it_keeps_refs() {
        let r = Repos::new();
        let (from, to) = (r.server(), r.0.join("another"));
        let (from, to_text) = (from.to_string_lossy(), to.to_string_lossy());
        let clone = ["clone", "-q", "--ref-format=reftable", &from, &to_text];
        run(&r.0, &clone);
        for mine in [r.clone_folder(), to] {
            // Git calls the next one work1.
            let taken = r.0.join("taken").join("work");
            run(
                &mine,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "--detach",
                    "-f",
                    &taken.to_string_lossy(),
                ],
            );
            let w = make(&mine, "work").unwrap().unwrap();
            assert!(kept_by_git(&w).ends_with("work1"));
            let works = leave_work(&w.path);
            make(&mine, "work").unwrap();
            for lost in works {
                assert!(is_kept(&mine, &lost), "{lost} in {mine:?}");
            }
            std::fs::remove_dir_all(&taken).unwrap();
        }
    }

    #[test]
    fn a_damaged_commit_in_one_that_is_gone_does_not_stop_others() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        let first = run(&w.path, &["rev-parse", "HEAD"]);
        commit(&w.path, "work.txt", "one\n");
        let last = run(&w.path, &["rev-parse", "HEAD"]);
        let objects = mine.join(".git").join("objects");
        let object = objects.join(&last[..2]).join(&last[2..]);
        let length = object.metadata().unwrap().len() as usize;
        std::fs::remove_file(&object).unwrap();
        std::fs::write(&object, vec![0; length]).unwrap();
        commit(&r.server(), "new.txt", "new\n");
        // The folder above goes too.
        std::fs::remove_dir_all(mine.join(".claude")).unwrap();
        let next = make(&mine, "next").unwrap().unwrap();
        assert!(next.path.join("new.txt").is_file());
        // What git kept of it can be put back.
        let aside = mine.join(".git").join("session-hub-lost");
        let aside = aside.join(format!("work-{}", &last[..12]));
        assert!(aside.join("index").is_file());
        let log = std::fs::read_to_string(aside.join("logs").join("HEAD")).unwrap();
        assert!(log.contains(&first));
    }

    #[test]
    fn a_lost_commit_in_one_that_is_gone_does_not_stop_others() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        let own = r.0.join("own");
        let add = ["worktree", "add", "-q", "--detach"];
        run(&mine, &[&add[..], &[&own.to_string_lossy()]].concat());
        let lose_last = |path: &Path| {
            commit(path, "work.txt", &format!("one {path:?}"));
            let first = run(path, &["rev-parse", "HEAD"]);
            commit(path, "work.txt", &format!("two {path:?}"));
            let last = run(path, &["rev-parse", "HEAD"]);
            let objects = mine.join(".git").join("objects");
            let object = objects.join(&last[..2]).join(&last[2..]);
            std::fs::remove_file(object).unwrap();
            first
        };
        let firsts = [&w.path, &own].map(|p| lose_last(p));
        commit(&r.server(), "new.txt", "new\n");
        // While the folder is there, it isn't the hub's to give up.
        assert!(make(&mine, "next").is_err());
        assert!(own.join("work.txt").is_file());
        std::fs::remove_dir_all(&own).unwrap();
        std::fs::remove_dir_all(&w.path).unwrap();
        let next = make(&mine, "next").unwrap().unwrap();
        assert!(next.path.join("new.txt").is_file());
        for first in firsts {
            assert!(is_kept(&mine, &first), "{first}");
        }
        assert_eq!(make(&mine, "work").unwrap(), Some(w));
    }

    #[test]
    fn nothing_is_kept_of_one_without_commits_of_its_own() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        run(&w.path, &["switch", "-q", "-c", "feature"]);
        commit(&w.path, "a.txt", "two\n");
        std::fs::remove_dir_all(&w.path).unwrap();
        make(&mine, "work").unwrap();
        assert_eq!(run(&mine, &["for-each-ref", "refs/session-hub"]), "");
    }

    #[test]
    fn one_without_its_link_to_git_is_an_error_and_stays() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        commit(&w.path, "work.txt", "committed\n");
        let work = run(&w.path, &["rev-parse", "HEAD"]);
        std::fs::remove_file(w.path.join(".git")).unwrap();
        std::fs::write(w.path.join("new.txt"), "work").unwrap();
        // Git finds the person's checkout from there.
        let top = run(&w.path, &["rev-parse", "--show-toplevel"]);
        assert!(top.ends_with("min klon"), "{top}");
        assert!(make(&mine, "work").is_err());
        assert!(remove_if_merged(&w).is_err());
        assert!(w.path.join("new.txt").is_file());
        // The person is told that commits are kept when they delete the folder.
        std::fs::remove_dir_all(&w.path).unwrap();
        make(&mine, "work").unwrap();
        assert!(is_kept(&mine, &work));
    }

    #[cfg(windows)]
    #[test]
    fn one_that_git_could_only_remove_half_of_is_an_error() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        // Another program reads a file, and doesn't let anyone delete it meanwhile.
        let mut how = std::fs::OpenOptions::new();
        let how = std::os::windows::fs::OpenOptionsExt::share_mode(how.read(true), 1);
        let held = how.open(w.path.join("sub").join("b.txt")).unwrap();
        assert!(remove_if_merged(&w).is_err());
        drop(held);
        assert!(w.path.join("sub").join("b.txt").is_file());
        assert!(make(&mine, "work").is_err());
    }

    #[test]
    fn one_that_is_being_removed_is_not_whole() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        // So many that git is at it for a while, before it comes to `.git`.
        let exclude = mine.join(".git").join("info").join("exclude");
        std::fs::write(
            exclude,
            ".a/
/.claude/worktrees/
",
        )
        .unwrap();
        let many = w.path.join(".a");
        std::fs::create_dir(&many).unwrap();
        for n in 0..1500 {
            std::fs::write(many.join(format!("{n:04}")), "").unwrap();
        }
        let first = many.join("0000");
        let it = w.clone();
        let removal = std::thread::spawn(move || remove_if_merged(&it));
        while first.exists() && !removal.is_finished() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(w.is_whole().is_err());
        assert_eq!(removal.join().unwrap(), Ok(true));
    }

    #[test]
    fn one_that_git_was_cut_off_from_removing_is_an_error() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        let mark = kept_by_git(&w).join(REMOVING);
        let leave_mark = || {
            std::fs::write(&mark, "").unwrap();
            let file = std::fs::File::options().write(true).open(&mark).unwrap();
            let then = std::time::SystemTime::now() - REMOVAL;
            file.set_modified(then).unwrap();
        };
        // Git had not begun, but may still be about to at first.
        std::fs::write(&mark, "").unwrap();
        assert!(make(&mine, "work").is_err());
        leave_mark();
        assert_eq!(make(&mine, "work").unwrap(), Some(w.clone()));
        assert_eq!(w.is_whole(), Ok(()));
        // And here it had.
        leave_mark();
        std::fs::remove_file(w.path.join("a.txt")).unwrap();
        assert!(make(&mine, "work").is_err());
        assert!(remove_if_merged(&w).is_err());
        std::fs::remove_dir_all(&w.path).unwrap();
        assert_eq!(make(&mine, "work").unwrap(), Some(w.clone()));
        assert_eq!(w.is_whole(), Ok(()));
    }

    #[test]
    fn one_that_git_refused_to_remove_stays_whole() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        let path = w.path.to_string_lossy();
        run(&mine, &["worktree", "lock", "--reason", "mine", &path]);
        assert!(remove_if_merged(&w).is_err());
        assert_eq!(w.is_whole(), Ok(()));
        // Git leaves this one when it was cut off from making it, and its child then finished.
        run(&mine, &["worktree", "unlock", &path]);
        std::fs::write(kept_by_git(&w).join("locked"), "initializing").unwrap();
        assert_eq!(remove_if_merged(&w), Ok(true));
    }

    #[test]
    fn a_whole_one_is_taken_as_it_is() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let w = make(&mine, "work").unwrap().unwrap();
        run(&w.path, &["switch", "-q", "-c", "feature"]);
        std::fs::remove_file(w.path.join("a.txt")).unwrap();
        std::fs::remove_dir_all(w.path.join("sub")).unwrap();
        std::fs::write(w.path.join("new.txt"), "x").unwrap();
        run(&mine, &["worktree", "lock", &w.path.to_string_lossy()]);
        let again = make(&mine, "work").unwrap().unwrap();
        assert_eq!(again, w);
        let status = run(&w.path, &["status", "--porcelain"]);
        assert!(status.contains("D a.txt") && status.contains("?? new.txt"));
        assert_eq!(run(&w.path, &["branch", "--show-current"]), "feature");
    }

    #[test]
    fn an_empty_folder_in_its_place_is_used() {
        let r = Repos::new();
        let mine = r.clone_folder();
        let place = mine.join(".claude").join("worktrees").join("work");
        std::fs::create_dir_all(&place).unwrap();
        let w = make(&mine, "work").unwrap().unwrap();
        assert!(w.path.join(".git").is_file() && w.path.join("a.txt").is_file());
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
        // Git still knows it, but there is nothing in it any more.
        std::fs::remove_dir_all(w.path.join(".claude")).unwrap();
        assert_eq!(remove_if_merged(&w), Ok(true));
    }

    #[test]
    fn a_repository_without_a_server_works_too() {
        let r = Repos::new();
        let w = make(&r.server(), "local").unwrap().unwrap();
        assert!(w.path.join("a.txt").is_file());
    }
}
