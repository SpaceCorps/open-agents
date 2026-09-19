//! `open-agents doctor` — everything that has to be true before a run can work.

use std::process::ExitCode;

use anyhow::Result;
use open_agents_core::providers::{locate_provider, provider_command, Provider};
use open_agents_core::runs::RunStore;

use crate::context::Context;

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct Check {
    name: String,
    ok: bool,
    detail: String,
}

pub fn execute(context: &Context) -> Result<ExitCode> {
    let mut checks = Vec::new();

    let home = context.home.path().to_path_buf();
    checks.push(match context.home.ensure() {
        Ok(()) => Check {
            name: "home".into(),
            ok: true,
            detail: home.display().to_string(),
        },
        Err(error) => Check {
            name: "home".into(),
            ok: false,
            detail: error.to_string(),
        },
    });

    let database = context.home.database_path();
    checks.push(match RunStore::open(&database) {
        Ok(store) => {
            let count = store.list(None, usize::MAX).map(|r| r.len()).unwrap_or(0);
            Check {
                name: "database".into(),
                ok: true,
                detail: format!(
                    "{} ({count} run{})",
                    database.display(),
                    if count == 1 { "" } else { "s" }
                ),
            }
        }
        Err(error) => Check {
            name: "database".into(),
            ok: false,
            detail: format!("{}: {error}", database.display()),
        },
    });

    let promptwares = open_agents_core::promptware::list(&context.home)
        .map(|found| found.len())
        .unwrap_or(0);
    checks.push(Check {
        name: "promptwares".into(),
        ok: true,
        detail: format!("{promptwares} in {}", context.home.agents_dir().display()),
    });

    let mut installed = 0;
    for &provider in Provider::ALL.iter() {
        let path = locate_provider(provider);
        installed += usize::from(path.is_some());
        checks.push(Check {
            name: format!("provider:{}", provider.id()),
            // A provider that is not installed is not a failure -- nobody has all seven. The
            // aggregate check below is the one that can fail.
            ok: true,
            detail: match path {
                Some(path) => path.display().to_string(),
                None => format!(
                    "not installed ({} not on PATH) -- {}",
                    provider_command(provider),
                    provider.install_hint()
                ),
            },
        });
    }

    let any_provider = installed > 0;
    checks.push(Check {
        name: "providers".into(),
        ok: any_provider,
        detail: if any_provider {
            format!("{installed} of {} installed", Provider::ALL.len())
        } else {
            "no agent CLI is installed; nothing can run until one is".into()
        },
    });

    let healthy = checks.iter().all(|check| check.ok);
    context.emit(&checks, || {
        checks
            .iter()
            .map(|check| {
                let mark = if check.ok { "✓" } else { "✗" };
                format!("{mark} {:<20} {}", check.name, check.detail)
            })
            .collect::<Vec<_>>()
            .join("\n")
    })?;

    Ok(if healthy {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
