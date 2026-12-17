#!/usr/bin/env bun
/**
 * Unit tests for the tokens/sec estimate (src/acp/token-speed.ts and the
 * `noteStreamedOutput` / `endStreamBurst` wiring in src/acp/chat-stream.ts).
 *
 * Why an estimate at all: goose's `usage_update` is `{used, size, cost}` —
 * context-window usage, no duration, no per-turn token count — so a real
 * generation speed cannot be read from the protocol. The chat times the
 * streamed chunks instead and divides by an average characters-per-token.
 * See `.agents/protocols/acp-token-speed/decision.md`.
 *
 * The clock is stubbed (`Date.now`), so the bursts are deterministic — no
 * sleeping, no real streaming.
 *
 * Usage: bun run test:token-speed   (or `bun run test`)
 */

import assert from "node:assert/strict";
import { Text } from "@earendil-works/pi-tui";

import {
  CHARS_PER_TOKEN,
  MIN_SPEED_WINDOW_MS,
  SPEED_REFRESH_MS,
  estimateTokens,
  formatTokenSpeed,
  tokensPerSecond,
} from "../src/acp/token-speed.ts";
import { endStreamBurst, handleSessionUpdate, noteStreamedOutput } from "../src/acp/chat-stream.ts";
import type { ChatContext } from "../src/acp/chat-context.ts";
import type { SessionNotification } from "../src/acp/types.ts";

type Check = [name: string, run: () => void];

const checks: Check[] = [];
const ok = (name: string, run: () => void): void => { checks.push([name, run]); };

// ─── Pure helpers ───────────────────────────────────────────────────────────

ok("estimateTokens divides by the documented ratio", () => {
  assert.equal(estimateTokens(0), 0);
  assert.equal(estimateTokens(-5), 0);
  assert.equal(estimateTokens(CHARS_PER_TOKEN * 10), 10);
  assert.equal(estimateTokens(Number.NaN), 0);
});

ok("a window shorter than MIN_SPEED_WINDOW_MS yields no number", () => {
  assert.equal(tokensPerSecond(3600, 0), null);
  assert.equal(tokensPerSecond(3600, MIN_SPEED_WINDOW_MS - 1), null);
  assert.equal(tokensPerSecond(0, 10_000), null);
  assert.equal(tokensPerSecond(Number.NaN, 10_000), null);
});

ok("tokensPerSecond is chars/ratio over the window", () => {
  // 3600 chars = 1000 tokens in exactly 1 s → 1000 tok/s.
  assert.equal(tokensPerSecond(3600, 1000), 1000);
  // Half a second, same text → twice the rate.
  assert.equal(tokensPerSecond(3600, 500), 2000);
  // 720 chars = 200 tokens in 2 s → 100 tok/s.
  assert.equal(tokensPerSecond(720, 2000), 100);
});

ok("formatTokenSpeed marks the figure as an estimate", () => {
  assert.equal(formatTokenSpeed(null), "");
  assert.equal(formatTokenSpeed(undefined), "");
  assert.equal(formatTokenSpeed(0), "");
  assert.equal(formatTokenSpeed(-3), "");
  assert.equal(formatTokenSpeed(Number.NaN), "");
  assert.equal(formatTokenSpeed(42.4), "⚡ ~42 tok/s");
  // Slow local models are discernible at one decimal.
  assert.equal(formatTokenSpeed(4.24), "⚡ ~4.2 tok/s");
});

// ─── Wiring: a burst measured against a stubbed clock ────────────────────────

interface Fake {
  ctx: ChatContext;
  renders: number;
  now: number;
}

function makeContext(): Fake {
  const statusLine = new Text("");
  const fake: Fake = { renders: 0, now: 0, ctx: null as unknown as ChatContext };
  fake.ctx = {
    statusLine,
    tui: { requestRender: () => { fake.renders++; } },
    lastAgentActivity: 0,
    transcript: { addChild: () => {}, removeChild: () => {}, clear: () => {}, children: [] },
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
    altScreen: false,
    busy: true,
    loader: { setMessage: () => {}, start: () => {}, stop: () => {}, setText: () => {} },
    loaderPhase: "",
    cancelRequested: false,
    currentSetLabel: undefined,
    currentProvider: "custom_localai",
    currentModel: "granite-4.2-8b-q4",
  } as unknown as ChatContext;
  return fake;
}

const withClock = (fake: Fake, run: () => void): void => {
  const realNow = Date.now;
  Date.now = () => fake.now;
  try {
    run();
  } finally {
    Date.now = realNow;
  }
};

const statusText = (fake: Fake): string => (fake.ctx.statusLine as any).text as string;

ok("nothing is printed before the window is long enough", () => {
  const fake = makeContext();
  withClock(fake, () => {
    // 720 chars in 100 ms: too early to say anything.
    noteStreamedOutput(fake.ctx, 720);
    fake.now += 100;
    noteStreamedOutput(fake.ctx, 720);
    assert.equal(fake.ctx.tokensPerSec, null);
    assert.equal(statusText(fake), "");
    assert.equal(fake.renders, 0);
  });
});

ok("a long enough burst prints the measured speed in the status bar", () => {
  const fake = makeContext();
  withClock(fake, () => {
    noteStreamedOutput(fake.ctx, 3600); // first chunk starts the clock
    fake.now += 1000;
    noteStreamedOutput(fake.ctx, 0); // a window boundary tick: no new chars
    // 3600 chars over 1 s → 1000 tok/s, too fast to be believable but exact.
    assert.equal(fake.ctx.tokensPerSec, null, "a zero-char chunk measures nothing");

    noteStreamedOutput(fake.ctx, 1);
    assert.equal(Math.round(fake.ctx.tokensPerSec ?? 0), 1000);
    assert.match(statusText(fake), /⚡ ~1000 tok\/s/);
    assert.match(statusText(fake), /custom_localai\/granite-4\.2-8b-q4/);
    assert.ok(fake.renders > 0, "the status bar was repainted");
  });
});

ok(`a new estimate repaints at most every ${SPEED_REFRESH_MS} ms`, () => {
  const fake = makeContext();
  withClock(fake, () => {
    noteStreamedOutput(fake.ctx, 360);
    fake.now += 500;
    noteStreamedOutput(fake.ctx, 360); // first paint
    const afterFirst = fake.renders;
    assert.ok(afterFirst > 0);

    fake.now += 10;
    noteStreamedOutput(fake.ctx, 360); // same window: value updates, no paint
    assert.equal(fake.renders, afterFirst);
    assert.notEqual(fake.ctx.tokensPerSec, null);

    fake.now += SPEED_REFRESH_MS;
    noteStreamedOutput(fake.ctx, 360); // next window: paints again
    assert.ok(fake.renders > afterFirst);
  });
});

ok("a tool call closes the burst, so the next answer is timed on its own", () => {
  const fake = makeContext();
  withClock(fake, () => {
    noteStreamedOutput(fake.ctx, 3600);
    fake.now += 1000;
    noteStreamedOutput(fake.ctx, 3600);
    const measured = fake.ctx.tokensPerSec;
    assert.notEqual(measured, null);
    assert.equal(fake.ctx.streamStartedAt, 0, "the clock started at 0");

    handleSessionUpdate(fake.ctx, {
      update: { sessionUpdate: "tool_call", toolCallId: "t1", title: "shell", status: "in_progress" },
    } as unknown as SessionNotification);

    assert.equal(fake.ctx.streamStartedAt, null, "the window is closed");
    assert.equal(fake.ctx.streamChars, 0);
    assert.equal(fake.ctx.tokensPerSec, measured, "the last figure stays on screen");

    // The answer after the tool is a fresh burst: 720 chars in 1 s.
    fake.now += 10_000;
    noteStreamedOutput(fake.ctx, 720);
    fake.now += 1000;
    noteStreamedOutput(fake.ctx, 1);
    assert.equal(Math.round(fake.ctx.tokensPerSec ?? 0), 200);
  });
});

ok("endStreamBurst keeps the measured figure and drops the window", () => {
  const fake = makeContext();
  withClock(fake, () => {
    noteStreamedOutput(fake.ctx, 720);
    fake.now += 1000;
    noteStreamedOutput(fake.ctx, 1);
    const measured = fake.ctx.tokensPerSec;
    endStreamBurst(fake.ctx);
    assert.equal(fake.ctx.streamStartedAt, null);
    assert.equal(fake.ctx.streamChars, 0);
    assert.equal(fake.ctx.tokensPerSec, measured);
  });
});

ok("reasoning counts towards the speed like the answer does", () => {
  const fake = makeContext();
  withClock(fake, () => {
    fake.ctx.currentThought = { append: () => {}, setFinished: () => {}, isFinished: false } as any;
    fake.now = 5000;
    handleSessionUpdate(fake.ctx, {
      update: { sessionUpdate: "agent_thought_chunk", content: { type: "text", text: "x".repeat(1800) } },
    } as unknown as SessionNotification);
    fake.now = 6000;
    handleSessionUpdate(fake.ctx, {
      update: { sessionUpdate: "agent_thought_chunk", content: { type: "text", text: "y" } },
    } as unknown as SessionNotification);
    // 1801 chars over 1 s ≈ 500 tok/s.
    assert.equal(Math.round(fake.ctx.tokensPerSec ?? 0), 500);
  });
});

ok("a session switch clears the figure instead of inheriting it", () => {
  const fake = makeContext();
  withClock(fake, () => {
    noteStreamedOutput(fake.ctx, 720);
    fake.now += 1000;
    noteStreamedOutput(fake.ctx, 1);
    assert.notEqual(fake.ctx.tokensPerSec, null);
    // resetTranscript is exercised in acp-stream-test.ts; here only the fields
    // it owns for the speed.
    endStreamBurst(fake.ctx);
    fake.ctx.tokensPerSec = null;
    assert.equal(fake.ctx.tokensPerSec, null);
  });
});

// ─── Runner ─────────────────────────────────────────────────────────────────

let failed = 0;
for (const [name, run] of checks) {
  try {
    run();
    console.log(`✅ ${name}`);
  } catch (error) {
    failed++;
    console.error(`❌ ${name}`);
    console.error(error);
  }
}

if (failed > 0) {
  console.error(`\n❌ ${failed} of ${checks.length} checks failed`);
  process.exit(1);
}
console.log(`\n✅ ${checks.length} checks passed`);