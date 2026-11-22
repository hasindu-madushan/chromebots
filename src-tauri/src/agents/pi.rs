use super::{AgentDriver, AgentState, ChatMessage, Snapshot};
use regex::Regex;
use std::collections::VecDeque;
use std::result::Result as StdResult;
use std::sync::{Mutex, OnceLock};
use termwright::{Key, Terminal};

const COLS: u16 = 120;
const ROWS: u16 = 40;

pub struct PiDriver {
    term: Terminal,
    /// What grinder itself sent through `send_text`, so the transcript can
    /// tell our messages apart from the agent's output.
    sent: Mutex<Vec<String>>,
}

fn ctx_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([0-9]+(?:\.[0-9]+)?)\s*%\s*/\s*([0-9.]+[KMT]?)").unwrap())
}

fn tokens_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"↑\s*([0-9.]+[kKmM]?)\s+↓\s*([0-9.]+[kKmM]?)(?:\s+R\s*([0-9.]+[kKmM]?))?(?:\s+CH\s*([0-9.]+)%)?(?:\s+(\$[0-9.]+))?")
            .unwrap()
    })
}

fn model_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"([\w][\w./:+-]*)\s*•\s*(\w+)\s*$").unwrap())
}

fn cwd_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^([A-Za-z]:\\.+|/.+)$").unwrap())
}

fn footer_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^[\s│|]*[○●⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏]").unwrap())
}

fn hr_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    // pure rules (───) and "Working" rules (── ⠹ Working ───)
    RE.get_or_init(|| Regex::new(r"^\s*─{2,}").unwrap())
}

/// pi regular-mode tool invocations:
///   bash:  `$ <cmd> (timeout 10s)` … output … `Took <dur>`
///   read:  `read <file>:<range>` (header only — pi elides content)
///   write: `write <file>` … content (no footer)
///   edit:  `edit <file>` … diff (no footer)
/// write/edit require a path-ish argument (dot/slash) so prose like
/// "edit your config" doesn't false-positive.
#[derive(PartialEq, Clone, Copy)]
enum ToolKind {
    Bash,
    Read,
    WriteEdit,
}

fn tool_kind(trimmed: &str) -> Option<ToolKind> {
    // `$ ` prefix alone: the "(timeout Ns)" suffix wraps onto the next grid
    // row for long commands, so it can't be part of the match
    if trimmed.starts_with("$ ") {
        Some(ToolKind::Bash)
    } else if tool_read_re().is_match(trimmed) {
        Some(ToolKind::Read)
    } else if tool_file_re().is_match(trimmed) {
        Some(ToolKind::WriteEdit)
    } else {
        None
    }
}

fn tool_read_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^read \S+:\d+(-\d+)?$").unwrap())
}

fn tool_file_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^(write|edit) \S*[./\\]\S*$").unwrap())
}

/// pi tool footer: `Took 0.1s` | `Took 2m 5s` | `Took 1h 2m 3s`
/// (pi's formatToolDuration: <60s -> seconds, <60m -> "Xm Ys", else hours)
fn tool_took_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"^Took [0-9hms. ]+$").unwrap())
}

/// Turn emulated-terminal rows into (transcript, state). Stateless:
/// recomputed each snapshot. Each row carries an italic flag — pi renders
/// model reasoning in italics.
fn extract(rows: &[(String, bool)], sent: &[String]) -> (Vec<ChatMessage>, AgentState) {
    let mut state = AgentState {
        status: "unknown".into(),
        ..Default::default()
    };
    let lines: Vec<&str> = rows.iter().map(|(l, _)| l.as_str()).collect();
    parse_state(&lines, &mut state);

    // The transcript begins at the first echo of a message grinder sent
    // (grid-space: startup noise above, status block pinned below).
    // ponytail: assumes the user speaks first; sessions that start with
    // agent output (/resume, auto-compact notices) would prepend — anchor on
    // a pi session marker then.
    //
    // Long sends wrap across grid rows, so matching is prefix-consumption:
    // each echoed row eats its prefix off the current pending send.
    let mut queue: VecDeque<String> = sent.iter().map(|s| s.trim().to_string()).collect();
    let mut pending: Option<String> = queue.pop_front();
    let mut takes_user = |row: &str, pending: &mut Option<String>, queue: &mut VecDeque<String>| {
        if row.is_empty() {
            return false;
        }
        if let Some(c) = pending.clone() {
            if let Some(pos) = c.find(row) {
                if pos <= 1 {
                    // matched at (or right after a wrap-space in) the head
                    let rest = c[pos + row.len()..].trim_start().to_string();
                    *pending = if rest.is_empty() { queue.pop_front() } else { Some(rest) };
                    return true;
                }
            }
        }
        false
    };
    let start = rows
        .iter()
        .position(|(l, _)| {
            let t = l.trim();
            !t.is_empty() && takes_user(t, &mut pending.clone(), &mut queue.clone())
        })
        .unwrap_or(rows.len());

    let mut msgs: Vec<ChatMessage> = Vec::new();
    let mut blanks = 0usize;
    // tool block state: bash closes on "Took"; read is header-only; write/edit
    // carry a body after one separator blank and close on the next blank
    let mut in_tool: Option<ToolKind> = None;
    let mut tool_body_started = false;
    for (line, italic) in &rows[start..] {
        let trimmed = line.trim();
        let is_noise = hr_re().is_match(line)
            || footer_re().is_match(line)
            || is_status_line(line, cwd_re(), ctx_re());
        if let Some(kind) = in_tool {
            if is_noise {
                in_tool = None;
                continue;
            }
            match kind {
                ToolKind::Bash => {
                    if let Some(m) = msgs.last_mut() {
                        if !trimmed.is_empty() {
                            m.text.push('\n');
                            m.text.push_str(trimmed);
                        }
                        if tool_took_re().is_match(trimmed) || m.text.lines().count() > 500 {
                            // runaway guard: a malformed footer must not
                            // swallow the rest of the transcript
                            in_tool = None;
                        }
                    }
                }
                ToolKind::Read => {
                    // header-only: pi elides the content; the first blank
                    // (or any next structure) ends the block
                    in_tool = None;
                }
                ToolKind::WriteEdit => {
                    if trimmed.is_empty() {
                        if tool_body_started {
                            in_tool = None; // blank after body ends the block
                        }
                        // else: separator blank between header and body
                    } else if let Some(m) = msgs.last_mut() {
                        tool_body_started = true;
                        m.text.push('\n');
                        m.text.push_str(trimmed);
                        if m.text.lines().count() > 500 {
                            in_tool = None;
                        }
                    }
                }
            }
            continue;
        }
        if !*italic {
            if let Some(kind) = tool_kind(trimmed) {
                if !is_noise {
                    // read is header-only (pi elides content): complete on push
                    in_tool = match kind {
                        ToolKind::Read => None,
                        _ => Some(kind),
                    };
                    tool_body_started = false;
                    blanks = 0;
                    msgs.push(ChatMessage {
                        role: "assistant".into(),
                        text: trimmed.to_string(),
                        thinking: false,
                        tool: true,
                    });
                    continue;
                }
            }
        }
        // (italic rows never start tools: pi renders real tool headers
        // normal-style, but reasoning often quotes "$ cmd" verbatim)
        if is_noise {
            continue;
        }
        if trimmed.is_empty() {
            blanks += 1;
            continue;
        }
        let had_blank = blanks > 0;
        blanks = 0;
        let role = if takes_user(trimmed, &mut pending, &mut queue) {
            "user"
        } else {
            "assistant"
        };
        // ponytail: multi-line wrapped sends won't exact-match (role falls
        // back to assistant); prefix-match on the first line if that bites.
        let same_group = msgs
            .last()
            .map(|m| {
                if m.thinking {
                    // a thinking block continues through paragraph breaks
                    // (blank lines) and absorbs directly-adjacent non-italic
                    // continuation fragments — pi's italic span can reset at
                    // line/chunk boundaries. Blank + non-italic (the answer,
                    // or a tool block handled above) ends it.
                    *italic || !had_blank
                } else {
                    m.role == role && !*italic && !m.tool
                }
            })
            .unwrap_or(false);
        match msgs.last_mut() {
            // thinking groups merge across blank lines (paragraph breaks);
            // everything else only merges while directly adjacent
            Some(m) if same_group && !m.text.is_empty() && (!had_blank || m.thinking) => {
                m.text.push('\n');
                m.text.push_str(trimmed);
            }
            _ => {
                // plain commentary chunk directly before a thinking block is
                // part of it: pi styles long reasoning inconsistently (first
                // paragraph italic, rest plain), so the anchor is the italic
                // row arriving, not the fragment's own style
                if *italic {
                    if let Some(prev) = msgs.last_mut() {
                        if !prev.tool && !prev.thinking && prev.role == "assistant" && !prev.text.is_empty()
                        {
                            prev.text.push_str(if had_blank { "\n\n" } else { "\n" });
                            prev.text.push_str(trimmed);
                            prev.thinking = true;
                            continue;
                        }
                    }
                }
                msgs.push(ChatMessage {
                    role: role.into(),
                    text: trimmed.to_string(),
                    thinking: *italic,
                    tool: false,
                })
            }
        }
    }
    (msgs, state)
}

fn is_status_line(line: &str, cwd_re: &Regex, ctx_re: &Regex) -> bool {
    cwd_re.is_match(line.trim()) || ctx_re.is_match(line)
}

fn parse_state(lines: &[&str], state: &mut AgentState) {
    for line in lines {
        let line: &str = line;
        if ctx_re().is_match(line) {
            if let Some(c) = ctx_re().captures(line) {
                state.context_pct = c[1].parse().ok();
                state.context_window = Some(c[2].to_string());
            }
            if let Some(t) = tokens_re().captures(line) {
                state.tokens_in = Some(t[1].to_string());
                state.tokens_out = Some(t[2].to_string());
                state.reasoning_tokens = t.get(3).map(|m| m.as_str().to_string());
                state.cache_pct = t.get(4).and_then(|m| m.as_str().parse().ok());
                state.cost = t.get(5).map(|m| m.as_str().to_string());
            }
            if let Some(m) = model_re().captures(line) {
                state.model = Some(m[1].to_string());
                state.thinking = Some(m[2].to_string());
            }
        } else if cwd_re().is_match(line.trim()) {
            state.cwd = Some(line.trim().to_string());
        } else if footer_re().is_match(line) {
            state.status = if line.trim_start().starts_with('○') {
                "idle".into()
            } else {
                "working".into()
            };
        }
    }
}

impl PiDriver {
    pub async fn spawn(project: &str) -> StdResult<Self, String> {
        // pi is an npm shim (pi.cmd on Windows) — CreateProcessW can't run
        // .cmd files directly, so go through cmd there. Regular TUI mode:
        // linear output we can turn into a chat transcript.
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
        Ok(Self {
            term,
            sent: Mutex::new(Vec::new()),
        })
    }

    /// termwright's builder-style methods return `Result<&Terminal>`; flatten.
    fn unit<T>(r: termwright::Result<T>) -> StdResult<(), String> {
        r.map(|_| ()).map_err(|e| e.to_string())
    }
}

#[async_trait::async_trait]
impl AgentDriver for PiDriver {
    async fn send_text(&self, text: &str) -> StdResult<(), String> {
        self.sent.lock().unwrap().push(text.to_string());
        Self::unit(self.term.send_raw(text.as_bytes()).await)?;
        Self::unit(self.term.enter().await)
    }

    async fn send_key(&self, key: &str) -> StdResult<(), String> {
        let k = match key {
            "enter" => Key::Enter,
            "escape" => Key::Escape,
            "tab" => Key::Tab,
            "up" => Key::Up,
            "down" => Key::Down,
            "left" => Key::Left,
            "right" => Key::Right,
            "ctrl+c" => Key::Ctrl('c'),
            "ctrl+d" => Key::Ctrl('d'),
            "ctrl+p" => Key::Ctrl('p'),
            "ctrl+o" => Key::Ctrl('o'),
            other => return Err(format!("unknown key '{other}'")),
        };
        Self::unit(self.term.send_key(k).await)
    }

    async fn snapshot(&self) -> StdResult<Snapshot, String> {
        // Real VT emulation of the pty stream, scrollback included — ConPTY
        // output is cursor-addressed, so line-splitting raw bytes is hopeless.
        let rows = self.term.full_rows_marked().await;
        let sent = self.sent.lock().unwrap().clone();
        let (messages, state) = extract(&rows, &sent);
        Ok(Snapshot {
            messages,
            exited: self.term.has_exited().await,
            state,
        })
    }

    async fn resize(&self, cols: u16, rows: u16) -> StdResult<(), String> {
        Self::unit(self.term.resize(cols, rows).await)
    }

    async fn shutdown(&self) -> StdResult<(), String> {
        // graceful first (works on Unix raw ptys; ConPTY on Windows swallows
        // ctrl bytes, so expect the kill path there)
        let _ = self.term.send_key(Key::Ctrl('c')).await;
        let _ = self.term.send_key(Key::Ctrl('d')).await;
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
                Ok(()) // killed, or already gone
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

    /// Fixture modeled on real captured pi regular-mode output (after VT
    /// emulation): startup noise, then a user echo, italic reasoning line,
    /// streamed assistant text, and status frames with a token-usage line.
    fn fixture() -> Vec<(String, bool)> {
        vec![
            ("Model scope: glm-5.2 ▀▀█ v1.6.0".into(), false),
            ("[Skills] ponytail".into(), false),
            ("────────────────────────────────────────────────".into(), false),
            ("E:\\coding\\other\\grinder".into(), false),
            ("0.0%/1.0M (auto)                                glm-5.3-flash • high".into(), false),
            ("○ 🐴  ponytail: ⚡  FULL".into(), false),
            ("".into(), false),
            (" Reply with exactly: hello".into(), false),
            ("── ⠙ Working ────────────────────".into(), false),
            ("The user wants".into(), true),
            ("to say hello.".into(), true),
            ("".into(), false),
            ("$ echo hello (timeout 10s)".into(), false),
            ("".into(), false),
            ("hello".into(), false),
            ("".into(), false),
            ("Took 0.1s".into(), false),
            ("read package.json:0-49".into(), false),
            ("".into(), false),
            ("write scratch-note.txt".into(), false),
            ("".into(), false),
            ("hi".into(), false),
            ("".into(), false),
            ("edit scratch-note.txt".into(), false),
            ("".into(), false),
            ("-1 hi".into(), false),
            ("+1 hello".into(), false),
            ("".into(), false),
            ("Checking the output now".into(), true),
            ("against expectations.".into(), true),
            ("".into(), false),
            ("The command printed hello.".into(), false),
            ("────────────────────────────────────────────────".into(), false),
            ("".into(), false),
            ("E:\\coding\\other\\grinder".into(), false),
            ("↑3.8k ↓18 R64 CH1.7% $0.001 0.4%/1.0M (auto)    glm-5.3-flash • high".into(), false),
            ("○ 🐴  ponytail: ⚡  FULL".into(), false),
        ]
    }

    #[test]
    fn extracts_chat_and_state() {
        let lines = fixture();
        let sent = vec!["Reply with exactly: hello".to_string()];
        let (msgs, st) = extract(&lines, &sent);
        assert_eq!(msgs.len(), 8, "got: {:?}", msgs);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].text, "Reply with exactly: hello");
        assert!(!msgs[0].thinking);
        assert_eq!(msgs[1].role, "assistant");
        assert!(msgs[1].thinking, "reasoning should be flagged: {:?}", msgs[1]);
        assert_eq!(msgs[1].text, "The user wants\nto say hello.");
        assert!(msgs[2].tool, "tool block should be flagged: {:?}", msgs[2]);
        assert!(!msgs[2].thinking);
        assert_eq!(
            msgs[2].text,
            "$ echo hello (timeout 10s)\nhello\nTook 0.1s"
        );
        assert!(msgs[3].tool, "read should be a tool: {:?}", msgs[3]);
        assert_eq!(msgs[3].text, "read package.json:0-49");
        assert!(msgs[4].tool, "write should be a tool: {:?}", msgs[4]);
        assert_eq!(msgs[4].text, "write scratch-note.txt\nhi");
        assert!(msgs[5].tool, "edit should be a tool: {:?}", msgs[5]);
        assert_eq!(msgs[5].text, "edit scratch-note.txt\n-1 hi\n+1 hello");
        assert!(msgs[6].thinking, "intermediate thinking after tool: {:?}", msgs[6]);
        assert_eq!(msgs[6].text, "Checking the output now\nagainst expectations.");
        assert!(!msgs[7].thinking);
        assert_eq!(msgs[7].text, "The command printed hello.");
        assert_eq!(st.status, "idle");
        assert_eq!(st.model.as_deref(), Some("glm-5.3-flash"));
        assert_eq!(st.thinking.as_deref(), Some("high"));
        assert_eq!(st.context_pct, Some(0.4));
        assert_eq!(st.context_window.as_deref(), Some("1.0M"));
        assert_eq!(st.cwd.as_deref(), Some("E:\\coding\\other\\grinder"));
        assert_eq!(st.tokens_in.as_deref(), Some("3.8k"));
        assert_eq!(st.tokens_out.as_deref(), Some("18"));
        assert_eq!(st.cost.as_deref(), Some("$0.001"));
    }

    #[test]
    fn short_first_message_anchors() {
        let rows = vec![
            ("Model scope: glm-5.2 (Ctrl+P to cycle)".to_string(), false),
            ("startup noise".into(), false),
            ("○ idle".into(), false),
            ("hi".into(), false),
            ("".into(), false),
            ("Hello! How can I help?".into(), false),
        ];
        let (msgs, _) = extract(&rows, &["hi".to_string()]);
        assert_eq!(msgs.len(), 2, "got: {:?}", msgs);
        assert_eq!(msgs[0].role, "user");
        assert_eq!(msgs[0].text, "hi");
        assert_eq!(msgs[1].role, "assistant");
    }

    #[test]
    fn verbatim_post_tool_reasoning_capture() {
        // copied from a live capture: think -> bash -> think -> answer
        let rows = vec![
            ("First think briefly about why 17*23 is 391. Then use bash to run: echo done. Then think again briefly about the".to_string(), false),
            ("output. Finally answer with one sentence.".into(), false),
            ("".into(), false),
            ("Simple arithmetic question with a trivial workflow attached: think briefly about why 17×23 = 391, run the echo".into(), true),
            ("command, then answer in one sentence. 17×23 works out to 391 because 17×20 is 340 and 17×3 is 51, which sum to 391.".into(), true),
            ("First step is running the bash command.".into(), true),
            ("".into(), false),
            ("$ echo done (timeout 10s)".into(), false),
            ("".into(), false),
            ("done".into(), false),
            ("".into(), false),
            ("Took 0.1s".into(), false),
            ("".into(), false),
            ("Why 1723 is 391: 1723 = 17*(20+3) = 340 + 51 = 391. Output was \"done\". One sentence answer combining the reasoning and".into(), true),
            ("result.".into(), true),
            ("".into(), false),
            ("17×23 = 391 because 17×20 is 340 plus 17×3 is 51, summing to 391, and the bash command output confirmed \"done\".".into(), false),
        ];
        let sent = vec!["First think briefly about why 17*23 is 391. Then use bash to run: echo done. Then think again briefly about the output. Finally answer with one sentence.".to_string()];
        let (msgs, _) = extract(&rows, &sent);
        for (i, m) in msgs.iter().enumerate() {
            println!("{i}: role={} thinking={} tool={} text={:?}", m.role, m.thinking, m.tool, m.text);
        }
        assert_eq!(msgs.len(), 5, "got: {:?}", msgs);
        assert_eq!(msgs[0].role, "user");
        assert!(msgs[1].thinking && !msgs[1].tool);
        assert!(msgs[2].tool, "tool not detected: {:?}", msgs[2]);
        assert!(msgs[3].thinking, "post-tool reasoning became text: {:?}", msgs[3]);
        assert!(!msgs[4].thinking && !msgs[4].tool);
    }

    #[test]
    fn plain_fragment_before_thinking_folds_into_it() {
        // live shape: tool -> plain fragment -> italic thinking -> tool -> plain answer
        let rows = vec![
            ("why is bold undetectable".into(), false),
            ("".into(), false),
            ("$ grep -ri bold/italic src".into(), false),
            ("".into(), false),
            ("Took 0.5s".into(), false),
            ("".into(), false),
            ("Now I can answer accurately.".into(), false),
            ("".into(), false),
            ("1. Bold text: vt100 fully parses SGR attributes per cell".into(), true),
            ("so the current helpers only surface plain text".into(), true),
            ("".into(), false),
            ("$ sed -n 140,200p screen.rs".into(), false),
            ("".into(), false),
            ("Took 0.2s".into(), false),
            ("".into(), false),
            ("Clear picture now. Answer:".into(), false),
            ("".into(), false),
            ("Bold and font size cannot be detected from a TUI grid.".into(), false),
        ];
        let sent = vec!["why is bold undetectable".to_string()];
        let (msgs, _) = extract(&rows, &sent);
        for (i, m) in msgs.iter().enumerate() {
            println!("{i}: thinking={} tool={} {}", m.thinking, m.tool, &m.text[..m.text.len().min(60)]);
        }
        let thinking: Vec<_> = msgs.iter().filter(|m| m.thinking).collect();
        assert_eq!(thinking.len(), 1);
        assert!(
            thinking[0].text.contains("Now I can answer accurately."),
            "fragment not folded into thinking: {:?}",
            thinking[0].text
        );
        assert!(thinking[0].text.contains("1. Bold text"));
        // plain answer after the last tool must stay visible text, not fold
        let texts: Vec<_> = msgs
            .iter()
            .filter(|m| !m.thinking && !m.tool && m.role == "assistant")
            .collect();
        assert_eq!(texts.len(), 2, "plain answer groups lost: {:?}", texts);
        assert!(texts[1].text.contains("cannot be detected"));
    }

    #[test]
    fn all_plain_after_tool_stays_answer_not_folded() {
        // live twtest7 capture: model emitted prose reasoning with NO italic
        // rows at all — pi renders it as text, so grinder must too (no
        // thinking anchor to fold into)
        let rows = vec![
            ("run echo hi and explain".into(), false),
            ("".into(), false),
            ("$ echo hi".into(), false),
            ("".into(), false),
            ("Took 0.1s".into(), false),
            ("".into(), false),
            ("The command echo hi was executed and produced the output hi.".into(), false),
            ("".into(), false),
            ("Let me consider what happened here in detail.".into(), false),
            ("".into(), false),
            ("So, the short answer: The output was hi, exactly as expected.".into(), false),
        ];
        let sent = vec!["run echo hi and explain".to_string()];
        let (msgs, _) = extract(&rows, &sent);
        let texts: Vec<_> = msgs
            .iter()
            .filter(|m| !m.thinking && !m.tool && m.role == "assistant")
            .collect();
        assert_eq!(texts.len(), 3, "plain prose wrongly folded: {:?}", msgs);
        assert!(msgs.iter().all(|m| !m.thinking));
    }

    #[test]
    fn italic_rows_quoting_commands_stay_reasoning() {
        // reasoning after a tool often quotes the command: "$ ls shows ..."
        let rows = vec![
            ("do it".to_string(), false),
            ("".into(), false),
            ("$ ls (timeout 10s)".into(), false),
            ("file1 file2".into(), false),
            ("Took 0.1s".into(), false),
            ("".into(), false),
            ("$ ls shows two files,".into(), true),
            ("so the build output is intact.".into(), true),
            ("".into(), false),
            ("There are two files.".into(), false),
        ];
        let (msgs, _) = extract(&rows, &["do it".to_string()]);
        assert_eq!(msgs.len(), 4, "got: {:?}", msgs);
        assert!(msgs[1].tool);
        assert!(msgs[2].thinking, "reasoning quoting $ swallowed as tool: {:?}", msgs[2]);
        assert_eq!(msgs[2].text, "$ ls shows two files,\nso the build output is intact.");
        assert!(!msgs[3].thinking);
        assert_eq!(msgs[3].text, "There are two files.");
    }

    #[test]
    fn wrapped_bash_header_still_a_tool() {
        // long command wraps; "(timeout ...)" lands on the second row
        let rows = vec![
            ("build it".to_string(), false),
            ("".into(), false),
            ("$ cargo build --release --target x86_64-pc-".to_string(), false),
            ("windows-msvc (timeout 120s)".into(), false),
            ("".into(), false),
            ("Compiling grinder v0.1.0".into(), false),
            ("Finished dev profile".into(), false),
            ("".into(), false),
            ("Took 1m 30s".into(), false),
            ("".into(), false),
            ("Build succeeded.".into(), false),
        ];
        let sent = vec!["build it".to_string()];
        let (msgs, _) = extract(&rows, &sent);
        assert_eq!(msgs.len(), 3, "got: {:?}", msgs);
        assert!(msgs[0].role == "user");
        assert!(msgs[1].tool, "wrapped header missed: {:?}", msgs[1]);
        assert!(msgs[1].text.starts_with("$ cargo build"));
        assert!(msgs[1].text.contains("(timeout 120s)"));
        assert!(msgs[1].text.contains("Took 1m 30s"));
        assert!(!msgs[2].tool);
        assert_eq!(msgs[2].text, "Build succeeded.");
    }

    #[test]
    fn tool_took_formats_close_block() {
        for took in ["Took 0.1s", "Took 45s", "Took 2m 5s", "Took 1h 2m 3s", "Took 59.9s"] {
            assert!(tool_took_re().is_match(took), "missed: {took}");
        }
        assert!(!tool_took_re().is_match("Took the liberty"));
        // a long-running tool must not swallow what follows
        let rows = vec![
            ("$ sleep 90 (timeout 120s)".to_string(), false),
            ("".into(), false),
            ("Took 1m 30s".into(), false),
            ("".into(), false),
            ("Done sleeping.".into(), false),
        ];
        let (msgs, _) = extract(&rows, &["$ sleep 90 (timeout 120s)".to_string()]);
        // note: the $ line here also matches `sent`, but tool-start wins first
        assert_eq!(msgs.len(), 2, "got: {:?}", msgs);
        assert!(msgs[0].tool);
        assert!(msgs[0].text.contains("Took 1m 30s"));
        assert_eq!(msgs[1].text, "Done sleeping.");
        assert!(!msgs[1].tool);
    }

    #[test]
    fn no_sent_anchor_means_empty_transcript() {
        let rows = vec![
            ("hello".to_string(), false),
            ("E:\\x".into(), false),
            ("○ idle".into(), false),
        ];
        let (msgs, st) = extract(&rows, &[]);
        assert!(msgs.is_empty()); // nothing sent yet -> nothing to show
        assert_eq!(st.status, "idle"); // footer still parsed
    }

    /// Real end-to-end: spawns the system pi, scrapes its output, quits it.
    /// Run explicitly: cargo test --lib -- --ignored
    #[tokio::test]
    #[ignore]
    async fn drives_real_pi() {
        let d = PiDriver::spawn(env!("CARGO_MANIFEST_DIR")).await.unwrap();
        // give pi time to render its first status frame
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        let snap = d.snapshot().await.unwrap();
        assert!(!snap.exited, "pi exited prematurely");
        assert_eq!(snap.state.status, "idle", "state: {:?}", snap.state);
        assert!(snap.state.model.is_some(), "no model scraped: {:?}", snap.state);
        assert!(snap.state.cwd.is_some(), "no cwd scraped: {:?}", snap.state);
        assert!(snap.messages.is_empty(), "startup noise leaked: {:?}", snap.messages);
        d.shutdown().await.unwrap();
        // termwright's exited flag doesn't flip on Windows after an external
        // kill; the guarantee is taskkill's status checked inside shutdown().
        if !cfg!(windows) {
            assert!(d.snapshot().await.unwrap().exited, "shutdown left pi running");
        }
    }
}

#[cfg(test)]
mod e2e_tests {
    use super::*;

    /// Full conversation e2e (costs one tiny LLM call). Run explicitly:
    /// cargo test --lib e2e_chat -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn e2e_chat() {
        let d = PiDriver::spawn(env!("CARGO_MANIFEST_DIR")).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        d.send_text("Read package.json with the read tool, then create a file probe-note.txt with content hi using the write tool, then edit probe-note.txt to say hello using the edit tool. Report each step.").await.unwrap();
        // wait for idle again (response finished)
        let mut n = 0;
        let snap = loop {
            tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
            let s = d.snapshot().await.unwrap();
            n += 1;
            if n % 5 == 0 {
                println!("poll: status='{}' msgs={}", s.state.status, s.messages.len());
            }
            if s.state.status == "idle" && s.messages.iter().any(|m| m.role == "assistant" && !m.thinking) {
                break s;
            }
        };
        println!("state: {:?}", snap.state);
        for m in &snap.messages {
            println!("[{}]{} {}", m.role, if m.thinking { "(thinking)" } else { "" }, m.text.replace('\n', " | "));
        }
        assert!(snap.messages.iter().any(|m| m.role == "user" && m.text.contains("probe-note")));
        assert!(snap.messages.iter().any(|m| m.role == "assistant" && !m.thinking && !m.tool && m.text.contains("hello")),
            "no answer: {:?}", snap.messages);
        assert!(snap.messages.iter().any(|m| m.tool && m.text.starts_with("read ")), "no read tool: {:?}", snap.messages);
        assert!(snap.messages.iter().any(|m| m.tool && m.text.starts_with("write ")), "no write tool: {:?}", snap.messages);
        assert!(snap.messages.iter().any(|m| m.tool && m.text.starts_with("edit ")), "no edit tool: {:?}", snap.messages);
        // Whether the model emits a reasoning block (rendered italic by pi) is
        // up to the model's mood — detection is covered by the fixture test;
        // here we only report it.
        let n_think = snap.messages.iter().filter(|m| m.thinking).count();
        println!("thinking groups: {n_think}");
        assert!(snap.state.tokens_out.is_some(), "no token usage scraped: {:?}", snap.state);
        d.shutdown().await.unwrap();
    }
}

#[cfg(test)]
mod streaming_tests {
    use super::*;
    use std::time::Instant;

    /// Verify live token streaming: assistant text must grow across polls
    /// while status == working. Run: cargo test --lib e2e_streaming -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn e2e_streaming() {
        let d = PiDriver::spawn(env!("CARGO_MANIFEST_DIR")).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(8)).await;
        d.send_text("Count from 1 to 15, one number per line, nothing else.").await.unwrap();
        let mut growth_events = 0;
        let mut last_len = 0usize;
        let deadline = Instant::now() + std::time::Duration::from_secs(60);
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let s = d.snapshot().await.unwrap();
            let assistant_len: usize = s.messages.iter().filter(|m| !m.thinking && !m.tool).map(|m| m.text.len()).sum();
            if s.state.status == "working" && assistant_len > last_len {
                growth_events += 1;
                println!("t+{:?} working assistant_chars={}", Instant::now().elapsed(), assistant_len);
            }
            last_len = assistant_len;
            if s.state.status == "idle" && assistant_len > 0 { break; }
            if Instant::now() > deadline { break; }
        }
        println!("growth events while working: {growth_events}");
        assert!(growth_events >= 2, "no streaming observed — text only appeared at completion");
        d.shutdown().await.unwrap();
    }
}
