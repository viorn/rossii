/**
 * The composer input: pi-tui's `Editor` with a placeholder hint inside the
 * field while the user has not typed anything.
 *
 * The turn's keyboard hints (`Enter — add to this turn · Esc — cancel`) used
 * to tail the spinner line above the composer, which made a long, busy status
 * line and pushed the phase text off to the left. They belong to the input the
 * keys apply to, so they are drawn as a dim placeholder on the input line —
 * where the user's text would appear — and vanish as soon as there is text:
 *
 *   ─────────────────────────────────────────────────────────────
 *    ▌Enter — add to this turn · Esc — cancel
 *   ─────────────────────────────────────────────────────────────
 *
 * The placeholder is truncated to the content width when the viewport is too
 * narrow, and the input line keeps the editor's padding so it lines up with a
 * typed draft.
 */

import pc from "picocolors";
import {
  CURSOR_MARKER,
  Editor,
  renderFakeCursor,
  visibleWidth,
  type EditorOptions,
  type EditorTheme,
  type TUI,
} from "@earendil-works/pi-tui";

/** Cut `text` to at most `maxWidth` visible columns (ellipsis when cut). */
function truncateToWidth(text: string, maxWidth: number): string {
  if (maxWidth <= 0) return "";
  if (visibleWidth(text) <= maxWidth) return text;
  let out = "";
  let used = 0;
  for (const ch of text) {
    const w = visibleWidth(ch);
    if (used + w > maxWidth - 1) break;
    out += ch;
    used += w;
  }
  return `${out}…`;
}

export class HintEditor extends Editor {
  private hint = "";
  private readonly horizontalPadding: number;

  constructor(tui: TUI, theme: EditorTheme, options?: EditorOptions) {
    super(tui, theme, options);
    this.horizontalPadding = options?.paddingX ?? 0;
  }

  /** Set (or clear with `""`) the placeholder shown while the field is empty. */
  setHint(text: string): void {
    if (this.hint === text) return;
    this.hint = text;
    this.invalidate();
    this.tui.requestRender();
  }

  override render(width: number): string[] {
    const lines = super.render(width);
    if (!this.hint || this.getText() !== "" || lines.length < 2) return lines;

    // Same geometry as `Editor.render`: the top border is line 0, the (single,
    // empty) input line is line 1.
    const maxPadding = Math.max(0, Math.floor((width - 1) / 2));
    const paddingX = Math.min(this.horizontalPadding, maxPadding);
    const contentWidth = Math.max(1, width - paddingX * 2);
    const sidePadding = " ".repeat(paddingX);

    // The empty field's cursor sits at column 0, so the placeholder follows it.
    const marker = this.focused ? CURSOR_MARKER : "";
    const cursor = renderFakeCursor(" ");
    const placeholder = truncateToWidth(this.hint, contentWidth - 1);
    const padding = " ".repeat(Math.max(0, contentWidth - 1 - visibleWidth(placeholder)));
    lines[1] = `${sidePadding}${marker}${cursor}${pc.dim(placeholder)}${padding}${sidePadding}`;
    return lines;
  }
}
