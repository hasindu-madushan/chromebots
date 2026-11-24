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
  agent: string;
  model: string | null;
  status: TicketStatus;
  created_at: number;
  updated_at: number;
  live_model: string | null;
  live_reasoning: string | null;
  live_context_pct: number | null;
  live_context_window: string | null;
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
export const ticketCreate = (
  project: string,
  title: string,
  task: string,
  agent: string,
  model: string | null,
) => invoke<Ticket>("ticket_create", { project, title, task, agent, model });
export const ticketList = (project: string) => invoke<Ticket[]>("ticket_list", { project });
export const ticketGet = (id: string) => invoke<[Ticket, Comment[]]>("ticket_get", { id });
export const ticketSubmit = (id: string) => invoke<void>("ticket_submit", { id });
export const ticketCancel = (id: string) => invoke<void>("ticket_cancel", { id });
