//! Which Docker sandbox deliveries for a repository can run in. The person makes the sandboxes, and sbx on the PC says
//! what each of them has.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Where the person wants deliveries to run. `Place` is where a session does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Where {
    #[default]
    ThisPc,
    /// In the sandbox of the repository that they work in.
    Sandbox,
}

impl Where {
    pub fn is_this_pc(&self) -> bool {
        *self == Where::ThisPc
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fits {
    /// The one with a clone of the repository, by name.
    One(String),
    Nothing,
    /// This one works in the person's own files.
    NoClone(String),
    /// More than one has a clone, so it isn't known which the person means.
    Several(Vec<String>),
    /// sbx gave no answer.
    Unknown,
}

/// What was found for one of the folders that were asked about.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub folder: PathBuf,
    pub fits: Fits,
}

/// What to run in a terminal to make a sandbox for a repository.
pub fn how_to_make(folder: &Path) -> String {
    let path = folder.display().to_string();
    let path = match path.contains(|c: char| c.is_whitespace() || "&()'`;,".contains(c)) {
        true => format!("\"{path}\""),
        false => path,
    };
    format!(
        "sbx create --clone --name {} claude {path}",
        name_for(folder)
    )
}

/// A name that sbx takes: 2 to 63 letters, digits and hyphens, with a letter or digit at both ends.
fn name_for(folder: &Path) -> String {
    let name = folder.file_name().unwrap_or_default().to_string_lossy();
    let fits = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    let name: String = name.chars().map(fits).take(63).collect();
    match name.trim_matches('-') {
        n if n.len() < 2 => "repository".into(),
        n => n.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_can_be_pasted() {
        for (folder, command) in [
            (
                "/work/web-shop",
                "sbx create --clone --name web-shop claude /work/web-shop",
            ),
            (
                "/my work/Shop.Api (old)",
                "sbx create --clone --name Shop-Api--old claude \"/my work/Shop.Api (old)\"",
            ),
            (
                "/work/å",
                "sbx create --clone --name repository claude /work/å",
            ),
        ] {
            assert_eq!(how_to_make(Path::new(folder)), command);
        }
    }
}
