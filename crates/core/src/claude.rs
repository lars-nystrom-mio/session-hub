//! Finding Claude Code and the transcripts it writes.
use crate::conversation::{as_typed, said_in};
use crate::paths::home;
use crate::used::millionths;
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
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

fn find_on_path(names: &[&str]) -> Option<PathBuf> {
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
