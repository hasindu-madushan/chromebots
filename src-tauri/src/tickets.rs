use crate::agents;
use crate::db::Db;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::task::JoinHandle;

/// One background run per submitted ticket: owns the agent session, sends
/// the wrapped task, waits for the turn to end, then harvests status.md.
pub struct Runners {
    runs: Mutex<HashMap<String, RunHandle>>,
}

struct RunHandle {
    cancel: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

impl Runners {
    pub fn new() -> Self {
        Self {
            runs: Mutex::new(HashMap::new()),
        }
    }

    pub fn is_running(&self, ticket: &str) -> bool {
        self.runs
            .lock()
            .unwrap()
            .get(ticket)
            .map(|r| !r.handle.is_finished())
            .unwrap_or(false)
    }

    pub fn spawn(&self, ticket: &str, db: Arc<Db>) -> Result<(), String> {
        let mut runs = self.runs.lock().unwrap();
        if runs.get(ticket).map(|r| !r.handle.is_finished()).unwrap_or(false) {
            return Err("ticket is already running".into());
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let handle = tokio::spawn(run_ticket(ticket.to_string(), db, cancel.clone()));
        runs.insert(
            ticket.to_string(),
            RunHandle { cancel, handle },
        );
        Ok(())
    }

    /// Signal cancellation; the runner marks the ticket cancelled itself.
    pub fn cancel(&self, ticket: &str) -> bool {
        self.runs
            .lock()
            .unwrap()
            .get(ticket)
            .map(|r| r.cancel.store(true, Ordering::Relaxed))
            .is_some()
    }

    /// Best-effort cleanup on app exit.
    pub fn stop_all(&self) {
        for r in self.runs.lock().unwrap().values() {
            r.cancel.store(true, Ordering::Relaxed);
        }
    }
}

fn status_file(project: &str, ticket: &str) -> PathBuf {
    PathBuf::from(project).join("grinder").join("tickets").join(ticket).join("status.md")
}

/// The wrapper prompt: task + instructions to report back via status.md.
pub fn wrap_task(id: &str, title: &str, task: &str) -> String {
    format!(
        "You are grinder agent working on ticket {id}: {title}\n\n\
         # Task\n\n{task}\n\n\
         # Completion\n\n\
         When finished (or blocked, or if you cannot complete the task), write a \
         markdown file to `grinder/tickets/{id}/status.md` with exactly this format:\n\n\
         ---\nstatus: done\n---\n\n\
         <your final response to the user, in markdown>\n\n\
         The status must be one of: done, blocked (you need input from the user), \
         failed (the task cannot be completed).\n\
         Write that file, then reply with just: saved"
    )
}

/// Parse status.md: optional `key: value` frontmatter between `---` lines,
/// body = everything after. Returns (status, body).
pub fn parse_status_md(text: &str) -> (String, String) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return ("done".into(), text.trim().to_string());
    }
    let mut status = String::from("done");
    for line in lines.by_ref() {
        let t = line.trim();
        if t == "---" {
            break;
        }
        if let Some((k, v)) = t.split_once(':') {
            if k.trim() == "status" {
                status = v.trim().to_lowercase();
            }
        }
    }
    let body = lines.collect::<Vec<_>>().join("\n").trim().to_string();
    let status = match status.as_str() {
        "done" | "blocked" | "failed" => status,
        _ => "done".to_string(),
    };
    (status, body)
}

async fn wait_ready(d: &dyn agents::AgentDriver) -> Result<(), String> {
    for _ in 0..40 {
        match d.state().await {
            Ok(s) if s.exited => return Err("agent exited during startup".into()),
            Ok(s) if s.status != "unknown" => return Ok(()),
            _ => tokio::time::sleep(std::time::Duration::from_millis(500)).await,
        }
    }
    Err("agent did not become ready in 20s".into())
}

/// Send text and wait for the turn to end (working -> idle).
/// Returns the final error text if the TUI showed a NEW red error this turn
/// (stale errors from earlier turns linger in scrollback).
/// `on_state` is called with every polled state (live sidebar updates).
async fn send_and_wait(
    d: &dyn agents::AgentDriver,
    text: &str,
    cancel: &AtomicBool,
    timeout: std::time::Duration,
    mut on_state: impl FnMut(&agents::DriverState),
) -> Result<Option<String>, String> {
    let pre_err = d.state().await.map(|s| s.error.clone()).unwrap_or(None);
    // bracketed paste so newlines in the task don't submit early
    let paste = format!("\x1b[200~{text}\x1b[201~");
    d.send_text(&paste).await?;
    let mut saw_working = false;
    let mut last_log = tokio::time::Instant::now() - std::time::Duration::from_secs(15);
    let mut last_nudge = tokio::time::Instant::now();
    let started = tokio::time::Instant::now();
    let deadline = started + timeout;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        if tokio::time::Instant::now() > deadline {
            return Err(format!("turn did not finish in {}s", timeout.as_secs()));
        }
        let s = d.state().await?;
        on_state(&s);
        if s.exited {
            return Err("agent exited during the turn".into());
        }
        if s.status == "working" {
            saw_working = true;
        }
        if saw_working && s.status == "idle" {
            return Ok(if s.error == pre_err { None } else { s.error });
        }
        // startup dialogs (update notices etc.) can swallow the first Enter:
        // if the turn never started, press Enter again — a no-op on an
        // already-submitted turn since the input box is empty then
        if !saw_working
            && s.status == "idle"
            && started.elapsed() > std::time::Duration::from_secs(20)
            && last_nudge.elapsed() > std::time::Duration::from_secs(20)
        {
            last_nudge = tokio::time::Instant::now();
            eprintln!("grinder: turn never started, nudging Enter");
            d.send_text("").await?;
        }
        if last_log.elapsed() >= std::time::Duration::from_secs(15) {
            last_log = tokio::time::Instant::now();
            eprintln!(
                "grinder: ticket turn in progress (status={}, ctx={:?})",
                s.status, s.context_pct
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
}

async fn run_ticket(id: String, db: Arc<Db>, cancel: Arc<AtomicBool>) {
    let t = match db.ticket(&id) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("grinder: run_ticket: {e}");
            return;
        }
    };
    let fail = |msg: String, db: &Arc<Db>, id: &str| {
        let _ = db.add_comment(id, "system", &msg);
        let _ = db.set_ticket_status(id, "failed");
    };
    let driver = match agents::create_driver(&t.agent, &t.project).await {
        Ok(d) => d,
        Err(e) => return fail(e, &db, &id),
    };
    if let Err(e) = wait_ready(driver.as_ref()).await {
        let _ = driver.shutdown().await;
        return fail(e, &db, &id);
    }
    // optional model/reasoning override via pi's /model command
    if let Some(m) = &t.model {
        match send_and_wait(
            driver.as_ref(),
            &format!("/model {m}"),
            &cancel,
            std::time::Duration::from_secs(120),
            |_| {},
        )
        .await
        {
            Ok(None) => {}
            Ok(Some(err)) => {
                let _ = driver.shutdown().await;
                return fail(format!("/model {m}: {err}"), &db, &id);
            }
            Err(e) if e == "cancelled" => {
                let _ = driver.shutdown().await;
                let _ = db.set_ticket_status(&id, "cancelled");
                return;
            }
            Err(e) => {
                let _ = driver.shutdown().await;
                return fail(format!("/model {m}: {e}"), &db, &id);
            }
        }
    }
    let live = |s: &agents::DriverState| {
        let _ = db.set_ticket_live(
            &id,
            s.model.as_deref(),
            s.reasoning.as_deref(),
            s.context_pct,
            s.context_window.as_deref(),
        );
    };
    let turn_err = match send_and_wait(
        driver.as_ref(),
        &wrap_task(&t.id, &t.title, &t.task),
        &cancel,
        std::time::Duration::from_secs(30 * 60),
        live,
    )
    .await
    {
        Ok(e) => e,
        Err(e) => {
            let _ = driver.shutdown().await;
            if e == "cancelled" {
                let _ = db.set_ticket_status(&id, "cancelled");
            } else {
                fail(e, &db, &id);
            }
            return;
        }
    };
    if let Some(err) = turn_err {
        let _ = driver.shutdown().await;
        return fail(format!("agent error: {err}"), &db, &id);
    }
    // turn ended — harvest status.md (agent may write it a moment later)
    let path = status_file(&t.project, &t.id);
    let mut md = None;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(120);
    while tokio::time::Instant::now() < deadline {
        if cancel.load(Ordering::Relaxed) {
            let _ = driver.shutdown().await;
            let _ = db.set_ticket_status(&id, "cancelled");
            return;
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => {
                md = Some(text);
                break;
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_secs(1)).await,
        }
    }
    let _ = driver.shutdown().await;
    match md {
        Some(text) => {
            let (status, body) = parse_status_md(&text);
            if !body.is_empty() {
                let _ = db.add_comment(&id, "agent", &body);
            }
            let _ = db.set_ticket_status(&id, &status);
        }
        None => fail(
            "agent finished but grinder/tickets/…/status.md was not written".to_string(),
            &db,
            &id,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_contains_task_and_file_target() {
        let p = wrap_task("t1", "fix bug", "do the thing");
        assert!(p.contains("do the thing"));
        assert!(p.contains("grinder/tickets/t1/status.md"));
        assert!(p.contains("status: done"));
    }

    #[test]
    fn parses_frontmatter_and_body() {
        let (s, b) = parse_status_md("---\nstatus: blocked\n---\n\nneed more info\nplease");
        assert_eq!(s, "blocked");
        assert_eq!(b, "need more info\nplease");
        let (s, b) = parse_status_md("---\nstatus: Failed \n---\ndone stuff");
        assert_eq!(s, "failed");
        assert_eq!(b, "done stuff");
        // unknown status falls back to done
        let (s, _) = parse_status_md("---\nstatus: weird\n---\nbody");
        assert_eq!(s, "done");
        // no frontmatter: whole text is the body
        let (s, b) = parse_status_md("just an answer");
        assert_eq!(s, "done");
        assert_eq!(b, "just an answer");
    }

    #[test]
    fn status_file_path() {
        let p = status_file("E:/proj", "t9");
        let s = p.to_string_lossy().replace('\\', "/");
        assert_eq!(s, "E:/proj/grinder/tickets/t9/status.md");
    }

    /// Full ticket e2e (costs one small LLM call). Run explicitly:
    /// cargo test --lib e2e_ticket_flow -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn e2e_ticket_flow() {
        use crate::db::Db;
        let dir = std::env::temp_dir().join("grinder-e2e-ticket");
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Db::open(&dir.join("test.db")).unwrap());
        let t = db
            .create_ticket(
                dir.to_str().unwrap(),
                "hello file",
                "Create a file named hi.txt containing the single word hi, then finish.
                This task text spans multiple lines
                to exercise bracketed paste.",
                "pi",
                None,
            )
            .unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        run_ticket(t.id.clone(), db.clone(), cancel).await;
        let done = db.ticket(&t.id).unwrap();
        println!("status: {} live: {:?}", done.status, done.live_model);
        for c in db.comments(&t.id).unwrap() {
            println!("[{}] {}", c.author, c.text);
        }
        assert_eq!(done.status, "done", "ticket did not finish cleanly");
        assert!(status_file(&done.project, &done.id).exists(), "status.md missing");
        assert!(dir.join("hi.txt").exists(), "agent never created hi.txt");
        assert!(!db.comments(&t.id).unwrap().is_empty(), "no agent comment");
    }
}
