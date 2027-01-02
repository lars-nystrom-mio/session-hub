#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! The program. Without arguments it is the window.
//!
//! - `session-hub hub` is the hub. The window starts it when none is running.
//! - `session-hub quit` ends the hub, every session in it and the open windows. Work under way goes on when a hub starts again.
//! - `session-hub heard <file>` is for Claude Code in a terminal, which tells it there when a conversation is cleared.
//! - `session-hub figures [days | first day [last day]]` prints how the work went, per version of what sessions are told.
//!   It is the last seven days unless something else is asked for. `figures.cmd` shows it in a terminal.
//! - `session-hub --samples [name]` shows made-up conversations, for working on the window. `layout/orchestrator` and
//!   the other names in `docs/design/layout-b` show the same as the mockup there. With a file name after it, the window
//!   is saved there as a picture instead. `tools/look.mjs` compares them.
mod clock;
mod color;
mod feed;
#[cfg(windows)]
mod icon;
mod kept;
mod link;
mod memory;
mod menu;
mod modules;
mod needs;
#[cfg(windows)]
mod notify;
mod picture;
mod pictures;
mod plan;
mod rows;
mod samples;
mod sandboxes;
mod settings;
mod steps;
mod window;
mod words;

use hub::client::{Client, Event, Timing, start_hub_process};
use hub::hub::{Config, Sandboxes, StartError};
use hub::roles::for_the_person;
use hub::sandbox;
use hub::server::Server;
use hub_core::claude::claude_path;
use hub_core::conversation::{Item, Kind};
use hub_core::figures::period;
use hub_core::paths::data_dir;
use hub_core::session::Update;
use hub_core::settings::Settings;
use hub_core::wire::Request;
use slint::fontique_012::fontique::Script;
use std::error::Error;
use std::sync::mpsc::channel;
use std::time::Duration;
use window::{Window, later, with};

slint::include_modules!();
// `mod built_in`, from the folder with modules that build.rs has chosen.
include!(concat!(env!("OUT_DIR"), "/built_in.rs"));

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("hub") => run_hub(),
        Some("quit") => quit_hub(),
        Some("heard") => {
            // Claude Code would show an error in the terminal, where nobody can do anything about it.
            let file = args.next().unwrap_or_default();
            let _ = hub::terminal::hear(file.as_ref(), std::io::stdin());
            Ok(())
        }
        Some("figures") => {
            let (from, to) = period(&args.collect::<Vec<_>>())?;
            print!("{}", hub::figures::summary(&data_dir(), &from, &to));
            Ok(())
        }
        Some("--samples") => show_samples(args.next(), args.next()),
        _ => show_window(),
    }
}

fn run_hub() -> Result<(), Box<dyn Error>> {
    let config = Config {
        data: data_dir(),
        claude: None,
        claude_config: None,
        program: None,
        sandboxes: sandbox::sbx_path().map(|sbx| Sandboxes {
            sbx,
            patience: sandbox::PATIENCE,
            for_sessions: None,
        }),
        idle: None,
        ask_pull: hub::pulls::ask,
        slack: Default::default(),
    };
    match Server::start(config, version::VERSION) {
        Ok(server) => server.wait(),
        // Two windows may have started one each.
        Err(StartError::AlreadyRunning) => {}
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

fn quit_hub() -> Result<(), Box<dyn Error>> {
    let (tx, events) = channel();
    let nothing_to_start = || Err(std::io::ErrorKind::NotFound.into());
    let client = Client::new(&data_dir(), Timing::default(), nothing_to_start, move |e| {
        let _ = tx.send(e);
    });
    let mut events = std::iter::from_fn(|| events.recv_timeout(Duration::from_secs(5)).ok());
    if !events.any(|e| matches!(e, Event::Connected(_))) {
        println!("No hub is running.");
        return Ok(());
    }
    client.quit(drop);
    // The sessions get a while to save their conversations.
    let ended = events.any(|e| matches!(e, Event::Lost));
    println!(
        "{}",
        if ended {
            "The hub has ended."
        } else {
            "The hub is ending."
        }
    );
    Ok(())
}

fn new_app() -> Result<App, slint::PlatformError> {
    let app = App::new()?;
    add_symbols();
    if !cfg!(windows) {
        // Selawik has the widths of Segoe UI.
        let look = app.global::<Look>();
        look.set_font(first_font(&["Selawik", "DejaVu Sans"]));
        look.set_mono(first_font(&["Inconsolata", "DejaVu Sans Mono"]));
    }
    app.set_version(env!("CARGO_PKG_VERSION").into());
    app.set_build(window::build_in_words(version::VERSION).into());
    app.set_claude_missing(claude_path().is_none());
    #[cfg(windows)]
    later(|_| icon::set());
    Ok(app)
}

/// Windows' usual fonts lack many symbols, such as the triangles of a fold or a check mark in an answer, and Slint
/// draws nothing for those. Another of its fonts has them. It has emojis in black and white too, so it must come after
/// the font with colored ones, which is asked before the fonts for other scripts. The fonts for Chinese are always
/// asked, whatever the text is.
fn add_symbols() {
    let mut fonts = slint::fontique_012::shared_collection();
    if let Some(symbols) = fonts.family_id("Segoe UI Symbol") {
        let chinese = Script::from_bytes(*b"Hani");
        let known: Vec<_> = fonts.fallback_families(chinese).collect();
        fonts.set_fallbacks(chinese, [symbols].into_iter().chain(known));
    }
}

fn first_font(names: &[&'static str]) -> slint::SharedString {
    let mut fonts = slint::fontique_012::shared_collection();
    let mut found = names.iter().filter(|n| fonts.family_id(n).is_some());
    found.next().copied().unwrap_or_default().into()
}

fn show_window() -> Result<(), Box<dyn Error>> {
    let app = new_app()?;
    modules::open(&app, &data_dir());
    let on_event = |e| {
        // It only fails when the window is closing.
        let _ = slint::invoke_from_event_loop(|| event(e));
    };
    let client = Client::new(&data_dir(), Timing::default(), start_hub_process, on_event);
    Window::open(
        &app,
        Box::new(move |request, done| {
            let news = modules::news_in(&request);
            client.ask(request, done);
            modules::tell_later(news);
        }),
        Some(data_dir().join("window.json")),
    );
    app.run()?;
    // Otherwise it stays by the clock until the mouse passes it.
    #[cfg(windows)]
    notify::turn(false);
    with(Window::save);
    Ok(())
}

/// The window comes first, so that it has shown what needs the person before a module hears of it.
fn event(e: Event) {
    let news = modules::news_of(&e);
    with(|w| w.event(e));
    modules::tell(news);
}

fn show_samples(name: Option<String>, picture: Option<String>) -> Result<(), Box<dyn Error>> {
    let app = new_app()?;
    // Not the real data. The folder may be missing, so modules needn't be switched on here.
    modules::open_all(&app, &std::env::temp_dir().join("session-hub-samples"));
    let hub = |request, done: window::Done| match request {
        Request::Open { session } => {
            let mut all = samples::samples().into_iter().chain(samples::layout());
            if let Some(s) = all.find(|s| s.session.id == session) {
                later(move |w| w.event(Event::Update(conversation(session, s.items))));
            }
            done(Ok(None));
        }
        Request::Sandboxes { folders } => {
            let all: Vec<_> = folders.into_iter().map(samples::sandbox_of).collect();
            done(
                serde_json::to_string(&all)
                    .map(Some)
                    .map_err(|e| e.to_string()),
            );
        }
        _ => done(Err("There is no hub behind the samples.".into())),
    };
    Window::open(&app, Box::new(hub), None);
    // The same for every commit, so that pictures can be compared.
    app.set_build(window::build_in_words(samples::VERSION).into());
    let name = name.unwrap_or_else(|| "checkout".into());
    let state = name.strip_prefix("layout/").map(str::to_string);
    let shown = app.as_weak();
    slint::invoke_from_event_loop(move || {
        event(Event::Connected(samples::VERSION.into()));
        event(Event::Update(Update::Account {
            account: samples::account(),
        }));
        event(Event::Update(Update::Settings {
            settings: Settings::default(),
            told: for_the_person(false),
        }));
        let all = match state {
            Some(_) => samples::layout(),
            None => samples::samples(),
        };
        for s in all {
            if !s.writing.is_empty() {
                write_slowly(s.session.id.clone(), s.writing);
            }
            event(Event::Update(Update::Commands {
                id: s.session.id.clone(),
                all: samples::commands(),
            }));
            let id = s.session.id.clone();
            let failed = s.items.last().is_some_and(Item::is_failure);
            event(Event::Update(Update::Whole {
                session: s.session,
                failed,
            }));
            // At once, so that a picture can be taken of it.
            event(Event::Update(conversation(id, s.items)));
        }
        event(Event::Update(Update::All));
        // At an item in the plan, which has its buttons only under the pointer.
        let pointed = (state.as_deref() == Some("sandbox-item")).then_some((340.0, 350.0));
        with(|w| match state {
            Some(state) => w.show_layout(&state),
            None => w.choose(&name),
        });
        // Not before, or a busy PC may have the empty window settle first.
        if let Some(file) = picture {
            picture::take(&shown.unwrap(), file.into(), pointed);
        }
    })?;
    Ok(app.run()?)
}

fn conversation(id: String, items: Vec<Item>) -> Update {
    let live = String::new();
    Update::Conversation { id, items, live }
}

/// Add the text a word at a time, as it comes from Claude Code.
fn write_slowly(id: String, text: &'static str) {
    std::thread::spawn(move || {
        let tell = |u| later(move |w| w.event(Event::Update(u)));
        for word in text.split_inclusive(' ') {
            std::thread::sleep(Duration::from_millis(60));
            let (id, more) = (id.clone(), word.into());
            tell(Update::Live { id, more });
        }
        let items = vec![Item::new(Kind::Assistant, "", text)];
        tell(Update::Items { id, items });
    });
}
