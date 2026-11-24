import { invoke } from "@tauri-apps/api/core";

export interface AgentInfo {
  id: string;
  label: string;
  installed: boolean;
  enabled: boolean;
  note: string;
}

export type TicketStatus =
  | "draft"
  | "in_progress"
  | "done"
  | "blocked"
  | "failed"
  | "cancelled";

export interface Ticket {
  id: string;
  project: string;
  title: string;
  task: string;
  bot: string;
  status: TicketStatus;
  created_at: number;
  updated_at: number;
  internal: boolean;
  live_model: string | null;
  live_reasoning: string | null;
  live_context_pct: number | null;
  live_context_window: string | null;
}

/** A named persona + run settings for an agent provider (`agent`). `boss` is built-in. */
export interface Bot {
  id: string;
  name: string;
  responsibility: string;
  prompt: string;
  agent: string;
  model: string | null;
  reasoning: string | null;
  tools: string[]; // explicit; empty = no tools
  scope: "global" | "project"; // project = only in `projects`
  projects: string[]; // project paths; a scoped bot may have none yet
  avatar: number[]; // image bytes (default: SVG fox, or an uploaded image)
  created_at: number;
  updated_at: number;
}

export interface BotOptions {
  models: string[];
  reasoning: string[];
  tools: { id: string; label: string; default: boolean }[];
  avatars: number[][]; // default avatars, SVG bytes
  error: string | null;
}

export interface Comment {
  id: number;
  author: string; // "agent" | "system"
  text: string;
  created_at: number;
}

export interface ProjectInfo {
  path: string;
  opened_at: number;
}

export const detectAgents = () => invoke<AgentInfo[]>("detect_agents");
export const createProject = (parent: string, name: string) =>
  invoke<string>("create_project", { parent, name });
export const cloneProject = (url: string, parent: string) =>
  invoke<string>("clone_project", { url, parent });
export const recentProjects = () => invoke<ProjectInfo[]>("recent_projects");
export const getLastProject = () => invoke<string | null>("get_last_project");
export const openProject = (path: string) => invoke<Ticket[]>("open_project", { path });
// `project` filters to the bots it may use (Boss + global + its scoped ones)
export const botsList = (project?: string | null) =>
  invoke<Bot[]>("bots_list", { project: project ?? null });
export const botSave = (bot: Bot, cwd: string) => invoke<Bot>("bot_save", { bot, cwd });
export const bossSave = (agent: string, model: string | null) =>
  invoke<Bot>("boss_save", { agent, model });
export const botDelete = (id: string) => invoke<void>("bot_delete", { id });
export const botOptions = (agent: string, cwd: string) =>
  invoke<BotOptions>("bot_options", { agent, cwd });
export const botGenerate = (project: string, name: string, responsibility: string) =>
  invoke<Ticket>("bot_generate", { project, name, responsibility });
export const ticketBotDef = (id: string) => invoke<Bot>("ticket_bot_def", { id });
export const ticketCreate = (project: string, title: string, task: string, bot: string) =>
  invoke<Ticket>("ticket_create", { project, title, task, bot });
export const ticketList = (project: string) => invoke<Ticket[]>("ticket_list", { project });
export const ticketGet = (id: string) => invoke<[Ticket, Comment[]]>("ticket_get", { id });
export const ticketSubmit = (id: string) => invoke<void>("ticket_submit", { id });
export const ticketCancel = (id: string) => invoke<void>("ticket_cancel", { id });
