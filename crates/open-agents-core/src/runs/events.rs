//! Recognising the one event that says an agent is finished.
//!
//! Every supported CLI streams newline-delimited JSON, but they disagree about the shape. Claude
//! and Gemini emit `{"type":"result",...}`; Codex emits `{"type":"turn.completed",...}`; some
//! builds key the discriminator `kind` instead of `type`, and the success and exit-code fields come
//! in both snake_case and camelCase. Waiting for the process to exit instead would work, except
//! that several of these CLIs sit for tens of seconds after their final answer flushing telemetry.

/// The agent's own verdict on the run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalResult {
    pub is_success: bool,
    pub exit_code: Option<i32>,
}

/// Parse one output line, returning `Some` only for a terminal result event.
pub fn parse_terminal_result(line: &str) -> Option<TerminalResult> {
    let trimmed = line.trim();
    // Cheap rejection: the vast majority of lines are prose or non-terminal events.
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let object = value.as_object()?;

    let discriminator = object
        .get("type")
        .or_else(|| object.get("kind"))
        .and_then(|v| v.as_str())
        .unwrap_or_default();
    if !matches!(discriminator, "result" | "turn.completed") {
        return None;
    }

    let flag = |name: &str, alt: &str| {
        object
            .get(name)
            .or_else(|| object.get(alt))
            .and_then(|v| v.as_bool())
    };

    let errored = flag("is_error", "isError").unwrap_or(false)
        || object.get("error").is_some_and(|v| !v.is_null());
    // An explicit success flag beats an inferred one: a provider that says `is_error: true` and
    // `is_success: true` in the same object is reporting a recovered error, not a failure.
    let is_success = flag("is_success", "isSuccess").unwrap_or(!errored);

    let exit_code = object
        .get("exit_code")
        .or_else(|| object.get("exitCode"))
        .and_then(|v| v.as_i64())
        .map(|code| code as i32);

    Some(TerminalResult {
        is_success,
        exit_code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_output_and_non_terminal_events_are_ignored() {
        assert!(parse_terminal_result("Thinking about it...").is_none());
        assert!(parse_terminal_result(r#"{"type":"assistant","text":"hi"}"#).is_none());
        assert!(parse_terminal_result("{not json}").is_none());
    }

    #[test]
    fn both_discriminator_keys_and_both_casings_are_understood() {
        assert_eq!(
            parse_terminal_result(r#"{"type":"result","is_error":false,"exit_code":0}"#),
            Some(TerminalResult {
                is_success: true,
                exit_code: Some(0)
            })
        );
        assert_eq!(
            parse_terminal_result(r#"{"kind":"result","isError":true,"exitCode":2}"#),
            Some(TerminalResult {
                is_success: false,
                exit_code: Some(2)
            })
        );
        assert_eq!(
            parse_terminal_result(r#"{"type":"turn.completed"}"#),
            Some(TerminalResult {
                is_success: true,
                exit_code: None
            })
        );
    }

    #[test]
    fn a_non_null_error_field_marks_failure_and_an_explicit_success_flag_overrides() {
        assert!(
            !parse_terminal_result(r#"{"type":"result","error":"boom"}"#)
                .unwrap()
                .is_success
        );
        assert!(
            parse_terminal_result(r#"{"type":"result","error":null}"#)
                .unwrap()
                .is_success
        );
        assert!(
            parse_terminal_result(r#"{"type":"result","is_error":true,"is_success":true}"#)
                .unwrap()
                .is_success
        );
    }
}
