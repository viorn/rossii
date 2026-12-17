/**
 * A foldable group of consecutive tool calls in the ACP transcript.
 *
 * A long turn used to be a flat wall of one bar per tool call. Consecutive
 * calls (until the next thought burst, answer, user message or turn end) are
 * now collected into one top-level node:
 *
 *   ▸ Tools · 3 · ✅ 2 · ❌ 1 · click to expand
 *     ├─ ✅ shell · 120 chars · click to expand
 *     ├─ ✅ shell · 84 chars · click to expand
 *     └─ ❌ shell · 40 chars · click to expand
 *
 * Collapsing the node hides every child bar; the bar keeps the count and the
 * status aggregate, so a collapsed group still says what happened inside.
 *
 * The automatic expanded/collapsed state follows `ROSSII_ACP_BLOCKS`
 * (./block-mode.ts) like the thought and tool blocks: `closed` (default) keeps
 * the group folded, `live` opens it while tools run and collapses on
 * `setFinished()`, `open` keeps it open, `done` folds it until it finishes. A
 * manual toggle — a left click or `/tool group` — outranks the mode;
 * `/tool expand` on a hidden leaf also opens its group first.
 */

import {
  truncateToWidth,
  visibleWidth,
  type Component,
  type TuiMouseEvent,
  type TuiMouseEventResult,
} from "@earendil-works/pi-tui";

import { hintAccent } from "../utils";
import { DEFAULT_BLOCK_MODE, endsExpanded, startsExpanded, type BlockMode } from "./block-mode";
import type { ToolCallBlock } from "./tool-call-block";

// ─── Constants ───────────────────────────────────────────────────────────────


/** Root-level indent: matches the one-column indent of every transcript block. */
const ROOT_INDENT = 1;

/** Width of the tree prefix on every child line: `  ├─ ` / `  │  ` / `     `. */
export const PREFIX_WIDTH = 5;

const BRANCH = "  ├─ ";
const LAST_BRANCH = "  └─ ";
const PIPE = "  │  ";
const BLANK = "     ";

const ARROW_OPEN = "▾";
const ARROW_CLOSED = "▸";

const HINT_EXPAND_MOUSE = "click to expand";
const HINT_COLLAPSE_MOUSE = "click to collapse";
const HINT_EXPAND_KEYS = "/tool group expand";
const HINT_COLLAPSE_KEYS = "/tool group collapse";

/** Aggregated statuses, in the order they are printed on the bar. */
const SUMMARY_ORDER: ReadonlyArray<[string, string]> = [
  ["completed", "✅"],
  ["failed", "❌"],
  ["in_progress", "🔄"],
  ["pending", "⏳"],
];

// ─── Helpers ─────────────────────────────────────────────────────────────────

/** `✅ 2 · ❌ 1` — only statuses that actually occur in the group. */
export function summarizeStatuses(children: ReadonlyArray<{ status: string }>): string {
  const counts = new Map<string, number>();
  for (const child of children) {
    if (!child.status) continue;
    counts.set(child.status, (counts.get(child.status) ?? 0) + 1);
  }
  return SUMMARY_ORDER.filter(([status]) => (counts.get(status) ?? 0) > 0)
    .map(([status, icon]) => `${icon} ${counts.get(status)}`)
    .join(" · ");
}

// ─── Component ───────────────────────────────────────────────────────────────

export interface ToolsGroupOptions {
  /** Called when the group is expanded / collapsed. */
  onToggle?: (expanded: boolean) => void;
  /**
   * Whether the renderer captures the mouse. `TuiMainScreen` does not, so the
   * bar points at `/tool group` there instead of promising a click.
   */
  clickable?: boolean;
  /** `ROSSII_ACP_BLOCKS` mode (./block-mode.ts); defaults to `closed`. */
  mode?: BlockMode;
  /**
   * Left indent of the group's bar. Defaults to the transcript's one column; a
   * group nested in a `WorkingGroup` passes 0 because the outer group supplies
   * the tree prefix.
   */
  indent?: number;
}

interface ChildLayout {
  block: ToolCallBlock;
  /** First line of the child in the group's rendered output (bar is line 0). */
  start: number;
  height: number;
}

export class ToolsGroup implements Component {
  private children: ToolCallBlock[] = [];
  /** Whether the segment this group belongs to has ended. */
  private finished = false;
  /** Whether the group is currently expanded (see the `mode` option). */
  private expanded: boolean;
  /** A manual toggle outranks the automatic collapse on finish. */
  private userToggled = false;
  private readonly onToggle?: (expanded: boolean) => void;
  private readonly clickable: boolean;
  private readonly mode: BlockMode;
  private readonly indent: number;
  /** Geometry of the last render, used to route mouse clicks to children. */
  private layout: { width: number; children: ChildLayout[] } | null = null;

  constructor(options?: ToolsGroupOptions) {
    this.onToggle = options?.onToggle;
    this.clickable = options?.clickable ?? true;
    this.mode = options?.mode ?? DEFAULT_BLOCK_MODE;
    this.indent = options?.indent ?? ROOT_INDENT;
    this.expanded = startsExpanded(this.mode);
  }

  /** Append a tool call to the group (the order the calls arrived in). */
  addChild(block: ToolCallBlock): void {
    this.children.push(block);
  }

  /** Whether this group owns the given tool block. */
  hasChild(block: ToolCallBlock): boolean {
    return this.children.includes(block);
  }

  /** Tool calls in the group, in display order. */
  get tools(): readonly ToolCallBlock[] {
    return this.children;
  }

  /** Number of tool calls collected in the group. */
  get childCount(): number {
    return this.children.length;
  }

  /** Whether the group has been closed by a segment boundary / turn end. */
  get isFinished(): boolean {
    return this.finished;
  }

  /**
   * Close the group (the segment ended). Takes the mode's resting state unless
   * the user toggled the group by hand — same rule as `ThoughtBlock`.
   */
  setFinished(): void {
    this.finished = true;
    if (!this.userToggled) this.expanded = endsExpanded(this.mode);
  }

  /** Toggle expanded / collapsed (a user action). */
  toggle(): void {
    this.setExpanded(!this.expanded);
  }

  /** Expand or collapse explicitly — `/tool group expand|collapse`. */
  setExpanded(expanded: boolean): void {
    this.userToggled = true;
    if (this.expanded === expanded) return;
    this.expanded = expanded;
    this.onToggle?.(expanded);
  }

  /** Whether the group is currently expanded. */
  get isExpanded(): boolean {
    return this.expanded;
  }

  /** Forward invalidation to the children (theme changes, resize). */
  invalidate(): void {
    for (const child of this.children) child.invalidate?.();
  }

  render(width: number): string[] {
    const margin = width > this.indent ? " ".repeat(this.indent) : "";
    const inner = Math.max(1, width - margin.length);
    const lines = [margin + this.fitBar(this.renderBar(inner), inner)];
    if (!this.expanded) {
      this.layout = { width, children: [] };
      return lines;
    }

    const layout: ChildLayout[] = [];
    let y = 1;
    this.children.forEach((child, index) => {
      const childLines = this.renderChild(child, width, index === this.children.length - 1);
      layout.push({ block: child, start: y, height: childLines.length });
      y += childLines.length;
      lines.push(...childLines);
    });
    this.layout = { width, children: layout };
    return lines;
  }

  /** `▸ Tools · 3 · ✅ 2 · ❌ 1 · click to expand`. */
  private renderBar(width: number): string {
    const arrow = this.expanded ? ARROW_OPEN : ARROW_CLOSED;
    const parts = [`${arrow} Tools · ${this.children.length}`];
    const summary = summarizeStatuses(this.children);
    if (summary) parts.push(summary);
    const hint = hintAccent(this.hint(!this.expanded));
    return this.fitBar(`${parts.join(" · ")} · ${hint}`, width);
  }

  /**
   * One child's lines with the tree connector: `  ├─ ` on the first line,
   * `  │  ` / `     ` on the continuation so the columns line up. The child
   * renders at `width - PREFIX_WIDTH`; on an absurdly narrow viewport the
   * prefix is shortened rather than letting a line overflow.
   */
  private renderChild(child: ToolCallBlock, width: number, isLast: boolean): string[] {
    const first = isLast ? LAST_BRANCH : BRANCH;
    const continuation = isLast ? BLANK : PIPE;
    const prefixWidth = Math.min(PREFIX_WIDTH, Math.max(0, width - 1));
    const childWidth = Math.max(1, width - prefixWidth);
    const childLines = child.render(childWidth);
    return childLines.map((line, index) => {
      const prefix = this.clipPrefix(index === 0 ? first : continuation, prefixWidth);
      // Words/details are only wrapped down to `childWidth` by the block's own
      // arithmetic; guarding here keeps a pathological narrow width inside the
      // viewport too (the detail's 2-column indent alone can exceed it).
      const fitted = visibleWidth(line) > childWidth ? truncateToWidth(line, childWidth, "…", true) : line;
      return prefix + fitted;
    });
  }

  /** A prefix clipped to `prefixWidth` cells (0 → empty string). */
  private clipPrefix(raw: string, prefixWidth: number): string {
    if (prefixWidth <= 0) return "";
    if (prefixWidth >= PREFIX_WIDTH) return raw;
    return truncateToWidth(raw, prefixWidth, "", true);
  }

  /** Keep the bar inside the viewport without cutting ANSI codes in half. */
  private fitBar(bar: string, width: number): string {
    return visibleWidth(bar) > width ? truncateToWidth(bar, width, "…", true) : bar;
  }

  /** What the user can do with this group, given where it is rendered. */
  private hint(collapsed: boolean): string {
    if (!this.clickable) return collapsed ? HINT_EXPAND_KEYS : HINT_COLLAPSE_KEYS;
    return collapsed ? HINT_EXPAND_MOUSE : HINT_COLLAPSE_MOUSE;
  }

  /**
   * A left click on the bar toggles the group; a click on a child line is
   * forwarded to that child (so its own bar still opens the tool output).
   * Press/drag stay with the renderer so text selection keeps working.
   */
  handleMouse(event: TuiMouseEvent): TuiMouseEventResult | undefined {
    if (event.type !== "click" || event.button !== "left") return undefined;
    if (event.y === 0) {
      this.toggle();
      return { handled: true };
    }
    if (!this.expanded) return undefined;

    if (!this.layout || this.layout.width !== event.width) this.render(event.width);
    const child = this.layout?.children.find(
      (entry) => event.y >= entry.start && event.y < entry.start + entry.height,
    );
    if (!child) return undefined;
    const result = child.block.handleMouse?.({
      ...event,
      x: Math.max(0, event.x - PREFIX_WIDTH),
      y: event.y - child.start,
    });
    return result?.handled ? { handled: true } : undefined;
  }
}
