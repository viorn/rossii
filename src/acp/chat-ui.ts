/**
 * chat-ui.ts — UI assembly and process lifetime.
 *
 * Functions: setupUi (loader, editor, layout), startChat (start + hints),
 * attachInputListener (Ctrl+P/O/E, Esc-arming, Ctrl+C), startIdleWatchdog /
 * stopIdleWatchdog, attachAgentExit, shutdown.
 */

import pc from "picocolors";
import {
  Container,
  Key,
  Loader,
  ProcessTerminal,
  ScrollView,
  Spacer,
  Text,
  TuiAltScreen,
  TuiMainScreen,
  VStack,
  isKeyRelease,
  isKittyProtocolActive,
  isViewportTUI,
  matchesKey,
  type TUI,
} from "@earendil-works/pi-tui";

import { editorTheme } from "./chat-context";
import { HintEditor } from "./hint-editor";
import { buildCommandItems, createCommandCompleter } from "./command-complete";
import { closeThought, closeToolBlocks, renderHeader, renderStatus } from "./chat-stream";
import { showConfigMenu, showModelMenu } from "./chat-config";
import { currentTimeouts, timeoutWarnings } from "./timeout-state";
import { planIdleAction } from "./timeouts";
import { abandonPendingSteers, promptInEditor } from "./chat-io";
import { keyDebugEnabled, keyDebugLogPath, logKey } from "./key-debug";
import { setLoader, setLoaderCancelling } from "./loader";
import { cancelAllPermissions } from "./chat-handlers";
import type { ChatContext } from "./chat-context";

// ─── UI assembly ─────────────────────────────────────────────────────────────

/**
 * Build the whole renderer: terminal, transcript, composer, layout root.
 *
 * The chat renders into its own viewport (alternate screen): the transcript
 * scrolls *inside* the TUI — wheel, PgUp/PgDn, Ctrl+Shift+F search — and
 * streaming updates never drag the view back to the bottom. Only the
 * composer is pinned; the header scrolls with the conversation.
 * On exit pi-tui prints the final transcript to
 * the normal screen, so the conversation still lands in the scrollback.
 *
 * ROSSII_CHAT_MAIN_SCREEN=1 restores the inline renderer, where the terminal
 * owns the scrollback: any repaint writes at the cursor and pulls the view
 * down, so reading history during a turn is best-effort there.
 */
export function setupUi(ctx: ChatContext): void {
  const terminal = new ProcessTerminal();
  const tui: TUI = ctx.altScreen ? new TuiAltScreen(terminal) : new TuiMainScreen(terminal);
  ctx.tui = tui;

  // A plain Container, not a VStack: the transcript is not part of the layout
  // tree (the scroll view hosts a plain document), and `Stack.render` does not
  // record the child geometry `Container.handleMouse` hit-tests with — a VStack
  // here made every mouse event re-render the whole transcript.
  ctx.transcript = new Container();
  ctx.statusLine = new Text("", 0, 0);
  ctx.headerLine = new Text("", 1, 0);

  // In the inline renderer every repaint writes at the cursor (the last line)
  // and drags the terminal back to the bottom, so there the spinner must not
  // request renders: its ticks only advance the frame text and the next real
  // update paints it. With a viewport of our own the animation is harmless.
  const inertUi = { requestRender: () => {} } as unknown as TUI;
  const loader = new Loader(ctx.altScreen ? tui : inertUi, (s) => pc.cyan(s), (s) => pc.dim(s), "");
  // The constructor starts the animation; keep it idle until a turn runs.
  loader.stop();
  loader.setText("");
  ctx.loader = loader;

  // 8 rows of completion: the chat's twelve names plus goose's (builtins,
  // recipes, skills) is around two dozen, and the editor scrolls the rest with
  // its "(1/24)" counter.
  ctx.editor = new HintEditor(tui, editorTheme, { paddingX: 1, autocompleteMaxVisible: 8 });
  // The `/…` menu. The list is read lazily — goose announces its own commands
  // after `session/new`, which is later than this line (./command-complete.ts).
  ctx.editor.setAutocompleteProvider(
    createCommandCompleter(() => buildCommandItems(ctx.gooseCommands)),
  );

  if (isViewportTUI(tui)) {
    // The header scrolls with the conversation (it is just the first lines of
    // the document), the composer stays pinned at the bottom. `follow: "end"`
    // auto-follows new content until the user scrolls up, and resumes when the
    // view is back at the bottom.
    const document = new Container();
    document.addChild(ctx.headerLine);
    document.addChild(new Spacer());
    document.addChild(ctx.transcript);

    const composer = new VStack([loader, new Spacer(), ctx.editor, ctx.statusLine]);
    tui.setLayoutRoot(new VStack([
      {
        component: new ScrollView(document, {
          follow: "end",
          primary: true,
          overscroll: "chain",
        }),
        basis: 0,
        grow: 1,
        minSize: 1,
      },
      { component: composer, basis: "auto", shrink: 1, minSize: 2 },
    ]));
  } else {
    tui.addChild(ctx.headerLine);
    tui.addChild(new Spacer());
    tui.addChild(ctx.transcript);
    tui.addChild(loader);
    tui.addChild(new Spacer());
    tui.addChild(ctx.editor);
    tui.addChild(ctx.statusLine);
  }
}

/** Take the terminal, paint the header, and print the startup hints. */
export function startChat(ctx: ChatContext): void {
  ctx.tui.start();
  // Key debug: log the bytes as they arrive from the tty, before pi-tui's
  // StdinBuffer/input dispatcher can drop or reinterpret them.
  if (keyDebugEnabled()) {
    process.stdin.on("data", (chunk: string | Buffer) => logKey("stdin", chunk.toString()));
    logKey("session", "", {
      kitty: isKittyProtocolActive(),
      term: process.env.TERM,
      terminal: process.env.TERMINAL,
      konsole: process.env.KONSOLE_VERSION,
      altScreen: ctx.altScreen,
    });
  }
  ctx.tui.setFocus(ctx.editor);
  renderHeader(ctx);
  renderStatus(ctx);
  const settingWarnings = [
    ...timeoutWarnings(currentTimeouts(ctx)),
    ...(ctx.blockModeInvalid ? [ctx.blockModeInvalid] : []),
    ...(keyDebugEnabled() ? [`Key debug: raw input is logged to ${keyDebugLogPath()}`] : []),
  ];
  for (const warning of [...settingWarnings, ...(ctx.steeringWarning ? [ctx.steeringWarning] : [])]) {
    ctx.transcript.addChild(new Text(pc.yellow(`⚠ ${warning}`), 1, 0));
  }
  ctx.transcript.addChild(new Text(
    pc.dim(
      "Type / for the command list (Tab completes it, /help prints it) · /config changes provider, model, set or session · Ctrl+P config · Ctrl+O model · Ctrl+E $EDITOR" +
        " · Enter sends; Ctrl+J adds a line (Shift+Enter where the terminal reports it, \\ then Enter anywhere)" +
        (ctx.steeringEnabled ? " · Enter during a turn adds to that turn, Esc cancels it" : ""),
    ),
    1, 0,
  ));
  ctx.tui.requestRender();
}

// ─── Keyboard ────────────────────────────────────────────────────────────────

/** Every key the chat owns: quick menus, Ctrl+C, and the armed Esc exit. */
export function attachInputListener(ctx: ChatContext): void {
  ctx.tui.addInputListener((data: string): { consume?: boolean } | undefined => {
    logKey("listener", data, {
      release: isKeyRelease(data),
      overlay: ctx.tui.hasOverlay(),
      permission: ctx.activePermission !== null,
      busy: ctx.busy,
      esc: matchesKey(data, Key.escape),
    });
    // Kitty-protocol terminals (kitty, ghostty, …) report key *releases* too,
    // and pi-tui only filters them when dispatching to the focused component —
    // input listeners see them. A release used to be handled as a fresh press:
    // closing a menu with Esc let its release cancel the running turn (or exit
    // the chat), and a Ctrl+C release could shut the chat down.
    if (isKeyRelease(data)) return undefined;
    // A permission prompt owns the keyboard entirely: Esc/Ctrl+C reject the tool
    // call. Without this, Esc exited the whole chat while the prompt was open.
    if (ctx.activePermission) return undefined;
    if (ctx.tui.hasOverlay()) {
      // A menu owns Esc (it closes the menu), but Ctrl+C stays the unconditional
      // "get me out" key, as it is everywhere else in the chat.
      if (matchesKey(data, Key.ctrl("c"))) {
        void shutdown(ctx);
        return { consume: true };
      }
      return undefined;
    }
    // Quick keys. Ctrl+M cannot be used for the model menu: a terminal sends
    // Enter as CR, which *is* Ctrl+M, so the binding would fire on every
    // submitted prompt — Ctrl+O is the free equivalent.
    if (matchesKey(data, Key.ctrl("p"))) {
      ctx.escArmedExit = false;
      showConfigMenu(ctx);
      return { consume: true };
    }
    if (matchesKey(data, Key.ctrl("o"))) {
      ctx.escArmedExit = false;
      showModelMenu(ctx);
      return { consume: true };
    }
    if (matchesKey(data, Key.ctrl("e"))) {
      ctx.escArmedExit = false;
      void promptInEditor(ctx);
      return { consume: true };
    }
    const escape = matchesKey(data, Key.escape);
    const ctrlC = matchesKey(data, Key.ctrl("c"));
    if (!escape && !ctrlC) {
      // Any other key means the user is still typing — disarm the exit.
      ctx.escArmedExit = false;
      return undefined;
    }

    if (ctx.agentDead || ctx.client.closed) {
      void shutdown(ctx);
      return { consume: true };
    }
    // Esc aborts the pending title prompt instead of exiting the chat.
    if (ctx.awaitingRename) {
      ctx.awaitingRename = false;
      ctx.editor.setText("");
      ctx.transcript.addChild(new Text(pc.dim("Rename cancelled."), 1, 0));
      ctx.tui.requestRender();
      return { consume: true };
    }
    if (ctx.busy && ctx.sessionId) {
      // Esc still cancels the whole turn — and goose throws away the steers it
      // has not picked up yet, so say it before it happens.
      if (ctx.steerEntries.length > 0) {
        ctx.transcript.addChild(new Text(
          pc.dim("Esc cancels the turn — a steer that is still queued will be discarded."),
          1, 0,
        ));
      }
      ctx.client.cancel(ctx.sessionId);
      setLoaderCancelling(ctx);
      return { consume: true };
    }
    if (ctrlC) {
      // Ctrl+C is the "just get me out" key: it always exits.
      void shutdown(ctx);
      return { consume: true };
    }
    // Esc with the autocomplete menu open belongs to the editor (it closes the
    // menu) — the draft must survive that.
    if (ctx.editor.capturesViewportInput) return undefined;
    // The editor does not handle Esc itself, so a non-empty draft used to make
    // Esc a dead key. Require a second Esc instead of silently doing nothing.
    if (ctx.editor.getText().length > 0 && !ctx.escArmedExit) {
      ctx.escArmedExit = true;
      if (!ctx.exitHintShown) {
        ctx.exitHintShown = true;
        ctx.transcript.addChild(new Text(
          pc.dim("Esc again to exit (the draft will be lost) · Ctrl+C exits right away"),
          1, 0,
        ));
        ctx.tui.requestRender();
      }
      return { consume: true };
    }
    void shutdown(ctx);
    return { consume: true };
  });
}

// ─── Watchdogs ───────────────────────────────────────────────────────────────

/**
 * Check once a second and decide from the *current* thresholds, so `/timeout`
 * takes effect on the next tick: the timer never has to be re-armed, and a
 * lowered threshold cannot be missed by a tick sized for the old one. The tick
 * returns on `busy` before doing anything else, so an idle chat costs one
 * comparison per second.
 */
const WATCHDOG_TICK_MS = 1_000;

/**
 * The tool call that has not finished yet, if any.
 *
 * `isFinished` — not the status — is the test: goose sends the initial
 * `tool_call` with status `pending` and only adds `in_progress` when something
 * live happens, so a `sleep 600` stays `pending` for ten minutes while the
 * agent is perfectly busy.
 */
function runningToolName(ctx: ChatContext): string | null {
  for (const block of ctx.toolCallBlocks.values()) {
    if (!block.isFinished) return block.title || "tool";
  }
  return null;
}

export function stopIdleWatchdog(ctx: ChatContext): void {
  if (!ctx.idleTimer) return;
  clearInterval(ctx.idleTimer);
  ctx.idleTimer = null;
}

/**
 * Idle watchdog: a long but *live* turn must not be interrupted, and a silent
 * one must not leave the UI stuck with `busy` forever (the request itself has
 * no deadline until the hard cap in ./timeouts.ts).
 *
 * Three states are not "the agent went silent": the user owes an answer
 * (a permission prompt or a menu is on screen), a tool call is still running
 * (its own, much larger, threshold applies — `ROSSII_ACP_TOOL_TIMEOUT_MS`), and
 * the turn is already over. The decision itself is pure — `planIdleAction()`
 * in ./timeouts.ts.
 */
export function startIdleWatchdog(ctx: ChatContext): void {
  stopIdleWatchdog(ctx);
  const idleTimer = setInterval(() => {
    const decision = planIdleAction({
      now: Date.now(),
      lastActivity: ctx.lastAgentActivity,
      busy: ctx.busy,
      hasSession: ctx.sessionId !== null,
      exiting: ctx.exiting,
      agentDead: ctx.agentDead,
      cancelRequested: ctx.cancelRequested,
      awaitingUser: ctx.activePermission !== null || ctx.permissionQueue.length > 0 || ctx.menuActive,
      runningTool: runningToolName(ctx),
      idleMs: ctx.idleTimeout.ms,
      toolMs: ctx.toolTimeout.ms,
    });
    if (decision.kind === "wait" || !ctx.sessionId) return;
    ctx.cancelRequested = true;
    ctx.transcript.addChild(new Text(pc.yellow(`⚠ ${decision.reason}`), 1, 0));
    setLoaderCancelling(ctx);
    ctx.client.cancel(ctx.sessionId);
    ctx.tui.requestRender();
  }, WATCHDOG_TICK_MS);
  // Never keep the process alive by itself: the chat owns the lifetime.
  (idleTimer as unknown as { unref?: () => void }).unref?.();
  ctx.idleTimer = idleTimer;
}

// ─── Agent exit & shutdown ───────────────────────────────────────────────────

/** The agent may die at any moment: stop accepting prompts and say why. */
export function attachAgentExit(ctx: ChatContext): void {
  ctx.onAgentExit = () => {
    if (ctx.exiting || ctx.agentDead) return;
    ctx.agentDead = true;
    ctx.busy = false;
    ctx.activeRunId = null;
    setLoader(ctx, null);
    cancelAllPermissions(ctx);
    closeThought(ctx);
    closeToolBlocks(ctx);
    abandonPendingSteers(ctx, "goose exited before the steer was delivered");
    ctx.transcript.addChild(new Text(pc.red("⚠ goose acp exited unexpectedly"), 1, 0));
    for (const line of ctx.stderrTail.slice(-5)) {
      ctx.transcript.addChild(new Text(pc.dim(line), 1, 0));
    }
    ctx.transcript.addChild(new Text(pc.dim("Press Esc to exit."), 1, 0));
    ctx.tui.requestRender();
  };
}

/** Stop the agent, hand the terminal back, exit the process. */
export async function shutdown(ctx: ChatContext): Promise<void> {
  if (ctx.exiting) return;
  ctx.exiting = true;
  // Do not leave the agent waiting for a permission answer.
  cancelAllPermissions(ctx);
  setLoader(ctx, null);
  try {
    await ctx.client.stop();
  } finally {
    ctx.tui.stop();
    // On the alternate screen tui.stop() prints the final transcript back to
    // the normal screen; give stdout a moment to drain before exiting so the
    // tail of it is not truncated.
    await new Promise<void>((resolve) => {
      const done = () => resolve();
      try { process.stdout.write("", done); } catch { done(); }
      const timer = setTimeout(done, 500);
      (timer as unknown as { unref?: () => void }).unref?.();
    });
    process.exit(0);
  }
}
