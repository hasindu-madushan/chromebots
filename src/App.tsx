import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Modal } from "./Modal";
import {
  AgentInfo,
  Comment,
  Ticket,
  ticketCancel,
  ticketCreate,
  ticketGet,
  ticketList,
  ticketSubmit,
  detectAgents,
  createProject,
  cloneProject,
  recentProjects,
  getLastProject,
  openProject,
  ProjectInfo,
} from "./api";

// "1.0M"/"5.5k"/"701" -> count, and back
function parseTok(s: string | null): number | null {
  if (!s) return null;
  const m = s.trim().match(/^([\d.]+)\s*([kKmM]?)$/);
  if (!m) return null;
  const mult = m[2] === "M" || m[2] === "m" ? 1e6 : m[2] ? 1e3 : 1;
  return Math.round(parseFloat(m[1]) * mult);
}

function fmtTok(n: number): string {
  if (n >= 1e6) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 1e3) return `${(n / 1e3).toFixed(1)}k`;
  return String(n);
}

function fmtCtx(t: Ticket): string | null {
  if (t.live_context_pct == null) return null;
  const win = parseTok(t.live_context_window);
  const used = win ? Math.round((win * t.live_context_pct) / 100) : null;
  return used != null && win ? `${fmtTok(used)}/${fmtTok(win)}` : `${t.live_context_pct}%`;
}

function fmtTime(ms: number): string {
  return new Date(ms).toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function fmtAgo(ms: number): string {
  const s = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (s < 60) return "just now";
  const m = Math.floor(s / 60);
  if (m < 60) return `${m} minute${m === 1 ? "" : "s"} ago`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h} hour${h === 1 ? "" : "s"} ago`;
  const d = Math.floor(h / 24);
  if (d < 7) return `${d} day${d === 1 ? "" : "s"} ago`;
  const w = Math.floor(d / 7);
  if (w < 5) return `${w} week${w === 1 ? "" : "s"} ago`;
  return fmtTime(ms);
}

const STATUS_LABEL: Record<string, string> = {
  draft: "draft",
  in_progress: "running",
  done: "done",
  blocked: "blocked",
  failed: "failed",
  cancelled: "cancelled",
};

function StatusDot({ status }: { status: string }) {
  return <span className={`dot ${status}`} title={STATUS_LABEL[status] ?? status} />;
}

function ContextRing({ pct }: { pct: number | null }) {
  const C = 2 * Math.PI * 7;
  const p = Math.max(0, Math.min(100, pct ?? 0));
  return (
    <svg width="16" height="16" viewBox="0 0 18 18" className="ctx-ring">
      <circle cx="9" cy="9" r="7" className="ring-track" />
      <circle
        cx="9"
        cy="9"
        r="7"
        className={`ring-fill ${p >= 80 ? "hot" : ""}`}
        strokeDasharray={C}
        strokeDashoffset={C * (1 - p / 100)}
        transform="rotate(-90 9 9)"
      />
    </svg>
  );
}

/* ---------------- project picker (first run / switch) ---------------- */

function ProjectPicker({ onOpen }: { onOpen: (path: string) => void }) {
  const [modal, setModal] = useState<null | "create" | "clone">(null);
  const [dir, setDir] = useState<string | null>(null);
  const [newName, setNewName] = useState("");
  const [cloneUrl, setCloneUrl] = useState("");
  const [recent, setRecent] = useState<ProjectInfo[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [agents, setAgents] = useState<AgentInfo[]>([]);

  useEffect(() => {
    detectAgents().then(setAgents).catch((e) => setError(String(e)));
    recentProjects().then(setRecent).catch(() => {});
  }, []);

  const pickFolder = useCallback(async () => {
    const dir = await open({ directory: true });
    if (typeof dir === "string") onOpen(dir);
  }, [onOpen]);

  const chooseDir = useCallback(async () => {
    const d = await open({ directory: true });
    if (typeof d === "string") setDir(d);
  }, []);

  const newProject = useCallback(async () => {
    if (!dir || !newName.trim()) return;
    try {
      onOpen(await createProject(dir, newName.trim()));
    } catch (e) {
      setError(String(e));
    }
  }, [dir, newName, onOpen]);

  const cloneRepo = useCallback(async () => {
    if (!dir || !cloneUrl.trim()) return;
    try {
      onOpen(await cloneProject(cloneUrl.trim(), dir));
    } catch (e) {
      setError(String(e));
    }
  }, [dir, cloneUrl, onOpen]);

  const pi = agents.find((a) => a.id === "pi");
  return (
    <div className="app home">
      <header>
        <h1>grinder</h1>
        <span className="dim">ticket harness for coding agents</span>
      </header>

      <section>
        <h2>Project</h2>
        <div className="project-cards">
          <div className="card" onClick={pickFolder}>
            <h3>open project</h3>
            <p className="dim">browse for an existing folder</p>
          </div>
          <div
            className="card"
            onClick={() => {
              setDir(null);
              setModal("create");
            }}
          >
            <h3>create new project</h3>
            <p className="dim">start with a fresh empty folder</p>
          </div>
          <div
            className="card"
            onClick={() => {
              setDir(null);
              setModal("clone");
            }}
          >
            <h3>clone project</h3>
            <p className="dim">git clone a repository</p>
          </div>
        </div>
      </section>

      {recent.length > 0 && (
        <section>
          <h2>Recent Projects</h2>
          {recent.map((p) => {
            const name = p.path.replaceAll("\\", "/").split("/").filter(Boolean).pop();
            return (
              <div key={p.path} className="recent-row" onClick={() => onOpen(p.path)}>
                <span className="name">{name}</span>
                <span className="dim path">{p.path}</span>
                <span className="dim meta">{fmtTime(p.opened_at)}</span>
              </div>
            );
          })}
        </section>
      )}

      <section>
        <h2>Agents</h2>
        {agents.map((a) => (
          <div key={a.id} className={`agent-row ${a.enabled ? "" : "disabled"}`}>
            <span className="name">{a.label}</span>
            <span className="dim">{a.enabled ? a.note : "coming soon"}</span>
          </div>
        ))}
        {pi && !pi.installed && (
          <p className="dim hint">pi was not found on PATH — tickets cannot run</p>
        )}
      </section>

      {error && !modal && (
        <div className="error" onClick={() => setError(null)}>
          {error}
        </div>
      )}

      {modal === "create" && (
        <Modal title="Create New Project" onClose={() => setModal(null)}>
          <div className="field">
            <label className="field-label">Folder</label>
            <div className="modal-row">
              <button onClick={chooseDir}>choose folder…</button>
              <span className="dim path-label" title={dir ?? undefined}>
                {dir ?? "no folder selected"}
              </span>
            </div>
          </div>
          <div className="field">
            <label className="field-label">Project Name</label>
            <input
              placeholder="my-project"
              autoFocus
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && newProject()}
            />
          </div>
          <div className="modal-actions">
            <button onClick={() => setModal(null)}>cancel</button>
            <button
              className="primary"
              onClick={newProject}
              disabled={!dir || !newName.trim()}
            >
              create
            </button>
          </div>
          {error && (
            <div className="error" onClick={() => setError(null)}>
              {error}
            </div>
          )}
        </Modal>
      )}

      {modal === "clone" && (
        <Modal title="Clone Project" onClose={() => setModal(null)}>
          <div className="field">
            <label className="field-label">Repository URL</label>
            <input
              placeholder="https://github.com/user/repo.git"
              autoFocus
              value={cloneUrl}
              onChange={(e) => setCloneUrl(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && cloneRepo()}
            />
          </div>
          <div className="field">
            <label className="field-label">Folder</label>
            <div className="modal-row">
              <button onClick={chooseDir}>choose folder…</button>
              <span className="dim path-label" title={dir ?? undefined}>
                {dir ?? "no folder selected"}
              </span>
            </div>
          </div>
          <div className="modal-actions">
            <button onClick={() => setModal(null)}>cancel</button>
            <button
              className="primary"
              onClick={cloneRepo}
              disabled={!dir || !cloneUrl.trim()}
            >
              clone
            </button>
          </div>
          {error && (
            <div className="error" onClick={() => setError(null)}>
              {error}
            </div>
          )}
        </Modal>
      )}
    </div>
  );
}

/* ---------------- new ticket form ---------------- */

function NewTicket({
  project,
  agents,
  onCreated,
}: {
  project: string;
  agents: AgentInfo[];
  onCreated: (t: Ticket) => void;
}) {
  const enabled = agents.filter((a) => a.enabled);
  const [title, setTitle] = useState("");
  const [task, setTask] = useState("");
  const [agent, setAgent] = useState(enabled[0]?.id ?? "pi");
  const [model, setModel] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const create = useCallback(
    async (andSubmit: boolean) => {
      if (!title.trim() || !task.trim() || busy) return;
      setBusy(true);
      setError(null);
      try {
        const t = await ticketCreate(project, title, task, agent, model || null);
        if (andSubmit) await ticketSubmit(t.id);
        onCreated(t);
      } catch (e) {
        setError(String(e));
      } finally {
        setBusy(false);
      }
    },
    [project, title, task, agent, model, busy, onCreated],
  );

  return (
    <div className="detail">
      <h2>New Ticket</h2>
      <div className="field">
        <label className="field-label">Title</label>
        <input
          className="title-input"
          placeholder="title"
          autoFocus
          value={title}
          onChange={(e) => setTitle(e.target.value)}
        />
      </div>
      <div className="field">
        <label className="field-label">Task</label>
        <textarea
          className="task-input"
          placeholder="describe the task (markdown)…"
          value={task}
          onChange={(e) => setTask(e.target.value)}
        />
      </div>
      <div className="form-row">
        <div className="field">
          <label className="field-label">Agent</label>
          <select value={agent} onChange={(e) => setAgent(e.target.value)}>
            {enabled.map((a) => (
              <option key={a.id} value={a.id}>
                {a.label}
              </option>
            ))}
          </select>
        </div>
        <div className="field">
          <label className="field-label">Model (optional)</label>
          <input
            placeholder="e.g. glm-5.3-flash"
            value={model}
            onChange={(e) => setModel(e.target.value)}
          />
        </div>
        <span className="spacer" />
        <button
          onClick={() => create(false)}
          disabled={!title.trim() || !task.trim() || busy}
        >
          save draft
        </button>
        <button
          className="primary"
          onClick={() => create(true)}
          disabled={!title.trim() || !task.trim() || busy}
        >
          submit
        </button>
      </div>
      {error && (
        <div className="error" onClick={() => setError(null)}>
          {error}
        </div>
      )}
    </div>
  );
}

/* ---------------- ticket detail ---------------- */

function TicketDetail({ ticket: initial }: { ticket: Ticket }) {
  const [ticket, setTicket] = useState(initial);
  const [comments, setComments] = useState<Comment[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const bodyRef = useRef<HTMLDivElement>(null);

  const running = ticket.status === "in_progress";
  useEffect(() => {
    let alive = true;
    const poll = () =>
      ticketGet(initial.id)
        .then(([t, c]) => {
          if (!alive) return;
          setTicket(t);
          setComments(c);
          if (t.status !== "in_progress" && bodyRef.current)
            bodyRef.current.scrollTop = bodyRef.current.scrollHeight;
        })
        .catch((e) => alive && setError(String(e)));
    poll();
    const t = setInterval(poll, running ? 1000 : 5000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [initial.id, running]);

  const submit = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      await ticketSubmit(ticket.id);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, [ticket.id]);

  const cancel = useCallback(async () => {
    setBusy(true);
    try {
      await ticketCancel(ticket.id);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, [ticket.id]);

  const ctx = fmtCtx(ticket);
  return (
    <div className="detail">
      <div className="detail-head">
        <StatusDot status={ticket.status} />
        <h2>{ticket.title}</h2>
        <span className={`chip ${ticket.status}`}>{STATUS_LABEL[ticket.status] ?? ticket.status}</span>
        <span className="spacer" />
        {running && ticket.live_model && (
          <span className="dim meta">
            {ticket.live_model}
            {ticket.live_reasoning && ticket.live_reasoning !== "off"
              ? ` · ${ticket.live_reasoning}`
              : ""}
          </span>
        )}
        {running && <ContextRing pct={ticket.live_context_pct} />}
        {ctx && <span className="dim meta">{ctx}</span>}
        {ticket.status === "draft" && (
          <button className="primary" onClick={submit} disabled={busy}>
            submit
          </button>
        )}
        {running && (
          <button onClick={cancel} disabled={busy}>
            cancel
          </button>
        )}
      </div>
      <div className="detail-body" ref={bodyRef}>
        <div className="task">
          <div className="task-label">task · {ticket.agent} · {fmtTime(ticket.created_at)}</div>
          <div className="task-text">{ticket.task}</div>
          {ticket.model && (
            <div className="dim meta">model override: {ticket.model}</div>
          )}
        </div>
        {comments.map((c) => (
          <div key={c.id} className={`comment ${c.author}`}>
            <div className="comment-label">
              {c.author === "agent" ? "◆ " : "⚙ "}
              {c.author} · {fmtTime(c.created_at)}
            </div>
            <div className="comment-text">{c.text}</div>
          </div>
        ))}
        {running && <div className="dim working-note">agent is working…</div>}
      </div>
      {error && (
        <div className="error" onClick={() => setError(null)}>
          {error}
        </div>
      )}
    </div>
  );
}

/* ---------------- main ticket app ---------------- */

function TicketApp({
  project,
  tickets,
  agents,
  onSwitch,
}: {
  project: string;
  tickets: Ticket[];
  agents: AgentInfo[];
  onSwitch: () => void;
}) {
  const [selected, setSelected] = useState<{ id: string; isNew: boolean } | null>(null);
  const name = project.split(/[\\/]/).filter(Boolean).pop() ?? project;

  return (
    <div className="app shell">
      <aside>
        <div className="project-row">
          <span className="project" title={project}>
            {name}
          </span>
          <button className="ghost" onClick={onSwitch} title="change project">
            change
          </button>
        </div>
        <div className="tickets-head">
          <h2>
            Tickets ({tickets.length})
          </h2>
          <button
            className="icon-btn"
            title="new ticket"
            onClick={() => setSelected({ id: "", isNew: true })}
          >
            +
          </button>
        </div>
        <ul className="ticket-list">
          {tickets.map((t) => (
            <li
              key={t.id}
              className={selected && !selected.isNew && selected.id === t.id ? "active" : ""}
              onClick={() => setSelected({ id: t.id, isNew: false })}
            >
              <div className="t-row">
                <StatusDot status={t.status} />
                <span className="t-title">{t.title}</span>
                {t.status === "in_progress" && (
                  <>
                    <ContextRing pct={t.live_context_pct} />
                    {t.live_context_pct != null && (
                      <span className="t-ctx">{Math.round(t.live_context_pct)}%</span>
                    )}
                  </>
                )}
              </div>
              <div className="t-time dim">{fmtAgo(t.created_at)}</div>
            </li>
          ))}
          {tickets.length === 0 && <li className="dim empty">no tickets yet</li>}
        </ul>
      </aside>
      <main>
        {selected?.isNew ? (
          <NewTicket
            project={project}
            agents={agents}
            onCreated={(t) => setSelected({ id: t.id, isNew: false })}
          />
        ) : selected ? (
          (() => {
            const t = tickets.find((x) => x.id === selected.id);
            return t ? <TicketDetail ticket={t} /> : null;
          })()
        ) : (
          <div className="detail empty-state">
            <div className="dim">select a ticket or create one</div>
          </div>
        )}
      </main>
    </div>
  );
}

export default function App() {
  const [project, setProject] = useState<string | null>(null);
  const [tickets, setTickets] = useState<Ticket[]>([]);
  const [agents, setAgents] = useState<AgentInfo[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    detectAgents().then(setAgents).catch(() => {});
  }, []);

  // auto-open last project
  useEffect(() => {
    getLastProject()
      .then((p) => (p ? openProject(p).then(() => setProject(p)) : undefined))
      .catch(() => {}) // stale/gone project -> picker
      .finally(() => setLoaded(true));
  }, []);

  // sidebar poll
  useEffect(() => {
    if (!project) return;
    let alive = true;
    const poll = () =>
      ticketList(project)
        .then((ts) => alive && setTickets(ts))
        .catch((e) => alive && setError(String(e)));
    poll();
    const t = setInterval(poll, 800);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [project]);

  const openProj = useCallback(async (path: string) => {
    try {
      const ts = await openProject(path);
      setTickets(ts);
      setProject(path);
      setError(null);
    } catch (e) {
      setError(String(e));
    }
  }, []);

  const switchProject = useCallback(() => {
    setProject(null);
    setTickets([]);
  }, []);

  if (!loaded) return null;
  if (!project) return <ProjectPicker onOpen={openProj} />;
  return (
    <>
      <TicketApp project={project} tickets={tickets} agents={agents} onSwitch={switchProject} />
      {error && (
        <div className="error floating" onClick={() => setError(null)}>
          {error}
        </div>
      )}
    </>
  );
}
