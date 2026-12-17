/**
 * The foldable `Working` node of a turn — every thought burst and every
 * `Tools · N` group that happened before the answer.
 *
 * A turn's working part used to be a stack of top-level bars. It is now one
 * tree node:
 *
 *   ▌ do something
 *   ▾ Working · Thoughts: 34 chars · Tools: ✅ 2 · ❌ 1 · click to collapse
 *     ├─ ▾ 💭 Thought · 21 chars · click to collapse
 *     │    reasoning text…
 *     ├─ ▾ Tools · 3 · ✅ 2 · ❌ 1 · click to collapse
 *     │   ├─ ✅ shell · 2 chars · click to expand
 *     │   └─ ❌ shell · 7 chars · click to expand
 *     └─ ▾ 💭 Thought · 13 chars · click to collapse
 *          more reasoning
 *   💬 Answer · 7 chars
 *
 * Collapsing `Working` hides the whole working part of the segment; the bar
 * keeps the total thought size and the aggregated tool statuses, so a
 * collapsed turn still says what happened. The answer stays outside (it is not
 * foldable) and ends the segment — a tool call after an answer opens a new
 * `Working` node.
 *
 * The automatic state follows `ROSSII_ACP_BLOCKS` (./block-mode.ts) like the
 * other blocks: `closed` (default) keeps the node folded, `live` opens it while
 * the segment runs and folds on `setFinished()`, `open` stays open, `done`
 * folds until it finishes. A manual toggle — a left click or `/work` — outranks
 * the mode; `/think` and `/tool` also open the `Working` node that hides their
 * target.
 */

import {
  truncateToWidth,
  visibleWidth,
  type Component,
  type TuiMouseEvent,
  type TuiMouseEventResult,
} from "@earendil-works/pi-tui";

import { formatCharCount, hintAccent } from "../utils";
import { DEFAULT_BLOCK_MODE, endsExpanded, startsExpanded, type BlockMode } from "./block-mode";
import { ThoughtBlock } from "./thought";
import { ToolsGroup, summarizeStatuses, PREFIX_WIDTH } from "./tools-group";
import type { ToolCallBlock } from "./tool-call-block";

// ─── Constants ───────────────────────────────────────────────────────────────

const ROOT_INDENT = 1;
const BRANCH = "  ├─ ";
const LAST_BRANCH = "  └─ ";
const PIPE = "  │  ";
const BLANK = "     ";

const ARROW_OPEN = "▾";
const ARROW_CLOSED = "▸";

const HINT_EXPAND_MOUSE = "click to expand";
const HINT_COLLAPSE_MOUSE = "click to collapse";
const HINT_EXPAND_KEYS = "/work expand";
const HINT_COLLAPSE_KEYS = "/work collapse";

// ─── Component ───────────────────────────────────────────────────────────────

export type WorkingChild = ThoughtBlock | ToolsGroup;

export interface WorkingGroupOptions {
  /** Called when the group is expanded / collapsed. */
  onToggle?: (expanded: boolean) => void;
  /**
   * Whether the renderer captures the mouse. `TuiMainScreen` does not, so the
   * bar points at `/work` there instead of promising a click.
   */
  clickable?: boolean;
  /** `ROSSII_ACP_BLOCKS` mode (./block-mode.ts); defaults to `closed`. */
  mode?: BlockMode;
  /** Left indent of the bar; defaults to the transcript's one column. */
  indent?: number;
}

interface ChildLayout {
  block: WorkingChild;
  /** First line of the child in the group's rendered output (bar is line 0). */
  start: number;
  height: number;
}

export class WorkingGroup implements Component {
  private children: WorkingChild[] = [];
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

  constructor(options?: WorkingGroupOptions) {
    this.onToggle = options?.onToggle;
    this.clickable = options?.clickable ?? true;
    this.mode = options?.mode ?? DEFAULT_BLOCK_MODE;
    this.indent = options?.indent ?? ROOT_INDENT;
    this.expanded = startsExpanded(this.mode);
  }

  /** Append a thought block or a `Tools · N` group, in arrival order. */
  addChild(child: WorkingChild): void {
    this.children.push(child);
  }

  /** Whether this group directly contains `child`. */
  hasChild(child: Component): boolean {
    return this.children.includes(child as WorkingChild);
  }

  /** Whether this group (directly or through its Tools group) owns a tool block. */
  hasTool(block: ToolCallBlock): boolean {
    return this.children.some(
      (child) => child instanceof ToolsGroup && child.hasChild(block),
    );
  }

  /** Children in display order (thoughts and Tools groups alike). */
  get entries(): readonly WorkingChild[] {
    return this.children;
  }

  /** Number of direct children. */
  get childCount(): number {
    return this.children.length;
  }

  /** Whether the group has been closed by a segment boundary / turn end. */
  get isFinished(): boolean {
    return this.finished;
  }

  setFinished(): void {
    this.finished = true;
    if (!this.userToggled) this.expanded = endsExpanded(this.mode);
  }

  /** Toggle expanded / collapsed (a user action). */
  toggle(): void {
    this.setExpanded(!this.expanded);
  }

  /** Expand or collapse explicitly — `/work expand|collapse`. */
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

  /**
   * The bar: arrow, title, total thought size, aggregated tool statuses, hint.
   * Parts appear only when the corresponding child exists — a thoughts-only
   * segment says `Thoughts: N chars`, a tools-only one says `Tools: ✅ 2`.
   */
  private renderBar(width: number): string {
    const arrow = this.expanded ? ARROW_OPEN : ARROW_CLOSED;
    const parts = [`${arrow} Working`];

    const thoughts = this.children.filter((child): child is ThoughtBlock => child instanceof ThoughtBlock);
    if (thoughts.length > 0) {
      const chars = thoughts.reduce((sum, thought) => sum + thought.charCount, 0);
      parts.push(`Thoughts: ${formatCharCount(chars)} chars`);
    }

    const tools = this.children
      .filter((child): child is ToolsGroup => child instanceof ToolsGroup)
      .flatMap((group) => [...group.tools]);
    if (tools.length > 0) {
      const summary = summarizeStatuses(tools);
      parts.push(`Tools: ${summary || tools.length}`);
    }

    const hint = hintAccent(this.hint(!this.expanded));
    return this.fitBar(`${parts.join(" · ")} · ${hint}`, width);
  }

  /**
   * One child's lines with the tree connector: `  ├─ ` on the first line,
   * `  │  ` / `     ` on the continuation. The child renders at
   * `width - PREFIX_WIDTH`; the prefix shrinks on a very narrow viewport
   * instead of letting a line overflow.
   */
  private renderChild(child: WorkingChild, width: number, isLast: boolean): string[] {
    const first = isLast ? LAST_BRANCH : BRANCH;
    const continuation = isLast ? BLANK : PIPE;
    const prefixWidth = Math.min(PREFIX_WIDTH, Math.max(0, width - 1));
    const childWidth = Math.max(1, width - prefixWidth);
    const childLines = child.render(childWidth);
    return childLines.map((line, index) => {
      const prefix = this.clipPrefix(index === 0 ? first : continuation, prefixWidth);
      const fitted = visibleWidth(line) > childWidth ? truncateToWidth(line, childWidth, "…", true) : line;
      return prefix + fitted;
    });
  }

  private clipPrefix(raw: string, prefixWidth: number): string {
    if (prefixWidth <= 0) return "";
    if (prefixWidth >= PREFIX_WIDTH) return raw;
    return truncateToWidth(raw, prefixWidth, "", true);
  }

  private fitBar(bar: string, width: number): string {
    return visibleWidth(bar) > width ? truncateToWidth(bar, width, "…", true) : bar;
  }

  private hint(collapsed: boolean): string {
    if (!this.clickable) return collapsed ? HINT_EXPAND_KEYS : HINT_COLLAPSE_KEYS;
    return collapsed ? HINT_EXPAND_MOUSE : HINT_COLLAPSE_MOUSE;
  }

  /**
   * A left click on the bar toggles the whole segment; a click on a child line
   * is forwarded to that child (`ThoughtBlock` or `ToolsGroup`), which handles
   * its own children in turn. Press/drag stay with the renderer for selection.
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
    const childWidth = Math.max(1, event.width - PREFIX_WIDTH);
    const result = child.block.handleMouse?.({
      ...event,
      x: Math.max(0, event.x - PREFIX_WIDTH),
      y: event.y - child.start,
      width: childWidth,
      height: child.height,
    });
    return result?.handled ? { handled: true } : undefined;
  }
}
