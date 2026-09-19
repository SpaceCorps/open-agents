//! `open-agents config get|set|path`.

use anyhow::Result;

use crate::cli::ConfigCommand;
use crate::context::Context;

pub fn execute(context: &Context, command: ConfigCommand) -> Result<()> {
    match command {
        ConfigCommand::Path => {
            let path = context.home.config_path();
            context.emit(&serde_json::json!({ "path": path }), || {
                path.display().to_string()
            })
        }

        ConfigCommand::Get { key: Some(key) } => {
            let value = context.config.get(&key)?;
            context.emit(&serde_json::json!({ &key: value }), || {
                value.clone().unwrap_or_default()
            })
        }

        ConfigCommand::Get { key: None } => context.emit(&context.config, || {
            serde_yaml::to_string(&context.config).unwrap_or_default()
        }),

        ConfigCommand::Set { key, value } => {
            let mut config = context.config.clone();
            config.set(&key, &value)?;
            context.ensure_home()?;
            let path = context.home.config_path();
            config.save(&path)?;
            let stored = config.get(&key)?;
            context.emit(&serde_json::json!({ &key: stored, "path": path }), || {
                format!(
                    "{key} = {}",
                    stored.clone().unwrap_or_else(|| "(unset)".into())
                )
            })
        }
    }
}
