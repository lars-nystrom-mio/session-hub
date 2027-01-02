//! Sums up how the work went from what is on disk, so no hub has to run. And what sessions say got in their way, which
//! is text, and so is kept in a file of its own and nowhere else.
use crate::archive::Archive;
use crate::store::{Record, Store};
use hub_core::figures::{Figures, sum_up};
use serde_json::json;
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;

/// For a person to read. `from` and `to` are days, as `period` in core gives them.
pub fn summary(data: &Path, from: &str, to: &str) -> String {
    // A hub that runs may move sessions into the archive or out of it meanwhile. One that is moved after the first look
    // is in that, and one that was moved before it is in the archive, or back in its folder by the last look.
    let store = Store::new(data);
    let (before, _) = store.load();
    let (archived, not_archived) = Archive::new(data).records();
    let (found, problems) = store.load();
    // The newest last, since that is the one that counts.
    let all = before.into_iter().chain(archived).chain(found);
    let all: BTreeMap<String, Record> = all.map(|r| (r.session.id.clone(), r)).collect();
    let mut text = sum_up(all.values().map(|r| (r.session.role, &r.figures)), from, to);
    let unread = problems.len() + not_archived;
    if unread > 0 {
        text += &format!("\nLeft out, since they could not be read: {unread}\n");
    }
    text
}

/// What a session said made its work harder.
pub fn note_hindrance(data: &Path, id: &str, ran: &Figures, at: u64, text: &str) -> io::Result<()> {
    let line = json!({"at":at,"session":id,"told":ran.now.told(),"text":text});
    let path = data.join("hindered.jsonl");
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    file.write_all(format!("{line}\n").as_bytes())
}
