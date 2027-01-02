//! Why something failed, in words that are the app's own. Claude Code puts labels on its errors, and only those and the
//! status are read here, never the text. What isn't known here becomes `unknown`, so nothing of Claude Code's is kept.
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The plan is used up, or there were too many requests.
    Limit,
    /// Anthropic had too much to do.
    Overloaded,
    /// Another fault at Anthropic.
    Service,
    /// The API couldn't be reached, or didn't answer in time.
    Connection,
    /// Claude Code isn't signed in, or may not do this.
    SignIn,
    /// Something about payment.
    Billing,
    /// There is no such model, or the account can't use it.
    Model,
    /// The conversation, something in it or the answer was too long.
    Size,
    /// The API refused the request for another reason.
    Request,
    /// Claude Code couldn't go on with the conversation.
    Resume,
    /// Claude Code ended by itself.
    Ended,
    /// The app ended Claude Code, which was stuck or wrote more than the app takes.
    Killed,
    /// The hub ended too many times in the middle of the turn.
    Restarts,
    /// The session's folder is gone.
    Folder,
    /// Claude Code isn't there.
    Program,
    /// Git made no worktree.
    Worktree,
    /// Claude Code couldn't be started for another reason.
    Start,
    Unknown,
}

impl Failure {
    pub fn word(self) -> &'static str {
        match self {
            Failure::Limit => "limit",
            Failure::Overloaded => "overloaded",
            Failure::Service => "service",
            Failure::Connection => "connection",
            Failure::SignIn => "sign-in",
            Failure::Billing => "billing",
            Failure::Model => "model",
            Failure::Size => "size",
            Failure::Request => "request",
            Failure::Resume => "resume",
            Failure::Ended => "ended",
            Failure::Killed => "killed",
            Failure::Restarts => "restarts",
            Failure::Folder => "folder",
            Failure::Program => "program",
            Failure::Worktree => "worktree",
            Failure::Start => "start",
            Failure::Unknown => "unknown",
        }
    }

    /// From the line that Claude Code writes when the API has refused a request. It says more than the turn's result.
    pub fn in_line(line: &Value) -> Option<Failure> {
        let own = line["parent_tool_use_id"].is_null();
        (own && line["is_api_error_message"] == true)
            .then(|| labelled(line))
            .flatten()
    }

    /// Of a turn, from its result. `line` is what a line in it said, and `began` is false when there was no turn.
    pub fn of_turn(result: &Value, line: Option<Failure>, began: bool) -> Failure {
        if let Some("prompt_too_long" | "blocking_limit") = result["terminal_reason"].as_str() {
            return Failure::Size;
        }
        let resume = !began && result["subtype"] == "error_during_execution";
        let resume = resume.then_some(Failure::Resume);
        let known = line.or_else(|| labelled(result)).or(resume);
        known.unwrap_or(Failure::Unknown)
    }
}

fn labelled(v: &Value) -> Option<Failure> {
    let label = v["error"].as_str().unwrap_or("");
    Some(match (v["api_error"].as_str().unwrap_or(""), label) {
        ("connection_failed" | "request_timeout", _) => Failure::Connection,
        ("request_too_large", _) | (_, "max_output_tokens") => Failure::Size,
        (_, "authentication_failed" | "oauth_org_not_allowed") => Failure::SignIn,
        (_, "billing_error") => Failure::Billing,
        (_, "model_not_found") => Failure::Model,
        (_, "rate_limit") => Failure::Limit,
        (_, "overloaded") => Failure::Overloaded,
        _ => match v["api_error_status"].as_u64() {
            Some(401 | 403) => Failure::SignIn,
            Some(402) => Failure::Billing,
            Some(413) => Failure::Size,
            Some(429) => Failure::Limit,
            Some(529) => Failure::Overloaded,
            Some(500..600) => Failure::Service,
            Some(400..500) => Failure::Request,
            _ if label == "server_error" => Failure::Service,
            _ if label == "invalid_request" => Failure::Request,
            _ => return None,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What Claude Code 2.1.358 gave when a made-up model refused it: the line, and the reason in the result.
    #[test]
    fn a_cause_is_read_from_claude_codes_labels() {
        for (error, api_error, status, reason, wanted) in [
            ("authentication_failed", "", 401, "api_error", "sign-in"),
            (
                "authentication_failed",
                "no_credential",
                0,
                "api_error",
                "sign-in",
            ),
            (
                "authentication_failed",
                "request_forbidden",
                403,
                "api_error",
                "sign-in",
            ),
            ("rate_limit", "", 429, "api_error", "limit"),
            ("server_error", "", 529, "api_error", "overloaded"),
            ("server_error", "", 500, "api_error", "service"),
            (
                "server_error",
                "connection_failed",
                0,
                "api_error",
                "connection",
            ),
            (
                "server_error",
                "request_timeout",
                0,
                "api_error",
                "connection",
            ),
            ("unknown", "", 400, "api_error", "request"),
            ("invalid_request", "", 400, "prompt_too_long", "size"),
            (
                "invalid_request",
                "request_too_large",
                413,
                "image_error",
                "size",
            ),
            ("model_not_found", "", 404, "api_error", "model"),
            ("billing_error", "", 400, "api_error", "billing"),
            // Not seen.
            ("something new", "something else", 0, "api_error", "unknown"),
        ] {
            let status = Some(status).filter(|s| *s > 0);
            let line = json!({"type":"assistant","is_api_error_message":true,"parent_tool_use_id":null,
                "error":error,"api_error":api_error,"api_error_status":status});
            let result = json!({"type":"result","subtype":"success","is_error":true,"terminal_reason":reason,
                "api_error_status":status});
            let found = Failure::of_turn(&result, Failure::in_line(&line), true);
            assert_eq!(found.word(), wanted, "{error} {api_error}");
        }
    }

    #[test]
    fn without_a_line_the_result_has_to_do() {
        let failed = |began| {
            let v = json!({"subtype":"error_during_execution","is_error":true,"errors":["No conversation found"]});
            Failure::of_turn(&v, None, began)
        };
        assert_eq!(failed(false), Failure::Resume);
        assert_eq!(failed(true), Failure::Unknown);
        let v = json!({"subtype":"success","is_error":true,"api_error_status":529});
        assert_eq!(Failure::of_turn(&v, None, true), Failure::Overloaded);
        // An agent in the session can fail without the turn doing so.
        let agents =
            json!({"is_api_error_message":true,"parent_tool_use_id":"t","error":"rate_limit"});
        assert_eq!(Failure::in_line(&agents), None);
    }
}
