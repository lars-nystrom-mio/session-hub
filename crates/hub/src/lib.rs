//! The hub owns the Claude Code sessions: it starts them, reads what they say and ends them.
mod archive;
pub mod client;
mod command;
pub mod hub;
mod job;
pub mod launch;
mod log;
mod process;
pub mod pulls;
pub mod roles;
mod secrets;
pub mod server;
pub mod slack;
pub mod store;
pub mod terminal;
mod timers;
mod tools;
pub mod worktree;
