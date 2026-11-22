import { invoke } from "@tauri-apps/api/core";

export interface AgentInfo {
  id: string;
  label: string;
  installed: boolean;
  enabled: boolean;
  note: string;
}

export interface AgentState {
  status: "idle" | "working" | "unknown";
  model: string | null;
  thinking: string | null;
  context_pct: number | null;
  context_window: string | null;
  cwd: string | null;
  tokens_in: string | null;
  tokens_out: string | null;
  reasoning_tokens: string | null;
  cost: string | null;
  cache_pct: number | null;
}

export interface ChatMessage {
  role: "user" | "assistant";
  text: string;
  thinking?: boolean;
  tool?: boolean;
}

export interface Snapshot {
  messages: ChatMessage[];
  exited: boolean;
  state: AgentState;
}

export const detectAgents = () => invoke<AgentInfo[]>("detect_agents");
export const createProject = (parent: string, name: string) =>
  invoke<string>("create_project", { parent, name });
export const sessionStart = (agentId: string, project: string) =>
  invoke<string>("session_start", { agentId, project });
export const sessionSend = (id: string, text: string) =>
  invoke<void>("session_send", { id, text });
export const sessionKey = (id: string, key: string) =>
  invoke<void>("session_key", { id, key });
export const sessionSnapshot = (id: string) =>
  invoke<Snapshot>("session_snapshot", { id });
export const sessionResize = (id: string, cols: number, rows: number) =>
  invoke<void>("session_resize", { id, cols, rows });
export const sessionStop = (id: string) => invoke<void>("session_stop", { id });
