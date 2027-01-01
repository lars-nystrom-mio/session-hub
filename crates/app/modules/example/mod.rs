//! The smallest module that uses everything a module can: squares instead of dots, a line that counts the sessions and
//! what waits for the person, short lines under the marks for what waits there, a square that falls over the list, and a
//! line on each row.
//! CI builds it, so that a change to the app can't break modules without anybody noticing.
use crate::modules::{Happening, Module, waits};
use crate::{App, Example};
use hub_core::session::Session;
use slint::{ComponentHandle, Weak};
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::rc::Rc;

/// What each session waits for, and since when. `Mark` asks for it too, so they share it.
type Waits = Rc<RefCell<HashMap<String, Vec<(String, u64)>>>>;

pub fn all(app: &App, _data: &Path, is_on: &dyn Fn(&str) -> bool) -> Vec<Box<dyn Module>> {
    let mut all: Vec<Box<dyn Module>> = vec![];
    if is_on("example") {
        all.push(Box::new(Squares::new(app)));
    }
    all
}

struct Squares {
    app: Weak<App>,
    known: usize,
    started: usize,
    waits: Waits,
}

impl Module for Squares {
    fn draws_marks(&self) -> bool {
        true
    }

    fn draws_over(&self) -> bool {
        true
    }

    fn draws_on_rows(&self) -> bool {
        true
    }

    fn hear(&mut self, what: &Happening) {
        match what {
            Happening::Connected => {
                (self.known, self.started) = (0, 0);
                self.waits.borrow_mut().clear();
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
        let waiting = self.waits.borrow().values().flatten().count();
        let line = format!("{} sessions, {} new", self.known, self.started);
        self.show(&format!("{line}, {waiting} waiting"), waiting);
    }
}

impl Squares {
    fn new(app: &App) -> Self {
        let waits = Waits::default();
        let asked = waits.clone();
        // It runs while the window is drawn, so it only looks up what is there.
        app.global::<Example>().on_waiting_in(move |session, _| {
            asked.borrow().get(session.as_str()).map_or(0, Vec::len) as i32
        });
        Self {
            app: app.as_weak(),
            known: 0,
            started: 0,
            waits,
        }
    }

    fn wait_for(&mut self, s: &Session) {
        self.waits.borrow_mut().insert(s.id.clone(), waits(s));
    }

    fn show(&self, line: &str, waiting: usize) {
        if let Some(app) = self.app.upgrade() {
            let example = app.global::<Example>();
            example.set_line(line.into());
            example.set_waiting(waiting as i32);
            example.set_changes(example.get_changes().wrapping_add(1));
        }
    }
}

/// Also when it is dropped for a panic: nothing of it stays in the window.
impl Drop for Squares {
    fn drop(&mut self) {
        self.waits.borrow_mut().clear();
        self.show("", 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionRow;
    use crate::modules::{all_panic, without_screen};
    use slint::platform::PointerEventButton::Left;
    use slint::platform::WindowEvent;
    use slint::platform::WindowEvent::WindowActiveChanged;
    use slint::platform::duration_until_next_timer_update;
    use slint::{LogicalPosition, VecModel};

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
        let (app, pass) = without_screen();
        app.window().set_size(slint::PhysicalSize::new(1200, 700));
        app.set_sessions(Rc::new(VecModel::from(vec![row("a", true)])).into());
        let mut squares = Squares::new(&app);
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
        // Whether anything of this color is in the place of the short lines: 24 pixels into the mark.
        let lit = || {
            pass(100);
            let picture = app.window().take_snapshot().unwrap();
            let wide = picture.width() as usize;
            let dim = |p: &slint::Rgba8Pixel| (p.r, p.g, p.b) == (0xa3, 0xa7, 0xae);
            let column = picture.as_slice().chunks(wide).map(|l| &l[9 + 9 + 24]);
            column.filter(|p| dim(p)).count()
        };
        let calm_height = lit();
        squares.hear(&Happening::Known(&asks));
        assert_eq!(line(), "1 sessions, 0 new, 1 waiting");
        assert_eq!(lit(), calm_height + 2);
        squares.hear(&Happening::Changed {
            before: &asks,
            now: &calm,
        });
        assert_eq!(line(), "1 sessions, 0 new, 0 waiting");
        assert_eq!(lit(), calm_height);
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

    const OVER: (u8, u8, u8) = (0xc3, 0x8f, 0xff);
    const ON_ROW: (u8, u8, u8) = (0x8f, 0xff, 0xc3);

    /// Where the color begins in this column, from above.
    fn tops(app: &App, x: usize, color: (u8, u8, u8)) -> Vec<usize> {
        let picture = app.window().take_snapshot().unwrap();
        let (wide, all) = (picture.width() as usize, picture.as_slice());
        let is = |y: usize| {
            let p = all[y * wide + x];
            (p.r, p.g, p.b) == color
        };
        let high = picture.height() as usize;
        (1..high).filter(|&y| is(y) && !is(y - 1)).collect()
    }

    fn row(id: &str, child: bool) -> SessionRow {
        SessionRow {
            id: id.into(),
            name: id.into(),
            child,
            ..SessionRow::default()
        }
    }

    /// An orchestrator with so many sessions that the list scrolls, named by their numbers.
    fn with_rows() -> (App, impl Fn(u64), Rc<VecModel<SessionRow>>) {
        let (app, pass) = without_screen();
        app.window().set_size(slint::PhysicalSize::new(1200, 700));
        app.global::<Example>().set_line("Hello".into());
        let rows = (0..20).map(|i| row(&i.to_string(), i > 0));
        let rows = Rc::new(VecModel::from(rows.collect::<Vec<_>>()));
        app.set_sessions(rows.clone().into());
        pass(100);
        (app, pass, rows)
    }

    #[test]
    fn the_mouse_goes_through_and_the_rows_keep_theirs() {
        let (app, pass, _) = with_rows();
        let chosen = Rc::new(RefCell::new(vec![]));
        let to = chosen.clone();
        app.on_choose(move |id| to.borrow_mut().push(id.to_string()));
        let over = tops(&app, 155, OVER);
        let before = tops(&app, 250, ON_ROW);
        // Both are here: the square goes from the top of the list to below the line on the first row.
        assert_eq!((over.len(), before[0]), (1, over[0] + 11));
        let position = LogicalPosition::new(155.0, before[0] as f32 + 1.0);
        let send = |e| app.window().dispatch_event(e);
        let click = || {
            send(WindowEvent::PointerMoved { position });
            send(WindowEvent::PointerPressed {
                position,
                button: Left,
            });
            pass(200);
            send(WindowEvent::PointerReleased {
                position,
                button: Left,
            });
            pass(200);
        };
        click();
        assert_eq!(chosen.take(), ["0"]);

        send(WindowEvent::PointerScrolled {
            position,
            delta_x: 0.0,
            delta_y: -80.0,
        });
        pass(1000);
        assert_eq!(tops(&app, 155, OVER), over);
        let after = tops(&app, 250, ON_ROW);
        // The first is out of view, and the others have moved together.
        let moved = before[1] - after[0];
        assert!(moved > 0);
        let same = before[1..].iter().zip(&after);
        assert!(same.clone().count() > 5);
        assert!(same.into_iter().all(|(b, a)| b - a == moved));
        click();
        assert_eq!(chosen.take(), ["1"]);
    }

    #[test]
    fn what_is_on_the_rows_follows_them() {
        let (app, pass, rows) = with_rows();
        let lines = || {
            pass(100);
            tops(&app, 250, ON_ROW)
        };
        let all = lines();
        // The first is higher, and has room above it.
        assert_eq!((all[1] - all[0], all[2] - all[1]), (54, 52));

        app.set_renaming("0".into());
        let renaming = lines();
        assert_eq!(renaming[0], all[0]);
        assert_ne!(renaming[1], all[1]);
        assert_eq!(renaming[2] - renaming[1], 52);
        app.set_renaming("".into());
        assert_eq!(lines(), all);

        // They fold into a heading, which isn't a session.
        rows.set_vec(vec![
            row("0", false),
            SessionRow {
                heading: true,
                ..row("0", true)
            },
            row("a", false),
        ]);
        assert_eq!(lines(), [all[0], all[1] + 37 + 11]);
    }

    #[test]
    fn nothing_is_left_after_a_panic() {
        let (app, pass, _) = with_rows();
        assert!(!tops(&app, 155, OVER).is_empty());
        assert!(!tops(&app, 250, ON_ROW).is_empty());
        all_panic();
        // Even if it hadn't cleaned up after itself.
        app.global::<Example>().set_line("Hello".into());
        pass(100);
        assert!(tops(&app, 155, OVER).is_empty());
        assert!(tops(&app, 250, ON_ROW).is_empty());
    }
}
