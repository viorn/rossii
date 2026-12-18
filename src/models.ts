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
  /** Input modalities the provider advertises, lower-cased
   *  (`architecture.input_modalities`, `architecture.modality` like
   *  `text+image->text`, or top-level `input_modalities`). */
  inputModalities?: string[];
  /** True when the provider advertises image input. goose's custom provider
   *  JSON has no modality list — its only multimodal flag is
   *  `supports_vision`, so that is what gets persisted. */
  supportsVision?: boolean;
}

/**
 * Try to extract context limit from a model object returned by the API.
 * Standard OpenAI /v1/models doesn't include context window info,
 * but some custom providers (like KodikRouter and RouterAI) add extra fields.
 * RouterAI reports `context_length` (OpenRouter convention), KodikRouter
 * `context_window`; both are handled.
 */
function extractContextLimit(model: any): number | undefined {
  if (typeof model !== "object" || model === null) return undefined;

  // Various field names used by different providers
  for (const field of ["context_limit", "max_context_length", "max_context", "context_window", "context_length", "max_tokens"]) {
    const val = model[field];
    if (val !== undefined && val !== null) {
      const num = Number(val);
      if (!isNaN(num) && num > 0) return num;
    }
  }
  return undefined;
}

/**
 * Input modalities a provider reports. KodikRouter and RouterAI both use the
 * OpenRouter shape:
 *   "architecture": { "modality": "text+image->text",
 *                     "input_modalities": ["text", "image"] }
 * and some providers put `input_modalities` / `modality` at the top level.
 * Returns undefined when the response says nothing about modality.
 */
function extractInputModalities(model: any): string[] | undefined {
  if (typeof model !== "object" || model === null) return undefined;

  const list = model.architecture?.input_modalities ?? model.input_modalities;
  if (Array.isArray(list)) {
    const modalities = list
      .filter((m: any) => typeof m === "string" && m.trim())
      .map((m: string) => m.trim().toLowerCase());
    if (modalities.length > 0) return modalities;
  }

  const modality = model.architecture?.modality ?? model.modality;
  if (typeof modality === "string" && modality.includes("->")) {
    const input = modality.split("->")[0];
    const modalities = input
      .split("+")
      .map((m: string) => m.trim().toLowerCase())
      .filter(Boolean);
    if (modalities.length > 0) return modalities;
  }

  return undefined;
}

function extractSupportsVision(model: any, inputModalities?: string[]): boolean | undefined {
  if (inputModalities) return inputModalities.includes("image");
  if (typeof model?.supports_vision === "boolean") return model.supports_vision;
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
    .map((m: any) => {
      const inputModalities = extractInputModalities(m);
      const supportsVision = extractSupportsVision(m, inputModalities);
      const info: ApiModelInfo = { id: m.id, contextLimit: extractContextLimit(m) };
      if (inputModalities) info.inputModalities = inputModalities;
      if (supportsVision !== undefined) info.supportsVision = supportsVision;
      return info;
    })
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