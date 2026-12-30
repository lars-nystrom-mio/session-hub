//! What the window does: it shows what the hub tells, and passes on what the person does.
//!
//! Everything here runs on the window's own thread. What comes from the hub on other threads is handed over to it
//! with `later`.
use crate::kept::Kept;
use crate::menu::Menu;
use crate::needs::{Ask as Asked, Questions, asked_by};
use crate::plan::{self, Row, Worker};
use crate::rows::Conversation;
use crate::{App, Light, NeedView, SessionRow, Setup as SetupView, link, needs, words};
use hub::client::Event;
use hub_core::account::{Account, Window as Period};
use hub_core::conversation::{Item, Kind};
use hub_core::session::{Mode, Role, Session, Setup, State, Update};
use hub_core::wire::{Answer, NewSession, Outcome, Request};
use slint::{ComponentHandle, Model, ModelRc, SharedString, VecModel, Weak};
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

pub struct Window {
    app: Weak<App>,
    ask: Rc<Ask>,
    /// In the hub's order, which is the oldest first.
    entries: Vec<Entry>,
    /// The id of the session whose conversation is shown.
    selected: String,
    /// What the person has written but not sent, by session.
    drafts: HashMap<String, String>,
    /// Orchestrators whose sessions are hidden in the list, and `PUT_AWAY` for its place in the list.
    folded: HashSet<String>,
    list: Rc<VecModel<SessionRow>>,
    account: Account,
    /// What the person has picked in questions that aren't answered yet, by the need's id.
    questions: HashMap<String, Questions>,
    /// What all sessions ask.
    needs: Rc<VecModel<NeedView>>,
    /// When a request last took another's place on the screen.
    needs_moved: Option<Instant>,
    menu: Menu,
    /// The plan beside the conversation, and the sessions outside it.
    plan: (Vec<Row>, Vec<Row>),
    kept: Kept,
    /// Where `kept` is saved.
    file: Option<PathBuf>,
}

struct Entry {
    session: Session,
    conversation: Rc<Conversation>,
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
        let kept = file.as_deref().map(Kept::read).unwrap_or_default();
        app.set_plan_open(kept.plan);
        let window = Window {
            app: app.as_weak(),
            ask: Rc::new(ask),
            entries: vec![],
            selected: String::new(),
            drafts: HashMap::new(),
            folded: HashSet::from([PUT_AWAY.into()]),
            list,
            account: Account::default(),
            questions: HashMap::new(),
            needs,
            needs_moved: None,
            menu: Menu::default(),
            plan: Default::default(),
            kept,
            file,
        };
        WINDOW.set(Some(window));
        app.on_choose(|id| with(|w| w.choose(&id)));
        app.on_fold(|id| with(|w| w.fold(&id)));
        app.on_send(|text| with(|w| w.send(&text)));
        app.set_can_browse(cfg!(windows));
        app.on_begin_new(|| with(Window::begin_new));
        app.on_start_new(|| with(Window::start));
        app.on_browse(browse);
        app.on_configure(|own, sessions| with(|w| w.configure(&own, &sessions)));
        app.on_add_repo(|| with(Window::add_repo));
        app.on_remove_repo(|at| with(|w| w.remove_repo(at as usize)));
        app.on_set_put_away(|away| {
            with(|w| {
                let session = w.selected.clone();
                w.request(Request::PutAway { session, away }, Window::done);
            });
        });
        app.on_written(|_| with(Window::show_menu));
        app.on_interrupt(|| with(Window::interrupt));
        app.on_show_plan(|open| with(|w| w.open_plan(open)));
        app.on_allow(|id| with(|w| w.answer(&id, |_| Some(Answer::Allow))));
        app.on_refuse(|id| with(|w| w.answer(&id, |_| Some(Answer::Refuse))));
        app.on_submit(|id| with(|w| w.submit(&id)));
        app.on_pick(|id, q, o| {
            with(|w| w.fill_in(&id, |all| needs::pick(all, q as usize, o as usize)));
        });
        app.on_write(|id, q, text| {
            with(|w| w.fill_in(&id, |all| needs::write(all, q as usize, &text)));
        });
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
                // The hub doesn't say when it has sent them all, but it takes no time.
                slint::Timer::single_shot(Duration::from_millis(300), || {
                    with(|w| {
                        if w.entries.is_empty() && !w.app.unwrap().get_claude_missing() {
                            w.begin_new();
                        }
                    });
                });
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
                let ids = |s: &Session| -> Vec<_> { asked_by(s).iter().map(|a| a.id(s)).collect() };
                let left = ids(&session);
                for old in ids(&self.entries[at].session) {
                    if !left.contains(&old) {
                        self.questions.remove(&old);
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
            Update::Account { account } => {
                self.account = account;
                self.show_account();
            }
            Update::Commands { id, all } => {
                self.menu.learn(id, all);
                self.show_menu();
            }
        }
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
        app.set_runs_with(runs_with(s).into());
        app.set_orchestrator(s.role == Role::Orchestrator);
        app.set_put_away(s.put_away);
        app.set_own(setup_view(&s.setup));
        app.set_for_sessions(setup_view(s.for_sessions.as_ref().unwrap_or(&s.setup)));
        let repos: Vec<SharedString> = all_repos(s).iter().map(|f| path_text(f)).collect();
        app.set_repos(ModelRc::new(VecModel::from(repos)));
        self.show_need();
        self.show_plan();
    }

    /// Show the form, filled in as the last orchestrator was started.
    fn begin_new(&mut self) {
        let app = self.app.unwrap();
        app.set_making(true);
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
        if !app.get_new_own().model.is_empty() {
            return;
        }
        let first = Setup {
            model: "sonnet".into(),
            mode: Mode::Manual,
        };
        let last = orchestrators().next();
        let own = last.map_or(&first, |s| &s.setup);
        app.set_new_own(setup_view(own));
        let sessions = last.and_then(|s| s.for_sessions.as_ref()).unwrap_or(own);
        app.set_new_for_sessions(setup_view(sessions));
    }

    fn start(&mut self) {
        let app = self.app.unwrap();
        let folder = PathBuf::from(app.get_new_folder().trim().trim_matches('"'));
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
            // The hub tells of a new session before it answers.
            w.choose(&id);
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
        let folder = PathBuf::from(app.get_new_repo().trim().trim_matches('"'));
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
            go = needs::go_beside_plan(ask.view(session, questions, 0));
        }
        let view = match asked.zip(all.first()) {
            Some((session, ask)) => {
                let questions = self.questions.entry(ask.id(session));
                let questions = questions.or_insert_with(|| ask.questions());
                ask.view(session, questions, all.len() - 1)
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
        if let Some(file) = &self.file {
            self.kept.save(file);
        }
        self.show_need();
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
            about: state_in_words(e).into(),
        };
        let works_on = |key: &str| {
            // The newest, if there have been several.
            let mut all = self.entries.iter().rev().filter(own);
            all.find(|e| e.session.item.as_deref() == Some(key))
                .map(work)
        };
        let of_plan = session.plan.as_ref();
        let items = of_plan.map_or(vec![], |p| plan::rows(p, works_on));
        let in_plan = |e: &&Entry| {
            let item = e.session.item.as_deref();
            item.is_some_and(|i| of_plan.is_some_and(|p| p.item(i).is_some()))
        };
        let others = self.entries.iter().filter(own).filter(|e| !in_plan(e));
        let others = others.map(|e| Row {
            title: e.session.name.clone(),
            about: state_in_words(e).into(),
            light: light(e),
            session: e.session.id.clone(),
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
            app.set_plan_lanes(plan::lanes(&new.0));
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
            if self.needs.row_data(at).is_some_and(|n| n.id == id) {
                continue;
            }
            let questions = self.questions.entry(id).or_insert_with(|| ask.questions());
            let parent = session.parent.as_ref();
            let parent = parent.and_then(|p| self.entries.iter().find(|e| e.session.id == *p));
            let under = parent.map_or("", |p| &p.session.name).into();
            let view = ask.view(session, questions, 0);
            self.needs.insert(at, NeedView { under, ..view });
        }
    }

    fn fill_in(&mut self, need: &str, change: impl FnOnce(&Questions)) {
        let Some(q) = self.questions.get(need) else {
            return;
        };
        change(q);
        let ready = needs::is_ready(q);
        let app = self.app.unwrap();
        let shown = app.get_need();
        if shown.id == need && shown.ready != ready {
            app.set_need(NeedView { ready, ..shown });
        }
        let go = app.get_go();
        if go.id == need && go.ready != ready {
            app.set_go(NeedView { ready, ..go });
        }
        for (at, n) in self.needs.iter().enumerate() {
            if n.id == need && n.ready != ready {
                self.needs.set_row_data(at, NeedView { ready, ..n });
            }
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
        let answers = self.questions.get(need).and_then(needs::answers);
        if let Some(answers) = answers.filter(|_| self.is_settled()) {
            let answers = answers.into_iter().map(|(_, a)| a).collect();
            self.request(Request::Go { session, answers }, Window::done);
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
        let asks = |e: &&Entry| e.session.needs.iter().any(|n| n.id == need);
        let Some(entry) = self.entries.iter().find(asks) else {
            return;
        };
        let Some(answer) = self.questions.get(need).and_then(answer) else {
            return;
        };
        let need = need.to_string();
        let request = Request::Answer {
            session: entry.session.id.clone(),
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
        self.show_account();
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
        self.show_needs();
        self.show_plan();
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

/// What Claude Code says that it runs with, and before it has said so what was chosen.
fn runs_with(s: &Session) -> String {
    let (model, mode) = match &s.actual {
        Some(a) => (a.model.as_str(), a.mode.as_str()),
        None => (s.setup.model.as_str(), s.setup.mode.word()),
    };
    let mode = match mode {
        "plan" => "only plans",
        "manual" => "asks first",
        "acceptEdits" => "edits freely",
        other => other,
    };
    format!("{}, {mode}", model.trim_start_matches("claude-"))
}

/// Everything that waits for the person, the oldest first.
fn waiting(entries: &[Entry]) -> Vec<(&Session, Asked<'_>)> {
    let of = |e| {
        let Entry { session, .. }: &Entry = e;
        asked_by(session).into_iter().map(move |a| (session, a))
    };
    let mut all: Vec<_> = entries.iter().flat_map(of).collect();
    all.sort_by_key(|(_, a)| a.since());
    all
}

/// Each orchestrator with its sessions under it, and last those that are put away.
fn list(entries: &[Entry], folded: &HashSet<String>) -> Vec<SessionRow> {
    let is_away = |e: &&Entry| e.session.put_away;
    let mut rows = part_of_list(entries, folded, false);
    let away = entries.iter().filter(is_away).count();
    if away > 0 {
        let is_folded = folded.contains(PUT_AWAY);
        rows.push(SessionRow {
            id: PUT_AWAY.into(),
            name: format!("Put away ({away})").into(),
            heading: true,
            can_fold: true,
            folded: is_folded,
            ..Default::default()
        });
        if !is_folded {
            rows.extend(part_of_list(entries, folded, true));
        }
    }
    rows
}

fn part_of_list(entries: &[Entry], folded: &HashSet<String>, away: bool) -> Vec<SessionRow> {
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

fn waits_for_go(e: &Entry) -> bool {
    let all = asked_by(&e.session);
    all.iter().any(|a| matches!(a, Asked::Go(..)))
}

fn light(e: &Entry) -> Light {
    if waits_for_go(e) {
        return Light::Waiting;
    }
    match e.session.state {
        State::Waiting => Light::Waiting,
        State::Working => Light::Working,
        _ if e.failed => Light::Failed,
        _ if e
            .session
            .reported
            .as_ref()
            .is_some_and(|r| r.kind == "DONE") =>
        {
            Light::Done
        }
        State::Idle => Light::Ready,
        State::Stopped | State::Queued | State::Terminal => Light::Off,
    }
}

/// The higher, the more it matters to the person.
fn weight(l: Light) -> u8 {
    match l {
        Light::Off => 0,
        Light::Ready | Light::Done => 1,
        Light::Working => 2,
        Light::Failed => 3,
        Light::Waiting => 4,
    }
}

fn state_in_words(e: &Entry) -> SharedString {
    if e.session.needs.is_empty() && waits_for_go(e) {
        return "the plan waits for your go".into();
    }
    let failed = e.failed;
    let resting = matches!(e.session.state, State::Idle | State::Stopped) && !failed;
    // What came of its work says more than that it rests.
    if let Some(r) = e.session.reported.as_ref().filter(|_| resting) {
        return words::of_report(&r.kind, &r.summary).into();
    }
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
    fn what_is_put_away_is_last_and_folded() {
        let mut all = entries();
        all[0].session.put_away = true;
        let mut folded = HashSet::from([PUT_AWAY.to_string()]);
        let rows = list(&all, &folded);
        assert_eq!(rows.last().unwrap().name, "Put away (1)");
        assert!(
            rows.iter()
                .all(|r| r.name != "checkout" && r.name != "1415-vat")
        );
        folded.clear();
        // The heading is one more.
        assert_eq!(list(&all, &folded).len(), all.len() + 1);
    }

    #[test]
    fn a_session_without_its_orchestrator_is_still_shown() {
        let mut all = entries();
        all.remove(0);
        assert_eq!(list(&all, &HashSet::new()).len(), all.len());
    }

    #[test]
    fn what_waits_is_oldest_first_over_all_sessions() {
        let all = entries();
        let ids: Vec<_> = waiting(&all).iter().map(|(s, a)| a.id(s)).collect();
        assert_eq!(ids[..3], ["p1", "q1", "p2"]);
        assert!(ids[3].starts_with("go stock-service"));
    }
}
