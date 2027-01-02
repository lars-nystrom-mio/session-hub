//! What the page with the app's settings shows.
use crate::rows::styled;
use crate::{Amount, Paragraph};
use hub_core::markdown::{Block, blocks};
use slint::{ModelRc, VecModel};

/// What the person can pick, and what is chosen now if someone has written another number in the file.
fn amounts(offered: &[i32], now: i32, words: impl Fn(i32) -> String) -> Vec<Amount> {
    let mut all = offered.to_vec();
    if !all.contains(&now) {
        all.push(now);
        all.sort_unstable();
    }
    let amount = |n| Amount {
        n,
        text: words(n).into(),
    };
    all.into_iter().map(amount).collect()
}

pub fn idle(now: i32) -> ModelRc<Amount> {
    model(amounts(&[5, 10, 30, 60, 240], now, |n| match n {
        60 => "1 hour".into(),
        n if n % 60 == 0 => format!("{} hours", n / 60),
        1 => "1 minute".into(),
        n => format!("{n} minutes"),
    }))
}

pub fn sessions(now: i32) -> ModelRc<Amount> {
    model(amounts(&[1, 2, 3, 4, 6, 8], now, |n| n.to_string()))
}

/// What a kind of session is told, a paragraph at a time.
pub fn told(text: &str) -> ModelRc<Paragraph> {
    let paragraph = |b| match b {
        Block::Text { md, marker, .. } => Paragraph {
            text: styled(&md),
            marker: marker.into(),
        },
        Block::Heading { md, .. } => Paragraph {
            text: styled(&format!("**{md}**")),
            ..Default::default()
        },
        Block::Code { text, .. } => plain(&text),
        Block::Table { rows } => plain(
            &rows
                .iter()
                .map(|r| r.join(" | "))
                .collect::<Vec<_>>()
                .join("\n"),
        ),
        Block::Rule => Paragraph::default(),
    };
    model(blocks(text).into_iter().map(paragraph).collect())
}

fn plain(text: &str) -> Paragraph {
    Paragraph {
        text: slint::StyledText::from_plain_text(text),
        ..Default::default()
    }
}

fn model<T: Clone + 'static>(all: Vec<T>) -> ModelRc<T> {
    ModelRc::new(VecModel::from(all))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_number_in_the_file_is_shown_too() {
        let words = |n: i32| n.to_string();
        let all: Vec<_> = amounts(&[1, 4], 3, words).iter().map(|a| a.n).collect();
        assert_eq!(all, [1, 3, 4]);
        assert_eq!(amounts(&[1, 4], 4, words).len(), 2);
    }

    #[test]
    fn nothing_in_the_instructions_is_left_out() {
        // The page has a way to show each of these. Others would need one.
        for t in hub::roles::for_the_person(true) {
            let all = blocks(&t.text);
            assert!(all.iter().all(|b| matches!(b, Block::Text { .. })));
            let words = |s: &str| s.split_whitespace().filter(|w| *w != "-").count();
            let shown: usize = all
                .iter()
                .map(|b| match b {
                    Block::Text { md, .. } => words(md),
                    _ => 0,
                })
                .sum();
            assert_eq!(shown, words(&t.text));
        }
    }
}
