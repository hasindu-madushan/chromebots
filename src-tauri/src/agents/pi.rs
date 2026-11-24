use super::{AgentDriver, DriverState, LaunchOptions, ToolInfo};
use regex::Regex;
use serde::Deserialize;
use std::path::PathBuf;
use std::result::Result as StdResult;
use std::sync::OnceLock;
use termwright::Terminal;

const COLS: u16 = 120;
const ROWS: u16 = 40;

/// Extension loaded with `-e` for one headless run: writes the session's real
/// tool set (built-ins + the user's extensions, pi's actual default selection)
/// to $CHROMEBOTS_TOOLS_OUT, then exits. pi has no CLI/RPC command for this.
const TOOL_PROBE: &str = r#"
import fs from "node:fs";
export default function (pi) {
  pi.on("session_start", () => {
    const active = new Set(pi.getActiveTools());
    const tools = pi.getAllTools()
      .filter((t) => t.exposure !== "hidden" && !t.name.startsWith("mcp__"))
      .map((t) => ({
        id: t.name,
        label: (t.description || t.name).split("\n")[0].replace(/^#+\s*/, "").slice(0, 80),
        default: active.has(t.name),
      }));
    fs.writeFileSync(process.env.CHROMEBOTS_TOOLS_OUT, JSON.stringify(tools));
    process.exit(0);
  });
}
"#;

/// Ask pi (in `cwd`, so project extensions count) which tools it has.
pub async fn probe_tools(cwd: &str) -> StdResult<Vec<ToolInfo>, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let probe = std::env::temp_dir().join(format!("chromebots-tools-probe-{stamp:x}.mjs"));
    let out = std::env::temp_dir().join(format!("chromebots-tools-{stamp:x}.json"));
    std::fs::write(&probe, TOOL_PROBE).map_err(|e| format!("failed to write tool probe: {e}"))?;
    // pi is an npm shim (pi.cmd) on Windows — CreateProcessW can't run .cmd
    // files directly, so go through cmd there.
    let (prog, prefix): (&str, Vec<&str>) = if cfg!(windows) {
        ("cmd", vec!["/C", "pi"])
    } else {
        ("pi", vec![])
    };
    let mut cmd = tokio::process::Command::new(prog);
    cmd.args(prefix)
        .args(["--mode", "rpc", "--no-session", "--no-mcp", "-e"])
        .arg(&probe)
        .current_dir(cwd)
        .env("CHROMEBOTS_TOOLS_OUT", &out)
        .kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| format!("failed to run pi: {e}"))?;
    let output = tokio::time::timeout(std::time::Duration::from_secs(30), child.wait_with_output())
        .await
        .map_err(|_| "pi did not report its tools in 30s".to_string())?
        .map_err(|e| format!("failed to run pi: {e}"))?;
    let _ = std::fs::remove_file(&probe);
    let text = std::fs::read_to_string(&out).map_err(|_| {
        format!(
            "pi did not report its tools (exit {}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        )
    })?;
    let _ = std::fs::remove_file(&out);
    Ok(parse_tool_list(&text))
}

fn parse_tool_list(json: &str) -> Vec<ToolInfo> {
    #[derive(Deserialize)]
    struct Raw {
        id: String,
        label: String,
        default: bool,
    }
    serde_json::from_str::<Vec<serde_json::Value>>(json)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Raw>(v).ok())
        .map(|r| ToolInfo {
            id: r.id,
            label: r.label,
            default: r.default,
        })
        .collect()
}

/// `--thinking` levels, lowest first.
pub const THINKING: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];

/// `pi --list-models` prints a fixed-width table:
/// `provider  model  context  max-out  thinking  images`. -> `provider/model`.
pub async fn list_models() -> StdResult<Vec<String>, String> {
    let (prog, prefix): (&str, Vec<&str>) = if cfg!(windows) {
        ("cmd", vec!["/C", "pi"])
    } else {
        ("pi", vec![])
    };
    let out = tokio::process::Command::new(prog)
        .args(prefix)
        .arg("--list-models")
        .output()
        .await
        .map_err(|e| format!("failed to run pi: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "pi --list-models failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(parse_model_table(&String::from_utf8_lossy(&out.stdout)))
}

pub fn parse_model_table(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let (p, m) = (it.next()?, it.next()?);
            (p != "provider").then(|| format!("{p}/{m}"))
        })
        .collect()
}

/// pi status footer context line: `0.4%/1.0M (auto)    glm-5.3-flash • high`
fn ctx_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([0-9]+(?:\.[0-9]+)?)\s*%\s*/\s*([0-9.]+[KMT]?)").unwrap())
}

fn model_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([\w][\w./:+-]*)\s*•\s*(\w+)\s*$").unwrap())
}

/// pi footer: `○ idle` vs spinner/`●` while working
fn footer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\s│|]*[○●⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]").unwrap())
}

fn hr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^\s*─{2,}").unwrap())
}

/// pi renders errors in red; this narrows red rows down to real errors
/// (connection error, usage limit, ...) and not diffs or user text.
fn error_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\berror\b|\bfail|refus|usage limit|rate limit|quota|unauthor|expired|invalid api|denied|timed? ?out|too many requests|overloaded").unwrap()
    })
}

pub struct PiDriver {
    term: Terminal,
    /// temp file holding `--append-system-prompt` text, removed on shutdown
    sys_file: Option<PathBuf>,
}

impl PiDriver {
    /// `opts` -> pi CLI flags: `--model`, `--thinking`, `--tools a,b` (or
    /// `--no-tools` for an empty list; omitted = pi's own default selection) and
    /// `--append-system-prompt <file>` (a file, so prompts with quotes and
    /// newlines survive the shell).
    pub async fn spawn(project: &str, opts: &LaunchOptions) -> StdResult<Self, String> {
        let mut args: Vec<String> = vec!["--tui-mode".into(), "regular".into()];
        if let Some(m) = &opts.model {
            args.extend(["--model".into(), m.clone()]);
        }
        if let Some(t) = &opts.thinking {
            args.extend(["--thinking".into(), t.clone()]);
        }
        match &opts.tools {
            None => {}
            Some(t) if t.is_empty() => args.push("--no-tools".into()),
            Some(t) => args.extend(["--tools".into(), t.join(",")]),
        }
        let mut sys_file = None;
        if let Some(p) = opts.system_prompt.as_deref().filter(|p| !p.trim().is_empty()) {
            let path = std::env::temp_dir().join(format!(
                "chromebots-sys-{}.md",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::write(&path, p).map_err(|e| format!("failed to write system prompt: {e}"))?;
            args.extend([
                "--append-system-prompt".into(),
                path.to_string_lossy().into_owned(),
            ]);
            sys_file = Some(path);
        }
        // pi is an npm shim (pi.cmd on Windows) — CreateProcessW can't run
        // .cmd files directly, so go through cmd there.
        let (prog, mut full): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/C", "pi"])
        } else {
            ("pi", vec![])
        };
        full.extend(args.iter().map(String::as_str));
        let term = Terminal::builder()
            .size(COLS, ROWS)
            .working_dir(project)
            .spawn(prog, &full)
            .await
            .map_err(|e| format!("failed to launch pi: {e}"))?;
        Ok(Self { term, sys_file })
    }

    fn unit<T>(r: termwright::Result<T>) -> StdResult<(), String> {
        r.map(|_| ()).map_err(|e| e.to_string())
    }
}

#[async_trait::async_trait]
impl AgentDriver for PiDriver {
    async fn send_text(&self, text: &str) -> StdResult<(), String> {
        Self::unit(self.term.send_raw(text.as_bytes()).await)?;
        Self::unit(self.term.enter().await)
    }

    async fn state(&self) -> StdResult<DriverState, String> {
        let rows = self.term.full_rows_marked().await;
        let mut st = DriverState {
            status: "unknown".into(),
            exited: self.term.has_exited().await,
            ..Default::default()
        };
        for row in &rows {
            let line = row.text.as_str();
            if hr_re().is_match(line) {
                continue;
            }
            if let Some(c) = ctx_re().captures(line) {
                st.context_pct = c[1].parse().ok();
                st.context_window = Some(c[2].to_string());
                if let Some(m) = model_re().captures(line) {
                    st.model = Some(m[1].to_string());
                    st.reasoning = Some(m[2].to_string());
                }
            } else if footer_re().is_match(line) {
                st.status = if line.trim_start().starts_with('○') {
                    "idle".into()
                } else {
                    "working".into()
                };
            } else if row.red && st.error.is_none() {
                let t = line.trim();
                if !t.is_empty() && error_re().is_match(t) {
                    st.error = Some(t.to_string());
                }
            }
        }
        Ok(st)
    }

    async fn shutdown(&self) -> StdResult<(), String> {
        if let Some(p) = &self.sys_file {
            let _ = std::fs::remove_file(p);
        }
        // graceful first (ConPTY on Windows swallows ctrl bytes, so expect
        // the kill path there)
        let _ = self.term.send_key(termwright::Key::Ctrl('c')).await;
        let _ = self.term.send_key(termwright::Key::Ctrl('d')).await;
        for _ in 0..8 {
            if self.term.has_exited().await {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        // kill the exact process tree by pid (never by image name — pi runs
        // under `cmd /C` on Windows and node hosts other apps).
        if cfg!(windows) {
            let Some(pid) = self.term.pid().await else {
                return Err("cannot shut down: no pid".into());
            };
            let out = tokio::process::Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T", "/F"])
                .output()
                .await
                .map_err(|e| format!("taskkill failed: {e}"))?;
            let msg = String::from_utf8_lossy(&out.stdout).to_lowercase()
                + &String::from_utf8_lossy(&out.stderr).to_lowercase();
            if out.status.success() || msg.contains("not found") {
                Ok(())
            } else {
                Err(format!("taskkill failed: {}", msg.trim()))
            }
        } else {
            self.term.kill().await.map_err(|e| e.to_string())?;
            for _ in 0..8 {
                if self.term.has_exited().await {
                    return Ok(());
                }
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            }
            Err("agent did not shut down".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_regex_matches_real_errors() {
        for s in [
            "Error: connection refused",
            "API Error: usage limit reached",
            "Request failed with 429",
            "Quota exceeded for this key",
            "Timed out after 60s",
        ] {
            assert!(error_re().is_match(s), "missed: {s}");
        }
        for s in ["all good", "the build finished", "no problems here"] {
            assert!(!error_re().is_match(s), "false positive: {s}");
        }
    }

    #[test]
    fn parses_model_table() {
        let m = parse_model_table(
            "provider     model            context  max-out  thinking  images\n\
             opencode-go  glm-5.3-flash    1M       131.1K   yes       yes   \n\
             openrouter   a/b:batch        1M       128K     yes       no\n",
        );
        assert_eq!(m, vec!["opencode-go/glm-5.3-flash", "openrouter/a/b:batch"]);
    }

    #[test]
    fn parses_tool_list() {
        assert!(parse_tool_list("garbage").is_empty());
        let t = parse_tool_list(
            r#"[{"id":"read","label":"Read a file","default":true},{"id":"x","label":"y","default":"no"}]"#,
        );
        assert_eq!(t.len(), 1, "a bad entry must not lose the good ones");
        assert_eq!((t[0].id.as_str(), t[0].default), ("read", true));
    }

    /// Real probe of the system pi. Run explicitly: cargo test --lib -- --ignored
    #[tokio::test]
    #[ignore]
    async fn probes_real_pi_tools() {
        let tools = probe_tools(env!("CARGO_MANIFEST_DIR")).await.unwrap();
        let id = |n: &str| {
            tools
                .iter()
                .find(|t| t.id == n)
                .unwrap_or_else(|| panic!("no {n} in {tools:?}"))
        };
        for builtin in ["read", "bash", "edit", "write"] {
            assert!(id(builtin).default, "{builtin} should be a default tool");
        }
        assert!(!id("grep").label.is_empty());
        assert!(tools.iter().all(|t| !t.id.starts_with("mcp__")));
    }

    /// Real end-to-end: spawns the system pi, scrapes state, quits it.
    /// Run explicitly: cargo test --lib -- --ignored
    #[tokio::test]
    #[ignore]
    async fn drives_real_pi() {
        // every tool path: an explicit list, the no-tools greeter bot, and none
        // at all (Boss: pi's own default selection)
        for tools in [Some(vec!["read", "grep"]), Some(vec![]), None] {
            let opts = LaunchOptions {
                model: Some("opencode-go/glm-5.3-flash".into()),
                thinking: Some("low".into()),
                tools: tools.as_deref().map(|t| t.iter().map(|s| s.to_string()).collect()),
                system_prompt: Some(
                    "You are chromebots test bot.\nLine with \"quotes\" and $pecial chars.".into(),
                ),
            };
            let d = PiDriver::spawn(env!("CARGO_MANIFEST_DIR"), &opts)
                .await
                .unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(8)).await;
            let st = d.state().await.unwrap();
            assert!(!st.exited, "pi exited prematurely (tools={tools:?})");
            assert_eq!(st.status, "idle", "state: {:?}", st);
            assert!(
                st.model.as_deref().unwrap_or("").contains("glm-5.3-flash"),
                "--model not applied: {:?}",
                st.model
            );
            assert_eq!(st.reasoning.as_deref(), Some("low"), "--thinking not applied");
            assert!(st.context_window.is_some(), "no context scraped: {:?}", st);
            assert!(st.error.is_none(), "spurious error: {:?}", st);
            d.shutdown().await.unwrap();
        }
    }
}
