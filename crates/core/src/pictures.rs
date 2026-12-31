//! The pictures that the person has pasted. The window writes them, and messages only hold their names, so a message
//! that is passed on takes them along without a copy.
use crate::paths::data_dir;
use std::path::{Path, PathBuf};

/// What Claude takes, by the ending of the name.
const TYPES: [(&str, &str); 4] = [
    ("png", "image/png"),
    ("jpg", "image/jpeg"),
    ("gif", "image/gif"),
    ("webp", "image/webp"),
];

pub fn folder_in(data: &Path) -> PathBuf {
    data.join("pictures")
}

pub fn folder() -> PathBuf {
    folder_in(&data_dir())
}

/// Its type, or `None` for what isn't the name of a picture. Names come from files that others could have changed, and
/// must not lead out of the folder.
pub fn type_of(name: &str) -> Option<&'static str> {
    let (id, ending) = name.split_once('.')?;
    let fits = |c: char| c.is_ascii_hexdigit() || c == '-';
    let (_, kind) = TYPES.iter().find(|(e, _)| *e == ending)?;
    (!id.is_empty() && id.chars().all(fits)).then_some(kind)
}

/// The file with a small copy of it, for the window.
pub fn small(name: &str) -> String {
    let id = name.split('.').next().unwrap_or(name);
    format!("{id}.small.png")
}

/// `a picture`, `2 pictures`
pub fn count(n: usize) -> String {
    match n {
        1 => "a picture".into(),
        n => format!("{n} pictures"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_of_pictures() {
        assert_eq!(type_of("0a-1b.jpg"), Some("image/jpeg"));
        assert_eq!(small("0a-1b.jpg"), "0a-1b.small.png");
        for no in [
            "",
            ".png",
            "a.exe",
            "../a.png",
            "a/b.png",
            "C:a.png",
            "a.small.png",
            "a",
        ] {
            assert_eq!(type_of(no), None, "{no}");
        }
    }
}
