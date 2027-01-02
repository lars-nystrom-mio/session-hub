//! The rows a conversation is drawn as. A row only says which item it shows and which part of it, so that a long
//! conversation is cheap to keep. `rows.rs` makes what the window draws, for the rows in view.
use crate::words;
use hub_core::conversation::{CUT_OFF, Item, Kind, LOST};
use hub_core::markdown::{Block, with_quotes};
use hub_core::passed;
use std::collections::HashMap;

#[derive(Debug, PartialEq, Clone)]
pub struct Row {
    pub item: usize,
    pub part: Part,
}

#[derive(Debug, PartialEq, Clone)]
pub enum Part {
    /// What the person wrote, here or to the orchestrator that passed it on.
    Person,
    Note,
    /// One block of an answer. `quote` is all of the quote that begins in it.
    Answer {
        block: Block,
        first: bool,
        quote: Option<String>,
    },
    /// A run of steps that only Claude cares about, such as commands and searches, on one line.
    Steps(Steps),
    /// One of those steps, a message between sessions or an error, on one line.
    Fold(Fold),
    /// Rows of an opened fold: a block of a message, a call's input, and what it gave.
    Letter {
        block: Block,
        first: bool,
        quote: Option<String>,
    },
    Call {
        all: bool,
    },
    Output {
        all: bool,
    },
}

/// The steps are the items from the row's own to `last` that `is_step` is true for.
#[derive(Debug, PartialEq, Clone, Default)]
pub struct Steps {
    pub last: usize,
    pub open: bool,
}

#[derive(Debug, PartialEq, Clone, Default)]
pub struct Fold {
    /// How many rows after this one belong to it. None when it is closed.
    pub open: usize,
}

/// How a tool call went.
#[derive(Debug, PartialEq, Clone, Copy, Default)]
pub struct Went {
    /// The item with what the call returned.
    pub result: Option<usize>,
    /// What the person answered when they were asked about this call.
    pub answer: Option<Answered>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Answered {
    Allowed,
    Refused,
}

/// What happened to the rows, in order.
#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Change {
    Changed(usize),
    Added(usize, usize),
    Removed(usize, usize),
}

#[derive(Default)]
pub struct Feed {
    items: Vec<Item>,
    rows: Vec<Row>,
    /// Text that Claude is still writing. Its rows are the last ones.
    live: String,
    live_rows: usize,
    /// Calls without a result yet, as places in `items`.
    waiting: Vec<usize>,
    went: HashMap<usize, Went>,
    /// Which sessions the person's messages have been passed on to, by the calls that did it.
    passed_on: HashMap<usize, Vec<usize>>,
    /// The first item of the run of steps at the end, as long as nothing else has come after it.
    steps: Option<usize>,
    working: bool,
    changes: Vec<Change>,
}

impl Feed {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// The item with this number. The text being written counts as the item after the last one.
    pub fn text(&self, item: usize) -> &str {
        self.items.get(item).map_or(&self.live, |i| &i.text)
    }

    pub fn item(&self, item: usize) -> Option<&Item> {
        self.items.get(item)
    }

    /// Changes since the last call.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.changes)
    }

    /// Add finished items. The text being written is part of them, so it starts over.
    pub fn add(&mut self, items: Vec<Item>) {
        self.change_end(|feed| {
            feed.live.clear();
            for i in items {
                feed.add_one(i);
            }
        });
    }

    pub fn write(&mut self, more: &str) {
        self.change_end(|feed| feed.live += more);
    }

    /// Whether Claude is at work, so that a call without a result can be shown as running.
    pub fn set_working(&mut self, working: bool) {
        if self.working != working {
            self.working = working;
            self.refresh_waiting();
        }
    }

    pub fn is_running(&self, call: usize) -> bool {
        // When Claude has gone on, a call without a result was cut off.
        self.working
            && self.waiting.contains(&call)
            && !self.items[call..].iter().any(|i| i.kind == Kind::Assistant)
    }

    pub fn went(&self, call: usize) -> Went {
        self.went.get(&call).copied().unwrap_or_default()
    }

    /// The calls that passed on this message of the person's.
    pub fn passed_on(&self, item: usize) -> &[usize] {
        self.passed_on.get(&item).map_or(&[], Vec::as_slice)
    }

    /// Tie a call that quoted the person to the message it quoted, which is the newest one that has the quote.
    fn note_passed_on(&mut self, call: usize) {
        let i = &self.items[call];
        let Some(quote) = words::quote_of(&i.title, &i.text) else {
            return;
        };
        let quoted = |i: &Item| i.kind == Kind::User && passed::has(&i.own_words(), &quote);
        if let Some(from) = self.items[..call].iter().rposition(quoted) {
            self.passed_on.entry(from).or_default().push(call);
            self.changes.push(Change::Changed(self.row_of(from)));
        }
    }

    pub fn has_failed(&self, call: usize) -> bool {
        let result = self.went(call).result;
        result.is_some_and(|r| self.items[r].title == "failed")
    }

    /// The calls in a run of steps.
    pub fn steps(&self, first: usize, last: usize) -> impl Iterator<Item = usize> {
        (first..=last).filter(|i| is_step(&self.items[*i]))
    }

    /// When the last of these steps was over, or began if it isn't.
    pub fn end_of(&self, first: usize, last: usize) -> u64 {
        let ends = self
            .steps(first, last)
            .map(|i| self.items[self.output_of(i)].at);
        ends.max().unwrap_or(0)
    }

    /// When what begins in this row was said or done, or 0 for a row that goes on with something.
    pub fn time_of(&self, row: usize) -> u64 {
        let begins = match &self.rows[row].part {
            // The person's words are over it, and have the time.
            Part::Fold(_) if row > 0 && self.rows[row - 1] == self.words_of(row) => false,
            Part::Answer { first, .. } => *first,
            Part::Person | Part::Note | Part::Steps(_) | Part::Fold(_) => true,
            Part::Letter { .. } | Part::Call { .. } | Part::Output { .. } => false,
        };
        let item = self.items.get(self.rows[row].item);
        item.filter(|_| begins).map_or(0, |i| i.at)
    }

    fn words_of(&self, row: usize) -> Row {
        Row {
            item: self.rows[row].item,
            part: Part::Person,
        }
    }

    /// The time of what comes before this row. It is the same whether folds are open or closed.
    pub fn time_before(&self, row: usize) -> u64 {
        let before = (0..row).rev().filter(|r| !self.is_in_steps(*r));
        before
            .map(|r| self.time_of(r))
            .find(|t| *t > 0)
            .unwrap_or(0)
    }

    /// Open or close what is in this row, or show all of a long text.
    pub fn toggle(&mut self, row: usize) {
        match self.rows.get_mut(row).map(|r| &mut r.part) {
            Some(Part::Fold(Fold { open: 0 })) => self.open(row),
            Some(Part::Fold(_)) => self.close(row),
            Some(Part::Steps(s)) => {
                let last = s.last;
                s.open = !s.open;
                match s.open {
                    true => self.open_steps(row, last),
                    false => self.close_steps(row, last),
                }
            }
            Some(Part::Call { all } | Part::Output { all }) => *all = !*all,
            _ => return,
        }
        self.changes.push(Change::Changed(row));
    }

    /// The row begins something that is open, or is inside it. These are drawn in one box.
    pub fn is_boxed(&self, row: usize) -> bool {
        self.rows.get(row).is_some_and(|r| match &r.part {
            Part::Fold(f) => f.open > 0 || self.is_in_steps(row),
            Part::Steps(s) => s.open,
            Part::Letter { .. } | Part::Call { .. } | Part::Output { .. } => true,
            _ => false,
        })
    }

    /// Whether the box that this row is in goes on in the next one.
    pub fn goes_on(&self, row: usize) -> bool {
        self.is_boxed(row)
            && self.is_boxed(row + 1)
            && match &self.rows[row + 1].part {
                Part::Steps(_) => false,
                Part::Fold(_) => self.is_in_steps(row + 1),
                _ => true,
            }
    }

    /// Whether this row is one of the steps in an opened run, or what such a step holds.
    pub fn is_in_steps(&self, row: usize) -> bool {
        let r = &self.rows[row];
        !matches!(r.part, Part::Steps(_)) && self.items.get(r.item).is_some_and(is_step)
    }

    /// Whether there is anything to see in this item's fold.
    pub fn has_inside(&self, item: usize) -> bool {
        match self.items[item].kind {
            Kind::Report | Kind::User => !words::of_letter(self.text(item)).1.is_empty(),
            _ => true,
        }
    }

    /// The whole text behind a row, also what the window leaves out. For a code block or a quote it is only that, unless
    /// the `whole` answer or message that it is part of is asked for.
    pub fn text_to_copy(&self, row: usize, whole: bool) -> String {
        let Some(r) = self.rows.get(row) else {
            return String::new();
        };
        let text = self.text(r.item);
        match &r.part {
            Part::Answer { block, quote, .. } | Part::Letter { block, quote, .. } if !whole => {
                match block {
                    Block::Code { text, .. } => text.clone(),
                    _ => quote.clone().unwrap_or_default(),
                }
            }
            Part::Letter { .. } => match &self.items[r.item] {
                i if i.kind == Kind::Tool => words::hub_letter(&i.title, text).unwrap_or_default(),
                i if i.kind == Kind::Error => text.into(),
                _ => words::of_letter(text).1.into(),
            },
            // A written file as it is, without the marks of a change.
            Part::Steps(_) => String::new(),
            Part::Call { .. } if self.items[r.item].title == "Write" => {
                let lines = text.lines().skip(1);
                let lines: Vec<&str> = lines.map(|l| l.strip_prefix('+').unwrap_or(l)).collect();
                lines.join("\n")
            }
            Part::Output { .. } => self.text(self.output_of(r.item)).into(),
            Part::Person => passed::unwrap(text).map_or(text, |(words, _)| words).into(),
            _ => text.into(),
        }
    }

    /// The item with what a call returned, or the item itself for an error.
    pub fn output_of(&self, item: usize) -> usize {
        self.went(item).result.unwrap_or(item)
    }

    /// Run `f`, and note how the rows from the text being written and on differ afterwards. Rows that stay the same
    /// are left alone, so that nothing jumps when the text is finished.
    fn change_end(&mut self, f: impl FnOnce(&mut Self)) {
        let old = self.rows.split_off(self.rows.len() - self.live_rows);
        let before = self.rows.len();
        self.live_rows = 0;
        let earlier = std::mem::take(&mut self.changes);
        f(self);
        // A result can also change its call further up, and add rows to it if it is open. What `f` did to rows that it
        // added itself is part of the comparison below.
        let mut start = before;
        let above = std::mem::replace(&mut self.changes, earlier);
        for c in above {
            match c {
                Change::Changed(at) if at < start => {}
                Change::Added(at, n) if at <= start => start += n,
                Change::Removed(at, n) if at < start => start -= n,
                _ => continue,
            }
            self.changes.push(c);
        }

        let finished = self.rows.len();
        let item = self.items.len();
        self.rows.extend(answer(item, &self.live));
        self.live_rows = self.rows.len() - finished;

        let new = &self.rows[start..];
        let both = old.len().min(new.len());
        // Text that has been finished looks the same, but only now has a time.
        let is_dated = |r: &Row| {
            matches!(r.part, Part::Answer { first: true, .. })
                && self.items.get(r.item).is_some_and(|i| i.at > 0)
        };
        for i in (0..both).filter(|i| old[*i] != new[*i] || is_dated(&new[*i])) {
            self.changes.push(Change::Changed(start + i));
        }
        if new.len() > both {
            let n = new.len() - both;
            self.changes.push(Change::Added(start + both, n));
        }
        if old.len() > both {
            let n = old.len() - both;
            self.changes.push(Change::Removed(start + both, n));
        }
    }

    fn add_one(&mut self, i: Item) {
        let item = self.items.len();
        let row = |part| Row { item, part };
        match i.kind {
            Kind::Result => {
                self.items.push(i);
                return self.add_result(item);
            }
            Kind::Note if self.note_answer(&i.text) => {}
            Kind::Note => {
                self.steps = None;
                self.rows.push(row(Part::Note));
            }
            // Said to the person in a few words.
            Kind::Report if i.text == CUT_OFF || i.text == LOST => {
                self.steps = None;
                self.rows.push(row(Part::Note));
            }
            // Claude Code looking up its own tools says nothing about the work.
            Kind::Tool if i.title == "ToolSearch" => {}
            Kind::Tool => {
                self.waiting.push(item);
                if is_step(&i) {
                    self.items.push(i);
                    return self.add_step(item);
                }
                self.steps = None;
                self.rows.push(row(Part::Fold(Fold::default())));
            }
            Kind::Assistant => {
                self.steps = None;
                self.rows.extend(answer(item, &i.text));
                self.items.push(i);
                return self.refresh_waiting();
            }
            Kind::User if !i.text.starts_with("[hub] ") => {
                self.steps = None;
                self.rows.push(row(Part::Person));
            }
            Kind::User | Kind::Report => {
                self.steps = None;
                if passed::unwrap(&i.text).is_some() {
                    self.rows.push(row(Part::Person));
                }
                if !words::has_own_part(&i.text) {
                    self.items.push(i);
                    return;
                }
                self.rows.push(row(Part::Fold(Fold::default())));
            }
            Kind::Error => {
                self.steps = None;
                let inside = in_error(item, &i);
                let open = inside.len();
                self.rows.push(row(Part::Fold(Fold { open })));
                self.rows.extend(inside);
            }
        }
        self.items.push(i);
    }

    fn add_step(&mut self, item: usize) {
        let row = |part| Row { item, part };
        let Some(first) = self.steps else {
            self.steps = Some(item);
            let steps = Steps {
                last: item,
                open: false,
            };
            return self.rows.push(row(Part::Steps(steps)));
        };
        let at = self.row_of(first);
        let Part::Steps(s) = &mut self.rows[at].part else {
            return;
        };
        s.last = item;
        self.changes.push(Change::Changed(at));
        if s.open {
            // The box no longer ends in the last row.
            self.changes.push(Change::Changed(self.rows.len() - 1));
            self.rows.push(row(Part::Fold(Fold::default())));
        }
    }

    fn add_result(&mut self, result: usize) {
        let id = &self.items[result].tool_id;
        let is_call = |call: &usize| self.items[*call].tool_id == *id;
        let Some(at) = self.waiting.iter().rposition(is_call) else {
            return;
        };
        let call = self.waiting.remove(at);
        self.went.entry(call).or_default().result = Some(result);
        if !self.has_failed(call) {
            self.note_passed_on(call);
        }
        if let Some(row) = self.fold_of(call)
            && matches!(self.rows[row].part, Part::Fold(Fold { open: 1.. }))
        {
            self.close(row);
            self.open(row);
        }
        self.call_changed(call);
    }

    /// Mark the call that the person was asked about. False if the note isn't about a call that waits.
    fn note_answer(&mut self, note: &str) -> bool {
        let about = |start| note.strip_prefix(start);
        let (answer, tool) = if let Some(tool) = about("You allowed ") {
            (Answered::Allowed, tool)
        } else if let Some(tool) = about("You refused ") {
            (Answered::Refused, tool)
        } else {
            return false;
        };
        let asked = |c: &usize| self.items[*c].title == tool && self.went(*c).answer.is_none();
        let Some(call) = self.waiting.iter().copied().find(asked) else {
            return false;
        };
        self.went.entry(call).or_default().answer = Some(answer);
        self.call_changed(call);
        true
    }

    fn refresh_waiting(&mut self) {
        for i in 0..self.waiting.len() {
            self.call_changed(self.waiting[i]);
        }
    }

    /// Note that what is said about a call differs, on its own line and on the one for the run that it is in.
    fn call_changed(&mut self, call: usize) {
        let own = self.fold_of(call);
        self.changes.extend(own.map(Change::Changed));
        if is_step(&self.items[call]) {
            let after = self.rows.partition_point(|r| r.item <= call);
            let is_steps = |r: &Row| matches!(r.part, Part::Steps(_));
            let steps = self.rows[..after].iter().rposition(is_steps);
            self.changes.extend(steps.map(Change::Changed));
        }
    }

    /// The row with an item's own fold, unless the run of steps that it is in is closed.
    fn fold_of(&self, item: usize) -> Option<usize> {
        let first = self.row_of(item);
        let mut near = (first..self.rows.len()).take(2);
        near.find(|r| {
            let r = &self.rows[*r];
            r.item == item && matches!(r.part, Part::Fold(_))
        })
    }

    fn open_steps(&mut self, row: usize, last: usize) {
        let first = self.rows[row].item;
        let one = |item| Row {
            item,
            part: Part::Fold(Fold::default()),
        };
        let inside: Vec<Row> = self.steps(first, last).map(one).collect();
        self.changes.push(Change::Added(row + 1, inside.len()));
        self.rows.splice(row + 1..row + 1, inside);
    }

    fn close_steps(&mut self, row: usize, last: usize) {
        let end = self.rows.partition_point(|r| r.item <= last);
        self.rows.drain(row + 1..end);
        self.changes.push(Change::Removed(row + 1, end - row - 1));
    }

    /// The first row of an item that has one.
    fn row_of(&self, item: usize) -> usize {
        self.rows.partition_point(|r| r.item < item)
    }

    fn open(&mut self, row: usize) {
        let inside = self.inside(&self.rows[row]);
        let n = inside.len();
        if n == 0 {
            return;
        }
        self.set_open(row, n);
        self.rows.splice(row + 1..row + 1, inside);
        self.changes.push(Change::Added(row + 1, n));
    }

    fn close(&mut self, row: usize) {
        let n = self.set_open(row, 0);
        self.rows.drain(row + 1..row + 1 + n);
        self.changes.push(Change::Removed(row + 1, n));
    }

    /// Gives what it was before.
    fn set_open(&mut self, row: usize, n: usize) -> usize {
        match &mut self.rows[row].part {
            Part::Fold(f) => std::mem::replace(&mut f.open, n),
            _ => 0,
        }
    }

    /// The rows that show when a fold is opened.
    fn inside(&self, row: &Row) -> Vec<Row> {
        let item = row.item;
        let i = &self.items[item];
        let letter = |text: &str| letter(item, text);
        let result = self.went(item).result;
        let failed = self.has_failed(item);
        match i.kind {
            Kind::Report | Kind::User => letter(words::of_letter(&i.text).1),
            Kind::Error => in_error(item, i),
            _ => match words::hub_letter(&i.title, &i.text) {
                // The hub's answer to these is only meant for Claude.
                Some(text) if !failed && !text.is_empty() => letter(&text),
                _ => {
                    // That a file was changed is all the output says, unless it wasn't.
                    let told = failed || !matches!(i.title.as_str(), "Edit" | "Write");
                    let output = result.filter(|_| told).map(|_| Part::Output { all: false });
                    let parts = [Some(Part::Call { all: false }), output];
                    let parts = parts.into_iter().flatten();
                    parts.map(|part| Row { item, part }).collect()
                }
            },
        }
    }
}

/// A text that is folded in, a part to each row.
fn letter(item: usize, text: &str) -> Vec<Row> {
    let parts = numbered(text).map(|(first, block, quote)| Part::Letter {
        block,
        first,
        quote,
    });
    parts.map(|part| Row { item, part }).collect()
}

fn in_error(item: usize, i: &Item) -> Vec<Row> {
    match i.is_explained() {
        true => letter(item, &i.text),
        false => vec![Row {
            item,
            part: Part::Output { all: false },
        }],
    }
}

/// Whether an item is a step on Claude's way that the person seldom wants to see, and not something it says or starts.
pub fn is_step(i: &Item) -> bool {
    i.kind == Kind::Tool && i.title != "ToolSearch" && words::is_step(&i.title)
}

fn answer(item: usize, text: &str) -> impl Iterator<Item = Row> {
    let parts = numbered(text).map(|(first, block, quote)| Part::Answer {
        block,
        first,
        quote,
    });
    parts.map(move |part| Row { item, part })
}

/// The blocks of a text, whether each is the first one, and the quote that begins in it.
fn numbered(text: &str) -> impl Iterator<Item = (bool, Block, Option<String>)> {
    let all = with_quotes(text).into_iter().enumerate();
    all.map(|(n, (b, quote))| (n == 0, b, quote))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hub_core::conversation::NOT_STARTED;

    /// A feed together with a copy that only follows its changes, as the window does.
    #[derive(Default)]
    struct Followed {
        feed: Feed,
        copy: Vec<Row>,
    }

    impl Followed {
        fn with(items: Vec<Item>) -> Self {
            let mut f = Self::default();
            f.then(|f| f.add(items));
            f
        }

        /// Do something, check that the changes describe it, and give them.
        fn then(&mut self, f: impl FnOnce(&mut Feed)) -> Vec<Change> {
            f(&mut self.feed);
            let changes = self.feed.take_changes();
            for c in &changes {
                match *c {
                    Change::Added(at, n) => {
                        let blank = std::iter::repeat_n(None, n);
                        let mut copy: Vec<Option<Row>> = self.copy.drain(..).map(Some).collect();
                        copy.splice(at..at, blank);
                        let rows = self.feed.rows();
                        self.copy = copy
                            .into_iter()
                            .enumerate()
                            .map(|(i, r)| r.unwrap_or_else(|| rows[i].clone()))
                            .collect();
                    }
                    Change::Removed(at, n) => drop(self.copy.drain(at..at + n)),
                    Change::Changed(at) => self.copy[at] = self.feed.rows()[at].clone(),
                }
            }
            assert_eq!(self.copy, self.feed.rows());
            changes
        }

        fn fold(&self, row: usize) -> &Fold {
            match &self.feed.rows()[row].part {
                Part::Fold(f) => f,
                p => panic!("{p:?}"),
            }
        }

        fn parts(&self) -> Vec<&Part> {
            self.feed.rows().iter().map(|r| &r.part).collect()
        }
    }

    #[test]
    fn times() {
        let at = |at, i| Item { at, ..i };
        let mut f = Followed::with(vec![
            at(10, Item::new(Kind::User, "", "Go")),
            at(20, tied(Kind::Tool, "Bash", "a", "1")),
            at(90, tied(Kind::Result, "", "ok", "1")),
            at(95, tied(Kind::Tool, "Bash", "b", "2")),
        ]);
        assert_eq!(f.feed.time_of(1), 20);
        assert_eq!(f.feed.end_of(1, 3), 95);
        f.then(|f| f.write("Done"));
        assert_eq!(f.feed.time_of(2), 0);
        // It looks the same, but the time is new.
        let changes = f.then(|f| f.add(vec![at(99, Item::new(Kind::Assistant, "", "Done"))]));
        assert!(changes.contains(&Change::Changed(2)), "{changes:?}");
        assert_eq!((f.feed.time_of(2), f.feed.time_before(2)), (99, 20));
        // Opened steps don't count, or the day would come and go with them.
        f.then(|f| f.toggle(1));
        assert_eq!((f.feed.time_of(4), f.feed.time_before(4)), (99, 20));
    }

    fn tied(kind: Kind, title: &str, text: &str, id: &str) -> Item {
        Item {
            tool_id: id.into(),
            ..Item::new(kind, title, text)
        }
    }

    #[test]
    fn a_result_goes_into_its_call() {
        let mut f = Followed::with(vec![
            tied(Kind::Tool, "Read", "a.txt", "1"),
            tied(Kind::Tool, "Bash", "ls", "2"),
            Item::new(Kind::Note, "", "You allowed Bash"),
            tied(Kind::Result, "failed", "no", "2"),
        ]);
        assert_eq!(f.feed.went(0), Went::default());
        let went = Went {
            result: Some(3),
            answer: Some(Answered::Allowed),
        };
        assert_eq!((f.feed.went(1), f.feed.has_failed(1)), (went, true));

        // Opened before its result comes.
        f.then(|f| f.toggle(0));
        f.then(|f| f.toggle(1));
        let (call, output) = (Part::Call { all: false }, Part::Output { all: false });
        assert_eq!(f.parts()[2], &call);
        f.then(|f| f.add(vec![tied(Kind::Result, "", "Hello", "1")]));
        assert_eq!(f.parts()[2..4], [&call, &output]);
        f.then(|f| f.toggle(3));
        assert_eq!(f.parts()[3], &Part::Output { all: true });
        f.then(|f| f.toggle(1));
        assert_eq!(f.feed.rows().len(), 3);
    }

    #[test]
    fn a_restart_is_a_note() {
        for text in [CUT_OFF, LOST] {
            let f = Followed::with(vec![Item::new(Kind::Report, "", text)]);
            assert_eq!(f.parts(), [&Part::Note]);
            assert_ne!(crate::words::of_note(text), text);
        }
    }

    #[test]
    fn a_message_tells_where_it_was_passed_on() {
        let you = |text: &str| Item::new(Kind::User, "", text);
        let pass = |quote: &str, id: &str| {
            let input = format!(r#"{{"name":"x","text":"Now","quote":"{quote}"}}"#);
            tied(Kind::Tool, "mcp__hub__message_session", &input, id)
        };
        let mut f = Followed::with(vec![you("Do a. And b."), you("Do a. Not c."), you("Hi")]);
        let changes = f.then(|f| {
            f.add(vec![
                pass("Do a", "1"),
                pass("And b", "2"),
                pass("Hi", "3"),
                tied(Kind::Result, "", "Sent.", "1"),
                tied(Kind::Result, "", "Sent.", "2"),
                tied(Kind::Result, "failed", "No.", "3"),
            ]);
        });
        let went: Vec<_> = (0..3).map(|i| f.feed.passed_on(i).to_vec()).collect();
        assert_eq!(went, [vec![4], vec![3], vec![]]);
        assert!(changes.contains(&Change::Changed(0)) && changes.contains(&Change::Changed(1)));
    }

    #[test]
    fn the_persons_words_stand_apart_from_the_orchestrators() {
        let own = "[hub] Message from the orchestrator o:\n\nNow";
        let part = format!("{}\n\nb", passed::PART);
        let whole =
            |after: &str| Item::new(Kind::Report, "", passed::wrap("a\n\nb", "o", 0, 0, after));
        let mut f = Followed::with(vec![whole(&format!("{part}\n\n{own}")), whole(&part)]);
        let fold = Part::Fold(Fold::default());
        assert_eq!(f.parts(), [&Part::Person, &fold, &Part::Person]);
        assert_eq!(f.feed.text_to_copy(0, false), "a\n\nb");
        assert_eq!(
            words::of_letter(f.feed.text(0)),
            ("Message from the orchestrator o: Now".into(), "Now")
        );
        f.then(|f| f.toggle(1));
        assert_eq!(f.feed.rows().len(), 4);
        assert_eq!(f.feed.text_to_copy(2, true), "Now");
    }

    #[test]
    fn steps_are_one_line_until_opened() {
        let tool = |name, id| tied(Kind::Tool, name, "x", id);
        let done = |id| tied(Kind::Result, "", "ok", id);
        let mut f = Followed::with(vec![tool("Read", "1"), done("1"), tool("Bash", "2")]);
        assert_eq!(f.feed.rows().len(), 1);
        assert_eq!(f.feed.steps(0, 2).collect::<Vec<_>>(), [0, 2]);

        // Another step comes while the run and its last step are open.
        f.then(|f| f.toggle(0));
        f.then(|f| f.toggle(2));
        assert_eq!(f.feed.rows().len(), 4);
        assert!(f.feed.goes_on(2) && !f.feed.goes_on(3));
        let changes = f.then(|f| f.add(vec![done("2"), tool("Grep", "3")]));
        assert!(changes.contains(&Change::Changed(0)));
        assert_eq!(f.feed.rows().len(), 6);
        assert!(f.feed.goes_on(4) && !f.feed.goes_on(5));
        f.then(|f| f.toggle(0));
        assert_eq!(f.feed.rows().len(), 1);

        // What Claude says ends the run.
        f.then(|f| {
            let said = Item::new(Kind::Assistant, "", "On.");
            f.add(vec![said, tool("Read", "4"), done("3")]);
        });
        let steps = |last| Part::Steps(Steps { last, open: false });
        assert_eq!((f.parts()[0], f.parts()[2]), (&steps(4), &steps(6)));
        let result = f.feed.went(4).result;
        assert_eq!(result, Some(7));
    }

    #[test]
    fn running_until_claude_goes_on() {
        let mut f = Followed::with(vec![tied(Kind::Tool, "Bash", "ls", "1")]);
        assert!(!f.feed.is_running(0));
        f.then(|f| f.set_working(true));
        assert!(f.feed.is_running(0));
        f.then(|f| f.add(vec![Item::new(Kind::Assistant, "", "On.")]));
        assert!(!f.feed.is_running(0));
    }

    #[test]
    fn written_text_becomes_the_answer_without_a_change() {
        let mut f = Followed::default();
        f.then(|f| f.write("One.\n\nTw"));
        assert_eq!(f.then(|f| f.write("o.")), [Change::Changed(1)]);
        let done = vec![Item::new(Kind::Assistant, "", "One.\n\nTwo.")];
        assert_eq!(f.then(|f| f.add(done)), []);
        f.then(|f| f.write("Next"));
        assert_eq!(f.feed.rows().len(), 3);
        // Interrupted, so the text never became an item.
        f.then(|f| f.add(vec![Item::new(Kind::Note, "", "Interrupted")]));
        assert_eq!(f.parts()[2], &Part::Note);
    }

    #[test]
    fn a_result_above_text_being_written() {
        let mut f = Followed::with(vec![tied(Kind::Tool, "Bash", "ls", "1")]);
        f.then(|f| f.toggle(0));
        f.then(|f| f.toggle(1));
        f.then(|f| f.write("a\n\nb\n\nc"));
        f.then(|f| f.add(vec![tied(Kind::Result, "", "x", "1")]));
        assert_eq!(f.feed.rows().len(), 4);
    }

    #[test]
    fn copies_the_whole_text() {
        let long = "line\n".repeat(9000);
        let code = "Run:\n\n```powershell\ncd \"$env:X\"\n\npython a.py\n```";
        let mut f = Followed::with(vec![
            Item::new(Kind::Assistant, "", code),
            tied(Kind::Tool, "Bash", "ls", "1"),
            tied(Kind::Result, "", &long, "1"),
            tied(Kind::Tool, "Write", "a.py\n+one\n+\n++two\n", "2"),
            Item::new(Kind::Report, "", "[hub] Message from x:\n\nHi\n\nyou"),
            Item::new(Kind::Error, "Stopped", "exit 1"),
        ]);
        for row in [3, 2, 4, 3] {
            f.then(|f| f.toggle(row));
        }
        let copied = |row, whole| f.feed.text_to_copy(row, whole);
        assert_eq!(copied(0, true), code);
        assert_eq!(copied(1, false), "cd \"$env:X\"\n\npython a.py");
        assert_eq!(
            (copied(4, false), copied(5, false)),
            ("ls".into(), long.clone())
        );
        assert_eq!(copied(7, false), "one\n\n+two");
        assert_eq!(copied(9, true), "Hi\n\nyou");
        assert_eq!(copied(12, false), "exit 1");
    }

    #[test]
    fn an_error_in_the_hubs_own_words_is_text() {
        let text = "Make one:\n\n```\nsbx create\n```";
        let title = format!("two{NOT_STARTED}");
        let mut f = Followed::with(vec![Item::new(Kind::Error, &title, text)]);
        assert_eq!(f.fold(0).open, 2);
        assert!(matches!(
            f.parts()[1..],
            [Part::Letter { .. }, Part::Letter { .. }]
        ));
        assert_eq!(f.feed.text_to_copy(2, false), "sbx create");
        assert_eq!(f.feed.text_to_copy(1, true), text);
        f.then(|f| f.toggle(0));
        assert_eq!(f.feed.rows().len(), 1);
        f.then(|f| f.toggle(0));
        assert_eq!(f.feed.rows().len(), 3);
    }

    #[test]
    fn messages_between_sessions() {
        let hub = r#"{"kind":"DONE","summary":"s","details":"One.\n\n- two"}"#;
        let mut f = Followed::with(vec![
            Item::new(
                Kind::User,
                "",
                "[hub] Automated report from session x: DONE: y",
            ),
            tied(Kind::Tool, "mcp__hub__report", hub, "1"),
            tied(Kind::Result, "", "Delivered.", "1"),
            tied(Kind::Tool, "ToolSearch", "{}", "2"),
            tied(Kind::Result, "", "found", "2"),
        ]);
        assert_eq!(f.feed.rows().len(), 2);
        assert!(!f.feed.has_inside(0));
        f.then(|f| f.toggle(0));
        assert_eq!(f.fold(0).open, 0);
        f.then(|f| f.toggle(1));
        assert_eq!(f.fold(1).open, 2);
        assert!(matches!(
            f.parts()[2..],
            [Part::Letter { .. }, Part::Letter { .. }]
        ));
    }
}
