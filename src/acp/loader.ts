/**
 * loader.ts — the turn spinner line above the composer.
 *
 * The loader shows the phase of the running turn (`thinking…`, `answering…`,
 * `running shell…`, `waiting for permission…`), and `cancelling…` once the
 * turn is being cancelled. The keyboard hints (`Enter — add to this turn ·
 * Esc — cancel`) belong to the composer, so they go to the editor's
 * placeholder (`HintEditor.setHint`), not to this line.
 *
 * Functions: setLoader, setLoaderPhase, setLoaderCancelling, loaderMessage,
 * turnHint.
 */

import type { ChatContext } from "./chat-context";

/** Keyboard hints for the running turn, shown as the composer's placeholder. */
export function turnHint(ctx: ChatContext): string {
  if (!ctx.steeringEnabled) return "";
  if (!ctx.steerSupported) return "Esc — cancel";
  return "Enter — add to this turn · Esc — cancel";
}

/** The phase text, joined the same way the transcript parts are (` · `). */
export function loaderMessage(_ctx: ChatContext, phase: string): string {
  return phase;
}

/** The phase text that owns the line while a cancel is in flight. */
export const CANCELLING = "cancelling…";

/** Push the hint into the composer placeholder (no-op when the editor has none). */
function setEditorHint(ctx: ChatContext, hint: string): void {
  const editor = ctx.editor as unknown as { setHint?: (text: string) => void } | undefined;
  editor?.setHint?.(hint);
}

/** Show a raw message (or hide the loader with `null`). */
export function setLoader(ctx: ChatContext, message: string | null): void {
  if (message === null) {
    ctx.loaderPhase = "";
    ctx.loader.stop();
    ctx.loader.setText("");
    setEditorHint(ctx, "");
    ctx.tui.requestRender();
    return;
  }
  ctx.loader.setMessage(message);
  ctx.loader.start();
  setEditorHint(ctx, message === CANCELLING ? "" : turnHint(ctx));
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
