mod agents;
mod db;
mod tickets;

use db::{Comment, Project, Ticket};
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
    // repo name from url: .../grinder.git -> grinder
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
    app.db.tickets(&path)
}

#[tauri::command]
async fn ticket_create(
    app: State<'_, App>,
    project: String,
    title: String,
    task: String,
    agent: String,
    model: Option<String>,
) -> Result<Ticket, String> {
    if title.trim().is_empty() {
        return Err("title is empty".into());
    }
    if task.trim().is_empty() {
        return Err("task is empty".into());
    }
    if agents::catalog().into_iter().find(|a| a.id == agent).map(|a| a.enabled) != Some(true) {
        return Err(format!("agent '{agent}' is not supported"));
    }
    app.db
        .create_ticket(&project, title.trim(), &task, &agent, model.as_deref())
}

#[tauri::command]
async fn ticket_list(app: State<'_, App>, project: String) -> Result<Vec<Ticket>, String> {
    app.db.tickets(&project)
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

#[tauri::command]
async fn ticket_submit(app: State<'_, App>, id: String) -> Result<(), String> {
    let t = app.db.ticket(&id)?;
    if app.runners.is_running(&id) {
        return Err("ticket is already running".into());
    }
    if t.status == "in_progress" {
        return Err("ticket is already in progress".into());
    }
    if !std::path::Path::new(&t.project).is_dir() {
        return Err(format!("project '{}' is gone", t.project));
    }
    // fresh run: reset live fields so stale context isn't shown
    app.db.set_ticket_live(&id, None, None, None, None)?;
    app.db.set_ticket_status(&id, "in_progress")?;
    app.runners.spawn(&id, app.db.clone())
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
            let db = Arc::new(db::Db::open(&dir.join("grinder.db")).expect("db open failed"));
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
            ticket_create,
            ticket_list,
            ticket_get,
            ticket_submit,
            ticket_cancel,
        ])
        .build(tauri::generate_context!())
        .expect("error while building grinder");
    app.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            use tauri::Manager;
            if let Some(state) = app_handle.try_state::<App>() {
                state.runners.stop_all();
            }
        }
    });
}
