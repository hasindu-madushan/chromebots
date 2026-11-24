pub mod pi;

use serde::Serialize;

/// Live driver state scraped from the agent TUI. This is ALL chromebots
/// supports: status, model/reasoning, context size, turn-end, errors.
#[derive(Serialize, Clone, Debug, Default)]
pub struct DriverState {
    pub status: String, // "idle" | "working" | "unknown"
    pub model: Option<String>,
    pub reasoning: Option<String>,
    pub context_pct: Option<f64>,
    pub context_window: Option<String>,
    /// red error text detected on screen (connection error, usage limit, ...)
    pub error: Option<String>,
    pub exited: bool,
}

#[derive(Serialize, Clone)]
pub struct AgentInfo {
    pub id: String,
    pub label: String,
    pub installed: bool,
    pub enabled: bool,
    pub note: String,
}

/// Static catalog of agents chromebots knows about. Only pi is enabled.
pub fn catalog() -> Vec<AgentInfo> {
    let pi_installed = which::which("pi").is_ok();
    let soon = |id: &str, label: &str| AgentInfo {
        id: id.into(),
        label: label.into(),
        installed: false,
        enabled: false,
        note: "coming soon".into(),
    };
    vec![
        AgentInfo {
            id: "pi".into(),
            label: "pi".into(),
            installed: pi_installed,
            enabled: true,
            note: if pi_installed {
                "detected".into()
            } else {
                "not found on PATH".into()
            },
        },
        soon("claude-code", "claude code"),
        soon("opencode", "opencode"),
        soon("codex", "codex"),
        soon("hermes", "hermes"),
        soon("openclaw", "openclaw"),
    ]
}

/// A driver owns one running agent TUI: we type into it and scrape state.
#[async_trait::async_trait]
pub trait AgentDriver: Send + Sync {
    /// Type text into the agent's input and press Enter.
    async fn send_text(&self, text: &str) -> Result<(), String>;
    /// Current state scraped from the screen.
    async fn state(&self) -> Result<DriverState, String>;
    async fn shutdown(&self) -> Result<(), String>;
}

/// Provider-agnostic run settings for a bot. Each driver maps these onto its
/// own CLI. `None` means "use the provider default"; `tools` is `None` for the
/// agent's own default selection, otherwise the exact list (empty = no tools).
#[derive(Clone, Debug, Default)]
pub struct LaunchOptions {
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub tools: Option<Vec<String>>,
    /// Appended to the agent's own built-in instructions.
    pub system_prompt: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct ToolInfo {
    pub id: String,
    pub label: String,
    pub default: bool,
}

/// Ask `agent_id` (running in `cwd`, so project extensions count) which tools
/// it has and which are on by default. This is the agent's real answer, not a
/// list we keep in sync by hand.
pub async fn tools(agent_id: &str, cwd: &str) -> Result<Vec<ToolInfo>, String> {
    match agent_id {
        "pi" => pi::probe_tools(cwd).await,
        other => Err(format!("agent '{other}' is not supported yet")),
    }
}

pub fn default_tools(tools: &[ToolInfo]) -> Vec<String> {
    tools.iter().filter(|t| t.default).map(|t| t.id.clone()).collect()
}

/// Reasoning-effort levels `agent_id` understands.
pub fn thinking_levels(agent_id: &str) -> Result<Vec<String>, String> {
    match agent_id {
        "pi" => Ok(pi::THINKING.iter().map(|s| s.to_string()).collect()),
        other => Err(format!("agent '{other}' is not supported yet")),
    }
}

/// Model ids (`provider/model`) the agent's own CLI reports as available.
pub async fn list_models(agent_id: &str) -> Result<Vec<String>, String> {
    match agent_id {
        "pi" => pi::list_models().await,
        other => Err(format!("agent '{other}' is not supported yet")),
    }
}

/// Spawn a driver for `agent_id` running inside `project` directory.
pub async fn create_driver(
    agent_id: &str,
    project: &str,
    opts: &LaunchOptions,
) -> Result<Box<dyn AgentDriver>, String> {
    match agent_id {
        "pi" => Ok(Box::new(pi::PiDriver::spawn(project, opts).await?)),
        other => Err(format!("agent '{other}' is not supported yet")),
    }
}
