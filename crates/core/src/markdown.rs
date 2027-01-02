//! Markdown cut into blocks. Slint draws the text inside a block; headings, code, tables and lists are ours.
use pulldown_cmark::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};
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

/// The blocks of what the person wrote. They may not have thought of it as Markdown, so nothing that they typed goes
/// missing: a path keeps its backslashes, a tag is shown, a line keeps its indentation and a list its numbers.
pub fn typed(src: &str) -> Vec<Block> {
    let all = cut(&guarded(src), true);
    all.into_iter().map(|(b, _)| b).collect()
}

/// The blocks of what a session asks the person, with nothing missing either. The question itself is in bold, so that
/// it stands out from what is said about it, unless the session has marked what matters by itself.
pub fn asked(src: &str) -> Vec<Block> {
    let mut all = typed(src);
    let is_marked = |b: &Block| match b {
        // The items of a list may begin with something in bold.
        Block::Text { md, marker, .. } => marker.is_empty() && has_bold(md),
        Block::Heading { .. } => true,
        _ => false,
    };
    if all.iter().any(is_marked) {
        return all;
    }
    let texts = all.iter_mut().filter_map(|b| match b {
        Block::Text {
            md, marker, quote, ..
        } if marker.is_empty() && !*quote => Some(md),
        _ => None,
    });
    let mut texts: Vec<_> = texts.collect();
    let question = texts
        .iter()
        .enumerate()
        .find_map(|(n, md)| Some((n, sentence(md, true)?)));
    let first = || Some((0, sentence(texts.first()?, false)?));
    if let Some((n, r)) = question.or_else(first) {
        let md = &texts[n];
        let bold = format!("{}**{}**{}", &md[..r.start], &md[r.clone()], &md[r.end..]);
        if has_bold(&bold) {
            *texts[n] = bold;
        }
    }
    all
}

/// A sentence or two with Markdown in it. `None` if it is more than that, or has a link, which would hide where it goes.
pub fn remark(src: &str) -> Option<String> {
    match &typed(src)[..] {
        [
            Block::Text {
                md,
                marker,
                quote: false,
                ..
            },
        ] if marker.is_empty() && !has_link(md) => Some(md.clone()),
        _ => None,
    }
}

fn has_link(md: &str) -> bool {
    let is_link = |e| matches!(e, Event::Start(Tag::Link { .. }));
    Parser::new_ext(md, options()).any(is_link)
}

fn has_bold(md: &str) -> bool {
    Parser::new_ext(md, options()).any(|e| matches!(e, Event::Start(Tag::Strong)))
}

/// Where the first sentence is, or the first one that is a question.
fn sentence(md: &str, question: bool) -> Option<Range<usize>> {
    let whole = Parser::new_ext(md, options()).into_offset_iter();
    let whole = whole.filter(|(e, _)| matches!(e, Event::Code(_) | Event::Start(Tag::Link { .. })));
    let whole: Vec<_> = whole.map(|(_, r)| r).collect();
    let mut start = 0;
    for (at, c) in md.char_indices() {
        if !matches!(c, '.' | '?' | '!') || whole.iter().any(|r| r.contains(&at)) {
            continue;
        }
        // As in "e.g." and "...".
        let word = md[..at].rsplit(char::is_whitespace).next();
        if c == '.' && word.is_some_and(|w| w.contains('.')) {
            continue;
        }
        let after = &md[at + 1..];
        let rest = after.trim_start_matches(['"', '\'', '”', '’', ')', '*', '_']);
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let end = md.len() - rest.len();
        if c == '?' || !question {
            return Some(start..end);
        }
        start = md.len() - rest.trim_start().len();
    }
    (!question && !md.is_empty()).then_some(0..md.len())
}

/// The blocks, and with the first text in a quote also all that is quoted, without the marks.
pub fn with_quotes(src: &str) -> Vec<(Block, Option<String>)> {
    cut(src, false)
}

fn options() -> Options {
    Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH
}

/// The person's text with a backslash before what Markdown would take away or change. Code is left as it is.
fn guarded(src: &str) -> String {
    let (mut keep, mut lines_under): (Vec<Range<usize>>, Vec<usize>) = (vec![], vec![]);
    for (e, r) in Parser::new_ext(src, options()).into_offset_iter() {
        match e {
            Event::Code(_) | Event::Start(Tag::CodeBlock(_)) => keep.push(r),
            Event::Start(Tag::Link {
                link_type: LinkType::Autolink | LinkType::Email,
                ..
            }) => keep.push(r),
            // A line under a text is meant to part it from the next one, not to make it a heading.
            Event::Start(Tag::Heading { .. }) if !src[r.clone()].starts_with('#') => {
                let text = src[r.clone()].trim_end();
                let line = text.rfind('\n').map_or(0, |i| i + 1);
                let mark = text[line..].find(['-', '=']).unwrap_or(0);
                lines_under.push(r.start + line + mark);
            }
            _ => {}
        }
    }
    let mut keep = keep.into_iter().peekable();
    let mut out = String::with_capacity(src.len() + 16);
    let mut before = ' ';
    for (at, c) in src.char_indices() {
        while keep.next_if(|r| r.end <= at).is_some() {}
        let after = &src[at + c.len_utf8()..];
        let is_kept = keep.peek().is_some_and(|r| r.contains(&at));
        let guard = !is_kept
            && match c {
                '\\' | '<' | '&' => true,
                // As in `src/*.rs`.
                '*' if before == '/' => true,
                // As in `src/__tests__/a.rs`.
                '_' => matches!(before, '_' | '/' | '\\') || after.starts_with(['_', '/']),
                // The backslash took away what the mark would do.
                _ if before == '\\' => c.is_ascii_punctuation(),
                '!' => after.starts_with('['),
                // `[a]: b` says where a link goes, and isn't shown.
                '[' => after
                    .split_once(']')
                    .is_some_and(|(_, then)| then.starts_with(':')),
                _ => lines_under.contains(&at),
            };
        if guard {
            out.push('\\');
        }
        out.push(c);
        before = c;
    }
    out
}

fn cut(src: &str, typed: bool) -> Vec<(Block, Option<String>)> {
    let mut out = vec![];
    let mut quoted: Option<String> = None;
    let mut lists: Vec<Option<u64>> = vec![];
    let mut marker = String::new();
    let (mut quote, mut heading) = (0, 0);
    let mut code: Option<(String, String)> = None;
    let mut table: Option<Vec<Vec<String>>> = None;
    let mut span: Option<Range<usize>> = None;

    fn inline(src: &str, span: &mut Option<Range<usize>>, indented: bool) -> String {
        let Some(r) = span.take() else {
            return String::new();
        };
        // Continuation lines still carry the block's own indentation or quote marks.
        src[r]
            .lines()
            .enumerate()
            .map(|(i, l)| {
                let text = l.trim_start_matches([' ', '\t', '>']);
                if i == 0 {
                    l.to_string()
                } else if indented {
                    // Other spaces would be taken away there.
                    let before = l[..l.len() - text.len()].replace('\t', "    ");
                    before.replace(' ', "\u{a0}") + text
                } else {
                    text.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            .trim_end()
            .to_string()
    }

    for (e, r) in Parser::new_ext(src, options()).into_offset_iter() {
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
            let md = inline(src, &mut span, typed && lists.is_empty() && quote == 0);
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
                        let own = src[r].split(['.', ')']).next().filter(|_| typed);
                        let number = own.map_or(n.to_string(), str::to_string);
                        *n += 1;
                        format!("{number}.")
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
                let md = inline(src, &mut span, false);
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
                let cell = inline(src, &mut span, false);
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
                // The text begins after a backslash that keeps its first sign from being a mark.
                let r = r.start - usize::from(src[..r.start].ends_with('\\'))..r.end;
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
    fn the_question_stands_out() {
        let first = |src: &str| match &asked(src)[0] {
            Block::Text { md, .. } => md.clone(),
            other => panic!("{other:?}"),
        };
        for (src, is) in [
            ("Now?", "**Now?**"),
            ("Now? It takes a day.", "**Now?** It takes a day."),
            (
                "It is done. Ship it, e.g. `a? b`, now? Yes.",
                "It is done. **Ship it, e.g. `a? b`, now?** Yes.",
            ),
            ("New words. Use them.", "**New words.** Use them."),
            ("No end", "**No end**"),
            (
                "It is *big*. (Is it *now?*) So",
                "It is *big*. **(Is it *now?*)** So",
            ),
            ("Now? It **can't** wait.", "Now? It **can't** wait."),
            ("Skip `**/*.rs`? Yes.", "**Skip `**/*.rs`?** Yes."),
            (
                "Delete <b>? It's in a\\.b",
                "**Delete \\<b>?** It's in a\\\\\\.b",
            ),
        ] {
            assert_eq!(first(src), is);
        }
        let all = [
            t("Two things.", 0, ""),
            t("**This** one?", 0, "1."),
            t("**Which first?**", 0, ""),
        ];
        assert_eq!(
            asked("Two things.\n\n1. **This** one?\n\nWhich first?"),
            all
        );
        assert_eq!(asked("- a?"), [t("a?", 0, "•")]);
        assert_eq!(asked(""), []);
        assert_eq!(remark("Has `a`"), Some("Has `a`".into()));
        for plain in ["- a", "a\n\nb", "See [a](https://e.com)", "> a"] {
            assert_eq!(remark(plain), None);
        }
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

    #[test]
    fn what_the_person_typed_stays() {
        let text = |src: &str| match &typed(src)[..] {
            [Block::Text { md, .. }] => md.clone(),
            other => panic!("{other:?}"),
        };
        let shown = |src: &str| {
            let md = text(src);
            let parsed = Parser::new_ext(&md, options());
            let parts = parsed.filter_map(|e| match e {
                Event::Text(t) | Event::Code(t) => Some(t.to_string()),
                Event::SoftBreak => Some("\n".into()),
                Event::Start(Tag::Paragraph) | Event::End(TagEnd::Paragraph) => None,
                other => panic!("{other:?} in {md}"),
            });
            parts.collect::<String>().replace('\u{a0}', " ")
        };
        for same in [
            r"C:\Workspace\.claude\_x\*.rs and \\server\[a]\",
            "a <div class=\"b\"> & &amp; <!-- c -->",
            "<add key=\"a\" />",
            "Yes\n    indented\n  less",
            "Above\n---",
            "Above\n===",
            "[Note]: this",
            "src/*.rs and docs/*.md",
            r"\*not\* \`code\`",
            "a_b_c, ~5 to ~7",
            "src/__tests__/old.rs, __init__.py and lib/_old_/a",
            r"lib\_old_\a",
        ] {
            assert_eq!(shown(same), same);
        }
        assert_eq!(text("![x](y)"), "\\![x](y)");
        assert_eq!(text("**b** `C:\\.a<b>`"), "**b** `C:\\.a<b>`");
        let numbers = [t("yes", 0, "1."), t("no", 0, "3.")];
        assert_eq!(typed("1. yes\n3. no"), numbers);
        let log = "  a\\.b <c>\n\n ^^^ & `d`";
        let code = Block::Code {
            lang: "".into(),
            text: log.into(),
            indent: 0,
        };
        let src = format!("This:\n```\n{log}\n```");
        assert_eq!(typed(&src), [t("This:", 0, ""), code]);
    }
}
