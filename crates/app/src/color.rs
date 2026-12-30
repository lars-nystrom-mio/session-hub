//! Colors for code: comments, strings, numbers, keywords, names. A small scanner per family of languages, not a parser.
use slint::StyledText;

const COMMENT: &str = "#8b949e";
const STRING: &str = "#a5d6a7";
const NUMBER: &str = "#f0b37e";
const KEYWORD: &str = "#c4a7f5";
const NAME: &str = "#8ab4f8";
const LIMIT: usize = 20_000; // longer code stays plain

struct Lang {
    line: &'static str,
    block: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    escape: char,
    words: &'static str,
}

const C_LIKE: &str = "abstract as async await base bool break byte case catch char class const continue default def defer delegate do \
double else enum export extends extern false final finally float fn for foreach from func function get go if impl implements import in \
init int interface internal is let long loop match mod mut namespace new nil null object of out override package private protected pub \
public readonly record ref return sealed select self set static string struct super switch this throw trait true try type typeof \
undefined unsafe use using value var virtual void when where while yield";
const PYTHON: &str = "and as assert async await break class continue def del elif else except False finally for from global if import in \
is lambda None nonlocal not or pass raise return self True try while with yield";
const SHELL: &str = "case do done elif else esac exit export fi for foreach function if in local param process begin end return set \
then throw try catch finally switch until while true false";
const SQL: &str = "add all alter and as asc begin between by case create cross declare delete desc distinct drop else end exec exists \
from full group having if in index inner insert into is join key left like limit not null on or order outer primary procedure \
references right select set table then top union unique update values view when where with";

fn lang(name: &str) -> Option<Lang> {
    let c = |words| Lang {
        line: "//",
        block: Some(("/*", "*/")),
        quotes: "\"'`",
        escape: '\\',
        words,
    };
    let hash = |words, escape| Lang {
        line: "#",
        block: None,
        quotes: "\"'",
        escape,
        words,
    };
    Some(
        match name
            .split([' ', ',', '{'])
            .next()
            .unwrap_or("")
            .to_lowercase()
            .as_str()
        {
            "rust" | "rs" => Lang {
                quotes: "\"",
                ..c(C_LIKE)
            },
            "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" | "cs" | "csharp" | "c#"
            | "java" | "go" | "c" | "cpp" | "c++" | "h" | "kotlin" | "swift" | "php" | "css"
            | "scss" | "bicep" | "slint" => c(C_LIKE),
            "json" | "jsonc" | "json5" => c("true false null"),
            "python" | "py" => Lang {
                block: Some(("\"\"\"", "\"\"\"")),
                ..hash(PYTHON, '\\')
            },
            "powershell" | "ps1" | "pwsh" | "ps" => Lang {
                block: Some(("<#", "#>")),
                ..hash(SHELL, '`')
            },
            "bash" | "sh" | "shell" | "zsh" | "console" => hash(SHELL, '\\'),
            "yaml" | "yml" | "toml" | "ini" | "dockerfile" => hash("true false null", '\\'),
            "sql" => Lang {
                line: "--",
                block: Some(("/*", "*/")),
                quotes: "'",
                escape: '\0',
                words: SQL,
            },
            "xml" | "html" | "xaml" | "csproj" | "razor" | "svg" => Lang {
                line: "\0",
                block: Some(("<!--", "-->")),
                quotes: "\"",
                escape: '\0',
                words: "",
            },
            _ => return None,
        },
    )
}

/// The code cut into pieces, each with a color or none. Joined, the pieces are the code again.
fn pieces<'a>(code: &'a str, name: &str, l: &Lang) -> Vec<(&'a str, Option<&'static str>)> {
    let mut out: Vec<(&str, Option<&'static str>)> = vec![];
    let sql = l.line == "--";
    let xml = l.line == "\0";
    let json = l.words == "true false null";
    let dollar = l.line == "#";
    let mut i = 0;
    while i < code.len() {
        let rest = &code[i..];
        let ch = rest.chars().next().unwrap();
        let before = code[..i].chars().next_back();
        let line_end = rest.find('\n').unwrap_or(rest.len());
        let word = |s: &str| {
            s.find(|c: char| !(c.is_alphanumeric() || c == '_'))
                .unwrap_or(s.len())
        };
        let (n, color) = if let Some((a, b)) = l.block.filter(|(a, _)| rest.starts_with(a)) {
            let end = rest[a.len()..]
                .find(b)
                .map_or(rest.len(), |e| a.len() + e + b.len());
            (end, Some(if a == b { STRING } else { COMMENT }))
        } else if rest.starts_with(l.line) && (!dollar || before.is_none_or(char::is_whitespace)) {
            (line_end, Some(COMMENT))
        } else if l.quotes.contains(ch) {
            // To the closing quote, or only the quote itself if the line ends first. A backtick may span lines.
            let mut skip = false;
            let end = rest
                .char_indices()
                .skip(1)
                .take_while(|(_, c)| *c != '\n' || ch == '`')
                .find_map(|(k, c)| {
                    if skip {
                        skip = false;
                        return None;
                    }
                    skip = c == l.escape && c != ch;
                    (c == ch).then_some(k + 1)
                });
            let end = end.unwrap_or(1);
            let key = json && end > 1 && rest[end..].trim_start().starts_with(':');
            (end, (end > 1).then_some(if key { NAME } else { STRING }))
        } else if ch.is_ascii_digit() && !before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
            let end = rest
                .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '_'))
                .unwrap_or(rest.len());
            (rest[..end].trim_end_matches('.').len(), Some(NUMBER))
        } else if dollar && ch == '$' {
            let end = 1 + rest[1..]
                .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == ':'))
                .unwrap_or(rest.len() - 1);
            (end, Some(NAME))
        } else if xml && ch == '<' {
            let end = 1 + rest[1..]
                .find(|c: char| !(c.is_alphanumeric() || "/?!:._-".contains(c)))
                .unwrap_or(rest.len() - 1);
            (end, Some(KEYWORD))
        } else if ch.is_alphabetic() || ch == '_' {
            let end = word(rest);
            let w = &rest[..end];
            let known = l
                .words
                .split_whitespace()
                .any(|k| k == w || sql && k.eq_ignore_ascii_case(w));
            // A YAML or TOML key, or a function's name where it is called.
            let key = json && name != "json" && rest[end..].starts_with([':', '='])
                || !json && !sql && rest[end..].starts_with('(');
            (
                end,
                if known {
                    Some(KEYWORD)
                } else if key {
                    Some(NAME)
                } else {
                    None
                },
            )
        } else {
            (ch.len_utf8(), None)
        };
        match out.last_mut() {
            // Pieces lie next to each other, so two plain ones are one slice.
            Some((s, None)) if color.is_none() => *s = &code[i - s.len()..i + n],
            _ => out.push((&code[i..i + n], color)),
        }
        i += n;
    }
    out
}

/// Slint only takes styled text as Markdown, so every character that could mean something there is written as a number.
fn literal(s: &str, out: &mut String) {
    use std::fmt::Write;
    for c in s.chars() {
        if c.is_alphanumeric() {
            out.push(c)
        } else {
            let _ = write!(out, "&#{};", c as u32);
        }
    }
}

pub fn colored(code: &str, name: &str) -> Option<StyledText> {
    if code.len() > LIMIT || code.is_empty() {
        return None;
    }
    let code = &code.replace('\t', "    ").replace('\r', "");
    let mut md = String::new();
    let mut line_empty = true;
    for (text, color) in pieces(code, name, &lang(name)?) {
        for (n, part) in text.split('\n').enumerate() {
            if n > 0 {
                if line_empty {
                    md.push_str("&#32;")
                } // an empty line would end the paragraph
                md.push('\n');
                line_empty = true;
            }
            if part.is_empty() {
                continue;
            }
            line_empty = false;
            match color {
                Some(c) => {
                    md += &format!("<font color=\"{c}\">");
                    literal(part, &mut md);
                    md += "</font>";
                }
                None => literal(part, &mut md),
            }
        }
    }
    StyledText::from_markdown(&md).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(code: &str, name: &str) -> Vec<(String, Option<&'static str>)> {
        let p = pieces(code, name, &lang(name).unwrap());
        assert_eq!(p.iter().map(|p| p.0).collect::<String>(), code);
        p.into_iter()
            .map(|(s, c)| (s.to_string(), c))
            .filter(|p| p.1.is_some())
            .collect()
    }

    #[test]
    fn languages() {
        assert_eq!(
            of(
                "{ \"a\\\"b\": \"C:\\\\x\", \"n\": 100, \"t\": false }",
                "json"
            ),
            [
                ("\"a\\\"b\"".into(), Some(NAME)),
                ("\"C:\\\\x\"".into(), Some(STRING)),
                ("\"n\"".into(), Some(NAME)),
                ("100".into(), Some(NUMBER)),
                ("\"t\"".into(), Some(NAME)),
                ("false".into(), Some(KEYWORD))
            ]
        );
        assert_eq!(
            of("cd \"$env:X\\\" # go\npython pi.py 100", "powershell"),
            [
                ("\"$env:X\\\"".into(), Some(STRING)),
                ("# go".into(), Some(COMMENT)),
                ("100".into(), Some(NUMBER))
            ]
        );
        assert_eq!(
            of("def f(x):\n  \"\"\"a\n  b\"\"\"\n  return 'å' # c", "py"),
            [
                ("def".into(), Some(KEYWORD)),
                ("f".into(), Some(NAME)),
                ("\"\"\"a\n  b\"\"\"".into(), Some(STRING)),
                ("return".into(), Some(KEYWORD)),
                ("'å'".into(), Some(STRING)),
                ("# c".into(), Some(COMMENT))
            ]
        );
        assert_eq!(
            of("fn a<'x>() // it's", "rust"),
            [
                ("fn".into(), Some(KEYWORD)),
                ("// it's".into(), Some(COMMENT))
            ]
        );
        assert_eq!(of("SELECT 1 -- x", "sql").len(), 3);
        assert_eq!(of("<a b=\"c\"/>", "xml").len(), 2);
        assert_eq!(of("don't stop 5", "bash"), [("5".into(), Some(NUMBER))]);
    }

    #[test]
    fn markup_in_code_stays_text() {
        for (c, l) in [
            ("# **a** <b> `x`\n\n    y = [1](2)\n", "py"),
            ("/* a\n\n b */\n- 1. x", "js"),
            ("<font color=\"red\">", "html"),
        ] {
            assert!(colored(c, l).is_some(), "{c}");
        }
        assert!(colored("x", "").is_none());
    }
}
