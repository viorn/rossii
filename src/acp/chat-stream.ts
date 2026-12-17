/**
 * chat-stream.ts — streaming state and session update rendering.
 *
 * Functions: closeThought, closeToolBlocks, closeUser, closeMessage,
 * resetTranscript, flushStream, flushThought, markSteerQueued, takeSteer,
 * dropSteer, handleSessionUpdate, renderHeader, renderStatus,
 * toggleAllThoughts, toggleAllTools.
 */

import pc from "picocolors";
import { Container, Text, Markdown } from "@earendil-works/pi-tui";
import { activeRunIdFromMeta, queuedSteerIdFromMeta, steerChunkId } from "./steer";
import { ThoughtBlock } from "./thought";
import { parseThoughtCommand } from "./thought";
import { ToolCallBlock } from "./tool-call-block";
import { parseToolCommand } from "./tool-call-block";
import { ToolsGroup } from "./tools-group";
import { WorkingGroup } from "./working-group";
import { toolCallPayload, toolDetailFromRawInput } from "./tool-call-content";
import { parseAvailableCommands } from "./slash-commands";
import { beginTurn } from "./turn-separator";
import { UserMessage } from "./user-message";
import { formatTokenSpeed, tokensPerSecond, SPEED_REFRESH_MS } from "./token-speed";
import { answerLabel, formatCost, markdownTheme } from "./chat-context";
import { setLoaderPhase } from "./loader";
import type { ChatContext } from "./chat-context";
import type { SessionNotification } from "./types";

// ─── Empty answers ───────────────────────────────────────────────────────────

/**
 * Whitespace and zero-width characters that carry no answer.
 *
 * goose ends many turns with a whitespace chunk (`"\n\n"`), and every tool
 * call closes the answer that preceded it — creating a block for those chunks
 * left `💬 Answer · 0 chars` bars in the transcript.
 */
const INVISIBLE_TEXT = /[\s\u200b\u200c\u200d\u2060\ufeff]/g;

/** Does this chunk contain anything a reader would see? */
export function hasVisibleAnswerText(text: string): boolean {
  return text.replace(INVISIBLE_TEXT, "").length > 0;
}

// ─── Close helpers ───────────────────────────────────────────────────────────

/** Close the current thought block so the next burst renders separately. */
export function closeThought(ctx: ChatContext): void {
  if (ctx.currentThought) {
    ctx.currentThought.setFinished();
    ctx.thoughtBlocks.push(ctx.currentThought);
    ctx.currentThought = null;
  }
}

/**
 * Close every tool block that is still live. A cancelled turn, a dead agent
 * or a replayed history must not leave a block stuck at "in progress".
 */
/**
 * Close the current `Tools · N` group: the segment it belonged to ended (a new
 * thought, an answer, a user message or the turn end). The next tool call
 * opens a fresh group instead of joining the closed one.
 */
export function closeToolGroup(ctx: ChatContext): void {
  if (!ctx.currentToolGroup) return;
  ctx.currentToolGroup.setFinished();
  ctx.currentToolGroup = null;
}

/**
 * Close the current `Working` node: the answer (or a user message / turn end)
 * ended the working segment. The next thought or tool call opens a new
 * `Working` node, so it appears after the answer in the transcript.
 */
export function closeWorkGroup(ctx: ChatContext): void {
  if (!ctx.currentWorkGroup) return;
  ctx.currentWorkGroup.setFinished();
  ctx.currentWorkGroup = null;
}

/**
 * The `Working` node of the current segment, created (and added to the
 * transcript) on its first thought or tool call. A thought followed by tools
 * followed by another thought all live in one `Working` node.
 */
function ensureWorkGroup(ctx: ChatContext): WorkingGroup {
  if (ctx.currentWorkGroup) return ctx.currentWorkGroup;
  const group = new WorkingGroup({
    onToggle: () => ctx.tui.requestRender(),
    clickable: ctx.altScreen,
    mode: ctx.blockMode,
  });
  ctx.currentWorkGroup = group;
  ctx.workGroups.push(group);
  ctx.transcript.addChild(group);
  return group;
}

/** Close both working layers (tool group + Working node) at a segment boundary. */
export function closeWorkingSegment(ctx: ChatContext): void {
  closeToolGroup(ctx);
  closeWorkGroup(ctx);
}

export function closeToolBlocks(ctx: ChatContext): void {
  for (const block of ctx.toolCallBlocks.values()) {
    if (!block.isFinished) block.setFinished();
  }
}
/** Close the replayed user message block (chunks of one message are merged). */
export function closeUser(ctx: ChatContext): void {
  ctx.userLine = null;
  ctx.userBuffer = "";
  ctx.userMessageId = null;
}

/** Close the current agent message block (a tool call splits the answer). */
export function closeMessage(ctx: ChatContext): void {
  if (ctx.currentMd) {
    flushStream(ctx, true);
    ctx.currentMd = null;
    ctx.streamBuffer = "";
  }
  ctx.answerLabelLine = null;
  ctx.answerChars = 0;
  ctx.answerElapsedMs = null;
  ctx.pendingAnswer = "";
  ctx.currentMessageId = null;
}

/**
 * Wipe the transcript and every per-conversation streaming ref — a session
 * switch or a new session must not inherit the previous conversation's blocks,
 * buffers or turn counter (otherwise the first exchange of the new session
 * would open with a turn separator meant for the old one).
 *
 * The header and status lines live outside the transcript container, so they
 * survive the clear; `renderHeader`/`renderStatus` refresh their text anyway.
 */
export function resetTranscript(ctx: ChatContext): void {
  // Null the streaming refs first: `closeThought`/`closeMessage` act on them,
  // and a discarded block must not be pushed into the (cleared) block lists.
  ctx.currentThought = null;
  // The speed and the token count belong to the conversation, not the process:
  // a session switch must not carry them into the new one.
  endStreamBurst(ctx);
  ctx.tokensPerSec = null;
  usagePart = "";
  ctx.currentMd = null;
  ctx.streamBuffer = "";
  ctx.answerLabelLine = null;
  ctx.answerChars = 0;
  ctx.answerElapsedMs = null;
  ctx.answerWaitStartedAt = null;
  ctx.pendingAnswer = "";
  ctx.currentMessageId = null;
  ctx.userLine = null;
  ctx.userBuffer = "";
  ctx.userMessageId = null;
  ctx.thoughtBlocks = [];
  ctx.toolCallBlocks.clear();
  ctx.toolBlocks = [];
  ctx.currentToolGroup = null;
  ctx.toolGroups = [];
  ctx.currentWorkGroup = null;
  ctx.workGroups = [];
  ctx.turnsStarted = 0;
  // Steers belong to a turn of the previous conversation; a switch refuses
  // while a turn runs, so nothing live is here — drop the residue.
  ctx.steerEntries.splice(0);
  ctx.steerAckIds.clear();
  ctx.pendingPrompt = null;
  ctx.transcript.clear();
  ctx.tui.requestRender();
}

// ─── Throttle ────────────────────────────────────────────────────────────────

let lastFlush = 0;
let flushTimer: ReturnType<typeof setTimeout> | null = null;

export function flushStream(ctx: ChatContext, force = false): void {
  if (force && flushTimer) {
    clearTimeout(flushTimer);
    flushTimer = null;
  }
  const now = Date.now();
  if (!force && now - lastFlush < 50) {
    // Trailing flush: guarantee the buffer is painted even when chunks
    // arrive faster than the throttle window.
    if (!flushTimer) {
      flushTimer = setTimeout(() => {
        flushTimer = null;
        flushStream(ctx, true);
      }, 50);
    }
    return;
  }
  lastFlush = now;
  if (ctx.currentMd) {
    ctx.currentMd.setText(ctx.streamBuffer || "…");
    ctx.tui.requestRender();
  }
}

/**
 * Repaint a streaming thought inside the same 50 ms window as the text: the
 * block already holds its live markdown, so only the frame is throttled.
 */
export function flushThought(ctx: ChatContext): void {
  const now = Date.now();
  if (now - lastFlush < 50) {
    if (!flushTimer) {
      flushTimer = setTimeout(() => {
        flushTimer = null;
        // Covers both cases: with a text block in flight this refreshes it,
        // thought-only bursts still need the paint.
        flushStream(ctx, true);
        ctx.tui.requestRender();
      }, 50);
    }
    return;
  }
  lastFlush = now;
  ctx.tui.requestRender();
}

// ─── Steering helpers ────────────────────────────────────────────────────────

/** goose acked the queueing — flip the provisional line's wording. */
export function markSteerQueued(ctx: ChatContext, messageId: string): void {
  ctx.steerAckIds.add(messageId);
  const entry = ctx.steerEntries.find((candidate) => candidate.messageId === messageId);
  if (!entry || entry.acked) return;
  entry.acked = true;
  entry.line.setText(pc.dim(`⤴ steer queued: ${entry.text}`));
  ctx.tui.requestRender();
}

/** Hand the entry the delivered chunk belongs to back to the caller. */
export function takeSteer(ctx: ChatContext, messageId: string): (typeof ctx.steerEntries)[number] | null {
  const index = ctx.steerEntries.findIndex((entry) => entry.messageId === messageId);
  if (index === -1) return null;
  ctx.steerAckIds.delete(messageId);
  return ctx.steerEntries.splice(index, 1)[0];
}

/** Forget a steer that will not be delivered and take its line down. */
export function dropSteer(ctx: ChatContext, entry: (typeof ctx.steerEntries)[number]): void {
  const index = ctx.steerEntries.indexOf(entry);
  if (index !== -1) ctx.steerEntries.splice(index, 1);
  if (entry.messageId) ctx.steerAckIds.delete(entry.messageId);
  ctx.transcript.removeChild(entry.line);
  ctx.tui.requestRender();
}

// ─── Status / header ─────────────────────────────────────────────────────────

let usagePart = "";

// ─── Tokens per second ───────────────────────────────────────────────────────

/**
 * Count a streamed output chunk towards the live speed estimate.
 *
 * Called for answers and for reasoning: both are the model decoding, and a
 * reasoning model that spends 2k tokens thinking before two lines of answer
 * would otherwise look instant. See ./token-speed.ts for why this is an
 * estimate and not `usage_update` arithmetic.
 */
export function noteStreamedOutput(ctx: ChatContext, chars: number): void {
  if (!Number.isFinite(chars) || chars <= 0) return;
  const now = Date.now();
  if (ctx.streamStartedAt === null) {
    ctx.streamStartedAt = now;
    ctx.streamChars = 0;
  }
  ctx.streamChars += chars;
  const tps = tokensPerSecond(ctx.streamChars, now - ctx.streamStartedAt);
  if (tps === null) return;
  ctx.tokensPerSec = tps;
  if (now - ctx.speedShownAt < SPEED_REFRESH_MS) return;
  ctx.speedShownAt = now;
  renderStatus(ctx);
}

/**
 * The burst is over: a new tool call interrupted the model, or the turn ended.
 * The measured figure stays on screen; only the window is discarded, so the
 * next answer is timed from its own first chunk.
 */
export function endStreamBurst(ctx: ChatContext): void {
  ctx.streamStartedAt = null;
  ctx.streamChars = 0;
  ctx.speedShownAt = 0;
}

// Status line: provider/model + token usage (kept as parts so usage updates
// never wipe the model info).
export function renderStatus(ctx: ChatContext): void {
  // The set decides the system prompt and the extension list, so its short
  // label sits with the pair it applies to (the header carries the long form).
  const setPart = ctx.currentSetLabel ? `set: ${ctx.currentSetLabel}` : "";
  const speedPart = formatTokenSpeed(ctx.tokensPerSec);
  ctx.statusLine.setText(
    [
      pc.dim(`${ctx.currentProvider}/${ctx.currentModel}`),
      setPart ? pc.dim(setPart) : "",
      usagePart ? pc.dim(usagePart) : "",
      speedPart ? pc.dim(speedPart) : "",
    ]
      .filter(Boolean)
      .join(pc.dim("  ")),
  );
  ctx.tui.requestRender();
}

export function renderHeader(ctx: ChatContext): void {
  const title = ctx.sessionTitle ? `  ${pc.dim(`· ${ctx.sessionTitle}`)}` : "";
  const setText = ctx.currentSetLabel ? `  ${pc.dim(`· set: ${ctx.currentSetLabel}`)}` : "";
  ctx.headerLine.setText(
    `${pc.green("🪿 rossii chat")}  ${pc.dim(`${ctx.currentProvider}/${ctx.currentModel}  ${ctx.cwd}`)}${title}${setText}`,
  );
  ctx.tui.requestRender();
}

// ─── Session update ──────────────────────────────────────────────────────────

export function handleSessionUpdate(ctx: ChatContext, notification: SessionNotification): void {
  // Any agent update counts as progress: the idle watchdog is reset.
  ctx.lastAgentActivity = Date.now();
  const update = notification.update as any;
  switch (update.sessionUpdate) {
    case "agent_message_chunk": {
      if (update.content?.type === "text") {
        closeUser(ctx);
        closeThought(ctx);
        // A new messageId means a new message (history replay relies on it).
        const messageId = typeof update.messageId === "string" ? update.messageId : null;
        if (messageId && messageId !== ctx.currentMessageId) closeMessage(ctx);
        if (messageId) ctx.currentMessageId = messageId;

        let text = String(update.content.text ?? "");
        if (!ctx.currentMd) {
          // Nothing visible yet (a "\n\n" separator chunk): buffer it without
          // creating a block. A message that never produces visible text —
          // typical between tool calls — stays out of the transcript entirely.
          if (!hasVisibleAnswerText(text)) {
            ctx.pendingAnswer += text;
            break;
          }
          if (ctx.pendingAnswer) {
            text = ctx.pendingAnswer + text;
            ctx.pendingAnswer = "";
          }
          // A visible answer ends the working segment: the next tool call (if
          // any) opens a fresh `Working` node after the answer.
          closeWorkingSegment(ctx);
          // The label rides above the markdown in the same container, so the
          // streaming block reports its size live (`💬 Answer · N chars`),
          // exactly like the thought bar.
          const container = new Container();
          // The elapsed figure ticks with every chunk (from the prompt send to
          // the latest chunk, so it ends up as the full generation time); it is
          // absent when replaying history, where there is no turn clock.
          ctx.answerElapsedMs = null;
          ctx.answerLabelLine = new Text(answerLabel(0, ctx.answerElapsedMs), 1, 0);
          container.addChild(ctx.answerLabelLine);
          ctx.currentMd = new Markdown("", 1, 0, markdownTheme);
          container.addChild(ctx.currentMd);
          ctx.transcript.addChild(container);
          ctx.answerChars = 0;
        }
        ctx.streamBuffer += text;
        setLoaderPhase(ctx, "answering…");
        // Counted per chunk (`[...s].length` per update): recounting the whole
        // buffer on every chunk would make a long answer quadratic.
        const chunkChars = [...text].length;
        ctx.answerChars += chunkChars;
        noteStreamedOutput(ctx, chunkChars);
        // The duration is recomputed on every chunk: the label line is being
        // rewritten anyway, and the figure then covers the whole generation
        // (wait for the first chunk + streaming), not just the wait.
        ctx.answerElapsedMs = ctx.answerWaitStartedAt != null
          ? Math.max(0, Date.now() - ctx.answerWaitStartedAt)
          : null;
        ctx.answerLabelLine?.setText(answerLabel(ctx.answerChars, ctx.answerElapsedMs));
        flushStream(ctx);
      }
      break;
    }
    case "user_message_chunk": {
      if (update.content?.type === "text") {
        // A steer that the running turn picked up is a *live* user message:
        // it must be rendered even though `busy` is true (the replay guard
        // below would swallow it). It takes the provisional line's place.
        const sId = steerChunkId(update);
        if (sId) {
          const entry = takeSteer(ctx, sId);
          if (entry) ctx.transcript.removeChild(entry.line);
        } else if (ctx.busy) break;
        // A live turn already echoed the prompt locally; replay
        // (session/load) arrives while idle and must be rendered. Chunks of
        // one message are merged into a single line.
        closeThought(ctx);
        closeMessage(ctx);
        // A user message (live replay or a delivered steer) starts a new
        // segment: a later tool call must not join the previous group.
        closeWorkingSegment(ctx);
        const messageId = sId ?? (typeof update.messageId === "string" ? update.messageId : null);
        if (ctx.userLine && messageId && ctx.userMessageId && messageId !== ctx.userMessageId) {
          closeUser(ctx);
        }
        if (!ctx.userLine) {
          // A replayed user message opens a turn, so the dashed rule appears in
          // a resumed conversation exactly as it did live. A steer (`sId`) is
          // part of the turn it was sent into, not a new one.
          if (!sId) beginTurn(ctx);
          ctx.userLine = new UserMessage("");
          ctx.transcript.addChild(ctx.userLine);
          ctx.userBuffer = "";
          ctx.userMessageId = messageId;
        }
        ctx.userBuffer += update.content.text;
        ctx.userLine.setText(ctx.userBuffer);
        ctx.tui.requestRender();
      }
      break;
    }
    case "agent_thought_chunk": {
      if (update.content?.type === "text") {
        setLoaderPhase(ctx, "thinking…");
        if (!ctx.currentThought) {
          // A new reasoning burst starts a new tool group: close the one that
          // belonged to the previous thought/tool run (the Working node stays
          // open — the thought joins the same segment).
          closeToolGroup(ctx);
          const workGroup = ensureWorkGroup(ctx);
          ctx.currentThought = new ThoughtBlock({
            onToggle: () => ctx.tui.requestRender(),
            // Only the alternate screen captures the mouse; on the main screen
            // the bar points at `/think` instead of promising a click.
            clickable: ctx.altScreen,
            // `ROSSII_ACP_BLOCKS`: live / open / done / closed.
            mode: ctx.blockMode,
            // The tree prefix is drawn by the WorkingGroup.
            indent: 0,
          });
          workGroup.addChild(ctx.currentThought);
        }
        ctx.currentThought.append(update.content.text);
        noteStreamedOutput(ctx, [...String(update.content.text ?? "")].length);
        flushThought(ctx);
      }
      break;
    }
    case "tool_call":
    case "tool_call_update": {
      closeUser(ctx);
      closeThought(ctx);
      closeMessage(ctx);
      const existing = ctx.toolCallBlocks.get(update.toolCallId);
      // Merge with the stored status: a partial `tool_call_update` without a
      // status must not demote an already finished block back to "in progress".
      const status = update.status ?? existing?.status ?? "";
      const title = update.title ?? existing?.title ?? update.toolCallId;
      // Spinner phase: the tool's short name while it runs, "thinking…" once
      // it is done (the model resumes). `shell · printf hi` → `shell`.
      if (status === "completed" || status === "failed") {
        setLoaderPhase(ctx, "thinking…");
      } else {
        const toolName = title.split(" · ")[0] || title;
        setLoaderPhase(ctx, `running ${toolName}…`);
      }
      const block = existing ?? new ToolCallBlock({
        onToggle: () => ctx.tui.requestRender(),
        // Only the alternate screen captures the mouse; on the main screen the
        // bar points at `/tool` instead of promising a click.
        clickable: ctx.altScreen,
        // `ROSSII_ACP_BLOCKS`: live / open / done / closed.
        mode: ctx.blockMode,
        // The tree prefix is drawn by the ToolsGroup, not by the leaf.
        indent: 0,
      });
      if (!existing) {
        ctx.toolCallBlocks.set(update.toolCallId, block);
        ctx.toolBlocks.push(block);
        // Consecutive tool calls share one `Tools · N` node; a boundary (new
        // thought, answer, user message, turn end) closed the previous group.
        let group = ctx.currentToolGroup;
        if (!group) {
          const workGroup = ensureWorkGroup(ctx);
          group = new ToolsGroup({
            onToggle: () => ctx.tui.requestRender(),
            clickable: ctx.altScreen,
            mode: ctx.blockMode,
            // The tree prefix is drawn by the WorkingGroup.
            indent: 0,
          });
          ctx.currentToolGroup = group;
          ctx.toolGroups.push(group);
          workGroup.addChild(group);
        }
        group.addChild(block);
        // The model stopped decoding to ask for a tool: close the tokens/sec
        // window so the answer that follows is timed on its own.
        endStreamBurst(ctx);
      }
      block.setTitle(title);
      block.setStatus(status);
      // The full command: goose truncates its own title to 57 characters.
      block.setDetail(toolDetailFromRawInput(update.rawInput));
      // Live output arrives on its own channel (`_meta.toolNotification`), the
      // final `content` restates the whole output — so it replaces the buffer.
      const payload = toolCallPayload(update);
      if (payload.replace !== undefined) block.setContent(payload.replace);
      if (payload.append !== undefined) block.appendContent(payload.append);
      if (status === "completed" || status === "failed") block.setFinished();
      ctx.tui.requestRender();
      break;
    }
    case "available_commands_update": {
      // goose's own slash commands (`compact`, `clear`, `status`, … plus the
      // ones it builds from recipes and skills), sent right after session/new,
      // session/load and fork. Kept for `/help`; `/…` routing does not depend on
      // it (see ./slash-commands.ts).
      ctx.gooseCommands = parseAvailableCommands(update.availableCommands);
      break;
    }
    case "config_option_update": {
      // goose restates the whole option set — model list included — at session
      // setup and again when a provider switch's background inventory refresh
      // finishes (its `plan_refresh_jobs` fetch is async, so the synchronous
      // `set_config_option` response carries the OLD list). Dropping this update
      // left the model menu showing whatever the last response happened to say.
      // The current pair is left alone: `changeModel`/`changeProvider` own it.
      const options = update.configOptions;
      if (Array.isArray(options)) ctx.newSessionConfigOptions = options;
      break;
    }
    case "usage_update": {
      usagePart = `tokens ${update.used}/${update.size}${formatCost(update.cost)}`;
      renderStatus(ctx);
      break;
    }
    case "session_info_update": {
      if (typeof update.title === "string" && update.title) {
        ctx.sessionTitle = update.title;
        renderHeader(ctx);
      }
      const run = activeRunIdFromMeta(update._meta);
      // Steering rides on this update: the run id while a turn is live (null
      // when it ends) and the ack of a queued steer (see ./steer.ts).
      if (run !== undefined) ctx.activeRunId = run;
      const ackedId = queuedSteerIdFromMeta(update._meta);
      if (ackedId) markSteerQueued(ctx, ackedId);
      break;
    }
    default:
      break;
  }
}

// ─── Toggle helpers ──────────────────────────────────────────────────────────

export function toggleAllThoughts(ctx: ChatContext, args: string[]): void {
  const command = parseThoughtCommand(args);
  if (!command) {
    ctx.transcript.addChild(new Text(
      pc.yellow("⚠ Usage: /think [toggle|expand|collapse] [all]"),
      1, 0,
    ));
    ctx.tui.requestRender();
    return;
  }
    // The list outlives a turn: `/think` reaches the whole conversation, not
    // just the block that happens to be streaming right now. A live block is
    // not in the list yet (`closeThought` adds it on finish), so it is spliced
    // in as the most recent one.
    const blocks = ctx.currentThought ? [...ctx.thoughtBlocks, ctx.currentThought] : ctx.thoughtBlocks;
  if (blocks.length === 0) {
    ctx.transcript.addChild(new Text(pc.dim("No thoughts in this conversation yet."), 1, 0));
    ctx.tui.requestRender();
    return;
  }
  const targets = command.all ? blocks : [blocks[blocks.length - 1]];
  for (const block of targets) {
    if (command.action === "collapse") {
      block.setExpanded(false);
      continue;
    }
    // A thought hidden under a collapsed Working node must not be toggled invisibly.
    revealThoughtWorkGroup(ctx, block);
    if (command.action === "expand") block.setExpanded(true);
    else block.toggle();
  }
  ctx.tui.requestRender();
}

/** Open the `Working` node that hides a thought (`/think` on a hidden block). */
function revealThoughtWorkGroup(ctx: ChatContext, block: ThoughtBlock): void {
  for (const work of ctx.workGroups) {
    if (!work.hasChild(block)) continue;
    if (!work.isExpanded) work.setExpanded(true);
    return;
  }
}

/** Open the `Working` node that hides a `Tools · N` group. */
function revealWorkGroupForToolGroup(ctx: ChatContext, group: ToolsGroup): void {
  for (const work of ctx.workGroups) {
    if (!work.hasChild(group)) continue;
    if (!work.isExpanded) work.setExpanded(true);
    return;
  }
}

/** Open both `Working` and `Tools · N` around `block` (when `/tool` targets a hidden leaf). */
function revealToolGroup(ctx: ChatContext, block: ToolCallBlock): void {
  for (const group of ctx.toolGroups) {
    if (!group.hasChild(block)) continue;
    revealWorkGroupForToolGroup(ctx, group);
    if (!group.isExpanded) group.setExpanded(true);
    return;
  }
}

/** `/tool group [toggle|expand|collapse] [all]` — the group nodes themselves. */
export function toggleAllToolGroups(ctx: ChatContext, args: string[]): void {
  const command = parseToolCommand(args);
  if (!command) {
    ctx.transcript.addChild(new Text(
      pc.yellow("⚠ Usage: /tool group [toggle|expand|collapse] [all]"),
      1, 0,
    ));
    ctx.tui.requestRender();
    return;
  }
  const groups = ctx.toolGroups;
  if (groups.length === 0) {
    ctx.transcript.addChild(new Text(pc.dim("No tool groups in this conversation yet."), 1, 0));
    ctx.tui.requestRender();
    return;
  }
  const targets = command.all ? groups : [groups[groups.length - 1]];
  for (const group of targets) {
    if (command.action === "collapse") {
      group.setExpanded(false);
      continue;
    }
    revealWorkGroupForToolGroup(ctx, group);
    if (command.action === "expand") group.setExpanded(true);
    else group.toggle();
  }
  ctx.tui.requestRender();
}

export function toggleAllTools(ctx: ChatContext, args: string[]): void {
  // `/tool group …` addresses the `Tools · N` nodes; plain `/tool …` the leaves.
  if (args[0] === "group") {
    toggleAllToolGroups(ctx, args.slice(1));
    return;
  }
  const command = parseToolCommand(args);
  if (!command) {
    ctx.transcript.addChild(new Text(
      pc.yellow("⚠ Usage: /tool [toggle|expand|collapse] [all] · /tool group [toggle|expand|collapse] [all]"),
      1, 0,
    ));
    ctx.tui.requestRender();
    return;
  }
  const blocks = ctx.toolBlocks;
  if (blocks.length === 0) {
    ctx.transcript.addChild(new Text(pc.dim("No tool calls in this conversation yet."), 1, 0));
    ctx.tui.requestRender();
    return;
  }
  const targets = command.all ? blocks : [blocks[blocks.length - 1]];
  for (const block of targets) {
    if (command.action === "collapse") {
      block.setExpanded(false);
      continue;
    }
    // A leaf hidden under collapsed groups must not be toggled invisibly.
    revealToolGroup(ctx, block);
    if (command.action === "expand") block.setExpanded(true);
    else block.toggle();
  }
  ctx.tui.requestRender();
}

/** `/work [toggle|expand|collapse] [all]` — the per-segment `Working` nodes. */
export function toggleAllWork(ctx: ChatContext, args: string[]): void {
  const command = parseToolCommand(args);
  if (!command) {
    ctx.transcript.addChild(new Text(
      pc.yellow("⚠ Usage: /work [toggle|expand|collapse] [all]"),
      1, 0,
    ));
    ctx.tui.requestRender();
    return;
  }
  const groups = ctx.workGroups;
  if (groups.length === 0) {
    ctx.transcript.addChild(new Text(pc.dim("No working segments in this conversation yet."), 1, 0));
    ctx.tui.requestRender();
    return;
  }
  const targets = command.all ? groups : [groups[groups.length - 1]];
  for (const group of targets) {
    if (command.action === "expand") group.setExpanded(true);
    else if (command.action === "collapse") group.setExpanded(false);
    else group.toggle();
  }
  ctx.tui.requestRender();
}