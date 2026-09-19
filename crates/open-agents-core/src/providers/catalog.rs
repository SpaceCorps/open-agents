//! What the interactive pickers offer.
//!
//! The catalog is advertising, not enforcement: a model absent from this list still works if the
//! user names it explicitly. Its job is to make `open-agents agents` and the interactive picker
//! show something sensible without a network round-trip.

use super::Provider;

/// The synthetic entry meaning "let the agent decide".
pub const DEFAULT_OPTION: &str = "default";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EffortOption {
    pub id: String,
    pub display_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderOption {
    pub id: String,
    pub label: String,
    pub command: String,
    pub install_hint: String,
    pub models: Vec<ModelOption>,
    pub supports_effort: bool,
    pub efforts: Vec<EffortOption>,
}

pub fn effort_label(effort: &str) -> &'static str {
    match effort {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "xhigh" => "Extra High",
        "max" => "Max",
        _ => "Default",
    }
}

fn suggested_models(provider: Provider) -> &'static [&'static str] {
    match provider {
        Provider::Claude => &["claude-opus-5", "claude-sonnet-5", "claude-haiku-4-5"],
        Provider::Codex => &["gpt-5.6-sol", "gpt-5.6-terra", "gpt-5.6-luna", "o3"],
        Provider::Gemini => &["gemini-3.7-flash", "gemini-3.1-pro"],
        Provider::Antigravity => &["gemini-3.7-flash", "claude-sonnet-5"],
        Provider::OpenCode | Provider::Proxy => &[
            "anthropic/claude-opus-5",
            "anthropic/claude-sonnet-5",
            "openai/gpt-5.6-terra",
            "google/gemini-3.7-flash",
        ],
        // Copilot chooses from whatever the account is entitled to; enumerating it here would go
        // stale the moment GitHub changes a plan.
        Provider::Copilot => &[],
    }
}

fn model_options(provider: Provider) -> Vec<ModelOption> {
    std::iter::once(ModelOption {
        id: DEFAULT_OPTION.to_string(),
        display_name: "Default".to_string(),
    })
    .chain(suggested_models(provider).iter().map(|id| ModelOption {
        id: (*id).to_string(),
        display_name: (*id).to_string(),
    }))
    .collect()
}

fn effort_options(provider: Provider) -> Vec<EffortOption> {
    if !provider.supports_effort() {
        return Vec::new();
    }
    std::iter::once(EffortOption {
        id: DEFAULT_OPTION.to_string(),
        display_name: "Default".to_string(),
    })
    .chain(provider.efforts().iter().map(|id| EffortOption {
        id: (*id).to_string(),
        display_name: effort_label(id).to_string(),
    }))
    .collect()
}

/// Every provider, in picker order.
pub fn provider_options() -> Vec<ProviderOption> {
    Provider::ALL
        .iter()
        .map(|provider| ProviderOption {
            id: provider.id().to_string(),
            label: provider.label().to_string(),
            command: super::provider_command(*provider),
            install_hint: provider.install_hint().to_string(),
            models: model_options(*provider),
            supports_effort: provider.supports_effort(),
            efforts: effort_options(*provider),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_is_offered_and_gemini_hides_its_effort_picker() {
        let options = provider_options();
        assert_eq!(options.len(), Provider::ALL.len());
        let gemini = options.iter().find(|o| o.id == "gemini").unwrap();
        assert!(gemini.efforts.is_empty());
        assert!(!gemini.supports_effort);
    }

    #[test]
    fn model_and_effort_lists_lead_with_default() {
        for option in provider_options() {
            assert_eq!(option.models[0].id, DEFAULT_OPTION);
            if option.supports_effort {
                assert_eq!(option.efforts[0].id, DEFAULT_OPTION);
            }
        }
    }
}
