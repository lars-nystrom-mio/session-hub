//! The hub owns the Claude Code sessions: it starts them, reads what they say and ends them.
mod archive;
pub mod client;
mod command;
pub mod figures;
pub mod hub;
mod job;
mod known;
pub mod launch;
mod log;
mod not_there;
mod place;
pub mod process;
pub mod pulls;
mod reach;
pub mod roles;
pub mod sandbox;
mod secrets;
pub mod server;
pub mod slack;
#[cfg(windows)]
mod spare;
pub mod store;
pub mod terminal;
mod timers;
mod tools;
mod used;
mod wording;
pub mod worktree;
