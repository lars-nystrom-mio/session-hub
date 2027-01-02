//! Orchestrators that the person has archived: a zip file each, with its sessions, their conversations and pictures.
//!
//! A file is written and read back in full before anything is taken from its old place, and nothing is deleted before
//! all of it has another. The end of a file's name says how far that has come, so the next hub can go on with it:
//!
//! | Ends in | What it is |
//! | --- | --- |
//! | `.part` | not whole yet, so worth nothing |
//! | `.moving` | whole, while the sessions' folders are being taken away |
//! | `.zip` | an archive. The hub never deletes one, and never deletes a session because of one |
//! | `.restoring` | the sessions are being put back |
//! | `.done` | they have been |
use crate::store::{Record, read, read_from};
use hub_core::conversation::Item;
use hub_core::pictures;
use hub_core::session::Archived;
use hub_core::used::Used;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

/// Raise it when an older hub would misread the files.
const VERSION: u32 = 1;
const CONTENTS: &str = "archive.json";
/// Written each time a process starts. The second has a token.
const NOT_KEPT: [&str; 6] = [
    "role.txt",
    "mcp.json",
    "hooks.json",
    "heard.jsonl",
    "transcript.jsonl",
    "transcript.part",
];

type Answer<T> = Result<T, String>;

/// The first thing in each file.
#[derive(Serialize, Deserialize)]
struct Contents {
    version: u32,
    name: String,
    /// Seconds since 1970.
    at: u64,
    /// Ids, the orchestrator's first.
    sessions: Vec<String>,
    /// By all of them, so that the day's sum doesn't need their records.
    #[serde(default)]
    used: Used,
}

#[derive(Clone)]
pub struct Archive {
    /// Where the zip files are.
    folder: PathBuf,
    sessions: PathBuf,
    pictures: PathBuf,
}

impl Archive {
    pub fn new(data: &Path) -> Self {
        Archive {
            folder: data.join("archive"),
            sessions: data.join("sessions"),
            pictures: pictures::folder_in(data),
        }
    }

    /// Go on with what the last hub's end cut off. Gives what went wrong, without any names.
    pub fn recover(&self) -> Vec<String> {
        let mut problems = vec![];
        for path in files_in(&self.folder) {
            let done = match ending(&path) {
                "part" | "done" => std::fs::remove_file(&path).map_err(in_words),
                "moving" => self.take_away(&path),
                "restoring" => self.put_back(&path, true).map(drop),
                _ => Ok(()),
            };
            if let Err(e) = done {
                problems.push(format!("an archive could not be finished: {e}"));
            }
        }
        // Copies of what is in a finished file, or was never put in place.
        let left = std::fs::read_dir(&self.folder).into_iter().flatten();
        for folder in left.flatten().map(|f| f.path()).filter(|p| p.is_dir()) {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            let id = name.strip_prefix("old-").or(name.strip_prefix("new-"));
            if id.is_some_and(is_id) {
                let _ = std::fs::remove_dir_all(&folder);
            }
        }
        problems
    }

    /// The newest first, and how many files couldn't be read.
    pub fn list(&self) -> (Vec<Archived>, usize) {
        let files = files_in(&self.folder);
        let zips: Vec<_> = files.iter().filter(|p| ending(p) == "zip").collect();
        let mut found: Vec<_> = zips.iter().filter_map(|p| about(p).ok()).collect();
        found.sort_by_key(|a| std::cmp::Reverse(a.at));
        let unread = zips.len() - found.len();
        (found, unread)
    }

    /// The files with sessions in them that may not be in their folders. A file that a hub renames while the folder is
    /// listed may be missing under both names, so this lists it until it gets the same twice.
    fn holding(&self) -> BTreeSet<PathBuf> {
        let holds = |p: &PathBuf| matches!(ending(p), "zip" | "moving" | "restoring");
        let list = || -> BTreeSet<_> { files_in(&self.folder).into_iter().filter(holds).collect() };
        let mut last = list();
        loop {
            let now = list();
            if now == last {
                return now;
            }
            last = now;
        }
    }

    /// The records of every archived session, and how many couldn't be read. It reads all files, and again if a hub has
    /// renamed one meanwhile, so it isn't for the hub's own thread.
    pub fn records(&self) -> (Vec<Record>, usize) {
        let mut files = self.holding();
        loop {
            let read = records_in(&files);
            let now = self.holding();
            if now == files {
                return read;
            }
            files = now;
        }
    }

    /// What to call the file for an orchestrator, so that the person knows it when they see it in a folder.
    pub fn name_for(&self, name: &str, id: &str) -> String {
        let fits = |c: char| !c.is_control() && !"<>:\"/\\|?*".contains(c);
        let name: String = name.chars().filter(|c| fits(*c)).collect();
        let name = format!("{} {}", name.trim(), &id[..8]).trim().to_string();
        let more = (2..).map(|n| format!("{name} ({n}).zip"));
        let mut all = std::iter::once(format!("{name}.zip")).chain(more);
        let free = all.find(|f| !self.folder.join(f).exists());
        free.expect("there are not that many")
    }

    /// Move sessions into a new file. `ids` has the orchestrator's first. After an error all is as it was.
    pub fn pack(&self, file: &str, name: &str, at: u64, ids: &[String]) -> Answer<Archived> {
        std::fs::create_dir_all(&self.folder).map_err(in_words)?;
        let zip = self.folder.join(file);
        let (part, moving) = (zip.with_extension("part"), zip.with_extension("moving"));
        let record = |id: &String| read(&self.sessions.join(id).join("session.json"), id).ok();
        let used: Vec<_> = ids
            .iter()
            .filter_map(record)
            .map(|r| r.figures.used())
            .collect();
        let contents = Contents {
            used: used.iter().collect(),
            version: VERSION,
            name: name.into(),
            at,
            sessions: ids.into(),
        };
        let written = self.write(&part, &contents).and_then(|n| whole(&part, n));
        let ready = written.and_then(|()| std::fs::rename(&part, &moving).map_err(in_words));
        if let Err(e) = ready {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
        self.take_away(&moving)?;
        about(&zip)
    }

    /// Gives how many files are in it.
    fn write(&self, to: &Path, contents: &Contents) -> Answer<usize> {
        let mut zip = ZipWriter::new(File::create(to).map_err(in_words)?);
        let small = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        // They are packed already.
        let as_is = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let mut n = 0;
        let mut add = |name: String, bytes: &[u8], how: SimpleFileOptions| {
            n += 1;
            let how = how.large_file(bytes.len() > u32::MAX as usize);
            zip.start_file(name, how).map_err(|e| e.to_string())?;
            zip.write_all(bytes).map_err(in_words)
        };
        let first = serde_json::to_vec_pretty(contents).map_err(|e| e.to_string())?;
        add(CONTENTS.into(), &first, small)?;
        let mut used = BTreeSet::new();
        for id in &contents.sessions {
            for f in std::fs::read_dir(self.sessions.join(id)).map_err(in_words)? {
                let path = f.map_err(in_words)?.path();
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                if NOT_KEPT.contains(&&*name) || ending(&path) == "new" {
                    continue;
                }
                if !path.is_file() || !is_plain(&name) {
                    return Err(
                        "there is something in a session's folder that isn't the app's".into(),
                    );
                }
                let bytes = std::fs::read(&path).map_err(in_words)?;
                if ending(&path) == "jsonl" {
                    used.extend(pictures_in(&bytes));
                }
                add(format!("sessions/{id}/{name}"), &bytes, small)?;
            }
        }
        for name in used.iter().flat_map(|p| [p.clone(), pictures::small(p)]) {
            // One can be gone, and then it is gone from the conversation too.
            match std::fs::read(self.pictures.join(&name)) {
                Ok(bytes) => add(format!("pictures/{name}"), &bytes, as_is)?,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(in_words(e)),
            }
        }
        let f = zip.finish().map_err(|e| e.to_string())?;
        f.sync_all().map_err(in_words)?;
        Ok(n)
    }

    /// Take what is in a whole file away from its old place, and call the file finished.
    fn take_away(&self, moving: &Path) -> Answer<()> {
        let mut zip = open(moving)?;
        let ids = contents(&mut zip)?.sessions;
        let names: Vec<String> = zip
            .file_names()
            .filter_map(|n| n.ok().map(String::from))
            .collect();
        // Windows doesn't rename a file that is open.
        drop(zip);
        let old = |id: &String| self.folder.join(format!("old-{id}"));
        let all = ids.iter().try_for_each(|id| {
            let from = self.sessions.join(id);
            // Where the last hub came further than this.
            if !from.exists() {
                return Ok(());
            }
            move_folder(&from, &old(id)).map_err(in_words)
        });
        let named = || std::fs::rename(moving, moving.with_extension("zip")).map_err(in_words);
        if let Err(e) = all.and_then(|()| named()) {
            for id in ids.iter().filter(|id| old(id).exists()) {
                move_folder(&old(id), &self.sessions.join(id)).map_err(in_words)?;
            }
            let _ = std::fs::remove_file(moving);
            return Err(e);
        }
        for name in names.iter().filter_map(|n| n.strip_prefix("pictures/")) {
            if is_picture(name) {
                let _ = std::fs::remove_file(self.pictures.join(name));
            }
        }
        for id in &ids {
            let _ = std::fs::remove_dir_all(old(id));
        }
        Ok(())
    }

    /// Put the sessions in a file back, and give their ids. The file is gone then. After an error all is as it was.
    pub fn unpack(&self, file: &str) -> Answer<Vec<String>> {
        // It comes from a window, and must not lead out of the folder.
        let mut files = files_in(&self.folder).into_iter();
        let zip = files.find(|p| ending(p) == "zip" && p.file_name().is_some_and(|n| n == file));
        let zip = zip.ok_or("The file is gone.")?;
        let restoring = zip.with_extension("restoring");
        std::fs::rename(&zip, &restoring).map_err(in_words)?;
        self.put_back(&restoring, false).inspect_err(|_| {
            let _ = std::fs::rename(&restoring, &zip);
        })
    }

    /// `again` when an earlier hub had begun. What it put back already stays as it is.
    fn put_back(&self, restoring: &Path, again: bool) -> Answer<Vec<String>> {
        let mut zip = open(restoring)?;
        let ids = contents(&mut zip)?.sessions;
        let there = |id: &&String| self.sessions.join(id).exists();
        let missing: Vec<&String> = ids.iter().filter(|id| !there(id)).collect();
        if !again && missing.len() < ids.len() {
            return Err("Its sessions are in the app already.".into());
        }
        let new = |id: &str| self.folder.join(format!("new-{id}"));
        let mut placed = vec![];
        let mut put = || {
            for id in &missing {
                let _ = std::fs::remove_dir_all(new(id));
                std::fs::create_dir_all(new(id)).map_err(in_words)?;
            }
            std::fs::create_dir_all(&self.pictures).map_err(in_words)?;
            for i in 0..zip.len() {
                let mut from = zip.by_index(i).map_err(|e| e.to_string())?;
                let name = from.name().map_err(|e| e.to_string())?.to_string();
                let parts: Vec<&str> = name.split('/').collect();
                let to = match parts[..] {
                    [CONTENTS] => continue,
                    ["sessions", id, file] if ids.iter().any(|i| i == id) && is_plain(file) => {
                        if !missing.iter().any(|m| *m == id) {
                            continue;
                        }
                        new(id).join(file)
                    }
                    ["pictures", file] if is_picture(file) => self.pictures.join(file),
                    _ => return Err("There is something in the file that isn't the app's.".into()),
                };
                if to.exists() {
                    continue;
                }
                // Under another name until it is whole.
                let half = to.with_extension("new");
                let mut f = File::create(&half).map_err(in_words)?;
                io::copy(&mut from, &mut f).map_err(in_words)?;
                f.sync_all().map_err(in_words)?;
                drop(f);
                std::fs::rename(half, to).map_err(in_words)?;
            }
            for id in &missing {
                read(&new(id).join("session.json"), id)?;
            }
            for id in &missing {
                std::fs::rename(new(id), self.sessions.join(id)).map_err(in_words)?;
                placed.push(self.sessions.join(id));
            }
            Ok(())
        };
        let put = put();
        drop(zip);
        let done = restoring.with_extension("done");
        let put = put.and_then(|()| std::fs::rename(restoring, &done).map_err(in_words));
        if let Err(e) = put {
            // All of it is still in the file.
            let staged = missing.iter().map(|id| new(id));
            for folder in placed.into_iter().chain(staged) {
                let _ = std::fs::remove_dir_all(folder);
            }
            return Err(e);
        }
        let _ = std::fs::remove_file(done);
        Ok(ids)
    }
}

/// Windows doesn't move a folder while a file in it is open, and figures.cmd may be reading one.
fn move_folder(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..20 {
        match std::fs::rename(from, to) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {}
            done => return done,
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    std::fs::rename(from, to)
}

fn records_in(files: &BTreeSet<PathBuf>) -> (Vec<Record>, usize) {
    let (mut found, mut unread) = (vec![], 0);
    for path in files {
        let all = open(path).and_then(|mut zip| Ok((contents(&mut zip)?.sessions, zip)));
        let Ok((ids, mut zip)) = all else {
            unread += 1;
            continue;
        };
        for id in ids {
            let mut bytes = vec![];
            let file = zip.by_name(&format!("sessions/{id}/session.json"));
            let read = file.map_err(|e| e.to_string()).and_then(|mut f| {
                f.read_to_end(&mut bytes).map_err(in_words)?;
                read_from(&bytes, &id)
            });
            match read {
                Ok(r) => found.push(r),
                Err(_) => unread += 1,
            }
        }
    }
    (found, unread)
}

fn files_in(folder: &Path) -> Vec<PathBuf> {
    let all = std::fs::read_dir(folder).into_iter().flatten().flatten();
    all.map(|f| f.path()).filter(|p| p.is_file()).collect()
}

fn ending(path: &Path) -> &str {
    path.extension().and_then(|e| e.to_str()).unwrap_or("")
}

/// What the system says, without the name of the file.
fn in_words(e: io::Error) -> String {
    e.to_string()
}

fn is_id(id: &str) -> bool {
    Uuid::parse_str(id).is_ok()
}

/// A name such as the hub gives its files, which can't lead anywhere else.
fn is_plain(name: &str) -> bool {
    let fits = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '.';
    name.starts_with(|c: char| c.is_ascii_alphanumeric()) && name.chars().all(fits)
}

fn is_picture(name: &str) -> bool {
    let whole = name.replace(".small.png", ".png");
    pictures::type_of(&whole).is_some()
}

/// The names of the pictures in a conversation.
fn pictures_in(conversation: &[u8]) -> Vec<String> {
    let lines = conversation.split(|b| *b == b'\n');
    let items = lines.filter_map(|l| serde_json::from_slice::<Item>(l).ok());
    let names = items.flat_map(|i| i.pictures);
    names.filter(|n| pictures::type_of(n).is_some()).collect()
}

fn open(path: &Path) -> Answer<ZipArchive<File>> {
    ZipArchive::new(File::open(path).map_err(in_words)?).map_err(|e| e.to_string())
}

fn contents(zip: &mut ZipArchive<File>) -> Answer<Contents> {
    let file = zip.by_name(CONTENTS);
    let file = file.map_err(|_| "The file isn't one of the app's.")?;
    let c: Contents = serde_json::from_reader(file).map_err(|_| "The file is damaged.")?;
    if c.version != VERSION {
        return Err("A newer version of the app made the file.".into());
    }
    if c.sessions.is_empty() || !c.sessions.iter().all(|id| is_id(id)) {
        return Err("The file is damaged.".into());
    }
    Ok(c)
}

/// Read all `n` files in a zip. Each has a checksum, which is looked at along the way.
fn whole(path: &Path, n: usize) -> Answer<()> {
    let mut zip = open(path)?;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i).map_err(|e| e.to_string())?;
        io::copy(&mut f, &mut io::sink()).map_err(in_words)?;
    }
    let right = zip.len() == n;
    right
        .then_some(())
        .ok_or("not all of it was written".into())
}

fn about(path: &Path) -> Answer<Archived> {
    let c = contents(&mut open(path)?)?;
    Ok(Archived {
        file: path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into(),
        name: c.name,
        at: c.at,
        sessions: c.sessions.len() - 1,
        used: c.used,
        bytes: path.metadata().map_or(0, |m| m.len()),
        busy: false,
        problem: String::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "11111111-1111-4111-8111-111111111111";
    const B: &str = "22222222-2222-4222-8222-222222222222";
    const PICTURE: &str = "0a.png";

    struct Folder(PathBuf);

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn record(id: &str) -> String {
        serde_json::json!({"version":1,"created":1,"id":id,"name":"n","role":"delivery","parent":null,"folder":"/x",
            "setup":{"model":"m","mode":"manual"},"state":"stopped"})
        .to_string()
    }

    /// Two sessions, one with a picture, and a picture that is someone else's.
    fn filled() -> (Folder, Archive) {
        let data = std::env::temp_dir().join(format!("session-hub-archive-{}", Uuid::new_v4()));
        let archive = Archive::new(&data);
        for id in [A, B] {
            let own = archive.sessions.join(id);
            std::fs::create_dir_all(&own).unwrap();
            std::fs::write(own.join("session.json"), record(id)).unwrap();
            std::fs::write(own.join("mcp.json"), "a token").unwrap();
            let said =
                format!("{{\"kind\":\"user\",\"text\":\"å\",\"pictures\":[\"{PICTURE}\"]}}\n");
            std::fs::write(own.join("conversation.jsonl"), said).unwrap();
        }
        std::fs::create_dir_all(&archive.pictures).unwrap();
        for p in [PICTURE, "0a.small.png", "0b.png"] {
            std::fs::write(archive.pictures.join(p), p).unwrap();
        }
        (Folder(data), archive)
    }

    fn ids() -> Vec<String> {
        vec![A.into(), B.into()]
    }

    /// Every file under a folder with what is in it, apart from what isn't kept.
    fn everything(folder: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut all = vec![];
        for f in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if f.path().is_dir() {
                all.extend(everything(&f.path()));
            } else if f.file_name() != "mcp.json" {
                all.push((f.path(), std::fs::read(f.path()).unwrap()));
            }
        }
        all.sort();
        all
    }

    #[test]
    fn it_comes_back_as_it_was() {
        let (data, archive) = filled();
        let before = everything(&data.0);
        let file = archive.name_for("Kassan: 3/2?", A);
        assert_eq!(file, "Kassan 32 11111111.zip");
        let packed = archive.pack(&file, "Kassan: 3/2?", 7, &ids()).unwrap();
        assert_eq!(
            (packed.name.as_str(), packed.at, packed.sessions),
            ("Kassan: 3/2?", 7, 1)
        );
        assert_eq!(archive.list(), (vec![packed], 0));
        let left: Vec<_> = everything(&data.0).into_iter().map(|(p, _)| p).collect();
        assert_eq!(
            left,
            [archive.folder.join(&file), archive.pictures.join("0b.png")]
        );
        let mut zip = open(&archive.folder.join(&file)).unwrap();
        assert!(zip.by_name(&format!("sessions/{A}/mcp.json")).is_err());
        drop(zip);

        assert!(archive.unpack("../sessions").is_err());
        assert_eq!(archive.unpack(&file).unwrap(), ids());
        assert_eq!(everything(&data.0), before);
        assert_eq!(archive.list(), (vec![], 0));
    }

    #[test]
    fn what_was_cut_off_is_finished_without_loss() {
        let (data, archive) = filled();
        let before = everything(&data.0);
        let at = |ending: &str| archive.folder.join(format!("x.{ending}"));
        archive.pack("x.zip", "x", 1, &ids()).unwrap();
        let zip = std::fs::read(at("zip")).unwrap();
        archive.unpack("x.zip").unwrap();

        // While it was written.
        std::fs::write(at("part"), &zip[..100]).unwrap();
        assert!(archive.recover().is_empty());
        assert_eq!(everything(&data.0), before);

        // With one of the sessions taken away.
        std::fs::write(at("moving"), &zip).unwrap();
        std::fs::rename(
            archive.sessions.join(A),
            archive.folder.join(format!("old-{A}")),
        )
        .unwrap();
        assert!(archive.recover().is_empty());
        assert_eq!(archive.list().0.len(), 1);
        assert_eq!(everything(&data.0).len(), 2);

        // With one of them put back, and changed since.
        std::fs::rename(at("zip"), at("restoring")).unwrap();
        let own = archive.sessions.join(B);
        std::fs::create_dir_all(&own).unwrap();
        std::fs::write(own.join("session.json"), "newer").unwrap();
        assert!(archive.recover().is_empty());
        assert_eq!(std::fs::read(own.join("session.json")).unwrap(), b"newer");
        assert!(archive.sessions.join(A).join("conversation.jsonl").exists());
        assert!(files_in(&archive.folder).is_empty());
    }

    #[test]
    fn sessions_go_back_when_the_file_cannot_get_its_name() {
        let (data, archive) = filled();
        let before = everything(&data.0);
        // A folder with something in it is in the way.
        std::fs::create_dir_all(archive.folder.join("x.zip/y")).unwrap();
        assert!(archive.pack("x.zip", "x", 1, &ids()).is_err());
        assert_eq!(everything(&data.0), before);
        assert!(files_in(&archive.folder).is_empty());
    }

    #[test]
    fn an_archive_never_takes_the_place_of_a_session() {
        let (data, archive) = filled();
        archive.pack("x.zip", "x", 1, &ids()).unwrap();
        let copy = std::fs::read(archive.folder.join("x.zip")).unwrap();
        archive.unpack("x.zip").unwrap();
        // The person has put a copy of the file back in the folder.
        std::fs::write(archive.folder.join("x.zip"), copy).unwrap();
        let before = everything(&data.0);
        assert!(archive.recover().is_empty());
        assert!(archive.unpack("x.zip").is_err());
        assert_eq!(everything(&data.0), before);
        // Another of the same doesn't write over it.
        assert_eq!(archive.name_for("", A), "11111111.zip");
        std::fs::write(archive.folder.join("11111111.zip"), "").unwrap();
        assert_eq!(archive.name_for("", A), "11111111 (2).zip");
        assert_eq!(archive.list().1, 1);
    }

    #[test]
    fn nothing_moves_when_it_cannot_be_packed_or_read() {
        let (data, archive) = filled();
        std::fs::create_dir(archive.sessions.join(B).join("odd")).unwrap();
        let before = everything(&data.0);
        assert!(archive.pack("x.zip", "x", 1, &ids()).is_err());
        assert_eq!(everything(&data.0), before);
        std::fs::remove_dir(archive.sessions.join(B).join("odd")).unwrap();

        // A record that this hub can't read is left in the file.
        let own = archive.sessions.join(B).join("session.json");
        std::fs::write(own, record(B).replace("\"version\":1", "\"version\":99")).unwrap();
        archive.pack("x.zip", "x", 1, &ids()).unwrap();
        assert!(archive.unpack("x.zip").is_err());
        assert_eq!(archive.list().0.len(), 1);
        assert!(!archive.sessions.join(A).exists() && !archive.sessions.join(B).exists());
    }

    #[test]
    fn it_is_packed_although_someone_reads_a_record() {
        let (_data, archive) = filled();
        let read = File::open(archive.sessions.join(B).join("session.json")).unwrap();
        std::thread::scope(|s| {
            s.spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                drop(read);
            });
            archive.pack("x.zip", "x", 1, &ids()).unwrap();
        });
    }

    #[test]
    fn figures_miss_nothing_while_it_is_packed_or_comes_back() {
        let (data, archive) = filled();
        for id in [A, B] {
            let mut r = read(&archive.sessions.join(id).join("session.json"), id).unwrap();
            let day = serde_json::json!([{"day":"2027-01-02","ran":{},"counts":{"turns":1}}]);
            r.figures.days = serde_json::from_value(day).unwrap();
            crate::store::replace(&archive.sessions.join(id).join("session.json"), &r).unwrap();
        }
        // In the way of a file, so that one is undone.
        std::fs::create_dir_all(archive.folder.join("y.zip/z")).unwrap();
        for n in 0..60 {
            std::thread::scope(|s| {
                let moved = s.spawn(|| match n % 3 {
                    0 => archive.pack("y.zip", "y", 1, &ids()).is_ok(),
                    1 => archive.pack("x.zip", "x", 1, &ids()).is_ok(),
                    _ => archive.unpack("x.zip").is_ok(),
                });
                while !moved.is_finished() {
                    let all = crate::figures::summary(&data.0, "2027-01-02", "2027-01-02");
                    assert!(all.contains("Turns: 2\n"), "{n}: {all}");
                }
            });
        }
    }
}
