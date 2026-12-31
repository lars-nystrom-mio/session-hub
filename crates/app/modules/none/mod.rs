//! What is built in without the folder `own`: nothing.
use crate::App;
use crate::modules::Module;
use std::path::Path;

pub fn all(_: &App, _: &Path, _: &dyn Fn(&str) -> bool) -> Vec<Box<dyn Module>> {
    vec![]
}
