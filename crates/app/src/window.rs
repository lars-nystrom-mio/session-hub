//! What the window does: it shows what the hub tells, and passes on what the person does.
//!
//! Everything here runs on the window's own thread. What comes from the hub on other threads is handed over to it
//! with `later`.
use crate::kept::Kept;
use crate::memory;
use crate::menu::Menu;
use crate::needs::{InWindow, Questions};
use crate::pictures;
use crate::plan::{self, PullRow, Row, Worker};
use crate::rows::Conversation;
use crate::samples;
use crate::sandboxes;
use crate::steps::{self, Shown};
use crate::{
    App, Light, NeedView, Pasting, PlaceView, SessionRow, SettingsView, Setup as SetupView, Slots,
    clock, link, needs, settings, words,
};
use hub::client::Event;
use hub::terminal::InTerminal;
use hub_core::account::{Account, Window as Period};
use hub_core::asked::{Ask as Asked, asked_by};
use hub_core::conversation::{Item, Kind};
use hub_core::figures::today;
use hub_core::notes::Note;
use hub_core::pull::Pull;
use hub_core::sandbox::{Asks, Fits, Found as SandboxFound, Where};
use hub_core::search::Found;
use hub_core::session::{
    Archived, Mode, Need, Place, Role, Session, Setup, State, Update, is_finished, is_to_start,
};
use hub_core::settings::{ForNew, Settings, Told};
use hub_core::slack::{Going, How, Keys, NEW_APP};
use hub_core::steps::{now, progress};
use hub_core::untold::{Name, Untold};
use hub_core::used::{Used, worth};
use hub_core::wire::{Answer, NewSession, Outcome, Request};
use slint::{ComponentHandle, Image, Model, ModelRc, SharedString, TimerMode, VecModel, Weak};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub type Done = Box<dyn FnOnce(Outcome) + Send>;
/// Asks the hub for something. The answer may come on any thread, also before this returns.
pub type Ask = Box<dyn Fn(Request, Done)>;

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

/// Stands for all orchestrators that are put away.
const PUT_AWAY: &str = "put away";
/// And for those in zip files.
const ARCHIVED: &str = "archived";

/// Stands for an orchestrator's sessions that are done.
fn done_under(orchestrator: &str) -> String {
    format!("done under {orchestrator}")
}

pub struct Window {
    app: Weak<App>,
    ask: Rc<Ask>,
    /// In the hub's order, which is the oldest first.
    entries: Vec<Entry>,
    archived: Vec<Archived>,
    /// The id of the session whose conversation is shown.
    selected: String,
    /// The sessions that were shown last, the newest first.
    recent: Vec<String>,
    /// What the person has written but not sent, by session.
    drafts: HashMap<String, String>,
    /// Pictures that aren't sent yet are in `kept`. This is how many are still being read, by session.
    pasting: HashMap<String, usize>,
    /// Those that go along with an answer that isn't given yet, by the place where they were pasted.
    with_answers: HashMap<String, ModelRc<Image>>,
    /// The person has pressed Enter in this session while a picture was being read.
    send_when_pasted: Option<String>,
    /// Runs out when nothing has been written for a while.
    to_save: slint::Timer,
    /// Runs while something waits for the person, to show for how long.
    waits: slint::Timer,
    /// Runs out at midnight, when nothing has been used today.
    midnight: slint::Timer,
    /// What the person has folded or opened in the list. Orchestrators are open from the start, while `PUT_AWAY`,
    /// `ARCHIVED` and `done_under` are folded.
    turned: HashSet<String>,
    list: Rc<VecModel<SessionRow>>,
    account: Account,
    /// The app's, and what each kind of session is told. `None` until the hub has said.
    settings: Option<(Settings, Vec<Told>)>,
    /// How it goes with messages to Slack.
    slack: Going,
    /// What the person has picked in questions that aren't answered yet, by the need's id.
    questions: HashMap<String, Questions>,
    /// What all sessions ask.
    needs: Rc<VecModel<NeedView>>,
    /// When a request last took another's place on the screen.
    needs_moved: Option<Instant>,
    untold: Untold,
    /// Runs from when something new needs the person until they are told, so that what comes together is told together.
    to_tell: slint::Timer,
    /// The session that the last notification leads to. `None` if it was about several, and leads to all that waits.
    told: Option<String>,
    menu: Menu,
    /// The session that the person is asked about before it is interrupted. Always the one that is shown.
    to_interrupt: Option<String>,
    /// Those that the person has interrupted and that haven't stopped yet.
    stopping: HashSet<String>,
    /// A session that goes to a terminal when its process has ended, and what to run there.
    to_open: Option<(String, InTerminal)>,
    /// The plan beside the conversation, and the sessions outside it.
    plan: (Vec<Row>, Vec<Row>),
    /// How much of a session's list of steps is shown, where the person has chosen.
    steps: HashMap<String, Shown>,
    /// Docker Sandboxes is on the PC.
    has_sbx: bool,
    /// The sandbox of each folder that was asked about. `None` while it is being looked for.
    sandboxes: HashMap<PathBuf, Option<Fits>>,
    /// An earlier conversation of the session that is shown, in place of the current one.
    earlier: Option<Rc<Conversation>>,
    kept: Kept,
    /// Where `kept` is saved.
    file: Option<PathBuf>,
}

/// Where pictures are pasted, besides a session's message box. That has the session's id.
const NEW: &str = "new";
const ANSWER: &str = "answer ";

fn answer_to(need: &str) -> String {
    format!("{ANSWER}{need}")
}

fn is_session(place: &str) -> bool {
    place != NEW && !place.starts_with(ANSWER)
}

/// How many conversations are kept, besides one that was just asked for. Going back to one of them takes no time, and
/// it is as the person left it. The rest are only in the hub's files, since they can be many and long.
const HELD: usize = 4;

struct Entry {
    session: Session,
    /// `None` until the hub has sent it, and when it has been let go.
    conversation: Option<Rc<Conversation>>,
    /// The last thing in the conversation is an error.
    failed: bool,
}

impl Window {
    /// From now on the window is reached with `later`. `select` is the name of the session to begin with.
    pub fn open(app: &App, ask: Ask, file: Option<PathBuf>) {
        let list = Rc::new(VecModel::default());
        app.set_sessions(list.clone().into());
        let needs = Rc::new(VecModel::default());
        app.set_needs(needs.clone().into());
        app.set_rows(ModelRc::from(Rc::new(Conversation::default())));
        let mut kept = file.as_deref().map(Kept::read).unwrap_or_default();
        // The text that these belonged to isn't kept.
        for (_, left) in kept.pictures.extract_if(|place, _| !is_session(place)) {
            left.iter().for_each(|p| pictures::delete(p));
        }
        app.set_plan_open(kept.plan);
        let window = Window {
            app: app.as_weak(),
            ask: Rc::new(ask),
            entries: vec![],
            archived: vec![],
            selected: String::new(),
            recent: vec![],
            drafts: kept.drafts.clone(),
            pasting: HashMap::new(),
            with_answers: HashMap::new(),
            send_when_pasted: None,
            to_save: slint::Timer::default(),
            waits: slint::Timer::default(),
            midnight: slint::Timer::default(),
            turned: HashSet::new(),
            list,
            account: Account::default(),
            settings: None,
            slack: Going::default(),
            questions: HashMap::new(),
            needs,
            needs_moved: None,
            untold: Untold::default(),
            to_tell: slint::Timer::default(),
            told: None,
            menu: Menu::default(),
            to_interrupt: None,
            stopping: HashSet::new(),
            to_open: None,
            plan: Default::default(),
            steps: HashMap::new(),
            has_sbx: false,
            sandboxes: HashMap::new(),
            earlier: None,
            kept,
            file,
        };
        WINDOW.set(Some(window));
        app.on_choose(|id| with(|w| w.choose(&id)));
        app.on_show_parent(|| {
            with(|w| {
                let at = w.find(&w.selected);
                if let Some(parent) = at.and_then(|at| w.entries[at].session.parent.clone()) {
                    w.choose(&parent);
                }
            });
        });
        app.on_start_early(|item| {
            with(|w| {
                let session = w.selected.clone();
                let item = item.into();
                w.request(Request::Early { session, item }, Window::done);
            })
        });
        app.on_place_item(|item, sandbox| with(|w| w.place(Some(item.into()), sandbox)));
        app.on_choose_place(|sandbox| with(|w| w.place(None, sandbox)));
        app.on_choose_asks(|never| {
            with(|w| {
                let (session, asks) = (w.selected.clone(), asks(never));
                w.request(Request::Asks { session, asks }, Window::done);
            })
        });
        app.on_look_for_place(|again| {
            with(|w| {
                let repos = w.repos_in_sandbox();
                w.look_for(repos, again);
            });
        });
        app.on_choose_new_place(|sandbox| {
            with(|w| {
                w.app.unwrap().set_new_sandbox(sandbox);
                let repo = w.new_repo();
                w.look_for(repo, false);
            });
        });
        app.on_look_for_new_place(|again| {
            with(|w| {
                let repo = w.new_repo();
                w.look_for(repo, again);
            });
        });
        app.on_go_to(|name| {
            with(|w| {
                let theirs = |s: &Session| {
                    s.name == name.as_str() && s.parent.as_deref() == Some(w.selected.as_str())
                };
                let found = w.entries.iter().find(|e| theirs(&e.session));
                if let Some(id) = found.map(|e| e.session.id.clone()) {
                    w.choose(&id);
                }
            });
        });
        app.on_fold(|id| with(|w| w.fold(&id)));
        app.on_send(|text| with(|w| w.send(&text)));
        app.set_can_browse(cfg!(windows));
        app.on_begin_new(|| with(Window::begin_new));
        app.on_start_new(|| with(Window::start));
        app.on_open_app_settings(|| with(Window::open_settings));
        app.on_set_idle(|n| with(|w| w.change_settings(|s| s.idle_minutes = n as u64)));
        app.on_set_sessions(|n| with(|w| w.change_settings(|s| s.sessions = n as usize)));
        app.on_set_new(|own, sessions| {
            let chosen = ForNew {
                own: setup(&own),
                for_sessions: setup(&sessions),
            };
            with(|w| w.change_settings(|s| s.for_new = Some(chosen)));
        });
        app.on_follow_last(|| with(|w| w.change_settings(|s| s.for_new = None)));
        app.on_set_notify(|on| with(|w| w.change_settings(|s| s.notify = on)));
        app.on_set_slack(|n| {
            let how = match n {
                1 => How::Notify,
                2 => How::Answer,
                _ => How::Off,
            };
            with(|w| {
                w.say_of_slack("", false);
                w.change_settings(|s| s.slack.how = how);
            });
        });
        app.on_new_slack_app(|| link::open(NEW_APP));
        app.on_save_slack(|| with(Window::save_slack));
        app.on_try_slack(|| {
            with(|w| {
                w.say_of_slack("Sending.", false);
                w.request(Request::TrySlack, |w, outcome| match outcome {
                    Ok(_) => w.say_of_slack("Sent. It should be in Slack now.", false),
                    Err(e) => w.say_of_slack(&e, true),
                });
            });
        });
        app.on_forget_slack(|| {
            let none = Some(String::new());
            let keys = Keys {
                bot: none.clone(),
                app: none,
            };
            with(|w| w.give_keys(keys, "The tokens are removed from this computer."));
        });
        app.on_show_told(|role| {
            with(|w| {
                w.app.unwrap().set_told_role(role);
                w.show_told();
            });
        });
        app.on_browse(browse);
        app.on_configure(|own, sessions| with(|w| w.configure(&own, &sessions)));
        app.on_add_repo(|| with(Window::add_repo));
        app.on_remove_repo(|at| with(|w| w.remove_repo(at as usize)));
        app.on_set_put_away(|id, away| {
            with(|w| {
                let session = id.into();
                w.request(Request::PutAway { session, away }, Window::done);
            });
        });
        app.on_begin_rename(|id| with(|w| w.begin_rename(&id)));
        app.on_rename(|id, name| with(|w| w.rename(&id, &name)));
        app.on_archive(|id| {
            let session = id.into();
            with(|w| w.request(Request::Archive { session }, Window::done));
        });
        app.on_bring_back(|file| {
            let file = file.into();
            with(|w| w.request(Request::BringBack { file }, Window::done));
        });
        let pasting = app.global::<Pasting>();
        pasting.on_paste(|place| with(|w| w.paste(&place)));
        pasting.on_remove(|place, n| with(|w| w.remove_picture(&place, n as usize)));
        pasting.on_open(|place, n| {
            with(|w| {
                let pasted = w.kept.pictures.get(place.as_str());
                if let Some(name) = pasted.and_then(|p| p.get(n as usize)) {
                    link::open_picture(name);
                }
            });
        });
        app.on_open_picture(|row, n| {
            if let Some(name) = with(|w| w.shown().picture(row as usize, n as usize)) {
                link::open_picture(&name);
            }
        });
        app.on_write_note(|n, about, text| with(|w| w.write_note(n, &about, &text)));
        app.on_clear(|| {
            with(|w| {
                let session = w.selected.clone();
                let text = "/clear".into();
                w.request(
                    Request::Send {
                        session,
                        text,
                        pictures: vec![],
                    },
                    Window::done,
                );
            });
        });
        app.on_afresh(|go| {
            with(|w| {
                let session = w.selected.clone();
                w.request(Request::Afresh { session, go }, Window::done);
            });
        });
        app.on_read_earlier(|n| with(|w| w.read_earlier(n as u32, None)));
        app.on_search_earlier(|words| with(|w| w.search_earlier(&words)));
        app.on_read_hit(|n, item| with(|w| w.read_hit(n as u32, item as usize)));
        app.on_leave_earlier(|| {
            with(|w| {
                let id = w.selected.clone();
                w.choose(&id);
            });
        });
        app.on_written(|_| {
            with(|w| {
                let wait = Duration::from_secs(2);
                w.to_save
                    .start(TimerMode::SingleShot, wait, || with(Window::save));
                w.show_menu();
            });
        });
        app.on_ask_interrupt(|| with(Window::ask_to_interrupt));
        app.on_interrupt(|| with(Window::interrupt));
        app.on_keep_working(|| with(|w| w.to_interrupt = None));
        app.on_to_terminal(|| with(Window::open_in_terminal));
        app.on_from_terminal(|| with(Window::take_back));
        app.on_show_plan(|open| with(|w| w.open_plan(open)));
        app.on_fold_steps(|| {
            with(|w| w.change_steps(|shown, open| shown.open = Some(!open)));
        });
        app.on_show_more_steps(|| with(|w| w.change_steps(|shown, _| shown.all = !shown.all)));
        app.on_allow(|id| with(|w| w.answer(&id, |_| Some(Answer::Allow))));
        app.on_refuse(|id| with(|w| w.answer(&id, |_| Some(Answer::Refuse))));
        app.on_submit(|id| with(|w| w.submit(&id)));
        app.on_pick(|id, q, o| {
            with(|w| w.fill_in(&id, |all| needs::pick(all, q as usize, o as usize)));
        });
        app.on_write(|id, q, text| {
            with(|w| w.fill_in(&id, |all| needs::write(all, q as usize, &text)));
        });
        app.on_seen(|session| {
            with(|w| {
                if w.is_settled() {
                    let session = session.into();
                    w.request(Request::Seen { session }, Window::done);
                }
            });
        });
        app.on_look_at_needs(|| with(|w| w.request(Request::Look, |_, _| {})));
        app.on_toggle(|row| {
            // The list asks for rows meanwhile, but never for the window.
            with(|w| w.shown().toggle(row as usize));
        });
        app.on_text_to_copy(|row, whole| {
            with(|w| w.shown().text_to_copy(row as usize, whole)).into()
        });
        app.on_piece_to_copy(|row, piece| {
            with(|w| w.shown().piece_to_copy(row as usize, piece as usize)).into()
        });
        app.on_link(|url| link::open(&url));
    }

    pub fn event(&mut self, event: Event) {
        let app = self.app.unwrap();
        match event {
            Event::Connected(version) => {
                app.set_connected(true);
                // After an update the old hub may still be running.
                let hub = build_in_words(&version);
                let other = hub != app.get_build().as_str();
                app.set_hub_build(if other { hub } else { String::new() }.into());
                // What is shown stays until the hub has sent it again.
                self.entries.clear();
                self.archived.clear();
                // It tells if it has any.
                self.has_sbx = false;
                self.sandboxes.clear();
                self.show_places();
                self.untold.connected();
                self.show_list();
                // It takes the hub no time to send them all, and an older one doesn't say when it has.
                slint::Timer::single_shot(Duration::from_millis(300), || {
                    with(|w| {
                        if w.entries.is_empty() && !w.app.unwrap().get_claude_missing() {
                            w.begin_new();
                        }
                    });
                });
            }
            Event::Lost => {
                app.set_connected(false);
                app.set_hub_build("".into());
                // Nobody knows if the turn goes on.
                self.stopping.clear();
                app.set_stopping(false);
                self.call_off_interrupt();
            }
            Event::Update(u) => self.update(u),
        }
    }

    fn update(&mut self, update: Update) {
        match update {
            Update::Whole { session, failed } => {
                let id = session.id.clone();
                self.follow_turn(&session);
                match self.find(&id) {
                    Some(at) => {
                        let entry = &mut self.entries[at];
                        (entry.session, entry.failed) = (session, failed);
                    }
                    None => self.entries.push(Entry {
                        session,
                        conversation: None,
                        failed,
                    }),
                }
                self.show_list();
                if self.selected.is_empty() || self.selected == id {
                    self.choose(&id);
                }
            }
            Update::Conversation { id, items, live } => self.take(&id, items, &live),
            // Modules need to know too. See `modules.rs`.
            Update::All => {
                let now = calls(&self.entries).into_iter().map(|c| c.name);
                self.untold.has_all(now);
                self.watch();
            }
            Update::Removed { ids } => self.remove(&ids),
            Update::Archived { all } => {
                self.archived = all;
                self.show_list();
            }
            Update::Changed { session } => {
                let id = session.id.clone();
                let Some(at) = self.find(&id) else { return };
                self.follow_turn(&session);
                let working = session.state == State::Working;
                let ids = |s: &Session| -> Vec<_> { asked_by(s).iter().map(|a| a.id(s)).collect() };
                let left = ids(&session);
                for old in ids(&self.entries[at].session) {
                    if !left.contains(&old) {
                        self.questions.remove(&old);
                        self.drop_pictures(&answer_to(&old));
                    }
                }
                self.entries[at].session = session;
                if let Some(c) = &self.entries[at].conversation {
                    c.set_working(working);
                }
                self.show_list();
                self.grew(&id);
                if self.selected == id {
                    self.show_session();
                }
                self.open_terminal();
            }
            Update::Items { id, items } => {
                let Some(at) = self.find(&id) else { return };
                let failed = ends_in_error(&items);
                if let Some(c) = &self.entries[at].conversation {
                    c.add(items);
                }
                if std::mem::replace(&mut self.entries[at].failed, failed) != failed {
                    self.show_list();
                }
                self.grew(&id);
            }
            Update::Live { id, more } => {
                let Some(at) = self.find(&id) else { return };
                if let Some(c) = &self.entries[at].conversation {
                    c.write(&more);
                }
                self.grew(&id);
            }
            Update::Ending => {
                // It only fails when the window is closing already.
                let _ = slint::quit_event_loop();
            }
            Update::Account { account } => {
                self.account = account;
                self.show_account();
            }
            Update::Settings { settings, told } => {
                self.settings = Some((settings, told));
                self.show_settings();
                #[cfg(windows)]
                crate::notify::turn(self.notifies());
                self.show_told();
            }
            Update::Slack { going } => {
                self.slack = going;
                self.show_settings();
            }
            Update::Sandboxes => {
                self.has_sbx = true;
                // The form may have been open since before the hub was lost. The panel follows its session.
                if self.app.unwrap().get_making() {
                    self.look_for(self.new_repo(), false);
                }
                self.show_places();
                self.show_plan();
            }
            Update::Commands { id, all } => {
                self.menu.learn(id, all);
                self.show_menu();
            }
        }
    }

    /// Sessions are gone. What was written to them is kept, since they can come back.
    fn remove(&mut self, ids: &[String]) {
        self.entries.retain(|e| !ids.contains(&e.session.id));
        self.recent.retain(|r| !ids.contains(r));
        self.stopping.retain(|s| !ids.contains(s));
        if ids.contains(&self.selected) {
            let tops = self.entries.iter().filter(|e| e.session.parent.is_none());
            let next = tops.min_by_key(|e| e.session.put_away);
            match next.map(|e| e.session.id.clone()) {
                Some(next) => self.choose(&next),
                None => self.begin_new(),
            }
        }
        self.show_list();
    }

    fn show_account(&self) {
        let app = self.app.unwrap();
        app.set_account(account_in_words(&self.account, SystemTime::now()).into());
        app.set_signed_in_as(self.account.email.clone().unwrap_or_default().into());
        let with_key = |e: &&Entry| {
            let actual = e.session.actual.as_ref();
            e.session.state != State::Stopped && actual.is_some_and(|a| a.key.is_some())
        };
        let warning = match self.entries.iter().find(with_key) {
            Some(e) => format!(
                "{} runs on an API key and not on the subscription, so it costs extra. The key comes from Claude \
                 Code's own settings.",
                e.session.name
            ),
            None if self.account.beyond => {
                "The plan is used up, and what the sessions do now costs extra.".into()
            }
            None => String::new(),
        };
        app.set_costs(warning.into());
    }

    /// What all sessions have used today, and under its name what the orchestrator that is shown has used.
    fn show_used(&self) {
        let app = self.app.unwrap();
        let all = self.entries.iter().map(|e| &e.session.used);
        let all = all.chain(self.archived.iter().map(|a| &a.used));
        let day = today();
        let today = worth(all.map(|u| u.on(&day)).sum());
        if today.is_empty() {
            self.midnight.stop();
        } else {
            let left = clock::to_midnight();
            self.midnight
                .start(TimerMode::SingleShot, left, || with(|w| w.show_used()));
        }
        app.set_used_today(match today.as_str() {
            "" => "".into(),
            _ => format!("Today: use {today}").into(),
        });
        if let Some(at) = self.find(&self.selected) {
            // First, since the names of many repositories don't fit.
            let parts = [used_by(&self.entries, at), about(&self.entries[at].session)];
            let parts = parts.into_iter().filter(|p| !p.is_empty());
            app.set_about(parts.collect::<Vec<_>>().join(" · ").into());
        }
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.session.id == id)
    }

    fn shown(&self) -> Rc<Conversation> {
        if let Some(earlier) = &self.earlier {
            return earlier.clone();
        }
        let at = self.find(&self.selected);
        at.and_then(|at| self.entries[at].conversation.clone())
            .unwrap_or_default()
    }

    /// A conversation as the hub has it now.
    fn take(&mut self, id: &str, items: Vec<Item>, live: &str) {
        let Some(at) = self.find(id) else { return };
        let entry = &mut self.entries[at];
        // Another window has asked for it. An empty one has started afresh.
        if entry.conversation.is_some() && !items.is_empty() {
            return;
        }
        let conversation = Rc::new(Conversation::default());
        conversation.replace(items, live);
        conversation.set_working(entry.session.state == State::Working);
        entry.conversation = Some(conversation);
        if self.selected == id && self.earlier.is_none() {
            self.show_conversation(at);
        }
    }

    /// Show the conversation, or ask the hub for it.
    fn show_conversation(&mut self, at: usize) {
        let app = self.app.unwrap();
        let entry = &self.entries[at];
        app.set_loading(entry.conversation.is_none());
        if let Some(conversation) = &entry.conversation {
            app.set_rows(conversation.clone().into());
            app.invoke_show_end();
            return;
        }
        let session = entry.session.id.clone();
        self.request(Request::Open { session }, |w, outcome| {
            if outcome.is_err() {
                w.app.unwrap().set_loading(false);
            }
            w.done(outcome);
        });
    }

    /// Keep the end in view if it was.
    fn grew(&self, id: &str) {
        if self.selected == id && self.earlier.is_none() {
            self.app.unwrap().invoke_grew();
        }
    }

    /// Show the session with this id, or this name.
    pub fn choose(&mut self, id: &str) {
        let wanted = |e: &Entry| e.session.id == id || e.session.name == id;
        let Some(at) = self.entries.iter().position(wanted) else {
            return;
        };
        let app = self.app.unwrap();
        let id = self.entries[at].session.id.clone();
        if self.selected != id {
            self.call_off_interrupt();
            let left = std::mem::replace(&mut self.selected, id.clone());
            self.drafts.insert(left, app.get_draft().into());
            app.set_draft(self.drafts.remove(&id).unwrap_or_default().into());
            app.set_problem("".into());
            app.set_hits(ModelRc::default());
            app.set_searched("".into());
            app.set_search_words("".into());
            self.send_when_pasted = None;
            self.show_pictures(&id);
            // When the hub is back, what was shown stays until it has sent it again.
            app.set_rows(ModelRc::from(Rc::new(Conversation::default())));
        }
        self.earlier = None;
        app.set_earlier_shown("".into());
        app.set_memory_open(false);
        app.set_selected(id.into());
        let_go(&mut self.entries, &mut self.recent, &self.selected);
        self.show_conversation(at);
        self.show_rows();
        self.show_session();
    }

    /// Show the same as one of the pictures of the layout in `docs/design`.
    pub fn show_layout(&mut self, state: &str) {
        let app = self.app.unwrap();
        self.fold("Framework upgrade");
        self.choose(match state {
            "plan-waits" | "sandbox" => "Checkout bug batch",
            "session" | "interrupt" | "sandbox-session" => "97",
            "names" => "Framework upgrade",
            _ => "Remote runs cleanup",
        });
        match state {
            "needs" => app.set_needs_open(true),
            "new" => self.begin_new(),
            "settings" => self.open_settings(),
            "found" => {
                let found = crate::samples::found();
                app.set_search_words("end time".into());
                app.set_searched(memory::searched(&found).into());
                app.set_hits(memory::hits(&found, seconds()));
                app.set_memory_open(true);
            }
            "pictures" => {
                let all = samples::pictures();
                let said = |text: &str, pictures: &[String]| Item {
                    pictures: pictures.to_vec(),
                    ..Item::new(Kind::User, "", text)
                };
                let items = vec![
                    said("The badge is red for a run that is still going.", &all[1..]),
                    Item::new(
                        Kind::Assistant,
                        "",
                        "That is #98. I add your picture to it.",
                    ),
                    said("", &all),
                ];
                self.shown().add(items);
                app.invoke_show_end();
                self.kept.pictures.insert(self.selected.clone(), all);
                app.set_draft("And here it is in the list".into());
                self.show_pictures(&self.selected.clone());
            }
            "fresh" | "memory" => {
                let at = self.find(&self.selected).unwrap();
                self.entries[at].session.fresh = true;
                self.show_session();
                app.set_memory_open(state == "memory");
            }
            "sandbox" | "sandbox-item" | "sandbox-session" => {
                let there = match state {
                    "sandbox" => "Checkout bug batch",
                    "sandbox-item" => "99",
                    _ => "97",
                };
                let at = self.find(there).unwrap();
                let s = &mut self.entries[at].session;
                match state {
                    "sandbox" => {
                        s.repos.push("C:\\Workspace\\stock".into());
                        s.deliver_in(None, Where::Sandbox);
                    }
                    _ => s.runs_in = Place::Sandbox("session-board".into()),
                }
                let at = self.find("Remote runs cleanup").unwrap();
                let s = &mut self.entries[at].session;
                s.deliver_in(Some("session-board#101"), Where::Sandbox);
                self.update(Update::Sandboxes);
                self.show_list();
                app.set_settings_open(state != "sandbox-item");
                self.show_session();
            }
            "sandbox-refused" => {
                let at = self.find(&self.selected).unwrap();
                let s = &mut self.entries[at].session;
                s.deliver_in(Some("session-board#98"), Where::Sandbox);
                s.deliver_in(Some("session-board#101"), Where::Sandbox);
                let text = "You have chosen the repository's sandbox for it, and session-board has none. Make one \
                            from its sbxenv.yaml in a terminal, approve what it asks for, sign in if it \
                            asks you to, and then tell the orchestrator that it is ready.\n\n```\nsbx env run --clone \
                            C:\\Workspace\\session-board\n```";
                let error = Item::new(Kind::Error, "98-remote-badge has not started", text);
                let said = "#98 has to wait: session-board has no sandbox, and only you can make one. The app shows \
                            how above. I have asked you to say when it is ready, and go on with the rest.";
                let said = Item::new(Kind::Assistant, "", said);
                self.shown().add(vec![error, said]);
                self.update(Update::Sandboxes);
                self.show_session();
                app.invoke_show_end();
            }
            "interrupt" => self.ask_to_interrupt(),
            // The last one first, since opening moves what is below.
            "fold-open" => {
                [3, 1].iter().for_each(|row| self.shown().toggle(*row));
                self.fold(&done_under("Remote runs cleanup"));
            }
            _ => {}
        }
    }

    /// What stands above the conversation.
    fn show_session(&mut self) {
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let s = &self.entries[at].session;
        let app = self.app.unwrap();
        app.set_name(title(&self.entries, &self.entries[at]).into());
        let parent = s.parent.as_ref().and_then(|p| self.find(p));
        let under = parent.map_or("", |at| &self.entries[at].session.name);
        app.set_under(under.into());
        self.show_used();
        app.set_busy(is_busy(s));
        app.set_stopping(self.stopping.contains(&s.id));
        app.set_in_terminal(s.state == State::Terminal);
        app.set_can_open(matches!(s.state, State::Idle | State::Stopped));
        app.set_pull(PullRow::of(s.pull.as_ref()).view());
        app.set_runs_with(runs_with(s).into());
        app.set_in_sandbox(match &s.runs_in {
            Place::Sandbox(name) => name.as_str().into(),
            _ => "".into(),
        });
        app.set_orchestrator(s.role == Role::Orchestrator);
        app.set_own(setup_view(&s.setup));
        app.set_for_sessions(setup_view(s.for_sessions.as_ref().unwrap_or(&s.setup)));
        let repos: Vec<SharedString> = all_repos(s).iter().map(|f| path_text(f)).collect();
        app.set_repos(ModelRc::new(VecModel::from(repos)));
        let now = seconds();
        app.set_notes(memory::groups(&s.notes, now));
        app.set_notes_count(s.notes.len() as i32);
        app.set_earlier(memory::earlier(&s.earlier, now));
        app.set_fresh(s.can_start_afresh());
        app.set_tidying(s.fresh);
        self.show_steps();
        self.show_need();
        self.show_plan();
        self.show_places();
        // A repository may be new, or another orchestrator is shown with its panel.
        if app.get_settings_open() {
            let mut repos = self.repos_in_sandbox();
            repos.retain(|r| !self.sandboxes.contains_key(r));
            self.look_for(repos, false);
        }
    }

    /// Where deliveries run, in the panel of the orchestrator that is shown and in the form for a new one.
    fn show_places(&self) {
        let app = self.app.unwrap();
        let fits = |folder: &Path| self.sandboxes.get(folder).cloned().flatten();
        let view = |repos: &[PathBuf]| sandboxes::view(repos, fits, self.has_sbx);
        app.set_new_can_place(self.has_sbx || app.get_new_sandbox());
        app.set_new_place(match self.new_repo() {
            repo if repo.is_empty() && (self.has_sbx || !app.get_new_sandbox()) => {
                PlaceView::default()
            }
            repo => view(&repo),
        });
        if let Some(at) = self.find(&self.selected) {
            let s = &self.entries[at].session;
            let sandbox = !s.deliveries_in.is_this_pc();
            app.set_can_place(self.has_sbx || sandbox);
            app.set_sandbox(sandbox);
            app.set_never_asks(s.asks.never());
            // The choice for an item that the plan has left out shows nowhere.
            let plan = s.plan.as_ref().filter(|p| !p.over);
            let mut items = plan.iter().flat_map(|p| &p.items).map(|i| i.key());
            app.set_some_there(items.any(|key| !s.delivers_in(Some(&key)).is_this_pc()));
            app.set_place(match sandbox {
                true => view(&all_repos(s)),
                false => PlaceView::default(),
            });
        }
    }

    /// Where the person wants a new orchestrator's deliveries to have their sandbox.
    fn new_repo(&self) -> Vec<PathBuf> {
        let app = self.app.unwrap();
        let folder = folder_in(&app.get_new_folder());
        let wanted = app.get_new_sandbox() && folder.is_absolute();
        wanted.then_some(folder).into_iter().collect()
    }

    /// Those of the orchestrator that is shown, when its deliveries run in their sandboxes.
    fn repos_in_sandbox(&self) -> Vec<PathBuf> {
        let at = self.find(&self.selected);
        let shown = at.map(|at| &self.entries[at].session);
        let shown = shown.filter(|s| !s.deliveries_in.is_this_pc());
        shown.map(all_repos).unwrap_or_default()
    }

    /// Ask the hub for the sandboxes of these. What was found last is shown meanwhile, unless they look `again`.
    fn look_for(&mut self, mut folders: Vec<PathBuf>, again: bool) {
        // An answer for these is on its way.
        folders.retain(|f| self.sandboxes.get(f) != Some(&None));
        if self.has_sbx && !folders.is_empty() {
            for f in &folders {
                let found = self.sandboxes.entry(f.clone()).or_default();
                if again {
                    *found = None;
                }
            }
            let request = Request::Sandboxes {
                folders: folders.clone(),
            };
            self.request(request, move |w, outcome| {
                let found = outcome.ok().flatten();
                let found = found.and_then(|f| serde_json::from_str(&f).ok());
                let found: Vec<SandboxFound> = found.unwrap_or_default();
                for folder in folders {
                    let fits = found.iter().find(|f| f.folder == folder);
                    let fits = fits.map_or(Fits::Unknown, |f| f.fits.clone());
                    w.sandboxes.insert(folder, Some(fits));
                }
                w.show_places();
            });
        }
        self.show_places();
    }

    /// The person chooses where the deliveries run, or the one for this item.
    fn place(&mut self, item: Option<String>, sandbox: bool) {
        let session = self.selected.clone();
        let for_all = item.is_none();
        let place = match sandbox {
            true => Where::Sandbox,
            false => Where::ThisPc,
        };
        let request = Request::Place {
            session,
            item,
            place,
        };
        self.request(request, move |w, outcome| {
            let went_well = outcome.is_ok();
            w.done(outcome);
            if went_well && for_all {
                let repos = w.repos_in_sandbox();
                w.look_for(repos, false);
            }
        });
    }

    fn write_note(&self, n: i32, about: &str, text: &str) {
        let note = Note {
            n: n as u32,
            about: memory::about(about),
            text: text.into(),
            // The hub knows better.
            at: 0,
        };
        let session = self.selected.clone();
        self.request(Request::Note { session, note }, Window::done);
    }

    fn search_earlier(&self, words: &str) {
        let app = self.app.unwrap();
        let (session, words) = (self.selected.clone(), words.trim().to_string());
        app.set_hits(ModelRc::default());
        app.set_searched("".into());
        if words.is_empty() {
            return;
        }
        let id = session.clone();
        let request = Request::Search {
            session,
            words: words.clone(),
        };
        self.request(request, move |w, outcome| {
            let found = outcome.as_ref().ok().and_then(|o| o.as_deref());
            let found: Option<Found> = found.and_then(|f| serde_json::from_str(f).ok());
            if let Some(found) = found.filter(|_| w.selected == id) {
                let app = w.app.unwrap();
                app.set_searched(memory::searched(&found).into());
                app.set_hits(memory::hits(&found, seconds()));
            }
            w.done(outcome);
        });
    }

    fn read_hit(&self, n: u32, item: usize) {
        self.read_earlier(n, Some(item));
    }

    /// Show an earlier conversation from this item on, or its end.
    fn read_earlier(&self, n: u32, item: Option<usize>) {
        let session = self.selected.clone();
        let id = session.clone();
        self.request(Request::Earlier { session, which: n }, move |w, outcome| {
            let items = outcome.as_ref().ok().and_then(|o| o.as_deref());
            let items = items.and_then(|i| serde_json::from_str(i).ok());
            if let Some(items) = items.filter(|_| w.selected == id) {
                w.show_earlier(items, n, item);
            }
            w.done(outcome);
        });
    }

    fn show_earlier(&mut self, items: Vec<Item>, n: u32, item: Option<usize>) {
        let app = self.app.unwrap();
        let conversation = Rc::new(Conversation::default());
        conversation.replace(items, "");
        let when = app.get_earlier().iter().find(|e| e.n == n as i32);
        app.set_earlier_shown(when.map(|e| e.when).unwrap_or_default());
        app.set_memory_open(false);
        app.set_rows(conversation.clone().into());
        match item {
            Some(item) => app.invoke_show_row(conversation.row_of(item) as i32),
            None => app.invoke_show_end(),
        }
        self.earlier = Some(conversation);
    }

    fn show_steps(&self) {
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let app = self.app.unwrap();
        let steps = &self.entries[at].session.steps;
        let shown = self.steps.get(&self.selected).copied().unwrap_or_default();
        let (rows, more) = steps::rows(steps, shown);
        // Only when it differs, so that it isn't drawn again for every change of the session.
        if !app.get_steps().iter().eq(rows.iter().cloned()) {
            app.set_steps(ModelRc::new(VecModel::from(rows)));
        }
        app.set_steps_more(more.into());
        app.set_steps_open(steps::is_open(steps, shown));
        app.set_steps_progress(progress(steps).unwrap_or_default().into());
    }

    /// `change` is also told whether the list is open.
    fn change_steps(&mut self, change: impl Fn(&mut Shown, bool)) {
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let shown = self.steps.entry(self.selected.clone()).or_default();
        let open = steps::is_open(&self.entries[at].session.steps, *shown);
        change(shown, open);
        self.show_steps();
        self.grew(&self.selected);
    }

    /// Show the form, filled in as the last orchestrator was started.
    fn begin_new(&mut self) {
        let app = self.app.unwrap();
        app.set_making(true);
        self.call_off_interrupt();
        app.set_app_settings_open(false);
        let mut folders: Vec<SharedString> = vec![];
        let orchestrators = || {
            let all = self.entries.iter().rev().map(|e| &e.session);
            all.filter(|s| s.role == Role::Orchestrator)
        };
        for f in orchestrators().map(|s| path_text(&s.folder)) {
            if folders.len() < 3 && !folders.contains(&f) {
                folders.push(f);
            }
        }
        app.set_recent_folders(ModelRc::new(VecModel::from(folders)));
        self.look_for(self.new_repo(), false);
        if !app.get_new_own().model.is_empty() {
            return;
        }
        let begins_with = self.for_new();
        app.set_new_own(setup_view(&begins_with.own));
        app.set_new_for_sessions(setup_view(&begins_with.for_sessions));
    }

    /// What a new orchestrator begins with: what the person has chosen for all, or else what the last one was started
    /// with.
    fn for_new(&self) -> ForNew {
        if let Some(chosen) = self.settings.as_ref().and_then(|(s, _)| s.for_new.clone()) {
            return chosen;
        }
        let mut all = self.entries.iter().rev().map(|e| &e.session);
        let last = all.find(|s| s.role == Role::Orchestrator);
        let own = last.map(|s| s.setup.clone()).unwrap_or(Setup {
            model: "sonnet".into(),
            mode: Mode::Manual,
        });
        let sessions = last.and_then(|s| s.for_sessions.clone());
        ForNew {
            for_sessions: sessions.unwrap_or_else(|| own.clone()),
            own,
        }
    }

    fn open_settings(&mut self) {
        let app = self.app.unwrap();
        app.set_app_settings_problem("".into());
        app.set_app_settings_open(true);
        let user = self.settings.iter().map(|(s, _)| s.slack.user.as_str());
        app.set_slack_user(user.collect::<String>().into());
        app.set_slack_bot("".into());
        app.set_slack_app("".into());
        self.say_of_slack("", false);
        self.show_settings();
    }

    fn show_settings(&self) {
        let Some((s, _)) = &self.settings else {
            return;
        };
        let (idle, sessions) = (s.idle_minutes as i32, s.sessions as i32);
        let new = self.for_new();
        self.app.unwrap().set_app_settings(SettingsView {
            known: true,
            idle,
            idle_choices: settings::idle(idle),
            sessions,
            session_choices: settings::sessions(sessions),
            own: setup_view(&new.own),
            for_sessions: setup_view(&new.for_sessions),
            chosen: s.for_new.is_some(),
            notify: s.notify,
            slack: match s.slack.how {
                How::Off => 0,
                How::Notify => 1,
                How::Answer => 2,
            },
            slack_bot: self.slack.bot,
            slack_app: self.slack.app,
            slack_going: self.slack.text.as_str().into(),
            slack_bad: self.slack.bad,
        });
    }

    fn say_of_slack(&self, text: &str, failed: bool) {
        let app = self.app.unwrap();
        app.set_slack_said(text.into());
        app.set_slack_failed(failed);
    }

    /// Save the fields for Slack. An empty one for a token keeps the token there is.
    fn save_slack(&mut self) {
        let app = self.app.unwrap();
        let written = |s: slint::SharedString| Some(s.trim().to_string()).filter(|s| !s.is_empty());
        let keys = Keys {
            bot: written(app.get_slack_bot()),
            app: written(app.get_slack_app()),
        };
        let user = app.get_slack_user().trim().to_string();
        let Some((mut settings, _)) = self.settings.clone() else {
            return;
        };
        settings.slack.user = user;
        self.request(Request::Settings { settings }, |w, outcome| match outcome {
            Ok(_) => w.give_keys(keys, "Saved."),
            Err(e) => w.say_of_slack(&e, true),
        });
    }

    fn give_keys(&mut self, keys: Keys, done: &'static str) {
        self.request(Request::Slack { keys }, move |w, outcome| match outcome {
            Ok(_) => {
                let app = w.app.unwrap();
                app.set_slack_bot("".into());
                app.set_slack_app("".into());
                w.say_of_slack(done, false);
            }
            Err(e) => w.say_of_slack(&e, true),
        });
    }

    fn show_told(&self) {
        let app = self.app.unwrap();
        let role = match app.get_told_role() {
            0 => Role::Orchestrator,
            1 => Role::Delivery,
            _ => Role::Exploration,
        };
        let mut told = self.settings.iter().flat_map(|(_, told)| told);
        let text = told.find(|t| t.role == role).map(|t| t.text.as_str());
        app.set_told(settings::told(text.unwrap_or_default()));
    }

    /// Shown at once, and taken back if the hub refuses.
    fn change_settings(&mut self, change: impl FnOnce(&mut Settings)) {
        let Some((settings, _)) = &mut self.settings else {
            return;
        };
        let before = settings.clone();
        change(settings);
        let request = Request::Settings {
            settings: settings.clone(),
        };
        // The form is filled in anew the next time it is opened.
        self.app.unwrap().set_new_own(SetupView::default());
        self.show_settings();
        self.request(request, |w, outcome| {
            let problem = outcome.err().unwrap_or_default();
            if let Some((settings, _)) = w.settings.as_mut().filter(|_| !problem.is_empty()) {
                *settings = before;
                w.show_settings();
            }
            w.app.unwrap().set_app_settings_problem(problem.into());
        });
    }

    fn start(&mut self) {
        let app = self.app.unwrap();
        let folder = folder_in(&app.get_new_folder());
        if !folder.is_absolute() {
            app.set_new_problem("Give the folder's full path.".into());
            return;
        }
        let name = app.get_new_name().trim().to_string();
        let new = NewSession {
            name: if name.is_empty() {
                name_from(&folder)
            } else {
                name
            },
            role: Role::Orchestrator,
            parent: None,
            folder,
            setup: setup(&app.get_new_own()),
            for_sessions: Some(setup(&app.get_new_for_sessions())),
            // The hub says so if it can't any more.
            deliveries_in: match app.get_new_sandbox() {
                true => Where::Sandbox,
                false => Where::ThisPc,
            },
            asks: asks(app.get_new_never_asks()),
            brief: String::new(),
        };
        app.set_new_problem("".into());
        app.set_starting(true);
        self.request(Request::Create(new), |w, outcome| {
            let app = w.app.unwrap();
            app.set_starting(false);
            let id = match outcome {
                Ok(id) => id.unwrap_or_default(),
                Err(e) => return app.set_new_problem(e.into()),
            };
            let task = app.get_new_task();
            app.set_making(false);
            app.set_new_folder("".into());
            app.set_new_name("".into());
            app.set_new_task("".into());
            app.set_new_own(SetupView::default());
            app.set_new_sandbox(false);
            app.set_new_never_asks(true);
            // The hub tells of a new session before it answers.
            w.choose(&id);
            if let Some(pasted) = w.kept.pictures.remove(NEW) {
                w.kept.pictures.insert(id.clone(), pasted);
                w.show_pictures(NEW);
                w.show_pictures(&id);
            }
            // From here it is a message like any other, and stays in the box if it can't be sent.
            app.set_draft(task.clone());
            w.send(&task);
        });
    }

    fn configure(&mut self, own: &SetupView, sessions: &SetupView) {
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let s = &self.entries[at].session;
        let is_orchestrator = s.role == Role::Orchestrator;
        let request = Request::Configure {
            session: s.id.clone(),
            setup: setup(own),
            for_sessions: is_orchestrator.then(|| setup(sessions)),
        };
        self.request(request, Window::done);
    }

    fn add_repo(&mut self) {
        let app = self.app.unwrap();
        let folder = folder_in(&app.get_new_repo());
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let s = &self.entries[at].session;
        if !folder.is_absolute() {
            app.set_problem("Give the folder's full path.".into());
            return;
        }
        if all_repos(s).contains(&folder) {
            app.set_new_repo("".into());
            return;
        }
        let mut repos = s.repos.clone();
        repos.push(folder);
        self.set_repos(s.id.clone(), repos);
    }

    /// `row` 0 is the orchestrator's own folder, which stays.
    fn remove_repo(&mut self, row: usize) {
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let s = &self.entries[at].session;
        let mut repos = s.repos.clone();
        if (1..=repos.len()).contains(&row) {
            repos.remove(row - 1);
            self.set_repos(s.id.clone(), repos);
        }
    }

    fn set_repos(&self, session: String, repos: Vec<PathBuf>) {
        self.request(Request::Repos { session, repos }, |w, outcome| {
            if outcome.is_ok() {
                w.app.unwrap().set_new_repo("".into());
            }
            w.done(outcome);
        });
    }

    /// The first thing that the session asks. The next one comes when that is answered.
    fn show_need(&mut self) {
        let app = self.app.unwrap();
        let asked = self
            .find(&self.selected)
            .map(|at| &self.entries[at].session);
        let mut all = asked.map(asked_by).unwrap_or_default();
        let is_go = |a: &Asked| matches!(a, Asked::Go(..));
        let mut go = NeedView::default();
        if self.kept.plan
            && let Some(at) = all.iter().position(is_go)
            && let Some(session) = asked
        {
            // It has its place in the plan.
            let ask = all.remove(at);
            let questions = self.questions.entry(ask.id(session));
            let questions = questions.or_insert_with(|| ask.questions());
            let view = ask.view(session, questions, 0);
            go = needs::go_beside_plan(self.with_pictures(view));
        }
        let view = match asked.zip(all.first()) {
            Some((session, ask)) => {
                let questions = self.questions.entry(ask.id(session));
                let questions = questions.or_insert_with(|| ask.questions());
                let view = ask.view(session, questions, all.len() - 1);
                NeedView {
                    from: from(&self.entries, session).into(),
                    ..self.with_pictures(view)
                }
            }
            None => NeedView::default(),
        };
        if app.get_need().id != view.id || app.get_go().id != go.id {
            self.needs_moved = Some(Instant::now());
        }
        app.set_need(view);
        app.set_go(go);
    }

    fn open_plan(&mut self, open: bool) {
        self.app.unwrap().set_plan_open(open);
        self.kept.plan = open;
        self.save();
        self.show_need();
        if open {
            // It shows how pull requests are.
            self.request(Request::Look, |_, _| {});
        }
    }

    /// The plan of the orchestrator that is shown, and its sessions that aren't in it.
    fn show_plan(&mut self) {
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let session = &self.entries[at].session;
        if session.role != Role::Orchestrator {
            return;
        }
        let own = |e: &&Entry| e.session.parent.as_ref() == Some(&session.id);
        let work = |e: &Entry| Worker {
            id: e.session.id.clone(),
            light: light(e),
            about: result_in_words(e),
            pull: PullRow::of(e.session.pull.as_ref()),
            sandbox: e.session.runs_in.is_sandbox(),
            never_asks: e.session.asks.never(),
        };
        let works_on = |key: &str| {
            // The newest, if there have been several.
            let mut all = self.entries.iter().rev().filter(own);
            all.find(|e| e.session.item.as_deref() == Some(key))
                .map(work)
        };
        let finished = |key: &str| {
            let all = self.entries.iter().filter(own).map(|e| &e.session);
            is_finished(all, key)
        };
        let of_plan = session.plan.as_ref();
        let mut items = of_plan.map_or(vec![], |p| plan::rows(p, works_on, finished));
        let over = of_plan.is_some_and(|p| p.over);
        let to_start = |key: &str| {
            let all = self.entries.iter().filter(own).map(|e| &e.session);
            is_to_start(all, key)
        };
        for r in &mut items {
            if !r.skipped && !over && to_start(&r.key) {
                r.sandbox = !session.delivers_in(Some(&r.key)).is_this_pc();
                r.never_asks = session.asks.never();
                r.places = self.has_sbx || r.sandbox;
            }
        }
        let in_plan = |e: &&Entry| {
            let item = e.session.item.as_deref();
            item.is_some_and(|i| of_plan.is_some_and(|p| p.item(i).is_some()))
        };
        let others = self.entries.iter().filter(own).filter(|e| !in_plan(e));
        let mut only_explorations = true;
        let others = others.inspect(|e| only_explorations &= e.session.role == Role::Exploration);
        let others = others.map(|e| Row {
            title: e.session.name.clone(),
            about: result_in_words(e),
            light: light(e),
            session: e.session.id.clone(),
            pull: PullRow::of(e.session.pull.as_ref()),
            sandbox: e.session.runs_in.is_sandbox(),
            never_asks: e.session.asks.never(),
            ..Row::default()
        });
        let new = (items, others.collect());
        let app = self.app.unwrap();
        app.set_plan_title(of_plan.map_or("", |p| &p.title).into());
        // Only when it differs, so that it isn't drawn again for every change in some conversation.
        if self.plan != new {
            app.set_plan_tally(match new.0.is_empty() {
                true => "".into(),
                false => plan::tally(&new.0).into(),
            });
            app.set_plan_others_are(match only_explorations {
                true => "Explorations".into(),
                false => "Outside the plan".into(),
            });
            app.set_plan_numbered(new.0.iter().any(|r| !r.number.is_empty()));
            app.set_plan_items(plan::model(&new.0));
            app.set_plan_others(plan::model(&new.1));
            self.plan = new;
        }
    }

    /// What all sessions ask. Those that are shown already stay as they are, so that writing in one isn't disturbed.
    fn show_needs(&mut self) {
        let waiting = waiting(&self.entries);
        for at in (0..self.needs.row_count()).rev() {
            let old = self.needs.row_data(at).unwrap_or_default();
            if waiting.iter().all(|(s, a)| old.id != a.id(s)) {
                self.needs.remove(at);
                self.needs_moved = Some(Instant::now());
            }
        }
        for (at, (session, ask)) in waiting.into_iter().enumerate() {
            let id = ask.id(session);
            if let Some(n) = self.needs.row_data(at).filter(|n| n.id == id) {
                let (waited, long) = clock::waited(ask.since(), clock::now());
                if n.waited != waited.as_str() {
                    let waited = waited.into();
                    self.needs.set_row_data(at, NeedView { waited, long, ..n });
                }
                continue;
            }
            let questions = self.questions.entry(id).or_insert_with(|| ask.questions());
            let from = from(&self.entries, session).into();
            let view = ask.view(session, questions, 0);
            let view = self.with_pictures(view);
            self.needs.insert(at, NeedView { from, ..view });
        }
        let waits = self.needs.row_count() > 0;
        if waits && !self.waits.running() {
            let minute = Duration::from_secs(60);
            self.waits.start(TimerMode::Repeated, minute, || {
                with(|w| {
                    w.show_needs();
                    w.show_need();
                });
            });
        } else if !waits {
            self.waits.stop();
        }
    }

    fn fill_in(&mut self, need: &str, change: impl FnOnce(&Questions)) {
        let Some(q) = self.questions.get(need) else {
            return;
        };
        change(q);
        let ready = needs::is_ready(q);
        self.change_need(need, |n| NeedView { ready, ..n });
    }

    /// Wherever it is shown.
    fn change_need(&self, need: &str, change: impl Fn(NeedView) -> NeedView) {
        let app = self.app.unwrap();
        let changed = |old: NeedView| {
            let new = (old.id == need).then(|| change(old.clone()));
            new.filter(|new| *new != old)
        };
        if let Some(new) = changed(app.get_need()) {
            app.set_need(new);
        }
        if let Some(new) = changed(app.get_go()) {
            app.set_go(new);
        }
        for (at, n) in self.needs.iter().enumerate() {
            if let Some(new) = changed(n) {
                self.needs.set_row_data(at, new);
            }
        }
    }

    fn with_pictures(&self, view: NeedView) -> NeedView {
        let place = answer_to(&view.id);
        NeedView {
            pictures: self.with_answers.get(&place).cloned().unwrap_or_default(),
            pasting: self.pasting.contains_key(&place),
            ..view
        }
    }

    /// Send what the person has answered, or their go for a plan.
    fn submit(&mut self, need: &str) {
        let go = |e: &Entry| {
            let s = &e.session;
            let is_go = |a: &Asked| matches!(a, Asked::Go(..)) && a.id(s) == need;
            asked_by(s).iter().any(is_go).then(|| s.id.clone())
        };
        let Some(session) = self.entries.iter().find_map(go) else {
            return self.answer(need, needs::answer);
        };
        let place = answer_to(need);
        let answers = self.questions.get(need).and_then(needs::answers);
        if let Some(answers) = answers.filter(|_| self.is_settled())
            && !self.pasting.contains_key(&place)
        {
            let pictures = self.take_pictures(&place);
            let request = Request::Go {
                session,
                answers: answers.into_iter().map(|(_, a)| a).collect(),
                pictures: pictures.clone(),
            };
            self.request(request, move |w, outcome| {
                w.answered(&place, pictures, outcome);
            });
        }
    }

    /// The second click of a double click must not answer the request that came up under it.
    fn is_settled(&self) -> bool {
        let settled = |at: Instant| at.elapsed() > Duration::from_millis(500);
        self.needs_moved.is_none_or(settled)
    }

    fn answer(&mut self, need: &str, answer: impl FnOnce(&Questions) -> Option<Answer>) {
        if !self.is_settled() {
            return;
        }
        let asks = |e: &&Entry| {
            let questions = &e.session.questions;
            e.session.needs.iter().any(|n| n.id == need) || questions.iter().any(|q| q.id == need)
        };
        let Some(entry) = self.entries.iter().find(asks) else {
            return;
        };
        let Some(answer) = self.questions.get(need).and_then(answer) else {
            return;
        };
        let (session, need, place) = (entry.session.id.clone(), need.to_string(), answer_to(need));
        let mut pictures = vec![];
        if matches!(answer, Answer::Choose(_)) {
            if self.pasting.contains_key(&place) {
                return;
            }
            pictures = self.take_pictures(&place);
        }
        let request = Request::Answer {
            session,
            need: need.clone(),
            answer,
            pictures: pictures.clone(),
        };
        self.request(request, move |w, outcome| {
            if outcome.is_ok() {
                w.questions.remove(&need);
            }
            w.answered(&place, pictures, outcome);
        });
    }

    /// The hub may tell that the need is gone before it answers, and that must not remove what was just sent.
    fn take_pictures(&mut self, place: &str) -> Vec<String> {
        let taken = self.kept.pictures.remove(place).unwrap_or_default();
        if !taken.is_empty() {
            self.save();
            self.show_pictures(place);
        }
        taken
    }

    fn answered(&mut self, place: &str, pictures: Vec<String>, outcome: Outcome) {
        if outcome.is_err() && !pictures.is_empty() {
            self.add_pictures(place, pictures);
        }
        self.done(outcome);
    }

    fn fold(&mut self, id: &str) {
        if !self.turned.remove(id) {
            self.turned.insert(id.into());
        }
        self.show_rows();
    }

    fn show_list(&mut self) {
        self.show_account();
        self.show_used();
        self.show_rows();
        self.show_needs();
        self.show_plan();
        self.watch();
    }

    /// The list on the left.
    fn show_rows(&self) {
        let mut rows = list(&self.entries, &self.turned, &self.selected);
        rows.extend(list_archived(&self.archived, &self.turned, seconds()));
        // Only what differs, so that the list isn't drawn again for every change in some conversation.
        for (at, row) in rows.iter().enumerate() {
            match self.list.row_data(at) {
                Some(old) if old == *row => {}
                Some(_) => self.list.set_row_data(at, row.clone()),
                None => self.list.push(row.clone()),
            }
        }
        while self.list.row_count() > rows.len() {
            self.list.remove(rows.len());
        }
    }

    /// Have a field in the list in place of an orchestrator's name.
    fn begin_rename(&self, id: &str) {
        let Some(at) = self.find(id) else {
            return;
        };
        let app = self.app.unwrap();
        app.set_rename_problem("".into());
        app.set_renamed_to(self.entries[at].session.name.as_str().into());
        app.set_renaming(id.into());
    }

    /// The field stays until the hub has the name.
    fn rename(&self, id: &str, name: &str) {
        let (session, name) = (id.to_string(), name.trim().to_string());
        let app = self.app.unwrap();
        let same = |at: usize| self.entries[at].session.name == name;
        if name.is_empty() || self.find(id).is_some_and(same) {
            return app.set_renaming("".into());
        }
        let id = session.clone();
        self.request(Request::Rename { session, name }, move |w, outcome| {
            let app = w.app.unwrap();
            // Another may be in the field by now.
            if app.get_renaming() != id.as_str() {
                return;
            }
            match outcome {
                Ok(_) => app.set_renaming("".into()),
                Err(e) => app.set_rename_problem(e.into()),
            }
        });
    }

    /// The text stays in the box until the hub has it.
    fn send(&mut self, text: &str) {
        let app = self.app.unwrap();
        if app.get_sending() || self.find(&self.selected).is_none() {
            return;
        }
        if self.pasting.contains_key(&self.selected) {
            self.send_when_pasted = Some(self.selected.clone());
            return;
        }
        let pictures = self.kept.pictures.get(&self.selected);
        let pictures = pictures.cloned().unwrap_or_default();
        if text.trim().is_empty() && pictures.is_empty() {
            return;
        }
        app.set_sending(true);
        app.set_problem("".into());
        let (session, text) = (self.selected.clone(), text.to_string());
        let request = Request::Send {
            session: session.clone(),
            text: text.clone(),
            pictures: pictures.clone(),
        };
        self.request(request, move |w, outcome| {
            w.sent(&session, &text, &pictures, outcome);
        });
    }

    /// Take a picture from the clipboard. False when there is text, or nothing that can be a picture.
    fn paste(&mut self, place: &str) -> bool {
        let Some(found) = pictures::on_clipboard() else {
            return false;
        };
        let app = self.app.unwrap();
        if place == NEW && app.get_starting() {
            return true;
        }
        let place = place.to_string();
        *self.pasting.entry(place.clone()).or_default() += 1;
        self.tell_of_picture(&place, None);
        self.show_pictures(&place);
        // A large one takes a moment to read and pack.
        std::thread::spawn(move || {
            let saved = found.save();
            later(move |w| w.pasted(&place, saved));
        });
        true
    }

    fn pasted(&mut self, place: &str, (names, problem): (Vec<String>, Option<String>)) {
        if let Some(n) = self.pasting.get_mut(place) {
            *n -= 1;
            if *n == 0 {
                self.pasting.remove(place);
            }
        }
        self.add_pictures(place, names);
        let failed = problem.is_some();
        if failed {
            self.tell_of_picture(place, problem);
        }
        let waits = self.send_when_pasted.as_deref() == Some(place);
        if waits && !self.pasting.contains_key(place) {
            self.send_when_pasted = None;
            // Without the picture the message may make no sense.
            if !failed {
                self.send(&self.app.unwrap().get_draft());
            }
        }
    }

    fn tell_of_picture(&self, place: &str, problem: Option<String>) {
        let app = self.app.unwrap();
        let problem = problem.unwrap_or_default().into();
        match place {
            NEW => app.set_new_problem(problem),
            _ => app.set_problem(problem),
        }
    }

    fn add_pictures(&mut self, place: &str, names: Vec<String>) {
        let all = self.kept.pictures.entry(place.into()).or_default();
        all.extend(names);
        // The question may have been withdrawn meanwhile.
        let need = place.strip_prefix(ANSWER);
        if need.is_some_and(|need| !self.is_asked(need)) {
            return self.drop_pictures(place);
        }
        self.save();
        self.show_pictures(place);
    }

    fn is_asked(&self, need: &str) -> bool {
        let sessions = self.entries.iter().map(|e| &e.session);
        let mut all = sessions.flat_map(|s| asked_by(s).into_iter().map(|a| a.id(s)));
        all.any(|id| id == need)
    }

    fn remove_picture(&mut self, place: &str, n: usize) {
        let app = self.app.unwrap();
        // The hub may have it already.
        let on_its_way = match place {
            NEW => app.get_starting(),
            _ => app.get_sending() && place == self.selected,
        };
        let all = self.kept.pictures.entry(place.into()).or_default();
        if n < all.len() && !on_its_way {
            pictures::delete(&all.remove(n));
        }
        self.save();
        self.show_pictures(place);
    }

    /// Nobody can send them any more.
    fn drop_pictures(&mut self, place: &str) {
        self.with_answers.remove(place);
        if let Some(all) = self.kept.pictures.remove(place) {
            all.iter().for_each(|p| pictures::delete(p));
            self.save();
        }
    }

    /// Those that were pasted in a place and aren't sent.
    fn show_pictures(&mut self, place: &str) {
        let app = self.app.unwrap();
        let all = self.kept.pictures.get(place);
        let all = all.into_iter().flatten().map(|p| pictures::load_small(p));
        let all = ModelRc::new(VecModel::from_iter(all));
        let pasting = self.pasting.contains_key(place);
        if let Some(need) = place.strip_prefix(ANSWER) {
            self.with_answers.insert(place.into(), all);
            self.change_need(need, |n| self.with_pictures(n));
        } else if place == NEW {
            app.global::<Pasting>().set_for_new(all);
            app.global::<Pasting>().set_more_for_new(pasting);
        } else if place == self.selected {
            app.set_pictures(all);
            app.set_pasting(pasting);
        }
    }

    fn sent(&mut self, session: &str, text: &str, pictures: &[String], outcome: Outcome) {
        let app = self.app.unwrap();
        app.set_sending(false);
        let here = self.selected == session;
        if let Err(e) = outcome {
            let name = self.find(session).map(|at| &self.entries[at].session.name);
            app.set_problem(match name {
                Some(name) if !here => format!("The message to {name} was not sent. {e}").into(),
                _ => format!("Not sent. {e}").into(),
            });
            return;
        }
        // More may have been pasted or written since.
        if let Some(left) = self.kept.pictures.get_mut(session) {
            left.retain(|p| !pictures.contains(p));
        }
        let rest = |now: &str| {
            now.strip_prefix(text)
                .unwrap_or(now)
                .trim_start()
                .to_string()
        };
        if here {
            self.show_pictures(session);
            app.set_draft(rest(&app.get_draft()).into());
            app.invoke_show_end();
        } else if let Some(draft) = self.drafts.get_mut(session) {
            *draft = rest(draft);
        }
        self.save();
    }

    /// The commands that fit what is in the message box.
    fn show_menu(&mut self) {
        let app = self.app.unwrap();
        if self.menu.show(&app, &self.selected, &app.get_draft()) {
            let session = self.selected.clone();
            let request = Request::Wake {
                session: session.clone(),
            };
            self.request(request, move |w, outcome| {
                if outcome.is_err() {
                    w.menu.not_woken(&session);
                }
                w.done(outcome);
            });
        }
    }

    fn ask_to_interrupt(&mut self) {
        let at = self.find(&self.selected);
        if at.is_some_and(|at| is_busy(&self.entries[at].session)) {
            self.to_interrupt = Some(self.selected.clone());
            self.app.unwrap().invoke_show_interrupt();
        }
    }

    /// The person has said yes.
    fn interrupt(&mut self) {
        let Some(session) = self.to_interrupt.take() else {
            return;
        };
        self.stopping.insert(session.clone());
        self.show_session();
        let id = session.clone();
        self.request(Request::Interrupt { session }, move |w, outcome| {
            if outcome.is_err() {
                w.stopping.remove(&id);
                w.show_session();
            }
            w.done(outcome);
        });
    }

    /// What the person was asked about is over, or out of sight.
    fn call_off_interrupt(&mut self) {
        if self.to_interrupt.take().is_some() {
            self.app.unwrap().invoke_call_off_interrupt();
        }
    }

    /// Between two turns the session is always told of as resting, also when the next one begins at once.
    fn follow_turn(&mut self, session: &Session) {
        if !is_busy(session) {
            self.stopping.remove(&session.id);
            if self.to_interrupt.as_ref() == Some(&session.id) {
                self.call_off_interrupt();
            }
        }
    }

    /// Once the session's process has ended, the conversation opens in a terminal.
    fn open_in_terminal(&mut self) {
        let session = self.selected.clone();
        let id = session.clone();
        self.request(Request::ToTerminal { session }, move |w, outcome| {
            let run = outcome.as_ref().ok().and_then(|run| run.as_deref());
            let run = run.and_then(|run| serde_json::from_str(run).ok());
            if let Some(run) = run {
                w.app.unwrap().set_settings_open(false);
                w.to_open = Some((id, run));
                w.open_terminal();
            }
            w.done(outcome);
        });
    }

    /// The hub's answer and the session's new state can come in any order.
    fn open_terminal(&mut self) {
        let Some((id, _)) = &self.to_open else {
            return;
        };
        let state = self.find(id).map(|at| self.entries[at].session.state);
        match state {
            Some(State::Idle | State::Stopped) => return,
            Some(State::Terminal) => {}
            // Something was said to it meanwhile.
            _ => self.to_open = None,
        }
        if let Some((_, run)) = self.to_open.take()
            && let Err(e) = run.open()
        {
            self.done(Err(format!("The terminal did not open: {e}")));
        }
    }

    fn take_back(&mut self) {
        let session = self.selected.clone();
        self.request(Request::FromTerminal { session }, Window::done);
    }

    fn notifies(&self) -> bool {
        self.settings.as_ref().is_some_and(|(s, _)| s.notify)
    }

    /// Tell the person soon if something new needs them.
    fn watch(&mut self) {
        let now: Vec<_> = calls(&self.entries).into_iter().map(|c| c.name).collect();
        if self.untold.is_any(&now) && !self.to_tell.running() {
            self.to_tell
                .start(TimerMode::SingleShot, Duration::from_secs(2), || {
                    with(|w| {
                        if let Some((title, text)) = w.news() {
                            notify(&title, &text);
                        }
                    });
                });
        }
    }

    /// What to say of what is new and still needs the person. Nothing if they have the window in front of them, or don't
    /// want to hear of it. Then it isn't new later either.
    fn news(&mut self) -> Option<(String, String)> {
        let mut new = calls(&self.entries);
        new.retain(|c| self.untold.take(&c.name));
        let in_front = self.app.unwrap().global::<Slots>().get_in_front();
        if in_front || !self.notifies() {
            return None;
        }
        let first = new.first()?;
        let sessions: HashSet<_> = new.iter().map(|c| &c.session.id).collect();
        if sessions.len() > 1 {
            // "Needs you" has no errors.
            let all_failed = new.iter().all(|c| c.is_error);
            self.told = all_failed.then(|| first.session.id.clone());
            return Some((
                "Session hub".into(),
                format!("{} sessions need you", sessions.len()),
            ));
        }
        self.told = Some(first.session.id.clone());
        Some((from(&self.entries, first.session), first.what.into()))
    }

    /// Keep what the window should know the next time it is opened.
    pub fn save(&mut self) {
        let Some(file) = &self.file else { return };
        let mut drafts = self.drafts.clone();
        if !self.selected.is_empty() {
            let shown = self.app.unwrap().get_draft();
            drafts.insert(self.selected.clone(), shown.into());
        }
        drafts.retain(|_, text| !text.trim().is_empty());
        self.kept.drafts = drafts;
        self.kept.pictures.retain(|_, all| !all.is_empty());
        self.kept.save(file);
    }

    /// For requests with nothing to say when they go well.
    fn done(&mut self, outcome: Outcome) {
        let problem = outcome.err().unwrap_or_default();
        self.app.unwrap().set_problem(problem.into());
    }

    fn request(&self, r: Request, then: impl FnOnce(&mut Window, Outcome) + Send + 'static) {
        (self.ask)(r, Box::new(move |o| later(move |w| then(w, o))));
    }
}

/// Run something with the window, on its own thread.
pub fn later(f: impl FnOnce(&mut Window) + Send + 'static) {
    // It only fails when the window is closing.
    let _ = slint::invoke_from_event_loop(move || with(f));
}

pub fn with<R: Default>(f: impl FnOnce(&mut Window) -> R) -> R {
    WINDOW
        .with_borrow_mut(|w| w.as_mut().map(f))
        .unwrap_or_default()
}

/// Since 1970.
fn seconds() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |d| d.as_secs())
}

/// Let go of the conversations that weren't shown lately, now that this one is.
fn let_go(entries: &mut [Entry], recent: &mut Vec<String>, shown: &str) {
    recent.retain(|id| id != shown);
    recent.insert(0, shown.into());
    recent.truncate(HELD);
    for e in entries {
        if !recent.contains(&e.session.id) {
            e.conversation = None;
        }
    }
}

fn ends_in_error(items: &[Item]) -> bool {
    items.last().is_some_and(Item::is_failure)
}

/// Let the person pick a folder. On a thread of its own, since the dialog would stop the window from being drawn.
fn browse(adding: bool) {
    #[cfg(windows)]
    std::thread::spawn(move || {
        let Some(folder) = rfd::FileDialog::new().pick_folder() else {
            return;
        };
        later(move |w| {
            let app = w.app.unwrap();
            if adding {
                app.set_new_repo(path_text(&folder));
            } else {
                app.set_new_folder(path_text(&folder));
            }
        });
    });
    let _ = adding;
}

/// The last part of a path, also of a made-up one from Windows.
pub fn name_of(folder: &Path) -> String {
    let path = folder.to_string_lossy();
    path.rsplit(['/', '\\']).next().unwrap_or("").into()
}

/// As the person wrote or pasted it.
fn folder_in(text: &str) -> PathBuf {
    text.trim().trim_matches('"').into()
}

fn path_text(path: &Path) -> SharedString {
    path.to_string_lossy().as_ref().into()
}

/// An orchestrator's own folder first.
fn all_repos(s: &Session) -> Vec<PathBuf> {
    std::iter::once(&s.folder)
        .chain(&s.repos)
        .cloned()
        .collect()
}

fn name_from(folder: &Path) -> String {
    let last = folder.file_name().unwrap_or(folder.as_os_str());
    last.to_string_lossy().chars().take(60).collect()
}

fn setup_view(s: &Setup) -> SetupView {
    SetupView {
        model: s.model.as_str().into(),
        mode: s.mode.word().into(),
    }
}

fn setup(v: &SetupView) -> Setup {
    let mode = serde_json::from_value(v.mode.as_str().into());
    Setup {
        model: v.model.as_str().into(),
        // The window only has the hub's own words, and this is the one that asks.
        mode: mode.unwrap_or(Mode::Manual),
    }
}

/// `Team plan · 5 hours 43%, 2 h left · week 12%`
fn account_in_words(a: &Account, now: SystemTime) -> String {
    let mut parts = vec![];
    if let Some(plan) = &a.plan {
        let mut plan = plan.clone();
        if let Some(first) = plan.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        parts.push(format!("{plan} plan"));
    }
    let now = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    for l in &a.limits {
        let window = match l.window {
            Period::FiveHours => "5 hours",
            Period::Week => "week",
        };
        let left = l.resets.filter(|_| l.window == Period::FiveHours);
        let left = match left
            .and_then(|r| r.checked_sub(now))
            .map(|s| s.div_ceil(60))
        {
            Some(minutes) if minutes < 60 => format!(", {minutes} min left"),
            Some(minutes) => format!(", {} h left", minutes.div_ceil(60)),
            None => String::new(),
        };
        // A line isn't broken inside one of them.
        parts.push(format!("{window}\u{a0}{:.0}%{left}", l.used));
    }
    parts.join(" · ")
}

/// What an orchestrator has used, its sessions included. Nothing for another session.
fn used_by(all: &[Entry], at: usize) -> String {
    let s = &all[at].session;
    if s.role != Role::Orchestrator {
        return String::new();
    }
    let own = |o: &&Entry| o.session.id == s.id || o.session.parent.as_ref() == Some(&s.id);
    let used: Used = all.iter().filter(own).map(|e| &e.session.used).collect();
    match worth(used.total) {
        none if none.is_empty() => none,
        worth => format!("Use {worth}"),
    }
}

/// `31 Dec 03:40 · c3f822c`, from what `crates/version` says.
pub fn build_in_words(version: &str) -> String {
    let mut parts = version.split(' ');
    let commit = parts.next().unwrap_or_default();
    match parts.next().and_then(|at| at.parse().ok()) {
        Some(at) => {
            let changed = parts.next().map_or("", |_| ", changed");
            format!("{} · {commit}{changed}", clock::day_and_time(at))
        }
        // Built without git, or before the commit was kept.
        None => format!("version {version}"),
    }
}

/// Claude Code's word for not asking for permission.
const NEVER: &str = "bypassPermissions";

fn asks(never: bool) -> Asks {
    match never {
        true => Asks::Never,
        false => Asks::AsChosen,
    }
}

/// What Claude Code says that it runs with, and before it has said so what was chosen.
fn runs_with(s: &Session) -> String {
    let (model, mode) = match &s.actual {
        Some(a) => (a.model.as_str(), a.mode.as_str()),
        None if s.runs_in.is_sandbox() && s.asks.never() => (s.setup.model.as_str(), NEVER),
        None => (s.setup.model.as_str(), s.setup.mode.word()),
    };
    let mode = match mode {
        "plan" => "only plans",
        "manual" => "asks first",
        "acceptEdits" => "edits freely",
        NEVER => "never asks",
        other => other,
    };
    format!("{}, {mode}", model.trim_start_matches("claude-"))
}

/// Everything that waits for the person, the oldest first. Not what sessions of an orchestrator that is put away wait
/// for.
fn waiting(entries: &[Entry]) -> Vec<(&Session, Asked<'_>)> {
    let away = |id: &String| {
        let mut all = entries.iter().map(|e| &e.session);
        all.any(|s| s.put_away && s.id == *id)
    };
    let of = |e| {
        let Entry { session, .. }: &Entry = e;
        asked_by(session).into_iter().map(move |a| (session, a))
    };
    let here = entries
        .iter()
        .filter(|e| !e.session.parent.as_ref().is_some_and(away));
    let mut all: Vec<_> = here.flat_map(of).collect();
    all.sort_by_key(|(_, a)| a.since());
    all
}

/// Something to call for the person about.
struct Call<'a> {
    session: &'a Session,
    name: Name,
    /// What it is, and nothing of what it says: others may see the screen.
    what: &'static str,
    is_error: bool,
}

/// What waits for the person, and what an error has stopped.
fn calls(entries: &[Entry]) -> Vec<Call<'_>> {
    let asks = waiting(entries).into_iter().map(|(session, ask)| Call {
        session,
        name: Name::of(session, &ask),
        what: match &ask {
            Asked::Need(n) if !n.is_question() => "Wants permission",
            Asked::Need(_) | Asked::Question(_) => "Asks you",
            Asked::Go(..) => "Plan waits for your go",
            Asked::Review(..) => "Waits for your decision",
        },
        is_error: false,
    });
    let failed = entries.iter().filter(|e| light(e) == Light::Failed);
    let failed = failed.map(|e| &e.session).filter(|s| {
        let parent = s.parent.as_deref();
        let of = |p: &Session| Some(p.id.as_str()) == parent && p.put_away;
        !s.put_away && !entries.iter().any(|e| of(&e.session))
    });
    let failed = failed.map(|session| Call {
        session,
        name: Name::of_error(session),
        what: "Stopped by an error",
        is_error: true,
    });
    asks.chain(failed).collect()
}

/// The person has clicked a notification. Not with the window at hand, since the callbacks ask for it.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn open_told() {
    let to = with(|w| {
        let there = w.told.clone().filter(|id| w.find(id).is_some());
        Some((w.app.upgrade()?, there))
    });
    match to {
        Some((app, Some(id))) => app.invoke_open_session(id.into()),
        Some((app, None)) => app.invoke_open_needs(),
        None => {}
    }
}

fn notify(title: &str, text: &str) {
    #[cfg(windows)]
    crate::notify::say(title, text);
    #[cfg(not(windows))]
    println!("{title}: {text}");
}

/// Each orchestrator with its sessions under it, and last those that are put away.
fn list(entries: &[Entry], turned: &HashSet<String>, selected: &str) -> Vec<SessionRow> {
    let is_away = |e: &&Entry| e.session.put_away;
    let mut rows = part_of_list(entries, turned, selected, false);
    let away = entries.iter().filter(is_away).count();
    if away > 0 {
        let is_folded = !turned.contains(PUT_AWAY);
        rows.push(SessionRow {
            id: PUT_AWAY.into(),
            name: format!("Put away ({away})").into(),
            heading: true,
            can_fold: true,
            folded: is_folded,
            ..Default::default()
        });
        if !is_folded {
            rows.extend(part_of_list(entries, turned, selected, true));
        }
    }
    rows
}

/// Those in zip files, below all others.
fn list_archived(all: &[Archived], turned: &HashSet<String>, now: u64) -> Vec<SessionRow> {
    if all.is_empty() {
        return vec![];
    }
    let is_folded = !turned.contains(ARCHIVED);
    let mut rows = vec![SessionRow {
        id: ARCHIVED.into(),
        name: format!("Archived ({})", all.len()).into(),
        heading: true,
        can_fold: true,
        folded: is_folded,
        ..Default::default()
    }];
    let row = |a: &Archived| SessionRow {
        id: a.file.as_str().into(),
        name: a.name.as_str().into(),
        about: words::of_archived(a, now).into(),
        light: if a.problem.is_empty() {
            Light::Off
        } else {
            Light::Failed
        },
        archived: true,
        busy: a.busy,
        ..Default::default()
    };
    if !is_folded {
        rows.extend(all.iter().map(row));
    }
    rows
}

fn part_of_list(
    entries: &[Entry],
    turned: &HashSet<String>,
    selected: &str,
    away: bool,
) -> Vec<SessionRow> {
    let mut rows = vec![];
    let parent_of = |e: &Entry| {
        let parent = e.session.parent.as_ref()?;
        entries.iter().position(|p| &p.session.id == parent)
    };
    for (at, top) in entries.iter().enumerate() {
        if parent_of(top).is_some() || top.session.put_away != away {
            continue;
        }
        let own: Vec<&Entry> = entries
            .iter()
            .filter(|e| parent_of(e) == Some(at))
            .collect();
        let is_folded = turned.contains(&top.session.id);
        let (light, about) = together(top, &own);
        rows.push(SessionRow {
            light,
            about: about.into(),
            can_fold: !own.is_empty(),
            folded: is_folded,
            away,
            ..row(top)
        });
        if is_folded {
            continue;
        }
        let child = |e: &Entry| SessionRow {
            child: true,
            name: title(entries, e).into(),
            ..row(e)
        };
        // One alone takes no less room as "1 done".
        let folds = own.iter().filter(|e| is_done(e)).count() > 1;
        let key = done_under(&top.session.id);
        let open = turned.contains(&key);
        // The one that is shown stays in sight.
        let (done, others): (Vec<&Entry>, Vec<&Entry>) = own
            .into_iter()
            .partition(|e| folds && is_done(e) && (open || e.session.id != selected));
        rows.extend(others.into_iter().map(child));
        if folds {
            rows.push(SessionRow {
                id: key.into(),
                name: format!("{} done", done.len()).into(),
                child: true,
                heading: true,
                can_fold: true,
                folded: !open,
                ..Default::default()
            });
        }
        if open {
            rows.extend(done.into_iter().map(child));
        }
    }
    rows
}

fn row(e: &Entry) -> SessionRow {
    SessionRow {
        id: e.session.id.as_str().into(),
        name: e.session.name.as_str().into(),
        about: state_in_words(e).into(),
        light: light(e),
        sandbox: e.session.runs_in.is_sandbox(),
        ..Default::default()
    }
}

fn waits_for_go(e: &Entry) -> bool {
    let all = asked_by(&e.session);
    all.iter().any(|a| matches!(a, Asked::Go(..)))
}

/// It has a question that doesn't stop it.
fn asks_meanwhile(e: &Entry) -> bool {
    let all = asked_by(&e.session);
    all.iter().any(|a| matches!(a, Asked::Question(_)))
}

/// Its pull request is merged, also if it hasn't heard of that itself.
fn is_merged(e: &Entry) -> bool {
    let kind = e.session.reported.as_ref().map(|r| r.kind.as_str());
    let merged = e.session.pull.as_ref().is_some_and(Pull::is_merged);
    merged && is_resting(e) && matches!(kind, Some("PR" | "IN_REVIEW"))
}

/// In a turn, which can be interrupted.
fn is_busy(s: &Session) -> bool {
    matches!(s.state, State::Working | State::Waiting)
}

/// Whether nothing more is expected from it, so that it needn't take room in the list.
fn is_done(e: &Entry) -> bool {
    light(e) == Light::Done && is_resting(e) && asked_by(&e.session).is_empty()
}

fn light(e: &Entry) -> Light {
    if waits_for_go(e)
        || asks_meanwhile(e)
        || e.session.review().is_some()
        || e.session.can_start_afresh()
    {
        return Light::Waiting;
    }
    match e.session.state {
        State::Waiting => Light::Waiting,
        State::Working => Light::Working,
        _ if e.failed => Light::Failed,
        _ if is_merged(e) => Light::Done,
        _ if e
            .session
            .reported
            .as_ref()
            .is_some_and(|r| r.kind == "DONE") =>
        {
            Light::Done
        }
        _ if is_paused(e) => Light::Paused,
        State::Idle => Light::Ready,
        State::Stopped | State::Queued | State::Terminal => Light::Off,
    }
}

/// How it is with an orchestrator and its sessions: what matters most to the person.
fn together(top: &Entry, own: &[&Entry]) -> (Light, String) {
    let asked = |e: &Entry| asked_by(&e.session).len();
    let from_sessions: usize = match top.session.put_away {
        true => 0,
        false => own.iter().map(|e| asked(e)).sum(),
    };
    let lit = |l: Light| own.iter().filter(|e| light(e) == l).count();
    match (asked(top) + from_sessions, light(top)) {
        (n, _) if from_sessions > 0 => {
            let need = if n == 1 { "needs" } else { "need" };
            (Light::Waiting, format!("{n} {need} you"))
        }
        (0, Light::Failed) => (Light::Failed, state_in_words(top)),
        (0, _) if lit(Light::Failed) > 0 => {
            let n = lit(Light::Failed);
            (Light::Failed, format!("{n} stopped by an error"))
        }
        (0, _) if lit(Light::Working) > 0 => {
            let n = lit(Light::Working);
            (Light::Working, format!("{n} running"))
        }
        (0, l) if l != Light::Working && lit(Light::Paused) > 0 => {
            let n = lit(Light::Paused);
            (Light::Paused, format!("{n} waiting"))
        }
        (_, l) => (l, state_in_words(top)),
    }
}

/// Where a request comes from: a session, after its orchestrator.
fn from(entries: &[Entry], session: &Session) -> String {
    let find = |id: &str| entries.iter().find(|e| e.session.id == id);
    let own = find(&session.id).map_or(session.name.clone(), |e| title(entries, e));
    match session.parent.as_deref().and_then(find) {
        Some(parent) => format!("{} / {own}", parent.session.name),
        None => own,
    }
}

/// What a session is called: the item in the plan that it works on, or else its own name.
fn title(entries: &[Entry], e: &Entry) -> String {
    let of_plan = || {
        let parent = e.session.parent.as_ref()?;
        let parent = entries.iter().find(|p| p.session.id == *parent)?;
        let (plan, key) = (parent.session.plan.as_ref()?, e.session.item.as_ref()?);
        let item = plan.item(key)?;
        Some(hub_core::plan::full_title(plan, item))
    };
    of_plan().unwrap_or_else(|| e.session.name.clone())
}

/// Its state in a few words, and what came of its work if it has said so.
fn result_in_words(e: &Entry) -> String {
    match &e.session.reported {
        Some(r) if is_merged(e) => words::of_report("merged", &r.summary),
        Some(r) if is_resting(e) && !is_paused(e) && e.session.role != Role::Exploration => {
            words::of_report(&r.kind, &r.summary)
        }
        _ => state_in_words(e),
    }
}

/// Between two turns, with something under way that it goes on after. A question to the orchestrator says more.
fn is_paused(e: &Entry) -> bool {
    let kind = e.session.reported.as_ref().map(|r| r.kind.as_str());
    let waits_for_others = matches!(kind, Some("QUESTION" | "BLOCKED" | "DONE" | "PARKED"));
    let resting = e.session.state == State::Idle && !e.failed;
    resting && e.session.under_way && !waits_for_others && !is_merged(e)
}

fn is_resting(e: &Entry) -> bool {
    matches!(e.session.state, State::Idle | State::Stopped) && !e.failed
}

fn state_in_words(e: &Entry) -> String {
    if e.session.needs.is_empty() && waits_for_go(e) {
        return "Plan waits for your go".into();
    }
    if e.session.needs.is_empty() && asks_meanwhile(e) {
        return "Asks you".into();
    }
    if e.session.can_start_afresh() {
        return "Ready to start afresh".into();
    }
    let reported = e.session.reported.as_ref().map(|r| r.kind.as_str());
    match e.session.state {
        State::Waiting if e.session.needs.first().is_some_and(Need::is_question) => "Asks you",
        State::Waiting => "Wants permission",
        State::Working => {
            let steps = &e.session.steps;
            return match (reported, now(steps)) {
                (Some("IN_REVIEW"), Some(at)) => {
                    format!("In review, {} of {}", at + 1, steps.len())
                }
                (Some("IN_REVIEW"), None) => "In review".into(),
                (_, Some(_)) => progress(steps).unwrap_or_default(),
                _ => "Working".into(),
            };
        }
        State::Idle if is_paused(e) && e.session.review().is_none() => {
            return match progress(&e.session.steps) {
                Some(at) => format!("Waiting, {at}"),
                None => "Waiting".into(),
            };
        }
        State::Queued => "Waits for its turn",
        State::Terminal => "Open in a terminal",
        State::Idle | State::Stopped if e.failed => "Stopped by an error",
        State::Idle | State::Stopped => match reported {
            Some("DONE") if e.session.role == Role::Exploration => "Reported back",
            Some("QUESTION") => "Asked the orchestrator",
            _ if is_merged(e) => "Merged",
            _ if e.session.review().is_some() => "Waits for your decision",
            Some(kind) => return words::of_kind(kind),
            None if e.session.state == State::Idle => "Ready",
            None => "Asleep",
        },
    }
    .into()
}

/// What stands under a session's name: the repositories, or what kind of session it is.
fn about(s: &Session) -> String {
    match s.role {
        Role::Orchestrator => all_repos(s)
            .iter()
            .map(|f| name_of(f))
            .collect::<Vec<_>>()
            .join(", "),
        Role::Delivery => "Delivery".into(),
        Role::Exploration => "Exploration".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::session::Reported;
    use serde_json::json;

    #[test]
    fn an_orchestrator_has_used_what_its_sessions_have() {
        assert_eq!(worth(0), "");
        assert_eq!(worth(4_999), "worth less than $0.01 at API prices");
        assert_eq!(worth(5_000), "worth $0.01 at API prices");
        assert_eq!(worth(12_995_000), "worth $13.00 at API prices");
        let mut all = entries();
        for (e, n) in all.iter_mut().zip(1..) {
            e.session.used = Used {
                total: n * 1_000_000,
                ..Used::default()
            };
        }
        // `checkout` is the first, and its four sessions come after it.
        assert_eq!(used_by(&all, 0), "Use worth $15.00 at API prices");
        assert_eq!(used_by(&all, 1), "");
    }

    fn entries() -> Vec<Entry> {
        let samples = crate::samples::samples().into_iter();
        let entry = |s: crate::samples::Sample| Entry {
            session: s.session,
            conversation: None,
            failed: false,
        };
        samples.map(entry).collect()
    }

    #[test]
    fn sessions_are_under_their_orchestrator() {
        let mut all = entries();
        // One that was started later comes under the first all the same.
        let late = all.remove(1);
        let name = title(&all, &late);
        assert_eq!(name, "#1412 Pay with gift cards");
        all.push(late);
        let rows = list(&all, &HashSet::new(), "");
        assert_eq!(rows.len(), all.len());
        let place = |n: &str| rows.iter().position(|r| r.name == n).unwrap();
        assert!(place(&name) < place("stock-service"));
        assert!(rows[place(&name)].child && !rows[place("checkout")].child);
    }

    #[test]
    fn a_folded_orchestrator_shows_what_hides_under_it() {
        let mut all = entries();
        let turned = HashSet::from([all[0].session.id.clone()]);
        let rows = list(&all, &turned, "");
        assert_eq!(
            (rows[0].light, rows[0].about.as_str()),
            (Light::Waiting, "3 need you")
        );
        assert!(rows.iter().all(|r| !r.name.contains("#1412")));
        // Then what is running, and last how it is with the orchestrator itself.
        for e in &mut all {
            e.session.needs.clear();
            if e.session.state == State::Waiting {
                e.session.state = State::Idle;
            }
        }
        assert_eq!(list(&all, &turned, "")[0].about, "1 running");
        all[2].session.state = State::Idle;
        let row = list(&all, &turned, "").remove(0);
        assert_eq!((row.light, &*row.about), (Light::Paused, "1 waiting"));
        all[3].session.under_way = false;
        assert_eq!(list(&all, &turned, "")[0].about, "Ready");
    }

    #[test]
    fn a_working_session_says_which_step_it_is_at() {
        let mut all = entries();
        let e = &mut all[2];
        e.session.steps.clear();
        assert_eq!(state_in_words(e), "Working");
        let step = |text: &str, state: &str| json!({"text":text,"state":state});
        let input = json!({"steps":[step("Build", "done"), step("Watch CI", "now")]});
        e.session.steps = hub_core::steps::read(&input).unwrap();
        assert_eq!(state_in_words(e), "2 of 2: Watch CI");
        e.session.reported = Some(Reported {
            kind: "IN_REVIEW".into(),
            ..Reported::default()
        });
        assert_eq!(state_in_words(e), "In review, 2 of 2");
        e.session.state = State::Idle;
        assert_eq!(state_in_words(e), "Waits for your decision");
        assert_eq!(light(e), Light::Waiting);
        e.session.reported.as_mut().unwrap().seen = true;
        assert_eq!(state_in_words(e), "In review");
        // A command that it started runs on, such as one that follows the checks.
        e.session.under_way = true;
        assert_eq!(result_in_words(e), "Waiting, 2 of 2: Watch CI");
        assert_eq!(light(e), Light::Paused);
        e.session.reported.as_mut().unwrap().seen = false;
        assert_eq!(state_in_words(e), "Waits for your decision");
        assert_eq!(light(e), Light::Waiting);
        e.session.reported.as_mut().unwrap().kind = "QUESTION".into();
        assert_eq!(state_in_words(e), "Asked the orchestrator");
        assert_eq!(light(e), Light::Ready);
        e.session.reported.as_mut().unwrap().kind = "IN_REVIEW".into();
        // Merged outside the app, and nobody has told the session.
        e.session.pull = Some(Pull {
            url: String::new(),
            state: Some(hub_core::pull::PullState::Merged),
            review: None,
        });
        assert_eq!(state_in_words(e), "Merged");
        assert!(is_done(e));
    }

    #[test]
    fn the_account_in_a_line() {
        let limit = |window, used, resets| hub_core::account::Limit {
            window,
            used,
            resets,
        };
        let mut a = Account::default();
        let words = |a: &Account| account_in_words(a, UNIX_EPOCH + Duration::from_secs(1000));
        assert_eq!(words(&a), "");
        a.plan = Some("team".into());
        a.limits = vec![
            limit(Period::FiveHours, 43.4, Some(1000 + 3700)),
            limit(Period::Week, 12.0, Some(99_999)),
        ];
        assert_eq!(
            words(&a),
            "Team plan · 5 hours\u{a0}43%, 2 h left · week\u{a0}12%"
        );
        a.limits = vec![limit(Period::FiveHours, 99.0, Some(1090))];
        assert_eq!(words(&a), "Team plan · 5 hours\u{a0}99%, 2 min left");
    }

    #[test]
    fn the_build_in_a_line() {
        let at = clock::day_and_time(1_798_684_800);
        assert_eq!(
            build_in_words("c3f822c 1798684800"),
            format!("{at} · c3f822c")
        );
        assert_eq!(
            build_in_words("c3f822c 1798684800 changed"),
            format!("{at} · c3f822c, changed")
        );
        assert_eq!(build_in_words("0.1.0"), "version 0.1.0");
    }

    #[test]
    fn what_is_archived_is_folded_and_says_how_it_is() {
        let mut turned = HashSet::new();
        assert!(list_archived(&[], &turned, 0).is_empty());
        let mut a = Archived {
            used: Used::default(),
            file: "Kassan 1.zip".into(),
            name: "Kassan".into(),
            at: 1_798_709_063,
            sessions: 3,
            bytes: 2_600_000,
            busy: false,
            problem: String::new(),
        };
        let rows = list_archived(std::slice::from_ref(&a), &turned, a.at);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].name, "Archived (1)");
        turned.insert(ARCHIVED.to_string());
        let mut about = |change: fn(&mut Archived)| {
            change(&mut a);
            let rows = list_archived(std::slice::from_ref(&a), &turned, a.at);
            assert_eq!(rows[1].id, "Kassan 1.zip");
            rows[1].about.to_string()
        };
        assert_eq!(about(|_| ()), "31 December, 2.6 MB");
        assert_eq!(about(|a| a.busy = true), "Is brought back");
        assert_eq!(about(|a| a.bytes = 0), "Is being archived");
        let failed = |a: &mut Archived| (a.busy, a.problem) = (false, "The disk is full".into());
        assert_eq!(about(failed), "Not brought back: The disk is full");
    }

    #[test]
    fn what_is_put_away_is_last_and_folded() {
        let mut all = entries();
        all[0].session.put_away = true;
        let mut turned = HashSet::new();
        let rows = list(&all, &turned, "");
        assert_eq!(rows.last().unwrap().name, "Put away (1)");
        assert!(
            rows.iter()
                .all(|r| r.name != "checkout" && !r.name.contains("#1415"))
        );
        turned.insert(PUT_AWAY.to_string());
        // The heading is one more.
        assert_eq!(list(&all, &turned, "").len(), all.len() + 1);
    }

    #[test]
    fn done_sessions_fold_into_one_line() {
        let mut all = entries();
        // The one that waits for its checks has no part in this.
        all.remove(3);
        let done = Some(Reported {
            kind: "DONE".into(),
            ..Reported::default()
        });
        // Under "checkout": one that asks, one that works, and one that is done and has its own line.
        let names = |all: &[Entry], turned: &HashSet<String>, selected: &str| -> Vec<String> {
            let rows = list(all, turned, selected).into_iter();
            let under = rows.skip(1).take_while(|r| r.child);
            under.map(|r| r.name.into()).collect()
        };
        let none = HashSet::new();
        let (asks, works, slow) = (
            "#1412 Pay with gift cards",
            title(&all, &all[2]),
            "why-slow-cart",
        );
        assert_eq!(names(&all, &none, ""), [asks, &works, slow]);

        // What asks or works isn't folded even if it has said that it is done.
        all[1].session.reported = done.clone();
        all[2].session.reported = done;
        assert_eq!(names(&all, &none, ""), [asks, &works, slow]);

        all[2].session.state = State::Stopped;
        assert_eq!(names(&all, &none, ""), [asks, "2 done"]);
        // The one that is shown stays.
        let id = all[2].session.id.clone();
        assert_eq!(names(&all, &none, &id), [asks, &works, "1 done"]);

        let opened = HashSet::from([done_under(&all[0].session.id)]);
        assert_eq!(names(&all, &opened, ""), [asks, "2 done", &works, slow]);
        assert_eq!(names(&all, &opened, &id), names(&all, &opened, ""));

        all[2].failed = true;
        assert_eq!(names(&all, &none, ""), [asks, &works, slow]);
    }

    #[test]
    fn the_last_conversations_are_held() {
        let mut all = entries();
        for e in &mut all {
            e.conversation = Some(Rc::default());
        }
        let ids: Vec<String> = all.iter().map(|e| e.session.id.clone()).collect();
        let mut recent = vec![];
        for shown in [0, 1, 2, 3, 0, 4] {
            let_go(&mut all, &mut recent, &ids[shown]);
        }
        let held = |e: &&Entry| e.conversation.is_some();
        // The others were let go when the first one was shown.
        let held: Vec<&String> = all.iter().filter(held).map(|e| &e.session.id).collect();
        assert_eq!(held, [&ids[0]]);
        assert_eq!(recent, [4, 0, 3, 2].map(|n| ids[n].clone()));
    }

    #[test]
    fn a_session_without_its_orchestrator_is_still_shown() {
        let mut all = entries();
        all.remove(0);
        assert_eq!(list(&all, &HashSet::new(), "").len(), all.len());
    }

    #[test]
    fn what_to_call_for() {
        let mut all = entries();
        let errors = |all: &[Entry]| calls(all).iter().filter(|c| c.is_error).count();
        assert_eq!((calls(&all).len(), errors(&all)), (waiting(&all).len(), 0));
        let at = all.iter().position(|e| e.session.parent.is_some());
        let e = &mut all[at.unwrap()];
        e.session.state = State::Idle;
        (e.session.needs, e.session.reported, e.failed) = (vec![], None, true);
        let parent = e.session.parent.clone().unwrap();
        assert_eq!(errors(&all), 1);
        let parent = all.iter_mut().find(|e| e.session.id == parent);
        parent.unwrap().session.put_away = true;
        assert_eq!(errors(&all), 0);
    }

    #[test]
    fn a_sandbox_can_only_be_chosen_where_there_is_sbx() {
        let (app, pass) = crate::modules::without_screen();
        let asked = Rc::new(RefCell::new(vec![]));
        let heard = asked.clone();
        let ask = move |r: Request, _| {
            if matches!(
                r,
                Request::Place { .. } | Request::Asks { .. } | Request::Sandboxes { .. }
            ) {
                heard.borrow_mut().push(r);
            }
        };
        Window::open(&app, Box::new(ask), None);
        let all = crate::samples::layout().into_iter().map(|s| s.session);
        let all: Vec<_> = all.collect();
        let tell = |u| with(|w| w.event(Event::Update(u)));
        for session in all.iter().cloned() {
            let failed = false;
            tell(Update::Whole { session, failed });
        }
        let mut one = all
            .iter()
            .find(|s| s.name == "Remote runs cleanup")
            .unwrap()
            .clone();
        let places = || -> Vec<(bool, bool)> {
            let rows = app.get_plan_items();
            rows.iter().map(|r| (r.places, r.sandbox)).collect()
        };
        with(|w| w.choose("Remote runs cleanup"));
        app.invoke_look_for_place(false);
        assert!(!app.get_can_place() && !app.get_new_can_place());
        assert!(places().iter().all(|p| *p == (false, false)));
        tell(Update::Sandboxes);
        assert!(app.get_can_place() && app.get_new_can_place() && !app.get_sandbox());
        // Three have a session, and the last is skipped.
        let (no, can, there) = ((false, false), (true, false), (true, true));
        assert_eq!(places(), [no, no, no, can, can, no]);
        // An exploration for an item doesn't deliver it.
        let mut explores = all
            .iter()
            .find(|s| s.role == Role::Exploration)
            .unwrap()
            .clone();
        explores.parent = Some("Remote runs cleanup".into());
        explores.item = Some("session-board#98".into());
        tell(Update::Changed { session: explores });
        with(|w| w.choose("Remote runs cleanup"));
        assert_eq!(places(), [no, no, no, can, can, no]);
        // Nothing is looked for before it is chosen.
        app.invoke_look_for_place(false);
        assert!(asked.borrow().is_empty());

        app.invoke_place_item("session-board#98".into(), true);
        app.invoke_choose_place(true);
        let place = |item: Option<&str>| Request::Place {
            session: one.id.clone(),
            item: item.map(Into::into),
            place: Where::Sandbox,
        };
        assert_eq!(asked.take(), [place(Some("session-board#98")), place(None)]);
        // One item there is enough to choose if its session asks, and the item says what holds.
        one.deliver_in(Some("session-board#98"), Where::Sandbox);
        tell(Update::Changed {
            session: one.clone(),
        });
        let never = || {
            let rows = app.get_plan_items();
            rows.iter().any(|r| r.sandbox && r.never_asks)
        };
        assert!(app.get_some_there() && !app.get_sandbox());
        assert!(app.get_never_asks() && never());
        app.invoke_choose_asks(false);
        let (session, asks) = (one.id.clone(), Asks::AsChosen);
        assert_eq!(asked.take(), [Request::Asks { session, asks }]);
        one.asks = asks;
        tell(Update::Changed {
            session: one.clone(),
        });
        assert!(!app.get_never_asks() && !never());

        one.deliver_in(None, Where::Sandbox);
        one.deliver_in(Some("session-board#98"), Where::ThisPc);
        let folders = vec![one.folder.clone()];
        tell(Update::Changed { session: one });
        assert_eq!(places(), [no, no, no, can, there, no]);
        assert!(app.get_sandbox());
        app.invoke_look_for_place(false);
        // Once is enough until there is an answer.
        app.invoke_look_for_place(true);
        assert_eq!(asked.take(), [Request::Sandboxes { folders }]);
        let more = app.get_place().more;
        assert_eq!(more, "Looking for the sandbox of session-board…");

        // The form looks when it opens, and again when the hub has been away.
        app.set_new_folder("C:\\Workspace\\stock".into());
        app.invoke_choose_new_place(true);
        let stock = || Request::Sandboxes {
            folders: vec!["C:\\Workspace\\stock".into()],
        };
        app.set_making(true);
        // Elsewhere this is no full path.
        let is_full = cfg!(windows);
        assert_eq!(asked.take(), if is_full { vec![stock()] } else { vec![] });
        with(|w| w.event(Event::Connected("1".into())));
        tell(Update::Sandboxes);
        assert_eq!(asked.take(), if is_full { vec![stock()] } else { vec![] });
        // And for another folder, once it is written.
        pass(700);
        asked.take();
        for folder in ["C:\\Workspace\\sh", "C:\\Workspace\\shop"] {
            app.set_new_folder(folder.into());
            pass(300);
            assert!(asked.borrow().is_empty());
        }
        pass(700);
        let shop = Request::Sandboxes {
            folders: vec!["C:\\Workspace\\shop".into()],
        };
        assert_eq!(asked.take(), if is_full { vec![shop] } else { vec![] });

        // Another hub has none. What was chosen can still be seen and changed.
        with(|w| w.event(Event::Connected("1".into())));
        assert!(app.get_new_can_place() && app.get_new_place().lines.row_count() == 1);
        app.invoke_choose_new_place(false);
        assert!(!app.get_new_can_place());
    }

    #[test]
    fn a_notification_is_about_what_is_new_and_leads_there() {
        let (app, pass) = crate::modules::without_screen();
        Window::open(&app, Box::new(|_, _| {}), None);
        let all = crate::samples::samples();
        let asks = all.iter().position(|s| !s.session.needs.is_empty());
        let mut quiet = all[asks.unwrap()].session.clone();
        let asking = quiet.clone();
        quiet.needs.clear();
        let tell = |u| with(|w| w.event(Event::Update(u)));
        let whole = |session: &Session| Update::Whole {
            session: session.clone(),
            failed: false,
        };
        tell(Update::Settings {
            settings: Settings::default(),
            told: vec![],
        });
        with(|w| w.event(Event::Connected("1".into())));
        tell(whole(&quiet));
        tell(Update::All);
        tell(Update::Changed {
            session: asking.clone(),
        });
        // Before the two seconds are over.
        let (title, text) = with(|w| w.news()).unwrap();
        assert!(title.contains(&asking.name), "{title}");
        assert!(["Wants permission", "Asks you"].contains(&text.as_str()));
        assert!(with(|w| w.news()).is_none());
        app.set_needs_open(true);
        open_told();
        assert!(!app.get_needs_open());
        assert_eq!(app.get_selected(), asking.id);
        pass(3000);
    }

    /// A window that shows a working session, with "a draft" in its message box, and what the hub
    /// is asked to do.
    struct Interrupting {
        app: App,
        asked: Rc<RefCell<Vec<(Request, Done)>>>,
        session: Session,
    }

    impl Interrupting {
        fn new(app: App) -> Self {
            let asked: Rc<RefCell<Vec<_>>> = Rc::default();
            let hub = asked.clone();
            let ask = move |request, done| {
                if matches!(request, Request::Interrupt { .. } | Request::Send { .. }) {
                    hub.borrow_mut().push((request, done));
                }
            };
            Window::open(&app, Box::new(ask), None);
            let all = crate::samples::samples();
            for s in &all {
                let session = s.session.clone();
                let failed = false;
                with(|w| w.event(Event::Update(Update::Whole { session, failed })));
            }
            with(|w| w.choose("1415-vat"));
            app.set_draft("a draft".into());
            app.invoke_open_session(app.get_selected());
            let mut of_it = all.into_iter().map(|s| s.session);
            let session = of_it.find(|s| s.name == "1415-vat").unwrap();
            Interrupting {
                app,
                asked,
                session,
            }
        }

        fn press(&self, key: slint::platform::Key) {
            let text = SharedString::from(key);
            self.app
                .window()
                .dispatch_event(slint::platform::WindowEvent::KeyPressed { text });
        }

        fn hold(&self, key: slint::platform::Key) {
            let text = SharedString::from(key);
            self.app
                .window()
                .dispatch_event(slint::platform::WindowEvent::KeyPressRepeated { text });
        }

        fn is_now(&mut self, state: State) {
            self.session.state = state;
            let session = self.session.clone();
            with(|w| w.event(Event::Update(Update::Changed { session })));
        }

        /// What the hub was asked to do since the last time.
        fn asked(&self) -> Vec<Request> {
            self.asked.borrow_mut().drain(..).map(|(r, _)| r).collect()
        }

        fn interrupts(&self) -> Vec<Request> {
            let session = self.session.id.clone();
            vec![Request::Interrupt { session }]
        }

        fn is_open(&self) -> bool {
            self.app.get_asks_to_interrupt()
        }
    }

    const ESC: slint::platform::Key = slint::platform::Key::Escape;
    const ENTER: slint::platform::Key = slint::platform::Key::Return;

    #[test]
    fn esc_asks_before_it_interrupts() {
        let (app, pass) = crate::modules::without_screen();
        let mut w = Interrupting::new(app);
        // The second one lets it go on, however fast it comes.
        w.press(ESC);
        assert!(w.is_open());
        w.press(ESC);
        assert!(!w.is_open());
        // One that is held down opens the dialog and no more.
        w.press(ESC);
        w.hold(ESC);
        w.hold(ESC);
        assert!(w.is_open());
        w.press(ESC);
        w.hold(ESC);
        assert!(!w.is_open());
        assert_eq!(w.asked(), []);

        // Enter that came along with Esc, or was held down since before, was meant for the message box.
        w.press(ESC);
        w.press(ENTER);
        pass(500);
        w.hold(ENTER);
        assert!(w.is_open());
        assert_eq!(w.asked(), []);
        w.press(ENTER);
        assert!(!w.is_open());
        assert!(w.app.get_stopping());
        // Held down a little longer it doesn't send what is written.
        w.hold(ENTER);
        assert_eq!(w.asked(), w.interrupts());
        assert_eq!(w.app.get_draft(), "a draft");
        w.is_now(State::Idle);
        assert!(!w.app.get_stopping());
        w.is_now(State::Working);
        assert!(!w.app.get_stopping());

        // The focus is back where the person writes.
        pass(1500);
        w.press(ENTER);
        assert!(matches!(&w.asked()[..], [Request::Send { text, .. }] if text == "a draft"));
    }

    #[test]
    fn a_turn_that_ends_takes_the_dialog_along() {
        let (app, pass) = crate::modules::without_screen();
        let mut w = Interrupting::new(app);
        // Also when the next turn begins at once.
        for next in [State::Idle, State::Working] {
            w.is_now(State::Working);
            w.press(ESC);
            pass(500);
            // It is the same turn while it waits for an answer.
            w.is_now(State::Waiting);
            assert!(w.is_open());
            w.is_now(State::Idle);
            w.is_now(next);
            assert!(!w.is_open());
            w.press(ENTER);
            assert_eq!(w.asked(), []);
            pass(1500);
        }
        // Each time counts from its own beginning, also when they come close together.
        for _ in 0..2 {
            w.press(ESC);
            pass(300);
            w.press(ENTER);
            assert!(w.is_open());
            pass(300);
            w.is_now(State::Idle);
            w.is_now(State::Working);
        }
        pass(700);
        w.press(ENTER);
        assert_eq!(w.asked(), []);
        pass(1500);
        // So does Enter in a dialog that is opened again at once.
        w.press(ESC);
        pass(300);
        w.press(ESC);
        w.press(ESC);
        pass(200);
        w.press(ENTER);
        assert!(w.is_open());
        w.press(ESC);
        // Another session is shown, such as from a notification.
        w.press(ESC);
        pass(500);
        with(|w| w.choose("stock-service"));
        assert!(!w.is_open());
        w.press(ENTER);
        assert_eq!(w.asked(), []);
        // The hub is gone.
        pass(1500);
        with(|w| w.choose("1415-vat"));
        w.press(ESC);
        with(|w| w.event(Event::Lost));
        assert!(!w.is_open());
        // Nothing to interrupt.
        w.is_now(State::Idle);
        w.press(ESC);
        assert!(!w.is_open());
    }

    #[test]
    fn what_waits_is_oldest_first_over_all_sessions() {
        let mut all = entries();
        let ids = |all: &[Entry]| -> Vec<_> { waiting(all).iter().map(|(s, a)| a.id(s)).collect() };
        let now = ids(&all);
        assert!(now[0].starts_with("review 91-many-articles"));
        assert_eq!(now[1..5], ["p1", "q1", "p2", "old-endpoint"]);
        assert!(now[5].starts_with("go stock-service"));
        let away = all.iter_mut().find(|e| e.session.name == "stock-service");
        away.unwrap().session.put_away = true;
        assert_eq!(ids(&all), ["p1", "q1", "p2"]);
    }
}
