/**
 * A user message in the transcript — the question that opens a turn.
 *
 * Drawn as a left-gutter quote so it stands out from the rest of the
 * transcript without a coloured background (which would fight the terminal
 * theme and break on a narrow viewport):
 *
 *    ▌ сделай что-то
 *    ▌ вторая строка вопроса
 *
 * The gutter is the same on every wrapped line; the text is bold.
 *
 * The block is a `Component` rather than a `Text` because the gutter needs the
 * transcript width (the alternate screen and the inline renderer differ, and
 * the width changes on a terminal resize); `wrapTextWithAnsi` keeps embedded
 * styling and wraps by visible columns.
 */

import pc from "picocolors";
import {
  truncateToWidth,
  visibleWidth,
  wrapTextWithAnsi,
  type Component,
} from "@earendil-works/pi-tui";

// ─── Constants ───────────────────────────────────────────────────────────────

/** Left indent of every line — the column the transcript's blocks use. */
const INDENT = 1;

/** The quote bar: "left one quarter block". One column wide. */
const GUTTER = "▌";

/** ` ` + `▌` + ` ` — the indent, the bar and the space after it. */
const PREFIX_WIDTH = INDENT + 2;

// ─── Component ───────────────────────────────────────────────────────────────

export class UserMessage implements Component {
  private text: string;

  constructor(text: string) {
    this.text = text;
  }

  /** Replace the text (streaming replay and the steer state updates). */
  setText(text: string): void {
    this.text = text;
  }

  /** Nothing to invalidate: the component holds no child renderer. */
  invalidate(): void {}

  render(width: number): string[] {
    if (width <= 0) return [];
    if (this.text === "") return [];

    const prefixWidth = Math.min(PREFIX_WIDTH, Math.max(0, width - 1));
    const inner = Math.max(1, width - prefixWidth);
    const prefix = this.renderPrefix(prefixWidth);
    const lines = wrapTextWithAnsi(this.text, inner);

    return lines.map((line) => {
      const styled = pc.bold(line);
      const fitted =
        visibleWidth(styled) > inner ? truncateToWidth(styled, inner, "…", true) : styled;
      const rendered = prefix + fitted;
      return visibleWidth(rendered) > width
        ? truncateToWidth(rendered, width, "…", true)
        : rendered;
    });
  }

  /**
   * ` ▌ ` normally; on a viewport too narrow for the whole prefix the bar (and
   * then the margin) is clipped instead of letting the line overflow.
   */
  private renderPrefix(prefixWidth: number): string {
    if (prefixWidth <= 0) return "";
    if (prefixWidth < PREFIX_WIDTH) {
      return truncateToWidth(" ".repeat(INDENT) + GUTTER + " ", prefixWidth, "", true);
    }
    return " ".repeat(INDENT) + pc.cyan(GUTTER) + " ";
  }
}
