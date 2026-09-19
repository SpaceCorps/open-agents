//! Turning a string the user typed into the thing it names.

use anyhow::{Context as _, Result};
use open_agents_core::promptware::Promptware;
use open_agents_core::providers::Provider;

use crate::context::Context;

/// Parse a provider id or alias, listing the valid ones when it is not one.
pub fn parse_provider(raw: &str) -> Result<Provider> {
    raw.parse::<Provider>().with_context(|| {
        let known = Provider::ALL
            .iter()
            .map(|p| p.id())
            .collect::<Vec<_>>()
            .join(", ");
        format!("known providers: {known}")
    })
}

/// Open a promptware by name, suggesting the close ones when the name is wrong.
///
/// A typo here is common and the failure is otherwise opaque: the promptware lives in a directory
/// the user has probably never looked at.
pub fn open_promptware(context: &Context, name: &str) -> Result<Promptware> {
    match Promptware::open(&context.home, name) {
        Ok(promptware) => Ok(promptware),
        // A bundled name that has never been materialised: write it out and carry on, rather than
        // telling the user that a promptware their own `--help` advertises does not exist.
        Err(_) if crate::bundled::names().contains(&name) => {
            context.ensure_home()?;
            crate::bundled::install_one(&context.home, name)?;
            Ok(Promptware::open(&context.home, name)?)
        }
        Err(error) => {
            let available = open_agents_core::promptware::list(&context.home)
                .map(|found| {
                    found
                        .into_iter()
                        .map(|p| p.name)
                        .collect::<Vec<_>>()
                        .join(", ")
                })
                .unwrap_or_default();
            if available.is_empty() {
                Err(anyhow::Error::new(error).context(
                    "no promptwares exist yet -- create one with `open-agents promptware new <NAME>`",
                ))
            } else {
                Err(anyhow::Error::new(error).context(format!("available: {available}")))
            }
        }
    }
}
