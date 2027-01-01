//! Tells the modules that are built in what happens, so that they can show it in their own way. `modules/README.md` says
//! how to write one, and what it can't do.
//!
//! Everything here runs on the window's own thread.
use crate::{App, RowHeight, Slots, built_in};
use hub::client::Event;
use hub_core::asked::asked_by;
use hub_core::session::{Reported, Session, Update};
use hub_core::wire::{Answer, Request};
use slint::private_unstable_api::re_exports::WindowInner;
use slint::{ComponentHandle, Model, ModelExt, Weak};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;

/// What a module hears.
#[allow(dead_code)] // without modules nobody reads it
pub enum Happening<'a> {
    /// Forget all sessions. Those that there are come again, as `Known`.
    Connected,
    /// The hub is gone. The window tries to connect again.
    Lost,
    /// A session that was there when the window connected.
    Known(&'a Session),
    /// A new session.
    Started(&'a Session),
    /// Its state, what it needs or something else, but not its conversation.
    Changed {
        before: &'a Session,
        now: &'a Session,
    },
    /// A session has reported, and its `reported` says what. `Changed` comes right after.
    Reported(&'a Session),
    /// The person sent a message.
    Wrote,
    /// The person answered a question or a permission request, or gave a plan their go.
    Answered { refused: bool },
    /// The person ended the hub, and the window closes.
    Ending,
}

pub trait Module {
    /// Called on the window's thread, so the window stands still until it returns. After a panic the module is dropped.
    fn hear(&mut self, what: &Happening);

    /// Its `Mark` takes the place of the sessions' dots. Asked once at the start, and when another module is dropped.
    fn draws_marks(&self) -> bool {
        false
    }

    /// Its `Over` is drawn over the list. Asked when `draws_marks` is.
    fn draws_over(&self) -> bool {
        false
    }

    /// Its `OnRow` is drawn on each row of the list. Asked when `draws_marks` is.
    fn draws_on_rows(&self) -> bool {
        false
    }
}

/// What the session waits for the person with, the oldest first: an id for each, and when it was asked, in seconds since 1970.
/// That is 0 when an older hub doesn't say. The rules are those of "Needs you". Only the window knows, though, whether an
/// orchestrator is put away, and then it leaves out what its sessions wait for.
#[allow(dead_code)] // without modules nobody asks
pub fn waits(session: &Session) -> Vec<(String, u64)> {
    let all = asked_by(session).into_iter();
    all.map(|a| (a.id(session), a.since() / 1_000_000))
        .collect()
}

/// What to tell, kept until the window has had its turn.
#[derive(Debug, PartialEq)]
pub enum News {
    Connected,
    Lost,
    Session(Box<Session>),
    All,
    Wrote,
    Answered { refused: bool },
    Ending,
}

#[derive(Default)]
struct Host {
    app: Weak<App>,
    modules: Vec<Box<dyn Module>>,
    sessions: Vec<Session>,
    /// The hub has sent every session that it had. An older hub never says so, and then all of them count as known.
    has_all: bool,
}

thread_local! {
    static HOST: RefCell<Host> = RefCell::default();
}

/// Start the modules that `modules.json` in the folder `data` switches on, as in `{"garden": true}`. Being built in is not enough.
pub fn open(app: &App, data: &Path) {
    let on = switched_on(data);
    start(app, data, &|name| on.iter().any(|o| o == name));
}

/// Start every module, for the samples and the tests.
pub fn open_all(app: &App, data: &Path) {
    start(app, data, &|_| true);
}

fn start(app: &App, data: &Path, is_on: &dyn Fn(&str) -> bool) {
    answer_in_front(app);
    answer_rows_height(app);
    let all = catch_unwind(AssertUnwindSafe(|| built_in::all(app, data, is_on)));
    HOST.with_borrow_mut(|h| {
        h.app = app.as_weak();
        h.modules = all.unwrap_or_default();
        h.show_parts();
    });
}

/// For `Slots.in-front`. Call it before a module starts, since an answer that comes later isn't noticed.
///
/// What it reads are properties in Slint, so Slint asks again when one of them has changed, and only if something uses the
/// answer. Slint 1.19 has no public way to ask whether a window is active, so `WindowInner` is from its private API, which
/// may change in any version. If this stops building, look for a public way first, and then for where `active` has gone.
/// Keep it here: modules use `Slots.in-front`, so that a new version of Slint breaks our build and not theirs.
fn answer_in_front(app: &App) {
    let weak = app.as_weak();
    app.global::<Slots>().on_ask_in_front(move || {
        weak.upgrade().is_some_and(|app| {
            let window = app.window();
            WindowInner::from_pub(window).active() && !window.is_minimized()
        })
    });
}

/// For `Slots.rows-height`. Slint asks again when a row has come, gone or changed, since the rows are read the way that a
/// property is, and only if something uses the answer.
fn answer_rows_height(app: &App) {
    let weak = app.as_weak();
    app.global::<Slots>().on_ask_rows_height(move || {
        let Some(app) = weak.upgrade() else {
            return 0.0;
        };
        let rows = app.get_sessions();
        rows.model_tracker().track_row_count_changes();
        let all = (0..rows.row_count()).filter_map(|i| rows.row_data_tracked(i));
        let height = app.global::<RowHeight>();
        all.map(|r| height.invoke_of(r)).sum()
    });
}

/// None when the file is missing or broken. A module may have a setting of its own there, which switches it on as `true` does.
fn switched_on(data: &Path) -> Vec<String> {
    let text = std::fs::read(data.join("modules.json")).unwrap_or_default();
    // Windows PowerShell begins a file in UTF-8 with this.
    let text = text.strip_prefix(b"\xef\xbb\xbf").unwrap_or(&text);
    let all: serde_json::Map<_, _> = serde_json::from_slice(text).unwrap_or_default();
    let on = all
        .into_iter()
        .filter(|(_, on)| *on != false && !on.is_null());
    on.map(|(name, _)| name).collect()
}

/// What modules should hear about this. Nothing is copied when there are none.
pub fn news_of(e: &Event) -> Option<News> {
    if HOST.with_borrow(|h| h.modules.is_empty()) {
        return None;
    }
    from_hub(e)
}

fn from_hub(e: &Event) -> Option<News> {
    match e {
        Event::Connected(_) => Some(News::Connected),
        Event::Lost => Some(News::Lost),
        Event::Update(Update::Whole { session, .. } | Update::Changed { session }) => {
            Some(News::Session(Box::new(session.clone())))
        }
        Event::Update(Update::All) => Some(News::All),
        Event::Update(Update::Ending) => Some(News::Ending),
        Event::Update(_) => None,
    }
}

/// What modules should hear when the person asks the hub for this.
pub fn news_in(r: &Request) -> Option<News> {
    match r {
        Request::Send { .. } => Some(News::Wrote),
        Request::Answer { answer, .. } => Some(News::Answered {
            refused: *answer == Answer::Refuse,
        }),
        Request::Go { .. } => Some(News::Answered { refused: false }),
        _ => None,
    }
}

pub fn tell(news: Option<News>) {
    if let Some(news) = news {
        HOST.with_borrow_mut(|h| h.take(news));
    }
}

/// When the window is done with what it is doing.
pub fn tell_later(news: Option<News>) {
    if news.is_some() {
        // It only fails when the window is closing.
        let _ = slint::invoke_from_event_loop(|| tell(news));
    }
}

impl Host {
    fn take(&mut self, news: News) {
        match news {
            News::Connected => {
                self.sessions.clear();
                self.has_all = false;
                self.tell(&Happening::Connected);
            }
            News::Lost => self.tell(&Happening::Lost),
            News::Session(now) => self.session(*now),
            News::All => self.has_all = true,
            News::Wrote => self.tell(&Happening::Wrote),
            News::Answered { refused } => self.tell(&Happening::Answered { refused }),
            News::Ending => self.tell(&Happening::Ending),
        }
    }

    fn session(&mut self, now: Session) {
        let Some(at) = self.sessions.iter().position(|s| s.id == now.id) else {
            self.tell(&if self.has_all {
                Happening::Started(&now)
            } else {
                Happening::Known(&now)
            });
            self.sessions.push(now);
            return;
        };
        let before = std::mem::replace(&mut self.sessions[at], now.clone());
        // That the person has seen a report makes it no new one.
        let report = |s: &Session| {
            let r = s.reported.clone()?;
            Some(Reported { seen: false, ..r })
        };
        if now.reported.is_some() && report(&before) != report(&now) {
            self.tell(&Happening::Reported(&now));
        }
        if before != now {
            let (before, now) = (&before, &now);
            self.tell(&Happening::Changed { before, now });
        }
    }

    fn tell(&mut self, what: &Happening) {
        let before = self.modules.len();
        let mut at = 0;
        while let Some(m) = self.modules.get_mut(at) {
            if catch_unwind(AssertUnwindSafe(|| m.hear(what))).is_ok() {
                at += 1;
            } else {
                let bad = self.modules.remove(at);
                // It may panic again when it cleans up after itself.
                let _ = catch_unwind(AssertUnwindSafe(|| drop(bad)));
            }
        }
        if self.modules.len() < before {
            self.show_parts();
        }
    }

    /// The dots are back when the module that drew something else is gone, and what it drew over the list is gone too.
    fn show_parts(&self) {
        if let Some(app) = self.app.upgrade() {
            let slots = app.global::<Slots>();
            let any = |draws: fn(&dyn Module) -> bool| self.modules.iter().any(|m| draws(&**m));
            slots.set_side(!self.modules.is_empty());
            slots.set_marks(any(|m| m.draws_marks()));
            slots.set_over(any(|m| m.draws_over()));
            slots.set_on_rows(any(|m| m.draws_on_rows()));
        }
    }
}

/// The app with its modules in a window that needs no screen, and what lets that many milliseconds go by. One for each test,
/// since a thread can only have one.
#[cfg(test)]
pub fn without_screen() -> (App, impl Fn(u64)) {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, RepaintBufferType};
    use slint::platform::{Platform, WindowAdapter, update_timers_and_animations};
    use std::{cell::Cell, rc::Rc, time::Duration};

    struct NoScreen(Rc<MinimalSoftwareWindow>, Rc<Cell<Duration>>);
    impl Platform for NoScreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
        fn duration_since_start(&self) -> Duration {
            self.1.get()
        }
    }
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    let time = Rc::<Cell<Duration>>::default();
    slint::platform::set_platform(Box::new(NoScreen(window, time.clone()))).unwrap();
    let app = App::new().unwrap();
    // A folder that isn't there.
    let data = std::env::temp_dir().join("session-hub-no-modules-json");
    open_all(&app, &data);
    app.show().unwrap();
    // In small steps, so that every timer has its turn.
    let pass = move |ms: u64| {
        for _ in 0..ms.div_ceil(10) {
            time.set(time.get() + Duration::from_millis(10));
            update_timers_and_animations();
        }
    };
    (app, pass)
}

/// The modules that there are panic at the next thing that they hear, which is now.
#[cfg(test)]
#[allow(dead_code)] // for modules with a test of what is left of them
pub fn all_panic() {
    struct Panics(Box<dyn Module>);
    impl Module for Panics {
        fn hear(&mut self, _: &Happening) {
            panic!("as the test wants");
        }
        fn draws_marks(&self) -> bool {
            self.0.draws_marks()
        }
        fn draws_over(&self) -> bool {
            self.0.draws_over()
        }
        fn draws_on_rows(&self) -> bool {
            self.0.draws_on_rows()
        }
    }
    HOST.with_borrow_mut(|h| {
        let all = std::mem::take(&mut h.modules).into_iter();
        h.modules = all.map(|m| Box::new(Panics(m)) as _).collect();
        h.take(News::Wrote);
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SessionRow;
    use hub_core::session::{Need, State};
    use slint::VecModel;
    use slint::platform::WindowEvent::WindowActiveChanged;
    use std::rc::Rc;

    type Heard = Rc<RefCell<Vec<String>>>;

    /// Writes down what it hears, and panics at one of them.
    struct Listener(Heard, &'static str);

    impl Module for Listener {
        fn hear(&mut self, what: &Happening) {
            let text = match what {
                Happening::Connected => "connected".into(),
                Happening::Lost => "lost".into(),
                Happening::Known(s) => format!("known {}", s.id),
                Happening::Started(s) => format!("started {}", s.id),
                Happening::Changed { before, now } => {
                    format!("{} {:?} to {:?}", now.id, before.state, now.state)
                }
                Happening::Reported(s) => {
                    format!("{} reported {}", s.id, s.reported.as_ref().unwrap().kind)
                }
                Happening::Wrote => "wrote".into(),
                Happening::Answered { refused } => format!("answered, refused {refused}"),
                Happening::Ending => "ending".into(),
            };
            assert_ne!(text, self.1);
            self.0.borrow_mut().push(text);
        }
    }

    fn listeners<const N: usize>(panic_at: [&'static str; N]) -> (Host, [Heard; N]) {
        let heard: [Heard; N] = std::array::from_fn(|_| Heard::default());
        let modules = heard.iter().zip(panic_at);
        let modules = modules.map(|(h, at)| Box::new(Listener(h.clone(), at)) as Box<dyn Module>);
        let host = Host {
            modules: modules.collect(),
            ..Host::default()
        };
        (host, heard)
    }

    fn session(id: &str) -> Session {
        let session = serde_json::json!({
            "id": id,
            "name": id,
            "role": "delivery",
            "folder": "",
            "setup": {"model": "sonnet", "mode": "manual"},
            "state": "idle",
        });
        serde_json::from_value(session).unwrap()
    }

    fn whole(id: &str) -> Event {
        Event::Update(Update::Whole {
            session: session(id),
            failed: false,
        })
    }

    fn changed(session: &Session) -> Event {
        let session = session.clone();
        Event::Update(Update::Changed { session })
    }

    fn hear(host: &mut Host, e: Event) {
        if let Some(news) = from_hub(&e) {
            host.take(news);
        }
    }

    fn heard(from: &Heard) -> Vec<String> {
        from.take()
    }

    #[test]
    fn a_new_session_differs_from_one_that_was_there() {
        let (mut host, [all]) = listeners([""]);
        for e in [
            Event::Connected("".into()),
            whole("a"),
            whole("b"),
            Event::Update(Update::All),
            whole("c"),
            // A conversation that starts afresh is sent whole again.
            whole("a"),
        ] {
            hear(&mut host, e);
        }
        assert_eq!(
            heard(&all),
            ["connected", "known a", "known b", "started c"]
        );

        for e in [
            Event::Lost,
            Event::Connected("".into()),
            whole("a"),
            whole("c"),
            Event::Update(Update::All),
            whole("d"),
        ] {
            hear(&mut host, e);
        }
        assert_eq!(
            heard(&all),
            ["lost", "connected", "known a", "known c", "started d"]
        );
    }

    #[test]
    fn with_an_older_hub_no_session_counts_as_new() {
        let (mut host, [all]) = listeners([""]);
        for e in [Event::Connected("".into()), whole("a"), whole("b")] {
            hear(&mut host, e);
        }
        assert_eq!(heard(&all), ["connected", "known a", "known b"]);
    }

    #[test]
    fn changes_and_reports() {
        let (mut host, [all]) = listeners([""]);
        let mut a = session("a");
        a.reported = Some(Reported {
            kind: "STARTED".into(),
            summary: "On it.".into(),
            ..Reported::default()
        });
        hear(&mut host, changed(&a));
        // What was reported before the window opened is no news.
        assert_eq!(heard(&all), ["known a"]);

        hear(&mut host, changed(&a));
        assert!(heard(&all).is_empty());

        a.state = State::Working;
        hear(&mut host, changed(&a));
        assert_eq!(heard(&all), ["a Idle to Working"]);

        a.reported.as_mut().unwrap().kind = "DONE".into();
        hear(&mut host, changed(&a));
        assert_eq!(heard(&all), ["a reported DONE", "a Working to Working"]);

        a.reported.as_mut().unwrap().seen = true;
        hear(&mut host, changed(&a));
        assert_eq!(heard(&all), ["a Working to Working"]);

        a.reported.as_mut().unwrap().at = 1;
        hear(&mut host, changed(&a));
        assert_eq!(heard(&all), ["a reported DONE", "a Working to Working"]);

        a.reported = None;
        hear(&mut host, changed(&a));
        assert_eq!(heard(&all), ["a Working to Working"]);

        a.needs.push(Need {
            id: "n".into(),
            tool: "Bash".into(),
            input: serde_json::Value::Null,
            asked: 0,
        });
        a.state = State::Waiting;
        hear(&mut host, changed(&a));
        hear(&mut host, Event::Update(Update::Ending));
        assert_eq!(heard(&all), ["a Working to Waiting", "ending"]);
    }

    #[test]
    fn what_the_person_does() {
        let answer = |answer| Request::Answer {
            session: "a".into(),
            need: "n".into(),
            answer,
            pictures: vec![],
        };
        let (mut host, [all]) = listeners([""]);
        for r in [
            Request::Send {
                session: "a".into(),
                text: "hi".into(),
                pictures: vec![],
            },
            answer(Answer::Allow),
            answer(Answer::Refuse),
            answer(Answer::Choose([("Which?".into(), "A".into())].into())),
            Request::Go {
                session: "a".into(),
                answers: vec![],
                pictures: vec![],
            },
        ] {
            host.take(news_in(&r).unwrap());
        }
        let (yes, no) = ("answered, refused false", "answered, refused true");
        assert_eq!(heard(&all), ["wrote", yes, no, yes, yes]);
        assert_eq!(news_in(&Request::Ping), None);
    }

    #[test]
    fn one_that_panics_is_dropped_and_the_others_go_on() {
        let (mut host, [first, bad, last]) = listeners(["", "known b", ""]);
        for e in [
            Event::Connected("".into()),
            whole("a"),
            whole("b"),
            whole("c"),
        ] {
            hear(&mut host, e);
        }
        let all = ["connected", "known a", "known b", "known c"];
        assert_eq!(heard(&first), all);
        assert_eq!(heard(&bad), all[..2]);
        assert_eq!(heard(&last), all);
        assert_eq!(host.modules.len(), 2);
    }

    #[test]
    fn one_that_panics_again_when_dropped_does_no_harm() {
        struct Twice;
        impl Module for Twice {
            fn hear(&mut self, _: &Happening) {
                panic!("once");
            }
        }
        impl Drop for Twice {
            fn drop(&mut self) {
                panic!("twice");
            }
        }
        let (mut host, [other]) = listeners([""]);
        host.modules.insert(0, Box::new(Twice));
        hear(&mut host, Event::Connected("".into()));
        assert_eq!(heard(&other), ["connected"]);
        assert_eq!(host.modules.len(), 1);
    }

    #[test]
    fn what_a_module_draws_goes_when_it_panics() {
        struct Draws(fn(&Happening));
        impl Module for Draws {
            fn hear(&mut self, what: &Happening) {
                (self.0)(what);
            }
            fn draws_over(&self) -> bool {
                true
            }
            fn draws_on_rows(&self) -> bool {
                true
            }
        }
        let (app, _) = without_screen();
        let slots = app.global::<Slots>();
        let drawn = || (slots.get_side(), slots.get_over(), slots.get_on_rows());
        let mut host = Host {
            app: app.as_weak(),
            ..Host::default()
        };
        host.show_parts();
        assert_eq!(drawn(), (false, false, false));
        host.modules.push(Box::new(Draws(|_| panic!())));
        host.show_parts();
        assert_eq!(drawn(), (true, true, true));
        host.take(News::Wrote);
        assert_eq!(drawn(), (false, false, false));
    }

    #[test]
    fn only_modules_json_switches_on() {
        let data = std::env::temp_dir().join(format!("modules-{}", std::process::id()));
        std::fs::create_dir_all(&data).unwrap();
        let file = data.join("modules.json");
        assert!(switched_on(&data).is_empty());
        for (text, on) in [
            (r#"{"garden": true, "clock": false}"#, &["garden"][..]),
            ("\u{feff}{\"garden\": true}", &["garden"]),
            ("{}", &[]),
            (r#"{"garden": true"#, &[]),
            (r#"["garden"]"#, &[]),
            (r#"{"garden": null}"#, &[]),
            (r#"{"garden": "always"}"#, &["garden"]),
        ] {
            std::fs::write(&file, text).unwrap();
            assert_eq!(switched_on(&data), on, "{text}");
        }
        std::fs::remove_dir_all(data).unwrap();
    }

    #[test]
    fn in_front_is_active_and_not_minimized() {
        let (app, _) = without_screen();
        let in_front = || app.global::<Slots>().get_in_front();
        let window = app.window();
        assert!(!in_front());
        window.dispatch_event(WindowActiveChanged(true));
        assert!(in_front());
        window.set_minimized(true);
        assert!(!in_front());
        window.set_minimized(false);
        assert!(in_front());
        window.dispatch_event(WindowActiveChanged(false));
        assert!(!in_front());
    }

    #[test]
    fn the_height_of_the_rows_follows_them() {
        let row = |child, heading| SessionRow {
            child,
            heading,
            ..SessionRow::default()
        };
        let (app, _) = without_screen();
        let height = || app.global::<Slots>().get_rows_height();
        assert_eq!(height(), 0.0);
        let rows = Rc::new(VecModel::from(vec![row(false, false), row(true, false)]));
        app.set_sessions(rows.clone().into());
        assert_eq!(height(), 65.0 + 52.0);
        rows.push(row(true, true));
        assert_eq!(height(), 65.0 + 52.0 + 37.0);
        rows.set_row_data(1, row(true, true));
        assert_eq!(height(), 65.0 + 37.0 + 37.0);
        rows.remove(0);
        assert_eq!(height(), 37.0 + 37.0);
        app.set_sessions(Rc::new(VecModel::default()).into());
        assert_eq!(height(), 0.0);
    }

    #[test]
    fn what_a_session_waits_for() {
        let mut a = session("a");
        assert_eq!(waits(&a), []);
        let need = |id: &str, asked| Need {
            id: id.into(),
            tool: "Bash".into(),
            input: serde_json::Value::Null,
            asked,
        };
        a.needs = vec![need("new", 1_800_000_060_000_000), need("old", 0)];
        a.reported = Some(Reported {
            kind: "IN_REVIEW".into(),
            at: 1_800_000_000,
            ..Reported::default()
        });
        let all = waits(&a);
        assert_eq!(all.len(), 3, "{all:?}");
        assert_eq!(all[0], ("old".into(), 0));
        assert_eq!(all[1].1, 1_800_000_000);
        assert_eq!(all[2], ("new".into(), 1_800_000_060));
    }
}
