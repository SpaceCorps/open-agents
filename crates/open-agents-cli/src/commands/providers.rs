//! `open-agents providers list|show`.

use anyhow::Result;
use open_agents_core::providers::{
    build_spec, locate_provider, provider_command, provider_options, AgentLaunchConfig, Provider,
};

use super::parse_provider;
use crate::cli::ProvidersCommand;
use crate::context::Context;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderRow {
    id: &'static str,
    label: &'static str,
    command: String,
    installed: bool,
    path: Option<String>,
    install_hint: &'static str,
}

pub fn execute(context: &Context, command: ProvidersCommand) -> Result<()> {
    match command {
        ProvidersCommand::List => list(context),
        ProvidersCommand::Show { provider } => show(context, &provider),
    }
}

fn list(context: &Context) -> Result<()> {
    let rows: Vec<ProviderRow> = Provider::ALL
        .iter()
        .map(|&provider| {
            let path = locate_provider(provider);
            ProviderRow {
                id: provider.id(),
                label: provider.label(),
                command: provider_command(provider),
                installed: path.is_some(),
                path: path.map(|p| p.display().to_string()),
                install_hint: provider.install_hint(),
            }
        })
        .collect();

    context.emit(&rows, || {
        let width = rows.iter().map(|r| r.id.len()).max().unwrap_or(0);
        rows.iter()
            .map(|row| {
                let mark = if row.installed { "✓" } else { " " };
                let where_ = row
                    .path
                    .clone()
                    .unwrap_or_else(|| format!("not installed -- {}", row.install_hint));
                format!("{mark} {:width$}  {}", row.id, where_)
            })
            .collect::<Vec<_>>()
            .join("\n")
    })
}

fn show(context: &Context, name: &str) -> Result<()> {
    let provider = parse_provider(name)?;
    let option = provider_options()
        .into_iter()
        .find(|option| option.id == provider.id())
        .expect("every provider has a catalog row");
    let path = locate_provider(provider);

    // A representative spec, so `show` answers "what would you actually run?" -- which is the
    // question that matters when a provider misbehaves.
    let sample = build_spec(
        provider,
        &AgentLaunchConfig {
            prompt: "<prompt>".to_string(),
            working_directory: std::env::current_dir().unwrap_or_default(),
            permission_mode: Some("full-auto".to_string()),
            ..Default::default()
        },
    );
    // build_spec may have written a temp prompt file (antigravity does); nothing will run it.
    for path in &sample.temp_files {
        let _ = std::fs::remove_file(path);
    }

    let payload = serde_json::json!({
        "id": option.id,
        "label": option.label,
        "command": option.command,
        "installed": path.is_some(),
        "path": path.as_ref().map(|p| p.display().to_string()),
        "installHint": option.install_hint,
        "supportsEffort": option.supports_effort,
        "efforts": option.efforts,
        "models": option.models,
        "sampleCommand": sample.display_command(),
        "stdin": sample.redirect_stdin,
    });

    context.emit(&payload, || {
        let mut out = String::new();
        out.push_str(&format!("{} ({})\n", option.label, option.id));
        out.push_str(&format!(
            "  binary     {}\n",
            path.as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| format!("{} -- not installed", option.command))
        ));
        out.push_str(&format!("  install    {}\n", option.install_hint));
        let models = option
            .models
            .iter()
            .map(|m| m.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!("  models     {models}\n"));
        let efforts = if option.efforts.is_empty() {
            "(this provider ignores effort)".to_string()
        } else {
            option
                .efforts
                .iter()
                .map(|e| e.id.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push_str(&format!("  efforts    {efforts}\n"));
        out.push_str(&format!("  invocation {}\n", sample.display_command()));
        if sample.redirect_stdin {
            out.push_str("             (prompt is written to stdin)\n");
        }
        out
    })
}
