/**
 * Model discovery — Ollama detection + OpenAI-compatible API fetcher
 */

import type { ProviderInfo } from "./config";
import { spinner } from "@clack/prompts";

// ─── Ollama ──────────────────────────────────────────────────────────────────

const OLLAMA_HOST = "http://localhost:11434";

export interface OllamaModelInfo {
  name: string;
  supportsTools: boolean;
}

/** Check if Ollama is running and return available models with capabilities */
export async function detectOllama(): Promise<OllamaModelInfo[] | null> {
  try {
    const response = await fetch(`${OLLAMA_HOST}/api/tags`, {
      signal: AbortSignal.timeout(2_000),
    });
    if (!response.ok) return null;
    const data: any = await response.json();
    const models: OllamaModelInfo[] = (data.models || [])
      .map((m: any) => ({
        name: m.name,
        supportsTools: (m.capabilities || []).includes("tools"),
      }))
      .sort((a: OllamaModelInfo, b: OllamaModelInfo) => a.name.localeCompare(b.name));
    return models.length > 0 ? models : null;
  } catch {
    return null;
  }
}

// ─── API model info ──────────────────────────────────────────────────────────

export interface ApiModelInfo {
  id: string;
  contextLimit?: number;
}

/**
 * Try to extract context limit from a model object returned by the API.
 * Standard OpenAI /v1/models doesn't include context window info,
 * but some custom providers (like KodikRouter) add extra fields.
 */
function extractContextLimit(model: any): number | undefined {
  if (typeof model !== "object" || model === null) return undefined;

  // Various field names used by different providers
  for (const field of ["context_limit", "max_context_length", "max_context", "context_window", "max_tokens"]) {
    const val = model[field];
    if (val !== undefined && val !== null) {
      const num = Number(val);
      if (!isNaN(num) && num > 0) return num;
    }
  }
  return undefined;
}

// ─── OpenAI API model fetcher ────────────────────────────────────────────────

/**
 * The env var that would hold this provider's key when its JSON does not name
 * one: goose's own convention is the FULL provider name uppercased, so
 * `custom_localai` → `CUSTOM_LOCALAI_API_KEY` (stripping the `custom_` prefix
 * produced `LOCALAI_API_KEY`, an env var nothing ever sets).
 */
function apiKeyEnvHint(provider: ProviderInfo): string {
  return provider.apiKeyEnv || `${provider.name.toUpperCase()}_API_KEY`;
}

/**
 * Fetch the provider's model list without touching the terminal.
 *
 * The chat TUI drives its own rendering and owns the alternate screen, so it
 * must not let `@clack/prompts` paint a spinner over it — it calls this and
 * reports the result in the transcript. `fetchModelsFromApi` below keeps the
 * spinner for the wizard.
 */
export async function fetchModels(provider: ProviderInfo): Promise<ApiModelInfo[]> {
  if (!provider.baseUrl) {
    throw new Error(`"${provider.name}" has no base_url — it is not an HTTP provider, so it has no /v1/models to ask.`);
  }

  // A provider without auth is normal: a local server (LocalAI, llama.cpp,
  // vLLM, LM Studio) its JSON declares with `requires_auth: false`, empty
  // `api_key_env` and no `headers.Authorization`. Such a fetch is sent without
  // the header instead of refusing — goose itself talks to the same server
  // without a key. When the server *does* want one, its 401 says so below.
  const base = provider.baseUrl.replace(/\/+$/, "");
  const url = base.endsWith("/v1") ? `${base}/models` : `${base}/v1/models`;
  const headers: Record<string, string> = { "Content-Type": "application/json" };
  if (provider.authToken) headers["Authorization"] = `Bearer ${provider.authToken}`;

  const response = await fetch(url, { headers, signal: AbortSignal.timeout(15_000) });
  if (response.status === 401 || response.status === 403) {
    const envHint = apiKeyEnvHint(provider);
    throw new Error(
      `Authentication failed (HTTP ${response.status}). ` +
      (provider.authToken
        ? `The API key for "${provider.name}" may be invalid or expired. Check your $${envHint} environment variable.`
        : `"${provider.name}" was asked without a key. Set $${envHint}, or add ` +
          `"headers": {"Authorization": "Bearer <key>"} to ~/.config/goose/custom_providers/${provider.name}.json.`)
    );
  }
  if (!response.ok) throw new Error(`HTTP ${response.status}: ${response.statusText}`);

  const data: any = await response.json();
  return (data.data || [])
    .map((m: any) => ({ id: m.id, contextLimit: extractContextLimit(m) }))
    .sort((a: ApiModelInfo, b: ApiModelInfo) => a.id.localeCompare(b.id));
}

/** Wizard flavour: same fetch, with the clack spinner and its summary line. */
export async function fetchModelsFromApi(provider: ProviderInfo): Promise<ApiModelInfo[]> {
  const s = spinner();
  s.start(`Fetching models from ${provider.baseUrl}...`);
  try {
    const models = await fetchModels(provider);
    const withCtx = models.filter((m) => m.contextLimit !== undefined).length;
    s.stop(`Found ${models.length} models${withCtx > 0 ? ` (${withCtx} with context limit)` : ""}`);
    return models;
  } catch (error) {
    s.stop(`Failed: ${String((error as Error)?.message ?? error)}`);
    throw error;
  }
}