//! How a session reaches the hub's tools. What the tools are is in `tools`, and what they do in `hub`.
//!
//! An organization can have lists of the MCP servers that Claude Code may use. They count for a server at an address,
//! and not for one of the type `sdk`. So a session on this computer always goes over HTTP, where they hold. Only one in
//! a sandbox, which can't reach the computer's ports, has its tools over stdin and stdout.
use crate::place::Place;
use crate::tools::{Call, reply};
use hub_core::session::Role;
use serde_json::{Value, json};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reach {
    /// On 127.0.0.1, with the session's token.
    Http,
    /// As control requests, on the same lines as the rest of what Claude Code says.
    Stdio,
}

impl Reach {
    /// The only place where this is decided.
    pub fn of(place: Place, in_terminal: bool) -> Self {
        match place {
            // It can't be in a terminal yet (#176), and the token is no use there.
            Place::Sandbox(_) => Reach::Stdio,
            Place::AsInASandbox if !in_terminal => Reach::Stdio,
            Place::AsInASandbox | Place::ThisPc => Reach::Http,
        }
    }

    /// The MCP settings for one session's Claude Code.
    pub fn settings(self, port: u16, token: &str) -> Value {
        // Without `alwaysLoad` Claude Code hides the tools until the model searches for them.
        let hub = match self {
            Reach::Http => json!({"type":"http","alwaysLoad":true,
                "url":format!("http://127.0.0.1:{port}/mcp"),
                "headers":{"Authorization":format!("Bearer {token}")}}),
            Reach::Stdio => json!({"type":"sdk","name":"hub","alwaysLoad":true}),
        };
        json!({"mcpServers":{"hub":hub}})
    }
}

/// The answer to an MCP message that came as a control request, or `None` when it is for another server. Who is calling
/// is known from the process that it came from, so nothing in the message counts for that.
pub fn answer(
    request: &Value,
    role: Role,
    call: impl FnOnce(Call) -> Result<String, String>,
) -> Option<Value> {
    if request["server_name"] != "hub" {
        return None;
    }
    // Claude Code waits for an answer to a notification too, and gives up the tools without one.
    let message = reply(&request["message"], role, call);
    Some(message.map_or(json!({}), |m| json!({"mcp_response":m})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sandbox_goes_over_stdio() {
        for in_terminal in [false, true] {
            assert_eq!(Reach::of(Place::ThisPc, in_terminal), Reach::Http);
            let sandbox = Place::Sandbox("one".into());
            assert_eq!(Reach::of(sandbox, in_terminal), Reach::Stdio);
        }
        assert_eq!(Reach::of(Place::AsInASandbox, false), Reach::Stdio);
        // Nobody reads its stdout there.
        assert_eq!(Reach::of(Place::AsInASandbox, true), Reach::Http);
    }

    #[test]
    fn a_token_is_only_written_for_http() {
        let with = |r: Reach| r.settings(1, "secret").to_string();
        assert!(with(Reach::Http).contains("Bearer secret"));
        assert!(!with(Reach::Stdio).contains("secret"));
    }

    #[test]
    fn answers_mcp_messages() {
        let ask = |server: &str, message: Value| {
            let request = json!({"subtype":"mcp_message","server_name":server,"message":message});
            answer(&request, Role::Delivery, |c| Ok(c.tool))
        };
        let called = json!({"id":0,"method":"tools/call","params":{"name":"steps"}});
        let told = ask("hub", called.clone()).unwrap();
        assert_eq!(told["mcp_response"]["id"], 0);
        assert_eq!(
            told["mcp_response"]["result"]["content"][0]["text"],
            "steps"
        );
        let heard = ask("hub", json!({"method":"notifications/initialized"}));
        assert_eq!(heard, Some(json!({})));
        assert_eq!(ask("other", called), None);
    }
}
