//! Slack's Web API.
use serde_json::Value;
use std::time::Duration;
use ureq::Agent;
use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

/// A window waits ten seconds for an answer.
const PATIENCE: Duration = Duration::from_secs(8);

#[derive(Clone)]
pub struct Api {
    agent: Agent,
    base: String,
}

/// What went wrong, in words for the person.
#[derive(Debug)]
pub struct Trouble {
    pub text: String,
    /// It has nothing to do with this message, so the same one can work later.
    pub passes: bool,
}

impl From<&str> for Trouble {
    fn from(text: &str) -> Self {
        Trouble {
            text: text.into(),
            passes: true,
        }
    }
}

impl Api {
    pub fn new(base: &str) -> Self {
        let tls = TlsConfig::builder()
            .provider(TlsProvider::NativeTls)
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let config = Agent::config_builder()
            .tls_config(tls)
            .timeout_global(Some(PATIENCE))
            .http_status_as_error(false)
            .max_redirects(0)
            .user_agent("session-hub")
            .build();
        Api {
            agent: config.into(),
            base: base.into(),
        }
    }

    pub fn post(&self, method: &str, key: &str, what: &Value) -> Result<Value, Trouble> {
        let sent = self
            .agent
            .post(format!("{}/{method}", self.base))
            .header("Authorization", format!("Bearer {key}"))
            .content_type("application/json; charset=utf-8")
            .send(what.to_string());
        // The error may have the address in it, but never the key. The person gets neither.
        let mut answer = sent.map_err(|_| Trouble::from("Slack can't be reached from this PC."))?;
        if answer.status() == 429 {
            return Err("Slack asks the app to wait a little.".into());
        }
        let answer: Value = answer
            .body_mut()
            .read_json()
            .map_err(|_| Trouble::from("Something else than Slack answered."))?;
        if answer["ok"] == true {
            return Ok(answer);
        }
        Err(in_words(answer["error"].as_str().unwrap_or("no reason")))
    }
}

fn in_words(error: &str) -> Trouble {
    let text = match error {
        "invalid_auth" | "not_authed" | "token_revoked" | "token_expired" | "account_inactive" => {
            "Slack doesn't accept the token.".into()
        }
        "not_allowed_token_type" => "That is the wrong kind of token.".into(),
        "missing_scope" => {
            "The Slack app lacks a right: chat:write for the bot, connections:write for the app-level token."
                .into()
        }
        "channel_not_found" | "user_not_found" => {
            "Slack doesn't know that member ID in the app's workspace.".into()
        }
        "messages_tab_disabled" => {
            "Turn on the Messages tab under App Home in the Slack app's settings.".into()
        }
        // It comes from outside, so only what looks like one of Slack's words.
        e if e.len() < 60 && e.bytes().all(|b| b.is_ascii_lowercase() || b == b'_') => {
            format!("Slack said no: {e}")
        }
        _ => "Slack said no.".into(),
    };
    let about_the_message = [
        "message_not_found",
        "cant_update_message",
        "edit_window_closed",
        "invalid_blocks",
        "invalid_blocks_format",
        "msg_blocks_too_long",
        "msg_too_long",
    ];
    Trouble {
        text,
        passes: !about_the_message.contains(&error),
    }
}
