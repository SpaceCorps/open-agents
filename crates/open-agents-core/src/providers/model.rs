//! Model-name normalisation.
//!
//! Users type `opus`, `claude-opus-5`, `anthropic/claude-opus-5` and `default` interchangeably.
//! Each CLI accepts a different subset, so the name has to be rewritten per provider rather than
//! passed through.

/// The literal a user types to mean "whatever this agent picks on its own".
pub const DEFAULT_MODEL: &str = "default";

fn is_unset(model: &str) -> bool {
    let trimmed = model.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case(DEFAULT_MODEL)
}

/// Claude Code accepts its own short aliases, so anything recognisably Anthropic collapses onto
/// one, and everything else is passed through untouched for forward compatibility with models
/// released after this build.
pub fn normalize_claude_model(model: &str) -> String {
    let lower = model.trim().to_ascii_lowercase();
    if lower.is_empty() || lower == DEFAULT_MODEL || lower.contains("opus") {
        return "opus".to_string();
    }
    if lower.contains("sonnet") {
        return "sonnet".to_string();
    }
    if lower.contains("haiku") {
        return "haiku".to_string();
    }
    model.trim().to_string()
}

/// OpenCode (and everything routed through it) addresses models as `provider/model`.
///
/// `base_url` decides what an unqualified or absent model means, because the same CLI is pointed at
/// Anthropic, Google and arbitrary OpenAI-compatible gateways.
pub fn qualify_model(model: &str, base_url: Option<&str>) -> String {
    if is_unset(model) {
        return default_for_base(base_url).to_string();
    }
    let model = model.trim();
    if model.contains('/') {
        return model.to_string();
    }
    let lower = model.to_ascii_lowercase();
    let anthropic = lower.starts_with("claude-")
        || lower.starts_with("anthropic.")
        || lower.contains("opus")
        || lower.contains("sonnet")
        || lower.contains("haiku");
    if anthropic {
        return format!("anthropic/{model}");
    }
    let openai = lower.starts_with("gpt-")
        || lower.starts_with("o1")
        || lower.starts_with("o3")
        || lower.starts_with("o4-")
        || lower.contains("codex")
        || lower.starts_with("chatgpt");
    if openai {
        return format!("openai/{model}");
    }
    if lower.starts_with("gemini-") || lower.starts_with("google.") {
        // A gateway that speaks the Anthropic wire format still routes Gemini under `google/`;
        // only a native Anthropic endpoint would not, and that endpoint has no Gemini models.
        return format!("google/{model}");
    }
    format!("openai/{model}")
}

fn default_for_base(base_url: Option<&str>) -> &'static str {
    let base = base_url.unwrap_or("").to_ascii_lowercase();
    if base.contains("api.anthropic.com") {
        "anthropic/claude-sonnet-5"
    } else if base.contains("generativelanguage.googleapis.com") || base.contains("google") {
        "google/gemini-3.7-flash"
    } else if base.is_empty() {
        "anthropic/claude-sonnet-5"
    } else {
        "openai/gpt-5.6-terra"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_aliases_collapse_and_unknown_models_pass_through() {
        assert_eq!(normalize_claude_model("claude-opus-5"), "opus");
        assert_eq!(normalize_claude_model("Sonnet"), "sonnet");
        assert_eq!(normalize_claude_model("default"), "opus");
        assert_eq!(
            normalize_claude_model("some-future-model"),
            "some-future-model"
        );
    }

    #[test]
    fn qualify_respects_an_already_qualified_model() {
        assert_eq!(
            qualify_model("anthropic/claude-opus-5", None),
            "anthropic/claude-opus-5"
        );
    }

    #[test]
    fn qualify_infers_the_vendor_from_the_model_name() {
        assert_eq!(
            qualify_model("claude-opus-5", None),
            "anthropic/claude-opus-5"
        );
        assert_eq!(qualify_model("gpt-5.6-terra", None), "openai/gpt-5.6-terra");
        assert_eq!(
            qualify_model("gemini-3.7-flash", None),
            "google/gemini-3.7-flash"
        );
    }

    #[test]
    fn qualify_falls_back_on_the_endpoint_when_no_model_is_given() {
        assert_eq!(
            qualify_model("default", Some("https://api.anthropic.com")),
            "anthropic/claude-sonnet-5"
        );
        assert_eq!(
            qualify_model("", Some("https://gateway.example/v1")),
            "openai/gpt-5.6-terra"
        );
    }
}
