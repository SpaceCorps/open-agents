//! `open-agents models list`.

use anyhow::Result;
use open_agents_core::providers::provider_options;

use super::parse_provider;
use crate::cli::ModelsCommand;
use crate::context::Context;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ModelRow {
    provider: String,
    id: String,
    display_name: String,
}

pub fn execute(context: &Context, command: ModelsCommand) -> Result<()> {
    let ModelsCommand::List { provider } = command;
    let wanted = provider.as_deref().map(parse_provider).transpose()?;

    let rows: Vec<ModelRow> = provider_options()
        .into_iter()
        .filter(|option| wanted.is_none_or(|p| p.id() == option.id))
        .flat_map(|option| {
            option.models.into_iter().map(move |model| ModelRow {
                provider: option.id.clone(),
                id: model.id,
                display_name: model.display_name,
            })
        })
        .collect();

    context.emit(&rows, || {
        // The catalog is a suggestion list, not a whitelist -- say so, because a model missing
        // from it still works and people assume otherwise.
        let mut out = rows
            .iter()
            .map(|row| format!("{:<12} {}", row.provider, row.id))
            .collect::<Vec<_>>()
            .join("\n");
        out.push_str(
            "\n\nAny model the provider accepts works; this list is only what it advertises.",
        );
        out
    })
}
