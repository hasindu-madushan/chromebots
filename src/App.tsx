import { useCallback, type ReactNode, useEffect, useMemo, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { Modal } from "./Modal";
import piLogo from "./assets/agent-pi.svg";
import claudeCodeLogo from "./assets/agent-claude-code.png";
import opencodeLogo from "./assets/agent-opencode.png";
import hermesLogo from "./assets/agent-hermes.png";
import openclawLogo from "./assets/agent-openclaw.svg";
import codexLogo from "./assets/codex-color.svg";

const AGENT_ICONS: Record<string, string> = {
  pi: piLogo,
  "claude-code": claudeCodeLogo,
  opencode: opencodeLogo,
  hermes: hermesLogo,
  openclaw: openclawLogo,
  codex: codexLogo,
};

function AgentIcon({ id, label }: { id: string; label: string }) {
  const src = AGENT_ICONS[id];
  return src ? (
    <img className="agent-ico" data-agent={id} src={src} alt="" />
  ) : (
    <span className="agent-ico agent-ico-fallback">{label[0]?.toUpperCase()}</span>
  );
}
import {
  AgentInfo,
  Bot,
  BotOptions,
  Comment,
  Ticket,
  ticketCancel,
  ticketCreate,
  ticketGet,
  ticketList,
  ticketSubmit,
  ticketBotDef,
  detectAgents,
  createProject,
  cloneProject,
  recentProjects,
  getLastProject,
  openProject,
  botsList,
  botSave,
  bossSave,
  botDelete,
  botOptions,
  botGenerate,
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

/* ---------------- avatars: image bytes -> data URL, shown in a round frame ---------------- */

const MAX_AVATAR_BYTES = 512 * 1024;
const pickAvatar = (avatars: number[][]): number[] =>
  avatars[Math.floor(Math.random() * avatars.length)] ?? [];

function sniffMime(u: Uint8Array): string {
  const head = new TextDecoder().decode(u.subarray(0, 64));
  if (u[0] === 0x89 && u[1] === 0x50) return "image/png";
  if (u[0] === 0xff && u[1] === 0xd8) return "image/jpeg";
  if (head.startsWith("GIF8")) return "image/gif";
  if (head.startsWith("RIFF")) return "image/webp";
  if (head.startsWith("<?xml") || head.includes("<svg")) return "image/svg+xml";
  return "application/octet-stream";
}

function avatarUrl(bytes: number[]): string {
  const u = Uint8Array.from(bytes);
  let bin = "";
  for (let i = 0; i < u.length; i += 0x8000)
    bin += String.fromCharCode(...u.subarray(i, i + 0x8000));
  return `data:${sniffMime(u)};base64,${btoa(bin)}`;
}

// `agent` adds a small icon of the agent provider (pi, claude code, …) in the
// bottom-right corner.
function Avatar({ bytes, size = 16, agent }: { bytes: number[]; size?: number; agent?: string }) {
  const url = useMemo(() => avatarUrl(bytes), [bytes]);
  return (
    <span className={`avatar ${agent ? "with-agent" : ""}`} style={{ width: size, height: size }}>
      {url && <img src={url} alt="" />}
      {agent && <AgentIcon id={agent} label={agent} />}
    </span>
  );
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
        <h1>chromebots</h1>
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
            <AgentIcon id={a.id} label={a.label} />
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
  bots,
  onCreated,
}: {
  project: string;
  bots: Bot[];
  onCreated: (t: Ticket) => void;
}) {
  const [title, setTitle] = useState("");
  const [task, setTask] = useState("");
  const [bot, setBot] = useState("boss");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // keep the choice valid if the bot list changes underneath the form
  const validBot = bots.some((b) => b.id === bot) ? bot : (bots[0]?.id ?? "boss");

  const create = useCallback(
    async (andSubmit: boolean) => {
      if (!title.trim() || !task.trim() || busy) return;
      setBusy(true);
      setError(null);
      try {
        const t = await ticketCreate(project, title, task, validBot);
        if (andSubmit) await ticketSubmit(t.id);
        onCreated(t);
      } catch (e) {
        setError(String(e));
      } finally {
        setBusy(false);
      }
    },
    [project, title, task, validBot, busy, onCreated],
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
      <div className="field">
        <label className="field-label">Bot</label>
        <div className="agent-cards bot-cards">
          {bots.map((b) => (
            <button
              key={b.id}
              type="button"
              className={`agent-card ${validBot === b.id ? "selected" : ""}`}
              title={b.responsibility}
              onClick={() => setBot(b.id)}
            >
              <Avatar bytes={b.avatar} size={28} agent={b.agent} />
              <span>{b.name}</span>
            </button>
          ))}
        </div>
      </div>
      <div className="form-row">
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

function TicketDetail({ ticket: initial, bot }: { ticket: Ticket; bot: string }) {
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
          <div className="task-label">task · {bot} · {fmtTime(ticket.created_at)}</div>
          <div className="task-text">{ticket.task}</div>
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

/* ---------------- bot scope (global | project) ---------------- */

const projectName = (path: string) =>
  path.replaceAll("\\", "/").split("/").filter(Boolean).pop() ?? path;

/**
 * Scope picker. Candidates = recently opened projects plus whatever the bot
 * already names, so an assignment to an older or currently missing project is
 * never dropped just because it is not in the recency list.
 */
function BotScope({
  scope,
  projects,
  onChange,
}: {
  scope: Bot["scope"];
  projects: string[];
  onChange: (scope: Bot["scope"], projects: string[]) => void;
}) {
  const [recent, setRecent] = useState<ProjectInfo[]>([]);
  useEffect(() => {
    recentProjects().then(setRecent).catch(() => {});
  }, []);

  const candidates = useMemo(() => {
    const m = new Map<string, boolean>(); // path -> folder exists
    for (const p of recent) m.set(p.path, true);
    for (const p of projects) if (!m.has(p)) m.set(p, false);
    return [...m].sort((a, b) => projectName(a[0]).localeCompare(projectName(b[0])));
  }, [recent, projects]);

  const toggle = (path: string) =>
    onChange(
      "project",
      projects.includes(path) ? projects.filter((p) => p !== path) : [...projects, path],
    );

  return (
    <div className="field">
      <label className="field-label">Scope</label>
      <div className="scope-row">
        {(["global", "project"] as const).map((s) => (
          <button
            key={s}
            type="button"
            className={`scope-opt ${scope === s ? "selected" : ""}`}
            onClick={() => onChange(s, s === "global" ? [] : projects)}
          >
            {s === "global" ? "Global" : "Project"}
          </button>
        ))}
        <span className="dim scope-hint">
          {scope === "global"
            ? "available in every project"
            : "available only in the selected projects"}
        </span>
      </div>
      {scope === "project" && (
        <div className="scope-projects">
          {candidates.length === 0 && (
            <div className="dim">no projects yet — open a project first</div>
          )}
          {candidates.map(([path, exists]) => (
            <label key={path} className="scope-project" title={path}>
              <input
                type="checkbox"
                checked={projects.includes(path)}
                onChange={() => toggle(path)}
              />
              <span>{projectName(path)}</span>
              {!exists && <span className="dim">(folder not found)</span>}
            </label>
          ))}
          {candidates.length > 0 && projects.length === 0 && (
            <div className="dim scope-hint">
              belongs to no project yet — pick at least one for it to show up
            </div>
          )}
        </div>
      )}
    </div>
  );
}

/* ---------------- bot form (new / edit / Boss: agent + model only) ---------------- */

function BotForm({
  project,
  bot,
  agents,
  onSaved,
  onDeleted,
  onCancel,
}: {
  project: string;
  bot: Bot | null; // null = new
  agents: AgentInfo[];
  onSaved: (b: Bot) => void;
  onDeleted: () => void;
  onCancel: () => void;
}) {
  // Boss is hard-coded: only its agent and model can be changed.
  const isBoss = bot?.id === "boss";
  const enabled = agents.filter((a) => a.enabled);
  const [agent, setAgent] = useState(bot?.agent ?? enabled[0]?.id ?? "pi");
  const [options, setOptions] = useState<BotOptions | null>(null);
  const [name, setName] = useState(bot?.name ?? "");
  const [responsibility, setResponsibility] = useState(bot?.responsibility ?? "");
  const [prompt, setPrompt] = useState(bot?.prompt ?? "");
  const [model, setModel] = useState(bot?.model ?? "");
  const [reasoning, setReasoning] = useState(bot?.reasoning ?? "");
  const [tools, setTools] = useState<string[]>([]);
  const [avatar, setAvatar] = useState<number[]>(bot?.avatar ?? []);
  const [scope, setScope] = useState<Bot["scope"]>(bot?.scope ?? "project");
  const [projects, setProjects] = useState<string[]>(
    bot ? bot.projects : project ? [project] : [],
  );
  const [busy, setBusy] = useState(false);
  // internal "design bot" ticket Boss is running for this form
  const [generating, setGenerating] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  // What this agent really offers (probed by the backend). A new bot starts
  // from the agent's default tools and a random default avatar.
  useEffect(() => {
    let alive = true;
    botOptions(agent, project)
      .then((o) => {
        if (!alive) return;
        setOptions(o);
        if (!bot) {
          setTools(o.tools.filter((t) => t.default).map((t) => t.id));
          setAvatar((a) => (a.length ? a : pickAvatar(o.avatars)));
        }
      })
      .catch((e) => alive && setError(String(e)));
    return () => {
      alive = false;
    };
    // `bot` only seeds the form once; it must not re-run on every parent poll.
  }, [agent, project]);

  // poll the design ticket; when done, pull its bot.md into the form
  useEffect(() => {
    if (!generating) return;
    let alive = true;
    const poll = async () => {
      try {
        const [t, comments] = await ticketGet(generating);
        // keep polling: not started yet or still running
        if (!alive || t.status === "draft" || t.status === "in_progress") return;
        if (t.status !== "done") {
          setGenerating(null);
          return setError(`design ${t.status}: ${comments.at(-1)?.text ?? ""}`);
        }
        const def = await ticketBotDef(generating);
        if (!alive) return;
        setPrompt(def.prompt);
        setTools(def.tools); // Boss decides: empty = no tools
        setReasoning(def.reasoning ?? "");
        // clear last: it re-runs this effect, whose cleanup sets alive = false
        setGenerating(null);
      } catch (e) {
        if (alive) {
          setGenerating(null);
          setError(String(e));
        }
      }
    };
    poll();
    const h = setInterval(poll, 1500);
    return () => {
      alive = false;
      clearInterval(h);
    };
  }, [generating]);

  const generate = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      setGenerating((await botGenerate(project, name, responsibility)).id);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, [project, name, responsibility]);

  const save = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      const saved = isBoss
        ? await bossSave(agent, model || null)
        : await botSave(
            {
              id: bot?.id ?? "",
              name,
              responsibility,
              prompt,
              agent,
              model: model || null,
              reasoning: reasoning || null,
              tools,
              scope,
              projects,
              avatar,
              created_at: 0,
              updated_at: 0,
            },
            project,
          );
      onSaved(saved);
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  }, [isBoss, bot, name, responsibility, prompt, agent, model, reasoning, tools, scope, projects, avatar, project, onSaved]);

  const remove = useCallback(async () => {
    if (!bot) return;
    setBusy(true);
    try {
      await botDelete(bot.id);
      onDeleted();
    } catch (e) {
      setError(String(e));
      setBusy(false);
    }
  }, [bot, onDeleted]);

  const upload = async (f: File | undefined) => {
    if (!f) return;
    if (f.size > MAX_AVATAR_BYTES) return setError("image is too large (max 512 KB)");
    try {
      setAvatar(Array.from(new Uint8Array(await f.arrayBuffer())));
    } catch (e) {
      setError(String(e));
    }
  };

  const canSave =
    isBoss || (name.trim().length > 0 && prompt.trim().length > 0 && avatar.length > 0);
  // keep the current value selectable even if the agent's list does not name it
  const models = [...new Set([model, ...(options?.models ?? [])].filter(Boolean))];
  // ...but do not pretend it is one the agent offers (e.g. invented by the LLM)
  const unknownModel =
    model && options && options.models.length > 0 && !options.models.includes(model) ? model : null;
  return (
    <div className="detail bot-form">
      <h2>{bot ? (isBoss ? "Boss (built-in)" : "Edit Bot") : "New Bot"}</h2>
      <div className="bot-head">
        <Avatar bytes={avatar} size={64} />
        {!isBoss && options && (
          <>
            <button onClick={() => setAvatar(pickAvatar(options.avatars))}>randomize</button>
            <label className="file-btn">
              upload image…
              <input
                type="file"
                accept="image/*"
                hidden
                onChange={(e) => upload(e.target.files?.[0])}
              />
            </label>
          </>
        )}
      </div>
      {!isBoss && (
        <BotScope
          scope={scope}
          projects={projects}
          onChange={(s, p) => {
            setScope(s);
            setProjects(p);
          }}
        />
      )}
      {!isBoss && (
        <>
          <div className="field">
            <label className="field-label">Name</label>
            <input value={name} onChange={(e) => setName(e.target.value)} />
          </div>
          <div className="field">
            <div className="field-label row">
              <span>Responsibility</span>
              <button
                className="ghost"
                onClick={generate}
                disabled={busy || !!generating || !name.trim() || !responsibility.trim()}
              >
                {generating ? "Boss is designing…" : "generate prompt & tools"}
              </button>
            </div>
            <textarea
              rows={2}
              placeholder="what is this bot for?"
              value={responsibility}
              onChange={(e) => setResponsibility(e.target.value)}
            />
          </div>
        </>
      )}
      <div className="field">
        <label className="field-label">Agent</label>
        <div className="agent-cards">
          {agents.map((a) => (
            <button
              key={a.id}
              type="button"
              className={`agent-card ${agent === a.id ? "selected" : ""}`}
              disabled={!a.enabled}
              title={a.enabled ? a.note : "coming soon"}
              onClick={() => setAgent(a.id)}
            >
              <AgentIcon id={a.id} label={a.label} />
              <span>{a.label}</span>
              {!a.enabled && <span className="soon">soon</span>}
            </button>
          ))}
        </div>
      </div>
      <div className="form-row">
        <div className="field">
          <label className="field-label">Model</label>
          <select value={model} onChange={(e) => setModel(e.target.value)}>
            <option value="">agent default</option>
            {models.map((m) => (
              <option key={m} value={m}>
                {m}
              </option>
            ))}
          </select>
          {unknownModel && (
            <div className="error" onClick={() => setModel("")} title="click to use the agent default">
              {unknownModel} is not offered by {agent} — click to use the default
            </div>
          )}
        </div>
        {!isBoss && (
          <div className="field">
            <label className="field-label">Reasoning Effort</label>
            <select value={reasoning} onChange={(e) => setReasoning(e.target.value)}>
              <option value="">agent default</option>
              {options?.reasoning.map((r) => (
                <option key={r} value={r}>
                  {r}
                </option>
              ))}
            </select>
          </div>
        )}
      </div>
      {options?.error && <div className="dim meta">{options.error}</div>}
      {!isBoss && (
        <>
          <div className="field">
            <label className="field-label">System Prompt</label>
            <textarea
              className="prompt-input"
              placeholder="appended to the agent's own instructions"
              value={prompt}
              onChange={(e) => setPrompt(e.target.value)}
            />
          </div>
          <div className="field">
            <label className="field-label">
              Tools {tools.length === 0 && <span className="dim">(none)</span>}
            </label>
            <div className="tool-grid">
              {options?.tools.map((t) => (
                <label key={t.id} className="tool-check" title={t.label}>
                  <input
                    type="checkbox"
                    checked={tools.includes(t.id)}
                    onChange={(e) =>
                      setTools(e.target.checked ? [...tools, t.id] : tools.filter((x) => x !== t.id))
                    }
                  />
                  {t.id}
                </label>
              ))}
            </div>
          </div>
        </>
      )}
      <div className="form-row">
        {bot && !isBoss && (
          <button onClick={remove} disabled={busy}>
            delete
          </button>
        )}
        <span className="spacer" />
        <button onClick={onCancel}>close</button>
        <button className="primary" onClick={save} disabled={!canSave || busy}>
          save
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

/* ---------------- main ticket app ---------------- */

type Sel =
  | { kind: "ticket"; id: string }
  | { kind: "new-ticket" }
  | { kind: "bot"; id: string }
  | { kind: "new-bot" };

function TicketApp({
  project,
  tickets,
  bots,
  agents,
  onBotsChanged,
  onSwitch,
}: {
  project: string;
  tickets: Ticket[];
  bots: Bot[];
  agents: AgentInfo[];
  onBotsChanged: () => void;
  onSwitch: () => void;
}) {
  const [selected, setSelected] = useState<Sel | null>(null);
  const name = project.split(/[\\/]/).filter(Boolean).pop() ?? project;
  const isActive = (kind: Sel["kind"], id?: string) => {
    if (!selected || selected.kind !== kind) return false;
    return (
      id === undefined ||
      (selected.kind !== "new-ticket" && selected.kind !== "new-bot" && selected.id === id)
    );
  };

  let main: ReactNode;
  if (!selected) {
    main = (
      <div className="detail empty-state">
        <div className="dim">select a ticket or create one</div>
      </div>
    );
  } else if (selected.kind === "new-ticket") {
    main = (
      <NewTicket
        project={project}
        bots={bots}
        onCreated={(t) => setSelected({ kind: "ticket", id: t.id })}
      />
    );
  } else if (selected.kind === "ticket") {
    const t = tickets.find((x) => x.id === selected.id);
    main = t ? (
      <TicketDetail ticket={t} bot={bots.find((b) => b.id === t.bot)?.name ?? t.bot} />
    ) : null;
  } else {
    const bot = selected.kind === "bot" ? (bots.find((b) => b.id === selected.id) ?? null) : null;
    main = bot || selected.kind === "new-bot" ? (
      <BotForm
        key={bot?.id ?? "new"}
        project={project}
        bot={bot}
        agents={agents}
        onSaved={(b) => {
          onBotsChanged();
          setSelected({ kind: "bot", id: b.id });
        }}
        onDeleted={() => {
          onBotsChanged();
          setSelected(null);
        }}
        onCancel={() => setSelected(null)}
      />
    ) : (
      <div className="detail empty-state">
        <div className="dim">bot not found</div>
      </div>
    );
  }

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
            Bots ({bots.length})
          </h2>
          <button
            className="icon-btn"
            title="new bot"
            onClick={() => setSelected({ kind: "new-bot" })}
          >
            +
          </button>
        </div>
        <ul className="ticket-list bots-list">
          {bots.map((b) => (
            <li
              key={b.id}
              className={isActive("bot", b.id) ? "active" : ""}
              onClick={() => setSelected({ kind: "bot", id: b.id })}
              title={b.responsibility}
            >
              <div className="t-row">
                <Avatar bytes={b.avatar} size={32} agent={b.agent} />
                <span className="t-title">{b.name}</span>
              </div>
            </li>
          ))}
        </ul>
        <div className="tickets-head">
          <h2>
            Tickets ({tickets.length})
          </h2>
          <button
            className="icon-btn"
            title="new ticket"
            onClick={() => setSelected({ kind: "new-ticket" })}
          >
            +
          </button>
        </div>
        <ul className="ticket-list">
          {tickets.map((t) => (
            <li
              key={t.id}
              className={isActive("ticket", t.id) ? "active" : ""}
              onClick={() => setSelected({ kind: "ticket", id: t.id })}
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
      <main>{main}</main>
    </div>
  );
}

export default function App() {
  const [project, setProject] = useState<string | null>(null);
  const [tickets, setTickets] = useState<Ticket[]>([]);
  const [bots, setBots] = useState<Bot[]>([]);
  const [agents, setAgents] = useState<AgentInfo[]>([]);
  const [loaded, setLoaded] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    detectAgents().then(setAgents).catch((e) => setError(String(e)));
  }, []);
  // the bot list depends on the open project: global bots + its scoped ones
  const refreshBots = useCallback(
    () => botsList(project).then(setBots).catch((e) => setError(String(e))),
    [project],
  );
  useEffect(() => {
    refreshBots();
  }, [refreshBots]);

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
      <TicketApp
        project={project}
        tickets={tickets}
        bots={bots}
        agents={agents}
        onBotsChanged={refreshBots}
        onSwitch={switchProject}
      />
      {error && (
        <div className="error floating" onClick={() => setError(null)}>
          {error}
        </div>
      )}
    </>
  );
}
