use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

fn has_column(conn: &Connection, table: &str, col: &str) -> bool {
    let mut stmt = conn
        .prepare(&format!("PRAGMA table_info({table})"))
        .expect("pragma");
    stmt.query_map([], |r| r.get::<_, String>(1))
        .map(|names| names.filter_map(Result::ok).any(|c| c == col))
        .unwrap_or(false)
}

fn ensure_column(conn: &Connection, table: &str, col: &str, decl: &str) -> rusqlite::Result<()> {
    if has_column(conn, table, col) {
        return Ok(());
    }
    conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {decl}"))
}

/// All chromebots data: tickets, comments, bots, settings (e.g. last project).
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
    pub bot: String,
    pub status: String, // draft|in_progress|done|blocked|failed|cancelled
    pub created_at: i64,
    pub updated_at: i64,
    /// internal tickets (e.g. bot prompt generation) are hidden from the UI
    pub internal: bool,
    // live session info (null unless a session is/was running)
    pub live_model: Option<String>,
    pub live_reasoning: Option<String>,
    pub live_context_pct: Option<f64>,
    pub live_context_window: Option<String>,
}

pub const MAX_AVATAR_BYTES: usize = 512 * 1024;

/// A bot: a named persona plus run settings for an underlying agent
/// (`agent`, e.g. "pi"). Serialized both ways: the UI sends one back to save it.
/// `boss` is built-in and never stored.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Bot {
    pub id: String,
    pub name: String,
    pub responsibility: String,
    pub prompt: String,
    pub agent: String,
    pub model: Option<String>,
    pub reasoning: Option<String>,
    /// exact selection, empty = no tools. Boss leaves it empty: it runs with
    /// the agent's own default selection.
    pub tools: Vec<String>,
    /// "global" = available in every project; "project" = only in `projects`.
    pub scope: String,
    /// project paths (see `normalize_project`); only meaningful for scope "project".
    /// May be empty: a project-scoped bot simply belongs to no project yet.
    pub projects: Vec<String>,
    /// short UTF-8 emoji (default avatars) or image bytes
    pub avatar: Vec<u8>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// One spelling per project path, so a bot's scope survives being saved from a
/// different drive-letter case or with a trailing separator. Windows paths are
/// case-insensitive, so they are folded; other systems stay case-sensitive.
pub fn normalize_project(path: &str) -> String {
    let p = path.trim().replace('\\', "/");
    let p = p.trim_end_matches('/');
    // keep the root of a path ("E:" is not the same key as "E:/")
    let p = if p.ends_with(':') { format!("{p}/") } else { p.to_string() };
    if cfg!(windows) {
        p.to_lowercase()
    } else {
        p
    }
}

impl Bot {
    fn builtin_editable(&self) -> bool {
        self.id != crate::bots::BOSS_ID
    }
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
                 opened_at INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS bots(
                 id TEXT PRIMARY KEY,
                 name TEXT NOT NULL UNIQUE,
                 responsibility TEXT NOT NULL,
                 prompt TEXT NOT NULL,
                 agent TEXT NOT NULL,
                 model TEXT,
                 reasoning TEXT,
                 tools TEXT NOT NULL,
                 avatar BLOB NOT NULL,
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL);",
        )
        .map_err(|e| format!("db init: {e}"))?;
        // older DBs: tickets named an agent and carried a model override;
        // both moved onto bots.
        ensure_column(&conn, "tickets", "bot", "TEXT NOT NULL DEFAULT 'boss'")
            .and_then(|_| ensure_column(&conn, "tickets", "internal", "INTEGER NOT NULL DEFAULT 0"))
            .map_err(|e| format!("db migrate: {e}"))?;
        ensure_column(&conn, "bots", "scope", "TEXT NOT NULL DEFAULT 'global'")
            .and_then(|_| ensure_column(&conn, "bots", "projects", "TEXT NOT NULL DEFAULT '[]'"))
            .map_err(|e| format!("db migrate: {e}"))?;
        for old in ["agent", "model"] {
            if has_column(&conn, "tickets", old) {
                conn.execute_batch(&format!("ALTER TABLE tickets DROP COLUMN {old}"))
                    .map_err(|e| format!("db migrate: {e}"))?;
            }
        }
        Ok(Self(Mutex::new(conn)))
    }

    pub fn clear_setting(&self, key: &str) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .execute("DELETE FROM settings WHERE key=?1", [key])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// `Some(project)`: only bots that project may use — global ones and
    /// project-scoped ones that name it. Missing folders do not matter: a
    /// scoped bot outlives the projects it points at.
    pub fn bots_for(&self, project: Option<&str>) -> Result<Vec<Bot>, String> {
        let want = project.map(normalize_project);
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare(&format!("SELECT {} FROM bots ORDER BY created_at", Self::BOT_COLS))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], Self::row_to_bot)
            .map_err(|e| e.to_string())?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| e.to_string())?;
        Ok(match want {
            None => rows,
            Some(p) => rows
                .into_iter()
                .filter(|b| b.scope == "global" || b.projects.contains(&p))
                .collect(),
        })
    }

    /// May this project run this bot? Boss is global by definition.
    pub fn bot_available_in(&self, bot: &Bot, project: &str) -> bool {
        bot.id == crate::bots::BOSS_ID
            || bot.scope == "global"
            || bot.projects.contains(&normalize_project(project))
    }

    pub fn bot(&self, id: &str) -> Result<Bot, String> {
        self.0
            .lock()
            .unwrap()
            .query_row(
                &format!("SELECT {} FROM bots WHERE id=?1", Self::BOT_COLS),
                [id],
                Self::row_to_bot,
            )
            .map_err(|e| format!("no bot '{id}': {e}"))
    }

    /// Create (empty id) or update a user bot. `created_at` from the caller is
    /// ignored; `tools` is the exact selection (empty = no tools).
    pub fn save_bot(&self, b: &Bot) -> Result<Bot, String> {
        let mut b = b.clone();
        if b.name.trim().is_empty() {
            return Err("bot name is empty".into());
        }
        if b.avatar.is_empty() {
            return Err("bot avatar is empty".into());
        }
        if b.avatar.len() > MAX_AVATAR_BYTES {
            return Err(format!("avatar is too large (max {MAX_AVATAR_BYTES} bytes)"));
        }
        // scope is an enum stored as text: anything but the two known values
        // would make the bot vanish from every project
        if b.scope != "global" && b.scope != "project" {
            return Err(format!("unknown bot scope '{}'", b.scope));
        }
        // a global bot has no project list; keeping one would silently revive
        // if the scope were switched back
        if b.scope == "global" {
            b.projects.clear();
        }
        let mut seen = std::collections::HashSet::new();
        b.projects.retain(|p| seen.insert(normalize_project(p)));
        for p in &mut b.projects {
            *p = normalize_project(p);
        }
        b.projects.sort();
        let tools = serde_json::to_string(&b.tools).map_err(|e| e.to_string())?;
        let projects = serde_json::to_string(&b.projects).map_err(|e| e.to_string())?;
        let conn = self.0.lock().unwrap();
        let clash: Option<String> = conn
            .query_row(
                "SELECT id FROM bots WHERE name=?1 AND id!=?2",
                rusqlite::params![b.name.trim(), b.id],
                |r| r.get(0),
            )
            .ok();
        if clash.is_some() {
            return Err(format!("a bot named '{}' already exists", b.name.trim()));
        }
        let ts = now();
        if b.id.is_empty() {
            static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            b.id = format!("b{:x}-{:x}", ts, n);
            b.created_at = ts;
            conn.execute(
                "INSERT INTO bots(id,name,responsibility,prompt,agent,model,reasoning,tools,scope,projects,avatar,created_at,updated_at)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                rusqlite::params![b.id, b.name.trim(), b.responsibility, b.prompt, b.agent, b.model, b.reasoning, tools, b.scope, projects, b.avatar, ts, ts],
            )
            .map_err(|e| e.to_string())?;
        } else {
            if !b.builtin_editable() {
                return Err("built-in bots cannot be modified".into());
            }
            b.updated_at = ts;
            conn.execute(
                "UPDATE bots SET name=?2,responsibility=?3,prompt=?4,agent=?5,model=?6,reasoning=?7,tools=?8,scope=?9,projects=?10,avatar=?11,updated_at=?12 WHERE id=?1",
                rusqlite::params![b.id, b.name.trim(), b.responsibility, b.prompt, b.agent, b.model, b.reasoning, tools, b.scope, projects, b.avatar, ts],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(b)
    }

    /// A bot definition an agent wrote (bot.md): upsert by name. New bots get
    /// a random default avatar; existing ones keep theirs.
    pub fn import_bot(&self, def: &Bot) -> Result<Bot, String> {
        let mut b = def.clone();
        let existing = self.0
            .lock()
            .unwrap()
            .query_row(
                "SELECT id FROM bots WHERE name=?1",
                [b.name.trim()],
                |r| r.get::<_, String>(0),
            )
            .ok();
        match existing {
            Some(id) => b.id = id,
            None => {
                b.id = String::new();
                b.avatar = crate::bots::random_avatar();
            }
        }
        self.save_bot(&b)
    }

    pub fn delete_bot(&self, id: &str) -> Result<(), String> {
        if id == crate::bots::BOSS_ID {
            return Err("built-in bots cannot be deleted".into());
        }
        self.0
            .lock()
            .unwrap()
            .execute("DELETE FROM bots WHERE id=?1", [id])
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    const BOT_COLS: &'static str = "id,name,responsibility,prompt,agent,model,reasoning,tools,scope,projects,avatar,created_at,updated_at";

    fn row_to_bot(r: &rusqlite::Row) -> rusqlite::Result<Bot> {
        Ok(Bot {
            id: r.get(0)?,
            name: r.get(1)?,
            responsibility: r.get(2)?,
            prompt: r.get(3)?,
            agent: r.get(4)?,
            model: r.get(5)?,
            reasoning: r.get(6)?,
            tools: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or_default(),
            scope: r.get(8)?,
            projects: serde_json::from_str(&r.get::<_, String>(9)?).unwrap_or_default(),
            avatar: r.get(10)?,
            created_at: r.get(11)?,
            updated_at: r.get(12)?,
        })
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
        bot: &str,
        internal: bool,
    ) -> Result<Ticket, String> {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let id = format!("t{:x}-{:x}", now(), n);
        let t = Ticket {
            id: id.clone(),
            project: project.into(),
            title: title.into(),
            task: task.into(),
            bot: bot.into(),
            status: "draft".into(),
            created_at: now(),
            updated_at: now(),
            internal,
            live_model: None,
            live_reasoning: None,
            live_context_pct: None,
            live_context_window: None,
        };
        self.0
            .lock()
            .unwrap()
            .execute(
                "INSERT INTO tickets(id,project,title,task,bot,status,created_at,updated_at,internal)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                rusqlite::params![
                    t.id, t.project, t.title, t.task, t.bot, t.status, t.created_at,
                    t.updated_at, t.internal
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
            bot: r.get(4)?,
            status: r.get(5)?,
            created_at: r.get(6)?,
            updated_at: r.get(7)?,
            live_model: r.get(8)?,
            live_reasoning: r.get(9)?,
            live_context_pct: r.get(10)?,
            live_context_window: r.get(11)?,
            internal: r.get(12)?,
        })
    }

    const COLS: &'static str = "id,project,title,task,bot,status,created_at,updated_at,live_model,live_reasoning,live_context_pct,live_context_window,internal";

    /// User-visible tickets of a project, newest first. `debug` also lists
    /// internal ones.
    pub fn tickets(&self, project: &str, debug: bool) -> Result<Vec<Ticket>, String> {
        let conn = self.0.lock().unwrap();
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {} FROM tickets WHERE project=?1 AND (internal=0 OR ?2) ORDER BY updated_at DESC",
                Self::COLS
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![project, debug], Self::row_to_ticket)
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

    fn scoped_bot(db: &Db, name: &str, scope: &str, projects: &[&str]) -> Bot {
        db.save_bot(&Bot {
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

    #[test]
    fn bot_scope_decides_which_projects_see_a_bot() {
        let db = tmp_db();
        let g = scoped_bot(&db, "global", "global", &[]);
        let p = scoped_bot(&db, "scoped", "project", &["E:/a", "E:/b"]);
        let names = |proj: Option<&str>| {
            let mut v: Vec<String> = db
                .bots_for(proj)
                .unwrap()
                .into_iter()
                .map(|b| b.name)
                .collect();
            v.sort();
            v
        };
        assert_eq!(names(None), ["global", "scoped"], "unfiltered: everything");
        assert_eq!(names(Some("E:/a")), ["global", "scoped"]);
        assert_eq!(names(Some("E:/b")), ["global", "scoped"]);
        assert_eq!(names(Some("E:/c")), ["global"], "scoped bot stays out of other projects");
        assert!(db.bot_available_in(&g, "E:/c"));
        assert!(db.bot_available_in(&p, "E:/a"));
        assert!(!db.bot_available_in(&p, "E:/c"));
    }

    #[test]
    fn bot_scope_is_stored_in_one_spelling_only() {
        let db = tmp_db();
        let b = scoped_bot(&db, "s", "project", &["E:\\A\\", "e:/a", " E:/b "]);
        assert_eq!(b.scope, "project");
        let saved = db.bot(&b.id).unwrap();
        assert_eq!(saved.projects, ["e:/a", "e:/b"], "normalised, de-duplicated, sorted");
        // the project is opened under any spelling and still finds its bot
        for spelling in ["E:\\A\\", "e:/A", "e:\\a\\"] {
            assert!(db.bot_available_in(&saved, spelling), "{spelling} must match");
        }
        assert!(!db.bot_available_in(&saved, "E:/ab"), "prefix is not a match");
    }

    #[test]
    fn a_global_bot_drops_its_project_list_and_bad_scope_is_rejected() {
        let db = tmp_db();
        let b = scoped_bot(&db, "g", "global", &["E:/a"]);
        assert!(b.projects.is_empty(), "global bots carry no project list");
        let mut bad = b.clone();
        bad.scope = "projekt".into();
        assert!(db.save_bot(&bad).is_err(), "an unknown scope would hide the bot everywhere");
    }

    /// The project a scoped bot points at may be deleted (folder gone, pruned
    /// from `projects`). The bot must survive untouched and simply apply to
    /// nothing until it is pointed at a project again.
    #[test]
    fn scoped_bot_outlives_its_project() {
        let dir = std::env::temp_dir().join(format!(
            "chromebots-gone-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.to_string_lossy().replace('\\', "/");
        let db = tmp_db();

        db.touch_project(&path).unwrap();
        let b = scoped_bot(&db, "orphan", "project", &[&path]);
        assert_eq!(db.bots_for(Some(&path)).unwrap().len(), 1, "assigned and visible");

        // the folder disappears: recent_projects() prunes the project row
        std::fs::remove_dir(&dir).unwrap();
        assert!(db.recent_projects().unwrap().is_empty(), "project pruned");

        // the bot is still there, unchanged, and breaks nothing
        let still = db.bot(&b.id).unwrap();
        assert_eq!(
            still.projects,
            vec![normalize_project(&path)],
            "assignment kept, not silently dropped"
        );
        assert_eq!(db.bots_for(None).unwrap().len(), 1, "the bot itself is untouched");
        // asking about the deleted project is harmless: a pure data lookup, so
        // the assignment still resolves (and re-attaches if the folder returns).
        // Nothing can run there — the project cannot be opened while its folder is gone.
        assert_eq!(db.bots_for(Some(&path)).unwrap().len(), 1);
        // and it can be re-pointed / widened later
        let mut again = still.clone();
        again.projects = vec!["E:/other".into()];
        db.save_bot(&again).unwrap();
        assert_eq!(db.bot(&b.id).unwrap().projects, [normalize_project("E:/other")]);
    }

    #[test]
    fn migrations_add_bot_scope_to_an_old_db() {
        let path = std::env::temp_dir().join(format!(
            "chromebots-oldbots-{}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        {
            // a bots table from before scope existed
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(
                "CREATE TABLE bots(
                     id TEXT PRIMARY KEY, name TEXT NOT NULL UNIQUE, responsibility TEXT NOT NULL,
                     prompt TEXT NOT NULL, agent TEXT NOT NULL, model TEXT, reasoning TEXT,
                     tools TEXT NOT NULL, avatar BLOB NOT NULL,
                     created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
                 INSERT INTO bots VALUES('b1','old','r','p','pi',NULL,NULL,'[]',x'78',1,1);",
            )
            .unwrap();
        }
        let db = Db::open(&path).unwrap();
        let b = &db.bots_for(None).unwrap()[0];
        assert_eq!((b.name.as_str(), b.scope.as_str()), ("old", "global"), "old bots become global");
        assert!(b.projects.is_empty());
    }

    fn tmp_db() -> Db {
        // unique per call: tests run in parallel and must never share a file
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "chromebots-test-{}-{}-{:x}.db",
            std::process::id(),
            n,
            now()
        ));
        let _ = std::fs::remove_file(&path);
        Db::open(&path).unwrap()
    }

    #[test]
    fn tickets_roundtrip() {
        let db = tmp_db();
        db.set_setting("last_project", "E:/x").unwrap();
        assert_eq!(db.setting("last_project").as_deref(), Some("E:/x"));
        let t = db
            .create_ticket("E:/x", "fix bug", "do the thing", "boss", false)
            .unwrap();
        assert_eq!(t.status, "draft");
        db.set_ticket_status(&t.id, "in_progress").unwrap();
        db.set_ticket_live(&t.id, Some("glm"), Some("high"), Some(12.5), Some("200k"))
            .unwrap();
        db.add_comment(&t.id, "agent", "all done").unwrap();
        let hidden = db
            .create_ticket("E:/x", "gen", "…", "boss", true)
            .unwrap();
        let list = db.tickets("E:/x", false).unwrap();
        assert_eq!(list.len(), 1, "internal ticket listed");
        assert_eq!(db.tickets("E:/x", true).unwrap().len(), 2, "debug must list internal");
        assert_eq!(list[0].status, "in_progress");
        assert_eq!(list[0].bot, "boss");
        assert_eq!(list[0].live_model.as_deref(), Some("glm"));
        assert_eq!(list[0].live_context_pct, Some(12.5));
        assert!(db.ticket(&hidden.id).unwrap().internal, "internal ticket lost");
        let cs = db.comments(&t.id).unwrap();
        assert_eq!(cs.len(), 1);
        assert_eq!(cs[0].text, "all done");
        let detail = db.ticket(&t.id).unwrap();
        assert_eq!(detail.title, "fix bug");
        assert!(db.ticket("nope").is_err());
        assert!(db.tickets("E:/other", false).unwrap().is_empty());
    }

    #[test]
    fn bots_roundtrip() {
        let db = tmp_db();
        let b = db
            .save_bot(&Bot {
                id: String::new(),
                name: "Reviewer".into(),
                responsibility: "review".into(),
                prompt: "you review".into(),
                agent: "pi".into(),
                scope: "global".into(),
                projects: vec![],
                model: Some("opencode-go/glm-5.3".into()),
                reasoning: Some("high".into()),
                tools: vec!["read".into(), "grep".into()],
                avatar: "🦉".as_bytes().to_vec(),
                created_at: 0,
                updated_at: 0,
            })
            .unwrap();
        assert!(!b.id.is_empty() && b.created_at > 0, "save must fill id/timestamps");
        let got = db.bots_for(None).unwrap().remove(0);
        assert_eq!(got.tools, vec!["read", "grep"]);
        assert_eq!(got.avatar, "🦉".as_bytes());
        assert_eq!(got.model.as_deref(), Some("opencode-go/glm-5.3"));

        // unique names, built-in protection
        let dup = Bot { id: String::new(), ..b.clone() };
        assert!(db.save_bot(&dup).is_err(), "duplicate name allowed");
        assert!(db.delete_bot(crate::bots::BOSS_ID).is_err());
        assert!(db
            .save_bot(&Bot { id: "boss".into(), ..b.clone() })
            .is_err());

        // agent-written definition: upsert by name, keeps avatar
        let def = Bot { prompt: "better prompt".into(), ..b.clone() };
        let imported = db.import_bot(&def).unwrap();
        assert_eq!(imported.id, b.id);
        assert_eq!(imported.avatar, b.avatar);
        assert_eq!(db.bot(&b.id).unwrap().prompt, "better prompt");
        let fresh = db.import_bot(&Bot { name: "New".into(), ..def.clone() }).unwrap();
        assert!(!fresh.avatar.is_empty(), "new bot needs a default avatar");
        assert_eq!(db.bots_for(None).unwrap().len(), 2);
        db.delete_bot(&b.id).unwrap();
        assert_eq!(db.bots_for(None).unwrap().len(), 1);
    }

    /// A DB from before bots existed (tickets named an agent + model override)
    /// must open, migrate and keep its tickets.
    #[test]
    fn migrates_pre_bot_db() {
        let path = std::env::temp_dir().join(format!("chromebots-migrate-{}.db", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let old = Connection::open(&path).unwrap();
        old.execute_batch(
            "CREATE TABLE tickets(
                 id TEXT PRIMARY KEY, project TEXT NOT NULL, title TEXT NOT NULL,
                 task TEXT NOT NULL, agent TEXT NOT NULL, model TEXT,
                 status TEXT NOT NULL, created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL,
                 live_model TEXT, live_reasoning TEXT, live_context_pct REAL, live_context_window TEXT);",
        )
        .unwrap();
        old.execute(
            "INSERT INTO tickets(id,project,title,task,agent,model,status,created_at,updated_at)
             VALUES('t1','E:/x','old','task','pi','glm','done',1,1)",
            [],
        )
        .unwrap();
        drop(old);

        let db = Db::open(&path).unwrap();
        let ts = db.tickets("E:/x", false).unwrap();
        assert_eq!(ts.len(), 1);
        assert_eq!(ts[0].bot, "boss", "old tickets fall back to Boss");
        assert!(!ts[0].internal);
        // reopening (already migrated) is a no-op
        drop(db);
        assert!(Db::open(&path).is_ok());
    }
}
