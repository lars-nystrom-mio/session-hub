#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! The program. So far it opens a window that says whether Claude Code was found.
//! `session-hub --samples [name]` shows made-up conversations instead, for working on the window.
mod color;
mod feed;
mod link;
mod markdown;
mod rows;
mod samples;
mod words;

use hub_core::claude::claude_path;
use hub_core::conversation::{Item, Kind};
use hub_core::session::State;
use rows::Conversation;
use samples::Sample;
use slint::{ModelRc, VecModel};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

slint::include_modules!();

fn main() -> Result<(), slint::PlatformError> {
    let app = App::new()?;
    if !cfg!(windows) {
        app.global::<Look>().set_mono("DejaVu Sans Mono".into());
    }
    app.set_version(env!("CARGO_PKG_VERSION").into());
    app.set_claude(match claude_path() {
        Some(p) => format!("Claude Code: {}", p.display()).into(),
        None => "Claude Code was not found on PATH.".into(),
    });
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some("--samples") {
        show_samples(&app, args.next());
    }
    app.run()
}

fn show_samples(app: &App, name: Option<String>) {
    let all = Rc::new(samples::samples());
    let rows: Vec<SessionRow> = all.iter().map(session_row).collect();
    app.set_sessions(ModelRc::new(VecModel::from(rows)));
    let shown = Rc::new(RefCell::new(Rc::new(Conversation::default())));
    let writer = Rc::new(slint::Timer::default());
    let weak = app.as_weak();
    let choose = {
        let shown = shown.clone();
        move |i: i32| {
            let (Some(app), Some(s)) = (weak.upgrade(), all.get(i as usize)) else {
                return;
            };
            let c = Rc::new(Conversation::default());
            c.replace(s.items.clone(), "");
            c.set_working(s.session.state == State::Working);
            app.set_selected(i);
            app.set_rows(c.clone().into());
            app.invoke_show_end();
            write_slowly(&app, &writer, c.clone(), s.writing);
            shown.replace(c);
        }
    };
    let first = index_of(app, name.as_deref());
    choose(first);
    app.on_choose(choose);
    app.on_toggle({
        let shown = shown.clone();
        move |row| shown.borrow().toggle(row as usize)
    });
    app.on_text_to_copy(move |row, whole| {
        let text = shown.borrow().text_to_copy(row as usize, whole);
        text.into()
    });
    app.on_link(|url| link::open(&url));
}

/// Add the text a word at a time, as it comes from Claude Code.
fn write_slowly(app: &App, timer: &Rc<slint::Timer>, c: Rc<Conversation>, text: &'static str) {
    timer.stop();
    if text.is_empty() {
        return;
    }
    let weak = app.as_weak();
    let stop = timer.clone();
    let words = RefCell::new(text.split_inclusive(' '));
    let each = Duration::from_millis(60);
    timer.start(slint::TimerMode::Repeated, each, move || {
        match words.borrow_mut().next() {
            Some(word) => c.write(word),
            None => {
                c.add(vec![Item::new(Kind::Assistant, "", text)]);
                stop.stop();
            }
        }
        if let Some(app) = weak.upgrade() {
            app.invoke_grew();
        }
    });
}

/// The session with this name, or the first one.
fn index_of(app: &App, name: Option<&str>) -> i32 {
    use slint::Model;
    let at = app
        .get_sessions()
        .iter()
        .position(|s| Some(s.name.as_str()) == name);
    at.unwrap_or(0) as i32
}

fn session_row(s: &Sample) -> SessionRow {
    SessionRow {
        name: s.session.name.as_str().into(),
        about: format!("{:?}, {:?}", s.session.role, s.session.state).into(),
        child: s.session.parent.is_some(),
    }
}
