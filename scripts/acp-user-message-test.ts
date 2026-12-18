#!/usr/bin/env bun
/**
 * Unit tests for the user-message block (src/acp/user-message.ts) and the
 * places that render user words: the live/replayed question, a prompt queued
 * for after the turn, and a steer waiting for a turn boundary.
 *
 * Pins: every wrapped line carries the `▌` gutter (so a multi-line question
 * stays one visual block), a pending line uses the same gutter with the dim
 * marker, the replay path updates one block per message id, and every line fits
 * the viewport even on a very narrow terminal.
 *
 * Usage: bun scripts/acp-user-message-test.ts   (or `bun run test`)
 */

import assert from "node:assert/strict";
import { Container, Text, visibleWidth } from "@earendil-works/pi-tui";

import { UserMessage } from "../src/acp/user-message.ts";
import { TurnSeparator } from "../src/acp/turn-separator.ts";
import { handleSessionUpdate } from "../src/acp/chat-stream.ts";
import { queuePrompt } from "../src/acp/chat-io.ts";
import type { ChatContext } from "../src/acp/chat-context.ts";
import type { SessionNotification } from "../src/acp/types.ts";

type Check = [name: string, run: () => void];
const checks: Check[] = [];
const ok = (name: string, fn: () => void) => checks.push([name, fn]);

const plain = (line: string): string => line.replace(/\x1b\[[0-9;]*m/g, "");

// ─── Component ──────────────────────────────────────────────────────────────

ok("a sent message renders as a one-column quote with a `▌` gutter", () => {
  const message = new UserMessage("сделай что-то");
  const lines = message.render(80);
  assert.equal(lines.length, 1);
  assert.equal(plain(lines[0]!), " ▌ сделай что-то");
});

ok("every wrapped line keeps the gutter", () => {
  const message = new UserMessage("слово ".repeat(30).trim());
  const lines = message.render(30);
  assert.ok(lines.length > 1, "the text wrapped");
  for (const line of lines) {
    const text = plain(line);
    assert.ok(text.startsWith(" ▌ "), `gutter on: ${JSON.stringify(text)}`);
    assert.ok(visibleWidth(line) <= 30);
  }
});

ok("literal newlines stay separate lines, each under the gutter", () => {
  const message = new UserMessage("first line\nsecond line");
  const lines = message.render(80).map(plain);
  assert.deepEqual(lines, [" ▌ first line", " ▌ second line"]);
});

ok("setText replaces the text in place (streaming replay)", () => {
  const message = new UserMessage("");
  assert.deepEqual(message.render(80), [], "empty text renders nothing");
  message.setText("first");
  assert.equal(plain(message.render(80)[0]!), " ▌ first");
  message.setText("first\nsecond");
  assert.equal(message.render(80).length, 2);
});

ok("every rendered line fits the viewport, even a very narrow one", () => {
  const message = new UserMessage("длинный-вопрос ".repeat(10));
  for (const width of [1, 2, 3, 4, 5, 10, 20, 40, 80]) {
    for (const line of message.render(width)) {
      assert.ok(visibleWidth(line) <= width, `width ${width}: ${JSON.stringify(plain(line))}`);
    }
  }
});

// ─── Replay / queue in the stream ───────────────────────────────────────────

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
    editor: { getText: () => "", setText: () => {} },
    loader: { stop: () => {}, setText: () => {}, setMessage: () => {} },
  } as unknown as ChatContext;
  return { ctx, transcript };
}

function send(ctx: ChatContext, update: Record<string, unknown>): void {
  handleSessionUpdate(ctx, { update } as unknown as SessionNotification);
}

ok("replay renders a user message through UserMessage and updates it per chunk", () => {
  const { ctx, transcript } = makeContext();
  send(ctx, { sessionUpdate: "user_message_chunk", messageId: "u1", content: { type: "text", text: "раз" } });
  send(ctx, { sessionUpdate: "user_message_chunk", messageId: "u1", content: { type: "text", text: "\nдва" } });
  assert.equal(transcript.children.length, 2, "one separator, then the merged message");
  assert.ok(transcript.children[0] instanceof TurnSeparator, "the first turn opens with a separator");
  const line = transcript.children[1]!;
  assert.ok(line instanceof UserMessage, "the block is a UserMessage");
  const rendered = (line as UserMessage).render(80).map(plain);
  assert.deepEqual(rendered, [" ▌ раз", " ▌ два"]);
});

ok("a new messageId opens a new UserMessage block", () => {
  const { ctx, transcript } = makeContext();
  send(ctx, { sessionUpdate: "user_message_chunk", messageId: "u1", content: { type: "text", text: "one" } });
  send(ctx, { sessionUpdate: "user_message_chunk", messageId: "u2", content: { type: "text", text: "two" } });
  const userBlocks = transcript.children.filter((child) => child instanceof UserMessage);
  assert.equal(userBlocks.length, 2);
});

ok("a queued prompt stays a plain dim line (queue untouched)", () => {
  const { ctx, transcript } = makeContext();
  queuePrompt(ctx, "later");
  assert.equal(ctx.pendingPrompt, "later");
  assert.equal(transcript.children.length, 1);
  assert.ok(!(transcript.children[0] instanceof UserMessage), "the queue keeps its Text line");
  assert.equal(plain(transcript.children[0]!.render(80)[0]!).trim(), "⧗ queued for after this turn: later");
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
