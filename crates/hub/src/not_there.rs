//! What the hub says about a delivery that the person wants in its repository's sandbox: to the orchestrator, and to the
//! person when the sandbox can't be used.
use hub_core::conversation::{Item, Kind, NOT_STARTED};
use hub_core::sandbox::{Fits, WHAT_IS_LOST, how_to_make};
use std::path::Path;

/// What a delivery there doesn't have, which only its brief can make up for.
pub const WHAT_IT_HAS: &str =
    "a clone of the repository, and not the person's other files, programs and sign-ins.";

const WHAT_NOW: &str = "It hasn't started, and doesn't start on this computer instead. The app has shown the person \
                        what to do, in this conversation. Ask them with the ask tool to tell you when it is ready, \
                        and go on with what doesn't depend on it.";

/// Why delivery `name` in this folder doesn't start: for the orchestrator, and for the person. `fits` is `None` when
/// sbx isn't on this computer.
pub fn not_there(name: &str, folder: &Path, fits: Option<&Fits>) -> (String, Item) {
    let last = folder.file_name().unwrap_or(folder.as_os_str());
    let repo = last.to_string_lossy();
    let ready = "and then tell the orchestrator that it is ready.";
    let or_here = "or choose this computer for it, and then tell the orchestrator.";
    let (why, shown) = match fits {
        // `start_child` starts it then.
        None | Some(Fits::One(_)) => (
            "Docker Sandboxes (sbx) isn't on this computer".into(),
            format!("Docker Sandboxes (sbx) isn't on this computer. Install it, {or_here}"),
        ),
        Some(Fits::Nothing {
            top,
            name,
            has_file,
        }) => {
            let how = match has_file {
                true => {
                    "Make one from its sbxenv.yaml in a terminal, approve what it asks for, sign in if it asks you to,"
                }
                false => "Make one in a terminal, sign it in as the README says,",
            };
            let command = how_to_make(top, name, *has_file);
            (
                format!("{repo} has none"),
                format!("{repo} has none. {how} {ready}\n\n```\n{command}\n```"),
            )
        }
        Some(Fits::NoRepository) => (
            format!("{repo} isn't in a git repository"),
            format!(
                "{repo} isn't in a git repository. Choose this computer for it, and then tell the orchestrator."
            ),
        ),
        Some(Fits::NoClone(sandbox)) => (
            format!("the one for {repo} has no clone of its own"),
            format!(
                "the sandbox {sandbox} works in your own files and has no clone. Only one made with --clone, or with \
                 clone: true in its sbxenv.yaml, can be used. Remove it and make it again that way, {or_here} \
                 {WHAT_IS_LOST}"
            ),
        ),
        Some(Fits::Unsafe(sandbox)) => (
            format!("the one for {repo} may reach the person's own files"),
            format!(
                "the sandbox {sandbox} also has a folder that leads to your own files, or one that isn't there any \
                 more. Remove it and make it again without that folder, {or_here} {WHAT_IS_LOST}"
            ),
        ),
        Some(Fits::Several(sandboxes)) => (
            format!("{repo} has more than one"),
            format!(
                "{repo} has more than one: {}. Remove all but one, {or_here}",
                sandboxes.join(", ")
            ),
        ),
        Some(Fits::Unknown) => (
            "Docker Sandboxes (sbx) didn't answer".into(),
            format!("Docker Sandboxes (sbx) didn't answer. See that it works, {or_here}"),
        ),
    };
    let told =
        format!("The person has chosen the repository's sandbox for {name}, and {why}. {WHAT_NOW}");
    let shown = format!("You have chosen the repository's sandbox for it, and {shown}");
    let title = format!("{name}{NOT_STARTED}");
    (told, Item::new(Kind::Error, &title, shown))
}

/// When it isn't said which item delivery `name` is for, and the person wants these in the sandbox.
pub fn which_item(name: &str, there: &[String]) -> String {
    format!(
        "The person has chosen the repository's sandbox for {}. Say with item which one {name} is for. If it is for \
         something else, add that to the plan first.",
        and(there)
    )
}

/// To add to the answer about a plan, when the person wants `there` of the `all` deliveries that it has left in the
/// sandbox.
pub fn in_plan(there: &[String], all: usize) -> String {
    let (which, run) = match there.len() {
        0 => return String::new(),
        1 => (and(there), "runs"),
        n if n == all => ("these deliveries".into(), "run"),
        _ => (and(there), "run"),
    };
    format!(
        " The person has chosen that {which} {run} in the repository's sandbox, and only they can change that. A \
         delivery there has {WHAT_IT_HAS} Put what it needs in its brief."
    )
}

/// `a`, `a and b`, or `a, b and c`.
fn and(all: &[String]) -> String {
    match all.split_last() {
        Some((last, rest)) if !rest.is_empty() => format!("{} and {last}", rest.join(", ")),
        _ => all.concat(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn why_it_did_not_start() {
        let none = |has_file| Fits::Nothing {
            top: "/w/shop".into(),
            name: "shop".into(),
            has_file,
        };
        let (told, shown) = not_there("7-pay", Path::new("/w/shop"), Some(&none(false)));
        let start = "The person has chosen the repository's sandbox for 7-pay, and shop has none. It hasn't started,";
        assert!(told.starts_with(start), "{told}");
        // Making one is the person's.
        assert!(!told.contains("sbx create"));
        assert_eq!(shown.title, "7-pay has not started");
        let command = "\n\n```\nsbx create --clone --name shop claude /w/shop\n```";
        assert!(shown.text.ends_with(command), "{}", shown.text);
        let (same, shown) = not_there("7-pay", Path::new("/w/shop"), Some(&none(true)));
        assert_eq!(same, told);
        let (how, command) = shown.text.split_once("\n\n").unwrap();
        assert!(how.ends_with(
            "none. Make one from its sbxenv.yaml in a terminal, approve what it asks for, sign in if it \
             asks you to, and then tell the orchestrator that it is ready."
        ));
        assert_eq!(command, "```\nsbx env run --clone /w/shop\n```");
        for fits in [Fits::NoClone("box".into()), Fits::Unsafe("box".into())] {
            let (_, shown) = not_there("7-pay", Path::new("/w/shop"), Some(&fits));
            assert!(shown.text.contains(" Remove it and make it again "));
            assert!(shown.text.ends_with(" what is only in it is lost."));
        }
        let (told, _) = not_there("7-pay", Path::new("/w/shop"), None);
        assert!(told.contains("for 7-pay, and Docker Sandboxes (sbx) isn't on this computer. It"));
    }

    #[test]
    fn which_of_a_plan_run_there() {
        let all = ["a#1", "a#2", "a#3"].map(String::from);
        let says = |there: &[String]| in_plan(there, all.len());
        assert_eq!(says(&[]), "");
        assert!(says(&all[..1]).contains(" that a#1 runs in "));
        assert!(says(&all[..2]).contains(" that a#1 and a#2 run in "));
        assert!(says(&all).contains(" that these deliveries run in "));
    }
}
