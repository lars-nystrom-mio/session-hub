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
    let length = length.min(file.metadata()?.len());
    let mut piece = 64 * 1024;
    loop {
        // It is near the end, unless later processes were killed.
        let from = length.saturating_sub(piece);
        file.seek(SeekFrom::Start(from))?;
        let mut end = vec![];
        (&mut file).take(length - from).read_to_end(&mut end)?;
        // The first line may be half of one, which isn't readable.
        let found = end.split(|b| *b == b'\n').rev().find_map(|l| {
            // Most lines are something else, and reading them takes longer.
            if !l.windows(12).any(|w| w == b"\"cost-state\"") {
                return None;
            }
            let v: Value = serde_json::from_slice(l).ok()?;
            let is = v["type"] == "cost-state";
            millionths(&v["totalCostUSD"]).filter(|_| is)
        });
        if found.is_some() || from == 0 {
            return Ok(found.unwrap_or(0));
        }
        piece *= 4;
    }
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
