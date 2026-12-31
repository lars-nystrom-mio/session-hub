//! Looks into the modules' `slots.slint` before it is built: which of the optional components it has, and that they leave
//! the mouse, the keys and the screen reader to the app. For build.rs, and for its test in tests/drawn.rs.
//!
//! Slint 1.19 can't make a part of the window ignore the mouse while it runs, so what could take something is refused here.
//! This reads the file with Slint's own compiler, which is a private API and may change in any version. If it stops
//! building, that is only noticed here and not in the modules.
use i_slint_compiler::CompilerConfiguration;
use i_slint_compiler::diagnostics::BuildDiagnostics;
use i_slint_compiler::element_type::ElementType;
use i_slint_compiler::expression_tree::Expression;
use i_slint_compiler::generator::OutputFormat;
use i_slint_compiler::object_tree::ElementRc;
use i_slint_compiler::source_path::SourcePath;
use i_slint_compiler::typeloader::TypeLoader;
use std::path::Path;
use std::pin::pin;
use std::task::{Context, Poll, Waker};

/// What only draws, arranges or counts time. Anything else is refused, also what a new version of Slint brings.
const DRAWS: [&str; 17] = [
    "Empty",
    "Rectangle",
    "Image",
    "Text",
    "Path",
    "MoveTo",
    "LineTo",
    "ArcTo",
    "CubicTo",
    "QuadraticTo",
    "Close",
    "Timer",
    "HorizontalLayout",
    "VerticalLayout",
    "GridLayout",
    "FlexboxLayout",
    "Row",
];

/// Which of the components in `names` the file exports, and what is wrong with them. A file that can't be read or has errors
/// counts as if it had none, since building it says what is wrong.
pub fn look_into<const N: usize>(
    file: &Path,
    names: [&'static str; N],
) -> (Vec<&'static str>, Vec<String>) {
    let mut errors = BuildDiagnostics::default();
    let mut config = CompilerConfiguration::new(OutputFormat::Interpreter);
    config.style = Some("fluent-dark".into());
    let folder = file.parent().unwrap().to_path_buf();
    config.library_paths = [("modules".to_string(), folder)].into();
    let mut loader = TypeLoader::new(config, &mut errors);
    let path = SourcePath::File(file.into());
    let text = std::fs::read_to_string(file).unwrap_or_default();
    now(loader.load_file(&path, text, false, &mut errors));
    let (mut has, mut wrong) = (vec![], vec![]);
    let Some(all) = loader.get_document(&path).filter(|_| !errors.has_errors()) else {
        return (has, wrong);
    };
    for name in names {
        let component = all.exports.iter().find(|(n, _)| **n == name);
        if let Some(component) = component.and_then(|(_, c)| c.as_ref().left()) {
            has.push(name);
            let mut found = vec![];
            check(&component.root_element, &mut found);
            let found = found.into_iter();
            wrong.extend(
                found.map(|w| format!("{name} in slots.slint {w}. See modules/README.md.")),
            );
        }
    }
    (has, wrong)
}

fn check(element: &ElementRc, wrong: &mut Vec<String>) {
    let e = element.borrow();
    match &e.base_type {
        ElementType::Component(c) => check(&c.root_element, wrong),
        ElementType::Builtin(b) if DRAWS.contains(&b.name.as_str()) => {}
        other => wrong.push(format!("can't have {other}")),
    }
    // The other accessible properties need a role. Slint gives a text and a picture one when they have none.
    let hidden = match e.binding("accessible-role") {
        Some(role) => matches!(&role.expression, Expression::EnumerationValue(v) if v.value == 0),
        None => !["Text", "Image"].contains(&e.base_type.to_string().as_str()),
    };
    if !hidden {
        let what = &e.base_type;
        wrong.push(format!("must have accessible-role: none in {what}"));
    }
    for child in &e.children {
        check(child, wrong);
    }
    if !e.match_elements.is_empty() {
        wrong.push("can't have match".into());
    }
}

/// Reading files waits for nothing, so there is no need for more than this.
fn now<T>(work: impl Future<Output = T>) -> T {
    let mut work = pin!(work);
    loop {
        if let Poll::Ready(done) = work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            return done;
        }
    }
}
