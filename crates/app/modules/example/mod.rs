//! The smallest module that uses everything a module can: squares instead of dots, and a line that counts the sessions and
//! what waits for the person.
//! CI builds it, so that a change to the app can't break modules without anybody noticing.
use crate::modules::{Happening, Module, waits};
use crate::{App, Example};
use hub_core::session::Session;
use slint::{ComponentHandle, Weak};
use std::collections::HashMap;
use std::path::Path;

pub fn all(app: &App, _data: &Path, is_on: &dyn Fn(&str) -> bool) -> Vec<Box<dyn Module>> {
    let mut all: Vec<Box<dyn Module>> = vec![];
    if is_on("example") {
        all.push(Box::new(Squares {
            app: app.as_weak(),
            known: 0,
            started: 0,
            waits: HashMap::new(),
        }));
    }
    all
}

struct Squares {
    app: Weak<App>,
    known: usize,
    started: usize,
    /// What each session waits for, and since when.
    waits: HashMap<String, Vec<(String, u64)>>,
}

impl Module for Squares {
    fn draws_marks(&self) -> bool {
        true
    }

    fn hear(&mut self, what: &Happening) {
        match what {
            Happening::Connected => {
                (self.known, self.started) = (0, 0);
                self.waits.clear();
            }
            Happening::Known(s) => {
                self.known += 1;
                self.wait_for(s);
            }
            Happening::Started(s) => {
                self.started += 1;
                self.wait_for(s);
            }
            Happening::Changed { now, .. } => self.wait_for(now),
            _ => return,
        }
        let waiting = self.waits.values().flatten().count();
        let line = format!("{} sessions, {} new", self.known, self.started);
        self.show(&format!("{line}, {waiting} waiting"), waiting);
    }
}

impl Squares {
    fn wait_for(&mut self, s: &Session) {
        self.waits.insert(s.id.clone(), waits(s));
    }

    fn show(&self, line: &str, waiting: usize) {
        if let Some(app) = self.app.upgrade() {
            let example = app.global::<Example>();
            example.set_line(line.into());
            example.set_waiting(waiting as i32);
        }
    }
}

/// Also when it is dropped for a panic: nothing of it stays in the window.
impl Drop for Squares {
    fn drop(&mut self) {
        self.show("", 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionRow;
    use crate::modules::without_screen;
    use slint::VecModel;
    use slint::platform::WindowEvent::WindowActiveChanged;
    use slint::platform::duration_until_next_timer_update;
    use std::rc::Rc;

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

    #[test]
    fn it_counts_what_waits() {
        let (app, _) = without_screen();
        let mut squares = Squares {
            app: app.as_weak(),
            known: 0,
            started: 0,
            waits: HashMap::new(),
        };
        let session = |needs| -> Session {
            let session = serde_json::json!({
                "id": "a", "name": "a", "role": "delivery", "folder": "", "state": "waiting",
                "setup": {"model": "sonnet", "mode": "manual"}, "needs": needs,
            });
            serde_json::from_value(session).unwrap()
        };
        let need =
            serde_json::json!([{"id": "n", "tool": "Bash", "input": {}, "asked": 7_000_000}]);
        let (asks, calm) = (session(need), session(serde_json::json!([])));
        let line = || app.global::<Example>().get_line();
        squares.hear(&Happening::Known(&asks));
        assert_eq!(line(), "1 sessions, 0 new, 1 waiting");
        squares.hear(&Happening::Changed {
            before: &asks,
            now: &calm,
        });
        assert_eq!(line(), "1 sessions, 0 new, 0 waiting");
    }

    /// The height of `Side` depends on the rows, which share the column with it. This draws it, so a loop would show.
    #[test]
    fn many_rows_leave_it_less_room() {
        let (app, pass) = without_screen();
        app.window().set_size(slint::PhysicalSize::new(1200, 700));
        app.global::<Example>().set_line("Hello".into());
        // Where its light is, counted from below.
        let light = |rows| {
            let rows = vec![SessionRow::default(); rows];
            app.set_sessions(Rc::new(VecModel::from(rows)).into());
            pass(100);
            let picture = app.window().take_snapshot().unwrap();
            let (wide, all) = (picture.width() as usize, picture.as_slice());
            let lit = |y: &usize| {
                let p = all[y * wide + 10];
                (p.r, p.g, p.b) == (0x9c, 0xc3, 0xff)
            };
            700 - (0..700).find(lit).unwrap()
        };
        let few = light(2);
        // It is in the middle, so 20 pixels less for `Side` move it by 10.
        assert_eq!(few - light(20), 10);
        assert_eq!(light(2), few);
    }
}
