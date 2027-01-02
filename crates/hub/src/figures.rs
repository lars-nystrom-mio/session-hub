//! Sums up how the work went from what is on disk, so no hub has to run. And what sessions say got in their way, which
//! is text, and so is kept in a file of its own and nowhere else.
use crate::archive::Archive;
use crate::store::Store;
use hub_core::figures::{Figures, sum_up};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;

/// For a person to read. `from` and `to` are days, as `period` in core gives them.
pub fn summary(data: &Path, from: &str, to: &str) -> String {
    // A hub that runs may move sessions into the archive or out of it meanwhile. One that is moved after the first look
    // is in that, and one that was moved before it is in the archive, or back in its folder by the last look.
    let store = Store::new(data);
    let before = store.each();
    let (archived, not_archived) = Archive::new(data).records();
    let archived = archived.into_iter().map(|r| (r.session.id.clone(), Ok(r)));
    let (mut all, mut not_read) = (BTreeMap::new(), BTreeSet::new());
    // The newest last, since that is the one that counts.
    for (id, record) in before.into_iter().chain(archived).chain(store.each()) {
        match record {
            Ok(r) => drop(all.insert(id, r)),
            Err(_) => drop(not_read.insert(id)),
        }
    }
    not_read.retain(|id| !all.contains_key(id));
    let mut text = sum_up(all.values().map(|r| (r.session.role, &r.figures)), from, to);
    let unread = not_read.len() + not_archived;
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
