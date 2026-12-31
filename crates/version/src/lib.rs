//! Which commit the program was built from.

/// `c3f822c 1798683259`, with ` changed` after it when something wasn't committed. `0.1.0` when it was built without git.
/// Hubs from before this crate say `0.1.0` too.
pub const VERSION: &str = env!("SESSION_HUB_VERSION");
