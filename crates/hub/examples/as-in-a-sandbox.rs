//! The hub with its tools over stdin and stdout, as sessions in a sandbox have them, for `tools/real`.
use hub::hub::Config;
use hub::server::Server;
use std::path::PathBuf;

fn main() {
    // Never the person's own hub.
    let data = std::env::var_os("SESSION_HUB_DIR").expect("SESSION_HUB_DIR has to be set");
    let config = Config {
        data: PathBuf::from(data),
        claude: None,
        claude_config: None,
        program: None,
        sandboxes: None,
        idle: None,
        ask_pull: |_| Err("Nobody to ask.".into()),
        slack: Default::default(),
    };
    let server = Server::start_as_in_a_sandbox(config, "a try").expect("the hub starts");
    server.wait();
}
