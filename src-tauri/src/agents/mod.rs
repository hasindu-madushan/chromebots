pub mod pi;

use serde::Serialize;

/// One screen snapshot: everything we managed to scrape out of the agent's
/// output stream.
#[derive(Serialize, Clone, Debug, Default)]
pub struct AgentState {
    pub status: String, // "idle" | "working" | "unknown"
    pub model: Option<String>,
    pub thinking: Option<String>,
    pub context_pct: Option<f64>,
    pub context_window: Option<String>,
    pub cwd: Option<String>,
    pub tokens_in: Option<String>,  // last exchange, display form e.g. "91", "3.8k"
    pub tokens_out: Option<String>,
    pub reasoning_tokens: Option<String>,
    pub cost: Option<String>,       // e.g. "$0.001"
    pub cache_pct: Option<f64>,
}

#[derive(Serialize, Clone, Debug)]
pub struct ChatMessage {
    pub role: String, // "user" | "assistant"
    pub text: String,
    /// pi renders model reasoning in italics; shown collapsed in the UI.
    #[serde(default)]
    pub thinking: bool,
    /// pi renders tool invocations as "$ cmd (timeout Ns)" ... "Took Ns".
    #[serde(default)]
    pub tool: bool,
}

#[derive(Serialize, Clone, Default)]
pub struct Snapshot {
    pub messages: Vec<ChatMessage>,
    pub exited: bool,
    pub state: AgentState,
}

#[derive(Serialize, Clone)]
pub struct AgentInfo {
    pub id: String,
    pub label: String,
    pub installed: bool,
    pub enabled: bool,
    pub note: String,
}

/// Static catalog of agents grinder knows about. Phase 1: only pi is enabled.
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
        soon("cline", "cline"),
        soon("codex", "codex"),
    ]
}

/// A driver owns one running agent TUI. Everything goes through the TUI:
/// we type into it, scrape its screen, and never talk to the agent backend
/// directly — that's what makes this harness-agnostic. New agent = new impl
/// of this trait + a `create_driver` arm.
#[async_trait::async_trait]
pub trait AgentDriver: Send + Sync {
    /// Type text into the agent's input, then press Enter.
    async fn send_text(&self, text: &str) -> Result<(), String>;
    /// Send a named special key ("escape", "ctrl+c", "ctrl+p", "up", ...).
    async fn send_key(&self, key: &str) -> Result<(), String>;
    async fn snapshot(&self) -> Result<Snapshot, String>;
    async fn resize(&self, cols: u16, rows: u16) -> Result<(), String>;
    async fn shutdown(&self) -> Result<(), String>;
}

/// Spawn a driver for `agent_id` running inside `project` directory.
pub async fn create_driver(
    agent_id: &str,
    project: &str,
) -> Result<Box<dyn AgentDriver>, String> {
    match agent_id {
        "pi" => Ok(Box::new(pi::PiDriver::spawn(project).await?)),
        other => Err(format!("agent '{other}' is not supported yet")),
    }
}
