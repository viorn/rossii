/**
 * token-speed.ts — how fast the model generates, estimated on the client.
 *
 * Why there is no exact number to show: goose's `usage_update` carries
 * `used`/`size` — the CONTEXT window (cumulative prompt + completion + tool
 * output) — plus an optional `cost`, and nothing else. There is no token
 * count for the turn being generated and no duration, so tokens-per-second
 * cannot be derived from the protocol. (Live probe, goose 1.57.0: the only
 * usage update of a session was `{used: 0, size: 64000}` sent during
 * `session/new`.) Adding `duration_ms` upstream in block/goose would give a
 * real figure; see `.agents/protocols/acp-token-speed/decision.md`.
 *
 * So the chat measures what it can see: the arrival timing of the streamed
 * output chunks. `agent_message_chunk` / `agent_thought_chunk` are the model
 * emitting text, and their rate is the decode speed times an unknown
 * characters-per-token ratio. `CHARS_PER_TOKEN` is the usual English/code
 * average; CJK and dense JSON drift from it, which is why the status bar
 * prints the figure with a leading `~`.
 *
 * The pure helpers live here (and are unit-tested in
 * `scripts/acp-token-speed-test.ts`); the state they read, and the repaint,
 * belong to chat-stream.ts.
 */

/**
 * Average characters per token. English prose is ~4, source code (dense in
 * punctuation and identifiers) ~3–3.5, mixed answers settle around 3.6.
 * Used ONLY for this estimate — nothing else in the chat counts tokens.
 */
export const CHARS_PER_TOKEN = 3.6;

/**
 * Shortest window worth reporting. The first chunk of a burst starts the
 * clock, so the first few chunks would divide by a handful of milliseconds
 * and print a meaningless four-digit speed.
 */
export const MIN_SPEED_WINDOW_MS = 400;

/**
 * How often a *new* estimate may repaint the status bar. Chunks arrive every
 * few milliseconds; the number is unreadable if it is rewritten that often.
 */
export const SPEED_REFRESH_MS = 250;

/** Estimated tokens for a character count. */
export function estimateTokens(chars: number): number {
  if (!Number.isFinite(chars) || chars <= 0) return 0;
  return chars / CHARS_PER_TOKEN;
}

/**
 * Tokens per second over a measured window, or `null` while the window is too
 * short to mean anything (or when no characters were streamed at all).
 */
export function tokensPerSecond(chars: number, elapsedMs: number): number | null {
  if (!Number.isFinite(chars) || chars <= 0) return null;
  if (!Number.isFinite(elapsedMs) || elapsedMs < MIN_SPEED_WINDOW_MS) return null;
  const seconds = elapsedMs / 1000;
  if (seconds <= 0) return null;
  return estimateTokens(chars) / seconds;
}

/**
 * Status-bar fragment: `⚡ ~38 tok/s`, or `""` when nothing has been measured.
 *
 * One decimal below 10 tok/s (a slow local model is discernible at that
 * resolution), whole numbers above it.
 */
export function formatTokenSpeed(tps: number | null | undefined): string {
  if (tps === null || tps === undefined) return "";
  if (!Number.isFinite(tps) || tps <= 0) return "";
  const text = tps < 10 ? tps.toFixed(1) : String(Math.round(tps));
  return `⚡ ~${text} tok/s`;
}