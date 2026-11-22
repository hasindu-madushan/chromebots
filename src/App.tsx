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

// agent-agnostic token formatting: parse "1.0M"/"5.5k"/"701" -> count, and back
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

function ContextRing({ pct, tip }: { pct: number | null; tip: React.ReactNode }) {
  const C = 2 * Math.PI * 7;
  const p = Math.max(0, Math.min(100, pct ?? 0));
  return (
    <span className="ring-wrap" tabIndex={0}>
      <svg width="18" height="18" viewBox="0 0 18 18">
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
      <span className="tip">{tip}</span>
    </span>
  );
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

  const screenRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const stickRef = useRef(true); // autoscroll only while user is at the bottom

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

  // autoscroll: only while the user is pinned to the bottom AND the
  // transcript actually changed; a wheel-up unsticks instantly (native
  // listener — don't depend on React scroll events firing)
  const lastSigRef = useRef("");
  useEffect(() => {
    const el = screenRef.current;
    if (!el) return;
    const last = snap?.messages.at(-1);
    const sig = `${snap?.messages.length ?? 0}:${last?.text.length ?? 0}`;
    if (sig !== lastSigRef.current) {
      lastSigRef.current = sig;
      if (stickRef.current) el.scrollTop = el.scrollHeight;
    }
  }, [snap]);

  useEffect(() => {
    const el = screenRef.current;
    if (!el) return;
    const unstick = (e: WheelEvent) => {
      if (e.deltaY < 0) stickRef.current = false;
    };
    el.addEventListener("wheel", unstick, { passive: true });
    return () => el.removeEventListener("wheel", unstick);
  }, [sessionId]);

  const onChatScroll = useCallback(() => {
    const el = screenRef.current;
    if (!el) return;
    // re-stick only when genuinely back at the bottom
    stickRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 120;
  }, []);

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

  const send = useCallback(
    async (textArg?: string) => {
      const text = (textArg ?? input).trim();
      if (!text || !sessionId) return;
      setInput("");
      stickRef.current = true; // new turn: follow the output again
      try {
        await sessionSend(sessionId, text);
      } catch (e) {
        setError(String(e));
      }
    },
    [input, sessionId],
  );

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
          <span className="spacer" />
          <span className={`status ${st?.status ?? "unknown"}`}>
            {st?.status === "working" ? "● working" : st?.status === "idle" ? "○ idle" : "· ?"}
          </span>
          <button className="ghost" onClick={() => key("escape")} title="Interrupt (Esc)">
            esc
          </button>
        </header>
        <main className="chat" ref={screenRef} onScroll={onChatScroll}>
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
        <footer className="composer">
          <textarea
            ref={inputRef}
            autoFocus
            rows={2}
            placeholder="type a message for pi"
            value={input}
            onChange={(e) => {
              setInput(e.target.value);
              const el = e.target;
              el.style.height = "auto";
              el.style.height = Math.min(el.scrollHeight, 160) + "px";
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                send();
              }
            }}
          />
          <div className="composer-row">
            <span className="spacer" />
            <button
              className="ghost model-btn"
              onClick={() => key("ctrl+p")}
              title="cycle model (ctrl+p)"
            >
              {st?.model ?? "model"}
              {st?.thinking && st.thinking !== "off" && (
                <span className="thinking-level"> · {st.thinking}</span>
              )}
            </button>
            {st && (
              <ContextRing
                pct={st.context_pct}
                tip={
                  <>
                    {st.context_pct !== null && st.context_pct !== undefined && (
                      <span className="tip-row">
                        <span className="k">context</span>
                        <span className="v">
                          {(() => {
                            const win = parseTok(st.context_window);
                            const used = win ? Math.round((win * st.context_pct) / 100) : null;
                            return used && win
                              ? `${fmtTok(used)}/${fmtTok(win)} (${st.context_pct}%)`
                              : `${st.context_pct}%`;
                          })()}
                        </span>
                      </span>
                    )}
                    {st.tokens_in && (
                      <span className="tip-row">
                        <span className="k">tokens</span>
                        <span className="v">
                          ↑ {st.tokens_in} · ↓ {st.tokens_out ?? "?"}
                        </span>
                      </span>
                    )}
                    {st.reasoning_tokens && (
                      <span className="tip-row">
                        <span className="k">reasoning</span>
                        <span className="v">{st.reasoning_tokens}</span>
                      </span>
                    )}
                    {st.cache_pct !== null && st.cache_pct !== undefined && (
                      <span className="tip-row">
                        <span className="k">cache</span>
                        <span className="v">{st.cache_pct}%</span>
                      </span>
                    )}
                    {st.cost && (
                      <span className="tip-row">
                        <span className="k">cost</span>
                        <span className="v">{st.cost}</span>
                      </span>
                    )}
                  </>
                }
              />
            )}
            <button className="send" onClick={() => send()} disabled={!input.trim()} title="send (Enter)">
              ↑
            </button>
          </div>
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
