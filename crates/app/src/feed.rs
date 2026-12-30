//! The rows a conversation is drawn as. A row only says which item it shows and which part of it, so that a long
//! conversation is cheap to keep. `rows.rs` makes what the window draws, for the rows in view.
use crate::markdown::{Block, blocks};
use crate::words;
use hub_core::conversation::{Item, Kind};

#[derive(Debug, PartialEq, Clone)]
pub struct Row {
    pub item: usize,
    pub part: Part,
}

#[derive(Debug, PartialEq, Clone)]
pub enum Part {
    /// What the person wrote.
    Person,
    Note,
    /// One block of an answer.
    Answer {
        block: Block,
        first: bool,
    },
    /// A tool call, a message between sessions or an error, on one line.
    Fold(Fold),
    /// Rows of an opened fold: a block of a message, a call's input, and what it gave.
    Letter {
        block: Block,
        first: bool,
    },
    Call,
    Output,
}

#[derive(Debug, PartialEq, Clone, Default)]
pub struct Fold {
    /// How many rows after this one belong to it. None when it is closed.
    pub open: usize,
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

    /// Open or close the fold in this row.
    pub fn toggle(&mut self, row: usize) {
        let Some(Part::Fold(f)) = self.rows.get(row).map(|r| &r.part) else {
            return;
        };
        match f.open {
            0 => self.open(row),
            _ => self.close(row),
        }
        self.changes.push(Change::Changed(row));
    }

    /// Whether there is anything to see in this item's fold.
    pub fn has_inside(&self, item: usize) -> bool {
        match self.items[item].kind {
            Kind::Report | Kind::User => !words::of_letter(self.text(item)).1.is_empty(),
            _ => true,
        }
    }

    /// The whole text behind a row, also what the window leaves out. For a code block it is only the code, unless the
    /// `whole` answer or message that it is part of is asked for.
    pub fn text_to_copy(&self, row: usize, whole: bool) -> String {
        let Some(r) = self.rows.get(row) else {
            return String::new();
        };
        let text = self.text(r.item);
        match &r.part {
            Part::Answer { block, .. } | Part::Letter { block, .. } if !whole => match block {
                Block::Code { text, .. } => text.clone(),
                _ => String::new(),
            },
            Part::Letter { .. } => match &self.items[r.item] {
                i if i.kind == Kind::Tool => words::hub_letter(&i.title, text).unwrap_or_default(),
                _ => words::of_letter(text).1.into(),
            },
            // A written file as it is, without the marks of a change.
            Part::Call if self.items[r.item].title == "Write" => {
                let lines = text.lines().skip(1);
                let lines: Vec<&str> = lines.map(|l| l.strip_prefix('+').unwrap_or(l)).collect();
                lines.join("\n")
            }
            Part::Output => self.text(self.output_of(r.item)).into(),
            _ => text.into(),
        }
    }

    /// The item with what a call returned, or the item itself for an error.
    pub fn output_of(&self, item: usize) -> usize {
        match &self.rows[self.row_of(item)].part {
            Part::Fold(f) => f.result.unwrap_or(item),
            _ => item,
        }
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
        for i in (0..both).filter(|i| old[*i] != new[*i]) {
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
            Kind::Note => self.rows.push(row(Part::Note)),
            // Claude Code looking up its own tools says nothing about the work.
            Kind::Tool if i.title == "ToolSearch" => {}
            Kind::Tool => {
                self.waiting.push(item);
                self.rows.push(row(Part::Fold(Fold::default())));
            }
            Kind::Assistant => {
                self.rows.extend(answer(item, &i.text));
                self.items.push(i);
                return self.refresh_waiting();
            }
            Kind::User if !i.text.starts_with("[hub] ") => self.rows.push(row(Part::Person)),
            Kind::User | Kind::Report => self.rows.push(row(Part::Fold(Fold::default()))),
            Kind::Error => {
                let open = 1;
                self.rows.push(row(Part::Fold(Fold {
                    open,
                    ..Fold::default()
                })));
                self.rows.push(row(Part::Output));
            }
        }
        self.items.push(i);
    }

    fn add_result(&mut self, result: usize) {
        let id = &self.items[result].tool_id;
        let is_call = |call: &usize| self.items[*call].tool_id == *id;
        let Some(at) = self.waiting.iter().rposition(is_call) else {
            return;
        };
        let call = self.waiting.remove(at);
        let row = self.row_of(call);
        let Part::Fold(f) = &mut self.rows[row].part else {
            return;
        };
        f.result = Some(result);
        if f.open > 0 {
            self.close(row);
            self.open(row);
        }
        self.changes.push(Change::Changed(row));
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
        for i in 0..self.waiting.len() {
            let call = self.waiting[i];
            let row = self.row_of(call);
            if let Part::Fold(f) = &mut self.rows[row].part
                && self.items[call].title == tool
                && f.answer.is_none()
            {
                f.answer = Some(answer);
                self.changes.push(Change::Changed(row));
                return true;
            }
        }
        false
    }

    fn refresh_waiting(&mut self) {
        for i in 0..self.waiting.len() {
            let row = self.row_of(self.waiting[i]);
            self.changes.push(Change::Changed(row));
        }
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
        let letter = |text: &str| -> Vec<Row> {
            let parts = numbered(text).map(|(first, block)| Part::Letter { block, first });
            parts.map(|part| Row { item, part }).collect()
        };
        let Part::Fold(Fold { result, .. }) = row.part else {
            return vec![];
        };
        let failed = result.is_some_and(|r| self.items[r].title == "failed");
        match i.kind {
            Kind::Report | Kind::User => letter(words::of_letter(&i.text).1),
            Kind::Error => vec![Row {
                item,
                part: Part::Output,
            }],
            _ => match words::hub_letter(&i.title, &i.text) {
                // The hub's answer to these is only meant for Claude.
                Some(text) if !failed && !text.is_empty() => letter(&text),
                _ => {
                    // That a file was changed is all the output says, unless it wasn't.
                    let told = failed || !matches!(i.title.as_str(), "Edit" | "Write");
                    let output = result.filter(|_| told).map(|_| Part::Output);
                    let parts = [Some(Part::Call), output];
                    let parts = parts.into_iter().flatten();
                    parts.map(|part| Row { item, part }).collect()
                }
            },
        }
    }
}

fn answer(item: usize, text: &str) -> impl Iterator<Item = Row> {
    let parts = numbered(text).map(|(first, block)| Part::Answer { block, first });
    parts.map(move |part| Row { item, part })
}

/// The blocks of a text, and whether each is the first one.
fn numbered(text: &str) -> impl Iterator<Item = (bool, Block)> {
    let all = blocks(text).into_iter().enumerate();
    all.map(|(n, b)| (n == 0, b))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(f.feed.rows().len(), 2);
        assert_eq!((f.fold(0).result, f.fold(0).answer), (None, None));
        assert_eq!(
            (f.fold(1).result, f.fold(1).answer),
            (Some(3), Some(Answered::Allowed))
        );

        // Opened before its result comes.
        f.then(|f| f.toggle(0));
        assert_eq!(f.parts()[1], &Part::Call);
        f.then(|f| f.add(vec![tied(Kind::Result, "", "Hello", "1")]));
        assert_eq!(f.parts()[1..3], [&Part::Call, &Part::Output]);
        f.then(|f| f.toggle(0));
        assert_eq!(f.feed.rows().len(), 2);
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
        f.then(|f| f.write("a\n\nb\n\nc"));
        f.then(|f| f.add(vec![tied(Kind::Result, "", "x", "1")]));
        assert_eq!(f.feed.rows().len(), 3);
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
        for row in [4, 3, 2] {
            f.then(|f| f.toggle(row));
        }
        let copied = |row, whole| f.feed.text_to_copy(row, whole);
        assert_eq!(copied(0, true), code);
        assert_eq!(copied(1, false), "cd \"$env:X\"\n\npython a.py");
        assert_eq!(
            (copied(3, false), copied(4, false)),
            ("ls".into(), long.clone())
        );
        assert_eq!(copied(6, false), "one\n\n+two");
        assert_eq!(copied(8, true), "Hi\n\nyou");
        assert_eq!(copied(11, false), "exit 1");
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
