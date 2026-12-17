#!/usr/bin/env bun
/**
 * Unit tests for the per-segment `Working` node (src/acp/working-group.ts) and
 * its wiring in src/acp/chat-stream.ts.
 *
 * Pins: one `Working` node wraps the whole working part of a segment (thoughts
 * and `Tools · N` groups as children), its bar carries the summed thought
 * chars and the aggregated tool statuses, the answer (or a user message / turn
 * end) closes the segment and the next tool call opens a fresh `Working`,
 * collapsing hides all children, a click on the bar toggles the node while a
 * click on a child reaches the nested block, and `/work`, `/think`, `/tool
 * group` understand the new nesting.
 *
 * Usage: bun scripts/acp-working-group-test.ts   (or `bun run test`)
 */

import assert from "node:assert/strict";
import { Container, Text, visibleWidth } from "@earendil-works/pi-tui";

import { ToolsGroup } from "../src/acp/tools-group.ts";
import { ThoughtBlock } from "../src/acp/thought.ts";
import { WorkingGroup } from "../src/acp/working-group.ts";
import { ToolCallBlock } from "../src/acp/tool-call-block.ts";
import {
  closeThought,
  closeWorkingSegment,
  handleSessionUpdate,
  resetTranscript,
  toggleAllThoughts,
  toggleAllTools,
  toggleAllWork,
} from "../src/acp/chat-stream.ts";
import type { ChatContext } from "../src/acp/chat-context.ts";
import type { SessionNotification } from "../src/acp/types.ts";

type Check = [name: string, run: () => void];
const checks: Check[] = [];
const ok = (name: string, fn: () => void) => checks.push([name, fn]);

const plain = (line: string): string => line.replace(/\x1b\[[0-9;]*m/g, "");

function thoughtBlock(text: string, mode: "closed" | "open" = "closed"): ThoughtBlock {
  const block = new ThoughtBlock({ mode, indent: 0 });
  block.append(text);
  return block;
}

function toolBlock(title: string, status: string, indent = 0): ToolCallBlock {
  const block = new ToolCallBlock({ mode: "closed", indent });
  block.setTitle(title);
  block.setStatus(status);
  return block;
}

const mouse = (type: string, button: string, y: number, x = 0, width = 80) =>
  ({
    type,
    button,
    x,
    y,
    screenX: x,
    screenY: y,
    width,
    height: 20,
    shift: false,
    alt: false,
    ctrl: false,
  }) as never;

// ─── The component ──────────────────────────────────────────────────────────

ok("collapsed by default; the bar sums thought chars and aggregates tool statuses", () => {
  const work = new WorkingGroup();
  work.addChild(thoughtBlock("a".repeat(21)));
  const tools = new ToolsGroup({ indent: 0 });
  tools.addChild(toolBlock("shell", "completed"));
  tools.addChild(toolBlock("shell", "failed"));
  work.addChild(tools);
  work.addChild(thoughtBlock("b".repeat(13)));

  const lines = work.render(80);
  assert.equal(lines.length, 1, "collapsed node shows only its bar");
  const bar = plain(lines[0]!);
  assert.ok(bar.includes("▸ Working"), bar);
  assert.ok(bar.includes("Thoughts: 34 chars"), bar);
  assert.ok(bar.includes("Tools: ✅ 1 · ❌ 1"), bar);
  assert.ok(bar.includes("click to expand"), bar);
});

ok("the bar shows only the parts that exist", () => {
  const thoughtsOnly = new WorkingGroup();
  thoughtsOnly.addChild(thoughtBlock("abc"));
  const tBar = plain(thoughtsOnly.render(80)[0]!);
  assert.ok(tBar.includes("Thoughts: 3 chars"), tBar);
  assert.ok(!tBar.includes("Tools:"), tBar);

  const toolsOnly = new WorkingGroup();
  const tools = new ToolsGroup({ indent: 0 });
  tools.addChild(toolBlock("shell", "completed"));
  toolsOnly.addChild(tools);
  const xBar = plain(toolsOnly.render(80)[0]!);
  assert.ok(xBar.includes("Tools: ✅ 1"), xBar);
  assert.ok(!xBar.includes("Thoughts:"), xBar);
});

ok("expanding lists thoughts and Tools groups under the working tree prefix", () => {
  const work = new WorkingGroup({ mode: "open" });
  work.addChild(thoughtBlock("one"));
  const tools = new ToolsGroup({ mode: "closed", indent: 0 });
  tools.addChild(toolBlock("shell", "completed"));
  work.addChild(tools);
  work.addChild(thoughtBlock("two"));

  const lines = work.render(100).map(plain);
  assert.ok(lines[0]!.includes("▾ Working"), lines[0]);
  assert.ok(lines[1]!.startsWith("  ├─ "), `first child: ${lines[1]}`);
  assert.ok(lines[1]!.includes("💭"), lines[1]);
  assert.ok(lines[2]!.startsWith("  ├─ "), `nested Tools bar: ${lines[2]}`);
  assert.ok(lines[2]!.includes("Tools · 1"), lines[2]);
  assert.ok(!lines[2]!.includes("🛠"), "the Tools bar carries no icon");
  assert.ok(lines[3]!.startsWith("  └─ "), `last child: ${lines[3]}`);
  assert.ok(lines[3]!.includes("💭"), lines[3]);
});

ok("an expanded nested Tools group indents its leaves under the Working pipe", () => {
  const work = new WorkingGroup({ mode: "open" });
  const tools = new ToolsGroup({ mode: "open", indent: 0 });
  tools.addChild(toolBlock("shell", "completed"));
  work.addChild(tools);

  const lines = work.render(100).map(plain);
  assert.equal(lines.length, 3, "bar + Tools bar + one leaf");
  assert.ok(lines[1]!.startsWith("  └─ "), lines[1]);
  assert.ok(lines[2]!.startsWith("     "), `continuation of the last child is blank: ${lines[2]}`);
  assert.ok(lines[2]!.includes("shell"), lines[2]);
});

ok("collapsing the Working node hides everything inside", () => {
  const work = new WorkingGroup({ mode: "open" });
  work.addChild(thoughtBlock("one"));
  const tools = new ToolsGroup({ mode: "open", indent: 0 });
  tools.addChild(toolBlock("shell", "completed"));
  work.addChild(tools);
  assert.ok(work.render(80).length > 1);
  work.setExpanded(false);
  const lines = work.render(80);
  assert.equal(lines.length, 1);
  assert.ok(plain(lines[0]!).includes("▸"));
});

ok("the bar says `/work …` when the mouse is unavailable", () => {
  const work = new WorkingGroup({ clickable: false });
  work.addChild(thoughtBlock("x"));
  assert.ok(plain(work.render(80)[0]!).includes("/work expand"));
  work.setExpanded(true);
  assert.ok(plain(work.render(80)[0]!).includes("/work collapse"));
});

ok("the modes follow `ROSSII_ACP_BLOCKS` and a manual toggle outranks them", () => {
  for (const mode of ["live", "open", "done", "closed"] as const) {
    const work = new WorkingGroup({ mode });
    work.addChild(thoughtBlock("x"));
    work.setFinished();
    assert.equal(work.isExpanded, mode === "open" || mode === "done", `${mode}: resting state`);

    const manual = new WorkingGroup({ mode });
    manual.addChild(thoughtBlock("x"));
    manual.setExpanded(mode !== "open" && mode !== "done");
    manual.setFinished();
    assert.equal(manual.isExpanded, mode !== "open" && mode !== "done", `${mode}: manual wins`);
  }
});

ok("every rendered line fits the viewport, even a very narrow one", () => {
  const work = new WorkingGroup({ mode: "open" });
  work.addChild(thoughtBlock("some reasoning ".repeat(8)));
  const tools = new ToolsGroup({ mode: "open", indent: 0 });
  const leaf = toolBlock("shell", "completed", 0);
  leaf.setContent("output ".repeat(10));
  leaf.setExpanded(true);
  tools.addChild(leaf);
  work.addChild(tools);
  for (const width of [1, 2, 5, 6, 12, 40, 80]) {
    for (const line of work.render(width)) {
      assert.ok(visibleWidth(line) <= width, `width ${width}: ${JSON.stringify(plain(line))}`);
    }
  }
});

// ─── Mouse ──────────────────────────────────────────────────────────────────

ok("a click on the bar toggles the Working node", () => {
  const work = new WorkingGroup();
  work.addChild(thoughtBlock("x"));
  assert.equal(work.isExpanded, false);
  assert.equal(work.handleMouse(mouse("click", "left", 0))?.handled, true);
  assert.equal(work.isExpanded, true);
  work.handleMouse(mouse("click", "left", 0));
  assert.equal(work.isExpanded, false);
});

ok("a click on a collapsed Working node's former lines does nothing", () => {
  const work = new WorkingGroup();
  work.addChild(thoughtBlock("x"));
  work.render(80);
  assert.equal(work.handleMouse(mouse("click", "left", 1)), undefined);
});

ok("a click on a child line reaches the thought block", () => {
  const work = new WorkingGroup({ mode: "open" });
  const thought = thoughtBlock("x", "closed");
  work.addChild(thought);
  work.render(80);
  // Line 0 = bar, line 1 = the collapsed thought's bar.
  assert.equal(work.handleMouse(mouse("click", "left", 1))?.handled, true);
  assert.equal(thought.isExpanded, true);
});

ok("a click on a nested tool line reaches the tool block through the Tools group", () => {
  const work = new WorkingGroup({ mode: "open" });
  const tools = new ToolsGroup({ mode: "open", indent: 0 });
  const first = toolBlock("shell", "completed", 0);
  const second = toolBlock("read", "completed", 0);
  tools.addChild(first);
  tools.addChild(second);
  work.addChild(tools);
  work.render(80);
  // Line 0 = Working bar, line 1 = Tools bar, line 2 = first leaf, line 3 = second leaf.
  assert.equal(work.handleMouse(mouse("click", "left", 3))?.handled, true);
  assert.equal(second.isExpanded, true, "the second leaf toggled");
  assert.equal(first.isExpanded, false, "the first leaf was not touched");
});

// ─── Grouping in the stream ─────────────────────────────────────────────────

interface Fake {
  ctx: ChatContext;
  transcript: Container;
}

function makeContext(): Fake {
  const transcript = new Container();
  const ctx = {
    transcript,
    statusLine: new Text(""),
    tui: { requestRender: () => {} },
    lastAgentActivity: 0,
    currentMd: null,
    currentMessageId: null,
    streamBuffer: "",
    pendingAnswer: "",
    answerLabelLine: null,
    answerChars: 0,
    streamStartedAt: null,
    streamChars: 0,
    tokensPerSec: null,
    speedShownAt: 0,
    currentThought: null,
    thoughtBlocks: [],
    userLine: null,
    userBuffer: "",
    userMessageId: null,
    toolCallBlocks: new Map(),
    toolBlocks: [],
    currentToolGroup: null,
    toolGroups: [],
    currentWorkGroup: null,
    workGroups: [],
    steerEntries: [],
    steerAckIds: new Set(),
    pendingPrompt: null,
    blockMode: "closed",
    altScreen: true,
    busy: false,
    turnsStarted: 0,
  } as unknown as ChatContext;
  return { ctx, transcript };
}

function send(ctx: ChatContext, update: Record<string, unknown>): void {
  handleSessionUpdate(ctx, { update } as unknown as SessionNotification);
}

function thought(ctx: ChatContext, text: string): void {
  send(ctx, { sessionUpdate: "agent_thought_chunk", content: { type: "text", text } });
}

function toolCall(ctx: ChatContext, id: string, title = "shell"): void {
  send(ctx, { sessionUpdate: "tool_call", toolCallId: id, title, status: "in_progress" });
}

function answer(ctx: ChatContext, text: string, messageId = "m1"): void {
  send(ctx, {
    sessionUpdate: "agent_message_chunk",
    messageId,
    content: { type: "text", text },
  });
}

function userMessage(ctx: ChatContext, text: string, messageId = "u1"): void {
  send(ctx, {
    sessionUpdate: "user_message_chunk",
    messageId,
    content: { type: "text", text },
  });
}

ok("thought → tools → thought lives in one Working node", () => {
  const { ctx, transcript } = makeContext();
  thought(ctx, "first");
  toolCall(ctx, "t1");
  toolCall(ctx, "t2");
  thought(ctx, "second");
  toolCall(ctx, "t3");

  assert.equal(transcript.children.length, 1, "one Working node in the transcript");
  assert.equal(ctx.workGroups.length, 1);
  const work = ctx.workGroups[0]!;
  assert.equal(work.childCount, 4, "two thoughts and two Tools groups");
  assert.equal(work.entries[0] instanceof ThoughtBlock, true);
  assert.equal(work.entries[1] instanceof ToolsGroup, true);
  assert.equal(work.entries[2] instanceof ThoughtBlock, true);
  assert.equal(work.entries[3] instanceof ToolsGroup, true);
  assert.equal(ctx.toolGroups[0]!.childCount, 2);
  assert.equal(ctx.toolGroups[1]!.childCount, 1);
  assert.equal(work.hasTool(ctx.toolBlocks[2]!), true);
});

ok("a visible answer closes the Working node; the next tool call opens a new one", () => {
  const { ctx, transcript } = makeContext();
  thought(ctx, "working");
  toolCall(ctx, "t1");
  answer(ctx, "Done.");
  const first = ctx.workGroups[0]!;
  assert.equal(first.isFinished, true);
  assert.equal(ctx.currentWorkGroup, null);
  assert.equal(transcript.children.length, 2, "Working node + answer block");

  toolCall(ctx, "t2");
  assert.equal(ctx.workGroups.length, 2);
  assert.equal(transcript.children[2], ctx.workGroups[1], "the new Working node comes after the answer");
});

ok("whitespace between a tool call and the answer keeps the Working node open", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  answer(ctx, "\n\n");
  assert.equal(ctx.currentWorkGroup, ctx.workGroups[0]);
  assert.equal(ctx.workGroups[0]!.isFinished, false);
});

ok("a user message closes the Working node", () => {
  const { ctx } = makeContext();
  thought(ctx, "working");
  userMessage(ctx, "next question");
  assert.equal(ctx.workGroups[0]!.isFinished, true);
  assert.equal(ctx.currentWorkGroup, null);
  thought(ctx, "again");
  assert.equal(ctx.workGroups.length, 2);
});

ok("a segment with only an answer creates no Working node", () => {
  const { ctx, transcript } = makeContext();
  answer(ctx, "hi");
  assert.equal(ctx.workGroups.length, 0);
  assert.equal(transcript.children.length, 1, "only the answer block");
});

ok("closeWorkingSegment finishes both layers and clears the current slots", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  const work = ctx.workGroups[0]!;
  const tools = ctx.toolGroups[0]!;
  closeWorkingSegment(ctx);
  assert.equal(work.isFinished, true);
  assert.equal(tools.isFinished, true);
  assert.equal(ctx.currentWorkGroup, null);
  assert.equal(ctx.currentToolGroup, null);
  closeWorkingSegment(ctx); // idempotent
  assert.equal(work.isFinished, true);
});

ok("resetTranscript drops the Working nodes with the transcript", () => {
  const { ctx, transcript } = makeContext();
  thought(ctx, "working");
  toolCall(ctx, "t1");
  resetTranscript(ctx);
  assert.equal(ctx.workGroups.length, 0);
  assert.equal(ctx.currentWorkGroup, null);
  assert.equal(transcript.children.length, 0);
  thought(ctx, "fresh");
  assert.equal(ctx.workGroups.length, 1, "the next segment starts a new Working node");
});

// ─── `/work`, `/think`, `/tool` with the new nesting ────────────────────────

ok("`/work expand` and `/work collapse` address the Working nodes", () => {
  const { ctx } = makeContext();
  thought(ctx, "a");
  answer(ctx, "x");
  thought(ctx, "b");
  const [first, second] = ctx.workGroups;
  assert.equal(ctx.workGroups.length, 2);
  assert.equal(first!.isExpanded, false);

  toggleAllWork(ctx, ["expand", "all"]);
  assert.equal(first!.isExpanded, true);
  assert.equal(second!.isExpanded, true);

  toggleAllWork(ctx, ["collapse", "all"]);
  assert.equal(first!.isExpanded, false);
  assert.equal(second!.isExpanded, false);

  toggleAllWork(ctx, []); // most recent only
  assert.equal(first!.isExpanded, false);
  assert.equal(second!.isExpanded, true);
});

ok("`/think expand` opens the collapsed Working ancestor of a thought", () => {
  const { ctx } = makeContext();
  thought(ctx, "a");
  closeThought(ctx);
  const work = ctx.workGroups[0]!;
  assert.equal(work.isExpanded, false);
  toggleAllThoughts(ctx, ["expand"]);
  assert.equal(work.isExpanded, true, "the Working ancestor opens");
  assert.equal(ctx.thoughtBlocks[0]!.isExpanded, true);
});

ok("`/tool group expand` opens the collapsed Working ancestor of a Tools group", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  const work = ctx.workGroups[0]!;
  assert.equal(work.isExpanded, false);
  toggleAllTools(ctx, ["group", "expand"]);
  assert.equal(work.isExpanded, true, "the Working ancestor opens");
  assert.equal(ctx.toolGroups[0]!.isExpanded, true);
});

// ─── Runner ─────────────────────────────────────────────────────────────────

let passed = 0;
let failed = 0;
for (const [name, fn] of checks) {
  try {
    fn();
    console.log(`✅ ${name}`);
    passed++;
  } catch (err) {
    console.error(`❌ ${name}: ${err}`);
    failed++;
  }
}
console.log(`\n${passed} passed, ${failed} failed`);
if (failed > 0) process.exit(1);
