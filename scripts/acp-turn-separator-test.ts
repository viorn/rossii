#!/usr/bin/env bun
/**
 * Unit tests for the turn separator (src/acp/turn-separator.ts).
 *
 * The dashed rule is the only visual boundary between two exchanges, so the
 * checks pin the three things that would make it wrong: it must fill exactly
 * the viewport width (an overlong line is clipped and eats the marker column),
 * it must be dashes rather than a solid rule, and it must appear before every
 * turn of a session — the first included.
 *
 * Usage: bun scripts/acp-turn-separator-test.ts
 */

import assert from "node:assert/strict";

import { Container, stripTerminalSequences, visibleWidth } from "@earendil-works/pi-tui";

import { beginTurn, TurnSeparator } from "../src/acp/turn-separator";
import type { ChatContext } from "../src/acp/chat-context";

type Check = [name: string, run: () => void];

const checks: Check[] = [];
const ok = (name: string, fn: () => void) => checks.push([name, fn]);

/** Plain text of a rendered line (the rule is coloured). */
const plain = (line: string): string => stripTerminalSequences(line);

/** A context stub with only what `beginTurn` touches. */
const fakeCtx = (): ChatContext =>
  ({ transcript: new Container(), turnsStarted: 0 }) as unknown as ChatContext;

// ─── The line ───────────────────────────────────────────────────────────────

ok("one line, as wide as the viewport", () => {
  for (const width of [2, 12, 40, 80, 200]) {
    const lines = new TurnSeparator().render(width);
    assert.equal(lines.length, 1, `${width}: exactly one line`);
    assert.equal(visibleWidth(lines[0]!), width, `${width}: fills the width`);
  }
});

ok("it is dashes around a centred date-time label, not a solid rule", () => {
  const moment = new Date(2026, 11, 18, 0, 43, 7);
  const body = plain(new TurnSeparator({ time: moment }).render(40)[0]!).trim();
  assert.ok(body.includes(" 2026-12-18 00:43:07 "), body);
  const [left, right] = body.split(" 2026-12-18 00:43:07 ");
  assert.equal(left, "┈".repeat(left!.length), "dashes on the left");
  assert.equal(right, "┈".repeat(right!.length), "dashes on the right");
  assert.ok(left!.length >= 1 && right!.length >= 1, "a dash on each side");
  assert.ok(Math.abs(left!.length - right!.length) <= 1, "the label is centred");
});

ok("a narrow rule drops the date, then the time, then the rule", () => {
  const moment = new Date(2026, 11, 18, 0, 43, 7);
  const narrow = plain(new TurnSeparator({ time: moment }).render(18)[0]!).trim();
  assert.equal(narrow, "┈┈┈ 00:43:07 ┈┈┈┈", "date dropped, time kept");
  const tiny = plain(new TurnSeparator({ time: moment }).render(5)[0]!).trim();
  assert.equal(tiny, "┈┈┈┈", "no label fits, plain dashes");
});

ok("the rule sits at the transcript's indent", () => {
  const line = new TurnSeparator().render(20)[0]!;
  assert.equal(line.length - line.trimStart().length, 1, "one leading space");
});

ok("a viewport narrower than the indent renders an empty line", () => {
  assert.deepEqual(new TurnSeparator().render(1), [""]);
});

ok("invalidate is a no-op (the line has no state)", () => {
  const separator = new TurnSeparator();
  separator.invalidate();
  assert.equal(separator.render(10).length, 1);
});

// ─── Before every turn ─────────────────────────────────────────────────────

ok("the first turn of a session gets a separator", () => {
  const ctx = fakeCtx();
  const separator = beginTurn(ctx);
  assert.ok(separator, "the first turn returns the separator");
  assert.equal(ctx.turnsStarted, 1);
  assert.deepEqual(ctx.transcript.children, [separator]);
});

ok("every later turn opens with one", () => {
  const ctx = fakeCtx();
  const first = beginTurn(ctx); // first turn
  const second = beginTurn(ctx);
  assert.ok(second, "the second turn returns the separator");
  assert.equal(ctx.turnsStarted, 2);
  assert.deepEqual(ctx.transcript.children, [first, second]);

  const third = beginTurn(ctx);
  assert.ok(third);
  assert.equal(ctx.turnsStarted, 3);
  assert.deepEqual(ctx.transcript.children, [first, second, third]);
});

ok("the separator is inserted where the turn starts (in order)", () => {
  const ctx = fakeCtx();
  const first = beginTurn(ctx);
  const marker = { render: () => ["❯ question"], invalidate: () => {} };
  ctx.transcript.addChild(marker);
  const second = beginTurn(ctx);
  assert.equal(ctx.transcript.children.length, 3);
  assert.equal(ctx.transcript.children[0], first);
  assert.equal(ctx.transcript.children[1], marker);
  assert.ok(ctx.transcript.children[2] === second && second instanceof TurnSeparator,
    "the rule comes before the question");
});

// ─── Run all checks ─────────────────────────────────────────────────────────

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
