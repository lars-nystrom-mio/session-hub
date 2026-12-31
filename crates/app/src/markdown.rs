//! Markdown cut into blocks. Slint draws the text inside a block; headings, code, tables and lists are ours.
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;

#[derive(Debug, PartialEq, Clone)]
pub enum Block {
    Text {
        md: String,
        indent: i32,
        marker: String,
        quote: bool,
    },
    Heading {
        md: String,
        level: i32,
    },
    Code {
        lang: String,
        text: String,
        indent: i32,
    },
    Table {
        rows: Vec<Vec<String>>,
    },
    Rule,
}

pub fn blocks(src: &str) -> Vec<Block> {
    with_quotes(src).into_iter().map(|(b, _)| b).collect()
}

/// The blocks, and with the first text in a quote also all that is quoted, without the marks.
pub fn with_quotes(src: &str) -> Vec<(Block, Option<String>)> {
    let mut out = vec![];
    let mut quoted: Option<String> = None;
    let mut lists: Vec<Option<u64>> = vec![];
    let mut marker = String::new();
    let (mut quote, mut heading) = (0, 0);
    let mut code: Option<(String, String)> = None;
    let mut table: Option<Vec<Vec<String>>> = None;
    let mut span: Option<Range<usize>> = None;

    fn inline(src: &str, span: &mut Option<Range<usize>>) -> String {
        let Some(r) = span.take() else {
            return String::new();
        };
        // Continuation lines still carry the block's own indentation or quote marks.
        src[r]
            .lines()
            .enumerate()
            .map(|(i, l)| {
                if i == 0 {
                    l
                } else {
                    l.trim_start_matches([' ', '\t', '>'])
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim_end()
            .to_string()
    }

    let parser = Parser::new_ext(src, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH);
    for (e, r) in parser.into_offset_iter() {
        // A tight list item has no paragraph of its own, so its text ends where the next block starts.
        let block_edge = matches!(
            e,
            Event::Start(
                Tag::List(_)
                    | Tag::Paragraph
                    | Tag::CodeBlock(_)
                    | Tag::BlockQuote(_)
                    | Tag::Table(_)
                    | Tag::Heading { .. }
            ) | Event::End(TagEnd::Item | TagEnd::Paragraph)
        );
        if block_edge && span.is_some() {
            let md = inline(src, &mut span);
            let text = Block::Text {
                md,
                indent: lists.len().saturating_sub(1) as i32,
                marker: std::mem::take(&mut marker),
                quote: quote > 0,
            };
            out.push((text, quoted.take()));
        }
        match e {
            Event::Start(Tag::List(n)) => lists.push(n),
            Event::End(TagEnd::List(_)) => {
                lists.pop();
            }
            Event::Start(Tag::Item) => {
                marker = match lists.last_mut() {
                    Some(Some(n)) => {
                        *n += 1;
                        format!("{}.", *n - 1)
                    }
                    _ => "•".into(),
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                if quote == 0 {
                    quoted = Some(unquoted(&src[r]));
                }
                quote += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                quote -= 1;
                if quote == 0 {
                    quoted = None;
                }
            }
            Event::Start(Tag::Heading { level, .. }) => heading = level as i32,
            Event::End(TagEnd::Heading(_)) => {
                let md = inline(src, &mut span);
                out.push((Block::Heading { md, level: heading }, None));
            }
            Event::Start(Tag::CodeBlock(k)) => {
                let lang = match k {
                    CodeBlockKind::Fenced(l) => l.to_string(),
                    _ => String::new(),
                };
                code = Some((lang, String::new()));
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some((lang, text)) = code.take() {
                    let code = Block::Code {
                        lang,
                        text: text.trim_end_matches('\n').into(),
                        indent: lists.len() as i32,
                    };
                    out.push((code, None));
                }
            }
            Event::Text(t) if code.is_some() => code.as_mut().unwrap().1.push_str(&t),
            Event::Start(Tag::Table(_)) => table = Some(vec![]),
            Event::Start(Tag::TableHead | Tag::TableRow) => {
                table.iter_mut().for_each(|t| t.push(vec![]))
            }
            Event::End(TagEnd::TableCell) => {
                let cell = inline(src, &mut span);
                if let Some(row) = table.as_mut().and_then(|t| t.last_mut()) {
                    row.push(cell)
                }
            }
            Event::End(TagEnd::Table) => {
                let rows = table.take().unwrap_or_default();
                out.push((Block::Table { rows }, None));
            }
            Event::Rule => out.push((Block::Rule, None)),
            Event::Html(t) => {
                let html = Block::Code {
                    lang: "html".into(),
                    text: t.trim_end().into(),
                    indent: 0,
                };
                out.push((html, None));
            }
            Event::Text(_)
            | Event::Code(_)
            | Event::InlineHtml(_)
            | Event::Start(
                Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Link { .. }
                | Tag::Image { .. },
            ) => {
                span = Some(match span {
                    Some(s) => s.start.min(r.start)..s.end.max(r.end),
                    None => r,
                });
            }
            _ => {}
        }
    }
    out
}

/// A quote as it was before it was quoted. A line may lack its mark, and a quote in the quote keeps its own.
fn unquoted(src: &str) -> String {
    let bare = |l: &str| match l.trim_start().strip_prefix('>') {
        Some(l) => l.strip_prefix(' ').unwrap_or(l).to_string(),
        None => l.to_string(),
    };
    let lines: Vec<String> = src.lines().map(bare).collect();
    lines.join("\n").trim().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn t(md: &str, indent: i32, marker: &str) -> Block {
        Block::Text {
            md: md.into(),
            indent,
            marker: marker.into(),
            quote: false,
        }
    }

    #[test]
    fn all_kinds() {
        let b = blocks(
            "# A **b**\n\nHi `x`\nthere\n\n- one\n  more\n  1. in\n- two\n\n  ```rs\n  fn a() {}\n\n  b\n  ```\n\n| a | b |\n|---|---|\n| `1` | **2** |\n\n---\n> q\n> r",
        );
        assert_eq!(
            b,
            vec![
                Block::Heading {
                    md: "A **b**".into(),
                    level: 1
                },
                t("Hi `x`\nthere", 0, ""),
                t("one\nmore", 0, "•"),
                t("in", 1, "1."),
                t("two", 0, "•"),
                Block::Code {
                    lang: "rs".into(),
                    text: "fn a() {}\n\nb".into(),
                    indent: 1
                },
                Block::Table {
                    rows: vec![
                        vec!["a".into(), "b".into()],
                        vec!["`1`".into(), "**2**".into()]
                    ]
                },
                Block::Rule,
                Block::Text {
                    md: "q\nr".into(),
                    indent: 0,
                    marker: "".into(),
                    quote: true
                },
            ]
        );
    }

    #[test]
    fn a_quote_can_be_taken_as_it_was() {
        let quotes =
            |src| -> Vec<Option<String>> { with_quotes(src).into_iter().map(|(_, q)| q).collect() };
        let some = |s: &str| Some(s.to_string());
        let whole = "Do `this`:\n\n- one\n- two\n\n```\na > b\n  c\n```\n\n> in";
        let marked: Vec<String> = whole.lines().map(|l| format!("> {l}")).collect();
        let src = format!("Paste:\n\n{}\n\nAnd\n\n>x\ny\n\nEnd", marked.join("\n"));
        // Only the first text in it has it.
        let expected = [
            None,
            some(whole),
            None,
            None,
            None,
            None,
            None,
            some("x\ny"),
            None,
        ];
        assert_eq!(quotes(&src), expected);
        assert_eq!(quotes("1. a\n\n   > b\n   > c"), [None, some("b\nc")]);
        // One that begins with code, which has a button of its own.
        assert_eq!(
            quotes("> ```\n> a\n> ```\n> b\n\nc"),
            [None, some("```\na\n```\nb"), None]
        );
        assert_eq!(quotes("> ```\n> a\n> ```\n\nc"), [None, None]);
    }

    #[test]
    fn unfinished_code_while_streaming() {
        assert_eq!(
            blocks("```\nlet a"),
            vec![Block::Code {
                lang: "".into(),
                text: "let a".into(),
                indent: 0
            }]
        );
    }
}
