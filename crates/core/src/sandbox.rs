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

/// Whether the person is asked for permission by a session in a sandbox. Questions come all the same. It means nothing for
/// one on this PC, which always goes by its mode.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Asks {
    /// Only the sandbox limits what it does.
    #[default]
    Never,
    /// As its mode says.
    AsChosen,
}

impl Asks {
    pub fn never(&self) -> bool {
        *self == Asks::Never
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Fits {
    /// The one with a clone of the repository, by name.
    One(String),
    /// The person can make one for the repository with its top here: as its file says, or under a name that is free.
    Nothing {
        top: PathBuf,
        name: String,
        #[serde(default)]
        has_file: bool,
    },
    /// The folder isn't in a git repository, or isn't there.
    NoRepository,
    /// This one works in the person's own files.
    NoClone(String),
    /// This one has a clone, but something else there can reach the person's own files, or isn't known.
    Unsafe(String),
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

/// What a repository can have to say how its sandbox is made. The hub only looks if it is there.
pub const ITS_FILE: &str = "sbxenv.yaml";

/// Wherever the person is told to make a sandbox again.
pub const WHAT_IS_LOST: &str =
    "If you remove a sandbox to make it again, what is only in it is lost.";

/// What to run in a terminal to make a sandbox for the repository with its top here: from its file when it has one, and
/// otherwise with this name.
pub fn how_to_make(top: &Path, name: &str, has_file: bool) -> String {
    let path = top.display().to_string();
    let plain = |c: char| c.is_alphanumeric() || "\\/:._-".contains(c);
    let path = match path {
        // PowerShell looks for something to put in place of these between double quotes.
        p if p.contains(['$', '`']) => format!("'{}'", p.replace('\'', "''")),
        p if p.chars().all(plain) => p,
        p => format!("\"{p}\""),
    };
    match has_file {
        // It gets a clone also when the file doesn't ask for one.
        true => format!("sbx env run --clone {path}"),
        false => format!("sbx create --clone --name {name} claude {path}"),
    }
}

/// A name for the sandbox of this repository that sbx takes, and that isn't one of `taken`: 2 to 63 letters, digits and
/// hyphens, with a letter or digit at both ends.
pub fn free_name(top: &Path, taken: &[String]) -> String {
    let name = top.file_name().unwrap_or_default().to_string_lossy();
    let fits = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    // With room for a number.
    let name: String = name.chars().map(fits).take(58).collect();
    let name = match name.trim_matches('-') {
        n if n.len() < 2 => "repository",
        n => n,
    };
    let is_free = |n: &String| !taken.iter().any(|t| t.eq_ignore_ascii_case(n));
    let more = (2..).map(|n| format!("{name}-{n}"));
    let mut all = std::iter::once(name.to_string()).chain(more);
    all.find(is_free).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_that_can_be_pasted() {
        for (top, path) in [
            ("/work/web-shop", "/work/web-shop"),
            ("/work/å", "/work/å"),
            ("/my work/(old)", "\"/my work/(old)\""),
            ("/work/it's $5", "'/work/it''s $5'"),
        ] {
            let command = how_to_make(Path::new(top), "one", false);
            assert_eq!(
                command,
                format!("sbx create --clone --name one claude {path}")
            );
            let command = how_to_make(Path::new(top), "one", true);
            assert_eq!(command, format!("sbx env run --clone {path}"));
        }
    }

    #[test]
    fn a_name_that_is_free() {
        let taken = ["Shop".to_string(), "shop-2".into()];
        for (top, name) in [
            ("/work/web-shop", "web-shop"),
            ("/work/Shop.Api (old)", "Shop-Api--old"),
            ("/work/å", "repository"),
            ("/work/shop", "shop-3"),
        ] {
            assert_eq!(free_name(Path::new(top), &taken), name);
        }
        let long = free_name(Path::new(&"a".repeat(90)), &["a".repeat(58)]);
        assert_eq!(long, format!("{}-2", "a".repeat(58)));
    }
}
