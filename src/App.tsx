import { useCallback, useEffect, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import {
  AgentInfo,
  Snapshot,
  createProject,
  detectAgents,
  sessionKey,
  sessionSend,
  sessionSnapshot,
  sessionStart,
  sessionStop,
} from "./api";

const RECENTS_KEY = "grinder.recents";

function loadRecents(): string[] {
  try {
    return JSON.parse(localStorage.getItem(RECENTS_KEY) ?? "[]");
  } catch {
    return [];
  }
}

function saveRecent(path: string) {
  const recents = [path, ...loadRecents().filter((p) => p !== path)].slice(0, 8);
  localStorage.setItem(RECENTS_KEY, JSON.stringify(recents));
}

export default function App() {
  const [agents, setAgents] = useState<AgentInfo[]>([]);
  const [project, setProject] = useState<string | null>(null);
  const [recents, setRecents] = useState<string[]>(loadRecents());
  const [newName, setNewName] = useState("");
  const [sessionId, setSessionId] = useState<string | null>(null);
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [input, setInput] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [starting, setStarting] = useState(false);

  const screenRef = useRef<HTMLPreElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  useEffect(() => {
    detectAgents().then(setAgents).catch((e) => setError(String(e)));
  }, []);

  // poll the agent screen
  useEffect(() => {
    if (!sessionId) return;
    let alive = true;
    const poll = () =>
      sessionSnapshot(sessionId)
        .then((s) => alive && setSnap(s))
        .catch((e) => alive && setError(String(e)));
    poll();
    const t = setInterval(poll, 300);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [sessionId]);

  // autoscroll
  useEffect(() => {
    const el = screenRef.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [snap]);

  const pickFolder = useCallback(async () => {
    const dir = await open({ directory: true });
    if (typeof dir === "string") {
      setProject(dir);
      saveRecent(dir);
      setRecents(loadRecents());
    }
  }, []);

  const connect = useCallback(async () => {
    if (!project) return;
    setStarting(true);
    setError(null);
    try {
      const id = await sessionStart("pi", project);
      setSessionId(id);
    } catch (e) {
      setError(String(e));
    } finally {
      setStarting(false);
    }
  }, [project]);

  const disconnect = useCallback(async () => {
    if (!sessionId) return;
    await sessionStop(sessionId).catch(() => {});
    setSessionId(null);
    setSnap(null);
  }, [sessionId]);

  const send = useCallback(async () => {
    const text = input.trim();
    if (!text || !sessionId) return;
    setInput("");
    try {
      await sessionSend(sessionId, text);
    } catch (e) {
      setError(String(e));
    }
  }, [input, sessionId]);

  const key = useCallback(
    async (k: string) => {
      if (!sessionId) return;
      try {
        await sessionKey(sessionId, k);
      } catch (e) {
        setError(String(e));
      }
    },
    [sessionId],
  );

  const newProject = useCallback(async () => {
    if (!newName.trim()) return;
    const parent = await open({ directory: true });
    if (typeof parent !== "string") return;
    try {
      const dir = await createProject(parent, newName.trim());
      setProject(dir);
      saveRecent(dir);
      setRecents(loadRecents());
      setNewName("");
    } catch (e) {
      setError(String(e));
    }
  }, [newName]);

  if (sessionId) {
    const st = snap?.state;
    return (
      <div className="app session">
        <header>
          <button className="ghost" onClick={disconnect} title="End session">
            ←
          </button>
          <span className="agent">pi</span>
          {st?.model && <span className="chip">{st.model}</span>}
          {st?.thinking && st.thinking !== "off" && (
            <span className="chip dim">{st.thinking}</span>
          )}
          {st?.context_pct !== null && st?.context_pct !== undefined && (
            <span className="chip dim">
              ctx {st.context_pct}%/{st.context_window ?? ""}
            </span>
          )}
          {st?.tokens_in && st?.tokens_out && (
            <span className="chip dim" title="last exchange tokens">
              ↑{st.tokens_in} ↓{st.tokens_out}
              {st.cost ? ` ${st.cost}` : ""}
            </span>
          )}
          <span className="spacer" />
          <span className={`status ${st?.status ?? "unknown"}`}>
            {st?.status === "working" ? "● working" : st?.status === "idle" ? "○ idle" : "· ?"}
          </span>
          <button className="ghost" onClick={() => key("ctrl+p")} title="Cycle model (Ctrl+P)">
            model ⇄
          </button>
          <button className="ghost" onClick={() => key("escape")} title="Interrupt (Esc)">
            esc
          </button>
        </header>
        <main className="chat" ref={screenRef}>
          {(snap?.messages ?? []).map((m, i) =>
            m.tool ? (
              <details key={i} className="msg tool">
                <summary>{m.text.split("\n")[0]}</summary>
                <pre className="tool-body">{m.text.split("\n").slice(1).join("\n")}</pre>
              </details>
            ) : m.thinking ? (
              <details key={i} className="msg thinking">
                <summary>Thinking…</summary>
                <div className="thinking-body">{m.text}</div>
              </details>
            ) : (
              <div key={i} className={`msg ${m.role}`}>
                {m.text}
              </div>
            ),
          )}
          {snap?.messages.length === 0 && !snap?.exited && (
            <div className="dim msg-empty">connected — say something to start</div>
          )}
          {snap?.exited && <div className="dim msg-empty">agent exited</div>}
        </main>
        {error && (
          <div className="error" onClick={() => setError(null)}>
            {error}
          </div>
        )}
        <footer>
          <input
            ref={inputRef}
            autoFocus
            placeholder={`message pi — working in ${project}`}
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && send()}
          />
          <button onClick={send} disabled={!input.trim()}>
            send
          </button>
        </footer>
      </div>
    );
  }

  return (
    <div className="app home">
      <header>
        <h1>grinder</h1>
        <span className="dim">meta harness · phase 1: pi</span>
      </header>

      <section>
        <h2>agents</h2>
        {agents.map((a) => (
          <div key={a.id} className={`agent-row ${a.enabled ? "" : "disabled"}`}>
            <span className="name">{a.label}</span>
            <span className="dim">{a.enabled ? a.note : "coming soon"}</span>
            <span className="spacer" />
            {a.enabled && (
              <button onClick={connect} disabled={!project || starting || !a.installed}>
                {a.installed ? "connect" : "not found"}
              </button>
            )}
          </div>
        ))}
        {!project && <p className="dim hint">pick a project first</p>}
      </section>

      <section>
        <h2>project</h2>
        <div className="project-actions">
          <button onClick={pickFolder}>open folder…</button>
          <input
            placeholder="new project name"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && newProject()}
          />
          <button onClick={newProject} disabled={!newName.trim()}>
            create
          </button>
        </div>
        {project && <p className="selected">{project}</p>}
        {recents.length > 0 && (
          <ul className="recents">
            {recents.map((r) => (
              <li
                key={r}
                className={r === project ? "active" : ""}
                onClick={() => {
                  setProject(r);
                  saveRecent(r);
                }}
              >
                {r}
              </li>
            ))}
          </ul>
        )}
      </section>

      {error && (
        <div className="error" onClick={() => setError(null)}>
          {error}
        </div>
      )}
    </div>
  );
}
