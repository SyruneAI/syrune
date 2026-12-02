/**
 * Typed wrappers over the Rust commands.
 *
 * Nothing in `src/` imports `@tauri-apps/api` directly except this file, so the
 * exact IPC surface is visible in one place and the frontend can be reasoned
 * about — and, if it ever needs to, run against a stub.
 */
import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Role = "user" | "assistant" | "system" | "tool";

export interface Message {
  role: Role;
  content: string;
  thinking?: string;
  tool_calls?: ToolCallRecord[];
  /** The call this message answers, when role is "tool". */
  tool_call_id?: string;
  created_at: string;
}

export interface ToolCallRecord {
  /** Provider call id, replayed so the model sees the call it made. */
  id?: string;
  name: string;
  arguments: string;
  output: string;
  ok: boolean;
}

export interface Conversation {
  id: string;
  title: string;
  provider: string;
  model: string;
  updated_at: string;
  messages: Message[];
}

export interface Settings {
  provider: string;
  model: string;
  project_root: string | null;
  temperature: number;
  max_tokens: number;
  thinking: boolean;
  tools_enabled: boolean;
  auto_approve: string[];
  blocked_tools: string[];
  system_prompt: string | null;
}

export interface ProviderInfo {
  id: string;
  label: string;
  needs_key: boolean;
  key_url: string;
  models: string[];
  supports_thinking: boolean;
  supports_tools: boolean;
}

export interface KeyStatus {
  provider: string;
  has_key: boolean;
  masked: string | null;
}

export interface ToolSpec {
  name: string;
  description: string;
  parameters: unknown;
}

export interface ToolOutcome {
  ok: boolean;
  output: string;
}

export interface LocalStatus {
  model_present: boolean;
  model_path: string | null;
  model_bytes: number;
  runner_present: boolean;
  runner_path: string | null;
  running: boolean;
  base_url: string;
  model_url: string;
  runner_hint: string;
}

/** Events emitted by the Rust side while a completion streams. */
export type StreamEvent =
  | { type: "delta"; text: string }
  | { type: "thinking"; text: string }
  | { type: "tool_call"; id: string; name: string; arguments: string }
  | { type: "usage"; input_tokens: number; output_tokens: number }
  | { type: "done" }
  | { type: "error"; message: string };

/** A stream event tagged with the stream it belongs to. */
export type ChatEvent = StreamEvent & { stream_id: string };

export const api = {
  listProviders: () => invoke<ProviderInfo[]>("list_providers"),
  toolSpecs: () => invoke<ToolSpec[]>("tool_specs"),

  keyStatus: () => invoke<KeyStatus[]>("key_status"),
  setApiKey: (provider: string, key: string) =>
    invoke<void>("set_api_key", { provider, key }),
  deleteApiKey: (provider: string) => invoke<void>("delete_api_key", { provider }),

  getSettings: () => invoke<Settings>("get_settings"),
  setSettings: (settings: Settings) => invoke<void>("set_settings", { settings }),
  validateProjectRoot: (path: string) =>
    invoke<string>("validate_project_root", { path }),

  listConversations: () => invoke<Conversation[]>("list_conversations"),
  loadConversation: (id: string) => invoke<Conversation>("load_conversation", { id }),
  saveConversation: (conversation: Conversation) =>
    invoke<void>("save_conversation", { conversation }),
  deleteConversation: (id: string) => invoke<void>("delete_conversation", { id }),
  searchConversations: (query: string) =>
    invoke<Conversation[]>("search_conversations", { query }),

  streamChat: (streamId: string, request: unknown) =>
    invoke<void>("stream_chat", { streamId, request }),
  cancelStream: (streamId: string) => invoke<void>("cancel_stream", { streamId }),

  runTool: (name: string, args: unknown) =>
    invoke<ToolOutcome>("run_tool", { name, arguments: args }),

  localStatus: (model: string) => invoke<LocalStatus>("local_status", { model }),
  localDownload: (model: string) => invoke<string>("local_download", { model }),
  localStart: (model: string) => invoke<string>("local_start", { model }),
  localStop: () => invoke<void>("local_stop"),
};

export function onChatEvent(handler: (event: ChatEvent) => void): Promise<UnlistenFn> {
  return listen<ChatEvent>("chat:event", (event) => handler(event.payload));
}

export function onLocalProgress(
  handler: (progress: { written: number; total: number | null }) => void,
): Promise<UnlistenFn> {
  return listen<{ written: number; total: number | null }>("local:progress", (event) =>
    handler(event.payload),
  );
}
