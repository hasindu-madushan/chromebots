use rusqlite::Connection;
use serde::Serialize;
use std::path::Path;
use std::sync::Mutex;

/// All grinder data: tickets, comments, settings (e.g. last project).
/// One connection behind a std mutex — short ops, no contention to speak of.
// ponytail: single global connection; pool only if profile shows contention.
pub struct Db(Mutex<Connection>);

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Serialize, Clone, Debug)]
pub struct Ticket {
    pub id: String,
    pub project: String,
    pub title: String,
    pub task: String,
    pub agent: String,
    pub model: Option<String>,
    pub status: String, // draft|in_progress|done|blocked|failed|cancelled
    pub created_at: i64,
    pub updated_at: i64,
    // live session info (null unless a session is/was running)
    pub live_model: Option<String>,
    pub live_reasoning: Option<String>,
    pub live_context_pct: Option<f64>,
    pub live_context_window: Option<String>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Project {
    pub path: String,
    pub opened_at: i64,
}

#[derive(Serialize, Clone, Debug)]
pub struct Comment {
    pub id: i64,
    pub author: String, // "agent" | "system"
    pub text: String,
    pub created_at: i64,
}

impl Db {
    pub fn open(path: &Path) -> Result<Self, String> {
        let conn = Connection::open(path).map_err(|e| format!("db open: {e}"))?;
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS settings(
                 key TEXT PRIMARY KEY, value TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS tickets(
                 id TEXT PRIMARY KEY,
                 project TEXT NOT NULL,
                 title TEXT NOT NULL,
                 task TEXT NOT NULL,
                 agent TEXT NOT NULL,
                 model TEXT,
                 status TEXT NOT NULL,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL,
                 live_model TEXT, live_reasoning TEXT,
                 live_context_pct REAL, live_context_window TEXT);
             CREATE TABLE IF NOT EXISTS comments(
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 ticket_id TEXT NOT NULL,
                 author TEXT NOT NULL,
                 text TEXT NOT NULL,
                 created_at INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS idx_comments_ticket ON comments(ticket_id);
             CREATE INDEX IF NOT EXISTS idx_tickets_project ON tickets(project);
             CREATE TABLE IF NOT EXISTS projects(
                 path TEXT PRIMARY KEY,
                 opened_at INTEGER NOT NULL);",
        )
        .map_err(|e| format!("db init: {e}"))?;
        Ok(Self(Mutex::new(conn)))
    }

    pub fn setting(&self, key: &str) -> Option<String> {
        self.0
            .lock()
            .unwrap()
            .query_row("SELECT value FROM settings WHERE key=?1", [key], |r| {
                r.get(0)
            })
            .ok()
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO settings(key,value) VALUES(?1,?2)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [key, value],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn touch_project(&self, path: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO projects(path,opened_at) VALUES(?1,?2)
                 ON CONFLICT(path) DO UPDATE SET opened_at=excluded.opened_at",
                rusqlite::params![path, now()],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Recent projects, newest first, missing dirs pruned from the table.
    pub fn recent_projects(&self) -> Result<Vec<Project>, String> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT path,opened_at FROM projects ORDER BY opened_at DESC LIMIT 20")
            .map_err(|e| e.to_string())?;
        let mut rows: Vec<Project> = stmt
            .query_map([], |r| {
                Ok(Project {
                    path: r.get(0)?,
                    opened_at: r.get(1)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        rows.retain(|p| {
            let ok = std::path::Path::new(&p.path).is_dir();
            if !ok {
                conn.execute("DELETE FROM projects WHERE path=?1", [&p.path])
                    .ok();
            }
            ok
        });
        Ok(rows)
    }

    pub fn create_ticket(
        &self,
        project: &str,
        title: &str,
        task: &str,
        agent: &str,
        model: Option<&str>,
    ) -> Result<Ticket, String> {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("t{:x}-{:x}", now(), n);
        let t = Ticket {
            id: id.clone(),
            project: project.into(),
            title: title.into(),
            task: task.into(),
            agent: agent.into(),
            model: model.map(|m| m.trim().to_string()).filter(|m| !m.is_empty()),
            status: "draft".into(),
            created_at: now(),
            updated_at: now(),
            live_model: None,
            live_reasoning: None,
            live_context_pct: None,
            live_context_window: None,
        };
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO tickets(id,project,title,task,agent,model,status,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                rusqlite::params![
                    t.id, t.project, t.title, t.task, t.agent, t.model, t.status, t.created_at,
                    t.updated_at
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(t)
    }

    fn row_to_ticket(r: &rusqlite::Row) -> rusqlite::Result<Ticket> {
        Ok(Ticket {
            id: r.get(0)?,
            project: r.get(1)?,
            title: r.get(2)?,
            task: r.get(3)?,
            agent: r.get(4)?,
            model: r.get(5)?,
            status: r.get(6)?,
            created_at: r.get(7)?,
            updated_at: r.get(8)?,
            live_model: r.get(9)?,
            live_reasoning: r.get(10)?,
            live_context_pct: r.get(11)?,
            live_context_window: r.get(12)?,
        })
    }

    const COLS: &'static str = "id,project,title,task,agent,model,status,created_at,updated_at,live_model,live_reasoning,live_context_pct,live_context_window";

    pub fn tickets(&self, project: &str) -> Result<Vec<Ticket>, String> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {} FROM tickets WHERE project=?1 ORDER BY updated_at DESC",
                Self::COLS
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([project], Self::row_to_ticket)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }

    pub fn ticket(&self, id: &str) -> Result<Ticket, String> {
        self.0
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT {} FROM tickets WHERE id=?1", Self::COLS),
                [id],
                Self::row_to_ticket,
            )
            .map_err(|e| format!("no ticket '{id}': {e}"))
    }

    pub fn set_ticket_status(&self, id: &str, status: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "UPDATE tickets SET status=?2, updated_at=?3 WHERE id=?1",
                rusqlite::params![id, status, now()],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// update live session-scraped fields (sidebar display)
    pub fn set_ticket_live(
        &self,
        id: &str,
        model: Option<&str>,
        reasoning: Option<&str>,
        ctx_pct: Option<f64>,
        ctx_window: Option<&str>,
    ) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "UPDATE tickets SET live_model=?2, live_reasoning=?3, live_context_pct=?4, live_context_window=?5 WHERE id=?1",
                rusqlite::params![id, model, reasoning, ctx_pct, ctx_window],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn add_comment(&self, ticket_id: &str, author: &str, text: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO comments(ticket_id,author,text,created_at) VALUES(?1,?2,?3,?4)",
                rusqlite::params![ticket_id, author, text, now()],
            )
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    pub fn comments(&self, ticket_id: &str) -> Result<Vec<Comment>, String> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare("SELECT id,author,text,created_at FROM comments WHERE ticket_id=?1 ORDER BY created_at, id")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([ticket_id], |r| {
                Ok(Comment {
                    id: r.get(0)?,
                    author: r.get(1)?,
                    text: r.get(2)?,
                    created_at: r.get(3)?,
                })
            })
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_db() -> Db {
        Db::open(&std::env::temp_dir().join(format!(
            "grinder-test-{}.db",
            std::process::id()
        )))
        .unwrap()
    }

    #[test]
    fn tickets_roundtrip() {
        let db = tmp_db();
        db.set_setting("last_project", "E:/x").unwrap();
        assert_eq!(db.setting("last_project").as_deref(), Some("E:/x"));
        let t = db
            .create_ticket("E:/x", "fix bug", "do the thing", "pi", None)
            .unwrap();
        assert_eq!(t.status, "draft");
        db.set_ticket_status(&t.id, "in_progress").unwrap();
        db.set_ticket_live(&t.id, Some("glm"), Some("high"), Some(12.5), Some("200k"))
            .unwrap();
        db.add_comment(&t.id, "agent", "all done").unwrap();
        let list = db.tickets("E:/x").unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].status, "in_progress");
        assert_eq!(list[0].live_model.as_deref(), Some("glm"));
        assert_eq!(list[0].live_context_pct, Some(12.5));
        let cs = db.comments(&t.id).unwrap();
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].text, "all done");
        let detail = db.ticket(&t.id).unwrap();
        assert_eq!(detail.title, "fix bug");
        assert!(db.ticket("nope").is_err());
        assert!(db.tickets("E:/other").unwrap().is_empty());
    }
}
