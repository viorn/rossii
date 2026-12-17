#!/usr/bin/env bun
/**
 * Unit tests for the foldable tool-call group (src/acp/tools-group.ts) and the
 * grouping rules in src/acp/chat-stream.ts.
 *
 * Pins: consecutive tool calls share one `Tools · N` node, a thought / answer /
 * user message / turn end closes the group so the next call opens a fresh one,
 * collapsing the group hides its children, a click on the bar toggles the group
 * while a click on a child reaches the tool block, and `/tool expand` on a
 * hidden leaf opens its group first.
 *
 * Usage: bun scripts/acp-tools-group-test.ts
 */

import assert from "node:assert/strict";
import { Container, Text, visibleWidth } from "@earendil-works/pi-tui";

import { ToolsGroup, summarizeStatuses, PREFIX_WIDTH } from "../src/acp/tools-group.ts";
import { ToolCallBlock } from "../src/acp/tool-call-block.ts";
import { closeToolGroup, handleSessionUpdate, toggleAllTools } from "../src/acp/chat-stream.ts";
import type { ChatContext } from "../src/acp/chat-context.ts";
import type { SessionNotification } from "../src/acp/types.ts";

type Check = [name: string, run: () => void];
const checks: Check[] = [];
const ok = (name: string, fn: () => void) => checks.push([name, fn]);

const plain = (line: string): string => line.replace(/\x1b\[[0-9;]*m/g, "");

function toolBlock(title: string, status: string, text = ""): ToolCallBlock {
  const block = new ToolCallBlock({ mode: "closed", indent: 0 });
  block.setTitle(title);
  block.setStatus(status);
  if (text) block.setContent(text);
  return block;
}

const mouse = (type: string, button: string, y: number, x = 0, width = 80) => ({
  type,
  button,
  x,
  y,
  screenX: x,
  screenY: y,
  width,
  height: 10,
  shift: false,
  alt: false,
  ctrl: false,
}) as never;

// ─── The group component ────────────────────────────────────────────────────

ok("collapsed by default; the bar carries the count and the status aggregate", () => {
  const group = new ToolsGroup();
  group.addChild(toolBlock("shell", "completed"));
  group.addChild(toolBlock("shell", "failed"));
  group.addChild(toolBlock("read", "pending"));
  const lines = group.render(80);
  assert.equal(lines.length, 1, "collapsed group shows only its bar");
  const bar = plain(lines[0]!);
  assert.ok(bar.includes("▸"), `collapsed arrow: ${bar}`);
  assert.ok(bar.includes("Tools · 3"), bar);
  assert.ok(bar.includes("✅ 1"), bar);
  assert.ok(bar.includes("❌ 1"), bar);
  assert.ok(bar.includes("⏳ 1"), bar);
  assert.ok(bar.includes("click to expand"), bar);
});

ok("expanding lists the children under a tree prefix", () => {
  const group = new ToolsGroup({ mode: "open" });
  group.addChild(toolBlock("shell", "completed"));
  group.addChild(toolBlock("read", "in_progress"));
  const lines = group.render(80).map(plain);
  assert.ok(lines[0]!.includes("▾"), "expanded arrow");
  assert.equal(lines.length, 3, "bar + one line per collapsed leaf");
  assert.ok(lines[1]!.startsWith("  ├─ "), `first child branch: ${lines[1]}`);
  assert.ok(lines[2]!.startsWith("  └─ "), `last child branch: ${lines[2]}`);
  assert.ok(lines[1]!.includes("shell"));
  assert.ok(lines[2]!.includes("read"));
});

ok("the last child's continuation uses blank padding, others keep the pipe", () => {
  const group = new ToolsGroup({ mode: "open" });
  const first = toolBlock("shell", "completed", "output");
  first.setExpanded(true);
  const last = toolBlock("read", "completed", "more");
  last.setExpanded(true);
  group.addChild(first);
  group.addChild(last);
  const lines = group.render(80).map(plain);
  const firstCont = lines.find((line) => line.includes("output"));
  const lastCont = lines.find((line) => line.includes("more"));
  assert.ok(firstCont?.startsWith("  │  "), `first continuation keeps the pipe: ${firstCont}`);
  assert.ok(lastCont?.startsWith("     "), `last continuation is blank: ${lastCont}`);
});

ok("collapsing the group hides the children", () => {
  const group = new ToolsGroup({ mode: "open" });
  group.addChild(toolBlock("shell", "completed"));
  assert.ok(group.render(80).length > 1);
  group.setExpanded(false);
  const lines = group.render(80);
  assert.equal(lines.length, 1);
  assert.ok(plain(lines[0]!).includes("▸"));
});

ok("the bar says `/tool group …` when the mouse is unavailable", () => {
  const group = new ToolsGroup({ clickable: false });
  group.addChild(toolBlock("shell", "completed"));
  const bar = plain(group.render(80)[0]!);
  assert.ok(bar.includes("/tool group expand"), bar);
  group.setExpanded(true);
  assert.ok(plain(group.render(80)[0]!).includes("/tool group collapse"));
});

ok("the modes follow `ROSSII_ACP_BLOCKS` and a manual toggle outranks them", () => {
  for (const mode of ["live", "open", "done", "closed"] as const) {
    const group = new ToolsGroup({ mode });
    group.addChild(toolBlock("shell", "in_progress"));
    group.setFinished();
    const expanded = group.render(80).length > 1;
    assert.equal(expanded, mode === "open" || mode === "done", `${mode}: resting state`);

    const manual = new ToolsGroup({ mode });
    manual.addChild(toolBlock("shell", "in_progress"));
    manual.setExpanded(mode !== "open" && mode !== "done");
    manual.setFinished();
    assert.equal(manual.isExpanded, mode !== "open" && mode !== "done", `${mode}: manual wins`);
  }
});

ok("every rendered line fits the viewport, even a very narrow one", () => {
  const group = new ToolsGroup({ mode: "open" });
  const child = toolBlock("shell", "completed", "some long output ".repeat(10));
  child.setDetail("a-very-long-command ".repeat(5));
  child.setExpanded(true);
  group.addChild(child);
  for (const width of [1, 2, 5, 6, 12, 40, 80]) {
    for (const line of group.render(width)) {
      assert.ok(visibleWidth(line) <= width, `width ${width}: ${JSON.stringify(plain(line))}`);
    }
  }
});

// ─── Mouse ──────────────────────────────────────────────────────────────────

ok("a click on the bar toggles the group", () => {
  const group = new ToolsGroup();
  group.addChild(toolBlock("shell", "completed"));
  assert.equal(group.isExpanded, false);
  assert.equal(group.handleMouse(mouse("click", "left", 0))?.handled, true);
  assert.equal(group.isExpanded, true);
  group.handleMouse(mouse("click", "left", 0));
  assert.equal(group.isExpanded, false);
});

ok("a click on a child line reaches that tool block", () => {
  const group = new ToolsGroup({ mode: "open" });
  const first = toolBlock("shell", "completed");
  const second = toolBlock("read", "completed");
  group.addChild(first);
  group.addChild(second);
  group.render(80);
  // Line 0 = bar, line 1 = first child, line 2 = second child.
  assert.equal(group.handleMouse(mouse("click", "left", 2))?.handled, true);
  assert.equal(second.isExpanded, true, "the second child toggled");
  assert.equal(first.isExpanded, false, "the first child was not touched");
});

ok("press, drag and right clicks are left to the renderer", () => {
  const group = new ToolsGroup({ mode: "open" });
  group.addChild(toolBlock("shell", "completed"));
  group.render(80);
  assert.equal(group.handleMouse(mouse("press", "left", 0)), undefined);
  assert.equal(group.handleMouse(mouse("drag", "left", 0)), undefined);
  assert.equal(group.handleMouse(mouse("click", "right", 0)), undefined);
  assert.equal(group.isExpanded, true);
});

// ─── summarizeStatuses ──────────────────────────────────────────────────────

ok("summarizeStatuses prints only the statuses that occur, in a fixed order", () => {
  assert.equal(summarizeStatuses([]), "");
  assert.equal(
    summarizeStatuses([{ status: "pending" }, { status: "completed" }, { status: "completed" }]),
    "✅ 2 · ⏳ 1",
  );
  assert.equal(summarizeStatuses([{ status: "" }, { status: "weird" }]), "");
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

ok("consecutive tool calls share one top-level group", () => {
  const { ctx, transcript } = makeContext();
  toolCall(ctx, "t1");
  toolCall(ctx, "t2");
  toolCall(ctx, "t3");
  assert.equal(transcript.children.length, 1, "one group child in the transcript");
  assert.equal(ctx.toolGroups.length, 1);
  assert.equal(ctx.toolGroups[0]!.childCount, 3);
  assert.equal(ctx.currentToolGroup, ctx.toolGroups[0]);
});

ok("a tool call without a thought is still a root-level group", () => {
  const { ctx, transcript } = makeContext();
  toolCall(ctx, "t1");
  const work = ctx.workGroups[0]!;
  assert.equal(transcript.children[0], work, "the Working node is the root entry");
  assert.equal(work.hasChild(ctx.toolGroups[0]!), true);
  assert.equal(ctx.toolGroups[0]!.childCount, 1);
});

ok("a new thought closes the group; the next tool call opens a fresh one", () => {
  const { ctx, transcript } = makeContext();
  thought(ctx, "thinking");
  toolCall(ctx, "t1");
  toolCall(ctx, "t2");
  const first = ctx.toolGroups[0]!;
  assert.equal(ctx.currentToolGroup, first);
  assert.equal(first.childCount, 2);

  thought(ctx, "more thinking");
  assert.equal(ctx.currentToolGroup, null, "thought closed the group");
  assert.equal(first.isFinished, true);
  toolCall(ctx, "t3");
  assert.equal(ctx.toolGroups.length, 2);
  assert.equal(ctx.toolGroups[1]!.childCount, 1);
  // One Working node holds thought, tools, thought, tools.
  assert.equal(transcript.children.length, 1);
  assert.equal(ctx.workGroups.length, 1);
  const work = ctx.workGroups[0]!;
  assert.equal(work.childCount, 4);
  assert.equal(work.hasChild(first), true);
  assert.equal(work.hasChild(ctx.toolGroups[1]!), true);
});

ok("a visible answer closes the group; whitespace does not", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  send(ctx, {
    sessionUpdate: "agent_message_chunk",
    messageId: "m1",
    content: { type: "text", text: "\n\n" },
  });
  assert.equal(ctx.currentToolGroup, ctx.toolGroups[0], "whitespace keeps the group open");

  send(ctx, {
    sessionUpdate: "agent_message_chunk",
    messageId: "m1",
    content: { type: "text", text: "Done." },
  });
  assert.equal(ctx.currentToolGroup, null);
  assert.equal(ctx.toolGroups[0]!.isFinished, true);

  toolCall(ctx, "t2");
  assert.equal(ctx.toolGroups.length, 2);
});

ok("a user message closes the group and the Working node", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  send(ctx, {
    sessionUpdate: "user_message_chunk",
    messageId: "u1",
    content: { type: "text", text: "next question" },
  });
  assert.equal(ctx.currentToolGroup, null);
  assert.equal(ctx.toolGroups[0]!.isFinished, true);
  assert.equal(ctx.currentWorkGroup, null);
  assert.equal(ctx.workGroups[0]!.isFinished, true);
  toolCall(ctx, "t2");
  assert.equal(ctx.toolGroups.length, 2);
  assert.equal(ctx.workGroups.length, 2, "the next call opens a new Working node");
});

ok("closeToolGroup finishes the group and clears the current slot", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  const group = ctx.toolGroups[0]!;
  closeToolGroup(ctx);
  assert.equal(group.isFinished, true);
  assert.equal(ctx.currentToolGroup, null);
  closeToolGroup(ctx); // idempotent
  assert.equal(group.isFinished, true);
});

// ─── `/tool` commands ───────────────────────────────────────────────────────

ok("`/tool expand` reveals the group before opening the leaf", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  const group = ctx.toolGroups[0]!;
  assert.equal(group.isExpanded, false, "closed mode starts folded");
  toggleAllTools(ctx, ["expand"]);
  assert.equal(ctx.workGroups[0]!.isExpanded, true, "the Working ancestor opens too");
  assert.equal(group.isExpanded, true, "the hidden leaf's group is opened");
  assert.equal(ctx.toolBlocks[0]!.isExpanded, true);
});

ok("`/tool collapse` does not have to open the group", () => {
  const { ctx } = makeContext();
  toolCall(ctx, "t1");
  const group = ctx.toolGroups[0]!;
  group.setExpanded(true);
  ctx.toolBlocks[0]!.setExpanded(true);
  toggleAllTools(ctx, ["collapse"]);
  assert.equal(ctx.toolBlocks[0]!.isExpanded, false);
  assert.equal(group.isExpanded, true, "the group was already open and stays open");
});

ok("`/tool group ...` addresses the group nodes", () => {
  const { ctx } = makeContext();
  thought(ctx, "a");
  toolCall(ctx, "t1");
  thought(ctx, "b");
  toolCall(ctx, "t2");
  const [first, second] = ctx.toolGroups;
  assert.equal(ctx.toolGroups.length, 2);

  toggleAllTools(ctx, ["group", "expand", "all"]);
  assert.equal(first!.isExpanded, true);
  assert.equal(second!.isExpanded, true);

  toggleAllTools(ctx, ["group", "collapse", "all"]);
  assert.equal(first!.isExpanded, false);
  assert.equal(second!.isExpanded, false);

  toggleAllTools(ctx, ["group"]); // most recent only
  assert.equal(first!.isExpanded, false);
  assert.equal(second!.isExpanded, true);
});

ok("PREFIX_WIDTH matches the rendered branch prefix", () => {
  const group = new ToolsGroup({ mode: "open" });
  group.addChild(toolBlock("shell", "completed"));
  group.addChild(toolBlock("shell", "completed"));
  const line = plain(group.render(80)[1]!);
  assert.ok(line.startsWith("  ├─ "));
  assert.equal("  ├─ ".length, PREFIX_WIDTH);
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
