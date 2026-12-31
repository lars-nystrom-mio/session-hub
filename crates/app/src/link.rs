//! Opening links from a conversation in the browser, and pictures.
use hub_core::pictures::{folder, type_of};
use std::ffi::OsStr;
use std::process::Command;

pub fn open(url: &str) {
    if is_web(url) {
        show(OsStr::new(url));
    }
}

/// Open one of the person's own pictures in the program that Windows has for it.
pub fn open_picture(name: &str) {
    if type_of(name).is_some() {
        show(folder().join(name).as_os_str());
    }
}

fn show(what: &OsStr) {
    let mut c = if cfg!(windows) {
        // Not `cmd /c start`, which would read an & in the address as a new command.
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    let _ = c.arg(what).spawn();
}

/// A conversation can hold text from anywhere, so nothing but web pages is opened.
fn is_web(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_web_pages() {
        assert!(super::is_web("https://a.b/c?d&e"));
        for no in [
            "file:///c:/x.exe",
            "C:\\x.exe",
            "ms-settings:",
            "",
            "--help",
        ] {
            assert!(!super::is_web(no), "{no}");
        }
    }
}
