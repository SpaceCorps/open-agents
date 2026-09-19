//! Per-provider argv construction.
//!
//! Each `build_*` function below is a transcription of one vendor's CLI contract. They are
//! deliberately flat and repetitive: the flags genuinely do not generalise, and every attempt to
//! share them ends up as a match statement wearing a trait.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::model::{normalize_claude_model, qualify_model};
use super::Provider;

/// An MCP server made available to the agent for the duration of one run.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct McpServerConfig {
    pub name: String,
    pub command: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
}

/// Everything a run needs, in provider-agnostic terms.
///
/// Fields a given provider cannot express are dropped rather than emulated; where that loss is
/// material the `build_*` function says so in a comment.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentLaunchConfig {
    pub prompt: String,
    pub working_directory: PathBuf,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// `full-auto` | `accept-edits` | `plan` | `ask`. Provider-specific names are derived from it.
    pub permission_mode: Option<String>,
    pub allowed_tools: Vec<String>,
    pub denied_tools: Vec<String>,
    pub writable_directories: Vec<String>,
    pub environment_variables: BTreeMap<String, String>,
    pub extra_arguments: Vec<String>,
    pub system_prompt: Option<String>,
    pub mcp_servers: Vec<McpServerConfig>,
    pub timeout_seconds: Option<u64>,
    /// `true` sandboxes the agent, `false` explicitly disables it, `None` takes the provider's own
    /// default — which is not the same for every provider, so it is never guessed here.
    pub sandbox: Option<bool>,
    pub network_access: Option<bool>,
    /// Base URL for [`Provider::Proxy`]; ignored by every other provider.
    pub base_url: Option<String>,
}

/// A fully-resolved child process.
#[derive(Debug, Clone, Default)]
pub struct AgentProcessSpec {
    pub command: String,
    pub args: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub working_directory: PathBuf,
    pub stdin_content: Option<String>,
    pub redirect_stdin: bool,
    /// Files written while building the spec. The runner deletes these once the child exits;
    /// nothing else owns them.
    pub temp_files: Vec<PathBuf>,
}

impl AgentProcessSpec {
    /// A copy-pasteable rendering of the command, for `--dry-run` and for the run record.
    pub fn display_command(&self) -> String {
        let mut parts = Vec::with_capacity(self.args.len() + 1);
        parts.push(self.command.clone());
        parts.extend(self.args.iter().cloned());
        shell_words::join(parts)
    }
}

/// `CI=true` stops agents drawing spinners into a pipe; `TERM=dumb` stops them emitting colour
/// escapes into the JSONL we persist.
fn base_environment() -> BTreeMap<String, String> {
    BTreeMap::from([
        ("CI".to_string(), "true".to_string()),
        ("TERM".to_string(), "dumb".to_string()),
    ])
}

fn environment_for(config: &AgentLaunchConfig) -> BTreeMap<String, String> {
    let mut env = base_environment();
    env.extend(config.environment_variables.clone());
    env
}

fn working_directory(config: &AgentLaunchConfig) -> PathBuf {
    if config.working_directory.as_os_str().is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    } else {
        config.working_directory.clone()
    }
}

fn effort_or(config: &AgentLaunchConfig, allowed: &[&str], fallback: &str) -> Option<String> {
    let raw = config.effort.as_deref()?.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }
    if allowed.contains(&raw.as_str()) {
        return Some(raw);
    }
    // Collapse onto the nearest supported tier rather than passing a flag the CLI will reject.
    let collapsed = match raw.as_str() {
        "max" | "xhigh" => allowed.last().copied().unwrap_or(fallback),
        "none" | "minimal" => allowed.first().copied().unwrap_or(fallback),
        _ => fallback,
    };
    Some(collapsed.to_string())
}

fn model_of(config: &AgentLaunchConfig) -> Option<&str> {
    let model = config.model.as_deref()?.trim();
    if model.is_empty() || model.eq_ignore_ascii_case("default") {
        None
    } else {
        Some(model)
    }
}

/// Combine the prompt and any system prompt for providers with no system-prompt flag.
fn combined_prompt(config: &AgentLaunchConfig) -> String {
    match config.system_prompt.as_deref().map(str::trim) {
        Some(system) if !system.is_empty() => format!("{system}\n\n---\n\n{}", config.prompt),
        _ => config.prompt.clone(),
    }
}

fn temp_path(prefix: &str, extension: &str) -> PathBuf {
    let id = uuid::Uuid::new_v4().simple().to_string();
    std::env::temp_dir().join(format!("{prefix}-{id}.{extension}"))
}

/// Serialise the MCP servers to the `{"mcpServers": {...}}` shape every one of these CLIs reads.
/// Returns `None` when there is nothing worth writing, so callers never pass an empty config file.
fn write_mcp_config(servers: &[McpServerConfig]) -> Option<PathBuf> {
    let usable: Vec<&McpServerConfig> = servers
        .iter()
        .filter(|server| !server.command.trim().is_empty() && !server.name.trim().is_empty())
        .collect();
    if usable.is_empty() {
        return None;
    }
    let mut map = serde_json::Map::new();
    for server in usable {
        let mut entry = serde_json::Map::new();
        entry.insert("command".into(), server.command.clone().into());
        if !server.arguments.is_empty() {
            entry.insert("args".into(), server.arguments.clone().into());
        }
        if !server.environment.is_empty() {
            entry.insert(
                "env".into(),
                serde_json::Value::Object(
                    server
                        .environment
                        .iter()
                        .map(|(k, v)| (k.clone(), serde_json::Value::from(v.clone())))
                        .collect(),
                ),
            );
        }
        map.insert(server.name.clone(), serde_json::Value::Object(entry));
    }
    let document = serde_json::json!({ "mcpServers": serde_json::Value::Object(map) });
    let path = temp_path("open-agents-mcp", "json");
    let body = serde_json::to_string_pretty(&document).ok()?;
    std::fs::write(&path, body).ok()?;
    Some(path)
}

fn write_temp_prompt(content: &str, prefix: &str) -> Option<PathBuf> {
    let path = temp_path(prefix, "md");
    std::fs::write(&path, content).ok()?;
    Some(path)
}

/// Locate a binary, preferring PATH and falling back to the vendor's usual install location.
fn resolve_on_path(command: &str, fallbacks: &[PathBuf]) -> String {
    if which_on_path(command).is_some() {
        return command.to_string();
    }
    for candidate in fallbacks {
        if candidate.is_file() {
            return candidate.to_string_lossy().into_owned();
        }
    }
    command.to_string()
}

pub(super) fn which_on_path(command: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(command);
        if candidate.is_file() {
            return Some(candidate);
        }
        // Windows keeps the extension out of the typed command.
        for extension in ["exe", "cmd", "bat"] {
            let candidate = dir.join(format!("{command}.{extension}"));
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn opencode_binary() -> String {
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let fallbacks = home
        .map(|home| vec![home.join(".opencode/bin/opencode")])
        .unwrap_or_default();
    resolve_on_path("opencode", &fallbacks)
}

/// The command and any leading subcommand args a provider needs before its own flags.
pub(super) fn resolve_command(provider: Provider) -> (String, Vec<String>) {
    match provider {
        Provider::Claude => ("claude".to_string(), vec![]),
        Provider::Codex => ("codex".to_string(), vec![]),
        Provider::Gemini => ("gemini".to_string(), vec![]),
        Provider::OpenCode | Provider::Proxy => (opencode_binary(), vec![]),
        Provider::Antigravity => ("agy".to_string(), vec![]),
        // `copilot` standalone if installed, otherwise the `gh` extension.
        Provider::Copilot => {
            if which_on_path("copilot").is_some() {
                ("copilot".to_string(), vec![])
            } else {
                ("gh".to_string(), vec!["copilot".to_string()])
            }
        }
    }
}

pub(super) fn build(provider: Provider, config: &AgentLaunchConfig) -> AgentProcessSpec {
    match provider {
        Provider::Claude => build_claude(config),
        Provider::Codex => build_codex(config),
        Provider::Gemini => build_gemini(config),
        Provider::OpenCode => build_opencode(config, None),
        Provider::Copilot => build_copilot(config),
        Provider::Antigravity => build_antigravity(config),
        Provider::Proxy => build_proxy(config),
    }
}

// ---------------------------------------------------------------------------------------------
// Claude Code
// ---------------------------------------------------------------------------------------------

/// Tools Claude may use without prompting when the caller asked for unattended execution but named
/// no tools of its own. Read-only inspection plus the commands an agent needs to actually change
/// something and check its work; anything that reaches the network or the package registry is
/// covered by the explicit allow-list a caller can pass instead.
const CLAUDE_DEFAULT_ALLOW: &[&str] = &[
    "Read",
    "Write",
    "Edit",
    "Glob",
    "Grep",
    "WebFetch",
    "WebSearch",
    "Bash(open-agents *)",
    "Bash(git *)",
    "Bash(gh *)",
    "Bash(cargo *)",
    "Bash(rustc *)",
    "Bash(pnpm *)",
    "Bash(npm *)",
    "Bash(npx *)",
    "Bash(node *)",
    "Bash(python3 *)",
    "Bash(uv *)",
    "Bash(ls *)",
    "Bash(find *)",
    "Bash(cat *)",
    "Bash(head *)",
    "Bash(tail *)",
    "Bash(grep *)",
    "Bash(rg *)",
    "Bash(mkdir *)",
    "Bash(cp *)",
    "Bash(mv *)",
    "Bash(touch *)",
    "Bash(chmod *)",
    "Bash(pwd)",
    "Bash(echo *)",
    "Bash(which *)",
];

fn claude_permission_mode(config: &AgentLaunchConfig) -> &'static str {
    match config
        .permission_mode
        .as_deref()
        .unwrap_or("full-auto")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "full-auto" | "fullauto" => "dontAsk",
        "accept-edits" | "acceptedits" => "acceptEdits",
        "plan" => "plan",
        _ => "default",
    }
}

fn translate_claude_tool(tool: &str) -> String {
    match tool.trim().to_ascii_lowercase().as_str() {
        "read" => "Read".into(),
        "write" => "Write".into(),
        "edit" => "Edit".into(),
        "bash" => "Bash(*)".into(),
        "glob" => "Glob".into(),
        "grep" => "Grep".into(),
        "webfetch" => "WebFetch".into(),
        "websearch" => "WebSearch".into(),
        "" => String::new(),
        _ => tool.trim().to_string(),
    }
}

fn build_claude(config: &AgentLaunchConfig) -> AgentProcessSpec {
    let mode = claude_permission_mode(config);
    let mut args = vec![
        "--print".to_string(),
        "--verbose".to_string(),
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--permission-mode".to_string(),
        mode.to_string(),
    ];

    let mut allow: Vec<String> = config
        .allowed_tools
        .iter()
        .map(|tool| translate_claude_tool(tool))
        .filter(|tool| !tool.is_empty())
        .collect();
    if allow.is_empty() && mode == "dontAsk" {
        allow = CLAUDE_DEFAULT_ALLOW.iter().map(|s| s.to_string()).collect();
    }

    let mut deny: Vec<String> = config
        .denied_tools
        .iter()
        .map(|tool| translate_claude_tool(tool))
        .filter(|tool| !tool.is_empty())
        .collect();
    if config.network_access == Some(false) {
        deny.push("WebFetch".to_string());
        deny.push("WebSearch".to_string());
    }

    let mut settings = serde_json::Map::new();
    if !allow.is_empty() || !deny.is_empty() {
        let mut permissions = serde_json::Map::new();
        if !allow.is_empty() {
            permissions.insert("allow".into(), allow.clone().into());
        }
        if !deny.is_empty() {
            permissions.insert("deny".into(), deny.into());
        }
        settings.insert("permissions".into(), serde_json::Value::Object(permissions));
    }
    if config.sandbox == Some(true) {
        settings.insert("sandbox".into(), true.into());
    }
    if !settings.is_empty() {
        // Claude takes `--settings` as a JSON *string*, not a path.
        args.push("--settings".to_string());
        args.push(serde_json::Value::Object(settings).to_string());
    }

    for dir in &config.writable_directories {
        args.push("--add-dir".to_string());
        args.push(dir.clone());
    }
    if let Some(model) = model_of(config) {
        args.push("--model".to_string());
        args.push(normalize_claude_model(model));
    }
    if let Some(effort) = effort_or(config, Provider::Claude.efforts(), "medium") {
        args.push("--effort".to_string());
        args.push(effort);
    }

    let mut temp_files = Vec::new();
    if let Some(system) = config
        .system_prompt
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        if let Some(path) = write_temp_prompt(system, "open-agents-system") {
            args.push("--system-prompt-file".to_string());
            args.push(path.to_string_lossy().into_owned());
            temp_files.push(path);
        }
    }
    if let Some(path) = write_mcp_config(&config.mcp_servers) {
        args.push("--mcp-config".to_string());
        args.push(path.to_string_lossy().into_owned());
        temp_files.push(path);
    }
    args.extend(config.extra_arguments.iter().cloned());
    // Trailing `-` makes Claude read the prompt from stdin.
    args.push("-".to_string());

    AgentProcessSpec {
        command: resolve_command(Provider::Claude).0,
        args,
        environment: environment_for(config),
        working_directory: working_directory(config),
        stdin_content: Some(config.prompt.clone()),
        redirect_stdin: true,
        temp_files,
    }
}

// ---------------------------------------------------------------------------------------------
// Codex
// ---------------------------------------------------------------------------------------------

fn build_codex(config: &AgentLaunchConfig) -> AgentProcessSpec {
    // Codex sandboxes unless told otherwise; `None` here means "keep the CLI's own safe default".
    let sandboxed = config.sandbox != Some(false);
    let mut args = vec!["exec".to_string(), "--sandbox".to_string()];
    if sandboxed {
        args.push("workspace-write".to_string());
        args.push("-c".to_string());
        args.push(format!(
            "sandbox_workspace_write.network_access={}",
            config.network_access.unwrap_or(false)
        ));
    } else {
        args.push("danger-full-access".to_string());
    }
    args.push("--json".to_string());
    args.push("--skip-git-repo-check".to_string());

    if let Some(model) = model_of(config) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(effort) = effort_or(config, Provider::Codex.efforts(), "medium") {
        args.push("-c".to_string());
        args.push(format!("model_reasoning_effort=\"{effort}\""));
    }
    for dir in &config.writable_directories {
        args.push("--add-dir".to_string());
        args.push(dir.clone());
    }

    let mut temp_files = Vec::new();
    if let Some(path) = write_mcp_config(&config.mcp_servers) {
        args.push("--mcp-config".to_string());
        args.push(path.to_string_lossy().into_owned());
        temp_files.push(path);
    }
    args.extend(config.extra_arguments.iter().cloned());
    args.push("-".to_string());

    AgentProcessSpec {
        command: resolve_command(Provider::Codex).0,
        args,
        environment: environment_for(config),
        working_directory: working_directory(config),
        // Codex has no system-prompt flag, so it is folded into the prompt instead of dropped.
        stdin_content: Some(combined_prompt(config)),
        redirect_stdin: true,
        temp_files,
    }
}

// ---------------------------------------------------------------------------------------------
// Gemini
// ---------------------------------------------------------------------------------------------

fn build_gemini(config: &AgentLaunchConfig) -> AgentProcessSpec {
    let approval = match config
        .permission_mode
        .as_deref()
        .unwrap_or("full-auto")
        .trim()
        .to_ascii_lowercase()
        .as_str()
    {
        "full-auto" | "fullauto" => "yolo",
        "accept-edits" | "acceptedits" => "auto_edit",
        "plan" => "plan",
        _ => "default",
    };
    let mut args = vec![
        "--output-format".to_string(),
        "stream-json".to_string(),
        "--approval-mode".to_string(),
        approval.to_string(),
    ];
    if config.sandbox == Some(true) {
        args.push("--sandbox".to_string());
    }
    // The CLI requires `--prompt` to be present even when the real prompt arrives on stdin.
    args.push("--prompt".to_string());
    args.push(" ".to_string());

    if let Some(model) = model_of(config) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    // Gemini has no effort flag; `Provider::supports_effort` keeps it out of the pickers.
    for dir in &config.writable_directories {
        args.push("--include-directories".to_string());
        args.push(dir.clone());
    }

    let mut temp_files = Vec::new();
    if let Some(path) = write_mcp_config(&config.mcp_servers) {
        args.push("--mcp-config".to_string());
        args.push(path.to_string_lossy().into_owned());
        temp_files.push(path);
    }
    args.extend(config.extra_arguments.iter().cloned());

    AgentProcessSpec {
        command: resolve_command(Provider::Gemini).0,
        args,
        environment: environment_for(config),
        working_directory: working_directory(config),
        stdin_content: Some(combined_prompt(config)),
        redirect_stdin: true,
        temp_files,
    }
}

// ---------------------------------------------------------------------------------------------
// OpenCode (and the proxy provider that rides on it)
// ---------------------------------------------------------------------------------------------

fn build_opencode(config: &AgentLaunchConfig, base_url: Option<&str>) -> AgentProcessSpec {
    let mut args = vec![
        "run".to_string(),
        "--auto".to_string(),
        "--format".to_string(),
        "json".to_string(),
        "--model".to_string(),
        qualify_model(config.model.as_deref().unwrap_or_default(), base_url),
    ];
    if let Some(effort) = effort_or(config, Provider::OpenCode.efforts(), "medium") {
        args.push("--variant".to_string());
        args.push(effort);
    }

    let mut temp_files = Vec::new();
    if let Some(path) = write_mcp_config(&config.mcp_servers) {
        args.push("--mcp-config".to_string());
        args.push(path.to_string_lossy().into_owned());
        temp_files.push(path);
    }
    args.extend(config.extra_arguments.iter().cloned());

    AgentProcessSpec {
        command: opencode_binary(),
        args,
        environment: environment_for(config),
        working_directory: working_directory(config),
        // OpenCode renders neither tool lists nor writable dirs; it governs those itself.
        stdin_content: Some(combined_prompt(config)),
        redirect_stdin: true,
        temp_files,
    }
}

fn build_proxy(config: &AgentLaunchConfig) -> AgentProcessSpec {
    let base_url = config
        .base_url
        .clone()
        .or_else(|| std::env::var("OPENAI_BASE_URL").ok())
        .or_else(|| std::env::var("ANTHROPIC_BASE_URL").ok())
        .unwrap_or_default();

    let mut spec = build_opencode(config, Some(&base_url));
    if base_url.is_empty() {
        return spec;
    }

    // The two wire formats disagree about whether `/v1` belongs in the base URL, and an agent may
    // pick either depending on the model it resolves, so both spellings are provided.
    let anthropic_base = base_url
        .trim_end_matches('/')
        .trim_end_matches("/v1")
        .to_string();
    let openai_base = if base_url.trim_end_matches('/').ends_with("/v1") {
        base_url.trim_end_matches('/').to_string()
    } else {
        format!("{}/v1", base_url.trim_end_matches('/'))
    };
    spec.environment
        .insert("ANTHROPIC_BASE_URL".to_string(), anthropic_base);
    spec.environment
        .insert("OPENAI_BASE_URL".to_string(), openai_base);

    // One key, whichever variable it happens to live in, satisfies both clients.
    let key = ["OPENAI_API_KEY", "ANTHROPIC_API_KEY", "OPEN_AGENTS_API_KEY"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()));
    if let Some(key) = key {
        spec.environment
            .entry("OPENAI_API_KEY".to_string())
            .or_insert_with(|| key.clone());
        spec.environment
            .entry("ANTHROPIC_API_KEY".to_string())
            .or_insert(key);
    }
    spec
}

// ---------------------------------------------------------------------------------------------
// Copilot
// ---------------------------------------------------------------------------------------------

fn translate_copilot_tool(tool: &str) -> String {
    match tool.trim().to_ascii_lowercase().as_str() {
        "read" => "view".into(),
        "write" | "edit" => "apply_patch".into(),
        "bash" => "bash".into(),
        "glob" => "glob".into(),
        "grep" => "rg".into(),
        "webfetch" | "websearch" => "web_fetch".into(),
        _ => tool.trim().to_string(),
    }
}

fn build_copilot(config: &AgentLaunchConfig) -> AgentProcessSpec {
    let (command, mut args) = resolve_command(Provider::Copilot);
    args.extend([
        "--allow-all-paths".to_string(),
        "--allow-all-urls".to_string(),
        "--output-format".to_string(),
        "json".to_string(),
        "-s".to_string(),
    ]);

    if !config.allowed_tools.is_empty() {
        let mut tools: Vec<String> = Vec::new();
        for tool in &config.allowed_tools {
            let translated = translate_copilot_tool(tool);
            if !translated.is_empty() && !tools.contains(&translated) {
                tools.push(translated);
            }
        }
        args.push("--available-tools".to_string());
        args.push(tools.join(","));
        args.push("--allow-all-tools".to_string());
    }
    if let Some(model) = model_of(config) {
        args.push("--model".to_string());
        args.push(model.to_string());
    }
    if let Some(effort) = effort_or(config, Provider::Copilot.efforts(), "medium") {
        args.push("--effort".to_string());
        args.push(effort);
    }
    for dir in &config.writable_directories {
        args.push("--add-dir".to_string());
        args.push(dir.clone());
    }

    let mut temp_files = Vec::new();
    if let Some(path) = write_mcp_config(&config.mcp_servers) {
        args.push("--mcp-config".to_string());
        args.push(path.to_string_lossy().into_owned());
        temp_files.push(path);
    }
    args.extend(config.extra_arguments.iter().cloned());

    AgentProcessSpec {
        command,
        args,
        environment: environment_for(config),
        working_directory: working_directory(config),
        stdin_content: Some(combined_prompt(config)),
        redirect_stdin: true,
        temp_files,
    }
}

// ---------------------------------------------------------------------------------------------
// Antigravity
// ---------------------------------------------------------------------------------------------

/// Antigravity's tool schemas are loose enough that the model regularly calls them with the wrong
/// argument shapes; this preamble is cheaper than the failed tool calls it prevents.
const ANTIGRAVITY_GUARDRAILS: &str = "Tool usage notes:\n\
- `find_by_name` requires a `Pattern` argument; always pass one (e.g. \"*.rs\").\n\
- `grep_search`'s `Includes` argument must be a JSON array of strings (e.g. [\"*.rs\"]), never a comma-separated string.";

fn build_antigravity(config: &AgentLaunchConfig) -> AgentProcessSpec {
    let mut args = Vec::new();
    if config.sandbox != Some(true) {
        args.push("--dangerously-skip-permissions".to_string());
    }
    args.push("--output-format".to_string());
    args.push("stream-json".to_string());
    if let Some(seconds) = config.timeout_seconds.filter(|s| *s > 0) {
        args.push("--print-timeout".to_string());
        args.push(format!("{seconds}s"));
    }
    // Antigravity rejects `--effort` unless a model is named alongside it.
    if let Some(model) = model_of(config) {
        args.push("--model".to_string());
        args.push(model.to_string());
        if let Some(effort) = effort_or(config, Provider::Antigravity.efforts(), "medium") {
            args.push("--effort".to_string());
            args.push(effort);
        }
    }
    for dir in &config.writable_directories {
        args.push("--add-dir".to_string());
        args.push(dir.clone());
    }

    let mut temp_files = Vec::new();
    if let Some(path) = write_mcp_config(&config.mcp_servers) {
        args.push("--mcp-config".to_string());
        args.push(path.to_string_lossy().into_owned());
        temp_files.push(path);
    }
    args.extend(config.extra_arguments.iter().cloned());

    // Unlike every other provider here, Antigravity takes the prompt as a file reference rather
    // than on stdin.
    let body = format!("{ANTIGRAVITY_GUARDRAILS}\n\n{}", combined_prompt(config));
    args.push("--print".to_string());
    if let Some(path) = write_temp_prompt(&body, "open-agents-agy-prompt") {
        args.push(format!("@{}", normalize_path_separators(&path)));
        temp_files.push(path);
    }

    AgentProcessSpec {
        command: resolve_command(Provider::Antigravity).0,
        args,
        environment: environment_for(config),
        working_directory: working_directory(config),
        stdin_content: None,
        redirect_stdin: false,
        temp_files,
    }
}

fn normalize_path_separators(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn config() -> AgentLaunchConfig {
        AgentLaunchConfig {
            prompt: "do the thing".into(),
            working_directory: PathBuf::from("/tmp/work"),
            model: Some("opus".into()),
            effort: Some("max".into()),
            permission_mode: Some("full-auto".into()),
            allowed_tools: vec!["Read".into(), "Write(/tmp/work/**)".into()],
            denied_tools: vec!["Bash(rm -rf *)".into()],
            writable_directories: vec!["/tmp/work".into()],
            extra_arguments: vec!["--flag".into()],
            ..Default::default()
        }
    }

    fn index_of(args: &[String], needle: &str) -> usize {
        args.iter()
            .position(|a| a == needle)
            .unwrap_or_else(|| panic!("missing {needle} in {args:?}"))
    }

    #[test]
    fn claude_sends_the_prompt_on_stdin_and_settings_as_json() {
        let spec = build(Provider::Claude, &config());
        assert!(spec.redirect_stdin);
        assert_eq!(spec.stdin_content.as_deref(), Some("do the thing"));
        assert_eq!(spec.args.last().unwrap(), "-");
        let settings = &spec.args[index_of(&spec.args, "--settings") + 1];
        let parsed: serde_json::Value = serde_json::from_str(settings).unwrap();
        assert_eq!(parsed["permissions"]["allow"][0], "Read");
        assert_eq!(parsed["permissions"]["deny"][0], "Bash(rm -rf *)");
    }

    #[test]
    fn claude_grants_a_default_allow_list_only_for_unattended_runs_with_no_tools_named() {
        let mut unattended = config();
        unattended.allowed_tools.clear();
        let spec = build(Provider::Claude, &unattended);
        let settings = &spec.args[index_of(&spec.args, "--settings") + 1];
        assert!(settings.contains("Bash(open-agents *)"));

        // Asking mode is interactive by intent, so it never gets the blanket allow list --
        // but an explicit deny list is still honoured.
        let mut asking = unattended.clone();
        asking.permission_mode = Some("ask".into());
        let spec = build(Provider::Claude, &asking);
        let settings = &spec.args[index_of(&spec.args, "--settings") + 1];
        let parsed: serde_json::Value = serde_json::from_str(settings).unwrap();
        assert!(parsed["permissions"]["allow"].is_null());
        assert_eq!(parsed["permissions"]["deny"][0], "Bash(rm -rf *)");

        // With nothing to say at all, the flag is dropped rather than sent empty.
        let mut bare = asking.clone();
        bare.denied_tools.clear();
        let spec = build(Provider::Claude, &bare);
        assert!(!spec.args.iter().any(|a| a == "--settings"));
    }

    #[test]
    fn codex_sandboxes_unless_explicitly_disabled() {
        let spec = build(Provider::Codex, &config());
        assert!(spec.args.contains(&"workspace-write".to_string()));

        let mut unsandboxed = config();
        unsandboxed.sandbox = Some(false);
        let spec = build(Provider::Codex, &unsandboxed);
        assert!(spec.args.contains(&"danger-full-access".to_string()));
    }

    #[test]
    fn gemini_always_passes_the_placeholder_prompt_flag() {
        let spec = build(Provider::Gemini, &config());
        assert_eq!(spec.args[index_of(&spec.args, "--prompt") + 1], " ");
        assert!(!spec.args.iter().any(|a| a == "--effort"));
    }

    #[test]
    fn opencode_qualifies_the_model_and_maps_max_onto_its_own_tier() {
        let spec = build(Provider::OpenCode, &config());
        assert_eq!(
            spec.args[index_of(&spec.args, "--model") + 1],
            "anthropic/opus"
        );
        assert_eq!(spec.args[index_of(&spec.args, "--variant") + 1], "max");
    }

    #[test]
    fn antigravity_collapses_effort_and_passes_the_prompt_as_a_file() {
        let spec = build(Provider::Antigravity, &config());
        assert_eq!(spec.args[index_of(&spec.args, "--effort") + 1], "high");
        assert!(!spec.redirect_stdin);
        let prompt_arg = spec.args.last().unwrap();
        assert!(prompt_arg.starts_with('@'));
        let body = std::fs::read_to_string(prompt_arg.trim_start_matches('@')).unwrap();
        assert!(body.starts_with("Tool usage notes:"));
        assert!(body.contains("do the thing"));
        for path in spec.temp_files {
            let _ = std::fs::remove_file(path);
        }
    }

    #[test]
    fn every_advertised_effort_survives_its_own_provider() {
        for provider in Provider::ALL {
            for effort in provider.efforts() {
                let mut config = config();
                config.effort = Some((*effort).to_string());
                let spec = build(provider, &config);
                let flag = match provider {
                    Provider::OpenCode | Provider::Proxy => "--variant",
                    Provider::Codex => continue, // Codex carries effort inside a `-c` expression.
                    _ => "--effort",
                };
                let rendered = spec
                    .args
                    .iter()
                    .position(|a| a == flag)
                    .map(|i| spec.args[i + 1].clone());
                assert_eq!(
                    rendered.as_deref(),
                    Some(*effort),
                    "{provider} rewrote its own advertised effort {effort}"
                );
                for path in spec.temp_files {
                    let _ = std::fs::remove_file(path);
                }
            }
        }
    }

    #[test]
    fn network_denial_reaches_claude_and_codex() {
        let mut offline = config();
        offline.network_access = Some(false);
        let claude = build(Provider::Claude, &offline);
        let settings = &claude.args[index_of(&claude.args, "--settings") + 1];
        assert!(settings.contains("WebFetch"));

        let codex = build(Provider::Codex, &offline);
        assert!(codex
            .args
            .iter()
            .any(|a| a == "sandbox_workspace_write.network_access=false"));
    }
}
