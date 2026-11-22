mod agents;
mod session;

use agents::{AgentInfo, Snapshot};
use session::{Session, SessionStore};
use tauri::State;

#[tauri::command]
async fn detect_agents() -> Vec<AgentInfo> {
    agents::catalog()
}

#[tauri::command]
async fn create_project(parent: String, name: String) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("project name is empty".into());
    }
    // reject path separators in the name — it's a single directory segment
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
async fn session_start(
    store: State<'_, SessionStore>,
    agent_id: String,
    project: String,
) -> Result<String, String> {
    let known = agents::catalog()
        .into_iter()
        .find(|a| a.id == agent_id)
        .ok_or_else(|| format!("unknown agent '{agent_id}'"))?;
    if !known.enabled {
        return Err(format!("agent '{agent_id}' is not supported yet"));
    }
    if !std::path::Path::new(&project).is_dir() {
        return Err(format!("project '{}' is not a directory", project));
    }
    let driver = agents::create_driver(&agent_id, &project).await?;
    // don't hand the session over until the TUI rendered its first status
    // footer — sends before that land in a half-initialized TUI and garble it
    let mut ready = Err("agent did not become ready in 10s".to_string());
    for _ in 0..100 {
        match driver.snapshot().await {
            Ok(s) if s.exited => {
                ready = Err("agent exited during startup".into());
                break;
            }
            Ok(s) if s.state.status != "unknown" => {
                ready = Ok(());
                break;
            }
            Ok(_) => tokio::time::sleep(std::time::Duration::from_millis(100)).await,
            Err(e) => {
                ready = Err(format!("agent did not start: {e}"));
                break;
            }
        }
    }
    ready?;
    let id = store
        .insert(Session { driver })
        .await;
    Ok(id)
}

#[tauri::command]
async fn session_send(store: State<'_, SessionStore>, id: String, text: String) -> Result<(), String> {
    if text.trim().is_empty() {
        return Ok(());
    }
    let map = store.lock().await;
    let s = map.get(&id).ok_or_else(|| format!("no session '{id}'"))?;
    s.driver.send_text(&text).await
}

#[tauri::command]
async fn session_key(store: State<'_, SessionStore>, id: String, key: String) -> Result<(), String> {
    let map = store.lock().await;
    let s = map.get(&id).ok_or_else(|| format!("no session '{id}'"))?;
    s.driver.send_key(&key).await
}

#[tauri::command]
async fn session_snapshot(store: State<'_, SessionStore>, id: String) -> Result<Snapshot, String> {
    let map = store.lock().await;
    let s = map.get(&id).ok_or_else(|| format!("no session '{id}'"))?;
    s.driver.snapshot().await
}

#[tauri::command]
async fn session_resize(
    store: State<'_, SessionStore>,
    id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    let map = store.lock().await;
    let s = map.get(&id).ok_or_else(|| format!("no session '{id}'"))?;
    s.driver.resize(cols, rows).await
}

#[tauri::command]
async fn session_stop(store: State<'_, SessionStore>, id: String) -> Result<(), String> {
    store.remove(&id).await
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(SessionStore::new())
        .invoke_handler(tauri::generate_handler![
            detect_agents,
            create_project,
            session_start,
            session_send,
            session_key,
            session_snapshot,
            session_resize,
            session_stop,
        ])
        .run(tauri::generate_context!())
        .expect("error while running grinder");
}
