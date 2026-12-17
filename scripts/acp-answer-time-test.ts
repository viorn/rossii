#!/usr/bin/env bun
/**
 * Unit tests for the elapsed-time figure shown in the answer label
 * (`💬 Answer · N chars · 2.3s`): `formatDuration` in src/utils.ts and the
 * measurement in src/acp/chat-stream.ts / chat-io.ts.
 *
 * Usage: bun scripts/acp-answer-time-test.ts   (or `bun run test`)
 */

import assert from "node:assert/strict";
import { Container, Text } from "@earendil-works/pi-tui";

import { formatDuration } from "../src/utils.ts";
import { answerLabel } from "../src/acp/chat-context.ts";
import { handleSessionUpdate } from "../src/acp/chat-stream.ts";
import type { ChatContext } from "../src/acp/chat-context.ts";
import type { SessionNotification } from "../src/acp/types.ts";

type Check = [name: string, run: () => void];
const checks: Check[] = [];
const ok = (name: string, fn: () => void) => checks.push([name, fn]);

const plain = (line: string): string => line.replace(/\x1b\[[0-9;]*m/g, "");

// ─── formatDuration ─────────────────────────────────────────────────────────

ok("formatDuration renders sub-second, seconds, minutes and hours", () => {
  assert.equal(formatDuration(350), "350ms");
  assert.equal(formatDuration(2300), "2.3s");
  assert.equal(formatDuration(9500), "9.5s");
  assert.equal(formatDuration(12000), "12s");
  assert.equal(formatDuration(65000), "1m 05s");
  assert.equal(formatDuration(3_720_000), "1h 02m");
  assert.equal(formatDuration(null), "");
  assert.equal(formatDuration(undefined), "");
  assert.equal(formatDuration(-5), "");
  assert.equal(formatDuration(Number.NaN), "");
});

ok("answerLabel adds the duration only when it exists", () => {
  assert.equal(answerLabel(769), "💬 Answer · 769 chars");
  assert.equal(answerLabel(769, 2300), "💬 Answer · 769 chars · 2.3s");
  assert.equal(answerLabel(769, null), "💬 Answer · 769 chars");
});

// ─── Stream measurement ─────────────────────────────────────────────────────

function makeContext(): { ctx: ChatContext; transcript: Container } {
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
    answerElapsedMs: null,
    answerWaitStartedAt: null,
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

function answerChunk(ctx: ChatContext, text: string): void {
  handleSessionUpdate(ctx, {
    update: {
      sessionUpdate: "agent_message_chunk",
      messageId: "m1",
      content: { type: "text", text },
    },
  } as unknown as SessionNotification);
}

ok("the label shows the elapsed time and keeps ticking while the answer streams", () => {
  const realNow = Date.now;
  let now = 1_000_000;
  Date.now = () => now;
  try {
    const { ctx } = makeContext();
    ctx.answerWaitStartedAt = now - 5000; // 5.0s before the first chunk
    answerChunk(ctx, "Hello");
    const label = plain((ctx.answerLabelLine as unknown as { text: string }).text);
    assert.match(label, /^💬 Answer · 5 chars · 5\.0s$/, label);

    // The next chunk 1.5s later recomputes the duration: it covers the wait
    // plus the generation, not only the time to the first chunk.
    now += 1500;
    answerChunk(ctx, " world");
    const updated = plain((ctx.answerLabelLine as unknown as { text: string }).text);
    assert.match(updated, /^💬 Answer · 11 chars · 6\.5s$/, updated);

    // The last chunk's figure stays frozen on the label when streaming ends.
    now += 5000;
    const beforeClose = plain((ctx.answerLabelLine as unknown as { text: string }).text);
    assert.match(beforeClose, /^💬 Answer · 11 chars · 6\.5s$/, beforeClose);
  } finally {
    Date.now = realNow;
  }
});

ok("replayed history (no turn clock) shows no duration", () => {
  const { ctx } = makeContext();
  answerChunk(ctx, "Hello");
  const label = plain((ctx.answerLabelLine as unknown as { text: string }).text);
  assert.equal(label, "💬 Answer · 5 chars");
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
