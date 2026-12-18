/**
 * Optional raw-key logging for diagnosing keyboard problems (which bytes a
 * terminal actually sends for Esc, why a key never reaches a widget).
 *
 * Off unless `ROSSII_KEY_DEBUG=1` (or `true`): every call becomes a single
 * `process.env` check, nothing is written. The log goes to
 * `ROSSII_KEY_LOG` or `${TMPDIR:-/tmp}/rossii-keys.log`.
 */

import { appendFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";

export function keyDebugEnabled(): boolean {
  const value = process.env.ROSSII_KEY_DEBUG;
  return value === "1" || value === "true" || value === "on";
}

export function keyDebugLogPath(): string {
  return process.env.ROSSII_KEY_LOG ?? join(tmpdir(), "rossii-keys.log");
}

/** Append one line describing a raw input chunk. Never throws. */
export function logKey(channel: string, data: string, extra?: Record<string, unknown>): void {
  if (!keyDebugEnabled()) return;
  const codes = [...data].map((c) => (c.codePointAt(0) ?? 0).toString(16).padStart(2, "0")).join(" ");
  const parts = [
    new Date().toISOString(),
    `[${channel}]`,
    `data=${JSON.stringify(data)}`,
    `hex=${codes || "(empty)"}`,
    extra ? `extra=${JSON.stringify(extra)}` : "",
  ];
  try {
    appendFileSync(keyDebugLogPath(), parts.filter(Boolean).join(" ") + "\n");
  } catch {
    // A diagnostic log must never break the chat.
  }
}
