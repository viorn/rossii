#!/usr/bin/env bun
/**
 * Unit tests for the turn spinner's phase line (`src/acp/loader.ts` and where
 * the session updates switch the phase): thinking → running tool → answering,
 * "waiting for permission…", "cancelling…" ownership and phase dedup.
 *
 * Usage: bun scripts/acp-loader-phase-test.ts   (or `bun run test`)
 */

import assert from "node:assert/strict";
import { Text } from "@earendil-works/pi-tui";

import {
  CANCELLING,
  loaderMessage,
  setLoader,
  setLoaderCancelling,
  setLoaderPhase,
} from "../src/acp/loader.ts";
import { handleSessionUpdate } from "../src/acp/chat-stream.ts";
import type { ChatContext } from "../src/acp/chat-context.ts";
import type { SessionNotification } from "../src/acp/types.ts";

type Check = [name: string, run: () => void];
const checks: Check[] = [];
const ok = (name: string, fn: () => void) => checks.push([name, fn]);

interface FakeLoader {
  message: string;
  text: string;
  starts: number;
  stops: number;
  setMessage(m: string): void;
  start(): void;
  stop(): void;
  setText(t: string): void;
}

function makeContext(opts: { steeringEnabled?: boolean; steerSupported?: boolean } = {}): {
  ctx: ChatContext;
  loader: FakeLoader;
} {
  const loader: FakeLoader = {
    message: "",
    text: "",
    starts: 0,
    stops: 0,
    setMessage(m) { this.message = m; },
    start() { this.starts++; },
    stop() { this.stops++; },
    setText(t) { this.text = t; },
  };
  const ctx = {
    transcript: { addChild: () => {}, removeChild: () => {}, clear: () => {}, children: [] },
    statusLine: new Text(""),
    tui: { requestRender: () => {} },
    loader,
    steeringEnabled: opts.steeringEnabled ?? true,
    steerSupported: opts.steerSupported ?? true,
    busy: true,
    cancelRequested: false,
    loaderPhase: "",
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
    altScreen: false,
    turnsStarted: 0,
  } as unknown as ChatContext;
  return { ctx, loader };
}

function send(ctx: ChatContext, update: Record<string, unknown>): void {
  handleSessionUpdate(ctx, { update } as unknown as SessionNotification);
}

// ─── Message composition ────────────────────────────────────────────────────

ok("loaderMessage joins the phase and the keyboard hint", () => {
  const { ctx } = makeContext();
  assert.equal(loaderMessage(ctx, "thinking…"), "thinking… · Enter — add to this turn · Esc — cancel");

  const noSteer = makeContext({ steerSupported: false }).ctx;
  assert.equal(loaderMessage(noSteer, "thinking…"), "thinking… · Esc — cancel");

  const disabled = makeContext({ steeringEnabled: false }).ctx;
  assert.equal(loaderMessage(disabled, "thinking…"), "thinking…");
});

// ─── setLoaderPhase guards ──────────────────────────────────────────────────

ok("setLoaderPhase is ignored when idle, cancelling, or unchanged", () => {
  const { ctx, loader } = makeContext();
  ctx.busy = false;
  setLoaderPhase(ctx, "thinking…");
  assert.equal(loader.starts, 0, "idle turn: no spinner");
  assert.equal(ctx.loaderPhase, "");

  ctx.busy = true;
  setLoaderPhase(ctx, "thinking…");
  assert.equal(loader.message, "thinking… · Enter — add to this turn · Esc — cancel");
  assert.equal(loader.starts, 1);

  setLoaderPhase(ctx, "thinking…");
  assert.equal(loader.starts, 1, "same phase does not restart the spinner");

  ctx.cancelRequested = true;
  setLoaderPhase(ctx, "answering…");
  assert.equal(ctx.loaderPhase, "thinking…", "a cancelled turn keeps its phase");

  ctx.cancelRequested = false;
  setLoaderCancelling(ctx);
  assert.equal(loader.message, CANCELLING);
  assert.equal(ctx.loaderPhase, CANCELLING);
  setLoaderPhase(ctx, "answering…");
  assert.equal(loader.message, CANCELLING, "cancelling… owns the line until the turn ends");
});

// ─── Phases from session updates ────────────────────────────────────────────

ok("the spinner follows thought → tool → thinking → answer", () => {
  const { ctx, loader } = makeContext();

  send(ctx, { sessionUpdate: "agent_thought_chunk", content: { type: "text", text: "hmm" } });
  assert.match(loader.message, /^thinking… · /, loader.message);

  send(ctx, {
    sessionUpdate: "tool_call",
    toolCallId: "t1",
    title: "shell · printf hi",
    status: "in_progress",
  });
  assert.match(loader.message, /^running shell… · /, loader.message);

  send(ctx, {
    sessionUpdate: "tool_call_update",
    toolCallId: "t1",
    title: "shell · printf hi",
    status: "completed",
  });
  assert.match(loader.message, /^thinking… · /, loader.message);

  send(ctx, {
    sessionUpdate: "agent_message_chunk",
    messageId: "m1",
    content: { type: "text", text: "Done" },
  });
  assert.match(loader.message, /^answering… · /, loader.message);
});

ok("a whitespace-only answer chunk does not switch to answering…", () => {
  const { ctx, loader } = makeContext();
  setLoaderPhase(ctx, "thinking…");
  send(ctx, {
    sessionUpdate: "agent_message_chunk",
    messageId: "m1",
    content: { type: "text", text: "\n\n" },
  });
  assert.match(loader.message, /^thinking… · /, loader.message);
});

ok("setLoader(ctx, null) hides the loader and clears the phase", () => {
  const { ctx, loader } = makeContext();
  setLoaderPhase(ctx, "answering…");
  setLoader(ctx, null);
  assert.equal(loader.text, "");
  assert.equal(loader.stops, 1);
  assert.equal(ctx.loaderPhase, "");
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
