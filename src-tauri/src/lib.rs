mod agents;
mod bots;
mod db;
mod tickets;

use db::{Comment, Project, Ticket};
use serde::Serialize;
use std::sync::Arc;
use tauri::State;

#[derive(Clone)]
struct App {
    db: Arc<db::Db>,
    runners: Arc<tickets::Runners>,
}

#[tauri::command]
async fn detect_agents() -> Vec<agents::AgentInfo> {
    agents::catalog()
}

/// `.env` `DEBUG=true` shows internal tickets (and anything else debug-gated).
fn debug_enabled() -> bool {
    let cwd = std::env::current_dir().unwrap_or_default();
    let exe = std::env::current_exe().unwrap_or_default();
    // `.env` next to the exe (installed), else the nearest one walking up from
    // the cwd: `tauri dev` starts the app in src-tauri/, the file is at the repo root
    let text = [exe.parent().unwrap_or(&cwd)]
        .into_iter()
        .chain(cwd.ancestors())
        .find_map(|dir| std::fs::read_to_string(dir.join(".env")).ok())
        .unwrap_or_default();
    env_flag(&text, "DEBUG")
}

/// Minimal `.env` parser: `KEY=value` lines, `#` comments, optional quotes.
fn env_flag(text: &str, key: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim();
        if l.starts_with('#') {
            return false;
        }
        l.trim_start_matches("export ")
            .split_once('=')
            .is_some_and(|(k, v)| k.trim() == key && matches!(v.trim().trim_matches('"'), "1" | "true" | "TRUE"))
    })
}

#[cfg(test)]
mod tests {
    use super::{db, submit, tickets, App, env_flag};

    fn app() -> (App, String) {
        let dir = std::env::temp_dir().join(format!(
            "chromebots-submit-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let db = db::Db::open(&dir.join("chromebots.db")).unwrap();
        let app = App {
            db: std::sync::Arc::new(db),
            runners: std::sync::Arc::new(tickets::Runners::new()),
        };
        (app, dir.to_string_lossy().replace('\\', "/"))
    }

    fn bot(db: &db::Db, name: &str, scope: &str, projects: &[&str]) -> db::Bot {
        db.save_bot(&db::Bot {
            id: String::new(),
            name: name.into(),
            responsibility: String::new(),
            prompt: "p".into(),
            agent: "pi".into(),
            model: None,
            reasoning: None,
            tools: vec![],
            scope: scope.into(),
            projects: projects.iter().map(|p| p.to_string()).collect(),
            avatar: "x".as_bytes().to_vec(),
            created_at: 0,
            updated_at: 0,
        })
        .unwrap()
    }

    fn draft(db: &db::Db, project: &str, bot: &str) -> String {
        db.create_ticket(project, "t", "task", bot, false).unwrap().id
    }

    /// The scope is enforced where a run starts, not only in the UI list.
    #[test]
    fn submit_refuses_a_bot_that_is_not_available_in_the_project() {
        let (app, proj) = app();
        let scoped = bot(&app.db, "scoped", "project", &["E:/elsewhere"]);
        let global = bot(&app.db, "global", "global", &[]);

        let t = draft(&app.db, &proj, &scoped.id);
        let err = submit(&app, &t).unwrap_err();
        assert!(
            err.contains("is not available in") && err.contains("scoped"),
            "a scoped bot must not run in another project: {err}"
        );
        assert!(!app.runners.is_running(&t), "nothing was spawned");

        // The allowed case. pi is installed on dev machines, so with agent "pi"
        // submit would go on to spawn a real session — so the global bot uses
        // an agent nothing provides: it passes the scope check and is stopped
        // by the very next one, which proves the scope check let it through.
        let ghost = bot(&app.db, "ghost", "global", &[]);
        let mut ghost = app.db.bot(&ghost.id).unwrap();
        ghost.agent = "no-such-agent".into();
        app.db.save_bot(&ghost).unwrap();
        let t = draft(&app.db, &proj, &ghost.id);
        let err = submit(&app, &t).unwrap_err();
        assert!(
            err.contains("no-such-agent is not available"),
            "a global bot must get past the scope check: {err}"
        );
        assert!(!app.runners.is_running(&t), "nothing was spawned");

        // narrowing a bot after a ticket was drafted is caught at submit too
        let t = draft(&app.db, &proj, &global.id);
        let mut narrowed = app.db.bot(&global.id).unwrap();
        narrowed.scope = "project".into();
        narrowed.projects = vec!["E:/elsewhere".into()];
        app.db.save_bot(&narrowed).unwrap();
        assert!(submit(&app, &t).unwrap_err().contains("not available"));
    }

    #[test]
    fn env_flag_parsing() {
        let env = "# DEBUG=true
FOO=1
export DEBUG = \"true\"
DEBUGX=false
";
        assert!(env_flag(env, "DEBUG"));
        assert!(env_flag("DEBUG=1", "DEBUG"));
        assert!(!env_flag("DEBUG=false
DEBUGGER=1", "DEBUG"));
        assert!(!env_flag("", "DEBUG"));
    }
}

#[tauri::command]
async fn create_project(parent: String, name: String) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("project name is empty".into());
    }
    if name.contains('/') || name.contains('\\') {
        return Err("project name must not contain path separators".into());
    }
    let dir = std::path::Path::new(&parent).join(name);
    if dir.exists() {
        return Err(format!("'{}' already exists", dir.display()));
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("failed to create project: {e}"))?;
    Ok(dir.to_string_lossy().into_owned())
}

#[tauri::command]
async fn clone_project(app: State<'_, App>, url: String, parent: String) -> Result<String, String> {
    let url = url.trim().trim_end_matches('/');
    if url.is_empty() {
        return Err("clone url is empty".into());
    }
    if which::which("git").is_err() {
        return Err("git was not found on PATH".into());
    }
    // repo name from url: .../chromebots.git -> chromebots
    let name = url
        .rsplit(|c: char| c == '/' || c == '\\')
        .next()
        .unwrap_or("")
        .trim_end_matches(".git");
    if name.is_empty() {
        return Err(format!("could not derive a project name from '{url}'"));
    }
    let dir = std::path::Path::new(&parent).join(name);
    if dir.exists() {
        return Err(format!("'{}' already exists", dir.display()));
    }
    let out = tokio::process::Command::new("git")
        .args(["clone", "--", url])
        .arg(&dir)
        .output()
        .await
        .map_err(|e| format!("failed to run git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git clone failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    app.db.touch_project(&dir.to_string_lossy())?;
    Ok(dir.to_string_lossy().into_owned())
}

#[tauri::command]
async fn recent_projects(app: State<'_, App>) -> Result<Vec<Project>, String> {
    app.db.recent_projects()
}

/* ---------------- bots ---------------- */

/// What the bot form needs to pick from, for one agent provider.
#[derive(Serialize)]
pub struct BotOptions {
    /// `provider/model` ids the agent's CLI reports
    pub models: Vec<String>,
    pub reasoning: Vec<String>,
    pub tools: Vec<agents::ToolInfo>,
    /// default avatars (SVG bytes)
    pub avatars: Vec<Vec<u8>>,
    /// set when the model list could not be read (agent missing, offline)
    pub error: Option<String>,
}

/// Bots for `project`: Boss, global bots, and project-scoped ones naming it.
/// Without a project (start screen) every bot is returned.
#[tauri::command]
async fn bots_list(
    app: State<'_, App>,
    project: Option<String>,
) -> Result<Vec<db::Bot>, String> {
    bots::all(&app.db, project.as_deref())
}

/// Save a user bot. Tools are checked against what the agent really offers.
#[tauri::command]
async fn bot_save(app: State<'_, App>, bot: db::Bot, cwd: String) -> Result<db::Bot, String> {
    if bot.id != bots::BOSS_ID && !bot.tools.is_empty() {
        let unknown = bots::unknown_tools(&bot.tools, &agents::tools(&bot.agent, &cwd).await?);
        if !unknown.is_empty() {
            return Err(format!(
                "{} does not offer tool(s): {}",
                bot.agent,
                unknown.join(", ")
            ));
        }
    }
    app.db.save_bot(&bot)
}

#[tauri::command]
async fn bot_delete(app: State<'_, App>, id: String) -> Result<(), String> {
    app.db.delete_bot(&id)
}

/// The only configurable part of Boss.
#[tauri::command]
async fn boss_save(
    app: State<'_, App>,
    agent: String,
    model: Option<String>,
) -> Result<db::Bot, String> {
    bots::set_boss(&app.db, &agent, model.as_deref())?;
    Ok(bots::boss(&app.db))
}

/// What the bot form needs to pick from, straight from the agent provider.
/// Every tool id is remembered so Boss can name tools when designing bots.
#[tauri::command]
async fn bot_options(
    app: State<'_, App>,
    agent: String,
    cwd: String,
) -> Result<BotOptions, String> {
    let mut error = None;
    let tools = match agents::tools(&agent, &cwd).await {
        Ok(t) => t,
        Err(e) => {
            error = Some(e);
            vec![]
        }
    };
    if !tools.is_empty() {
        let ids = tools
            .iter()
            .map(|t| t.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        app.db.set_setting(&format!("tools:{agent}"), &ids)?;
    }
    let models = match agents::list_models(&agent).await {
        Ok(m) => m,
        Err(e) => {
            error = error.or(Some(e));
            vec![]
        }
    };
    Ok(BotOptions {
        models,
        reasoning: agents::thinking_levels(&agent).unwrap_or_default(),
        tools,
        avatars: (0..bots::avatar_count()).map(bots::default_avatar).collect(),
        error,
    })
}

/// Boss designs a bot (system prompt, tools, model) for the bot form: runs as
/// a hidden ticket that writes `chromebots/tickets/<id>/bot.md`; the form reads
/// it back with `ticket_bot_def` once the ticket is done.
#[tauri::command]
async fn bot_generate(
    app: State<'_, App>,
    project: String,
    name: String,
    responsibility: String,
) -> Result<Ticket, String> {
    let (name, responsibility) = (name.trim(), responsibility.trim());
    if name.is_empty() {
        return Err("bot name is empty".into());
    }
    if responsibility.is_empty() {
        return Err("describe what the bot is responsible for first".into());
    }
    let t = app.db.create_ticket(
        &project,
        &format!("design bot {name}"),
        &bots::design_task(name, responsibility),
        bots::BOSS_ID,
        true,
    )?;
    submit(&app, &t.id)?;
    Ok(t)
}

/// The bot definition an agent wrote for ticket `id`, if any.
#[tauri::command]
async fn ticket_bot_def(app: State<'_, App>, id: String) -> Result<db::Bot, String> {
    let t = app.db.ticket(&id)?;
    tickets::read_bot_def(&app.db, &t).await.map(|(bot, _)| bot)
}

#[tauri::command]
async fn get_last_project(app: State<'_, App>) -> Result<Option<String>, String> {
    Ok(app.db.setting("last_project"))
}

/// Open a project: remember it and return its tickets.
#[tauri::command]
async fn open_project(app: State<'_, App>, path: String) -> Result<Vec<Ticket>, String> {
    if !std::path::Path::new(&path).is_dir() {
        return Err(format!("'{}' is not a directory", path));
    }
    app.db.set_setting("last_project", &path)?;
    app.db.touch_project(&path)?;
    let debug = debug_enabled();
    app.db.tickets(&path, debug)
}

#[tauri::command]
async fn ticket_create(
    app: State<'_, App>,
    project: String,
    title: String,
    task: String,
    bot: String,
) -> Result<Ticket, String> {
    if title.trim().is_empty() {
        return Err("title is empty".into());
    }
    if task.trim().is_empty() {
        return Err("task is empty".into());
    }
    let b = bots::get(&app.db, &bot)?;
    if !app.db.bot_available_in(&b, &project) {
        return Err(format!("bot '{}' is not available in this project", b.name));
    }
    app.db
        .create_ticket(&project, title.trim(), &task, &bot, false)
}

#[tauri::command]
async fn ticket_list(app: State<'_, App>, project: String) -> Result<Vec<Ticket>, String> {
    let debug = debug_enabled();
    app.db.tickets(&project, debug)
}

#[tauri::command]
async fn ticket_get(
    app: State<'_, App>,
    id: String,
) -> Result<(Ticket, Vec<Comment>), String> {
    let t = app.db.ticket(&id)?;
    let c = app.db.comments(&id)?;
    Ok((t, c))
}

fn submit(app: &App, id: &str) -> Result<(), String> {
    let t = app.db.ticket(id)?;
    if app.runners.is_running(id) {
        return Err("ticket is already running".into());
    }
    if t.status == "in_progress" {
        return Err("ticket is already in progress".into());
    }
    if !std::path::Path::new(&t.project).is_dir() {
        return Err(format!("project '{}' is gone", t.project));
    }
    let bot = bots::get(&app.db, &t.bot)?;
    if !app.db.bot_available_in(&bot, &t.project) {
        return Err(format!(
            "bot '{}' is not available in '{}' anymore",
            bot.name, t.project
        ));
    }
    if !agents::catalog()
        .iter()
        .any(|a| a.id == bot.agent && a.enabled && a.installed)
    {
        return Err(format!("{} is not available", bot.agent));
    }
    // fresh run: reset live fields so stale context isn't shown
    app.db.set_ticket_live(id, None, None, None, None)?;
    app.db.set_ticket_status(id, "in_progress")?;
    app.runners.spawn(id, app.db.clone())
}

#[tauri::command]
async fn ticket_submit(app: State<'_, App>, id: String) -> Result<(), String> {
    submit(&app, &id)
}

#[tauri::command]
async fn ticket_cancel(app: State<'_, App>, id: String) -> Result<(), String> {
    if !app.runners.cancel(&id) {
        // no live session (e.g. crash recovery): just mark it
        app.db.set_ticket_status(&id, "cancelled")?;
    }
    Ok(())
}

pub fn run() {
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app_handle| {
            use tauri::Manager;
            let dir = app_handle
                .path()
                .app_data_dir()
                .expect("no app data dir");
            std::fs::create_dir_all(&dir).ok();
            let db = Arc::new(db::Db::open(&dir.join("chromebots.db")).expect("db open failed"));
            app_handle.manage(App {
                db,
                runners: Arc::new(tickets::Runners::new()),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            detect_agents,
            create_project,
            clone_project,
            recent_projects,
            get_last_project,
            open_project,
            bots_list,
            bot_save,
            boss_save,
            bot_delete,
            bot_options,
            bot_generate,
            ticket_bot_def,
            ticket_create,
            ticket_list,
            ticket_get,
            ticket_submit,
            ticket_cancel,
        ])
        .build(tauri::generate_context!())
        .expect("error while building chromebots");
    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            use tauri::Manager;
            if let Some(state) = app_handle.try_state::<App>() {
                state.runners.stop_all();
            }
        }
    });
}
