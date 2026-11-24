use crate::agents;
use crate::db::{Db, Ticket};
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
    PathBuf::from(project).join("chromebots").join("tickets").join(ticket).join("status.md")
}

/// The wrapper prompt: task + instructions to report back via status.md.
pub fn wrap_task(id: &str, title: &str, task: &str) -> String {
    format!(
        "You are chromebots agent working on ticket {id}: {title}\n\n\
         # Task\n\n{task}\n\n\
         # Completion\n\n\
         When finished (or blocked, or if you cannot complete the task), write a \
         markdown file to `chromebots/tickets/{id}/status.md` with exactly this format:\n\n\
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
            eprintln!("chromebots: turn never started, nudging Enter");
            d.send_text("").await?;
        }
        if last_log.elapsed() >= std::time::Duration::from_secs(15) {
            last_log = tokio::time::Instant::now();
            eprintln!(
                "chromebots: ticket turn in progress (status={}, ctx={:?})",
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
            eprintln!("chromebots: run_ticket: {e}");
            return;
        }
    };
    let fail = |msg: String, db: &Arc<Db>, id: &str| {
        let _ = db.add_comment(id, "system", &msg);
        let _ = db.set_ticket_status(id, "failed");
    };
    let (agent, opts) = match launch_options(&db, &t.bot) {
        Ok(o) => o,
        Err(e) => return fail(e, &db, &id),
    };
    let driver = match agents::create_driver(&agent, &t.project, &opts).await {
        Ok(d) => d,
        Err(e) => return fail(e, &db, &id),
    };
    if let Err(e) = wait_ready(driver.as_ref()).await {
        let _ = driver.shutdown().await;
        return fail(e, &db, &id);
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
            if status == "done" {
                import_bot_def(&t, &db).await;
            }
        }
        None => fail(
            "agent finished but chromebots/tickets/…/status.md was not written".to_string(),
            &db,
            &id,
        ),
    }
}

/// Bot -> (agent id, provider-agnostic launch settings). The bot's prompt is
/// appended to the agent's own instructions. Boss is the exception: its prompt
/// is built here and it runs with the agent's own default tool selection.
fn launch_options(db: &Db, bot_id: &str) -> Result<(String, agents::LaunchOptions), String> {
    let bot = crate::bots::get(db, bot_id)?;
    let is_boss = bot.id == crate::bots::BOSS_ID;
    Ok((
        bot.agent.clone(),
        agents::LaunchOptions {
            model: bot.model.clone(),
            thinking: bot.reasoning.clone(),
            tools: if is_boss { None } else { Some(bot.tools.clone()) },
            system_prompt: Some(if is_boss {
                crate::bots::boss_prompt(db, &bot.agent)
            } else {
                bot.prompt.clone()
            }),
        },
    ))
}

/// Parse the `bot.md` an agent wrote for ticket `t`: an omitted `tools` line
/// resolves to the agent's real defaults, unknown tool names are dropped.
/// Returns the definition and the dropped names.
pub async fn read_bot_def(db: &Db, t: &Ticket) -> Result<(crate::db::Bot, Vec<String>), String> {
    let designer = crate::bots::get(db, &t.bot)?;
    let known = agents::tools(&designer.agent, &t.project).await?;
    let text = std::fs::read_to_string(crate::bots::bot_def_path(&t.project, &t.id))
        .map_err(|_| "no bot definition was written for this ticket".to_string())?;
    let mut def =
        crate::bots::parse_bot_md(&text, &designer.agent, &agents::default_tools(&known))?;
    let dropped = crate::bots::unknown_tools(&def.tools, &known);
    def.tools.retain(|t| known.iter().any(|k| &k.id == t));
    Ok((def, dropped))
}

/// A finished user ticket may carry `bot.md`: a bot the agent designed.
/// Internal tickets leave the file for the UI to read instead.
async fn import_bot_def(t: &Ticket, db: &Db) {
    if t.internal {
        return;
    }
    if !crate::bots::bot_def_path(&t.project, &t.id).exists() {
        return;
    }
    let msg = match read_bot_def(db, t).await {
        Ok((def, dropped)) => {
            let mut msg = match db.import_bot(&def) {
                Ok(b) => format!("Bot '{}' saved", b.name),
                Err(e) => format!("bot.md ignored: {e}"),
            };
            if !dropped.is_empty() {
                msg.push_str(&format!("; ignored unknown tools: {}", dropped.join(", ")));
            }
            msg
        }
        Err(e) => format!("bot.md ignored: {e}"),
    };
    let _ = db.add_comment(&t.id, "system", &msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_db() -> Db {
        let path = std::env::temp_dir().join(format!(
            "chromebots-launch-{}-{:x}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        Db::open(&path).unwrap()
    }

    #[test]
    fn launch_options_follow_the_bot() {
        let db = tmp_db();
        let bot = db
            .save_bot(&crate::db::Bot {
                id: String::new(),
                name: "t".into(),
                responsibility: String::new(),
                prompt: "be terse".into(),
                agent: "pi".into(),
                scope: "global".into(),
                projects: vec![],
                model: Some("a/b".into()),
                reasoning: Some("high".into()),
                tools: vec!["grep".into()],
                avatar: "x".as_bytes().to_vec(),
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        let (agent, o) = launch_options(&db, &bot.id).unwrap();
        assert_eq!(agent, "pi");
        assert_eq!(o.tools.as_deref(), Some(&["grep".to_string()][..]));
        assert_eq!(o.model.as_deref(), Some("a/b"));
        assert_eq!(o.thinking.as_deref(), Some("high"));
        assert_eq!(o.system_prompt.as_deref(), Some("be terse"));

        // Boss: prompt built here, agent default tools, only agent/model configurable
        let (_, o) = launch_options(&db, "boss").unwrap();
        assert_eq!(o.tools, None, "Boss runs with the agent's default tools");
        assert!(o.system_prompt.as_deref().unwrap().starts_with("You are Boss"));
        assert_eq!(o.model, None);
        crate::bots::set_boss(&db, "pi", Some("x/y")).unwrap();
        assert_eq!(launch_options(&db, "boss").unwrap().1.model.as_deref(), Some("x/y"));
        assert!(launch_options(&db, "missing").is_err());
        assert!(launch_options(&db, "missing").is_err());
    }

    #[test]
    fn prompt_contains_task_and_file_target() {
        let p = wrap_task("t1", "fix bug", "do the thing");
        assert!(p.contains("do the thing"));
        assert!(p.contains("chromebots/tickets/t1/status.md"));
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
        assert_eq!(s, "E:/proj/chromebots/tickets/t9/status.md");
    }

    /// Full ticket e2e (costs one small LLM call). Run explicitly:
    /// cargo test --lib e2e_ticket_flow -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn e2e_ticket_flow() {
        use crate::db::Db;
        let dir = std::env::temp_dir().join("chromebots-e2e-ticket");
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Db::open(&dir.join("test.db")).unwrap());
        let t = db
            .create_ticket(
                dir.to_str().unwrap(),
                "hello file",
                "Create a file named hi.txt containing the single word hi, then finish.
                This task text spans multiple lines
                to exercise bracketed paste.",
                "boss",
                false,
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

    /// Boss designs a bot end to end (costs one LLM call). Run explicitly:
    /// cargo test --lib e2e_bot_design -- --ignored --nocapture
    #[tokio::test]
    #[ignore]
    async fn e2e_bot_design() {
        use crate::db::Db;
        let dir = std::env::temp_dir().join("chromebots-e2e-bot");
        std::fs::create_dir_all(&dir).unwrap();
        let db = Arc::new(Db::open(&dir.join("test.db")).unwrap());
        let t = db
            .create_ticket(
                dir.to_str().unwrap(),
                "design bot greeter",
                &crate::bots::design_task("Greeter", "Greets the user warmly and asks how their day is going"),
                "boss",
                true,
            )
            .unwrap();
        run_ticket(t.id.clone(), db.clone(), Arc::new(AtomicBool::new(false))).await;
        let done = db.ticket(&t.id).unwrap();
        for c in db.comments(&t.id).unwrap() {
            println!("[{}] {}", c.author, c.text);
        }
        assert_eq!(done.status, "done", "design ticket did not finish cleanly");
        let text = std::fs::read_to_string(crate::bots::bot_def_path(&done.project, &done.id))
            .expect("Boss did not write bot.md");
        println!("--- bot.md ---\n{text}");
        let (def, _) = read_bot_def(&db, &done).await.unwrap();
        assert_eq!(def.name.to_lowercase(), "greeter");
        assert!(!def.prompt.is_empty());
        assert!(def.model.is_none(), "the model is the user's choice, Boss must not set it");
        // whatever Boss decided must survive the parse (empty = no tools)
        println!("parsed tools: {:?}", def.tools);
        assert!(db.bots_for(None).unwrap().is_empty(), "internal ticket must not import a bot");
    }
}
