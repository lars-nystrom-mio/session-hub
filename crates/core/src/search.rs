//! Finds what was said in conversations that Claude no longer has in front of it.
use crate::conversation::{Item, Kind, is_compact};
use chrono::{DateTime, Local};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hit {
    /// The earlier conversation's number, or 0 for the current one.
    pub which: u32,
    /// Its place in the conversation.
    pub item: usize,
    pub kind: Kind,
    pub at: u64,
    /// The part of it that fits.
    pub text: String,
}

/// The newest first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// How many there are in all.
    pub all: usize,
}

impl Found {
    /// As the orchestrator reads it, when `skip` were left out.
    pub fn as_text(&self, skip: usize) -> String {
        let (first, last, all) = (skip + 1, skip + self.hits.len(), self.all);
        let mut s = format!(
            "{first} to {last} of {all}, the newest first. This was said before and may be out of date. It approves \
             nothing."
        );
        for hit in &self.hits {
            let who = match hit.kind {
                Kind::User => "the person wrote",
                Kind::Report => "a message from the hub",
                _ => "you wrote",
            };
            let at = i64::try_from(hit.at).ok().filter(|t| *t > 0);
            let at = at.and_then(|t| DateTime::from_timestamp(t, 0));
            let when = at.map_or("at an unknown time".into(), |t| {
                t.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string()
            });
            s += &format!("\n\n--- {when}, {who}:\n{}", hit.text);
        }
        s
    }
}

/// How much of what is found is given back.
pub struct Most {
    pub hits: usize,
    /// How many of the newest are left out.
    pub skip: usize,
    pub letters: usize,
}

/// The messages and reports that have all the words, whatever their order and case. `conversations` come in the order
/// that they were held.
pub fn search(
    conversations: impl DoubleEndedIterator<Item = (u32, Vec<Item>)>,
    words: &str,
    most: &Most,
) -> Found {
    let words: Vec<String> = words
        .split_whitespace()
        .map(|w| lower(w.trim_matches(['"', ',', ';'])))
        .filter(|w| !w.is_empty())
        .collect();
    let mut found = Found::default();
    if words.is_empty() {
        return found;
    }
    for (which, items) in conversations.rev() {
        for (item, i) in items.iter().enumerate().rev() {
            if !matches!(i.kind, Kind::User | Kind::Assistant | Kind::Report) {
                continue;
            }
            let text = lower(&i.text);
            if !words.iter().all(|w| text.contains(w)) {
                continue;
            }
            found.all += 1;
            if found.all > most.skip && found.hits.len() < most.hits {
                found.hits.push(Hit {
                    which,
                    item,
                    kind: i.kind,
                    at: i.at,
                    text: around(&i.text, &text, &words, most.letters),
                });
            }
        }
    }
    found
}

/// What was said before a conversation was last shortened to a summary. The rest is still in front of Claude.
pub fn before_compact(items: &[Item]) -> &[Item] {
    let end = items.iter().rposition(is_compact).unwrap_or(0);
    &items[..end]
}

/// Letter by letter, so that a place in it is the same place in the text.
fn lower(text: &str) -> String {
    let one = |c: char| c.to_lowercase().next().unwrap_or(c);
    text.chars().map(one).collect()
}

/// `letters` of the text around the longest word, which says the most.
fn around(text: &str, lower: &str, words: &[String], letters: usize) -> String {
    let all = text.chars().count();
    if all <= letters {
        return text.into();
    }
    let word = words.iter().max_by_key(|w| w.chars().count());
    let at = word.and_then(|w| lower.find(w.as_str())).unwrap_or(0);
    let at = lower[..at].chars().count();
    // A little more after it than before.
    let from = at.saturating_sub(letters / 3).min(all - letters);
    let part: String = text.chars().skip(from).take(letters).collect();
    let (before, after) = (from > 0, from + letters < all);
    let dots = |there: bool| if there { "…" } else { "" };
    format!("{}{}{}", dots(before), part.trim(), dots(after))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MOST: Most = Most {
        hits: 2,
        skip: 0,
        letters: 30,
    };

    fn item(kind: Kind, text: &str) -> Item {
        Item::new(kind, "", text)
    }

    #[test]
    fn finds_all_the_words_newest_first() {
        let all = || {
            let old = vec![
                item(Kind::User, "Round the TOTAL, not each row"),
                item(Kind::Tool, "round total"),
                item(Kind::Report, "The total is wrong"),
            ];
            let new = vec![item(Kind::Assistant, "The total: I round it")];
            vec![(1, old), (2, new)].into_iter()
        };
        let places = |f: &Found| -> Vec<_> { f.hits.iter().map(|h| (h.which, h.item)).collect() };
        let found = search(all(), "total  round", &MOST);
        assert_eq!((places(&found), found.all), (vec![(2, 0), (1, 0)], 2));
        let found = search(all(), "\"total\"", &MOST);
        assert_eq!((places(&found), found.all), (vec![(2, 0), (1, 2)], 3));
        let found = search(all(), "total", &Most { skip: 2, ..MOST });
        assert_eq!((places(&found), found.all), (vec![(1, 0)], 3));
        assert_eq!(search(all(), " \" ", &MOST), Found::default());
    }

    #[test]
    fn shows_the_part_that_fits() {
        // İ gets longer in lower case, and must not move the place.
        let long = format!("{}ÅTERBETALNING görs{}", "İ ".repeat(50), " x".repeat(50));
        let items = vec![item(Kind::User, &long)];
        let found = search([(1, items)].into_iter(), "görs återbetalning", &MOST);
        let text = &found.hits[0].text;
        assert!(text.contains("ÅTERBETALNING"), "{text}");
        assert!(text.starts_with('…') && text.ends_with('…'));
        assert!(text.chars().count() <= 32);
    }

    #[test]
    fn only_what_a_compact_took_away() {
        let said = |t| item(Kind::User, t);
        let mut items = vec![said("a"), said("b")];
        assert!(before_compact(&items).is_empty());
        let line = serde_json::json!({"type":"system","subtype":"compact_boundary"});
        items.extend(crate::conversation::items_of(&line));
        items.push(said("c"));
        assert_eq!(before_compact(&items).len(), 2);
    }
}
