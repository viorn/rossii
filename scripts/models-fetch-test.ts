#!/usr/bin/env bun
/**
 * Unit tests for the OpenAI-compatible model fetch (`fetchModels` in src/models.ts),
 * driven against a real local HTTP server instead of a mocked `fetch`.
 *
 * Why the missing-key case matters: a self-hosted provider (LocalAI, llama.cpp,
 * vLLM, LM Studio) declares `requires_auth: false`, an empty `api_key_env` and no
 * `headers`, so no token resolves for it — and the fetch used to refuse before
 * sending anything ("No API key found for …"), even though goose itself talks to
 * that same server without a key. Live check against such a server
 * (`custom_localai`, http://192.168.1.134:9090/v1/models) answers HTTP 200 with
 * no Authorization header at all.
 *
 * What is pinned:
 * - no token → request goes out WITHOUT an Authorization header, and succeeds
 * - a token → `Authorization: Bearer <token>`
 * - `base_url` with and without a trailing `/v1`, and with trailing slashes
 * - ids sorted, `context_limit` / `max_context_length` extracted
 * - 401/403 with a token → "invalid or expired" + the env var name
 * - 401/403 without a token → points at the provider JSON, not at an env var
 *   that was never configured
 * - no `base_url` → a clear error instead of a TypeError on undefined
 *
 * Usage: bun run test:models   (or `bun run test`)
 */

import assert from "node:assert/strict";

import { fetchModels } from "../src/models";
import type { ProviderInfo } from "../src/config";

type Check = [name: string, run: () => Promise<void>];

const checks: Check[] = [];

const ok = (name: string, run: () => Promise<void>): void => {
  checks.push([name, run]);
};

// ─── test server ────────────────────────────────────────────────────────────

interface Seen {
  path: string;
  authorization: string | null;
}

let seen: Seen[] = [];
let status = 200;
let body: unknown = {
  data: [
    { id: "b-model" },
    { id: "a-model", context_limit: 32000 },
    { id: "c-model", max_context_length: 64000 },
  ],
};

const server = Bun.serve({
  port: 0,
  fetch(request) {
    seen.push({
      path: new URL(request.url).pathname,
      authorization: request.headers.get("authorization"),
    });
    if (status !== 200) return new Response("denied", { status });
    return Response.json(body);
  },
});

const BASE = `http://127.0.0.1:${server.port}`;

function provider(overrides: Partial<ProviderInfo> = {}): ProviderInfo {
  return { name: "custom_localai", model: "m", engine: "openai", baseUrl: BASE, ...overrides };
}

function reset(): void {
  seen = [];
  status = 200;
}

// ─── auth ───────────────────────────────────────────────────────────────────

ok("no token → no Authorization header, models still returned", async () => {
  reset();
  const models = await fetchModels(provider());
  assert.equal(seen.length, 1);
  assert.equal(seen[0].authorization, null);
  assert.deepEqual(models.map((m) => m.id), ["a-model", "b-model", "c-model"]);
});

ok("a token → Bearer <token>", async () => {
  reset();
  await fetchModels(provider({ authToken: "sk-test" }));
  assert.equal(seen[0].authorization, "Bearer sk-test");
});

// ─── url building ───────────────────────────────────────────────────────────

ok("base_url without /v1 → /v1/models", async () => {
  reset();
  await fetchModels(provider());
  assert.equal(seen[0].path, "/v1/models");
});

ok("base_url already ending in /v1 → /models (no /v1/v1)", async () => {
  reset();
  await fetchModels(provider({ baseUrl: `${BASE}/v1` }));
  assert.equal(seen[0].path, "/v1/models");
});

ok("trailing slashes are not doubled", async () => {
  reset();
  await fetchModels(provider({ baseUrl: `${BASE}/v1//` }));
  assert.equal(seen[0].path, "/v1/models");
});

// ─── payload ────────────────────────────────────────────────────────────────

ok("context limits are extracted from both field names", async () => {
  reset();
  const models = await fetchModels(provider());
  const byId = new Map(models.map((m) => [m.id, m.contextLimit]));
  assert.equal(byId.get("a-model"), 32000);
  assert.equal(byId.get("c-model"), 64000);
  assert.equal(byId.get("b-model"), undefined);
});

ok("context_length (RouterAI/OpenRouter) is extracted too", async () => {
  reset();
  body = { data: [{ id: "r-model", context_length: 1048576 }] };
  const models = await fetchModels(provider());
  body = { data: [{ id: "b-model" }, { id: "a-model", context_limit: 32000 }, { id: "c-model", max_context_length: 64000 }] };
  assert.equal(models[0].id, "r-model");
  assert.equal(models[0].contextLimit, 1048576);
});

ok("modality is extracted from architecture.input_modalities and modality string", async () => {
  reset();
  body = {
    data: [
      {
        id: "vision-model",
        context_window: 131072,
        architecture: { modality: "text+image->text", input_modalities: ["text", "image"], output_modalities: ["text"] },
      },
      {
        id: "text-model",
        context_window: 65536,
        architecture: { modality: "text->text", input_modalities: ["text"], output_modalities: ["text"] },
      },
      {
        id: "modality-only",
        architecture: { modality: "text+image+video->text" },
      },
      { id: "legacy-vision", supports_vision: true },
      { id: "plain" },
    ],
  };
  const models = await fetchModels(provider());
  body = { data: [{ id: "b-model" }, { id: "a-model", context_limit: 32000 }, { id: "c-model", max_context_length: 64000 }] };
  const byId = new Map(models.map((m) => [m.id, m]));
  assert.deepEqual(byId.get("vision-model")?.inputModalities, ["text", "image"]);
  assert.equal(byId.get("vision-model")?.supportsVision, true);
  assert.deepEqual(byId.get("text-model")?.inputModalities, ["text"]);
  assert.equal(byId.get("text-model")?.supportsVision, false);
  assert.deepEqual(byId.get("modality-only")?.inputModalities, ["text", "image", "video"]);
  assert.equal(byId.get("modality-only")?.supportsVision, true);
  assert.equal(byId.get("legacy-vision")?.supportsVision, true);
  assert.equal(byId.get("plain")?.supportsVision, undefined);
  assert.equal(byId.get("plain")?.inputModalities, undefined);
});

ok("an empty list is not an error", async () => {
  reset();
  body = { data: [] };
  const models = await fetchModels(provider());
  body = { data: [{ id: "b-model" }, { id: "a-model", context_limit: 32000 }, { id: "c-model", max_context_length: 64000 }] };
  assert.deepEqual(models, []);
});

// ─── failures ───────────────────────────────────────────────────────────────

ok("401 with a token → names the key, not 'no key found'", async () => {
  reset();
  status = 401;
  await assert.rejects(
    () => fetchModels(provider({ authToken: "bad" })),
    (error: Error) => {
      assert.match(error.message, /Authentication failed \(HTTP 401\)/);
      assert.match(error.message, /invalid or expired/);
      assert.match(error.message, /CUSTOM_LOCALAI_API_KEY/);
      assert.doesNotMatch(error.message, /No API key found/);
      return true;
    },
  );
});

ok("403 without a token → points at the provider JSON", async () => {
  reset();
  status = 403;
  await assert.rejects(
    () => fetchModels(provider()),
    (error: Error) => {
      assert.match(error.message, /Authentication failed \(HTTP 403\)/);
      assert.match(error.message, /was asked without a key/);
      assert.match(error.message, /custom_providers\/custom_localai\.json/);
      return true;
    },
  );
});

ok("a declared-but-unresolved key env var is named in the message", async () => {
  reset();
  status = 401;
  await assert.rejects(
    () => fetchModels(provider({ apiKeyEnv: "MY_LOCAL_KEY" })),
    (error: Error) => {
      assert.match(error.message, /MY_LOCAL_KEY/);
      return true;
    },
  );
});

ok("a non-401 HTTP error is surfaced as-is", async () => {
  reset();
  status = 500;
  await assert.rejects(() => fetchModels(provider()), /HTTP 500/);
});

ok("no base_url → clear error, no request sent", async () => {
  reset();
  await assert.rejects(
    () => fetchModels(provider({ baseUrl: undefined })),
    /has no base_url/,
  );
  assert.equal(seen.length, 0);
});

// ─── runner ─────────────────────────────────────────────────────────────────

let failed = 0;
for (const [name, run] of checks) {
  try {
    await run();
    console.log(`✅ ${name}`);
  } catch (error) {
    failed++;
    console.error(`❌ ${name}`);
    console.error(error);
  }
}

server.stop(true);

if (failed > 0) {
  console.error(`\n❌ ${failed} of ${checks.length} checks failed`);
  process.exit(1);
}
console.log(`\n✅ ${checks.length} checks passed`);
