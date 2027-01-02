//! Shared by the hub and the window. Nothing here starts a process or draws anything.
pub mod account;
pub mod asked;
pub mod claude;
pub mod commands;
pub mod conversation;
pub mod delivery;
pub mod failure;
pub mod figures;
pub mod markdown;
pub mod notes;
pub mod passed;
pub mod paths;
pub mod pictures;
pub mod plan;
pub mod pull;
pub mod question;
pub mod sandbox;
pub mod search;
pub mod session;
pub mod settings;
pub mod slack;
pub mod steps;
pub mod untold;
pub mod used;
pub mod wire;

/// A number or a text, on one line.
pub(crate) fn line(v: &serde_json::Value, most: usize) -> String {
    let text = match v {
        serde_json::Value::Number(n) => n.to_string(),
        _ => v.as_str().unwrap_or("").into(),
    };
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.chars().take(most).collect()
}

/// The same for what a person reads. One that is too long ends after a whole word, and shows that there was more.
pub(crate) fn sentence(v: &serde_json::Value, most: usize) -> String {
    shortened(line(v, usize::MAX), most)
}

/// The same with its lines, for what may be Markdown.
pub(crate) fn paragraphs(v: &serde_json::Value, most: usize) -> String {
    let lines = v.as_str().unwrap_or("").lines().map(str::trim_end);
    shortened(lines.collect::<Vec<_>>().join("\n").trim().into(), most)
}

fn shortened(all: String, most: usize) -> String {
    if all.chars().count() <= most {
        return all;
    }
    let cut: String = all.chars().take(most - 1).collect();
    let end = match all[cut.len()..].starts_with([' ', '\n']) {
        true => cut.len(),
        // A long link is no word to take away as a whole.
        false => cut
            .rfind([' ', '\n'])
            .filter(|at| cut[*at..].chars().count() <= 30)
            .unwrap_or(cut.len()),
    };
    format!("{}…", &cut[..end])
}
