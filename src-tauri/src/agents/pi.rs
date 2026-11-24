use super::{AgentDriver, DriverState};
use regex::Regex;
use std::result::Result as StdResult;
use std::sync::OnceLock;
use termwright::Terminal;

const COLS: u16 = 120;
const ROWS: u16 = 40;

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
}

impl PiDriver {
    pub async fn spawn(project: &str) -> StdResult<Self, String> {
        // pi is an npm shim (pi.cmd on Windows) — CreateProcessW can't run
        // .cmd files directly, so go through cmd there.
        let (prog, args): (&str, Vec<&str>) = if cfg!(windows) {
            ("cmd", vec!["/C", "pi", "--tui-mode", "regular"])
        } else {
            ("pi", vec!["--tui-mode", "regular"])
        };
        let term = Terminal::builder()
            .size(COLS, ROWS)
            .working_dir(project)
            .spawn(prog, &args)
            .await
            .map_err(|e| format!("failed to launch pi: {e}"))?;
        Ok(Self { term })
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

    /// Real end-to-end: spawns the system pi, scrapes state, quits it.
    /// Run explicitly: cargo test --lib -- --ignored
    #[tokio::test]
    #[ignore]
    async fn drives_real_pi() {
        let d = PiDriver::spawn(env!("CARGO_MANIFEST_DIR")).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let st = d.state().await.unwrap();
        assert!(!st.exited, "pi exited prematurely");
        assert_eq!(st.status, "idle", "state: {:?}", st);
        assert!(st.model.is_some(), "no model scraped: {:?}", st);
        assert!(st.context_window.is_some(), "no context scraped: {:?}", st);
        assert!(st.error.is_none(), "spurious error: {:?}", st);
        d.shutdown().await.unwrap();
    }
}
