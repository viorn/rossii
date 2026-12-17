/**
 * loader.ts — the turn spinner line above the composer.
 *
 * The loader shows the phase of the running turn (`thinking…`, `answering…`,
 * `running shell…`, `waiting for permission…`) followed by the keyboard hints,
 * and `cancelling…` once the turn is being cancelled.
 *
 * Functions: setLoader, setLoaderPhase, setLoaderCancelling, loaderMessage.
 */

import type { ChatContext } from "./chat-context";

/** Keyboard hints appended to the turn spinner. */
function steerHint(ctx: ChatContext): string {
  if (!ctx.steeringEnabled) return "";
  if (!ctx.steerSupported) return "Esc — cancel";
  return "Enter — add to this turn · Esc — cancel";
}

/** Phase + hints, joined the same way the transcript parts are (` · `). */
export function loaderMessage(ctx: ChatContext, phase: string): string {
  return [phase, steerHint(ctx)].filter(Boolean).join(" · ");
}

/** The phase text that owns the line while a cancel is in flight. */
export const CANCELLING = "cancelling…";

/** Show a raw message (or hide the loader with `null`). */
export function setLoader(ctx: ChatContext, message: string | null): void {
  if (message === null) {
    ctx.loaderPhase = "";
    ctx.loader.stop();
    ctx.loader.setText("");
    ctx.tui.requestRender();
    return;
  }
  ctx.loader.setMessage(message);
  ctx.loader.start();
  ctx.tui.requestRender();
}

/**
 * Show the phase of the running turn. Ignored when no turn runs, when the turn
 * is being cancelled (`cancelling…` owns the line then) and when the phase did
 * not change (no spinner restart per chunk).
 */
export function setLoaderPhase(ctx: ChatContext, phase: string): void {
  if (!ctx.busy || ctx.cancelRequested) return;
  if (ctx.loaderPhase === CANCELLING || ctx.loaderPhase === phase) return;
  ctx.loaderPhase = phase;
  setLoader(ctx, loaderMessage(ctx, phase));
}

/** Esc/watchdog: the turn is being cancelled, say so regardless of phase. */
export function setLoaderCancelling(ctx: ChatContext): void {
  ctx.loaderPhase = CANCELLING;
  setLoader(ctx, CANCELLING);
}
