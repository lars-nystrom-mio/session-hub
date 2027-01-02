//! Which versions of its instructions a session has run with, and how the work went, in numbers. They are there so that
//! a change to what sessions are told can be judged by what came of it.
//!
//! Only numbers, versions, dates and fixed words are kept here, and never anything that was said.
use crate::delivery::{Delivery, Ended};
use crate::failure::Failure;
use crate::pull::Pull;
use crate::session::{Role, Session};
use crate::used::Used;
use chrono::{Days, Local, NaiveDate};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// In place of a version for a conversation that began before versions were kept, or whose text can't be found.
pub const UNKNOWN: &str = "unknown";

/// How many days are summed up when nothing else is asked for.
const USUAL_DAYS: u64 = 7;

/// A session's own, in its record.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Figures {
    /// The version of the wording that the conversation keeps. It names a file.
    pub wording: String,
    pub now: Versions,
    /// One for each day and each set of versions, in the order that they came.
    pub days: Vec<Day>,
    /// What waits for the person.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    waiting: Vec<Waiting>,
    /// Since when it waits for a place among the sessions that run, in microseconds since 1970.
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<u64>,
    /// A turn has begun and not ended. Unlike the record's `in_turn`, not while a message only waits for a process.
    #[serde(skip_serializing_if = "is_nothing")]
    at_work: bool,
    /// Only for a delivery, and not for one that began before this was kept, since nobody knows how long it had waited.
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<Delivery>,
}

/// What a session runs with.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Versions {
    /// Of its role's instructions. Empty before its first process.
    pub instructions: String,
    /// Of the tools' descriptions and what else the hub says along the way. These are always the hub's own, also in a
    /// conversation that keeps older instructions.
    pub tools: String,
    /// Claude Code's own. Empty before the first turn, and so is the model.
    pub claude: String,
    pub model: String,
    /// The `told` of the orchestrator that it works for.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub under: String,
}

impl Versions {
    /// Both versions of what it is told, as one.
    pub fn told(&self) -> String {
        match self.instructions.as_str() {
            "" => UNKNOWN.into(),
            i => format!("{i}+{}", self.tools),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Day {
    /// `2027-01-01`, in the PC's time zone.
    pub day: String,
    pub ran: Versions,
    #[serde(default)]
    pub counts: Counts,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Counts {
    #[serde(skip_serializing_if = "is_nothing")]
    pub turns: u32,
    /// What the turns that ended on this day would have cost at the API's prices, in millionths of a dollar.
    #[serde(skip_serializing_if = "is_nothing")]
    pub cost: u64,
    /// Turns that failed, processes that ended by themselves, and starts that Claude Code or git refused.
    #[serde(skip_serializing_if = "is_nothing")]
    pub errors: u32,
    /// Those by `Failure::word`. What is missing was counted before this was kept, and nobody knows why it failed.
    #[serde(skip_serializing_if = "is_nothing")]
    pub causes: BTreeMap<String, u32>,
    /// Turns that the end of a hub cut off, and that went on with the next one.
    #[serde(skip_serializing_if = "is_nothing")]
    pub cut_off: u32,
    /// Turns that ended without a report on what it was given.
    #[serde(skip_serializing_if = "is_nothing")]
    pub silent: u32,
    /// Messages that the person wrote to it past its orchestrator.
    #[serde(skip_serializing_if = "is_nothing")]
    pub direct: u32,
    /// Sessions that it wanted to start and the hub refused, by `Refusal::word`.
    #[serde(skip_serializing_if = "is_nothing")]
    pub refused: BTreeMap<String, u32>,
    /// What waited for the person until it was answered.
    #[serde(skip_serializing_if = "is_nothing")]
    pub questions: Waits,
    #[serde(skip_serializing_if = "is_nothing")]
    pub permissions: Waits,
    /// Plans that waited for a go, and work that waited in review.
    #[serde(skip_serializing_if = "is_nothing")]
    pub approvals: Waits,
    /// For a place among the sessions that run.
    #[serde(skip_serializing_if = "is_nothing")]
    pub places: Waits,
    /// For an orchestrator: items in its plan that waited for earlier ones.
    #[serde(skip_serializing_if = "is_nothing")]
    pub items: Waits,
}

fn is_nothing<T: Default + PartialEq>(it: &T) -> bool {
    *it == T::default()
}

/// In seconds.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Waits {
    pub n: u32,
    pub total: u64,
    pub longest: u64,
}

impl Waits {
    /// One more. Both are in microseconds since 1970.
    fn one(&mut self, since: u64, until: u64) {
        let took = until.saturating_sub(since) / 1_000_000;
        self.add(&Waits {
            n: 1,
            total: took,
            longest: took,
        });
    }

    fn add(&mut self, other: &Waits) {
        self.n += other.n;
        self.total += other.total;
        self.longest = self.longest.max(other.longest);
    }
}

impl Counts {
    fn add(&mut self, other: &Counts) {
        self.turns += other.turns;
        self.cost += other.cost;
        self.errors += other.errors;
        for (why, n) in &other.causes {
            *self.causes.entry(why.clone()).or_default() += n;
        }
        self.cut_off += other.cut_off;
        self.silent += other.silent;
        self.direct += other.direct;
        for (why, n) in &other.refused {
            *self.refused.entry(why.clone()).or_default() += n;
        }
        self.questions.add(&other.questions);
        self.permissions.add(&other.permissions);
        self.approvals.add(&other.approvals);
        self.places.add(&other.places);
        self.items.add(&other.items);
    }
}

/// When an item in a plan began to wait for earlier ones, and what its orchestrator ran with then. It is kept beside the
/// figures, since the item's name is someone's own words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Since {
    /// In microseconds since 1970.
    at: u64,
    ran: Versions,
}

/// Why the hub refused to start a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// Something was missing, or wasn't one of the choices.
    Arguments,
    /// There is a session with that name.
    Name,
    /// The plan waits for the person's go.
    Gate,
    /// The item isn't in the plan, or there is no plan.
    Item,
    /// The plan says that the item doesn't start.
    Held,
    /// Another session works on the item.
    Taken,
    /// The items before it aren't finished.
    Order,
    /// The person hasn't written what was quoted.
    Quote,
    /// The person's words stood as the orchestrator's own.
    Copied,
    /// A folder that the person hasn't given.
    Folder,
    /// More freedom than the person allows.
    Mode,
    /// The person wants it in the repository's sandbox, and none can be used.
    Sandbox,
    /// Everything was in order, and it still couldn't be done.
    Other,
}

impl Refusal {
    pub fn word(self) -> &'static str {
        match self {
            Refusal::Arguments => "arguments",
            Refusal::Name => "name",
            Refusal::Gate => "gate",
            Refusal::Item => "item",
            Refusal::Held => "held",
            Refusal::Taken => "taken",
            Refusal::Order => "order",
            Refusal::Quote => "quote",
            Refusal::Copied => "copied",
            Refusal::Folder => "folder",
            Refusal::Mode => "mode",
            Refusal::Sandbox => "sandbox",
            Refusal::Other => "other",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum On {
    Question,
    Permission,
    /// The go for a plan.
    Go,
    /// What to do with finished work.
    Review,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Waiting {
    on: On,
    /// In microseconds since 1970. No two of a session's begin in the same one.
    since: u64,
    /// What the session ran with then, which may have changed when the answer comes.
    #[serde(default)]
    ran: Versions,
}

impl Waiting {
    /// A session has at most one review, and reporting it again doesn't make it another.
    fn is(&self, other: &Waiting) -> bool {
        self.on == other.on && (self.on == On::Review || self.since == other.since)
    }
}

fn waiting(s: &Session, ran: &Versions) -> Vec<Waiting> {
    let wait = |on, since| Waiting {
        on,
        since,
        ran: ran.clone(),
    };
    let needs = s.needs.iter().map(|n| match n.is_question() {
        true => wait(On::Question, n.asked),
        false => wait(On::Permission, n.asked),
    });
    let questions = s.questions.iter().map(|q| wait(On::Question, q.since));
    let gate = s.plan.as_ref().and_then(|p| p.gate.as_ref());
    let gate = gate.map(|g| wait(On::Go, g.since));
    // Also while it works on something else, unlike what the window shows.
    let over = s.pull.as_ref().is_some_and(Pull::is_over);
    let review = s.reported.as_ref().filter(|r| r.kind == "IN_REVIEW");
    let review = review.filter(|r| !r.seen && !over);
    let review = review.map(|r| wait(On::Review, r.at * 1_000_000));
    let all = needs.chain(questions).chain(gate).chain(review);
    // An earlier hub may not have written down when.
    all.filter(|w| w.since > 0).collect()
}

impl Figures {
    /// For a new session. `created` is in microseconds since 1970.
    pub fn of(role: Role, created: u64) -> Self {
        Figures {
            delivery: (role == Role::Delivery).then(|| Delivery::new(created)),
            ..Figures::default()
        }
    }

    pub fn count(&mut self, add: impl FnOnce(&mut Counts)) {
        let now = self.now.clone();
        add(self.on(&today(), &now));
    }

    pub fn used(&self) -> Used {
        let of = |d: &Day| Used {
            total: d.counts.cost,
            day: d.day.clone(),
            that_day: d.counts.cost,
        };
        let any = self.days.iter().filter(|d| d.counts.cost > 0);
        any.map(of).collect::<Vec<_>>().iter().collect()
    }

    pub fn refused(&mut self, why: Refusal) {
        let word = why.word().into();
        self.count(|c| *c.refused.entry(word).or_default() += 1);
    }

    pub fn error(&mut self, why: Failure) {
        let word = why.word().into();
        self.count(|c| {
            c.errors += 1;
            *c.causes.entry(word).or_default() += 1;
        });
    }

    /// Nothing is under way any more, so a hub that ends now cuts nothing off.
    pub fn turn_over(&mut self) {
        self.at_work = false;
    }

    /// What the last hub's end cut off goes on. It may only have been a message that waited, and then it isn't counted.
    pub fn went_on(&mut self) {
        if std::mem::take(&mut self.at_work) {
            self.count(|c| c.cut_off += 1);
        }
    }

    /// There is no place for it to run. True when it has just begun to wait. `now` is in microseconds since 1970, here
    /// and below.
    pub fn waits_for_place(&mut self, now: u64) -> bool {
        let new = self.place.is_none();
        self.place.get_or_insert(now);
        new
    }

    /// It no longer waits for a place, if it did.
    pub fn got_place(&mut self, now: u64) {
        if let Some(since) = self.place.take() {
            self.count(|c| c.places.one(since, now));
        }
    }

    /// It never got one, or nobody knows how long it waited.
    pub fn needs_no_place(&mut self) {
        self.place = None;
    }

    /// An item in its plan begins to wait for earlier ones.
    pub fn item_waits(&self, now: u64) -> Since {
        Since {
            at: now,
            ran: self.now.clone(),
        }
    }

    pub fn item_waited(&mut self, Since { at, ran }: &Since, now: u64) {
        self.on(&today(), ran).items.one(*at, now);
    }

    fn on(&mut self, day: &str, ran: &Versions) -> &mut Counts {
        let same = |d: &Day| d.day == day && d.ran == *ran;
        let at = self.days.iter().rposition(same).unwrap_or_else(|| {
            self.days.push(Day {
                day: day.into(),
                ran: ran.clone(),
                counts: Counts::default(),
            });
            self.days.len() - 1
        });
        &mut self.days[at].counts
    }

    /// A process starts with this.
    pub fn starts(&mut self, instructions: &str, tools: &str, under: &str) {
        let told = |v: &mut Versions| {
            v.instructions = instructions.into();
            v.tools = tools.into();
            v.under = under.into();
        };
        told(&mut self.now);
        // What was counted before the first one belongs to it.
        let waited = self.waiting.iter_mut().map(|w| &mut w.ran);
        let delivery = self.delivery.iter_mut().map(|d| &mut d.ran);
        let before = self.days.iter_mut().map(|d| &mut d.ran);
        let before = before.chain(waited).chain(delivery);
        before.filter(|r| r.instructions.is_empty()).for_each(told);
    }

    /// A turn begins, and Claude Code says what it is. True when there is something new to save.
    pub fn runs(&mut self, claude: &str, model: &str) -> bool {
        (self.now.claude, self.now.model) = (claude.into(), model.into());
        let before = self.days.len();
        self.count(|_| {});
        !std::mem::replace(&mut self.at_work, true) || self.days.len() > before
    }

    /// Count what no longer waits. Called each time something about the session may have changed. `now` is in
    /// microseconds since 1970.
    pub fn follow(&mut self, session: &Session, now: u64) {
        for Waiting { on, since, ran } in self.no_longer_waits(session) {
            // It went on to something else before the person had decided.
            let kind = session.reported.as_ref().map_or("", |r| r.kind.as_str());
            if on == On::Review && !matches!(kind, "IN_REVIEW" | "DONE" | "PARKED") {
                continue;
            }
            let c = self.on(&today(), &ran);
            let waits = match on {
                On::Question => &mut c.questions,
                On::Permission => &mut c.permissions,
                On::Go | On::Review => &mut c.approvals,
            };
            waits.one(since, now);
            if let Some(d) = &mut self.delivery {
                d.has_waited(since, now);
            }
        }
        let waiting = self.waiting_since();
        if let Some(d) = &mut self.delivery {
            d.follow(session, &waiting, now);
        }
    }

    fn waiting_since(&self) -> Vec<u64> {
        self.waiting.iter().map(|w| w.since).collect()
    }

    /// The person wants the session to end. `now` is in microseconds since 1970.
    pub fn stopped(&mut self, now: u64) {
        let waiting = self.waiting_since();
        if let Some(d) = &mut self.delivery {
            d.stopped(&waiting, now);
        }
    }

    /// Someone writes to the session.
    pub fn goes_on(&mut self) {
        self.delivery.iter_mut().for_each(Delivery::goes_on);
    }

    /// Take over what waits now, and give what did before and doesn't any more.
    fn no_longer_waits(&mut self, session: &Session) -> Vec<Waiting> {
        let mut new = waiting(session, &self.now);
        let old = std::mem::take(&mut self.waiting);
        let mut gone = vec![];
        for w in old {
            match new.iter_mut().find(|n| n.is(&w)) {
                Some(n) => *n = w,
                None => gone.push(w),
            }
        }
        self.waiting = new;
        gone
    }

    /// What it asked Claude Code for was called off, and nobody answered. That isn't counted.
    pub fn called_off(&mut self, session: &Session) {
        self.no_longer_waits(session);
    }
}

/// As days are written here, in the PC's time zone.
pub fn today() -> String {
    Local::now().date_naive().to_string()
}

/// The first and last day that someone asks for: a number of days up to today, a first day, or both days.
pub fn period(asked: &[String]) -> Result<(String, String), String> {
    period_to(asked, Local::now().date_naive())
}

fn period_to(asked: &[String], today: NaiveDate) -> Result<(String, String), String> {
    let help = || {
        "Give a number of days, or the first and last day, such as: figures 14, or figures 2027-01-01 2027-01-14"
            .to_string()
    };
    let back = |n: u64| today.checked_sub_days(Days::new(n.checked_sub(1)?));
    let day = |s: &String| s.parse::<NaiveDate>().ok();
    let (from, to) = match asked {
        [] => (back(USUAL_DAYS), Some(today)),
        [n] if !n.contains('-') => (n.parse().ok().and_then(back), Some(today)),
        [from] => (day(from), Some(today)),
        [from, to] => (day(from), day(to)),
        _ => return Err(help()),
    };
    match (from, to) {
        (Some(from), Some(to)) if from <= to => Ok((from.to_string(), to.to_string())),
        _ => Err(help()),
    }
}

/// What came of one version of what sessions are told.
#[derive(Default)]
struct Sum {
    /// When it was first used, also before the period.
    first: String,
    sessions: u32,
    with: BTreeSet<String>,
    own: Counts,
    ended: Ended,
    /// For an orchestrator: its sessions.
    started: u32,
    theirs: Counts,
    their_ended: Ended,
}

/// The days from `from` to `to`, by version of what sessions were told, as text to read.
pub fn sum_up<'a>(all: impl Iterator<Item = (Role, &'a Figures)>, from: &str, to: &str) -> String {
    let order = |r: Role| match r {
        Role::Orchestrator => (0, "orchestrator"),
        Role::Delivery => (1, "delivery"),
        Role::Exploration => (2, "exploration"),
    };
    let mut first: BTreeMap<_, &str> = BTreeMap::new();
    let mut sums: BTreeMap<_, Sum> = BTreeMap::new();
    for (role, figures) in all {
        let (mut mine, mut under) = (BTreeSet::new(), BTreeSet::new());
        for d in &figures.days {
            let key = (order(role), d.ran.told());
            let since = first.entry(key.clone()).or_insert(&d.day);
            *since = (*since).min(&d.day);
            if d.day.as_str() < from || d.day.as_str() > to {
                continue;
            }
            let sum = sums.entry(key.clone()).or_default();
            sum.own.add(&d.counts);
            if !d.ran.claude.is_empty() {
                let with = format!("Claude Code {} with {}", d.ran.claude, d.ran.model);
                sum.with.insert(with);
            }
            mine.insert(key);
            if !d.ran.under.is_empty() {
                let key = (order(Role::Orchestrator), d.ran.under.clone());
                let sum = sums.entry(key.clone()).or_default();
                sum.theirs.add(&d.counts);
                under.insert(key);
            }
        }
        let end = figures.delivery.as_ref().and_then(|d| {
            let end = d.end.as_ref()?;
            let within = (from..=to).contains(&end.day.as_str());
            within.then_some((&d.ran, end))
        });
        if let Some((ran, end)) = end {
            // All that the session has used, since a turn's cost isn't known until after the report in it.
            let cost = figures.used().total;
            let key = (order(role), ran.told());
            sums.entry(key.clone()).or_default().ended.add(end, cost);
            mine.insert(key);
            if !ran.under.is_empty() {
                let key = (order(Role::Orchestrator), ran.under.clone());
                let sum = sums.entry(key.clone()).or_default();
                sum.their_ended.add(end, cost);
                under.insert(key);
            }
        }
        for key in mine {
            sums.entry(key).or_default().sessions += 1;
        }
        for key in under {
            sums.entry(key).or_default().started += 1;
        }
    }
    let mut text = format!("From {from} to {to}\n");
    if sums.is_empty() {
        text += "\nNothing was counted.\n";
    }
    for (key, sum) in &mut sums {
        sum.first = first.get(key).copied().unwrap_or_default().into();
    }
    let mut sums: Vec<_> = sums.into_iter().collect();
    sums.sort_by(|((a, _), x), ((b, _), y)| (a, &x.first).cmp(&(b, &y.first)));
    for (((_, role), told), sum) in &sums {
        text += &format!("\n{role} {told}");
        if !sum.first.is_empty() {
            text += &format!(", first used {}", sum.first);
        }
        text += "\n";
        for with in &sum.with {
            text += &format!("  {with}\n");
        }
        text += &format!("  Sessions: {}\n", sum.sessions);
        text += &in_lines(&sum.own, *role != "orchestrator");
        if *role == "delivery" {
            text += &sum.ended.in_lines(took);
        }
        if sum.started > 0 {
            text += &format!("  Sessions that worked for it: {}\n", sum.started);
            let theirs = in_lines(&sum.theirs, true) + &sum.their_ended.in_lines(took);
            text.extend(theirs.lines().map(|l| format!("  {l}\n")));
        }
    }
    text
}

/// `reports` for sessions that have an orchestrator to report to.
fn in_lines(c: &Counts, reports: bool) -> String {
    let mut causes = c.causes.clone();
    let known: u32 = causes.values().sum();
    if c.errors > known {
        *causes.entry(Failure::Unknown.word().into()).or_default() += c.errors - known;
    }
    let mut text = format!("  Turns: {}\n", c.turns);
    text += &format!("  Errors: {}{}\n", c.errors, by_word(&causes));
    text += &format!("  Turns cut off that went on: {}\n", c.cut_off);
    if reports {
        text += &format!("  Turns that ended without a report: {}\n", c.silent);
        text += &format!("  Messages from the person directly: {}\n", c.direct);
    } else {
        let n: u32 = c.refused.values().sum();
        text += &format!("  Refused starts: {n}{}\n", by_word(&c.refused));
    }
    for (what, w) in [
        ("Questions", &c.questions),
        ("Permission requests", &c.permissions),
        ("Approvals", &c.approvals),
        // An orchestrator starts at once, and only it has a plan.
        match reports {
            true => ("Waits for a place to run", &c.places),
            false => ("Items that waited for earlier ones", &c.items),
        },
    ] {
        text += &match w.n {
            0 => format!("  {what}: 0\n"),
            n => format!(
                "  {what}: {n}, waited {} on average and {} at most\n",
                took(w.total / u64::from(n)),
                took(w.longest)
            ),
        };
    }
    text
}

/// ` (limit 2, unknown 1)`, or nothing when there are none.
fn by_word(all: &BTreeMap<String, u32>) -> String {
    let all: Vec<_> = all.iter().map(|(why, n)| format!("{why} {n}")).collect();
    match all.is_empty() {
        true => String::new(),
        false => format!(" ({})", all.join(", ")),
    }
}

fn took(s: u64) -> String {
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        _ => format!("{} h {} min", s / 3600, s / 60 % 60),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn session() -> Session {
        serde_json::from_value(
            json!({"id":"a","name":"n","role":"orchestrator","folder":"/x",
            "setup":{"model":"m","mode":"manual"},"state":"idle"}),
        )
        .unwrap()
    }

    fn with(more: serde_json::Value) -> Session {
        let mut all = serde_json::to_value(session()).unwrap();
        for (k, v) in more.as_object().unwrap() {
            all[k] = v.clone();
        }
        serde_json::from_value(all).unwrap()
    }

    const S: u64 = 1_000_000;

    #[test]
    fn what_waits_is_counted_when_it_no_longer_does() {
        let mut f = Figures::default();
        let need =
            |id: &str, tool: &str, at: u64| json!({"id":id,"tool":tool,"input":{},"asked":at * S});
        let question = json!([{"id":"q","name":"q","text":"","choices":[],"recommend":1,"why":"","since":20 * S}]);
        let plan = json!({"title":"","items":[],"gate":{"since":30 * S}});
        let all = json!({"needs":[need("1", "Bash", 10), need("2", "AskUserQuestion", 11)],
            "questions":question,"plan":plan});
        f.follow(&with(all), 30 * S);
        assert!(f.days.is_empty());
        // Changed, and still the same question to the person.
        let mut other = question.clone();
        other[0]["id"] = "r".into();
        f.follow(&with(json!({"questions":other,"plan":plan})), 41 * S);
        let waits = |n, total, longest| Waits { n, total, longest };
        assert_eq!(f.days[0].counts.questions, waits(1, 30, 30));
        assert_eq!(f.days[0].counts.permissions, waits(1, 31, 31));
        f.follow(&session(), 60 * S);
        assert_eq!(f.days[0].counts.questions, waits(2, 70, 40));
        assert_eq!(f.days[0].counts.approvals, waits(1, 30, 30));
        assert_eq!(f.days.len(), 1);
    }

    #[test]
    fn a_review_waits_until_it_is_merged_or_taken_off_the_list() {
        let report =
            |kind: &str, seen: bool| json!({"kind":kind,"summary":"","at":100,"seen":seen});
        let waits = json!({"reported":report("IN_REVIEW", false)});
        let over = [
            json!({"reported":report("IN_REVIEW", true)}),
            json!({"reported":report("DONE", false)}),
            json!({"reported":report("IN_REVIEW", false),"pull":{"url":"u","state":"merged"}}),
        ];
        for after in over {
            let mut f = Figures::default();
            f.follow(&with(waits.clone()), 100 * S);
            let mut working = waits.clone();
            working["state"] = "working".into();
            f.follow(&with(working), 110 * S);
            assert!(f.days.is_empty());
            f.follow(&with(after), 160 * S);
            assert_eq!(f.days[0].counts.approvals.total, 60);
        }
    }

    #[test]
    fn a_review_that_is_reported_again_is_the_same() {
        let report = |kind: &str, at: u64| json!({"reported":{"kind":kind,"summary":"","at":at}});
        let mut f = Figures::default();
        f.follow(&with(report("IN_REVIEW", 100)), 100 * S);
        // Also when another hub has taken over meanwhile.
        let mut f: Figures = serde_json::from_value(json!(f)).unwrap();
        f.follow(&with(report("IN_REVIEW", 130)), 130 * S);
        assert!(f.days.is_empty());
        f.follow(&with(report("DONE", 220)), 220 * S);
        let approvals = &f.days[0].counts.approvals;
        assert_eq!((approvals.n, approvals.total), (1, 120));
        // It had a question instead, so nothing was approved.
        f.follow(&with(report("IN_REVIEW", 300)), 300 * S);
        f.follow(&with(report("QUESTION", 310)), 310 * S);
        assert_eq!(f.days[0].counts.approvals.n, 1);
    }

    #[test]
    fn a_wait_belongs_to_the_version_it_began_with() {
        let mut f = Figures::default();
        let asks = json!({"questions":[{"id":"q","name":"q","text":"","choices":[],"recommend":1,"why":"",
            "since":S}]});
        f.starts("aa", "t", "");
        f.follow(&with(asks), 2 * S);
        f.starts("bb", "t", "");
        f.follow(&session(), 9 * S);
        assert_eq!(f.days.len(), 1);
        assert_eq!(f.days[0].ran.instructions, "aa");
    }

    #[test]
    fn what_nobody_answered_is_not_counted() {
        let mut f = Figures::default();
        let need = json!({"needs":[{"id":"1","tool":"Bash","input":{},"asked":S}]});
        f.follow(&with(need), 2 * S);
        f.called_off(&session());
        f.follow(&session(), 9 * S);
        assert!(f.days.is_empty());
    }

    #[test]
    fn each_set_of_versions_has_its_own_counts() {
        let mut f = Figures::default();
        f.count(|c| c.direct += 1);
        f.starts("aa", "t", "oo+t");
        assert_eq!((f.days.len(), f.days[0].ran.told().as_str()), (1, "aa+t"));
        assert!(f.runs("2.1", "opus"));
        assert!(!f.runs("2.1", "opus"));
        f.turn_over();
        assert!(f.runs("2.1", "opus"));
        f.count(|c| c.turns += 1);
        assert!(f.runs("2.1", "sonnet"));
        f.count(|c| c.turns += 1);
        f.runs("2.1", "opus");
        f.count(|c| c.turns += 1);
        let turns: Vec<_> = f.days.iter().map(|d| d.counts.turns).collect();
        assert_eq!(turns, [0, 2, 1]);

        // And comes back from the record.
        let kept = serde_json::to_string(&f).unwrap();
        assert_eq!(serde_json::from_str::<Figures>(&kept).unwrap(), f);
    }

    #[test]
    fn a_delivery_ends_with_the_version_it_began_with() {
        let mut f = Figures::of(Role::Delivery, S);
        f.starts("aa", "t", "oo+t");
        f.starts("bb", "t", "pp+t");
        let report = |kind: &str| json!({"reported":{"kind":kind,"summary":"","at":11}});
        f.follow(&with(report("IN_REVIEW")), 11 * S);
        f.follow(&with(report("DONE")), 71 * S);
        let text = sum_up([(Role::Delivery, &f)].into_iter(), "2027-01-01", "9999");
        let line = "done: 1, median 1 min from start to end, 1 min waiting for the person\n";
        assert!(text.contains("delivery aa+t\n  Sessions: 1\n"), "{text}");
        assert!(text.contains("orchestrator oo+t\n"), "{text}");
        assert_eq!(text.matches(line).count(), 2, "{text}");

        // One from before this was kept, and other kinds of sessions.
        let old: Figures = serde_json::from_value(json!({"wording":"aa"})).unwrap();
        for mut f in [old, Figures::of(Role::Exploration, S)] {
            f.follow(&with(report("DONE")), 71 * S);
            f.stopped(72 * S);
            assert_eq!(f.delivery, None);
        }
    }

    #[test]
    fn only_a_turn_that_had_begun_was_cut_off() {
        let cut_off = |f: &Figures| f.days.iter().map(|d| d.counts.cut_off).sum::<u32>();
        let mut f = Figures::default();
        f.went_on();
        f.runs("2.1", "opus");
        // Another hub takes over, and is ended before the turn has begun again.
        let mut f: Figures = serde_json::from_value(json!(f)).unwrap();
        f.went_on();
        f.went_on();
        assert_eq!(cut_off(&f), 1);
        f.runs("2.1", "opus");
        f.turn_over();
        f.went_on();
        assert_eq!(cut_off(&f), 1);
    }

    #[test]
    fn a_wait_for_a_place_is_counted_when_it_gets_one() {
        let mut f = Figures::default();
        f.got_place(S);
        assert!(f.days.is_empty());
        assert!(f.waits_for_place(10 * S));
        assert!(!f.waits_for_place(20 * S));
        f.got_place(70 * S);
        f.waits_for_place(80 * S);
        f.needs_no_place();
        f.got_place(90 * S);
        let waited = Waits {
            n: 1,
            total: 60,
            longest: 60,
        };
        assert_eq!(f.days[0].counts.places, waited);
    }

    #[test]
    fn errors_from_before_their_causes_were_kept_are_unknown() {
        let old = json!({"days":[{"day":"2027-01-01","ran":{"instructions":"aa","tools":"t"},"counts":{"errors":3}}]});
        let old: Figures = serde_json::from_value(old).unwrap();
        let mut new = old.clone();
        new.days[0].counts.errors = 4;
        // One is of a kind that a newer version knows.
        new.days[0].counts.causes = [("limit".into(), 2), ("newer".into(), 1)].into();
        let all = [&old, &new].map(|f| (Role::Delivery, f));
        let text = sum_up(all.into_iter(), "2027-01-01", "2027-01-01");
        let wanted = "  Errors: 7 (limit 2, newer 1, unknown 4)\n";
        assert!(text.contains(wanted), "{text}");
    }

    fn day(day: &str, told: &str, under: &str, counts: Counts) -> Day {
        Day {
            day: day.into(),
            ran: Versions {
                instructions: told.into(),
                tools: "t".into(),
                claude: "2.1".into(),
                model: "opus".into(),
                under: under.into(),
            },
            counts,
        }
    }

    #[test]
    fn a_period_is_summed_up_by_version() {
        let of = |days: Vec<Day>| Figures {
            days,
            ..Figures::default()
        };
        let turns = |turns| Counts {
            turns,
            ..Counts::default()
        };
        let refused = Counts {
            turns: 2,
            refused: [("order".to_string(), 2), ("gate".to_string(), 1)].into(),
            items: Waits {
                n: 2,
                total: 60,
                longest: 40,
            },
            questions: Waits {
                n: 2,
                total: 7300,
                longest: 7200,
            },
            ..Counts::default()
        };
        let direct = Counts {
            turns: 4,
            errors: 1,
            causes: [("limit".to_string(), 1)].into(),
            cut_off: 1,
            places: Waits {
                n: 1,
                total: 90,
                longest: 90,
            },
            direct: 1,
            silent: 1,
            ..Counts::default()
        };
        let orchestrators = [
            of(vec![
                day("2026-12-01", "bb", "", turns(100)),
                day("2026-12-31", "bb", "", refused),
                day("2027-01-01", "aa", "", turns(5)),
            ]),
            of(vec![day("2027-01-01", "aa", "", turns(1))]),
        ];
        // Two minutes, of which one waiting, and the cost also of what came after the period.
        let end = |how: &str, day: &str, took: u64| {
            let end = json!({"how":how,"day":day,"took":took,"waited":60});
            let ran = json!({"instructions":"cc","tools":"t","under":"bb+t"});
            serde_json::from_value(json!({"ran":ran,"end":end})).unwrap()
        };
        let costs = Counts {
            cost: 1_500_000,
            ..direct.clone()
        };
        let delivery = Figures {
            delivery: end("merged", "2027-01-01", 120),
            ..of(vec![
                day("2026-12-31", "cc", "bb+t", direct),
                day("2027-01-02", "cc", "bb+t", costs),
            ])
        };
        // It had no turn in the period, and was merged in it.
        let merged = Figures {
            delivery: end("merged", "2026-12-31", 7200),
            ..of(vec![day("2026-12-30", "cc", "bb+t", turns(1))])
        };
        let later = Figures {
            delivery: end("parked", "2027-01-02", 5),
            ..Figures::default()
        };
        let deliveries = [delivery, merged, later];
        let all = orchestrators.iter().map(|o| (Role::Orchestrator, o));
        let all = all.chain(deliveries.iter().map(|d| (Role::Delivery, d)));
        let text = sum_up(all, "2026-12-31", "2027-01-01");
        let wanted = "\
From 2026-12-31 to 2027-01-01

orchestrator bb+t, first used 2026-12-01
  Claude Code 2.1 with opus
  Sessions: 1
  Turns: 2
  Errors: 0
  Turns cut off that went on: 0
  Refused starts: 3 (gate 1, order 2)
  Questions: 2, waited 1 h 0 min on average and 2 h 0 min at most
  Permission requests: 0
  Approvals: 0
  Items that waited for earlier ones: 2, waited 30 s on average and 40 s at most
  Sessions that worked for it: 2
    Turns: 4
    Errors: 1 (limit 1)
    Turns cut off that went on: 1
    Turns that ended without a report: 1
    Messages from the person directly: 1
    Questions: 0
    Permission requests: 0
    Approvals: 0
    Waits for a place to run: 1, waited 1 min on average and 1 min at most
    Deliveries that ended: 2
      merged: 2, median 1 h 1 min from start to end, 1 min waiting for the person, worth $0.75 at API prices

orchestrator aa+t, first used 2027-01-01
  Claude Code 2.1 with opus
  Sessions: 2
  Turns: 6
  Errors: 0
  Turns cut off that went on: 0
  Refused starts: 0
  Questions: 0
  Permission requests: 0
  Approvals: 0
  Items that waited for earlier ones: 0

delivery cc+t, first used 2026-12-30
  Claude Code 2.1 with opus
  Sessions: 2
  Turns: 4
  Errors: 1 (limit 1)
  Turns cut off that went on: 1
  Turns that ended without a report: 1
  Messages from the person directly: 1
  Questions: 0
  Permission requests: 0
  Approvals: 0
  Waits for a place to run: 1, waited 1 min on average and 1 min at most
  Deliveries that ended: 2
    merged: 2, median 1 h 1 min from start to end, 1 min waiting for the person, worth $0.75 at API prices
";
        assert_eq!(text, wanted);
        let nothing = sum_up([].into_iter(), "2027-01-01", "2027-01-01");
        assert!(nothing.ends_with("Nothing was counted.\n"));
    }

    #[test]
    fn a_period_can_be_asked_for_in_several_ways() {
        let today = NaiveDate::from_ymd_opt(2027, 1, 3).unwrap();
        let ask = |asked: &[&str]| {
            let asked: Vec<String> = asked.iter().map(|a| a.to_string()).collect();
            period_to(&asked, today).ok()
        };
        let days = |from: &str, to: &str| Some((from.to_string(), to.to_string()));
        assert_eq!(ask(&[]), days("2026-12-28", "2027-01-03"));
        assert_eq!(ask(&["1"]), days("2027-01-03", "2027-01-03"));
        assert_eq!(ask(&["2026-12-01"]), days("2026-12-01", "2027-01-03"));
        assert_eq!(
            ask(&["2026-12-01", "2026-12-14"]),
            days("2026-12-01", "2026-12-14")
        );
        for wrong in [
            &["0"][..],
            &["x"],
            &["2027-01-02", "2027-01-01"],
            &["-3"],
            &["1", "2", "3"],
        ] {
            assert_eq!(ask(wrong), None, "{wrong:?}");
        }
    }
}
