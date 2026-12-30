//! Opening links from a conversation in the browser.
use std::process::Command;

pub fn open(url: &str) {
    if !is_web(url) {
        return;
    }
    let mut c = if cfg!(windows) {
        // Not `cmd /c start`, which would read an & in the address as a new command.
        let mut c = Command::new("rundll32");
        c.arg("url.dll,FileProtocolHandler");
        c
    } else {
        Command::new("xdg-open")
    };
    let _ = c.arg(url).spawn();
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
