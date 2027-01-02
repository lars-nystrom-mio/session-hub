//! The hub with its tools over stdin and stdout, as sessions in a sandbox have them, for `tools/real`. With the path to
//! sbx in `TRY_SBX` and a name in `TRY_SANDBOX`, the sessions that an orchestrator starts run in that sandbox instead.
use hub::hub::{Config, Sandboxes};
use hub::sandbox::PATIENCE;
use hub::server::Server;
use std::path::PathBuf;

fn main() {
    // Never the person's own hub.
    let data = std::env::var_os("SESSION_HUB_DIR").expect("SESSION_HUB_DIR has to be set");
    let sandboxes = std::env::var("TRY_SANDBOX").ok().map(|name| Sandboxes {
        sbx: std::env::var_os("TRY_SBX")
            .expect("TRY_SBX has to be set")
            .into(),
        patience: PATIENCE,
        for_sessions: Some(name),
    });
    let in_one = sandboxes.is_some();
    let config = Config {
        data: PathBuf::from(data),
        claude: None,
        claude_config: None,
        program: None,
        sandboxes,
        idle: None,
        ask_pull: |_| Err("Nobody to ask.".into()),
        slack: Default::default(),
    };
    let server = match in_one {
        true => Server::start(config, "a try"),
        false => Server::start_as_in_a_sandbox(config, "a try"),
    };
    let server = server.expect("the hub starts");
    server.wait();
}
