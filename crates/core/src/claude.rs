//! Finding Claude Code and the transcripts it writes.
use crate::conversation::{as_typed, said_in};
use crate::paths::home;
use crate::used::millionths;
use serde_json::Value;
use std::collections::HashSet;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::ops::Range;
use std::path::{Path, PathBuf};

pub fn claude_path() -> Option<PathBuf> {
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd"]
    } else {
        &["claude"]
    };
    find_on_path(names).or_else(|| {
        let p = home().join(".local").join("bin").join(names[0]);
        p.is_file().then_some(p)
    })
}

pub fn find_on_path(names: &[&str]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    // All folders for the first name before the second, so claude.exe wins over an npm claude.cmd.
    names.iter().find_map(|n| {
        std::env::split_paths(&path)
            .map(|d| d.join(n))
            .find(|p| p.is_file())
    })
}

/// Claude Code's folder with one sub-folder of transcripts per project.
pub fn projects_dir() -> PathBuf {
    std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".claude"))
        .join("projects")
}

/// A session's transcript. It exists once Claude has seen the first message.
pub fn transcript_in(projects: &Path, session: &str) -> Option<PathBuf> {
    let name = format!("{session}.jsonl");
    std::fs::read_dir(projects)
        .ok()?
        .flatten()
        .map(|d| d.path().join(&name))
        .find(|p| p.is_file())
}

/// The text of every message that Claude has been given in a transcript, as it was sent. One that only waited in line isn't there.
pub fn messages_given(transcript: &Path) -> std::io::Result<Vec<String>> {
    let lines = BufReader::new(std::fs::File::open(transcript)?).split(b'\n');
    let lines = lines.map_while(Result::ok);
    let given = lines.filter_map(|l| {
        let v: Value = serde_json::from_slice(&l).ok()?;
        let text = match v["type"].as_str()? {
            "user" => &v["message"]["content"],
            // It came in the middle of a turn.
            "attachment" => &v["attachment"]["prompt"],
            _ => return None,
        };
        said_in(text).map(as_typed)
    });
    Ok(given.collect())
}

/// The ids of all messages that Claude has been given in a transcript. The hub gives each message one when it sends it.
/// One that was made of several has the id of the last, and the others beside it.
pub fn ids_given(transcript: &Path) -> std::io::Result<HashSet<String>> {
    let lines = BufReader::new(std::fs::File::open(transcript)?).split(b'\n');
    let mut ids = HashSet::new();
    for l in lines.map_while(Result::ok) {
        let Ok(v) = serde_json::from_slice::<Value>(&l) else {
            continue;
        };
        let (own, others) = match v["type"].as_str() {
            Some("user") => (&v["uuid"], v["mergedSendUuids"].as_array()),
            // It came in the middle of a turn.
            Some("attachment") => (&v["attachment"]["source_uuid"], None),
            _ => continue,
        };
        let all = others.into_iter().flatten().chain([own]);
        ids.extend(all.filter_map(Value::as_str).map(String::from));
    }
    Ok(ids)
}

/// Which of the messages that were `sent`, in that order, a message in a transcript is made of. Claude Code makes one of
/// those that wait at the same time, with a line break between them, or two after the text of one with a picture. A
/// picture without text can't be told from nothing, so there it only counts between two others. Only for messages from
/// before they had ids.
pub fn made_of(given: &str, sent: &[&str]) -> Range<usize> {
    let run = |from: usize| {
        if sent[from].is_empty() && !given.is_empty() {
            return None;
        }
        let mut rest = given;
        for (i, text) in sent.iter().enumerate().skip(from) {
            let more = || rest.strip_prefix('\n').filter(|_| i > from);
            let after = rest.strip_prefix(text);
            let after = after.or_else(|| more()?.strip_prefix(text))?;
            if after.is_empty() {
                return Some(from..i + 1);
            }
            rest = match text.is_empty() {
                true => after,
                false => after.strip_prefix('\n')?,
            };
        }
        None
    };
    // A command is always by itself, and its parts are written down without the space around them.
    let command =
        |text: &&str| text.starts_with('/') && text.split_whitespace().eq(given.split_whitespace());
    let command = || sent.iter().position(command).map(|i| i..i + 1);
    (0..sent.len())
        .find_map(run)
        .or_else(command)
        .unwrap_or(0..0)
}

/// What the conversation has cost in the first `length` bytes of its transcript, in millionths of a dollar. Claude Code
/// writes it when a process ends by itself, and the next process counts on from the last that was written.
pub fn cost_in(transcript: &Path, length: u64) -> std::io::Result<u64> {
    let mut file = std::fs::File::open(transcript)?;
    let mut left = length.min(file.metadata()?.len());
    let last = left.saturating_sub(MOST);
    // The end of a line that begins in an earlier piece.
    let mut rest = vec![];
    while left > last {
        let from = left.saturating_sub(PIECE);
        file.seek(SeekFrom::Start(from))?;
        let mut piece = vec![];
        (&mut file).take(left - from).read_to_end(&mut piece)?;
        piece.append(&mut rest);
        let begins = match piece.iter().position(|b| *b == b'\n') {
            _ if from == 0 => 0,
            Some(at) => at + 1,
            // Much longer than what is looked for, and without its end it can't be taken for it.
            None => piece.len(),
        };
        let found = piece[begins..].split(|b| *b == b'\n').rev().find_map(cost);
        if let Some(found) = found {
            return Ok(found);
        }
        if begins < piece.len() {
            piece.truncate(begins);
            rest = piece;
        }
        left = from;
    }
    match left {
        0 => Ok(0),
        _ => Err(std::io::Error::other("the cost isn't near the end")),
    }
}

/// How much of a transcript is read at a time, and at most. It is near the end, unless later processes were killed.
const PIECE: u64 = 256 * 1024;
const MOST: u64 = 64 * 1024 * 1024;

fn cost(line: &[u8]) -> Option<u64> {
    // Most lines are something else, and reading them takes longer.
    let short = line.len() < 64 * 1024;
    if !short || !line.windows(12).any(|w| w == b"\"cost-state\"") {
        return None;
    }
    let v: Value = serde_json::from_slice(line).ok()?;
    let is = v["type"] == "cost-state";
    millionths(&v["totalCostUSD"]).filter(|_| is)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_cost_counts() {
        let file = std::env::temp_dir().join(format!("cost-{}.jsonl", std::process::id()));
        // Claude Code 2.1.358 has the type first, which needn't stay so.
        let cost =
            |n: &str| format!(r#"{{"sessionId":"x","totalCostUSD":{n},"type":"cost-state"}}"#);
        let said =
            r#"{"type":"user","message":{"role":"user","content":"\"type\":\"cost-state\""}}"#;
        let long = format!(r#"{{"type":"user","message":"{}"}}"#, "å".repeat(200_000));
        let first = [&cost("0.5"), said, ""].join("\n");
        std::fs::write(
            &file,
            [&first, &cost("0.75"), "\n", &long, "\n", said].concat(),
        )
        .unwrap();
        assert_eq!(cost_in(&file, u64::MAX).unwrap(), 750_000);
        assert_eq!(cost_in(&file, first.len() as u64).unwrap(), 500_000);
        assert_eq!(cost_in(&file, 0).unwrap(), 0);
        // Wherever the pieces meet.
        for n in PIECE as usize - 90..PIECE as usize + 10 {
            let after = format!("\n{}", "x".repeat(n));
            std::fs::write(&file, format!("{first}{}{after}", cost("0.75"))).unwrap();
            assert_eq!(cost_in(&file, u64::MAX).unwrap(), 750_000, "{n}");
        }
        // A line that takes several pieces.
        let long = "x".repeat(3 * PIECE as usize);
        std::fs::write(&file, [&first, &long, "\n", said].concat()).unwrap();
        assert_eq!(cost_in(&file, u64::MAX).unwrap(), 500_000);
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn messages_that_waited_together_are_found_in_one() {
        // As Claude Code 2.1.358 joined them, with the text blocks as `messages_given` gives them.
        for (given, sent, found) in [
            ("one", &["one"][..], 0..1),
            ("one \n\n\ntwo\nthree", &["one \n\n", "two", "three"], 0..3),
            (
                "two\nthree",
                &["one", "/cmd x", "two", "three", "four"],
                2..4,
            ),
            ("one\none", &["one", "one", "one"], 0..2),
            ("/cmd x", &["one", "/cmd  x "], 1..2),
            // Pictures.
            ("with picture\n\ntwo", &["with picture", "two"], 0..2),
            ("with picture\n\n\ntwo", &["with picture", "\ntwo"], 0..2),
            ("one\nwith picture", &["one", "with picture"], 0..2),
            ("one\ntwo", &["one", "", "two"], 0..3),
            ("two", &["", "two"], 1..2),
            ("", &[""], 0..1),
            // A line of a longer message is no message.
            ("yes\ngo\nnow", &["go"], 0..0),
            ("yes\ngo", &["go"], 0..0),
            ("go\nnow", &["go"], 0..0),
            ("\ngo", &["go"], 0..0),
            ("one\nthree", &["one", "two", "three"], 0..0),
            ("one", &[], 0..0),
        ] {
            assert_eq!(made_of(given, sent), found, "{given:?} {sent:?}");
        }
    }

    #[test]
    fn messages_are_known_by_their_ids() {
        let file = std::env::temp_dir().join(format!("ids-{}.jsonl", std::process::id()));
        // As Claude Code 2.1.358 writes them.
        let lines = [
            r#"{"type":"queue-operation","operation":"enqueue","content":"x"}"#,
            r#"{"type":"user","uuid":"c","mergedSendUuids":["a","b"],"message":{"role":"user","content":"x\ny\nz"}}"#,
            r#"{"type":"queue-operation","operation":"remove","commandUuid":"not yet","content":"x"}"#,
            r#"{"type":"attachment","uuid":"own","attachment":{"type":"queued_command","source_uuid":"d","prompt":"x"}}"#,
            r#"{"type":"assistant","uuid":"answer","message":{"role":"assistant","content":[]}}"#,
            r#"{"type":"user","uui"#,
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        let ids = ids_given(&file).unwrap();
        assert_eq!(ids, ["a", "b", "c", "d"].map(String::from).into());
        std::fs::remove_file(file).unwrap();
    }

    #[test]
    fn a_message_that_only_waited_was_not_given() {
        let file = std::env::temp_dir().join(format!("given-{}.jsonl", std::process::id()));
        // As Claude Code 2.1.358 writes them.
        let lines = [
            r#"{"type":"queue-operation","operation":"enqueue","content":"first"}"#,
            r#"{"type":"user","message":{"role":"user","content":"first"}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"tool_result","content":"x"}]}}"#,
            r#"{"type":"attachment","attachment":{"type":"queued_command","prompt":"in between"}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"image"},{"type":"text","text":"look"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":[{"type":"image"}]}}"#,
            r#"{"type":"user","message":{"role":"user","content":"<command-message>greet</command-message>\n<command-name>/greet</command-name>\n<command-args>Bo</command-args>"}}"#,
            r#"{"type":"queue-operation","operation":"enqueue","content":"waited"}"#,
            r#"{"type":"user","mess"#,
        ];
        std::fs::write(&file, lines.join("\n")).unwrap();
        let given = messages_given(&file).unwrap();
        assert_eq!(given, ["first", "in between", "look", "", "/greet Bo"]);
        std::fs::remove_file(file).unwrap();
    }
}
