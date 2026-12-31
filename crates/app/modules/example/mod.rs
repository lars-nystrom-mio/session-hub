//! The smallest module that uses everything a module can: squares instead of dots, and a line that counts the sessions.
//! CI builds it, so that a change to the app can't break modules without anybody noticing.
use crate::modules::{Happening, Module};
use crate::{App, Example};
use slint::{ComponentHandle, Weak};
use std::path::Path;

pub fn all(app: &App, _data: &Path, is_on: &dyn Fn(&str) -> bool) -> Vec<Box<dyn Module>> {
    let mut all: Vec<Box<dyn Module>> = vec![];
    if is_on("example") {
        all.push(Box::new(Squares {
            app: app.as_weak(),
            known: 0,
            started: 0,
        }));
    }
    all
}

struct Squares {
    app: Weak<App>,
    known: usize,
    started: usize,
}

impl Module for Squares {
    fn draws_marks(&self) -> bool {
        true
    }

    fn hear(&mut self, what: &Happening) {
        match what {
            Happening::Connected => (self.known, self.started) = (0, 0),
            Happening::Known(_) => self.known += 1,
            Happening::Started(_) => self.started += 1,
            _ => return,
        }
        self.show(&format!("{} sessions, {} new", self.known, self.started));
    }
}

impl Squares {
    fn show(&self, line: &str) {
        if let Some(app) = self.app.upgrade() {
            app.global::<Example>().set_line(line.into());
        }
    }
}

/// Also when it is dropped for a panic: nothing of it stays in the window.
impl Drop for Squares {
    fn drop(&mut self) {
        self.show("");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::modules::without_screen;
    use slint::platform::WindowEvent::WindowActiveChanged;
    use slint::platform::duration_until_next_timer_update;

    #[test]
    fn nothing_moves_when_the_window_is_not_in_front() {
        let (app, pass) = without_screen();
        app.global::<Example>().set_line("1 sessions, 0 new".into());
        let in_front = |is| app.window().dispatch_event(WindowActiveChanged(is));
        let moves = || {
            // Longer than what the app itself waits for when it starts.
            pass(500);
            duration_until_next_timer_update().is_some()
        };
        assert!(!moves());
        in_front(true);
        assert!(moves());
        in_front(false);
        assert!(!moves());
    }
}
