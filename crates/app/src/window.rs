//! What the window does: it shows what the hub tells, and passes on what the person does.
//!
//! Everything here runs on the window's own thread. What comes from the hub on other threads is handed over to it
//! with `later`.
use crate::menu::Menu;
use crate::needs::Questions;
use crate::rows::Conversation;
use crate::{App, Light, NeedView, SessionRow, link, needs};
use hub::client::Event;
use hub_core::conversation::{Item, Kind};
use hub_core::session::{Role, Session, State, Update};
use hub_core::wire::{Answer, Outcome, Request};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

pub type Done = Box<dyn FnOnce(Outcome) + Send>;
/// Asks the hub for something. The answer may come on any thread, also before this returns.
pub type Ask = Box<dyn Fn(Request, Done)>;

thread_local! {
    static WINDOW: RefCell<Option<Window>> = const { RefCell::new(None) };
}

pub struct Window {
    app: Weak<App>,
    ask: Rc<Ask>,
    /// In the hub's order, which is the oldest first.
    entries: Vec<Entry>,
    /// The id of the session whose conversation is shown.
    selected: String,
    /// What the person has written but not sent, by session.
    drafts: HashMap<String, String>,
    /// Orchestrators whose sessions are hidden in the list.
    folded: HashSet<String>,
    list: Rc<VecModel<SessionRow>>,
    /// What the person has picked in questions that aren't answered yet, by the need's id.
    questions: HashMap<String, Questions>,
    menu: Menu,
}

struct Entry {
    session: Session,
    conversation: Rc<Conversation>,
    /// The last thing in the conversation is an error.
    failed: bool,
}

impl Window {
    /// From now on the window is reached with `later`. `select` is the name of the session to begin with.
    pub fn open(app: &App, ask: Ask) {
        let list = Rc::new(VecModel::default());
        app.set_sessions(list.clone().into());
        app.set_rows(ModelRc::from(Rc::new(Conversation::default())));
        let window = Window {
            app: app.as_weak(),
            ask: Rc::new(ask),
            entries: vec![],
            selected: String::new(),
            drafts: HashMap::new(),
            folded: HashSet::new(),
            list,
            questions: HashMap::new(),
            menu: Menu::default(),
        };
        WINDOW.set(Some(window));
        app.on_choose(|id| with(|w| w.choose(&id)));
        app.on_fold(|id| with(|w| w.fold(&id)));
        app.on_send(|text| with(|w| w.send(&text)));
        app.on_written(|_| with(Window::show_menu));
        app.on_interrupt(|| with(Window::interrupt));
        app.on_allow(|| with(|w| w.answer(|_| Some(Answer::Allow))));
        app.on_refuse(|| with(|w| w.answer(|_| Some(Answer::Refuse))));
        app.on_submit(|| with(|w| w.answer(needs::answer)));
        app.on_pick(|q, o| with(|w| w.fill_in(|all| needs::pick(all, q as usize, o as usize))));
        app.on_write(|q, text| with(|w| w.fill_in(|all| needs::write(all, q as usize, &text))));
        app.on_toggle(|row| {
            // The list asks for rows meanwhile, but never for the window.
            with(|w| w.shown().toggle(row as usize));
        });
        app.on_text_to_copy(|row, whole| {
            with(|w| w.shown().text_to_copy(row as usize, whole)).into()
        });
        app.on_link(|url| link::open(&url));
    }

    pub fn event(&mut self, event: Event) {
        let app = self.app.unwrap();
        match event {
            Event::Connected => {
                app.set_connected(true);
                // What is shown stays until the hub has sent it again.
                self.entries.clear();
                self.show_list();
            }
            Event::Lost => app.set_connected(false),
            Event::Update(u) => self.update(u),
        }
    }

    fn update(&mut self, update: Update) {
        match update {
            Update::Whole {
                session,
                items,
                live,
            } => {
                let id = session.id.clone();
                let conversation = Rc::new(Conversation::default());
                let failed = ends_in_error(&items);
                conversation.replace(items, &live);
                conversation.set_working(session.state == State::Working);
                let entry = Entry {
                    session,
                    conversation,
                    failed,
                };
                match self.entries.iter().position(|e| e.session.id == id) {
                    Some(at) => self.entries[at] = entry,
                    None => self.entries.push(entry),
                }
                self.show_list();
                if self.selected.is_empty() || self.selected == id {
                    self.choose(&id);
                }
            }
            Update::Changed { session } => {
                let id = session.id.clone();
                let Some(at) = self.find(&id) else { return };
                let working = session.state == State::Working;
                for old in &self.entries[at].session.needs {
                    if !session.needs.contains(old) {
                        self.questions.remove(&old.id);
                    }
                }
                self.entries[at].session = session;
                self.entries[at].conversation.set_working(working);
                self.show_list();
                self.grew(&id);
                if self.selected == id {
                    self.show_session();
                }
            }
            Update::Items { id, items } => {
                let Some(at) = self.find(&id) else { return };
                let failed = ends_in_error(&items);
                self.entries[at].conversation.add(items);
                if std::mem::replace(&mut self.entries[at].failed, failed) != failed {
                    self.show_list();
                }
                self.grew(&id);
            }
            Update::Live { id, more } => {
                let Some(at) = self.find(&id) else { return };
                self.entries[at].conversation.write(&more);
                self.grew(&id);
            }
            Update::Commands { id, all } => {
                self.menu.learn(id, all);
                self.show_menu();
            }
        }
    }

    fn find(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.session.id == id)
    }

    fn shown(&self) -> Rc<Conversation> {
        let at = self.find(&self.selected);
        at.map(|at| self.entries[at].conversation.clone())
            .unwrap_or_default()
    }

    /// Keep the end in view if it was.
    fn grew(&self, id: &str) {
        if self.selected == id {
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
            let left = std::mem::replace(&mut self.selected, id.clone());
            self.drafts.insert(left, app.get_draft().into());
            app.set_draft(self.drafts.remove(&id).unwrap_or_default().into());
            app.set_problem("".into());
        }
        app.set_selected(id.into());
        app.set_rows(self.entries[at].conversation.clone().into());
        app.invoke_show_end();
        self.show_session();
    }

    /// What stands above the conversation.
    fn show_session(&mut self) {
        let Some(at) = self.find(&self.selected) else {
            return;
        };
        let s = &self.entries[at].session;
        let app = self.app.unwrap();
        app.set_name(s.name.as_str().into());
        app.set_about(about(s).into());
        app.set_busy(matches!(s.state, State::Working | State::Waiting));
        app.set_in_terminal(s.state == State::Terminal);
        self.show_need();
    }

    /// The first thing that the session asks. The next one comes when that is answered.
    fn show_need(&mut self) {
        let app = self.app.unwrap();
        let asked = self
            .find(&self.selected)
            .map(|at| &self.entries[at].session);
        let first = asked.and_then(|s| Some((s, s.needs.first()?)));
        let Some((session, need)) = first else {
            app.set_need(NeedView::default());
            return;
        };
        let new = || needs::questions(need);
        let questions = self.questions.entry(need.id.clone()).or_insert_with(new);
        app.set_need(needs::view(
            session,
            need,
            questions,
            session.needs.len() - 1,
        ));
    }

    fn fill_in(&mut self, change: impl FnOnce(&Questions)) {
        let app = self.app.unwrap();
        if let Some(q) = self.questions.get(app.get_need().id.as_str()) {
            change(q);
            let ready = needs::answer(q).is_some();
            let need = app.get_need();
            if need.ready != ready {
                app.set_need(NeedView { ready, ..need });
            }
        }
    }

    fn answer(&mut self, answer: impl FnOnce(&Questions) -> Option<Answer>) {
        let need: String = self.app.unwrap().get_need().id.into();
        let Some(answer) = self.questions.get(&need).and_then(answer) else {
            return;
        };
        let session = self.selected.clone();
        let request = Request::Answer {
            session,
            need: need.clone(),
            answer,
        };
        self.request(request, move |w, outcome| {
            if outcome.is_ok() {
                w.questions.remove(&need);
            }
            w.done(outcome);
        });
    }

    fn fold(&mut self, id: &str) {
        if !self.folded.remove(id) {
            self.folded.insert(id.into());
        }
        self.show_list();
    }

    fn show_list(&mut self) {
        let rows = list(&self.entries, &self.folded);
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

    /// The text stays in the box until the hub has it.
    fn send(&mut self, text: &str) {
        if text.trim().is_empty() || self.find(&self.selected).is_none() {
            return;
        }
        let app = self.app.unwrap();
        if app.get_sending() {
            return;
        }
        app.set_sending(true);
        app.set_problem("".into());
        let (session, text) = (self.selected.clone(), text.to_string());
        let request = Request::Send {
            session: session.clone(),
            text: text.clone(),
        };
        self.request(request, move |w, outcome| w.sent(&session, &text, outcome));
    }

    fn sent(&mut self, session: &str, text: &str, outcome: Outcome) {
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
        // More may have been written since.
        let rest = |now: &str| {
            now.strip_prefix(text)
                .unwrap_or(now)
                .trim_start()
                .to_string()
        };
        if here {
            app.set_draft(rest(&app.get_draft()).into());
            app.invoke_show_end();
        } else if let Some(draft) = self.drafts.get_mut(session) {
            *draft = rest(draft);
        }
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

    fn interrupt(&mut self) {
        let session = self.selected.clone();
        self.request(Request::Interrupt { session }, Window::done);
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

fn with<R: Default>(f: impl FnOnce(&mut Window) -> R) -> R {
    WINDOW
        .with_borrow_mut(|w| w.as_mut().map(f))
        .unwrap_or_default()
}

fn ends_in_error(items: &[Item]) -> bool {
    items.last().is_some_and(|i| i.kind == Kind::Error)
}

/// Each orchestrator with its sessions under it, and last those that have none.
fn list(entries: &[Entry], folded: &HashSet<String>) -> Vec<SessionRow> {
    let mut rows = vec![];
    let parent_of = |e: &Entry| {
        let parent = e.session.parent.as_ref()?;
        entries.iter().position(|p| &p.session.id == parent)
    };
    for (at, top) in entries.iter().enumerate() {
        if parent_of(top).is_some() {
            continue;
        }
        let own: Vec<&Entry> = entries
            .iter()
            .filter(|e| parent_of(e) == Some(at))
            .collect();
        let is_folded = folded.contains(&top.session.id);
        let mut row = row(top);
        (row.can_fold, row.folded) = (!own.is_empty(), is_folded);
        if is_folded {
            // What hides under it must not be missed.
            let hidden = own.iter().map(|e| light(e));
            let lights = std::iter::once(row.light).chain(hidden);
            row.light = lights.max_by_key(|l| weight(*l)).unwrap_or(row.light);
        }
        rows.push(row);
        if !is_folded {
            rows.extend(own.into_iter().map(|e| SessionRow {
                child: true,
                ..self::row(e)
            }));
        }
    }
    rows
}

fn row(e: &Entry) -> SessionRow {
    SessionRow {
        id: e.session.id.as_str().into(),
        name: e.session.name.as_str().into(),
        about: state_in_words(e),
        light: light(e),
        ..Default::default()
    }
}

fn light(e: &Entry) -> Light {
    match e.session.state {
        State::Waiting => Light::Waiting,
        State::Working => Light::Working,
        _ if e.failed => Light::Failed,
        State::Idle => Light::Ready,
        State::Stopped | State::Queued | State::Terminal => Light::Off,
    }
}

/// The higher, the more it matters to the person.
fn weight(l: Light) -> u8 {
    match l {
        Light::Off => 0,
        Light::Ready => 1,
        Light::Working => 2,
        Light::Failed => 3,
        Light::Waiting => 4,
    }
}

fn state_in_words(e: &Entry) -> SharedString {
    let failed = e.failed;
    match e.session.state {
        State::Waiting => "needs you",
        State::Working => "working",
        State::Idle | State::Stopped if failed => "stopped by an error",
        State::Idle => "ready",
        State::Stopped => "asleep",
        State::Queued => "waits for its turn",
        State::Terminal => "open in a terminal",
    }
    .into()
}

/// What a session is and where it works.
fn about(s: &Session) -> String {
    let role = match s.role {
        Role::Orchestrator => "Orchestrator",
        Role::Delivery => "Delivery",
        Role::Exploration => "Exploration",
    };
    format!("{role} in {}", s.folder.display())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries() -> Vec<Entry> {
        let samples = crate::samples::samples().into_iter();
        let entry = |s: crate::samples::Sample| Entry {
            session: s.session,
            conversation: Rc::default(),
            failed: false,
        };
        samples.map(entry).collect()
    }

    #[test]
    fn sessions_are_under_their_orchestrator() {
        let mut all = entries();
        // One that was started later comes under the first all the same.
        let late = all.remove(1);
        let name = late.session.name.clone();
        all.push(late);
        let rows = list(&all, &HashSet::new());
        assert_eq!(rows.len(), all.len());
        let place = |n: &str| rows.iter().position(|r| r.name == n).unwrap();
        assert!(place(&name) < place("stock-service"));
        assert!(rows[place(&name)].child && !rows[place("checkout")].child);
    }

    #[test]
    fn a_folded_orchestrator_shows_what_hides_under_it() {
        let mut all = entries();
        all[0].session.state = State::Idle;
        let folded = HashSet::from([all[0].session.id.clone()]);
        let rows = list(&all, &folded);
        assert_eq!(rows[0].light, Light::Waiting);
        assert!(rows.iter().all(|r| r.name != "1412-gift-cards"));
    }

    #[test]
    fn a_session_without_its_orchestrator_is_still_shown() {
        let mut all = entries();
        all.remove(0);
        assert_eq!(list(&all, &HashSet::new()).len(), all.len());
    }
}
