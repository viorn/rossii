/**
 * Utility functions for rossii
 */

import { basename, resolve } from "node:path";

import pc from "picocolors";

// ─── Shared presentation ─────────────────────────────────────────────────────

/**
 * Accent of the expand/collapse hint on the collapsible chat blocks (thought
 * and tool call). One colour for both, independent of the block's status: the
 * hint says what a click does, it is not a state.
 */
export const hintAccent = pc.cyan;

// ─── Environment ─────────────────────────────────────────────────────────────

/**
 * Read a `ROSSII_*` setting, falling back to the pre-rename `CGOOSE_*` spelling.
 *
 * The project was called cgoose until 3.0.0, and shell profiles, recipes and CI
 * files still export the old names. Honouring both means the rename does not
 * silently switch a watchdog off (a malformed timeout warns, but an *ignored*
 * variable is invisible).
 */
export function env(name: string): string | undefined {
  return process.env[`ROSSII_${name}`] ?? process.env[`CGOOSE_${name}`];
}

/** True when the setting is present under either spelling. */
export function hasEnv(name: string): boolean {
  return env(name) !== undefined;
}

/**
 * The spelling the setting is present under — `ROSSII_<name>` or the legacy
 * `CGOOSE_<name>` — so a warning can name the variable the user actually set.
 */
export function envVarName(name: string): string | undefined {
  const current = `ROSSII_${name}`;
  if (process.env[current] !== undefined) return current;
  const legacy = `CGOOSE_${name}`;
  return process.env[legacy] !== undefined ? legacy : undefined;
}

/** Set a setting under the new spelling and drop the legacy one. */
export function setEnv(name: string, value: string | undefined): void {
  if (value === undefined) {
    delete process.env[`ROSSII_${name}`];
    delete process.env[`CGOOSE_${name}`];
  } else {
    process.env[`ROSSII_${name}`] = value;
    delete process.env[`CGOOSE_${name}`];
  }
}

export function getCurrentDirName(): string {
  return basename(resolve("."));
}

/**
 * Group thousands with plain ASCII spaces: `1000000` → `"1 000 000"`.
 *
 * `toLocaleString("ru-RU")` inserts U+00A0 / U+202F here. Terminals handle those
 * fine, but some renderers reach for a fallback font and draw a box instead —
 * agg (the GIF recorder) does — so keep the digits and spaces boring.
 */
export function formatNumber(value: number): string {
  return value.toString().replace(/\B(?=(\d{3})+(?!\d))/g, " ");
}

/** Threshold at which a character count switches from raw digits to the k suffix. */
const CHAR_COUNT_THRESHOLD = 1000;

/**
 * Compact character count: `1234` → `"1.2k"`.
 *
 * Shared by the streaming blocks that show their size live — the thought bar
 * (`💭 Thought · N chars`) and the answer label (`💬 Answer · N chars`) — so both
 * counters read the same way.
 */
export function formatCharCount(chars: number): string {
  if (chars < CHAR_COUNT_THRESHOLD) return chars.toString();
  const thousands = chars / CHAR_COUNT_THRESHOLD;
  return thousands < 10 ? `${thousands.toFixed(1)}k` : `${Math.round(thousands)}k`;
}

/**
 * Compact duration for chat labels: `350ms`, `2.3s`, `12s`, `1m 05s`, `1h 02m`.
 *
 * Used by the answer label (`💬 Answer · N chars · 2.3s`) for the time elapsed
 * since the prompt was sent. A missing/invalid duration returns `""` so callers
 * can concatenate it unconditionally.
 */
export function formatDuration(ms: number | null | undefined): string {
  if (ms === null || ms === undefined || !Number.isFinite(ms) || ms < 0) return "";
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const seconds = ms / 1000;
  if (seconds < 10) return `${seconds.toFixed(1)}s`;
  if (seconds < 60) return `${Math.round(seconds)}s`;
  const totalSeconds = Math.round(seconds);
  const minutes = Math.floor(totalSeconds / 60);
  if (minutes < 60) return `${minutes}m ${String(totalSeconds % 60).padStart(2, "0")}s`;
  const hours = Math.floor(minutes / 60);
  return `${hours}h ${String(minutes % 60).padStart(2, "0")}m`;
}

export function generateSessionName(prefix: string): string {
  const now = new Date();
  const pad = (n: number) => n.toString().padStart(2, "0");
  return `${prefix}-${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}-${pad(now.getHours())}-${pad(now.getMinutes())}`;
}