//! A conversation as the window's list wants it. What a row looks like is made when the row comes into view.
use crate::color::colored;
use crate::feed::{Answered, Change, Feed, Fold, Part, Row, Steps};
use crate::{Cell, Line, Piece, RowKind, RowView, TableRow, Tone, Went, clock, pictures, words};
use hub_core::conversation::{Item, Kind};
use hub_core::markdown::{self, Block, typed};
use hub_core::passed;
use slint::{Model, ModelNotify, ModelRc, ModelTracker, StyledText, VecModel};
use std::borrow::Cow;
use std::cell::RefCell;

/// More characters than this of one output, change or pasted text are left out of the middle.
const SHOWN: usize = 8000;
/// What is shown of a step before the person asks for all of it.
const LINES: usize = 10;

#[derive(Default)]
pub struct Conversation {
    feed: RefCell<Feed>,
    notify: ModelNotify,
}

impl Conversation {
    /// Start over with these items, and the text that Claude is writing after them.
    pub fn replace(&self, items: Vec<Item>, live: &str) {
        let mut feed = Feed::default();
        feed.add(items);
        feed.write(live);
        feed.take_changes();
        self.feed.replace(feed);
        self.notify.reset();
    }

    /// Finished items. They hold the text that was being written, if any.
    pub fn add(&self, items: Vec<Item>) {
        self.change(|f| f.add(items));
    }

    /// More of the text that Claude is writing.
    pub fn write(&self, more: &str) {
        self.change(|f| f.write(more));
    }

    pub fn set_working(&self, working: bool) {
        self.change(|f| f.set_working(working));
    }

    /// Open or close the fold in this row.
    pub fn toggle(&self, row: usize) {
        self.change(|f| f.toggle(row));
    }

    /// The row that shows an item, or the fold that it is in.
    pub fn row_of(&self, item: usize) -> usize {
        let feed = self.feed.borrow();
        let rows = feed.rows();
        let own = rows.iter().position(|r| r.item == item);
        own.unwrap_or_else(|| rows.iter().rposition(|r| r.item < item).unwrap_or(0))
    }

    /// The name of one of the pictures in this row.
    pub fn picture(&self, row: usize, n: usize) -> Option<String> {
        let feed = self.feed.borrow();
        let item = feed.item(feed.rows().get(row)?.item)?;
        item.pictures.get(n).cloned()
    }

    pub fn text_to_copy(&self, row: usize, whole: bool) -> String {
        self.feed.borrow().text_to_copy(row, whole)
    }

    /// All of the code in this piece of the person's message.
    pub fn piece_to_copy(&self, row: usize, piece: usize) -> String {
        match typed(&self.text_to_copy(row, true)).into_iter().nth(piece) {
            Some(Block::Code { text, .. }) => text,
            _ => String::new(),
        }
    }

    fn change(&self, f: impl FnOnce(&mut Feed)) {
        let changes = {
            let mut feed = self.feed.borrow_mut();
            f(&mut feed);
            feed.take_changes()
        };
        // The list asks for rows while it is told, so the feed must not be borrowed here.
        for c in changes {
            match c {
                Change::Changed(at) => self.notify.row_changed(at),
                Change::Added(at, n) => self.notify.row_added(at, n),
                Change::Removed(at, n) => self.notify.row_removed(at, n),
            }
        }
    }
}

impl Model for Conversation {
    type Data = RowView;

    /// One more than the feed has. The list scrolls to that last, empty row to show the end.
    fn row_count(&self) -> usize {
        self.feed.borrow().rows().len() + 1
    }

    fn row_data(&self, row: usize) -> Option<RowView> {
        let feed = self.feed.borrow();
        match feed.rows().get(row) {
            Some(r) => {
                let (inside, at) = (feed.is_in_steps(row), feed.time_of(row));
                let day = match at {
                    0 => String::new(),
                    _ if inside => String::new(),
                    _ => clock::new_day(feed.time_before(row), at, clock::now()),
                };
                Some(RowView {
                    inside,
                    boxed: feed.is_boxed(row),
                    goes_on: feed.goes_on(row),
                    time: clock::time(at).into(),
                    exactly: clock::exact(at).into(),
                    day: day.into(),
                    ..view(&feed, r)
                })
            }
            None => (row == feed.rows().len()).then(|| of_kind(RowKind::End)),
        }
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn of_kind(kind: RowKind) -> RowView {
    RowView {
        kind,
        ..Default::default()
    }
}

fn view(feed: &Feed, r: &Row) -> RowView {
    let text = feed.text(r.item);
    match &r.part {
        Part::Person => person_view(feed, r.item, text),
        Part::Note => RowView {
            text: words::of_note(text).into(),
            ..of_kind(RowKind::Note)
        },
        Part::Answer {
            block,
            first,
            quote,
        } => RowView {
            first: *first,
            can_take: quote.is_some(),
            ..block_view(block)
        },
        Part::Letter {
            block,
            first,
            quote,
        } => RowView {
            first: *first,
            can_take: quote.is_some(),
            tone: match feed.item(r.item).is_some_and(Item::is_explained) {
                true => Tone::Bad,
                false => Tone::Letter,
            },
            ..block_view(block)
        },
        Part::Steps(s) => steps_view(feed, r.item, s),
        Part::Fold(f) => fold_view(feed, r.item, f),
        Part::Call { all } => call_view(feed.item(r.item).map_or("", |i| &i.title), text, *all),
        Part::Output { all } => output_view(feed, r.item, *all),
    }
}

fn person_view(feed: &Feed, item: usize, text: &str) -> RowView {
    let passed = passed::unwrap(text);
    let calls = feed.passed_on(item).iter().filter_map(|c| feed.item(*c));
    let went = calls.map(|c| words::of_passing(&c.title, &c.text));
    let words = passed.map_or(text, |(words, _)| words);
    let pieces = pieces(words);
    let own = feed.item(item).map_or(&[][..], |i| &i.pictures);
    RowView {
        // One piece can be selected as a whole.
        first: pieces.len() > 1,
        pieces: model(pieces.into_iter()),
        pictures: model(own.iter().map(|p| pictures::load_small(p))),
        marker: passed
            .map_or(String::new(), |(_, after)| words::of_passed(after))
            .into(),
        went: model(went.map(|(text, to)| Went {
            text: text.into(),
            to: to.into(),
        })),
        ..of_kind(RowKind::Person)
    }
}

/// The person's words as the blocks in their bubble. Too much text for one row is shown as it is, without its middle.
fn pieces(words: &str) -> Vec<Piece> {
    cut_to_fit(words, typed(words))
}

/// The same for a question, which `blocks` are made from. All of it is shown, since the person is about to answer it.
pub fn pieces_of(words: &str, blocks: Vec<Block>) -> ModelRc<Piece> {
    if words.len() > SHOWN {
        return model(std::iter::once(as_it_is(words)));
    }
    model(cut_to_fit(words, blocks).into_iter())
}

/// A sentence or two about something, which nothing goes missing in.
pub fn remark(text: &str) -> StyledText {
    match markdown::remark(text) {
        Some(md) => styled(&md),
        None => StyledText::from_plain_text(text),
    }
}

fn as_it_is(words: &str) -> Piece {
    Piece {
        styled: StyledText::from_plain_text(words),
        kind: RowKind::Text,
        ..Default::default()
    }
}

fn cut_to_fit(words: &str, blocks: Vec<Block>) -> Vec<Piece> {
    if words.is_empty() {
        return vec![];
    }
    let code = blocks.iter().map(|b| match b {
        Block::Code { text, .. } => text.len(),
        _ => 0,
    });
    // The middle of code can be left out without harm to the rest.
    let (code, shown) = code.fold((0, 0), |(c, s), n| (c + n, s + n.min(SHOWN)));
    if blocks.is_empty() || words.len() - code > SHOWN || shown > 3 * SHOWN {
        return vec![as_it_is(&shortened(words))];
    }
    let piece = |b: Block| {
        let b = match b {
            Block::Code { lang, text, indent } => Block::Code {
                lang,
                text: shortened(&text).into(),
                indent,
            },
            b => b,
        };
        let r = block_view(&b);
        Piece {
            kind: r.kind,
            styled: r.styled,
            text: r.text,
            marker: r.marker,
            indent: r.indent,
            level: r.level,
            quote: r.quote,
            colored: r.colored,
            cells: r.cells,
            lines: r.lines,
        }
    };
    blocks.into_iter().map(piece).collect()
}

/// What the steps did, and to the right what is going on now.
fn steps_view(feed: &Feed, first: usize, s: &Steps) -> RowView {
    let said = |at: usize| feed.item(at).map_or(("", ""), |i| (&i.title, &i.text));
    let (mut now, mut done, mut refused) = (None, vec![], 0);
    for at in feed.steps(first, s.last) {
        match feed.is_running(at) {
            true => now = Some(at),
            false => done.push(at),
        }
        refused += usize::from(feed.went(at).answer == Some(Answered::Refused));
    }
    let now = now
        .map(said)
        .map(|(name, text)| words::of_running(name, text));
    let running = now.is_some();
    let (text, marker) = match (done.is_empty(), now) {
        (true, now) => (now.unwrap_or_default(), String::new()),
        (false, Some(now)) => (words::of_steps(done.into_iter().map(said)), now),
        (false, None) => {
            let refused = match refused {
                0 => None,
                1 => Some("one refused by you".into()),
                n => Some(format!("{n} refused by you")),
            };
            let from = feed.item(first).map_or(0, |i| i.at);
            let took = clock::took(from, feed.end_of(first, s.last));
            let marker: Vec<String> = [refused, took].into_iter().flatten().collect();
            let marker = marker.join(" · ");
            (words::of_steps(done.into_iter().map(said)), marker)
        }
    };
    RowView {
        text: text.into(),
        marker: marker.into(),
        running,
        open: s.open,
        closed: !s.open,
        ..of_kind(RowKind::Fold)
    }
}

fn fold_view(feed: &Feed, item: usize, f: &Fold) -> RowView {
    let Some(i) = feed.item(item) else {
        return of_kind(RowKind::Fold);
    };
    let (answer, failed) = (feed.went(item).answer, feed.has_failed(item));
    // One that waited for the person took no time of its own.
    let took = match answer {
        None => clock::took(i.at, feed.end_of(item, item)),
        Some(_) => None,
    };
    let (text, status, tone) = match i.kind {
        // Claude Code counts it as failed, but nothing went wrong.
        Kind::Tool if answer == Some(Answered::Refused) => {
            let status = "refused by you".to_string();
            (words::of_call(&i.title, &i.text), status, Tone::Plain)
        }
        Kind::Tool if failed => {
            let parts = [Some("failed".to_string()), took];
            let parts: Vec<String> = parts.into_iter().flatten().collect();
            let status = parts.join(" · ");
            (words::of_call(&i.title, &i.text), status, Tone::Bad)
        }
        Kind::Tool => {
            let running = feed.is_running(item).then(|| "running".to_string());
            let answered = answer.map(|_| "allowed by you".to_string());
            let parts = [size_of_change(&i.title, &i.text), answered, took, running];
            let parts: Vec<String> = parts.into_iter().flatten().collect();
            let status = parts.join(" · ");
            (words::of_call(&i.title, &i.text), status, Tone::Plain)
        }
        Kind::Error => (i.title.clone(), String::new(), Tone::Bad),
        _ => (words::of_letter(&i.text).0, String::new(), Tone::Letter),
    };
    RowView {
        text: text.into(),
        marker: status.into(),
        tone,
        open: f.open > 0,
        closed: f.open == 0 && feed.has_inside(item),
        ..of_kind(RowKind::Fold)
    }
}

/// How many lines a change adds and takes away.
fn size_of_change(tool: &str, text: &str) -> Option<String> {
    if !matches!(tool, "Edit" | "Write") {
        return None;
    }
    let starting = |c: char| text.lines().skip(1).filter(|l| l.starts_with(c)).count();
    Some(match (starting('+'), starting('-')) {
        (more, 0) => format!("+{more}"),
        (more, less) => format!("+{more} −{less}"),
    })
}

fn call_view(tool: &str, text: &str, all: bool) -> RowView {
    if matches!(tool, "Edit" | "Write") {
        let (path, change) = text.split_once('\n').unwrap_or((text, ""));
        let (change, more) = part(change, all, false);
        return RowView {
            marker: path.into(),
            tone: Tone::Inside,
            more: more.into(),
            ..change_view(change)
        };
    }
    let lang = match tool {
        "Read" => "",
        "Bash" => "bash",
        "PowerShell" => "powershell",
        _ => "json",
    };
    let (text, more) = part(text, all, false);
    RowView {
        more: more.into(),
        marker: if tool == "Read" { "File" } else { "Call" }.into(),
        tone: Tone::Inside,
        ..code_view(&shortened(text), lang)
    }
}

fn code_view(text: &str, lang: &str) -> RowView {
    let row = of_kind(RowKind::Code);
    match colored(text, lang) {
        Some(styled) => RowView {
            styled,
            colored: true,
            ..row
        },
        None => RowView {
            text: text.into(),
            ..row
        },
    }
}

/// What a call returned, or what an error says.
fn output_view(feed: &Feed, item: usize, all: bool) -> RowView {
    let result = feed.output_of(item);
    let text = feed.text(result);
    let bad = feed
        .item(result)
        .is_some_and(|i| i.title == "failed" || i.kind == Kind::Error);
    // How it went wrong is usually said last.
    let (text, more) = part(text, all, bad);
    RowView {
        marker: if result == item { "Details" } else { "Output" }.into(),
        more: more.into(),
        text: match text {
            "" => "(nothing)".into(),
            _ => shortened(text).as_ref().into(),
        },
        tone: if bad { Tone::Bad } else { Tone::Inside },
        ..of_kind(RowKind::Code)
    }
}

fn change_view(text: &str) -> RowView {
    let shown = shortened(text);
    let line = |l: &str| Line {
        sign: match l.chars().next() {
            Some('+') => 1,
            Some('-') => -1,
            _ => 0,
        },
        text: l.into(),
    };
    RowView {
        lines: model(shown.lines().map(line)),
        ..of_kind(RowKind::Change)
    }
}

fn block_view(b: &Block) -> RowView {
    match b {
        Block::Text {
            md,
            indent,
            marker,
            quote,
        } => RowView {
            styled: styled(md),
            indent: *indent,
            marker: marker.into(),
            quote: *quote,
            ..of_kind(RowKind::Text)
        },
        Block::Heading { md, level } => RowView {
            styled: bold(md),
            level: *level,
            ..of_kind(RowKind::Heading)
        },
        Block::Code { lang, text, indent } if lang == "diff" => RowView {
            marker: lang.into(),
            indent: *indent,
            ..change_view(text)
        },
        Block::Code { lang, text, indent } => RowView {
            marker: lang.into(),
            indent: *indent,
            ..code_view(text, lang)
        },
        Block::Table { rows } => RowView {
            cells: table(rows),
            ..of_kind(RowKind::Table)
        },
        Block::Rule => of_kind(RowKind::Rule),
    }
}

fn table(rows: &[Vec<String>]) -> ModelRc<TableRow> {
    // A column gets room by its longest cell, within reason: a word must fit, and one long text can't take it all.
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widest = |c: usize| {
        let cells = rows.iter().filter_map(|r| r.get(c));
        let longest = cells.map(|t| t.chars().count()).max();
        // The last figure is for the space around the text.
        (longest.unwrap_or(0).clamp(4, 36) + 5) as f32
    };
    let widths: Vec<f32> = (0..columns).map(widest).collect();
    let all: f32 = widths.iter().sum();
    model(rows.iter().enumerate().map(|(n, r)| TableRow {
        header: n == 0,
        cells: model(r.iter().zip(&widths).map(|(text, w)| Cell {
            text: if n == 0 { bold(text) } else { styled(text) },
            share: w / all,
        })),
    }))
}

pub fn styled(md: &str) -> StyledText {
    StyledText::from_markdown(md).unwrap_or_else(|_| StyledText::from_plain_text(md))
}

fn bold(md: &str) -> StyledText {
    match md.is_empty() {
        true => StyledText::default(),
        false => styled(&format!("**{}**", md.replace("**", ""))),
    }
}

fn model<T: Clone + 'static>(all: impl Iterator<Item = T>) -> ModelRc<T> {
    ModelRc::new(all.collect::<VecModel<T>>())
}

/// The first lines of a text or its last ones, and what to press for the rest of it.
fn part(text: &str, all: bool, last: bool) -> (&str, String) {
    /// For few but very long lines.
    const MOST: usize = 2000;
    let text = text.trim_end();
    let lines = text.lines().count();
    if lines <= LINES && text.len() <= MOST {
        return (text, String::new());
    }
    if all {
        return (text, "Show less".into());
    }
    let shown = if last {
        let line = text.rmatch_indices('\n').nth(LINES - 1);
        let from = line.map_or(0, |(at, _)| at + 1);
        &text[text.ceil_char_boundary(from.max(text.len().saturating_sub(MOST)))..]
    } else {
        let line = text.match_indices('\n').nth(LINES - 1);
        let to = line.map_or(text.len(), |(at, _)| at);
        &text[..text.floor_char_boundary(to.min(MOST))]
    };
    let more = match lines > LINES {
        true => format!("Show all {lines} lines"),
        false => "Show all of it".into(),
    };
    (shown, more)
}

/// Long text without its middle: the start says what it is, and the end how it went.
fn shortened(text: &str) -> Cow<'_, str> {
    if text.len() <= SHOWN {
        return text.into();
    }
    let head = &text[..text.floor_char_boundary(SHOWN / 2)];
    let tail = &text[text.ceil_char_boundary(text.len() - SHOWN / 2)..];
    // Whole lines, unless they are very long.
    let head = head.rfind('\n').map_or(head, |i| &head[..i]);
    let tail = tail.find('\n').map_or(tail, |i| &tail[i + 1..]);
    let left_out = &text[head.len()..text.len() - tail.len()];
    let how_much = match left_out.trim_matches('\n').lines().count() {
        0 | 1 => format!("{} characters", left_out.chars().count()),
        n => format!("{n} lines"),
    };
    format!("{head}\n… {how_much} not shown …\n{tail}").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_loses_its_middle() {
        assert_eq!(shortened("å\nb"), "å\nb");
        let lines: Vec<String> = (0..5000).map(|n| format!("line {n}")).collect();
        let short = shortened(&lines.join("\n")).into_owned();
        assert!(short.starts_with("line 0\nline 1\n") && short.ends_with("\nline 4999"));
        let kept = short.lines().count() - 1;
        assert!(short.contains(&format!("\n… {} lines not shown …\n", 5000 - kept)));
        let one = shortened(&"å".repeat(9000)).into_owned();
        assert!(one.contains("… 5000 characters not shown …"), "{one}");
    }

    #[test]
    fn the_persons_code_loses_its_middle_and_not_its_end() {
        let log = "line\n".repeat(5000);
        let c = Conversation::default();
        let text = format!("See:\n```\n{log}```\n**Why?**");
        c.replace(vec![Item::new(Kind::User, "", &text)], "");
        let shown: Vec<Piece> = c.row_data(0).unwrap().pieces.iter().collect();
        let kinds: Vec<_> = shown.iter().map(|p| p.kind).collect();
        assert_eq!(kinds, [RowKind::Text, RowKind::Code, RowKind::Text]);
        assert!(shown[1].text.contains(" not shown …"));
        assert_eq!(c.piece_to_copy(0, 1), log.trim_end());
        assert_eq!(c.text_to_copy(0, true), text);
        assert_eq!(pieces(&log).len(), 1);
        assert_eq!(pieces("-").len(), 1);
    }

    #[test]
    fn a_step_shows_a_few_lines_first() {
        let lines: Vec<String> = (1..=30).map(|n| format!("å{n}")).collect();
        let text = lines.join("\n") + "\n";
        let (first, more) = part(&text, false, false);
        assert!(first.starts_with("å1\n") && first.ends_with("\nå10"));
        assert_eq!(more, "Show all 30 lines");
        assert!(part(&text, false, true).0.starts_with("å21\n"));
        assert_eq!(
            part(&text, true, false),
            (text.trim_end(), "Show less".into())
        );
        assert_eq!(part("a\nb\n", false, false), ("a\nb", String::new()));
        let long = "å".repeat(5000);
        assert_eq!(part(&long, false, false).0.len(), 2000);
        assert_eq!(part(&long, false, true).1, "Show all of it");
    }

    #[test]
    fn change_in_figures() {
        let change = size_of_change("Edit", "a\n-x\n+y\n+z\n");
        assert_eq!(change.unwrap(), "+2 −1");
        assert_eq!(size_of_change("Bash", "+a"), None);
    }

    #[test]
    fn every_row_can_be_drawn() {
        for s in crate::samples::samples() {
            let c = Conversation::default();
            c.replace(s.items.into_iter().take(300).collect(), "Being *writ");
            for row in (0..c.row_count()).rev() {
                c.toggle(row);
            }
            assert!((0..c.row_count()).all(|r| c.row_data(r).is_some()));
            assert!(c.row_data(c.row_count()).is_none());
        }
    }
}
