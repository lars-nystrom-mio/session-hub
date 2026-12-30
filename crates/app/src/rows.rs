//! A conversation as the window's list wants it. What a row looks like is made when the row comes into view.
use crate::color::colored;
use crate::feed::{Answered, Change, Feed, Fold, Part, Row};
use crate::markdown::Block;
use crate::{Cell, Line, RowKind, RowView, TableRow, Tone, words};
use hub_core::conversation::{Item, Kind};
use slint::{Model, ModelNotify, ModelRc, ModelTracker, StyledText, VecModel};
use std::borrow::Cow;
use std::cell::RefCell;

/// More characters than this of one output, change or pasted text are left out of the middle.
const SHOWN: usize = 8000;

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

    pub fn text_to_copy(&self, row: usize, whole: bool) -> String {
        self.feed.borrow().text_to_copy(row, whole)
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
            Some(r) => Some(view(&feed, r)),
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
        Part::Person => RowView {
            styled: StyledText::from_plain_text(&shortened(text)),
            ..of_kind(RowKind::Person)
        },
        Part::Note => RowView {
            text: text.into(),
            ..of_kind(RowKind::Note)
        },
        Part::Answer { block, first } => RowView {
            first: *first,
            ..block_view(block)
        },
        Part::Letter { block, first } => RowView {
            first: *first,
            tone: Tone::Letter,
            ..block_view(block)
        },
        Part::Fold(f) => fold_view(feed, r.item, f),
        Part::Call => call_view(feed.item(r.item).map_or("", |i| &i.title), text),
        Part::Output => output_view(feed, r.item),
    }
}

fn fold_view(feed: &Feed, item: usize, f: &Fold) -> RowView {
    let Some(i) = feed.item(item) else {
        return of_kind(RowKind::Fold);
    };
    let failed = f.result.and_then(|r| feed.item(r));
    let failed = failed.is_some_and(|r| r.title == "failed");
    let (text, status, tone) = match i.kind {
        // Claude Code counts it as failed, but nothing went wrong.
        Kind::Tool if f.answer == Some(Answered::Refused) => {
            let status = "refused by you".to_string();
            (words::of_call(&i.title, &i.text), status, Tone::Plain)
        }
        Kind::Tool if failed => (
            words::of_call(&i.title, &i.text),
            "failed".into(),
            Tone::Bad,
        ),
        Kind::Tool => {
            let running = feed.is_running(item).then(|| "running".to_string());
            let answered = f.answer.map(|_| "allowed by you".to_string());
            let parts = [size_of_change(&i.title, &i.text), answered, running];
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

fn call_view(tool: &str, text: &str) -> RowView {
    if matches!(tool, "Edit" | "Write") {
        let (path, change) = text.split_once('\n').unwrap_or((text, ""));
        return RowView {
            marker: path.into(),
            tone: Tone::Inside,
            ..change_view(change)
        };
    }
    let lang = match tool {
        "Read" => "",
        "Bash" => "bash",
        "PowerShell" => "powershell",
        _ => "json",
    };
    RowView {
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
fn output_view(feed: &Feed, item: usize) -> RowView {
    let result = feed.output_of(item);
    let text = feed.text(result);
    let bad = feed
        .item(result)
        .is_some_and(|i| i.title == "failed" || i.kind == Kind::Error);
    RowView {
        marker: if result == item { "Details" } else { "Output" }.into(),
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

fn styled(md: &str) -> StyledText {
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
