pub mod pi;

use serde::Serialize;

/// Live driver state scraped from the agent TUI. This is ALL grinder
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

/// Static catalog of agents grinder knows about. Only pi is enabled.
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
        soon("codex", "codex"),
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

/// Spawn a driver for `agent_id` running inside `project` directory.
pub async fn create_driver(agent_id: &str, project: &str) -> Result<Box<dyn AgentDriver>, String> {
    match agent_id {
        "pi" => Ok(Box::new(pi::PiDriver::spawn(project).await?)),
        other => Err(format!("agent '{other}' is not supported yet")),
    }
}
