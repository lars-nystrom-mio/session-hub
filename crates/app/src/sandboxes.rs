//! What the window says of the sandboxes that deliveries can run in.
use crate::window::name_of;
use crate::{PlaceLine, PlaceView};
use hub_core::sandbox::{Fits, WHAT_IS_LOST, how_to_make};
use slint::{ModelRc, VecModel};
use std::path::{Path, PathBuf};

const GONE: &str = "Docker Sandboxes (sbx) isn't on this computer any more. No delivery can start until it is, or \
                    until you choose this computer.";

/// For an orchestrator with these repositories. `fits` gives nothing for one that is being looked for, and `has_sbx`
/// says whether there is anyone to ask.
pub fn view(repos: &[PathBuf], fits: impl Fn(&Path) -> Option<Fits>, has_sbx: bool) -> PlaceView {
    let line = |text: String, good, command: &str| PlaceLine {
        text: text.into(),
        good,
        command: command.into(),
    };
    let mut view = PlaceView::default();
    if !has_sbx {
        view.lines = ModelRc::new(VecModel::from(vec![line(GONE.into(), false, "")]));
        return view;
    }
    let (mut lines, mut looking, mut unknown) = (vec![], vec![], vec![]);
    // To be made, without and with a file that says how.
    let mut missing = [0, 0];
    for folder in repos {
        let repo = name_of(folder);
        lines.push(match fits(folder) {
            None => {
                looking.push(repo);
                continue;
            }
            Some(Fits::Unknown) => {
                unknown.push(repo);
                continue;
            }
            Some(Fits::One(name)) => line(format!("{repo} runs in the sandbox {name}."), true, ""),
            Some(Fits::Nothing {
                top,
                name,
                has_file,
            }) => {
                missing[usize::from(has_file)] += 1;
                let from = if has_file { " from its sbxenv.yaml" } else { "" };
                let text = format!(
                    "{repo} has no sandbox, so no delivery can start there yet. Make one{from} in a terminal:"
                );
                line(text, false, &how_to_make(&top, &name, has_file))
            }
            Some(Fits::NoRepository) => {
                let text = "isn't in a git repository, so no delivery can start in a sandbox there.";
                line(format!("{repo} {text}"), false, "")
            }
            Some(Fits::Unsafe(name)) => {
                let text = format!(
                    "The sandbox {name} has a clone of {repo}, but no delivery can start there. It also has a folder \
                     that leads to your own files, or one that isn't there any more. {WHAT_IS_LOST}"
                );
                line(text, false, "")
            }
            Some(Fits::NoClone(name)) => {
                let text = "works in your own files and has no clone, so no delivery can start there. Only one made \
                            with --clone, or with clone: true in its sbxenv.yaml, can be used.";
                line(
                    format!("The sandbox {name} {text} {WHAT_IS_LOST}"),
                    false,
                    "",
                )
            }
            Some(Fits::Several(names)) => {
                let (all, names) = (if names.len() == 2 { "both" } else { "all" }, and(&names));
                let text = format!(
                    "The sandboxes {names} {all} have a clone of {repo}. No delivery can start there until only one \
                     has."
                );
                line(text, false, "")
            }
        });
    }
    if !unknown.is_empty() {
        let has = match unknown.len() {
            1 => "has a sandbox",
            _ => "have sandboxes",
        };
        let text = format!(
            "Docker Sandboxes (sbx) didn't answer, so it isn't known whether {} {has}.",
            and(&unknown)
        );
        lines.push(line(text, false, ""));
    }
    let sign_in = match missing[0] {
        0 => "",
        1 => "Then sign it in, as the README says.",
        _ => "Then sign each of them in, as the README says.",
    };
    let approve = match missing[1] {
        0 => "",
        _ => "Then approve what it asks for, and sign in if it asks you to.",
    };
    view.more = match looking.len() {
        0 => [sign_in, approve].join("\n").trim().into(),
        1 => format!("Looking for the sandbox of {}…", looking[0]).into(),
        _ => format!("Looking for the sandboxes of {}…", and(&looking)).into(),
    };
    view.again = looking.is_empty() && lines.iter().any(|l| !l.good);
    view.lines = ModelRc::new(VecModel::from(lines));
    view
}

/// `a`, `a and b`, or `a, b and c`.
fn and(names: &[String]) -> String {
    match names.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        Some((last, _)) => last.clone(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    fn says(fits: &[Option<Fits>]) -> (Vec<String>, String, bool) {
        let repos: Vec<PathBuf> = (0..fits.len()).map(|n| format!("/w/r{n}").into()).collect();
        let of = |f: &Path| fits[repos.iter().position(|r| r == f).unwrap()].clone();
        let v = view(&repos, of, true);
        let lines = v.lines.iter().map(|l| format!("{} {}", l.text, l.command));
        (
            lines.map(|l| l.trim().into()).collect(),
            v.more.into(),
            v.again,
        )
    }

    #[test]
    fn what_is_known_of_each_repository() {
        let one = || Some(Fits::One("box".into()));
        assert_eq!(
            says(&[one()]),
            (
                vec!["r0 runs in the sandbox box.".into()],
                String::new(),
                false
            )
        );
        let none = |has_file| {
            Some(Fits::Nothing {
                top: "/w".into(),
                name: "x".into(),
                has_file,
            })
        };
        let (lines, more, _) = says(&[none(true), none(true)]);
        let from_file = "r1 has no sandbox, so no delivery can start there yet. Make one from its sbxenv.yaml in a \
                         terminal: sbx env run --clone /w";
        assert_eq!(lines[1], from_file);
        let approve = "Then approve what it asks for, and sign in if it asks you to.";
        assert_eq!(more, approve);
        let (_, more, _) = says(&[none(true), none(false)]);
        assert_eq!(
            more,
            format!("Then sign it in, as the README says.\n{approve}")
        );
        let (lines, more, again) = says(&[one(), none(false)]);
        assert!(lines[1].ends_with("terminal: sbx create --clone --name x claude /w"));
        assert!(more.starts_with("Then sign it in") && again);
        let (lines, more, again) = says(&[None, one(), None]);
        assert_eq!(lines.len(), 1);
        assert_eq!(more, "Looking for the sandboxes of r0 and r2…");
        assert!(!again);
        let (lines, _, again) = says(&[Some(Fits::Unknown), Some(Fits::Unknown)]);
        assert!(lines.len() == 1 && lines[0].ends_with("whether r0 and r1 have sandboxes."));
        assert!(again);
        let all = ["a", "b", "c"].map(String::from).to_vec();
        let (lines, ..) = says(&[Some(Fits::Several(all))]);
        assert!(lines[0].starts_with("The sandboxes a, b and c all have a clone of r0."));
    }

    #[test]
    fn without_sbx_there_is_nothing_to_look_for() {
        let v = view(&["/w/a".into()], |_| None, false);
        assert_eq!(v.lines.row_count(), 1);
        assert!(!v.again && v.more.is_empty());
    }
}
