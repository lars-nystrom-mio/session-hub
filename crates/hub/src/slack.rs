//! Tells the person in Slack that something needs them, and takes their answer from there if they have chosen that.
//!
//! It follows the hub as a window does, on a thread of its own, and answers with a window's requests. Nothing listens
//! on this computer: what is pressed in Slack comes over a connection that `listener.rs` opens.
mod api;
mod listener;
mod message;

use crate::secrets;
use api::{Api, Trouble};
use hub_core::asked::{Ask, asked_by};
use hub_core::session::{Session, Update};
use hub_core::slack::{Going, How, Keys, Slack};
use hub_core::wire::{Outcome, Request};
use listener::Listener;
use serde_json::{Value, json};
use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Where Slack is, and how it is used. Tests have one of their own.
#[derive(Clone)]
pub struct Place {
    pub base: String,
    /// How long something waits before it goes there, for a person who sits at the window and answers at once.
    pub wait: Duration,
}

impl Default for Place {
    fn default() -> Self {
        Place {
            base: "https://slack.com/api".into(),
            wait: Duration::from_secs(30),
        }
    }
}

/// The first pause after something went wrong. It doubles for each time.
const PAUSE: Duration = Duration::from_secs(30);
const LONGEST_PAUSE: Duration = Duration::from_secs(30 * 60);

/// What it needs of the hub.
pub struct Desk {
    pub place: Place,
    /// The hub's folder.
    pub data: PathBuf,
    pub ask: Box<dyn Fn(Request) -> Outcome + Send>,
    pub tell: Box<dyn Fn(Going) + Send>,
}

pub enum News {
    Hub(Box<Update>),
    Keys(Keys, Sender<Outcome>),
    Try(Sender<Outcome>),
    /// Slack's word for what the person pressed.
    Pressed(Value),
    /// Whether presses can come, or what is wrong. From the listener with this number.
    Line(u64, Result<(), String>),
}

pub fn start(desk: Desk) -> Sender<News> {
    let (news, comes) = channel();
    let mut keys = Keys::default();
    let read = secrets::read(&desk.data.join(KEYS)).ok();
    if let Some(there) = read.and_then(|b| serde_json::from_slice(&b).ok()) {
        keys = there;
    }
    let sent = std::fs::read(desk.data.join(SENT)).ok();
    let worker = Worker {
        api: Api::new(&desk.place.base),
        sent: sent
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default(),
        desk,
        news: news.clone(),
        keys,
        slack: Slack::default(),
        sessions: BTreeMap::new(),
        all: false,
        answered: vec![],
        headings: BTreeMap::new(),
        settled: VecDeque::new(),
        trouble: None,
        failures: 0,
        again: None,
        listener: None,
        listeners: 0,
        line: None,
        going: Going::default(),
    };
    std::thread::spawn(move || worker.run(&comes));
    news
}

/// Passes on what matters here of what a window hears.
pub fn follower(news: &Sender<News>) -> impl FnMut(&Update) -> bool + Send + 'static {
    let news = news.clone();
    move |update| match update {
        Update::Whole { .. }
        | Update::Changed { .. }
        | Update::Removed { .. }
        | Update::All
        | Update::Settings { .. }
        | Update::Ending => news.send(News::Hub(Box::new(update.clone()))).is_ok(),
        _ => true,
    }
}

const KEYS: &str = "slack-keys";
/// So that a hub that starts again doesn't tell the same twice.
const SENT: &str = "slack-sent.json";

/// Names what waits, also after a restart.
type Name = (String, String);

struct Worker {
    api: Api,
    desk: Desk,
    news: Sender<News>,
    keys: Keys,
    slack: Slack,
    sessions: BTreeMap<String, Session>,
    /// The hub has told every session, so what isn't there is gone.
    all: bool,
    /// The messages about what still waits: the session, what it asks, and the message's channel and time.
    sent: Vec<(Name, (String, String))>,
    /// Those of them that say already how they were answered. The hub's word that they no longer wait comes later.
    answered: Vec<Name>,
    /// What those messages begin with. Not kept on disk, since it has names.
    headings: BTreeMap<Name, Value>,
    /// Messages that have been answered. Slack can tell of the same press twice.
    settled: VecDeque<String>,
    trouble: Option<String>,
    failures: u32,
    /// Not before this, after something went wrong.
    again: Option<Instant>,
    listener: Option<Listener>,
    listeners: u64,
    line: Option<Result<(), String>>,
    going: Going,
}

impl Worker {
    fn run(mut self, comes: &Receiver<News>) {
        self.show();
        let mut next = None;
        loop {
            let news = match next {
                None => comes.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some(pause) => comes.recv_timeout(pause),
            };
            match news {
                Ok(News::Hub(update)) if *update == Update::Ending => return,
                Ok(news) => self.hear(news),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            next = self.work();
            self.show();
        }
    }

    fn hear(&mut self, news: News) {
        match news {
            News::Hub(update) => match *update {
                Update::Whole { session, .. } | Update::Changed { session } => {
                    self.sessions.insert(session.id.clone(), session);
                }
                Update::Removed { ids } => self.sessions.retain(|id, _| !ids.contains(id)),
                Update::All => self.all = true,
                Update::Settings { settings, .. } if settings.slack != self.slack => {
                    self.slack = settings.slack;
                    self.begin_anew();
                }
                _ => {}
            },
            News::Keys(new, reply) => {
                let _ = reply.send(self.take(new).map(|()| None));
            }
            News::Try(reply) => {
                let text = "This is a test. Messages from Session hub arrive here.";
                let outcome = match self.missing() {
                    Some(what) => Err(what.into()),
                    None => self.write(text, &message::plain(text)).map(drop),
                };
                let outcome = outcome.map_err(|t| t.text);
                if outcome.is_ok() {
                    self.begin_anew();
                }
                let _ = reply.send(outcome.map(|()| None));
            }
            News::Pressed(what) => self.pressed(&what),
            News::Line(number, line) if number == self.listeners => self.line = Some(line),
            News::Line(..) => {}
        }
    }

    /// The person has changed something, so what went wrong before may work now.
    fn begin_anew(&mut self) {
        (self.trouble, self.again, self.failures) = (None, None, 0);
        (self.listener, self.line) = (None, None);
    }

    fn take(&mut self, new: Keys) -> Result<(), String> {
        let choose = |new: Option<String>, old: &Option<String>, start: &str, name: &str| {
            let Some(new) = new else {
                return Ok(old.clone());
            };
            let new = new.trim();
            let good = |c: u8| c.is_ascii_alphanumeric() || c == b'-';
            if !new.is_empty() && !(new.starts_with(start) && new.bytes().all(good)) {
                return Err(format!("The {name} token begins with {start}"));
            }
            Ok(Some(new.to_string()).filter(|k| !k.is_empty()))
        };
        let keys = Keys {
            bot: choose(new.bot, &self.keys.bot, "xoxb-", "bot")?,
            app: choose(new.app, &self.keys.app, "xapp-", "app-level")?,
        };
        let file = self.desk.data.join(KEYS);
        let saved = match keys == Keys::default() {
            true if !file.exists() => Ok(()),
            true => std::fs::remove_file(file),
            false => secrets::save(&file, &serde_json::to_vec(&keys).unwrap_or_default()),
        };
        saved.map_err(|e| format!("The tokens could not be saved: {e}"))?;
        self.keys = keys;
        self.begin_anew();
        Ok(())
    }

    /// What the person has to fill in before anything can be sent.
    fn missing(&self) -> Option<&'static str> {
        match (&self.keys.bot, self.slack.user.is_empty()) {
            (None, _) => Some("Fill in the bot token to begin."),
            (_, true) => Some("Fill in your member ID to begin."),
            _ => None,
        }
    }

    /// Do what there is to do, and say how long nothing more will come by itself.
    fn work(&mut self) -> Option<Duration> {
        if self.slack.how == How::Off || self.missing().is_some() || !self.all {
            self.listener = None;
            if self.slack.how == How::Off && self.all && !self.sent.is_empty() {
                self.sent.clear();
                self.headings.clear();
                self.save_sent();
            }
            return None;
        }
        self.keep_listening();
        if let Some(left) = self.again.and_then(|a| a.checked_duration_since(now())) {
            return Some(left);
        }
        match self.catch_up() {
            Ok(next) => {
                (self.trouble, self.again, self.failures) = (None, None, 0);
                next
            }
            Err(t) => {
                let pause = (PAUSE * 2_u32.pow(self.failures.min(10))).min(LONGEST_PAUSE);
                self.failures += 1;
                self.trouble = Some(t.text);
                self.again = Some(now() + pause);
                Some(pause)
            }
        }
    }

    /// Send what has begun to wait, and mark what no longer does. Gives when the next is due.
    fn catch_up(&mut self) -> Result<Option<Duration>, Trouble> {
        let time = SystemTime::now().duration_since(UNIX_EPOCH);
        let time = time.unwrap_or_default();
        let (mut waits, mut new, mut next) = (vec![], vec![], None::<Duration>);
        for s in self.sessions.values() {
            for ask in asked_by(s) {
                let name = (s.id.clone(), ask.id(s));
                let due = Duration::from_micros(ask.since()) + self.desk.place.wait;
                if self.sent.iter().all(|(n, _)| *n != name) {
                    match due.checked_sub(time) {
                        Some(left) if !left.is_zero() => {
                            // Not longer if the clock has been set back.
                            let left = left.min(self.desk.place.wait);
                            next = Some(next.map_or(left, |n| n.min(left)));
                        }
                        _ => {
                            let heading =
                                (self.slack.how == How::Answer).then(|| message::heading(s, &ask));
                            new.push((name.clone(), message::of(s, &ask, self.slack.how), heading));
                        }
                    }
                }
                waits.push(name);
            }
        }
        while let Some(at) = self.sent.iter().position(|(n, _)| !waits.contains(n)) {
            let (name, (channel, ts)) = self.sent[at].clone();
            let changed = match self.answered.contains(&name) {
                true => Ok(()),
                false => {
                    let heading = self.headings.get(&name);
                    self.change(&channel, &ts, message::OVER, &message::over(heading))
                }
            };
            // A message that the person has removed is no trouble.
            if let Err(t) = changed
                && t.passes
            {
                return Err(t);
            }
            self.sent.remove(at);
            self.headings.remove(&name);
            self.answered.retain(|n| *n != name);
            self.save_sent();
        }
        for (name, (text, blocks), heading) in new {
            let place = match self.write(&text, &blocks) {
                // Slack doesn't take this one as it looks, which must not hold up the others.
                Err(t) if !t.passes => self.write(&text, &message::only_told(&text))?,
                place => place?,
            };
            match heading {
                Some(heading) => self.headings.insert(name.clone(), heading),
                None => self.headings.remove(&name),
            };
            self.sent.push((name, place));
            self.save_sent();
        }
        Ok(next)
    }

    fn write(&self, text: &str, blocks: &Value) -> Result<(String, String), Trouble> {
        let bot = self.keys.bot.as_deref().unwrap_or_default();
        let said = json!({"channel":self.slack.user,"text":text,"blocks":blocks,
            "unfurl_links":false,"unfurl_media":false});
        let answer = self.api.post("chat.postMessage", bot, &said)?;
        let part = |k: &str| answer[k].as_str().unwrap_or_default().to_string();
        Ok((part("channel"), part("ts")))
    }

    fn change(&self, channel: &str, ts: &str, text: &str, blocks: &Value) -> Result<(), Trouble> {
        let bot = self.keys.bot.as_deref().unwrap_or_default();
        let said = json!({"channel":channel,"ts":ts,"text":text,"blocks":blocks});
        self.api.post("chat.update", bot, &said).map(drop)
    }

    fn save_sent(&self) {
        // At worst a message comes twice.
        let _ = std::fs::write(
            self.desk.data.join(SENT),
            serde_json::to_vec(&self.sent).unwrap_or_default(),
        );
    }

    fn keep_listening(&mut self) {
        match &self.keys.app {
            Some(app) if self.slack.how == How::Answer => {
                if self.listener.is_none() {
                    self.listeners += 1;
                    let (news, number) = (self.news.clone(), self.listeners);
                    self.listener = Some(Listener::start(self.api.clone(), app, number, news));
                }
            }
            _ => self.listener = None,
        }
    }

    fn pressed(&mut self, what: &Value) {
        // Whoever else is in the workspace has no say, however they got at the message.
        let is_mine = !self.slack.user.is_empty() && what["user"]["id"] == *self.slack.user;
        if !is_mine || self.slack.how != How::Answer {
            return;
        }
        let part = |k: &str| what["container"][k].as_str().unwrap_or_default();
        let (channel, ts) = (part("channel_id"), part("message_ts"));
        if self.settled.iter().any(|s| s == ts) {
            return;
        }
        let Some(pressed) = message::read(what) else {
            return;
        };
        let session = self.sessions.get(&pressed.session);
        let waiting = session.and_then(|s| {
            let ask = asked_by(s).into_iter().find(|a| a.id(s) == pressed.ask)?;
            Some((s, ask))
        });
        let (text, blocks) = match waiting {
            None => {
                let name = (pressed.session.clone(), pressed.ask.clone());
                (message::OVER, message::over(self.headings.get(&name)))
            }
            Some((s, ask)) => {
                match self.answer(s, &ask, &pressed.answer) {
                    Ok(said) => (said.text, message::answered(s, &ask, &said)),
                    Err(why) => {
                        // The buttons stay, so that the person can try again.
                        let _ = self.write(&why, &message::plain(&why));
                        return;
                    }
                }
            }
        };
        self.settled.push_back(ts.into());
        if self.settled.len() > 200 {
            self.settled.pop_front();
        }
        let name = (pressed.session, pressed.ask);
        // If this fails, the message is changed when the hub says that it no longer waits.
        if self.change(channel, ts, text, &blocks).is_ok() {
            self.answered.push(name);
        }
    }

    /// Answer as the window would. Gives what to say about it in Slack.
    fn answer(
        &self,
        s: &Session,
        ask: &Ask,
        answer: &message::Answer,
    ) -> Result<message::Said, String> {
        let (request, said) = message::request(s, ask, answer)?;
        (self.desk.ask)(request)?;
        Ok(said)
    }

    /// Tell the windows how it goes, if that has changed.
    fn show(&mut self) {
        let trouble = |t: &String| (t.clone(), true);
        let (text, bad) = if self.slack.how == How::Off {
            (String::new(), false)
        } else if let Some(what) = self.missing() {
            (what.into(), true)
        } else if let Some(t) = &self.trouble {
            trouble(t)
        } else if self.slack.how == How::Notify {
            ("On. You get a message in Slack.".into(), false)
        } else if self.keys.app.is_none() {
            let text = "Fill in the app-level token too, or your answers can't come back.";
            (text.into(), true)
        } else {
            match &self.line {
                None => ("Connecting to Slack.".into(), false),
                Some(Ok(())) => ("Connected. You can answer in Slack.".into(), false),
                Some(Err(t)) => trouble(t),
            }
        };
        let going = Going {
            bot: self.keys.bot.is_some(),
            app: self.keys.app.is_some(),
            text,
            bad,
        };
        if going != self.going {
            self.going = going.clone();
            (self.desk.tell)(going);
        }
    }
}

fn now() -> Instant {
    Instant::now()
}
