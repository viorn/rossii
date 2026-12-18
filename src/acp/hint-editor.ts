/**
 * The composer input: pi-tui's `Editor` with a hint embedded in its top
 * border line.
 *
 * The turn's keyboard hints (`Enter — add to this turn · Esc — cancel`) used
 * to tail the spinner line above the composer, which made a long, busy status
 * line and pushed the phase text off to the left. They belong to the input the
 * keys apply to, so they sit in the border that holds the editor instead:
 *
 *   ┈┈┈ Enter — add to this turn · Esc — cancel ┈┈┈┈┈┈┈┈┈┈┈┈
 *   ▌ draft…
 *   ─────────────────────────────────────────────────────────────
 *
 * The hint is centred and falls back to the plain border when the viewport is
 * too narrow or the editor is scrolled (the scroll indicator owns the line then).
 */

import pc from "picocolors";
import { Editor, type EditorOptions, type EditorTheme, type TUI } from "@earendil-works/pi-tui";

export class HintEditor extends Editor {
  private hint = "";

  constructor(tui: TUI, theme: EditorTheme, options?: EditorOptions) {
    super(tui, theme, options);
  }

  /** Set (or clear with `""`) the text shown in the top border while idle. */
  setHint(text: string): void {
    if (this.hint === text) return;
    this.hint = text;
    this.invalidate();
    this.tui.requestRender();
  }

  protected renderTopBorder(width: number, hiddenLineCount: number): string {
    if (!this.hint || hiddenLineCount > 0) return super.renderTopBorder(width, hiddenLineCount);
    const label = ` ${this.hint} `;
    // At least one dash on each side, or the hint is a heading rather than a border.
    if (label.length + 2 > width) return super.renderTopBorder(width, hiddenLineCount);
    const free = width - label.length;
    const left = Math.floor(free / 2);
    const right = free - left;
    return `${this.borderColor("─".repeat(left))}${pc.dim(label)}${this.borderColor("─".repeat(right))}`;
  }
}
