//! The pull request that a session's work ends in, on GitHub or Azure DevOps.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pull {
    pub url: String,
    /// Not known until the server has been asked, and not if it can't be.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<PullState>,
    /// What those who have looked at it say, if it is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<Review>,
}

/// What its server says about a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Status {
    pub state: PullState,
    pub review: Option<Review>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PullState {
    Open,
    Merged,
    /// Without being merged.
    Closed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Review {
    Approved,
    /// Someone wants something changed before it is merged.
    Changes,
}

impl Pull {
    /// One that was just reported.
    pub fn new(url: String) -> Self {
        Pull {
            url,
            state: None,
            review: None,
        }
    }

    /// Its number, which an address always has.
    pub fn number(&self) -> &str {
        let length = read(&self.url).map_or(0, |(_, length)| length);
        self.url[..length].rsplit('/').next().unwrap_or_default()
    }

    /// Nothing more will come of it.
    pub fn is_over(&self) -> bool {
        matches!(self.state, Some(PullState::Merged | PullState::Closed))
    }

    pub fn is_merged(&self) -> bool {
        self.state == Some(PullState::Merged)
    }
}

/// Who to ask about a pull request.
#[derive(Clone, Debug, PartialEq)]
pub enum Host {
    GitHub,
    /// The address of the organization, and the pull request's number.
    Azure {
        organization: String,
        id: String,
    },
}

/// The first pull request that a text links to, without what comes after the number.
pub fn find(text: &str) -> Option<String> {
    let mut rest = text;
    while let Some(at) = rest.find("https://") {
        rest = &rest[at..];
        let ends = |c: char| c.is_whitespace() || "<>\"'`|()[]{}\\".contains(c);
        let url = &rest[..rest.find(ends).unwrap_or(rest.len())];
        if let Some((_, length)) = read(url) {
            return Some(url[..length].into());
        }
        rest = &rest["https://".len()..];
    }
    None
}

pub fn host(url: &str) -> Option<Host> {
    read(url).map(|(host, _)| host)
}

/// Whose it is, and where the number ends. The parts go on a command line, so only plain ones are taken.
fn read(url: &str) -> Option<(Host, usize)> {
    let path = url.strip_prefix("https://")?;
    let plain = |p: &str| {
        let fits = |c: char| c.is_alphanumeric() || "._-%".contains(c);
        !p.is_empty() && !p.starts_with('-') && p.chars().all(fits)
    };
    let parts: Vec<&str> = path.split('/').collect();
    let (server, parts) = parts.split_first()?;
    let server = server.to_ascii_lowercase();
    let word = if server == "github.com" {
        "pull"
    } else {
        "pullrequest"
    };
    let at = parts.iter().position(|p| *p == word)?;
    let number = parts.get(at + 1)?;
    let digits = number.bytes().take_while(u8::is_ascii_digit).count();
    let after = number[digits..].chars().next();
    if digits == 0 || digits > 12 || after.is_some_and(char::is_alphanumeric) {
        return None;
    }
    if !parts[..at].iter().all(|p| plain(p)) {
        return None;
    }
    let organization = match (server.as_str(), at) {
        ("github.com", 2) => None,
        ("dev.azure.com", 3 | 4) if parts[at - 2] == "_git" => {
            Some(format!("https://{server}/{}", parts[0]))
        }
        (s, 2..=4) if s.ends_with(".visualstudio.com") && parts[at - 2] == "_git" => {
            plain(s).then(|| format!("https://{s}"))
        }
        _ => return None,
    };
    let before: usize = parts[..=at].iter().map(|p| p.len() + 1).sum();
    let length = "https://".len() + server.len() + 1 + before + digits;
    let host = match organization {
        None => Host::GitHub,
        Some(organization) => Host::Azure {
            organization,
            id: number[..digits].into(),
        },
    };
    Some((host, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_link() {
        let hub = "https://github.com/a/b.c/pull/12";
        for text in [
            "Ready: https://github.com/a/b.c/pull/12.",
            "See https://github.com/a/b.c/issues/3 and [12](https://github.com/a/b.c/pull/12/files#x)",
            "https://github.com/a/b.c/pull/12?w=1 https://github.com/a/b.c/pull/13",
        ] {
            assert_eq!(find(text).as_deref(), Some(hub), "{text}");
        }
        assert_eq!(host(hub), Some(Host::GitHub));
        let azure = |url: &str, organization: &str| {
            assert_eq!(find(&format!("({url}?_a=files)")).as_deref(), Some(url));
            let (organization, id) = (organization.into(), "345".into());
            assert_eq!(host(url), Some(Host::Azure { organization, id }));
        };
        azure(
            "https://dev.azure.com/org/My%20Project/_git/repo/pullrequest/345",
            "https://dev.azure.com/org",
        );
        azure(
            "https://dev.azure.com/org/_git/repo/pullrequest/345",
            "https://dev.azure.com/org",
        );
        azure(
            "https://org.visualstudio.com/Project/_git/repo/pullrequest/345",
            "https://org.visualstudio.com",
        );
    }

    #[test]
    fn nothing_else_is_one() {
        for text in [
            "",
            "https://",
            "https://github.com/a/b/pull/",
            "https://github.com/a/b/pull/12x",
            "https://github.com/a/pull/12",
            "https://github.com/a/b&c/pull/12",
            "https://github.com/--a/b/pull/12",
            "https://github.com.evil.se/a/b/pull/12",
            "https://dev.azure.com/org/p/x/repo/pullrequest/3",
            "http://github.com/a/b/pull/12",
        ] {
            assert_eq!(find(text), None, "{text}");
        }
    }
}
