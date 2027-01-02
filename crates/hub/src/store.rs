//! What the hub keeps on disk: a folder per session, with its record and its conversation as shown.
//!
//! A session that can't be read is left alone and doesn't take the others with it.
use crate::known::{Known, Telling};
use crate::timers::Running;
use crate::worktree::Worktree;
use hub_core::commands::Command;
use hub_core::conversation::{Item, Kind, is_claude_codes};
use hub_core::figures::{Figures, Since};
use hub_core::session::Session;
use hub_core::settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use uuid::Uuid;

/// Something for Claude. Without pictures it is kept as a plain text, which is all it was at first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "Kept", into = "Kept")]
pub struct Message {
    pub text: String,
    /// By name. See `pictures.rs` in core.
    pub pictures: Vec<String>,
    /// What Claude Code knows it by, in what it says and in its transcript. Empty until it is to be sent, and for one
    /// that an older hub sent.
    pub id: String,
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Kept {
    Text(String),
    Whole {
        text: String,
        // An older hub can't read one without it.
        pictures: Vec<String>,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        id: String,
    },
}

impl From<Kept> for Message {
    fn from(k: Kept) -> Self {
        match k {
            Kept::Text(text) => text.into(),
            Kept::Whole { text, pictures, id } => Message { text, pictures, id },
        }
    }
}

impl From<Message> for Kept {
    fn from(m: Message) -> Self {
        let Message { text, pictures, id } = m;
        match pictures.is_empty() && id.is_empty() {
            true => Kept::Text(text),
            false => Kept::Whole { text, pictures, id },
        }
    }
}

impl Message {
    pub fn new(text: impl Into<String>, pictures: Vec<String>) -> Self {
        Message {
            text: text.into(),
            pictures,
            id: String::new(),
        }
    }

    /// Ready to be sent. One that has been sent keeps its id, so that Claude Code can tell too if it has it.
    pub fn with_id(mut self) -> Self {
        if self.id.is_empty() {
            self.id = Uuid::new_v4().to_string();
        }
        self
    }
}

impl<T: Into<String>> From<T> for Message {
    fn from(text: T) -> Self {
        Message::new(text, vec![])
    }
}

/// Raise it when an older hub would misread the files, and teach `read` to bring the old form up to date.
/// A new field with a default doesn't need it.
pub const VERSION: u32 = 1;
/// For a session in a sandbox. Hubs from before there were any refuse it. Otherwise one that ignores `runs_in` would
/// start the session on this PC.
pub const IN_A_SANDBOX: u32 = 2;

/// The same goes for an orchestrator whose deliveries are to run in one, or some of them.
pub fn version_for(s: &Session) -> u32 {
    let chosen = std::iter::once(&s.deliveries_in).chain(s.items_in.values());
    match s.runs_in.is_sandbox() || chosen.into_iter().any(|w| !w.is_this_pc()) {
        true => IN_A_SANDBOX,
        false => VERSION,
    }
}

/// How much of the end of a conversation is read at first when only the end is wanted.
const PIECE: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Record {
    pub version: u32,
    /// Microseconds since 1970. Sessions are listed in this order.
    pub created: u64,
    #[serde(flatten)]
    pub session: Session,
    /// A delivery's own, once it has been made. It may have been removed again.
    #[serde(default)]
    pub worktree: Option<Worktree>,
    /// It is known to be removed. Only for one in a sandbox, since one on this PC can be looked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree_removed: bool,
    #[serde(default)]
    pub brief: String,
    /// The person's words that came with the brief, as the hub passed them on.
    #[serde(default)]
    pub passed: Message,
    /// The orchestrator has given it something and hasn't heard what came of it.
    #[serde(default)]
    pub owes: bool,
    /// What the person has written to it directly and the orchestrator hasn't been told.
    #[serde(default)]
    pub direct: Vec<String>,
    #[serde(default)]
    pub reports: Vec<Report>,
    /// A turn is under way. The next hub goes on with it if this one ends first.
    #[serde(default)]
    pub in_turn: bool,
    /// `in_turn` is only for messages that wait for a place or a process, which no process has been given. An older hub
    /// didn't write it down, so what it left counts as a turn that was cut off.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_line: bool,
    /// Messages that Claude hasn't been given in a turn that has ended.
    #[serde(default)]
    pub unanswered: Vec<Message>,
    /// How many times in a row a hub has gone on with a turn without the turn ever finishing.
    #[serde(default)]
    pub resumed: u32,
    /// Claude Code's id for the conversation, once the session has been started afresh. Until then it is the session's.
    #[serde(default)]
    pub conversation: Option<String>,
    /// How long Claude Code's transcript was when the session was opened in a terminal. What comes after is new.
    #[serde(default)]
    pub transcript_length: u64,
    /// The same when its plan began to wait for a go there.
    #[serde(default)]
    pub gate_from: u64,
    /// And how long the transcripts were then of the conversations that `/clear` had begun there.
    #[serde(default)]
    pub gate_later: Vec<(String, u64)>,
    /// The conversation in a terminal that the steps were written in.
    #[serde(default)]
    pub steps_in: Option<String>,
    /// The conversation began with a `/clear` in a terminal, and hasn't had a turn from the hub since.
    #[serde(default)]
    pub begun_there: bool,
    /// For an orchestrator: what became of its sessions when it couldn't be told.
    #[serde(default)]
    pub unheard: Vec<String>,
    /// For an orchestrator: the notes and folders that it has been told of. `None` until its conversation begins.
    #[serde(default)]
    pub known: Option<Known>,
    /// What it was told of changes there, as far as Claude's transcript didn't have it when a turn last ended.
    #[serde(default)]
    pub telling: Vec<Telling>,
    /// What it has under way between turns.
    #[serde(default)]
    pub running: Running,
    /// What it was told, and how the work went.
    #[serde(default)]
    pub figures: Figures,
    /// For an orchestrator: the items in its plan that wait for earlier ones, by key.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub item_waits: BTreeMap<String, Since>,
}

impl Record {
    /// The worktree that it has, as far as is known.
    pub fn made(&self) -> Option<&Worktree> {
        self.worktree.as_ref().filter(|_| !self.worktree_removed)
    }

    /// What Claude Code calls the conversation.
    pub fn conversation(&self) -> &str {
        self.conversation.as_ref().unwrap_or(&self.session.id)
    }
}

/// What a report can be about. The delivery skills in claude-skills use the same words.
pub const KINDS: [&str; 7] = [
    "STARTED",
    "QUESTION",
    "PR",
    "BLOCKED",
    "IN_REVIEW",
    "DONE",
    "PARKED",
];

/// What a session told its orchestrator.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Report {
    /// One of `KINDS`.
    pub kind: String,
    pub summary: String,
    pub details: String,
    /// Seconds since 1970.
    pub at: u64,
    /// Whether the orchestrator has been sent it.
    #[serde(default)]
    pub delivered: bool,
}

pub struct Store {
    sessions: PathBuf,
    settings: PathBuf,
}

impl Store {
    pub fn new(data: &Path) -> Self {
        Store {
            sessions: data.join("sessions"),
            settings: data.join("settings.json"),
        }
    }

    pub fn folder_of(&self, id: &str) -> PathBuf {
        self.sessions.join(id)
    }

    fn conversation_of(&self, id: &str) -> PathBuf {
        self.folder_of(id).join("conversation.jsonl")
    }

    /// Replace the record in one step, so that a crash leaves either the old one or the new one.
    pub fn save(&self, record: &Record) -> io::Result<()> {
        let folder = self.folder_of(&record.session.id);
        std::fs::create_dir_all(&folder)?;
        replace(&folder.join("session.json"), record)
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        replace(&self.settings, settings)
    }

    /// The usual ones when nothing has been chosen, or an error when the file can't be read.
    pub fn settings(&self) -> io::Result<Settings> {
        match std::fs::read(&self.settings) {
            Ok(file) => Ok(serde_json::from_slice(&file)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e),
        }
    }

    /// Put a conversation aside, and give the number that it can be read with.
    pub fn put_aside(&self, id: &str) -> io::Result<u32> {
        let mut free = (1..).filter(|n| !self.earlier_of(id, *n).exists());
        let n = free.next().expect("there are not that many");
        std::fs::rename(self.conversation_of(id), self.earlier_of(id, n))?;
        Ok(n)
    }

    pub fn earlier(&self, id: &str, n: u32) -> io::Result<Vec<Item>> {
        File::open(self.earlier_of(id, n)).map(read_items)
    }

    fn earlier_of(&self, id: &str, n: u32) -> PathBuf {
        self.folder_of(id).join(format!("earlier-{n}.jsonl"))
    }

    /// The whole conversation. It is read each time, since those of all sessions would take much memory.
    pub fn conversation(&self, id: &str) -> Vec<Item> {
        let file = File::open(self.conversation_of(id));
        file.map(read_items).unwrap_or_default()
    }

    /// The last `n` of a conversation, without reading all of a long one.
    pub fn last_of(&self, id: &str, n: usize) -> Vec<Item> {
        let mut end = PIECE;
        loop {
            let Ok((mut items, all)) = read_end(&self.conversation_of(id), end) else {
                return vec![];
            };
            if all || items.len() >= n {
                return items.split_off(items.len().saturating_sub(n));
            }
            end *= 4;
        }
    }

    pub fn append(&self, id: &str, items: &[Item]) -> io::Result<()> {
        let mut lines = vec![];
        for i in items {
            serde_json::to_writer(&mut lines, i)?;
            lines.push(b'\n');
        }
        let path = self.conversation_of(id);
        let mut options = OpenOptions::new();
        let mut f = options.create(true).read(true).append(true).open(path)?;
        // After a crash the last line may be half written. The new one must not become part of it.
        if f.metadata()?.len() > 0 {
            let mut last = [0];
            f.seek(SeekFrom::End(-1))?;
            f.read_exact(&mut last)?;
            if last != *b"\n" {
                lines.insert(0, b'\n');
            }
        }
        f.write_all(&lines)
    }

    /// So that they are known while the session sleeps. Without the file they come with the next process.
    pub fn save_commands(&self, id: &str, all: &[Command]) -> io::Result<()> {
        std::fs::write(self.commands_of(id), serde_json::to_vec(all)?)
    }

    pub fn commands(&self, id: &str) -> Vec<Command> {
        let file = std::fs::read(self.commands_of(id)).unwrap_or_default();
        serde_json::from_slice(&file).unwrap_or_default()
    }

    fn commands_of(&self, id: &str) -> PathBuf {
        self.folder_of(id).join("commands.json")
    }

    pub fn record(&self, id: &str) -> Result<Record, String> {
        read(&self.folder_of(id).join("session.json"), id)
    }

    /// The id of every session, with its record or why it couldn't be read.
    pub fn each(&self) -> Vec<(String, Result<Record, String>)> {
        let all = std::fs::read_dir(&self.sessions);
        let all = all.into_iter().flatten().flatten().map(|folder| {
            let id = folder.file_name().to_string_lossy().into_owned();
            let record = read(&folder.path().join("session.json"), &id);
            (id, record)
        });
        all.collect()
    }

    /// Every session, oldest first, and what couldn't be read.
    pub fn load(&self) -> (Vec<Record>, Vec<String>) {
        let (mut found, mut problems) = (vec![], vec![]);
        for (id, record) in self.each() {
            match record {
                Ok(record) => found.push(record),
                Err(e) => problems.push(format!("session {id} was left out: {e}")),
            }
        }
        found.sort_by_key(|r| r.created);
        (found, problems)
    }
}

/// In one step, so that a crash leaves either the old file or the new one.
pub fn replace(path: &Path, what: &impl Serialize) -> io::Result<()> {
    let new = path.with_extension("new");
    let mut f = File::create(&new)?;
    f.write_all(&serde_json::to_vec_pretty(what)?)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(new, path)
}

pub fn read(path: &Path, id: &str) -> Result<Record, String> {
    read_from(&std::fs::read(path).map_err(|e| e.to_string())?, id)
}

pub fn read_from(bytes: &[u8], id: &str) -> Result<Record, String> {
    // The place in the file is enough. The value could be the person's words.
    let bad = |e: serde_json::Error| format!("not readable at line {}", e.line());
    let v: Value = serde_json::from_slice(bytes).map_err(bad)?;
    match v["version"].as_u64() {
        Some(n) if n == u64::from(VERSION) || n == u64::from(IN_A_SANDBOX) => {}
        Some(n) if n > u64::from(IN_A_SANDBOX) => {
            return Err(format!("a newer hub wrote it, version {n}"));
        }
        _ => return Err("it has no version that this hub knows".into()),
    }
    let record: Record = serde_json::from_value(v).map_err(|_| "a field is missing or wrong")?;
    if record.version != version_for(&record.session) {
        return Err("its version doesn't go with where it runs".into());
    }
    // The id also names the folder, and goes on Claude Code's command line.
    let fits = record.session.id == id && uuid::Uuid::parse_str(id).is_ok();
    fits.then_some(record).ok_or("its id is wrong".into())
}

/// Lines that can't be read are skipped, and what an earlier hub took for the person's.
fn read_items(from: impl Read) -> Vec<Item> {
    BufReader::new(from)
        .split(b'\n')
        .map_while(Result::ok)
        .filter_map(|l| serde_json::from_slice(&l).ok())
        .filter(|i: &Item| i.kind != Kind::User || !is_claude_codes(&i.text))
        .collect()
}

/// The items in the last `length` bytes, and whether that is all of them.
fn read_end(path: &Path, length: u64) -> io::Result<(Vec<Item>, bool)> {
    let mut f = File::open(path)?;
    let from = f.metadata()?.len().saturating_sub(length);
    if from > 0 {
        // The line before may end right there, or be cut in two.
        f.seek(SeekFrom::Start(from - 1))?;
        let mut rest = BufReader::new(f);
        rest.skip_until(b'\n')?;
        return Ok((read_items(rest), false));
    }
    Ok((read_items(f), true))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::sandbox::Where;
    use hub_core::session::{Mode, Place, Role, Setup, State};
    use uuid::Uuid;

    fn store() -> Store {
        Store::new(&std::env::temp_dir().join(format!("store-{}", Uuid::new_v4())))
    }

    fn record(created: u64) -> Record {
        Record {
            version: VERSION,
            created,
            session: Session {
                id: Uuid::new_v4().to_string(),
                name: "Räkna".into(),
                role: Role::Delivery,
                parent: Some("p".into()),
                folder: "C:\\Workspace\\min mapp".into(),
                repos: vec![],
                runs_in: Place::ThisPc,
                setup: Setup {
                    model: "sonnet".into(),
                    mode: Mode::Auto,
                },
                for_sessions: None,
                deliveries_in: Default::default(),
                asks: Default::default(),
                items_in: Default::default(),
                actual: None,
                state: State::Working,
                under_way: false,
                used: Default::default(),
                reported: None,
                pull: None,
                plan: None,
                item: None,
                steps: vec![],
                notes: vec![],
                fresh: false,
                earlier: vec![],
                questions: vec![],
                put_away: false,
                needs: vec![],
            },
            worktree: None,
            worktree_removed: false,
            brief: "Do it\nwell".into(),
            passed: Message::new("[hub] Look", vec!["0a.png".into()]),
            owes: false,
            direct: vec![],
            reports: vec![Report {
                kind: "DONE".into(),
                summary: "It is done".into(),
                details: "".into(),
                at: 1,
                delivered: true,
            }],
            in_turn: true,
            in_line: true,
            unanswered: vec!["hi".into(), Message::from("ho").with_id()],
            resumed: 1,
            conversation: None,
            transcript_length: 0,
            gate_from: 0,
            gate_later: vec![],
            steps_in: None,
            begun_there: false,
            unheard: vec![],
            known: None,
            telling: vec![],
            running: Running::default(),
            figures: Figures::default(),
            item_waits: BTreeMap::new(),
        }
    }

    fn said(text: &str) -> Item {
        Item::new(Kind::Assistant, "", text)
    }

    #[test]
    fn gives_back_what_was_saved_in_order() {
        let s = store();
        let (second, first) = (record(2), record(1));
        s.save(&second).unwrap();
        s.save(&first).unwrap();
        s.append(&first.session.id, &[said("one\ntwo"), said("three")])
            .unwrap();
        s.append(&first.session.id, &[said("four")]).unwrap();
        let (found, problems) = s.load();
        let items = vec![said("one\ntwo"), said("three"), said("four")];
        assert_eq!(s.conversation(&first.session.id), items);
        assert!(s.conversation(&second.session.id).is_empty());
        assert_eq!(found, [first, second]);
        assert!(problems.is_empty());
        std::fs::remove_dir_all(s.sessions).unwrap();
    }

    #[test]
    fn the_end_is_found_without_the_rest() {
        let s = store();
        let r = record(1);
        let id = &r.session.id;
        assert!(s.last_of(id, 3).is_empty());
        s.save(&r).unwrap();
        // Long and short ones, so that a piece can begin anywhere in a line.
        let one = |n: usize| said(&format!("{n}{}", "å".repeat(n * 7919 % 50_000)));
        let all: Vec<_> = (0..60).map(one).collect();
        s.append(id, &all).unwrap();
        for n in [1, 2, 20, 59, 60, 61] {
            assert_eq!(s.last_of(id, n), all[60_usize.saturating_sub(n)..]);
        }
        let path = s.conversation_of(id);
        let length = std::fs::metadata(&path).unwrap().len();
        let line = serde_json::to_vec(&all[59]).unwrap().len() as u64 + 1;
        // From the first letter of a line, and from just after it.
        assert_eq!(read_end(&path, line).unwrap(), (vec![one(59)], false));
        assert_eq!(read_end(&path, line - 1).unwrap(), (vec![], false));
        assert_eq!(read_end(&path, length).unwrap(), (all, true));
        std::fs::remove_dir_all(s.sessions).unwrap();
    }

    #[test]
    fn leaves_out_what_claude_code_said_in_the_persons_place() {
        let s = store();
        let r = record(1);
        let id = &r.session.id;
        s.save(&r).unwrap();
        let note = "[Image: original 2735x880, displayed at 2576x829. Multiply coordinates by 1.06 to map to original image.]";
        let you = |t: &str| Item::new(Kind::User, "", t);
        s.append(id, &[you(note), you("go"), said(note)]).unwrap();
        assert_eq!(s.conversation(id), [you("go"), said(note)]);
        std::fs::remove_dir_all(s.sessions).unwrap();
    }

    #[test]
    fn a_half_written_line_costs_only_itself() {
        let s = store();
        let r = record(1);
        let id = &r.session.id;
        s.save(&r).unwrap();
        s.append(id, &[said("one")]).unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(s.conversation_of(id))
            .unwrap();
        // Cut in the middle of a letter, too.
        f.write_all(b"{\"kind\":\"assistant\",\"text\":\"tv\xc3")
            .unwrap();
        drop(f);
        s.append(id, &[said("three")]).unwrap();
        assert_eq!(s.conversation(id), [said("one"), said("three")]);
        std::fs::remove_dir_all(s.sessions).unwrap();
    }

    #[test]
    fn a_record_from_before_the_figures_opens() {
        let whole = record(1);
        let mut old = serde_json::to_value(&whole).unwrap();
        old.as_object_mut().unwrap().remove("figures").unwrap();
        let old = serde_json::to_vec(&old).unwrap();
        assert_eq!(read_from(&old, &whole.session.id), Ok(whole));
    }

    #[test]
    fn a_session_is_on_this_pc_only_when_its_record_says_so() {
        let s = store();
        let here = record(1);
        // As an older hub wrote it, and as it still is.
        let whole = serde_json::to_value(&here).unwrap();
        assert!(whole.get("runs_in").is_none());
        s.save(&here).unwrap();
        for (i, place) in ["sandbox", "asInASandbox", "AsInASandbox", ""]
            .iter()
            .enumerate()
        {
            let other = record(i as u64 + 2);
            let mut v = serde_json::to_value(&other).unwrap();
            v["runs_in"] = (*place).into();
            s.save(&other).unwrap();
            let file = s.folder_of(&other.session.id).join("session.json");
            std::fs::write(file, v.to_string()).unwrap();
        }
        let (found, problems) = s.load();
        assert_eq!(found, [here]);
        assert_eq!(problems.len(), 4, "{problems:?}");
        std::fs::remove_dir_all(s.sessions).unwrap();
    }

    #[test]
    fn a_session_in_a_sandbox_has_a_version_that_older_hubs_refuse() {
        let mut there = record(1);
        there.version = IN_A_SANDBOX;
        there.session.runs_in = Place::Sandbox("one".into());
        let id = &there.session.id;
        let whole = serde_json::to_value(&there).unwrap();
        assert_eq!(whole["runs_in"], serde_json::json!({"sandbox":"one"}));
        let read = |v: &Value| read_from(v.to_string().as_bytes(), id);
        assert_eq!(read(&whole), Ok(there.clone()));
        // One that lost either would be started in the wrong place.
        let mut old = whole.clone();
        old["version"] = VERSION.into();
        assert!(read(&old).is_err());
        let mut here = whole;
        here.as_object_mut().unwrap().remove("runs_in");
        assert!(read(&here).is_err());
    }

    #[test]
    fn a_choice_of_a_sandbox_has_that_version_too() {
        let mut one = record(1);
        for (item, to, version) in [
            (Some("shop#1"), Where::Sandbox, IN_A_SANDBOX),
            (Some("shop#1"), Where::ThisPc, VERSION),
            (None, Where::Sandbox, IN_A_SANDBOX),
            (Some("shop#2"), Where::ThisPc, IN_A_SANDBOX),
            (None, Where::ThisPc, VERSION),
            (None, Where::Sandbox, IN_A_SANDBOX),
            (Some("shop#2"), Where::Sandbox, IN_A_SANDBOX),
        ] {
            one.session.deliver_in(item, to);
            assert_eq!(one.session.delivers_in(item), to);
            one.version = version_for(&one.session);
            assert_eq!(one.version, version, "{item:?} {to:?}");
            let bytes = serde_json::to_vec(&one).unwrap();
            assert_eq!(read_from(&bytes, &one.session.id).as_ref(), Ok(&one));
        }
        assert!(one.session.items_in.is_empty());
    }

    #[test]
    fn one_bad_record_does_not_take_the_rest() {
        let s = store();
        let good = record(1);
        s.save(&good).unwrap();
        let half = record(2);
        s.save(&half).unwrap();
        std::fs::write(
            s.folder_of(&half.session.id).join("session.json"),
            "{\"version\":1,",
        )
        .unwrap();
        s.save(&Record {
            version: 99,
            ..record(3)
        })
        .unwrap();
        std::fs::create_dir(s.sessions.join("empty")).unwrap();
        let (found, problems) = s.load();
        assert_eq!(found, [good]);
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems.iter().any(|p| p.contains("version 99")));
        // Left alone, so that a newer hub still finds them.
        assert!(s.folder_of(&half.session.id).is_dir());
        std::fs::remove_dir_all(s.sessions).unwrap();
    }
}
